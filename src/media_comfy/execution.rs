//! Job execution and reconciliation (SAI-225): history
//! parsing, search-before-submit adoption, the
//! `ComfyRenderer` backend, sidecar persistence and the
//! submit/resume helpers. Extracted from `media_comfy.rs`
//! in SAI-262 behind the unchanged `media_comfy` facade;
//! no second job manager — execution still goes through
//! `crate::jobs::JobStore::execute`.

use super::transport::{
    ErrKind, HttpClient, fetch_checkpoint_names, parse_json_body, percent_encode,
    probe_system_stats,
};
use super::{
    COMFY_BACKEND_UNAVAILABLE, COMFY_INVALID_WORKFLOW, COMFY_MODEL_MISSING,
    COMFY_PROMPT_FAILED, COMFY_PROMPT_REJECTED,
    COMFY_SIDECAR_MISSING, COMFY_SIDECAR_SCHEMA, ComfyConfig, ComfyImageMaterial, ImageParams,
    MAX_IMAGE_BYTES, MAX_JSON_BYTES, ambiguous, blake3_hex, canonical_json, job_err,
};
use crate::jobs::{
    ExecPoint, JobError, JobGrant, JobInput, JobStore, RenderBackend, SubmitOutcome,
};
use crate::operation::{OperationContext, WorkUnits};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Consecutive history-poll transport failures tolerated before
/// the outcome is declared ambiguous (GETs are safe to retry;
/// the POST is never repeated).
const MAX_POLL_FAILURES: u32 = 10;

/// Measured outcome of one history poll loop (SAI-236).
#[derive(Debug)]
struct PollOutcome {
    outputs: Vec<NamedImageRef>,
    cached_nodes: Vec<String>,
    polls: u64,
    pending_polls: u64,
}

/// One image reference inside a completed server output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ImageRef {
    pub(super) filename: String,
    pub(super) subfolder: String,
    pub(super) kind: String,
}

/// One delivered image output, attributed to the graph node
/// that produced it (SAI-236: every output is measured, not
/// just the first, so full/partial delivery is observable).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NamedImageRef {
    pub(super) node_id: String,
    pub(super) reference: ImageRef,
}

#[derive(Debug)]
pub(super) enum HistoryVerdict {
    Pending,
    Success {
        outputs: Vec<NamedImageRef>,
        cached_nodes: Vec<String>,
    },
    Failed(String),
}

/// Node ids the server itself reported as cached in this
/// prompt's history status messages (`execution_cached`
/// events). This is the only cache evidence the legacy API
/// spells; its absence means "unreported", never "missed"
/// and never "hit" (SAI-236 AC3/AC5).
fn parse_cached_nodes(messages: Option<&Value>) -> Vec<String> {
    let mut nodes: Vec<String> = Vec::new();
    let Some(items) = messages.and_then(Value::as_array) else {
        return nodes;
    };
    for item in items {
        let cells = item.as_array();
        let Some(event) = cells.and_then(|c| c.first()).and_then(Value::as_str) else {
            continue;
        };
        if event != "execution_cached" {
            continue;
        }
        let Some(spelled) = cells
            .and_then(|c| c.get(1))
            .and_then(|d| d.get("nodes"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for node in spelled {
            if let Some(id) = node.as_str() {
                let id = id.to_string();
                if !nodes.contains(&id) {
                    nodes.push(id);
                }
            }
        }
    }
    nodes.sort();
    nodes
}

fn excerpt(value: &Value, budget: usize) -> String {
    let text = canonical_json(value);
    text.chars().take(budget).collect()
}

pub(super) fn parse_history(body: &Value, prompt_id: &str) -> HistoryVerdict {
    let Some(entry) = body.get(prompt_id) else {
        return HistoryVerdict::Pending;
    };
    let status_str = entry
        .get("status")
        .and_then(|s| s.get("status_str"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if status_str == "error" {
        let mut detail = "server reported an execution error".to_string();
        if let Some(messages) = entry.get("status").and_then(|s| s.get("messages")) {
            let text = excerpt(messages, 500);
            if !text.is_empty() {
                detail = text;
            }
        }
        return HistoryVerdict::Failed(detail);
    }
    let completed = entry
        .get("status")
        .and_then(|s| s.get("completed"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !completed && status_str != "success" {
        return HistoryVerdict::Pending;
    }
    let cached_nodes = parse_cached_nodes(entry.get("status").and_then(|s| s.get("messages")));
    let mut delivered: Vec<NamedImageRef> = Vec::new();
    if let Some(outputs) = entry.get("outputs").and_then(Value::as_object) {
        // Sorted by node id so evidence order is deterministic
        // regardless of the server's map order (SAI-236).
        let mut node_ids: Vec<&String> = outputs.keys().collect();
        node_ids.sort();
        for node_id in node_ids {
            let Some(node_output) = outputs.get(node_id) else {
                continue;
            };
            if let Some(images) = node_output.get("images").and_then(Value::as_array) {
                for image in images {
                    if let Some(filename) = image.get("filename").and_then(Value::as_str) {
                        delivered.push(NamedImageRef {
                            node_id: node_id.clone(),
                            reference: ImageRef {
                                filename: filename.to_string(),
                                subfolder: image
                                    .get("subfolder")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_string(),
                                kind: image
                                    .get("type")
                                    .and_then(Value::as_str)
                                    .unwrap_or("output")
                                    .to_string(),
                            },
                        });
                    }
                }
            }
        }
    }
    if delivered.is_empty() {
        return HistoryVerdict::Failed(
            "server marked the prompt complete but published no image output".to_string(),
        );
    }
    HistoryVerdict::Success {
        outputs: delivered,
        cached_nodes,
    }
}

fn extra_client_id(extra: Option<&Value>) -> Option<&str> {
    extra
        .and_then(|e| e.get("client_id"))
        .and_then(Value::as_str)
}

/// Search-before-submit reconciliation: finds the prompt this
/// intention already submitted (same deterministic client id,
/// or an identical graph) in the queue or finished history.
/// Any failure here is ambiguous — the caller must not submit
/// blindly on the back of a failed search.
fn find_existing_prompt(
    client: &HttpClient,
    client_id: &str,
    graph_canonical: &str,
) -> Result<Option<String>, JobError> {
    let ambiguous_search = |what: &str, detail: String| {
        ambiguous(format!(
            "reconcile search over {what} failed ({detail}); refusing to submit blindly"
        ))
    };
    let queue = client
        .request("GET", "/queue", None, MAX_JSON_BYTES)
        .map_err(|e| ambiguous_search("/queue", e.message))?;
    if queue.status != 200 {
        return Err(ambiguous_search(
            "/queue",
            format!("status {}", queue.status),
        ));
    }
    let queue_json = parse_json_body(&queue.body)
        .ok_or_else(|| ambiguous_search("/queue", "non-JSON response".to_string()))?;
    for key in ["queue_running", "queue_pending"] {
        if let Some(items) = queue_json.get(key).and_then(Value::as_array) {
            for item in items {
                let cells = item.as_array();
                let Some(id) = cells.and_then(|c| c.get(1)).and_then(Value::as_str) else {
                    continue;
                };
                let extra_hit = cells
                    .and_then(|c| c.get(3))
                    .and_then(|e| extra_client_id(Some(e)))
                    .is_some_and(|found| found == client_id);
                let graph_hit = cells
                    .and_then(|c| c.get(2))
                    .is_some_and(|g| canonical_json(g) == graph_canonical);
                if extra_hit || graph_hit {
                    return Ok(Some(id.to_string()));
                }
            }
        }
    }
    let history = client
        .request("GET", "/history", None, MAX_JSON_BYTES)
        .map_err(|e| ambiguous_search("/history", e.message))?;
    if history.status != 200 {
        return Err(ambiguous_search(
            "/history",
            format!("status {}", history.status),
        ));
    }
    let history_json = parse_json_body(&history.body)
        .ok_or_else(|| ambiguous_search("/history", "non-JSON response".to_string()))?;
    let Some(entries) = history_json.as_object() else {
        return Err(ambiguous_search(
            "/history",
            "response is not a prompt map".to_string(),
        ));
    };
    for (id, entry) in entries {
        let Some(cells) = entry.get("prompt").and_then(Value::as_array) else {
            continue;
        };
        let extra_hit = cells
            .get(3)
            .and_then(|e| extra_client_id(Some(e)))
            .is_some_and(|f| f == client_id);
        let graph_hit = cells
            .get(2)
            .is_some_and(|g| canonical_json(g) == graph_canonical);
        if extra_hit || graph_hit {
            return Ok(Some(id.clone()));
        }
    }
    Ok(None)
}

/// One image output the server's history actually delivered,
/// attributed to its graph node (SAI-236). Evidence from
/// before SAI-236 deserializes with an empty list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyOutputEvidence {
    /// Graph node id that produced this image.
    pub node_id: String,
    /// Server output filename, verbatim.
    pub filename: String,
    /// Server subfolder, verbatim (empty at the root).
    pub subfolder: String,
    /// Server output kind (`output` when unspelled).
    pub kind: String,
}

/// Attributable evidence of one rendered image, returned beside
/// the job receipt (which stays jobs-owned): server version,
/// prompt identity, workflow digest and measured duration.
/// SAI-236 adds the measured poll counts, every delivered
/// output, and the node ids the server itself reported as
/// cached (empty when it reported none — never inferred).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyEvidence {
    /// Adopted server origin (no credentials exist to leak).
    pub endpoint: String,
    /// Observed ComfyUI version at submission time.
    pub server_version: String,
    /// Server prompt id this image came from.
    pub prompt_id: String,
    /// Deterministic client id presented for this intention.
    pub client_id: String,
    /// Whether an earlier submission was adopted instead of
    /// submitting again (reconciled resume).
    pub adopted_existing: bool,
    /// Workflow template digest bound by the job.
    pub workflow_digest: String,
    /// Render wall time in milliseconds (submit to download).
    pub duration_ms: u64,
    /// Published image size in bytes.
    pub image_bytes: u64,
    /// Blake3 of the published image bytes.
    pub image_blake3: String,
    /// Every image output the server history delivered,
    /// sorted by node id (SAI-236; the published artifact is
    /// still the first one, preserving the SAI-225 contract).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<ComfyOutputEvidence>,
    /// History polls issued until completion (SAI-236).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub poll_count: u64,
    /// Polls that found the prompt still pending (SAI-236).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub pending_polls: u64,
    /// Node ids the server reported as cached via
    /// `execution_cached` history messages (SAI-236). Empty
    /// means unreported; Saiakera never infers a hit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub server_reported_cached_nodes: Vec<String>,
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// Per-job sidecar persisted beside the store: the exact
/// prompt material a resume needs, which the job ledger binds
/// only by digest. Written before execution (temp + rename);
/// the server-side search remains the authority if the
/// recorded prompt id is missing or stale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ComfySidecar {
    schema: String,
    job_id: String,
    backend: String,
    endpoint: String,
    prompt_id: Option<String>,
    material: ComfyImageMaterial,
}

fn sidecar_path(store: &JobStore, job_id: &str) -> PathBuf {
    let dir = store
        .ledger_path()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    dir.join("comfy").join(format!("{job_id}.json"))
}

fn write_sidecar(store: &JobStore, job_id: &str, sidecar: &ComfySidecar) {
    let path = sidecar_path(store, job_id);
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(bytes) = serde_json::to_vec_pretty(sidecar) else {
        return;
    };
    let temp = parent.join(format!(".{job_id}.tmp"));
    if std::fs::write(&temp, bytes).is_ok() {
        let _ = std::fs::rename(&temp, &path);
    }
}

fn load_sidecar(store: &JobStore, job_id: &str) -> Option<ComfySidecar> {
    let bytes = std::fs::read(sidecar_path(store, job_id)).ok()?;
    let sidecar: ComfySidecar = serde_json::from_slice(&bytes).ok()?;
    (sidecar.schema == COMFY_SIDECAR_SCHEMA && sidecar.job_id == job_id).then_some(sidecar)
}

/// The ComfyUI renderer: a [`RenderBackend`] over one adopted
/// endpoint. Stateful across one `execute` (and across resumes
/// through the sidecar): it remembers the prompt id it
/// submitted or adopted and never submits twice for one
/// intention — see the module reconciliation protocol.
#[derive(Debug)]
pub struct ComfyRenderer {
    config: ComfyConfig,
    material: ComfyImageMaterial,
    backend: String,
    sidecar: Option<PathBuf>,
    prompt_id: Option<String>,
    evidence: Option<ComfyEvidence>,
}

impl ComfyRenderer {
    /// Renderer for one material over `config`; no sidecar yet
    /// (the submit helper attaches one before executing).
    pub fn new(config: ComfyConfig, material: ComfyImageMaterial) -> Self {
        let backend = material.backend_name();
        Self {
            config,
            material,
            backend,
            sidecar: None,
            prompt_id: None,
            evidence: None,
        }
    }

    /// Evidence of the last successful render, if this instance
    /// rendered (a replayed completion leaves it `None`).
    pub fn evidence(&self) -> Option<&ComfyEvidence> {
        self.evidence.as_ref()
    }

    fn client(&self) -> HttpClient {
        HttpClient {
            authority: self.config.authority.clone(),
            timeout: self.config.request_timeout,
        }
    }
}

impl RenderBackend for ComfyRenderer {
    fn name(&self) -> &str {
        &self.backend
    }

    fn render(&mut self, input: &JobInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        let started = Instant::now();
        let params = ImageParams::from_job_input(input)?;
        self.material.validate()?;
        let graph = self.material.bind(params)?;
        let graph_canonical = canonical_json(&graph);
        let client_id = self.material.client_id(input);
        ctx.charge(1)?;
        let client = self.client();

        // Version-probed admission, before anything is submitted.
        let probe = probe_system_stats(&client)?;
        if !self.material.model.is_empty() {
            let catalog = fetch_checkpoint_names(&client)?;
            if !catalog.iter().any(|name| name == &self.material.model) {
                return Err(job_err(
                    COMFY_MODEL_MISSING,
                    format!(
                        "checkpoint \"{}\" is not in the server catalog ({} known); refusing to submit",
                        self.material.model,
                        catalog.len()
                    ),
                ));
            }
        }
        ctx.check().map_err(JobError::from)?;

        // Adopt-or-submit: search first, submit at most once.
        let mut adopted = false;
        if self.prompt_id.is_none() {
            match find_existing_prompt(&client, &client_id, &graph_canonical)? {
                Some(found) => {
                    self.prompt_id = Some(found);
                    adopted = true;
                }
                None => {
                    let prompt_id = self.submit_once(&client, &graph, &client_id)?;
                    self.prompt_id = Some(prompt_id);
                }
            }
        }
        let prompt_id = self.prompt_id.clone().expect("adopted or submitted");
        ctx.check().map_err(JobError::from)?;

        // Poll history (read-only retries only) until the
        // server finishes, the context cancels, or bounds end.
        // Every delivered output is measured (SAI-236); the
        // published artifact remains the first, as in SAI-225.
        let polled = self.poll_until_done(&client, &prompt_id, ctx, started)?;
        let reference = polled
            .outputs
            .first()
            .map(|named| named.reference.clone())
            .expect("poll outcome carries at least one output");
        ctx.check().map_err(JobError::from)?;

        let path = format!(
            "/view?filename={}&subfolder={}&type={}",
            percent_encode(&reference.filename),
            percent_encode(&reference.subfolder),
            percent_encode(&reference.kind)
        );
        let downloaded = client
            .request("GET", &path, None, MAX_IMAGE_BYTES)
            .map_err(|e| ambiguous(format!("downloading the finished prompt image failed ({}); it remains in server history for resume", e.message)))?;
        if downloaded.status != 200 {
            return Err(ambiguous(format!(
                "downloading the finished prompt image answered status {}; it remains in server history for resume",
                downloaded.status
            )));
        }
        let bytes = downloaded.body;
        ctx.charge_work(WorkUnits::result_bytes(bytes.len() as u64))?;
        self.evidence = Some(ComfyEvidence {
            endpoint: self.config.endpoint.clone(),
            server_version: probe.version,
            prompt_id,
            client_id,
            adopted_existing: adopted,
            workflow_digest: self.material.workflow_digest(),
            duration_ms: started.elapsed().as_millis() as u64,
            image_bytes: bytes.len() as u64,
            image_blake3: blake3_hex(&bytes),
            outputs: polled
                .outputs
                .iter()
                .map(|named| ComfyOutputEvidence {
                    node_id: named.node_id.clone(),
                    filename: named.reference.filename.clone(),
                    subfolder: named.reference.subfolder.clone(),
                    kind: named.reference.kind.clone(),
                })
                .collect(),
            poll_count: polled.polls,
            pending_polls: polled.pending_polls,
            server_reported_cached_nodes: polled.cached_nodes,
        });
        Ok(bytes)
    }
}

impl ComfyRenderer {
    /// The single submission of this intention. Outcomes:
    /// accepted prompt id; definitive rejection ([`COMFY_PROMPT_REJECTED`]);
    /// never-connected ([`COMFY_BACKEND_UNAVAILABLE`]); or
    /// ambiguous ([`OUTCOME_UNKNOWN`]) — never a silent resend.
    fn submit_once(
        &self,
        client: &HttpClient,
        graph: &Value,
        client_id: &str,
    ) -> Result<String, JobError> {
        let body = serde_json::json!({
            "prompt": graph,
            "client_id": client_id,
            "extra_data": {"client_id": client_id},
        });
        let bytes = serde_json::to_vec(&body).map_err(|e| {
            job_err(
                COMFY_INVALID_WORKFLOW,
                format!("bound workflow does not serialize: {e}"),
            )
        })?;
        match client.request("POST", "/prompt", Some(&bytes), MAX_JSON_BYTES) {
            Ok(response) if response.status == 400 => Err(job_err(
                COMFY_PROMPT_REJECTED,
                format!(
                    "server rejected the prompt graph: {}",
                    parse_json_body(&response.body)
                        .map(|v| excerpt(&v, 500))
                        .unwrap_or_else(|| "unreadable rejection body".to_string())
                ),
            )),
            Ok(response) if (200..300).contains(&response.status) => {
                let found = parse_json_body(&response.body).and_then(|v| {
                    v.get("prompt_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
                found.ok_or_else(|| {
                    ambiguous("server accepted /prompt without a prompt_id; reconciling by client id before any resend".to_string())
                })
            }
            Ok(response) => Err(ambiguous(format!(
                "/prompt answered status {}; the submission outcome is uncertain and reconciles by client id",
                response.status
            ))),
            Err(e) if e.kind == ErrKind::NotSent => Err(job_err(
                COMFY_BACKEND_UNAVAILABLE,
                format!(
                    "cannot reach ComfyUI to submit ({}); nothing was sent",
                    e.message
                ),
            )),
            Err(e) => Err(ambiguous(format!(
                "submission transport failed after writing ({}) for client id {client_id}; reconciling by search before any resend",
                e.message
            ))),
        }
    }

    /// Polls `GET /history/{prompt_id}` until success, server
    /// error, context cancellation, poll bound or repeated
    /// transport failure. GET failures retry (reads are safe);
    /// exhausting them is ambiguous, never a resubmission.
    /// Cancellation returns the context error and abandons the
    /// prompt untouched — no `/interrupt`, ever. Poll counts
    /// are measured outcome data (SAI-236), not cache proof.
    fn poll_until_done(
        &self,
        client: &HttpClient,
        prompt_id: &str,
        ctx: &OperationContext,
        started: Instant,
    ) -> Result<PollOutcome, JobError> {
        let mut failures: u32 = 0;
        let mut polls: u64 = 0;
        let mut pending_polls: u64 = 0;
        loop {
            ctx.check().map_err(JobError::from)?;
            if started.elapsed() > self.config.max_poll_elapsed {
                return Err(ambiguous(format!(
                    "polling prompt {prompt_id} exceeded the {} ms bound; it remains server-side and resumes by reconciliation",
                    self.config.max_poll_elapsed.as_millis()
                )));
            }
            match client.request(
                "GET",
                &format!("/history/{prompt_id}"),
                None,
                MAX_JSON_BYTES,
            ) {
                Ok(response) if response.status == 200 => {
                    failures = 0;
                    polls += 1;
                    let value = parse_json_body(&response.body).ok_or_else(|| {
                        ambiguous(format!("history for prompt {prompt_id} was not JSON"))
                    })?;
                    match parse_history(&value, prompt_id) {
                        HistoryVerdict::Pending => pending_polls += 1,
                        HistoryVerdict::Success {
                            outputs,
                            cached_nodes,
                        } => {
                            return Ok(PollOutcome {
                                outputs,
                                cached_nodes,
                                polls,
                                pending_polls,
                            });
                        }
                        HistoryVerdict::Failed(detail) => {
                            return Err(job_err(
                                COMFY_PROMPT_FAILED,
                                format!("prompt {prompt_id} failed: {detail}"),
                            ));
                        }
                    }
                }
                Ok(response) if response.status == 404 => {
                    failures = 0; // still queued: history lists finished prompts only
                    polls += 1;
                    pending_polls += 1;
                }
                Ok(response) => {
                    failures += 1;
                    if failures >= MAX_POLL_FAILURES {
                        return Err(ambiguous(format!(
                            "history polling for prompt {prompt_id} answered status {} repeatedly; reconciling before any resend",
                            response.status
                        )));
                    }
                }
                Err(e) => {
                    failures += 1;
                    if failures >= MAX_POLL_FAILURES {
                        return Err(ambiguous(format!(
                            "history polling for prompt {prompt_id} failed repeatedly ({}); reconciling before any resend",
                            e.message
                        )));
                    }
                }
            }
            // Interruptible poll sleep: cancellation lands within one slice.
            let slice = self.config.poll_interval.min(Duration::from_millis(10));
            let slept_until = Instant::now() + self.config.poll_interval;
            while Instant::now() < slept_until {
                ctx.check().map_err(JobError::from)?;
                std::thread::sleep(slice);
            }
        }
    }
}

/// Outcome of [`submit_and_execute`]: the submission record,
/// the execution receipt/handle, and comfy evidence when this
/// call rendered (a replayed completion carries none).
#[derive(Clone, Debug)]
pub struct ComfyOutcome {
    /// Whether the submission created the job now.
    pub created: bool,
    /// Execution outcome (view, receipt, handle, rendered flag).
    pub executed: crate::jobs::ExecuteOutcome,
    /// Server evidence when this call rendered the image.
    pub evidence: Option<ComfyEvidence>,
}

/// Submits (or idempotently replays) one image intention and
/// persists its sidecar, without executing. `job submit` with
/// a comfy backend uses this so a later resume reconstructs
/// the exact material; execution goes through
/// [`submit_and_execute`] or [`resume_execute`].
#[allow(clippy::too_many_arguments)]
pub fn submit_intention(
    store: &JobStore,
    grant: &JobGrant,
    date: &str,
    material: &ComfyImageMaterial,
    params: ImageParams,
    quota: crate::budget::Amount,
    expires_on: &str,
    idempotency_key: &str,
    config: &ComfyConfig,
) -> Result<SubmitOutcome, JobError> {
    material.validate()?;
    params.validate()?;
    let intention = material.intention(
        store.project_id(),
        grant.principal.clone(),
        idempotency_key,
        params,
        quota,
        expires_on,
    );
    let submitted = store.submit(&intention, grant, date)?;
    write_sidecar(
        store,
        &submitted.view.job_id,
        &ComfySidecar {
            schema: COMFY_SIDECAR_SCHEMA.to_string(),
            job_id: submitted.view.job_id.clone(),
            backend: intention.backend.clone(),
            endpoint: config.endpoint.clone(),
            prompt_id: None,
            material: material.clone(),
        },
    );
    Ok(submitted)
}

/// Submits (or idempotently replays) one image intention and
/// executes it through the adopted endpoint, reusing the
/// store's quota, grants, fencing and cancellation wholesale.
/// The sidecar is written before execution so a later process
/// resumes the exact material; the renderer attaches the
/// learned prompt id to it best-effort as it goes.
#[allow(clippy::too_many_arguments)]
pub fn submit_and_execute(
    store: &JobStore,
    grant: &JobGrant,
    date: &str,
    material: &ComfyImageMaterial,
    params: ImageParams,
    quota: crate::budget::Amount,
    expires_on: &str,
    idempotency_key: &str,
    config: ComfyConfig,
    ctx: &OperationContext,
    hook: &mut dyn FnMut(ExecPoint) -> Result<(), JobError>,
) -> Result<ComfyOutcome, JobError> {
    let submitted = submit_intention(
        store,
        grant,
        date,
        material,
        params,
        quota,
        expires_on,
        idempotency_key,
        &config,
    )?;
    let job_id = submitted.view.job_id.clone();
    let mut renderer = ComfyRenderer::new(config, material.clone());
    renderer.sidecar = Some(sidecar_path(store, &job_id));
    let executed = store.execute(&job_id, grant, &mut renderer, ctx, date, hook)?;
    // Best-effort: record the learned prompt id for a cheaper resume.
    if let (Some(path), Some(prompt_id)) = (&renderer.sidecar, &renderer.prompt_id)
        && let Ok(bytes) = std::fs::read(path)
        && let Ok(mut sidecar) = serde_json::from_slice::<ComfySidecar>(&bytes)
    {
        sidecar.prompt_id = Some(prompt_id.clone());
        if let Ok(out) = serde_json::to_vec_pretty(&sidecar) {
            let temp = path.with_extension("tmp");
            if std::fs::write(&temp, out).is_ok() {
                let _ = std::fs::rename(&temp, path);
            }
        }
    }
    Ok(ComfyOutcome {
        created: submitted.created,
        evidence: renderer.evidence().cloned(),
        executed,
    })
}

/// Resumes one comfy job from its sidecar (new process, same
/// store): reconstructs the exact material, seeds the learned
/// prompt id when present, and executes. The endpoint comes
/// from `config` (flag/env), falling back to nothing — the
/// sidecar's origin is kept as evidence of where it submitted,
/// but a moved server is the caller's explicit choice.
///
/// # Errors
/// [`COMFY_SIDECAR_MISSING`] when no sidecar names the exact
/// material; the job is left untouched rather than resubmitted
/// with invented prompt text.
pub fn resume_execute(
    store: &JobStore,
    job_id: &str,
    grant: &JobGrant,
    date: &str,
    config: ComfyConfig,
    ctx: &OperationContext,
    hook: &mut dyn FnMut(ExecPoint) -> Result<(), JobError>,
) -> Result<ComfyOutcome, JobError> {
    let sidecar = load_sidecar(store, job_id).ok_or_else(|| JobError {
        code: COMFY_SIDECAR_MISSING,
        message: format!(
            "job {job_id} has no comfy sidecar beside the store; resubmit via `media image` with the original flags instead of resending blindly"
        ),
        path: Some("job_id".to_string()),
    })?;
    let mut renderer = ComfyRenderer::new(config, sidecar.material.clone());
    renderer.sidecar = Some(sidecar_path(store, job_id));
    renderer.prompt_id = sidecar.prompt_id.clone();
    let executed = store.execute(job_id, grant, &mut renderer, ctx, date, hook)?;
    Ok(ComfyOutcome {
        created: false,
        evidence: renderer.evidence().cloned(),
        executed,
    })
}
