//! Headless ComfyUI image adapter over the existing job contract
//! (SAI-225, key M01 of Media 2026-12-23 v2; `decision-009`).
//!
//! ComfyUI stays an external Python process spoken to over its
//! local HTTP API; this module is only the execution adapter. It
//! adds no scheduler, tracker or frontend: work is submitted,
//! quoted, idempotently replayed, granted and cancelled through
//! [`crate::jobs`] exactly like the local render backends, and
//! this renderer plugs into [`crate::jobs::JobStore::execute`]
//! as a [`crate::jobs::RenderBackend`]. The store's SAI-221
//! watcher cancels the attempt's operation token when another
//! client cancels the job; the renderer consults that context
//! at every poll, so a cancelled job publishes nothing.
//!
//! **Adoption is read-only and local (AC5).** The endpoint
//! resolves from `--endpoint`, else `SAIAKERA_COMFY_ENDPOINT`,
//! else `http://127.0.0.1:8188`, and is restricted to loopback
//! HTTP (this adapter speaks no TLS): an existing ComfyUI is
//! probed with GETs and adopted as-is. Nothing installs,
//! spawns or mutates the server, so its absence cannot affect
//! the base installation: the probe reports
//! [`COMFY_BACKEND_UNAVAILABLE`] and every offline path keeps
//! working. Managed installation is P02/SAI-232, not this slice.
//!
//! **Legacy prompt/history API, version-probed.** The adapter
//! targets the long-stable queue surface — `GET /system_stats`
//! (version evidence), `GET /object_info` (checkpoint list),
//! `POST /prompt`, `GET /history/{id}`, `GET /queue`,
//! `GET /history`, `GET /view` — and validates every response
//! shape before trusting it ([`COMFY_INCOMPATIBLE`]). Progress
//! sockets are never authoritative. No upstream code is copied.
//!
//! **No blind retry after an ambiguous submit (AC3).** A
//! submission carries a deterministic `client_id` derived from
//! the bound intention (workflow digest, material fingerprint
//! and input digest), so the same job always presents the same
//! client id across processes. `render` first *searches* the
//! queue and history for that client id (or an identical
//! graph) and adopts a found prompt instead of submitting
//! again; only an absent prompt is submitted, exactly once.
//! A transport failure after the POST bytes were written, a
//! failed search, or an exhausted poll is
//! [`crate::jobs::OUTCOME_UNKNOWN`] (`comfy_submit_ambiguous`
//! in the message): the job stays `unknown`, counts against
//! the cap, and resumes by reconciling — never by resending.
//! Definitive outcomes stay definitive: unreachable before any
//! submission, a missing checkpoint and a `400` prompt
//! rejection fail the job terminally without any retry.
//!
//! **Scoped cancellation only.** The legacy API offers just
//! the global `POST /interrupt`, which would stop unrelated
//! work on a shared server, so this adapter never calls it
//! (nor `POST /free`). Cancelling a Saiakera job abandons
//! polling locally; the server prompt may finish into its own
//! history, unread and unpublished here. That is the isolation
//! AC3 requires: one job's cancel never touches another
//! client's prompt.
//!
//! **Identity.** The workflow template digest is the job's
//! `base_revision`; the backend name carries
//! `comfy-image-v1+wf-<16>-mt-<16>` (workflow and material
//! fingerprints, the SAI-214 precedent) so a changed prompt,
//! model or template is a different job while the input
//! digest proves the unchanged parameters. The declared
//! [`crate::jobs::RenderInput`] carries the image parameters
//! for this backend: `frame`=seed (therefore `0..=65535` in
//! v1, a stated limit of the shared input), `count`=steps,
//! `fps`=width, `end_cm`=height. Prompt material that cannot
//! live in the input (prompt and negative text, checkpoint
//! name, cfg) binds through the fingerprints above and is
//! persisted beside the store (the comfy sidecar) so a resume
//! in a new process reconstructs the exact intention instead
//! of inventing one.
//!
//! **Bounded catalog discovery (SAI-227, key M02).** The same
//! adopted endpoint is probed for its node/model catalog
//! (`GET /object_info`, byte- and node-bounded) and projected
//! through one pure snapshot type shared by the SDK, the CLI
//! (`media catalog search|describe`) and MCP
//! (`saiakera_discover` comfy fields): a search page or one
//! describe card, never the whole catalog in one answer. Each
//! snapshot carries a canonical catalog revision (blake3 of
//! the sorted-key document); a caller presenting an older
//! expected revision is refused [`COMFY_CATALOG_STALE`].
//! Presence axes stay separate per resource: `declared`
//! (approved built-in workflow or caller requirements),
//! `observed`/`installed` (the server catalogs it),
//! `obtainable` (already obtained; no obtain source is probed
//! in this slice), `compatible` (observed with a usable
//! shape), `verified` (always false here: catalog presence is
//! not an executed run; verification is a job receipt), and
//! `authorized` (only ids the caller explicitly authorized).
//! Unknown custom node/input/output types are preserved
//! verbatim, never mapped onto a closed enum.
//!
//! **Typed prompt validation (SAI-228, key M03).** A composed
//! ComfyUI API graph can be validated, without executing
//! anything, against the authoritative catalog snapshot it was
//! authored from: [`ComfyCatalogSnapshot::validate_prompt`]
//! (live form: [`validate_prompt_catalog`], CLI `media prompt
//! validate`) refuses a stale expected revision
//! ([`COMFY_PROMPT_STALE`]) and otherwise reports bounded
//! diagnostics — unknown nodes, missing required inputs,
//! dangling links and raw port-type mismatches are errors;
//! unknown input fields and dynamic (`{{saiakera.*}}` sentinel
//! or otherwise unresolved) values stay `unknown`, never
//! errors, and are preserved verbatim in the graph. The same
//! report emits the graph's declared node-package and model
//! requirements beside its workflow digest; a dependency the
//! snapshot cannot resolve stays `unknown`, never invented.
//! Graph-level `INT` values are exact `u64` JSON numbers: a
//! seed such as `2^64 - 1` validates digit for digit. That
//! does **not** widen the job contract — submitting through
//! [`ImageParams`] still binds the seed through the shared
//! job input (`frame`), whose v1 clock caps it at
//! `0..=65535` (`jobs.rs`); a graph with a larger seed
//! validates here but is refused at job submission until the
//! shared input grows a wider field. Validation never
//! submits, polls or executes (authoring stays execution-free).
use crate::jobs::{
    ExecPoint, JobError, JobGrant, JobIntention, JobStore, OUTCOME_UNKNOWN, RenderBackend,
    RenderInput, SubmitOutcome, input_digest,
};
use crate::operation::{OperationContext, WorkUnits};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Base backend name of the ComfyUI image renderer. Bound
/// names append `+wf-<16>-mt-<16>` fingerprints.
pub const COMFY_BACKEND_BASE: &str = "comfy-image-v1";
/// Schema of the read-only endpoint doctor report.
pub const COMFY_DOCTOR_SCHEMA: &str = "saiakera.comfy-doctor.v1";
/// Schema of the per-job comfy sidecar persisted beside the store.
pub const COMFY_SIDECAR_SCHEMA: &str = "saiakera.comfy-sidecar.v1";
/// Default local endpoint when neither flag nor env names one.
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8188";
/// Environment variable adopting an existing local endpoint.
pub const ENDPOINT_ENV: &str = "SAIAKERA_COMFY_ENDPOINT";
/// Cap on one custom workflow template file, in bytes.
pub const MAX_WORKFLOW_BYTES: usize = 1024 * 1024;
/// Cap on prompt or negative text, in bytes.
pub const MAX_PROMPT_BYTES: usize = 8 * 1024;
/// Cap on one downloaded image, in bytes.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Cap on one JSON response body (`/object_info` included).
pub const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
/// Cap on HTTP response head bytes.
const MAX_HEAD_BYTES: usize = 64 * 1024;
/// Consecutive history-poll transport failures tolerated before
/// the outcome is declared ambiguous (GETs are safe to retry;
/// the POST is never repeated).
const MAX_POLL_FAILURES: u32 = 10;

/// No ComfyUI answered the probe before any submission: the
/// backend is absent or down. The job fails terminally and no
/// prompt was ever sent (AC5).
pub const COMFY_BACKEND_UNAVAILABLE: &str = "comfy_backend_unavailable";
/// The endpoint answered but is not the expected ComfyUI API
/// shape (version-probed refusal before trusting it).
pub const COMFY_INCOMPATIBLE: &str = "comfy_incompatible_backend";
/// The endpoint transport is not protected loopback HTTP
/// (remote host, HTTPS, userinfo or a non-root path).
pub const COMFY_UNPROTECTED_TRANSPORT: &str = "comfy_unprotected_transport";
/// The declared checkpoint is not in the server's catalog;
/// refused before submission so no GPU work is queued.
pub const COMFY_MODEL_MISSING: &str = "comfy_model_missing";
/// The server rejected the prompt graph (`400` node errors):
/// definitive, the job fails and is never resent.
pub const COMFY_PROMPT_REJECTED: &str = "comfy_prompt_rejected";
/// The server finished the prompt with an execution error.
pub const COMFY_PROMPT_FAILED: &str = "comfy_prompt_failed";
/// The workflow template is malformed or keeps an unsubstituted
/// sentinel after binding; refused before submission.
pub const COMFY_INVALID_WORKFLOW: &str = "comfy_invalid_workflow";
/// Message prefix for ambiguous submissions, always carried
/// under [`OUTCOME_UNKNOWN`] so the job reconciles, not retries.
pub const COMFY_SUBMIT_AMBIGUOUS: &str = "comfy_submit_ambiguous";
/// A resume needs the job's comfy sidecar, which is absent:
/// the exact prompt material cannot be reconstructed, so
/// nothing is resubmitted blindly.
pub const COMFY_SIDECAR_MISSING: &str = "comfy_sidecar_missing";
/// SAI-227: the caller's expected catalog revision no longer
/// matches the observed snapshot; refetch before searching or
/// describing against the stale revision.
pub const COMFY_CATALOG_STALE: &str = "comfy_catalog_stale";
/// SAI-227: `/object_info` answered over the catalog byte or
/// node bound; the oversized document is refused, never
/// truncated into a partial catalog pretending to be whole.
pub const COMFY_CATALOG_OVERSIZED: &str = "comfy_catalog_oversized";
/// SAI-227: the endpoint answered `/system_stats` but has no
/// `/object_info` route (404): a catalog cannot be observed.
pub const COMFY_CATALOG_ENDPOINT_ABSENT: &str = "comfy_catalog_endpoint_absent";
/// SAI-227: the named node/model is declared or requested but
/// not observed in the current catalog snapshot.
pub const COMFY_NODE_UNAVAILABLE: &str = "comfy_node_unavailable";
/// SAI-227: a catalog request fell outside its stated bounds
/// (kind, query size or requirement list size).
pub const COMFY_INVALID_CATALOG_REQUEST: &str = "comfy_invalid_catalog_request";
/// SAI-227: diagnostic code for a required model the server
/// does not catalog.
pub const COMFY_DIAGNOSTIC_MODEL_MISSING: &str = "comfy_model_missing";
/// SAI-227: diagnostic code for a required node the server
/// does not catalog.
pub const COMFY_DIAGNOSTIC_NODE_UNAVAILABLE: &str = "comfy_node_unavailable";
/// SAI-227: diagnostic code for a required node package no
/// observed node declares as its `python_module`.
pub const COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING: &str = "comfy_node_package_missing";
/// SAI-228: the expected catalog revision presented for prompt
/// validation no longer matches the authoritative snapshot;
/// re-observe the catalog and re-author against its revision.
pub const COMFY_PROMPT_STALE: &str = "comfy_prompt_stale";
/// SAI-228: prompt diagnostic code for a graph node whose
/// class type the snapshot does not catalog.
pub const COMFY_PROMPT_UNKNOWN_NODE: &str = "comfy_prompt_unknown_node";
/// SAI-228: prompt diagnostic code for a missing required
/// input of an observed node.
pub const COMFY_PROMPT_MISSING_INPUT: &str = "comfy_prompt_missing_input";
/// SAI-228: prompt diagnostic code for a literal or link value
/// whose raw type disagrees with the observed input type.
pub const COMFY_PROMPT_TYPE_MISMATCH: &str = "comfy_prompt_type_mismatch";
/// SAI-228: prompt diagnostic code for a link naming a node
/// the graph does not contain, or an output index the target
/// node does not spell.
pub const COMFY_PROMPT_DANGLING: &str = "comfy_prompt_dangling_reference";
/// SAI-228: prompt diagnostic code (severity `unknown`, never
/// an error) for an input field the observed schema does not
/// spell; the field is preserved verbatim in the graph.
pub const COMFY_PROMPT_UNKNOWN_INPUT: &str = "comfy_prompt_unknown_input";
/// SAI-228: prompt diagnostic code (severity `unknown`, never
/// an error) for a dynamic value validation cannot resolve:
/// a `{{saiakera.*}}` sentinel, a link into an unobserved
/// node, or a server spec with no typed head.
pub const COMFY_PROMPT_UNRESOLVED: &str = "comfy_prompt_unresolved_dynamic";

fn job_err(code: &'static str, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
        path: None,
    }
}

fn ambiguous(detail: impl Into<String>) -> JobError {
    JobError {
        code: OUTCOME_UNKNOWN,
        message: format!("{COMFY_SUBMIT_AMBIGUOUS}: {}", detail.into()),
        path: None,
    }
}

/// Loopback HTTP endpoint of an existing ComfyUI, normalized
/// to `http://host:port`. Remote hosts, HTTPS (no TLS here),
/// userinfo and non-root paths are refused: adoption is a
/// local, read-only posture, never a credentialled hop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComfyConfig {
    /// Normalized origin, e.g. `http://127.0.0.1:8188`.
    pub endpoint: String,
    /// Authority (`host:port`) the socket connects to.
    pub authority: String,
    /// Per-request timeout (connect, write and read bounded).
    pub request_timeout: Duration,
    /// Delay between history polls while a prompt runs.
    pub poll_interval: Duration,
    /// Overall bound of one render's polling phase; expiry is
    /// ambiguous (`unknown`), never a server-side cancel.
    pub max_poll_elapsed: Duration,
}

impl ComfyConfig {
    /// Parses and validates a loopback HTTP endpoint with the
    /// default timeouts (10 s per request, 250 ms polls, 900 s
    /// polling bound).
    ///
    /// # Errors
    /// [`COMFY_UNPROTECTED_TRANSPORT`] for anything the local
    /// adoption posture refuses.
    pub fn new(endpoint: &str) -> Result<Self, JobError> {
        Self::with_timeouts(
            endpoint,
            Duration::from_secs(10),
            Duration::from_millis(250),
            Duration::from_secs(900),
        )
    }

    /// Like [`Self::new`] with explicit bounds (tests, CLI flags).
    ///
    /// # Errors
    /// [`COMFY_UNPROTECTED_TRANSPORT`] as [`Self::new`].
    pub fn with_timeouts(
        endpoint: &str,
        request_timeout: Duration,
        poll_interval: Duration,
        max_poll_elapsed: Duration,
    ) -> Result<Self, JobError> {
        let (authority, normalized) = parse_loopback_endpoint(endpoint)?;
        Ok(Self {
            endpoint: normalized,
            authority,
            request_timeout,
            poll_interval,
            max_poll_elapsed,
        })
    }

    /// The adopted endpoint: `SAIAKERA_COMFY_ENDPOINT` when set
    /// and valid, otherwise [`DEFAULT_ENDPOINT`]. An invalid
    /// env value is refused, never silently widened.
    ///
    /// # Errors
    /// [`COMFY_UNPROTECTED_TRANSPORT`] for an invalid env endpoint.
    pub fn adopted() -> Result<Self, JobError> {
        match std::env::var(ENDPOINT_ENV) {
            Ok(text) if !text.trim().is_empty() => Self::new(text.trim()),
            _ => Self::new(DEFAULT_ENDPOINT),
        }
    }
}

fn refuse_transport(detail: String) -> JobError {
    JobError {
        code: COMFY_UNPROTECTED_TRANSPORT,
        message: detail,
        path: Some("endpoint".to_string()),
    }
}

fn parse_loopback_endpoint(endpoint: &str) -> Result<(String, String), JobError> {
    let rest = endpoint
        .strip_prefix("http://")
        .ok_or_else(|| {
            refuse_transport(format!(
                "endpoint \"{endpoint}\" is not plain loopback HTTP (HTTPS and remote endpoints are unsupported by this adapter)"
            ))
        })?;
    if rest.contains('@') {
        return Err(refuse_transport(format!(
            "endpoint \"{endpoint}\" carries userinfo; adoption is credential-free"
        )));
    }
    let authority = rest.trim_end_matches('/');
    if authority.is_empty()
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
    {
        return Err(refuse_transport(format!(
            "endpoint \"{endpoint}\" must be an origin (http://host:port) with no path"
        )));
    }
    let (host, port) = split_authority(authority).ok_or_else(|| {
        refuse_transport(format!(
            "endpoint \"{endpoint}\" has no usable host:port authority"
        ))
    })?;
    if !is_loopback_host(host) {
        return Err(refuse_transport(format!(
            "endpoint host \"{host}\" is not loopback; only an existing local ComfyUI is adopted"
        )));
    }
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Ok((authority.clone(), format!("http://{authority}")))
}

fn split_authority(authority: &str) -> Option<(&str, u16)> {
    if let Some(inner) = authority.strip_prefix('[') {
        let (host, rest) = inner.split_once(']')?;
        let port = rest.strip_prefix(':')?.parse().ok()?;
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Some((host, port.parse().ok()?)),
        _ => Some((authority, 8188)),
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
        || host
            .strip_prefix("127.")
            .is_some_and(|tail| tail.split('.').all(|part| part.parse::<u8>().is_ok()))
}

/// Canonical JSON text: object keys sorted at every depth, so
/// digests do not depend on assembly or map ordering.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k.as_str()).unwrap_or_default(),
                        canonical_json(&map[*k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        other => other.to_string(),
    }
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Image parameters carried by the shared job input for this
/// backend: `frame`=seed, `count`=steps, `fps`=width,
/// `end_cm`=height (see the module docs for the seed bound).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageParams {
    /// KSampler seed (`0..=65535` in v1).
    pub seed: u32,
    /// Sampling steps (`1..=65535`).
    pub steps: u32,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
}

impl ImageParams {
    /// The shared job input carrying these parameters.
    pub fn to_input(self) -> RenderInput {
        RenderInput {
            frame: self.seed,
            count: self.steps,
            fps: self.width,
            end_cm: self.height,
        }
    }

    /// Reads the parameters back from a bound job input.
    ///
    /// # Errors
    /// [`crate::jobs::INVALID_INTENTION`] when a field cannot
    /// be an image parameter (zero steps or size).
    pub fn from_input(input: &RenderInput) -> Result<Self, JobError> {
        let params = Self {
            seed: input.frame,
            steps: input.count,
            width: input.fps,
            height: input.end_cm,
        };
        params.validate()?;
        Ok(params)
    }

    fn validate(self) -> Result<(), JobError> {
        let bad = |message: &str| JobError {
            code: crate::jobs::INVALID_INTENTION,
            message: message.to_string(),
            path: Some("comfy.params".to_string()),
        };
        if self.steps == 0 {
            return Err(bad("steps cannot be zero"));
        }
        if !(16..=8192).contains(&u32::from(self.width))
            || !(16..=8192).contains(&u32::from(self.height))
        {
            return Err(bad("width and height must be within 16..=8192 pixels"));
        }
        Ok(())
    }
}

/// Sentinel strings a workflow template binds at submission:
/// `{{saiakera.prompt}}`, `{{saiakera.negative}}`,
/// `{{saiakera.model}}`, `{{saiakera.seed}}`,
/// `{{saiakera.steps}}`, `{{saiakera.cfg}}`,
/// `{{saiakera.width}}`, `{{saiakera.height}}`. A value equal
/// to a sentinel is replaced whole (typed numbers stay
/// numbers); any sentinel left after binding refuses the
/// workflow before anything is submitted.
pub const SENTINELS: [&str; 8] = [
    "{{saiakera.prompt}}",
    "{{saiakera.negative}}",
    "{{saiakera.model}}",
    "{{saiakera.seed}}",
    "{{saiakera.steps}}",
    "{{saiakera.cfg}}",
    "{{saiakera.width}}",
    "{{saiakera.height}}",
];

/// The small approved built-in workflow: one checkpoint text-
/// to-image graph (load, encode positive/negative, sample,
/// decode, save) in ComfyUI API format, parameterized only
/// through the sentinels above. Model weights are never
/// bundled; `--model` names a checkpoint the server catalogs.
pub fn builtin_workflow() -> Value {
    serde_json::json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "{{saiakera.model}}"}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": "{{saiakera.width}}", "height": "{{saiakera.height}}", "batch_size": 1}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{saiakera.prompt}}", "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{saiakera.negative}}", "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {"seed": "{{saiakera.seed}}", "steps": "{{saiakera.steps}}", "cfg": "{{saiakera.cfg}}", "sampler_name": "euler", "scheduler": "normal", "denoise": 1.0, "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "saiakera", "images": ["8", 0]}}
    })
}

/// The exact prompt material one image intention binds: the
/// workflow template plus prompt texts, checkpoint name and
/// cfg. Parameter values (seed, steps, size) bind through the
/// job input instead. Serialized into the comfy sidecar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyImageMaterial {
    /// Workflow template in ComfyUI API format (sentinels allowed).
    pub workflow: Value,
    /// Positive prompt text.
    pub prompt: String,
    /// Negative prompt text (may be empty).
    pub negative_prompt: String,
    /// Checkpoint filename the template loads (may be empty
    /// only when the template names no `{{saiakera.model}}`).
    pub model: String,
    /// Classifier-free guidance scale.
    pub cfg: f64,
}

impl ComfyImageMaterial {
    /// Material over the built-in approved workflow.
    pub fn builtin(
        prompt: impl Into<String>,
        negative_prompt: impl Into<String>,
        model: impl Into<String>,
        cfg: f64,
    ) -> Self {
        Self {
            workflow: builtin_workflow(),
            prompt: prompt.into(),
            negative_prompt: negative_prompt.into(),
            model: model.into(),
            cfg,
        }
    }

    /// Validates template shape and material bounds before any
    /// identity is minted or byte submitted.
    ///
    /// # Errors
    /// [`COMFY_INVALID_WORKFLOW`] for a non-graph template,
    /// oversized texts or a template needing a model the
    /// material does not name.
    pub fn validate(&self) -> Result<(), JobError> {
        let bad = |message: String| JobError {
            code: COMFY_INVALID_WORKFLOW,
            message,
            path: Some("comfy.workflow".to_string()),
        };
        let Some(graph) = self.workflow.as_object() else {
            return Err(bad("workflow must be a JSON object of nodes".to_string()));
        };
        if graph.is_empty() || graph.len() > 512 {
            return Err(bad(format!(
                "workflow node count {} is outside 1..=512",
                graph.len()
            )));
        }
        for (id, node) in graph {
            let valid = node
                .as_object()
                .is_some_and(|n| n.get("class_type").is_some_and(Value::is_string));
            if !valid {
                return Err(bad(format!("workflow node \"{id}\" has no class_type")));
            }
        }
        if self.prompt.len() > MAX_PROMPT_BYTES || self.negative_prompt.len() > MAX_PROMPT_BYTES {
            return Err(bad(format!("prompt text exceeds {MAX_PROMPT_BYTES} bytes")));
        }
        if self.model.len() > 255 || self.model.chars().any(char::is_control) {
            return Err(bad(
                "model name is empty of path characters or too long".to_string()
            ));
        }
        let needs_model = canonical_json(&self.workflow).contains(SENTINELS[2]);
        if needs_model && self.model.is_empty() {
            return Err(bad(
                "workflow binds {{saiakera.model}} but no model was named".to_string(),
            ));
        }
        if !self.cfg.is_finite() || !(0.0..=100.0).contains(&self.cfg) {
            return Err(bad("cfg must be a finite value within 0..=100".to_string()));
        }
        Ok(())
    }

    /// Blake3 of the canonical template JSON: the workflow
    /// digest a job binds as its base revision.
    pub fn workflow_digest(&self) -> String {
        blake3_hex(canonical_json(&self.workflow).as_bytes())
    }

    /// Blake3 of the canonical material (template digest,
    /// texts, model, cfg bits): changing any prompt material
    /// changes the job identity through the backend name.
    pub fn fingerprint(&self) -> String {
        let canonical = serde_json::json!({
            "workflow_digest": self.workflow_digest(),
            "prompt": self.prompt,
            "negative_prompt": self.negative_prompt,
            "model": self.model,
            "cfg_bits": self.cfg.to_bits(),
        });
        blake3_hex(canonical_json(&canonical).as_bytes())
    }

    /// Bound backend name: base plus workflow/material
    /// fingerprint prefixes (the SAI-214 precedent, generalized
    /// to this backend's own material).
    pub fn backend_name(&self) -> String {
        format!(
            "{COMFY_BACKEND_BASE}+wf-{}-mt-{}",
            &self.workflow_digest()[..16],
            &self.fingerprint()[..16]
        )
    }

    /// Base revision binding the exact workflow template.
    pub fn base_revision(&self) -> String {
        format!("comfy-workflow-{}", self.workflow_digest())
    }

    /// Deterministic submission client id for one intention:
    /// same workflow, material and parameters always present
    /// the same id, which is what makes search-before-submit
    /// reconciliation possible across processes.
    pub fn client_id(&self, input: &RenderInput) -> String {
        blake3_hex(
            format!(
                "saiakera-comfy-v1:{}:{}:{}",
                self.workflow_digest(),
                self.fingerprint(),
                input_digest(input)
            )
            .as_bytes(),
        )
    }

    /// The concrete API graph: sentinels replaced by the bound
    /// prompt material and parameters, typed.
    ///
    /// # Errors
    /// [`COMFY_INVALID_WORKFLOW`] when a sentinel survives
    /// (unknown placeholder) — refused before submission.
    pub fn bind(&self, params: ImageParams) -> Result<Value, JobError> {
        fn walk(value: &Value, material: &ComfyImageMaterial, params: ImageParams) -> Value {
            match value {
                Value::String(text) => match text.as_str() {
                    "{{saiakera.prompt}}" => Value::String(material.prompt.clone()),
                    "{{saiakera.negative}}" => Value::String(material.negative_prompt.clone()),
                    "{{saiakera.model}}" => Value::String(material.model.clone()),
                    "{{saiakera.seed}}" => Value::Number(params.seed.into()),
                    "{{saiakera.steps}}" => Value::Number(params.steps.into()),
                    "{{saiakera.cfg}}" => serde_json::Number::from_f64(material.cfg)
                        .map_or(Value::Null, Value::Number),
                    "{{saiakera.width}}" => Value::Number(params.width.into()),
                    "{{saiakera.height}}" => Value::Number(params.height.into()),
                    _ => value.clone(),
                },
                Value::Array(items) => {
                    Value::Array(items.iter().map(|v| walk(v, material, params)).collect())
                }
                Value::Object(map) => Value::Object(
                    map.iter()
                        .map(|(k, v)| (k.clone(), walk(v, material, params)))
                        .collect(),
                ),
                other => other.clone(),
            }
        }
        let bound = walk(&self.workflow, self, params);
        if canonical_json(&bound).contains("{{saiakera.") {
            return Err(job_err(
                COMFY_INVALID_WORKFLOW,
                "workflow keeps an unbound saiakera sentinel after substitution",
            ));
        }
        Ok(bound)
    }

    /// Builds the exact job intention binding this material
    /// and parameters. Quota/expiry/key stay caller-declared;
    /// the store enforces cap unit, grants and idempotency.
    pub fn intention(
        &self,
        project_id: impl Into<String>,
        owner: impl Into<String>,
        idempotency_key: impl Into<String>,
        params: ImageParams,
        quota: crate::budget::Amount,
        expires_on: impl Into<String>,
    ) -> JobIntention {
        JobIntention {
            project_id: project_id.into(),
            owner: owner.into(),
            idempotency_key: idempotency_key.into(),
            base_revision: self.base_revision(),
            backend: self.backend_name(),
            input: params.to_input(),
            input_digest: input_digest(&params.to_input()),
            quota,
            expires_on: expires_on.into(),
        }
    }
}

/// Alias so tests can mint expectations without the long path.
pub fn is_comfy_backend(backend: &str) -> bool {
    backend == COMFY_BACKEND_BASE || backend.starts_with(&format!("{COMFY_BACKEND_BASE}+"))
}

// ---------------------------------------------------------------------------
// Minimal bounded HTTP/1.1 client over std sockets (no new dependency,
// mirroring the sandbox adapter's posture): loopback only via
// [`ComfyConfig`], `Connection: close`, one absolute deadline per
// request, response head and body capped while reading. Transport
// errors are classified by *when* they happened: [`ErrKind::NotSent`]
// (connect failed, nothing was written — definitively no submission)
// versus [`ErrKind::Ambiguous`] (bytes may have reached the server —
// the outcome is unknown and must reconcile, never blind-retry).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErrKind {
    NotSent,
    Ambiguous,
    /// SAI-227: the response exceeded its declared byte bound
    /// before any body was trusted (bounded refusal, distinct
    /// from a transport failure for catalog diagnostics).
    Oversized,
}

#[derive(Debug)]
struct HttpError {
    kind: ErrKind,
    message: String,
}

impl HttpError {
    fn not_sent(message: impl Into<String>) -> Self {
        Self {
            kind: ErrKind::NotSent,
            message: message.into(),
        }
    }
    fn ambiguous(message: impl Into<String>) -> Self {
        Self {
            kind: ErrKind::Ambiguous,
            message: message.into(),
        }
    }

    fn oversized(message: impl Into<String>) -> Self {
        Self {
            kind: ErrKind::Oversized,
            message: message.into(),
        }
    }
}

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

struct HttpClient {
    authority: String,
    timeout: Duration,
}

impl HttpClient {
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        max_body: usize,
    ) -> Result<HttpResponse, HttpError> {
        let addr = self
            .authority
            .to_socket_addrs()
            .map_err(|e| HttpError::not_sent(format!("cannot resolve {}: {e}", self.authority)))?
            .next()
            .ok_or_else(|| {
                HttpError::not_sent(format!("{} resolves to no address", self.authority))
            })?;
        let mut stream = TcpStream::connect_timeout(&addr, self.timeout).map_err(|e| {
            HttpError::not_sent(format!("cannot connect to {}: {e}", self.authority))
        })?;
        let _ = stream.set_nodelay(true);
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: application/json, image/*\r\n",
            self.authority
        );
        if let Some(bytes) = body {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                bytes.len()
            ));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).map_err(|e| {
            HttpError::ambiguous(format!(
                "writing the request head to {} failed ({e}); the server may have received it",
                self.authority
            ))
        })?;
        if let Some(bytes) = body {
            stream.write_all(bytes).map_err(|e| {
                HttpError::ambiguous(format!(
                    "writing the request body to {} failed ({e}); the server may have received it",
                    self.authority
                ))
            })?;
        }
        let _ = stream.flush();
        self.read_response(&mut stream, max_body)
    }

    fn read_response(
        &self,
        stream: &mut TcpStream,
        max_body: usize,
    ) -> Result<HttpResponse, HttpError> {
        let _ = stream.set_read_timeout(Some(self.timeout.min(Duration::from_millis(250))));
        let deadline = Instant::now() + self.timeout;
        let hard_cap = MAX_HEAD_BYTES + max_body + 64 * 1024;
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(done) = try_parse(&buffer, max_body, false) {
                return done;
            }
            if buffer.len() > hard_cap {
                return Err(HttpError::oversized(format!(
                    "response from {} exceeds the {max_body}-byte bound",
                    self.authority
                )));
            }
            match stream.read(&mut chunk) {
                Ok(0) => {
                    return try_parse(&buffer, max_body, true).unwrap_or_else(|| {
                        Err(HttpError::ambiguous(format!(
                            "connection to {} closed before a complete response arrived",
                            self.authority
                        )))
                    });
                }
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if let Some(done) = try_parse(&buffer, max_body, false) {
                        return done;
                    }
                    if Instant::now() >= deadline {
                        return Err(HttpError::ambiguous(format!(
                            "request to {} exceeded its {} ms bound before a complete response arrived",
                            self.authority,
                            self.timeout.as_millis()
                        )));
                    }
                }
                Err(e) => {
                    if let Some(done) = try_parse(&buffer, max_body, false) {
                        return done;
                    }
                    return Err(HttpError::ambiguous(format!(
                        "reading from {} failed ({e})",
                        self.authority
                    )));
                }
            }
        }
    }
}

/// Incremental response completeness: `Some` once the head is
/// parsed and the framed body is whole (or, at EOF, the close-
/// delimited body ended). `None` means "keep reading".
fn try_parse(buffer: &[u8], max_body: usize, eof: bool) -> Option<Result<HttpResponse, HttpError>> {
    let head_end = find_head_end(buffer)?;
    if head_end > MAX_HEAD_BYTES {
        return Some(Err(HttpError::oversized("response head exceeds its bound")));
    }
    let head = String::from_utf8_lossy(&buffer[..head_end]);
    let mut lines = head.lines();
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let rest = &buffer[head_end + 4..];
    if chunked {
        return match decode_chunked(rest, max_body) {
            ChunkOutcome::Complete(body) => Some(Ok(HttpResponse { status, body })),
            ChunkOutcome::Malformed(msg) => {
                if msg.contains("exceeds") {
                    return Some(Err(HttpError::oversized(msg)));
                }
                Some(Err(HttpError::ambiguous(msg)))
            }
            ChunkOutcome::Incomplete if eof => Some(Err(HttpError::ambiguous(
                "chunked response ended before its terminal chunk",
            ))),
            ChunkOutcome::Incomplete => None,
        };
    }
    match length {
        Some(len) => {
            if len > max_body {
                return Some(Err(HttpError::oversized(format!(
                    "response body of {len} bytes exceeds the {max_body}-byte bound"
                ))));
            }
            (rest.len() >= len).then(|| {
                Ok(HttpResponse {
                    status,
                    body: rest[..len].to_vec(),
                })
            })
        }
        None => eof.then(|| {
            if rest.len() > max_body {
                Err(HttpError::oversized(format!(
                    "response body exceeds the {max_body}-byte bound"
                )))
            } else {
                Ok(HttpResponse {
                    status,
                    body: rest.to_vec(),
                })
            }
        }),
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|w| w == b"\r\n\r\n")
}

enum ChunkOutcome {
    Complete(Vec<u8>),
    Incomplete,
    Malformed(String),
}

fn decode_chunked(rest: &[u8], max_body: usize) -> ChunkOutcome {
    let mut body: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(line_end) = rest[pos..].windows(2).position(|w| w == b"\r\n") else {
            return ChunkOutcome::Incomplete;
        };
        let size_text = String::from_utf8_lossy(&rest[pos..pos + line_end]);
        let size_hex = size_text.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            return ChunkOutcome::Malformed(format!("malformed chunk size \"{size_hex}\""));
        };
        pos += line_end + 2;
        if size == 0 {
            // Optional trailers end with an empty line.
            if rest[pos..].windows(2).any(|w| w == b"\r\n") || rest.len() == pos {
                return ChunkOutcome::Complete(body);
            }
            return ChunkOutcome::Incomplete;
        }
        if body.len() + size > max_body {
            return ChunkOutcome::Malformed(format!(
                "response body exceeds the {max_body}-byte bound"
            ));
        }
        if rest.len() < pos + size + 2 {
            return ChunkOutcome::Incomplete;
        }
        body.extend_from_slice(&rest[pos..pos + size]);
        pos += size + 2; // payload + trailing CRLF
    }
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn parse_json_body(body: &[u8]) -> Option<Value> {
    serde_json::from_slice(body).ok()
}

/// One image reference inside a completed server output.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ImageRef {
    filename: String,
    subfolder: String,
    kind: String,
}

/// Observed server facts from `GET /system_stats` (version evidence).
#[derive(Debug)]
struct ServerProbe {
    version: String,
    os: String,
    devices: Vec<String>,
}

fn probe_system_stats(client: &HttpClient) -> Result<ServerProbe, JobError> {
    let response = client
        .request("GET", "/system_stats", None, MAX_JSON_BYTES)
        .map_err(|e| {
            job_err(
                COMFY_BACKEND_UNAVAILABLE,
                format!(
                    "no ComfyUI answered /system_stats ({}): {}",
                    client.authority, e.message
                ),
            )
        })?;
    if response.status == 404 {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            format!(
                "{} answered /system_stats with 404; this is not a ComfyUI server",
                client.authority
            ),
        ));
    }
    if response.status != 200 {
        return Err(job_err(
            COMFY_BACKEND_UNAVAILABLE,
            format!(
                "/system_stats answered status {} instead of a probe document",
                response.status
            ),
        ));
    }
    let value = parse_json_body(&response.body)
        .ok_or_else(|| job_err(COMFY_INCOMPATIBLE, "/system_stats did not return JSON"))?;
    let system = value.get("system");
    let devices_raw = value.get("devices").and_then(Value::as_array);
    if system.is_none() && devices_raw.is_none() {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            "/system_stats JSON carries neither system nor devices; refusing to treat it as ComfyUI",
        ));
    }
    let pick = |key: &str| -> String {
        system
            .and_then(|s| s.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| "unknown".to_string())
    };
    let version = {
        let v = pick("comfyui_version");
        if v == "unknown" { pick("version") } else { v }
    };
    let devices = devices_raw
        .map(|items| {
            items
                .iter()
                .filter_map(|d| d.get("name").and_then(Value::as_str).map(str::to_string))
                .take(16)
                .collect()
        })
        .unwrap_or_default();
    Ok(ServerProbe {
        version,
        os: pick("os"),
        devices,
    })
}

fn fetch_checkpoint_names(client: &HttpClient) -> Result<Vec<String>, JobError> {
    let response = client
        .request("GET", "/object_info", None, MAX_JSON_BYTES)
        .map_err(|e| {
            job_err(
                COMFY_BACKEND_UNAVAILABLE,
                format!(
                    "no ComfyUI answered /object_info ({}): {}",
                    client.authority, e.message
                ),
            )
        })?;
    if response.status != 200 {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            format!(
                "/object_info answered status {} instead of the node catalog",
                response.status
            ),
        ));
    }
    let value = parse_json_body(&response.body)
        .ok_or_else(|| job_err(COMFY_INCOMPATIBLE, "/object_info did not return JSON"))?;
    let mut names: Vec<String> = Vec::new();
    let required = value
        .get("CheckpointLoaderSimple")
        .and_then(|n| n.get("input"))
        .and_then(|i| i.get("required"));
    if let Some(list) = required
        .and_then(|r| r.get("ckpt_name"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_array)
    {
        names = list
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
    }
    names.sort();
    names.dedup();
    Ok(names)
}

#[derive(Debug)]
enum HistoryVerdict {
    Pending,
    Success(ImageRef),
    Failed(String),
}

fn excerpt(value: &Value, budget: usize) -> String {
    let text = canonical_json(value);
    text.chars().take(budget).collect()
}

fn parse_history(body: &Value, prompt_id: &str) -> HistoryVerdict {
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
    if let Some(outputs) = entry.get("outputs").and_then(Value::as_object) {
        for node_output in outputs.values() {
            if let Some(images) = node_output.get("images").and_then(Value::as_array) {
                for image in images {
                    if let Some(filename) = image.get("filename").and_then(Value::as_str) {
                        return HistoryVerdict::Success(ImageRef {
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
                        });
                    }
                }
            }
        }
    }
    HistoryVerdict::Failed(
        "server marked the prompt complete but published no image output".to_string(),
    )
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

/// Read-only verdict over one adopted endpoint (AC5): GET
/// probes only, never a submission. Absence is a finding in
/// the report (`available=false`), not an error — the base
/// installation is unaffected either way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyDoctorReport {
    /// Report schema (`saiakera.comfy-doctor.v1`).
    pub schema: String,
    /// Adopted origin that was probed.
    pub endpoint: String,
    /// Whether a compatible ComfyUI answered.
    pub available: bool,
    /// `available`, `unavailable` or `incompatible`.
    pub status: String,
    /// Stable refusal code when not available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Observed server version (`unknown` when unreported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    /// Observed server operating system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_os: Option<String>,
    /// Observed device names.
    pub devices: Vec<String>,
    /// Checkpoint filenames the server catalogs (bounded list).
    pub checkpoints: Vec<String>,
    /// Whole probe duration in milliseconds.
    pub duration_ms: u64,
}

/// Probes `config`'s endpoint read-only and reports the verdict.
pub fn doctor(config: &ComfyConfig) -> ComfyDoctorReport {
    let started = Instant::now();
    let client = HttpClient {
        authority: config.authority.clone(),
        timeout: config.request_timeout,
    };
    let base = ComfyDoctorReport {
        schema: COMFY_DOCTOR_SCHEMA.to_string(),
        endpoint: config.endpoint.clone(),
        available: false,
        status: "unavailable".to_string(),
        code: None,
        server_version: None,
        server_os: None,
        devices: Vec::new(),
        checkpoints: Vec::new(),
        duration_ms: 0,
    };
    match probe_system_stats(&client) {
        Ok(probe) => {
            let checkpoints = fetch_checkpoint_names(&client).unwrap_or_default();
            ComfyDoctorReport {
                available: true,
                status: "available".to_string(),
                server_version: Some(probe.version),
                server_os: Some(probe.os),
                devices: probe.devices,
                checkpoints: checkpoints.into_iter().take(256).collect(),
                ..base
            }
        }
        Err(e) => ComfyDoctorReport {
            status: if e.code == COMFY_INCOMPATIBLE {
                "incompatible".to_string()
            } else {
                "unavailable".to_string()
            },
            code: Some(e.code.to_string()),
            ..base
        },
    }
    .with_duration(started)
}

impl ComfyDoctorReport {
    fn with_duration(mut self, started: Instant) -> Self {
        self.duration_ms = started.elapsed().as_millis() as u64;
        self
    }
}

// ---------------------------------------------------------------------------
// SAI-227: bounded Comfy catalog discovery over one pure snapshot.
// The legacy API offers no paginated catalog endpoint (probed
// surface, SAI-225), so one bounded `/object_info` fetch is
// projected size-first: search returns one page, describe one
// resource. The consumer never receives the whole catalog in
// one answer; the server document itself stays bounded by
// MAX_CATALOG_BYTES / MAX_CATALOG_NODES and is refused whole
// when oversized, never truncated into a partial catalog.

/// Schema of a paginated catalog search report.
pub const COMFY_CATALOG_SEARCH_SCHEMA: &str = "saiakera.comfy-catalog-search.v1";
/// Schema of a one-resource catalog describe report.
pub const COMFY_CATALOG_DESCRIBE_SCHEMA: &str = "saiakera.comfy-catalog-describe.v1";
/// Byte bound of one `/object_info` catalog document.
pub const MAX_CATALOG_BYTES: usize = MAX_JSON_BYTES;
/// Maximum nodes in one accepted catalog snapshot.
pub const MAX_CATALOG_NODES: usize = 8192;
/// Maximum entries in one search page.
pub const MAX_CATALOG_PAGE: usize = 50;
/// Default entries in one search page (`limit: 0` means this).
pub const DEFAULT_CATALOG_PAGE: usize = 20;
/// Maximum query bytes in one catalog search.
pub const MAX_CATALOG_QUERY_BYTES: usize = 256;
/// Maximum caller requirement/authorization entries.
pub const MAX_CATALOG_REQUIREMENTS: usize = 64;
/// Maximum inputs spelled out in one describe card.
pub const MAX_CATALOG_DESCRIBE_INPUTS: usize = 128;
/// Maximum list values spelled out for one input.
pub const MAX_CATALOG_VALUES: usize = 64;
/// Maximum diagnostics in one catalog report.
pub const MAX_CATALOG_DIAGNOSTICS: usize = 64;

/// Caller-declared requirements and authorizations a catalog
/// projection is judged against (SAI-227). `declared` in a
/// report means the approved built-in workflow or one of
/// these lists names the resource; `authorized` means only
/// this list names it. Missing requirements become bounded
/// diagnostics, never silent omissions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogOptions {
    /// Revision from an earlier snapshot; a mismatch is
    /// [`COMFY_CATALOG_STALE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// Model filenames the caller requires to be installed.
    #[serde(default)]
    pub required_models: Vec<String>,
    /// Node class types the caller requires to be installed.
    #[serde(default)]
    pub required_nodes: Vec<String>,
    /// Node packages (a node's `python_module` prefix) the
    /// caller requires at least one observed node to declare.
    #[serde(default)]
    pub required_node_packages: Vec<String>,
    /// Resource ids (node class or model filename) the caller
    /// authorizes. Presence alone never authorizes.
    #[serde(default)]
    pub authorized: Vec<String>,
}

/// One bounded search request: case-insensitive substring over
/// node id/display/category/module/output types or model
/// filename, one kind filter, offset pagination.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogSearchRequest {
    /// Substring query (empty matches everything, paginated).
    #[serde(default)]
    pub query: String,
    /// `"node"`, `"model"` or absent for both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Page size; `0` means [`DEFAULT_CATALOG_PAGE`], values
    /// over [`MAX_CATALOG_PAGE`] clamp to it (echoed back).
    #[serde(default)]
    pub limit: usize,
    /// Offset into the deterministic (id-sorted) match order.
    #[serde(default)]
    pub offset: usize,
}

/// One bounded requirements diagnostic: a declared model,
/// node or node package the observation does not satisfy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogDiagnostic {
    /// Stable code (`comfy_model_missing`,
    /// `comfy_node_unavailable` or
    /// `comfy_node_package_missing`).
    pub code: String,
    /// Resource kind (`model`, `node` or `node_package`).
    pub kind: String,
    /// Bounded required name the diagnostic is about.
    pub name: String,
    /// One-line English explanation.
    pub message: String,
}

/// Presence axes of one catalog resource, kept separate so
/// no axis implies another (SAI-227 AC2/AC5): declared is
/// not observed, installed is not verified, and presence is
/// not authorization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogFlags {
    /// Approved built-in workflow or caller requirements
    /// name this resource.
    pub declared: bool,
    /// The observed snapshot catalogs this resource.
    pub observed: bool,
    /// Installed on the server (equals `observed` here: the
    /// catalog is the installation evidence available).
    pub installed: bool,
    /// Obtainable from here: already obtained when installed;
    /// a missing resource reports false because this slice
    /// probes no obtain source.
    pub obtainable: bool,
    /// Observed with a usable shape (node: input object and
    /// output list; model: listed by an observed loader).
    pub compatible: bool,
    /// Execution-verified. Catalog discovery never sets this:
    /// verification is a `media image` job receipt, not
    /// presence in `/object_info`.
    pub verified: bool,
    /// The caller explicitly authorized this exact id.
    pub authorized: bool,
    /// Part of the approved built-in workflow (for nodes).
    pub known: bool,
    /// Outside the approved built-in workflow. Custom types
    /// are preserved verbatim regardless of this flag.
    pub custom: bool,
}

/// One compact search result row: identity, kind and the
/// separated presence axes, with no input detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogEntry {
    /// Node class type or model filename, verbatim.
    pub id: String,
    /// `"node"` or `"model"`.
    pub kind: String,
    /// Server display name (nodes; models repeat the id).
    pub display_name: String,
    /// Server category (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// Server `python_module` (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub python_module: String,
    /// Raw output type strings, verbatim (bounded).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_types: Vec<String>,
    /// Separated presence axes of this resource.
    pub flags: ComfyCatalogFlags,
}

/// Paginated catalog search result over one snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogSearchReport {
    /// Report schema (`saiakera.comfy-catalog-search.v1`).
    pub schema: String,
    /// Observed origin for live reports; absent for a pure
    /// snapshot projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Canonical catalog revision of the snapshot searched.
    pub catalog_revision: String,
    /// Echoed query.
    pub query: String,
    /// Echoed kind filter, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Effective page size applied (the caller's is clamped
    /// to [`MAX_CATALOG_PAGE`]).
    pub limit: usize,
    /// Effective offset applied.
    pub offset: usize,
    /// Total matches before pagination.
    pub total_matches: usize,
    /// Nodes in the observed snapshot.
    pub node_count: usize,
    /// Models in the observed snapshot.
    pub model_count: usize,
    /// This page, in deterministic id order.
    pub entries: Vec<ComfyCatalogEntry>,
    /// Offset of the next page, when more matches remain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    /// Bounded missing-requirement diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyCatalogDiagnostic>,
}

/// One describe input: name, section, and the raw server
/// type string preserved verbatim (unknown custom types
/// included), plus bounded list values when the server
/// spells a choice list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogInput {
    /// Input name, verbatim.
    pub name: String,
    /// `"required"` or `"optional"`.
    pub section: String,
    /// Raw type string, verbatim (`"list"` when the server
    /// spells the type as a value list).
    #[serde(rename = "type")]
    pub input_type: String,
    /// Bounded choice values, when spelled by the server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// Total choice values the server spells.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub values_total: usize,
    /// Whether `values` was truncated to its bound.
    #[serde(default, skip_serializing_if = "is_false")]
    pub values_truncated: bool,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One describe output: optional name and raw type string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogOutput {
    /// Server output name, when spelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Raw output type string, verbatim.
    #[serde(rename = "type")]
    pub output_type: String,
}

/// One-resource catalog describe card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyCatalogDescribeReport {
    /// Report schema (`saiakera.comfy-catalog-describe.v1`).
    pub schema: String,
    /// Observed origin for live reports; absent for a pure
    /// snapshot projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Canonical catalog revision of the snapshot described.
    pub catalog_revision: String,
    /// Node class type or model filename, verbatim.
    pub id: String,
    /// `"node"` or `"model"`.
    pub kind: String,
    /// Server display name.
    pub display_name: String,
    /// Server description, truncated to 512 characters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Server category (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    /// Server `python_module` (nodes; empty for models).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub python_module: String,
    /// Whether the node is an output node (models: false).
    pub output_node: bool,
    /// Separated presence axes of this resource.
    pub flags: ComfyCatalogFlags,
    /// Node inputs with raw types preserved (models: empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ComfyCatalogInput>,
    /// Node outputs with raw types preserved (models: empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<ComfyCatalogOutput>,
    /// Loader nodes listing this model (models only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loader_nodes: Vec<String>,
    /// Bounded missing-requirement diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyCatalogDiagnostic>,
}

/// One observed node definition, projected from its raw
/// `/object_info` entry. Raw type strings stay on the entry
/// until describe spells them; search only needs identity.
#[derive(Clone, Debug)]
struct CatalogNode {
    raw: Value,
    display_name: String,
    category: String,
    python_module: String,
    output_types: Vec<String>,
    compatible: bool,
}

/// A pinned, pure catalog snapshot: the one projection every
/// transport (SDK library, CLI, MCP) searches and describes
/// identically. Built from an `/object_info` document value;
/// the live fetch is [`fetch_catalog_snapshot`].
#[derive(Clone, Debug)]
pub struct ComfyCatalogSnapshot {
    revision: String,
    endpoint: Option<String>,
    nodes: std::collections::BTreeMap<String, CatalogNode>,
    /// Model filename -> sorted loader node ids listing it.
    models: std::collections::BTreeMap<String, Vec<String>>,
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn raw_string_list(value: Option<&Value>, cap: usize) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(cap)
                .filter_map(|item| {
                    item.as_str()
                        .map(|text| truncate_chars(text, 128))
                        .or_else(|| Some(truncate_chars(&canonical_json(item), 128)))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn node_output_types(raw: &Value) -> Vec<String> {
    raw_string_list(raw.get("output"), 16)
}

fn node_shape_compatible(raw: &Value) -> bool {
    raw.get("input").is_some_and(Value::is_object) && raw.get("output").is_some_and(Value::is_array)
}

/// Filename suffixes collected as models from server choice
/// lists. Deliberately a file-shape heuristic, not a loader
/// registry: any node's list-valued input may catalog models.
const MODEL_SUFFIXES: [&str; 7] = [
    ".safetensors",
    ".ckpt",
    ".gguf",
    ".pt",
    ".pth",
    ".bin",
    ".onnx",
];

fn list_values_of_input(spec: &Value) -> Vec<String> {
    let Some(items) = spec
        .as_array()
        .and_then(|cells| cells.first())
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

fn collect_models(
    nodes: &std::collections::BTreeMap<String, CatalogNode>,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut models: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for (node_id, node) in nodes {
        let Some(input) = node.raw.get("input").and_then(Value::as_object) else {
            continue;
        };
        for section in input.values() {
            let Some(section) = section.as_object() else {
                continue;
            };
            for spec in section.values() {
                for name in list_values_of_input(spec) {
                    let lower = name.to_ascii_lowercase();
                    if MODEL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
                        && name.len() <= 255
                        && !name.chars().any(char::is_control)
                    {
                        let loaders = models.entry(name).or_default();
                        if !loaders.contains(node_id) {
                            loaders.push(node_id.clone());
                        }
                    }
                }
            }
        }
    }
    models
}

/// Node class types the approved built-in workflow declares,
/// derived from its template (the single source, no second list).
fn builtin_workflow_node_types() -> Vec<String> {
    let mut types: Vec<String> = builtin_workflow()
        .as_object()
        .map(|graph| {
            graph
                .values()
                .filter_map(|node| node.get("class_type").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    types.sort();
    types.dedup();
    types
}

fn invalid_catalog_request(message: impl Into<String>) -> JobError {
    job_err(COMFY_INVALID_CATALOG_REQUEST, message)
}

fn validate_catalog_options(options: &ComfyCatalogOptions) -> Result<(), JobError> {
    for (field, list) in [
        ("required_models", &options.required_models),
        ("required_nodes", &options.required_nodes),
        ("required_node_packages", &options.required_node_packages),
        ("authorized", &options.authorized),
    ] {
        if list.len() > MAX_CATALOG_REQUIREMENTS {
            return Err(invalid_catalog_request(format!(
                "{field} has {} entries, over the {MAX_CATALOG_REQUIREMENTS}-entry bound",
                list.len()
            )));
        }
        for entry in list {
            if entry.is_empty() || entry.len() > 255 || entry.chars().any(char::is_control) {
                return Err(invalid_catalog_request(format!(
                    "{field} entry is empty, over 255 bytes, or carries control characters"
                )));
            }
        }
    }
    if let Some(expected) = &options.expected_revision
        && expected.len() > 128
    {
        return Err(invalid_catalog_request(
            "expected_revision exceeds 128 bytes",
        ));
    }
    Ok(())
}

impl ComfyCatalogSnapshot {
    /// Builds a pinned snapshot from one `/object_info`
    /// document value (the exact JSON object the server
    /// answered). The revision is the blake3 of its canonical
    /// (key-sorted) encoding, so key order never matters.
    ///
    /// # Errors
    /// [`COMFY_INCOMPATIBLE`] when the document is not a JSON
    /// object; [`COMFY_CATALOG_OVERSIZED`] when it catalogs
    /// more than [`MAX_CATALOG_NODES`] nodes.
    pub fn from_object_info(document: &Value) -> Result<Self, JobError> {
        let Some(entries) = document.as_object() else {
            return Err(job_err(
                COMFY_INCOMPATIBLE,
                "/object_info did not return a node catalog object",
            ));
        };
        if entries.len() > MAX_CATALOG_NODES {
            return Err(job_err(
                COMFY_CATALOG_OVERSIZED,
                format!(
                    "/object_info catalogs {} nodes, over the {MAX_CATALOG_NODES}-node bound",
                    entries.len()
                ),
            ));
        }
        let mut nodes: std::collections::BTreeMap<String, CatalogNode> =
            std::collections::BTreeMap::new();
        for (id, raw) in entries {
            nodes.insert(
                id.clone(),
                CatalogNode {
                    display_name: raw
                        .get("display_name")
                        .and_then(Value::as_str)
                        .map(|text| truncate_chars(text, 255))
                        .unwrap_or_else(|| truncate_chars(id, 255)),
                    category: raw
                        .get("category")
                        .and_then(Value::as_str)
                        .map(|text| truncate_chars(text, 255))
                        .unwrap_or_default(),
                    python_module: raw
                        .get("python_module")
                        .and_then(Value::as_str)
                        .map(|text| truncate_chars(text, 255))
                        .unwrap_or_default(),
                    output_types: node_output_types(raw),
                    compatible: node_shape_compatible(raw),
                    raw: raw.clone(),
                },
            );
        }
        let models = collect_models(&nodes);
        Ok(Self {
            revision: blake3_hex(canonical_json(document).as_bytes()),
            endpoint: None,
            nodes,
            models,
        })
    }

    /// Canonical catalog revision of this snapshot.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Observed origin, for live snapshots only.
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    /// Nodes cataloged in this snapshot.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Models cataloged in this snapshot.
    pub fn model_count(&self) -> usize {
        self.models.len()
    }

    fn check_revision(&self, options: &ComfyCatalogOptions) -> Result<(), JobError> {
        if let Some(expected) = &options.expected_revision
            && !expected.is_empty()
            && expected != &self.revision
        {
            return Err(job_err(
                COMFY_CATALOG_STALE,
                format!(
                    "catalog revision \"{expected}\" is stale; the observed snapshot is \"{}\"",
                    self.revision
                ),
            ));
        }
        Ok(())
    }

    fn node_flags(
        &self,
        id: &str,
        node: Option<&CatalogNode>,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogFlags {
        let known = builtin_workflow_node_types().contains(&id.to_string());
        let observed = node.is_some();
        ComfyCatalogFlags {
            declared: known || options.required_nodes.iter().any(|required| required == id),
            observed,
            installed: observed,
            obtainable: observed,
            compatible: node.is_some_and(|node| node.compatible),
            verified: false,
            authorized: options.authorized.iter().any(|entry| entry == id),
            known,
            custom: !known,
        }
    }

    fn model_flags(
        &self,
        id: &str,
        observed: bool,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogFlags {
        ComfyCatalogFlags {
            declared: options
                .required_models
                .iter()
                .any(|required| required == id),
            observed,
            installed: observed,
            obtainable: observed,
            compatible: observed,
            verified: false,
            authorized: options.authorized.iter().any(|entry| entry == id),
            known: false,
            custom: false,
        }
    }

    fn diagnostics(&self, options: &ComfyCatalogOptions) -> Vec<ComfyCatalogDiagnostic> {
        let mut diagnostics = Vec::new();
        let mut push = |code: &str, kind: &str, name: &str, message: String| {
            if diagnostics.len() < MAX_CATALOG_DIAGNOSTICS {
                diagnostics.push(ComfyCatalogDiagnostic {
                    code: code.to_string(),
                    kind: kind.to_string(),
                    name: truncate_chars(name, 255),
                    message,
                });
            }
        };
        for model in &options.required_models {
            if !self.models.contains_key(model) {
                push(
                    COMFY_DIAGNOSTIC_MODEL_MISSING,
                    "model",
                    model,
                    format!(
                        "required model \"{model}\" is not cataloged by any observed loader node; no obtain source is probed in this slice"
                    ),
                );
            }
        }
        for node_id in &options.required_nodes {
            if !self.nodes.contains_key(node_id) {
                push(
                    COMFY_DIAGNOSTIC_NODE_UNAVAILABLE,
                    "node",
                    node_id,
                    format!(
                        "required node \"{node_id}\" is not in the observed catalog; workflows naming it cannot run on this server"
                    ),
                );
            }
        }
        for package in &options.required_node_packages {
            let satisfied = self.nodes.values().any(|node| {
                node.python_module == *package
                    || node
                        .python_module
                        .strip_prefix(package.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
            });
            if !satisfied {
                push(
                    COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING,
                    "node_package",
                    package,
                    format!(
                        "no observed node declares python_module \"{package}\"; the node package is missing from this server"
                    ),
                );
            }
        }
        diagnostics
    }

    fn node_entry(
        &self,
        id: &str,
        node: Option<&CatalogNode>,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogEntry {
        ComfyCatalogEntry {
            id: id.to_string(),
            kind: "node".to_string(),
            display_name: node
                .map(|node| node.display_name.clone())
                .unwrap_or_else(|| id.to_string()),
            category: node.map(|node| node.category.clone()).unwrap_or_default(),
            python_module: node
                .map(|node| node.python_module.clone())
                .unwrap_or_default(),
            output_types: node
                .map(|node| node.output_types.clone())
                .unwrap_or_default(),
            flags: self.node_flags(id, node, options),
        }
    }

    fn model_entry(
        &self,
        id: &str,
        observed: bool,
        options: &ComfyCatalogOptions,
    ) -> ComfyCatalogEntry {
        ComfyCatalogEntry {
            id: id.to_string(),
            kind: "model".to_string(),
            display_name: id.to_string(),
            category: String::new(),
            python_module: String::new(),
            output_types: Vec::new(),
            flags: self.model_flags(id, observed, options),
        }
    }

    /// Searches this snapshot: observed resources plus
    /// declared-but-missing requirements (approved workflow
    /// nodes and caller requirements), in node-then-model id
    /// order, one bounded page at a time.
    ///
    /// # Errors
    /// [`COMFY_CATALOG_STALE`] for a mismatched expected
    /// revision; [`COMFY_INVALID_CATALOG_REQUEST`] for an
    /// out-of-bound kind, query or option list.
    pub fn search(
        &self,
        request: &ComfyCatalogSearchRequest,
        options: &ComfyCatalogOptions,
    ) -> Result<ComfyCatalogSearchReport, JobError> {
        validate_catalog_options(options)?;
        if request.query.len() > MAX_CATALOG_QUERY_BYTES {
            return Err(invalid_catalog_request(format!(
                "query exceeds {MAX_CATALOG_QUERY_BYTES} bytes"
            )));
        }
        let kind = request.kind.as_deref();
        if !matches!(kind, None | Some("node") | Some("model")) {
            return Err(invalid_catalog_request(format!(
                "kind \"{}\" is not node or model",
                kind.unwrap_or_default()
            )));
        }
        self.check_revision(options)?;
        let query = request.query.trim().to_ascii_lowercase();
        let matches_query = |haystacks: &[String]| -> bool {
            query.is_empty()
                || haystacks
                    .iter()
                    .any(|text| text.to_ascii_lowercase().contains(&query))
        };
        let mut entries: Vec<ComfyCatalogEntry> = Vec::new();
        if kind != Some("model") {
            for (id, node) in &self.nodes {
                let mut haystacks = vec![
                    id.clone(),
                    node.display_name.clone(),
                    node.category.clone(),
                    node.python_module.clone(),
                ];
                haystacks.extend(node.output_types.iter().cloned());
                if matches_query(&haystacks) {
                    entries.push(self.node_entry(id, Some(node), options));
                }
            }
            let mut missing: Vec<String> = builtin_workflow_node_types()
                .into_iter()
                .filter(|id| !self.nodes.contains_key(id))
                .collect();
            for required in &options.required_nodes {
                if !self.nodes.contains_key(required) && !missing.contains(required) {
                    missing.push(required.clone());
                }
            }
            missing.sort();
            for id in &missing {
                if matches_query(std::slice::from_ref(id)) {
                    entries.push(self.node_entry(id, None, options));
                }
            }
        }
        if kind != Some("node") {
            for id in self.models.keys() {
                if matches_query(std::slice::from_ref(id)) {
                    entries.push(self.model_entry(id, true, options));
                }
            }
            let mut missing_models: Vec<String> = options
                .required_models
                .iter()
                .filter(|model| !self.models.contains_key(*model))
                .cloned()
                .collect();
            missing_models.sort();
            missing_models.dedup();
            for id in &missing_models {
                if matches_query(std::slice::from_ref(id)) {
                    entries.push(self.model_entry(id, false, options));
                }
            }
        }
        let limit = if request.limit == 0 {
            DEFAULT_CATALOG_PAGE
        } else {
            request.limit.min(MAX_CATALOG_PAGE)
        };
        let total_matches = entries.len();
        let page: Vec<ComfyCatalogEntry> = entries
            .into_iter()
            .skip(request.offset)
            .take(limit)
            .collect();
        let returned = page.len();
        let next_offset =
            (request.offset + returned < total_matches).then_some(request.offset + returned);
        Ok(ComfyCatalogSearchReport {
            schema: COMFY_CATALOG_SEARCH_SCHEMA.to_string(),
            endpoint: self.endpoint.clone(),
            catalog_revision: self.revision.clone(),
            query: request.query.clone(),
            kind: request.kind.clone(),
            limit,
            offset: request.offset,
            total_matches,
            node_count: self.nodes.len(),
            model_count: self.models.len(),
            entries: page,
            next_offset,
            diagnostics: self.diagnostics(options),
        })
    }

    /// Describes one observed resource by exact node class
    /// type or model filename (a node wins a name collision).
    /// Raw input/output type strings are preserved verbatim.
    ///
    /// # Errors
    /// [`COMFY_CATALOG_STALE`] for a mismatched expected
    /// revision; [`COMFY_INVALID_CATALOG_REQUEST`] for an
    /// out-of-bound option list; [`COMFY_NODE_UNAVAILABLE`]
    /// when the id is not observed (declared-but-missing
    /// requirements name that distinction in the message).
    pub fn describe(
        &self,
        id: &str,
        options: &ComfyCatalogOptions,
    ) -> Result<ComfyCatalogDescribeReport, JobError> {
        validate_catalog_options(options)?;
        self.check_revision(options)?;
        let diagnostics = self.diagnostics(options);
        if let Some(node) = self.nodes.get(id) {
            return Ok(ComfyCatalogDescribeReport {
                schema: COMFY_CATALOG_DESCRIBE_SCHEMA.to_string(),
                endpoint: self.endpoint.clone(),
                catalog_revision: self.revision.clone(),
                id: id.to_string(),
                kind: "node".to_string(),
                display_name: node.display_name.clone(),
                description: truncate_chars(
                    node.raw
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    512,
                ),
                category: node.category.clone(),
                python_module: node.python_module.clone(),
                output_node: node
                    .raw
                    .get("output_node")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                flags: self.node_flags(id, Some(node), options),
                inputs: describe_inputs(&node.raw),
                outputs: describe_outputs(&node.raw),
                loader_nodes: Vec::new(),
                diagnostics,
            });
        }
        if let Some(loaders) = self.models.get(id) {
            return Ok(ComfyCatalogDescribeReport {
                schema: COMFY_CATALOG_DESCRIBE_SCHEMA.to_string(),
                endpoint: self.endpoint.clone(),
                catalog_revision: self.revision.clone(),
                id: id.to_string(),
                kind: "model".to_string(),
                display_name: id.to_string(),
                description: String::new(),
                category: String::new(),
                python_module: String::new(),
                output_node: false,
                flags: self.model_flags(id, true, options),
                inputs: Vec::new(),
                outputs: Vec::new(),
                loader_nodes: loaders.clone(),
                diagnostics,
            });
        }
        let declared = builtin_workflow_node_types().contains(&id.to_string())
            || options.required_nodes.iter().any(|required| required == id)
            || options
                .required_models
                .iter()
                .any(|required| required == id);
        Err(job_err(
            COMFY_NODE_UNAVAILABLE,
            if declared {
                format!(
                    "\"{id}\" is declared but not observed in catalog revision {}; it is not installed on this server",
                    self.revision
                )
            } else {
                format!(
                    "\"{id}\" is not in catalog revision {} and was not declared",
                    self.revision
                )
            },
        ))
    }
}

fn describe_inputs(raw: &Value) -> Vec<ComfyCatalogInput> {
    let mut inputs = Vec::new();
    let Some(sections) = raw.get("input").and_then(Value::as_object) else {
        return inputs;
    };
    for section in ["required", "optional"] {
        let Some(fields) = sections.get(section).and_then(Value::as_object) else {
            continue;
        };
        for (name, spec) in fields {
            if inputs.len() >= MAX_CATALOG_DESCRIBE_INPUTS {
                return inputs;
            }
            inputs.push(describe_input(name, section, spec));
        }
    }
    inputs
}

fn bounded_values(items: &[Value]) -> (Vec<String>, usize, bool) {
    let values: Vec<String> = items
        .iter()
        .take(MAX_CATALOG_VALUES)
        .map(|item| match item.as_str() {
            Some(text) => truncate_chars(text, 255),
            None => truncate_chars(&canonical_json(item), 255),
        })
        .collect();
    (values, items.len(), items.len() > MAX_CATALOG_VALUES)
}

fn describe_input(name: &str, section: &str, spec: &Value) -> ComfyCatalogInput {
    let cells = spec.as_array();
    let head = cells.and_then(|cells| cells.first());
    let (input_type, values, values_total, values_truncated) = match head {
        Some(Value::String(text)) => {
            let options = cells
                .and_then(|cells| cells.get(1))
                .and_then(|opts| opts.get("options"))
                .and_then(Value::as_array);
            let (values, total, truncated) = match options {
                Some(items) => bounded_values(items),
                None => (Vec::new(), 0, false),
            };
            (truncate_chars(text, 255), values, total, truncated)
        }
        Some(Value::Array(items)) => {
            let (values, total, truncated) = bounded_values(items);
            ("list".to_string(), values, total, truncated)
        }
        Some(other) => (
            truncate_chars(&canonical_json(other), 255),
            Vec::new(),
            0,
            false,
        ),
        None => (
            truncate_chars(&canonical_json(spec), 255),
            Vec::new(),
            0,
            false,
        ),
    };
    ComfyCatalogInput {
        name: truncate_chars(name, 255),
        section: section.to_string(),
        input_type,
        values,
        values_total,
        values_truncated,
    }
}

fn describe_outputs(raw: &Value) -> Vec<ComfyCatalogOutput> {
    let names = raw.get("output_name").and_then(Value::as_array);
    raw_string_list(raw.get("output"), 64)
        .into_iter()
        .enumerate()
        .map(|(index, output_type)| ComfyCatalogOutput {
            name: names
                .and_then(|items| items.get(index))
                .and_then(Value::as_str)
                .map(|text| truncate_chars(text, 255)),
            output_type,
        })
        .collect()
}

/// Fetches one bounded catalog snapshot over the adopted
/// endpoint (SAI-227): `/system_stats` shape-probes ComfyUI
/// first (as the doctor does), then one `/object_info` GET
/// bounded by [`MAX_CATALOG_BYTES`] is projected pure.
///
/// # Errors
/// [`COMFY_BACKEND_UNAVAILABLE`] when nothing answers;
/// [`COMFY_CATALOG_ENDPOINT_ABSENT`] on a 404 catalog route;
/// [`COMFY_CATALOG_OVERSIZED`] over the byte/node bounds;
/// [`COMFY_INCOMPATIBLE`] for a non-Comfy or malformed answer.
pub fn fetch_catalog_snapshot(config: &ComfyConfig) -> Result<ComfyCatalogSnapshot, JobError> {
    let client = HttpClient {
        authority: config.authority.clone(),
        timeout: config.request_timeout,
    };
    probe_system_stats(&client)?;
    let response = client
        .request("GET", "/object_info", None, MAX_CATALOG_BYTES)
        .map_err(|e| {
            if e.kind == ErrKind::Oversized || e.message.contains("exceeds") {
                job_err(
                    COMFY_CATALOG_OVERSIZED,
                    format!(
                        "/object_info from {} exceeds the {MAX_CATALOG_BYTES}-byte bound: {}",
                        client.authority, e.message
                    ),
                )
            } else {
                job_err(
                    COMFY_BACKEND_UNAVAILABLE,
                    format!(
                        "no ComfyUI answered /object_info ({}): {}",
                        client.authority, e.message
                    ),
                )
            }
        })?;
    if response.status == 404 {
        return Err(job_err(
            COMFY_CATALOG_ENDPOINT_ABSENT,
            format!(
                "{} answered /object_info with 404; no node catalog endpoint is exposed",
                client.authority
            ),
        ));
    }
    if response.status != 200 {
        return Err(job_err(
            COMFY_INCOMPATIBLE,
            format!(
                "/object_info answered status {} instead of the node catalog",
                response.status
            ),
        ));
    }
    let value = parse_json_body(&response.body)
        .ok_or_else(|| job_err(COMFY_INCOMPATIBLE, "/object_info did not return JSON"))?;
    let mut snapshot = ComfyCatalogSnapshot::from_object_info(&value)?;
    snapshot.endpoint = Some(config.endpoint.clone());
    Ok(snapshot)
}

/// Live bounded search over the adopted endpoint: fetch one
/// snapshot, then the same pure projection every transport
/// shares.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`ComfyCatalogSnapshot::search`].
pub fn search_catalog(
    config: &ComfyConfig,
    request: &ComfyCatalogSearchRequest,
    options: &ComfyCatalogOptions,
) -> Result<ComfyCatalogSearchReport, JobError> {
    fetch_catalog_snapshot(config)?.search(request, options)
}

/// Live one-resource describe over the adopted endpoint.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`ComfyCatalogSnapshot::describe`].
pub fn describe_catalog(
    config: &ComfyConfig,
    id: &str,
    options: &ComfyCatalogOptions,
) -> Result<ComfyCatalogDescribeReport, JobError> {
    fetch_catalog_snapshot(config)?.describe(id, options)
}

// ---------------------------------------------------------------------------
// SAI-228: typed prompt validation against one authoritative
// catalog revision, plus the graph's declared requirements.
// Pure over the snapshot: no submission, poll or execution
// happens here (authoring stays execution-free, AC3). The
// graph is borrowed, never mutated: unknown custom node
// fields and exact `u64` integer literals survive verbatim
// (AC2); only the jobs submission path keeps its v1 seed cap.

/// Schema of a typed prompt validation report.
pub const COMFY_PROMPT_VALIDATION_SCHEMA: &str = "saiakera.comfy-prompt-validation.v1";
/// Schema of the declared graph requirements a validation
/// report (and every composed graph) carries beside it.
pub const COMFY_GRAPH_REQUIREMENTS_SCHEMA: &str = "saiakera.comfy-graph-requirements.v1";
/// Maximum diagnostics kept in one validation report.
pub const MAX_PROMPT_DIAGNOSTICS: usize = 256;
/// Maximum unresolved-dependency entries kept per report.
pub const MAX_PROMPT_UNRESOLVED: usize = 64;

/// One bounded prompt-validation finding. Severity `error`
/// makes the report invalid; severity `unknown` records a
/// preserved-but-unresolved field or dynamic value and never
/// invalidates the graph by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyPromptDiagnostic {
    /// Stable code (`comfy_prompt_unknown_node` and siblings).
    pub code: String,
    /// `"error"` or `"unknown"`.
    pub severity: String,
    /// Graph node id the finding is about, when located.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Input field name the finding is about, when located.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// One-line English explanation.
    pub message: String,
}

/// Declared requirement of one graph node: its class type and
/// the node package (`python_module`) the snapshot observes
/// for it, or `unknown` when the class is not cataloged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGraphNodeRequirement {
    /// Graph node id.
    pub node_id: String,
    /// Node class type, verbatim.
    pub class_type: String,
    /// Observed `python_module`; absent when unobserved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python_module: Option<String>,
    /// `"observed"` or `"unknown"`.
    pub status: String,
}

/// Declared requirement of one model file a graph loads. A
/// literal choice the snapshot catalogs is `declared` with
/// its name; a sentinel, link or otherwise dynamic source
/// stays `unknown` with a detail, never an invented name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGraphModelRequirement {
    /// Model filename, when literally declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `"declared"` or `"unknown"`.
    pub status: String,
    /// Why the requirement is unresolved (unknown only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// The declared node-package and model requirements emitted
/// beside a graph (AC5). Dynamic dependencies the snapshot
/// cannot resolve remain `unknown` entries in `unresolved`
/// (and `unknown` model requirements), never guesses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyGraphRequirements {
    /// Requirements schema (`saiakera.comfy-graph-requirements.v1`).
    pub schema: String,
    /// Catalog revision the requirements were derived under.
    pub catalog_revision: String,
    /// One entry per graph node, in node-id order.
    pub nodes: Vec<ComfyGraphNodeRequirement>,
    /// Distinct observed node packages (`python_module`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_packages: Vec<String>,
    /// Declared or unresolved model requirements.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ComfyGraphModelRequirement>,
    /// Bounded unresolved-dependency descriptions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<String>,
}

/// Result of validating one API graph against one catalog
/// snapshot revision: validity, bounded diagnostics and the
/// declared requirements. Validation is not execution:
/// `valid` here never claims the server ran anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyPromptValidationReport {
    /// Report schema (`saiakera.comfy-prompt-validation.v1`).
    pub schema: String,
    /// Authoritative catalog revision validated against.
    pub catalog_revision: String,
    /// Blake3 of the canonical graph document.
    pub workflow_digest: String,
    /// True when no error-severity diagnostic was found.
    pub valid: bool,
    /// Bounded findings in deterministic node/input order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyPromptDiagnostic>,
    /// Declared requirements derived beside the graph.
    pub requirements: ComfyGraphRequirements,
}

/// Raw port types ComfyUI spells as links between nodes: a
/// literal value for one of these inputs is a type mismatch,
/// while any other (custom) raw type accepts its literal
/// verbatim, preserving unknown custom node fields.
const PROMPT_LINK_TYPES: [&str; 7] = [
    "MODEL",
    "CLIP",
    "VAE",
    "LATENT",
    "IMAGE",
    "CONDITIONING",
    "MASK",
];

fn push_prompt_diag(
    diagnostics: &mut Vec<ComfyPromptDiagnostic>,
    code: &str,
    severity: &str,
    node_id: Option<String>,
    input: Option<String>,
    message: String,
) {
    if diagnostics.len() < MAX_PROMPT_DIAGNOSTICS {
        diagnostics.push(ComfyPromptDiagnostic {
            code: code.to_string(),
            severity: severity.to_string(),
            node_id,
            input,
            message,
        });
    }
}

fn push_unresolved(unresolved: &mut Vec<String>, entry: String) {
    if unresolved.len() < MAX_PROMPT_UNRESOLVED && !unresolved.contains(&entry) {
        unresolved.push(entry);
    }
}

/// Whether a choice list spells model filenames (the same
/// suffix heuristic the catalog snapshot collects models
/// with): only then is the input a model requirement.
fn choice_list_is_models(choices: &[Value]) -> bool {
    choices.iter().filter_map(Value::as_str).any(|text| {
        let lower = text.to_ascii_lowercase();
        MODEL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
    })
}

fn is_saiakera_sentinel(text: &str) -> bool {
    text.starts_with("{{saiakera.") && text.ends_with("}}")
}

fn as_prompt_link(value: &Value) -> Option<(String, usize)> {
    let cells = value.as_array()?;
    if cells.len() != 2 {
        return None;
    }
    let target = cells[0].as_str()?.to_string();
    let index = usize::try_from(cells[1].as_u64()?).ok()?;
    Some((target, index))
}

impl ComfyCatalogSnapshot {
    /// Validates one ComfyUI API graph (`{id: {class_type,
    /// inputs}}`) against this snapshot, purely and without
    /// executing anything. The graph is never mutated:
    /// unknown input fields and exact `u64` literals (seeds
    /// included) are preserved verbatim. Raw input/output
    /// type strings are compared verbatim, so unknown custom
    /// types validate by equality, never by mapping onto a
    /// closed enum. `{{saiakera.*}}` sentinel values and
    /// links into unobserved nodes are dynamic: they record
    /// `unknown` diagnostics and unresolved requirements
    /// instead of failing. Cycle detection is deliberately
    /// out of scope (the server rejects cycles at execution;
    /// this authoring check stays a bounded local read).
    ///
    /// # Errors
    /// [`COMFY_PROMPT_STALE`] when `expected_revision` names
    /// a different snapshot revision; [`COMFY_INVALID_WORKFLOW`]
    /// when the document is not a bounded node graph at all
    /// (not an object, node count outside `1..=512`, a node
    /// without a string `class_type`, or non-object `inputs`).
    /// Semantic findings are data in the report, not errors.
    pub fn validate_prompt(
        &self,
        graph: &Value,
        expected_revision: Option<&str>,
    ) -> Result<ComfyPromptValidationReport, JobError> {
        if let Some(expected) = expected_revision
            && !expected.is_empty()
            && expected != self.revision
        {
            return Err(job_err(
                COMFY_PROMPT_STALE,
                format!(
                    "prompt was authored against catalog revision \"{expected}\"; the authoritative snapshot is \"{}\"",
                    self.revision
                ),
            ));
        }
        let bad_graph = |message: String| job_err(COMFY_INVALID_WORKFLOW, message);
        let Some(nodes) = graph.as_object() else {
            return Err(bad_graph(
                "prompt graph must be a JSON object of nodes".to_string(),
            ));
        };
        if nodes.is_empty() || nodes.len() > 512 {
            return Err(bad_graph(format!(
                "prompt graph node count {} is outside 1..=512",
                nodes.len()
            )));
        }
        // Graph index first: every node id, class type and
        // inputs object must exist before any link can be
        // resolved against the snapshot.
        let mut class_of: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        let mut inputs_of: std::collections::BTreeMap<String, serde_json::Map<String, Value>> =
            std::collections::BTreeMap::new();
        for (id, node) in nodes {
            let Some(class_type) = node
                .get("class_type")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            else {
                return Err(bad_graph(format!(
                    "prompt node \"{id}\" has no class_type string"
                )));
            };
            let inputs = match node.get("inputs") {
                None => serde_json::Map::new(),
                Some(Value::Object(map)) => map.clone(),
                Some(_) => {
                    return Err(bad_graph(format!(
                        "prompt node \"{id}\" inputs must be an object"
                    )));
                }
            };
            class_of.insert(id.clone(), class_type.to_string());
            inputs_of.insert(id.clone(), inputs);
        }

        let mut diagnostics: Vec<ComfyPromptDiagnostic> = Vec::new();
        let mut unresolved: Vec<String> = Vec::new();
        let mut requirements: Vec<ComfyGraphNodeRequirement> = Vec::new();
        let mut packages: Vec<String> = Vec::new();
        let mut declared_models: std::collections::BTreeMap<String, ComfyGraphModelRequirement> =
            std::collections::BTreeMap::new();
        let mut unknown_models: Vec<ComfyGraphModelRequirement> = Vec::new();

        for (node_id, class_type) in &class_of {
            let snapshot_node = self.nodes.get(class_type);
            requirements.push(ComfyGraphNodeRequirement {
                node_id: node_id.clone(),
                class_type: class_type.clone(),
                python_module: snapshot_node
                    .map(|node| node.python_module.clone())
                    .filter(|module| !module.is_empty()),
                status: if snapshot_node.is_some() {
                    "observed".to_string()
                } else {
                    "unknown".to_string()
                },
            });
            let Some(snapshot_node) = snapshot_node else {
                push_prompt_diag(
                    &mut diagnostics,
                    COMFY_PROMPT_UNKNOWN_NODE,
                    "error",
                    Some(node_id.clone()),
                    None,
                    format!(
                        "node \"{node_id}\" class \"{class_type}\" is not in catalog revision {}",
                        self.revision
                    ),
                );
                push_unresolved(
                    &mut unresolved,
                    format!(
                        "node \"{node_id}\" class \"{class_type}\" has no observed node package or schema"
                    ),
                );
                continue;
            };
            if !snapshot_node.python_module.is_empty()
                && !packages.contains(&snapshot_node.python_module)
            {
                packages.push(snapshot_node.python_module.clone());
            }
            // Observed input specs by name, required before
            // optional; the raw spec value classifies below.
            let mut specs: std::collections::BTreeMap<String, (String, Value)> =
                std::collections::BTreeMap::new();
            if let Some(sections) = snapshot_node.raw.get("input").and_then(Value::as_object) {
                for section in ["required", "optional"] {
                    if let Some(fields) = sections.get(section).and_then(Value::as_object) {
                        for (name, spec) in fields {
                            specs
                                .entry(name.clone())
                                .or_insert_with(|| (section.to_string(), spec.clone()));
                        }
                    }
                }
            }
            let inputs = &inputs_of[node_id];
            for (name, (section, _)) in &specs {
                if section == "required" && !inputs.contains_key(name) {
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_MISSING_INPUT,
                        "error",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" ({class_type}) is missing required input \"{name}\""
                        ),
                    );
                }
            }
            for (name, value) in inputs {
                let Some((_, spec)) = specs.get(name) else {
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_UNKNOWN_INPUT,
                        "unknown",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" ({class_type}) input \"{name}\" is not spelled by catalog revision {}; the field is preserved verbatim",
                            self.revision
                        ),
                    );
                    continue;
                };
                let head = spec.as_array().and_then(|cells| cells.first());
                let (choice_values, named_type): (Option<&Vec<Value>>, Option<&str>) = match head {
                    Some(Value::Array(choices)) => (Some(choices), None),
                    Some(Value::String(text)) => (None, Some(text.as_str())),
                    _ => (None, None),
                };
                let is_model_input =
                    choice_values.is_some_and(|choices| choice_list_is_models(choices));
                if let Some(text) = value.as_str()
                    && is_saiakera_sentinel(text)
                {
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_UNRESOLVED,
                        "unknown",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" input \"{name}\" binds sentinel \"{text}\" at submission; unresolved during authoring"
                        ),
                    );
                    push_unresolved(
                        &mut unresolved,
                        format!("node \"{node_id}\" input \"{name}\" is dynamic ({text})"),
                    );
                    if is_model_input {
                        unknown_models.push(ComfyGraphModelRequirement {
                            name: None,
                            status: "unknown".to_string(),
                            detail: format!(
                                "model input \"{name}\" of node \"{node_id}\" binds \"{text}\" at submission"
                            ),
                        });
                    }
                    continue;
                }
                if let Some((target_id, output_index)) = as_prompt_link(value) {
                    let mismatch = |diagnostics: &mut Vec<ComfyPromptDiagnostic>,
                                    message: String| {
                        push_prompt_diag(
                            diagnostics,
                            COMFY_PROMPT_TYPE_MISMATCH,
                            "error",
                            Some(node_id.clone()),
                            Some(name.clone()),
                            message,
                        );
                    };
                    match class_of.get(&target_id) {
                        None => push_prompt_diag(
                            &mut diagnostics,
                            COMFY_PROMPT_DANGLING,
                            "error",
                            Some(node_id.clone()),
                            Some(name.clone()),
                            format!(
                                "node \"{node_id}\" input \"{name}\" links from \"{target_id}\", which is not a graph node"
                            ),
                        ),
                        Some(target_class) => match self.nodes.get(target_class) {
                            None => {
                                push_prompt_diag(
                                    &mut diagnostics,
                                    COMFY_PROMPT_UNRESOLVED,
                                    "unknown",
                                    Some(node_id.clone()),
                                    Some(name.clone()),
                                    format!(
                                        "node \"{node_id}\" input \"{name}\" links from unobserved class \"{target_class}\"; port type unresolved"
                                    ),
                                );
                                push_unresolved(
                                    &mut unresolved,
                                    format!(
                                        "link \"{node_id}.{name}\" port type from \"{target_id}\" ({target_class}) is unresolved"
                                    ),
                                );
                            }
                            Some(target_node) => {
                                let outputs =
                                    target_node.raw.get("output").and_then(Value::as_array);
                                let spelled = outputs
                                    .and_then(|list| list.get(output_index))
                                    .and_then(Value::as_str);
                                match spelled {
                                    None => push_prompt_diag(
                                        &mut diagnostics,
                                        COMFY_PROMPT_DANGLING,
                                        "error",
                                        Some(node_id.clone()),
                                        Some(name.clone()),
                                        format!(
                                            "node \"{node_id}\" input \"{name}\" links output {output_index} of \"{target_id}\", which spells no such output"
                                        ),
                                    ),
                                    Some(actual) => match named_type {
                                        Some(expected) if expected == actual => {}
                                        Some(expected) => mismatch(
                                            &mut diagnostics,
                                            format!(
                                                "node \"{node_id}\" input \"{name}\" expects raw type \"{expected}\" but \"{target_id}\" output {output_index} spells \"{actual}\""
                                            ),
                                        ),
                                        None => mismatch(
                                            &mut diagnostics,
                                            format!(
                                                "node \"{node_id}\" input \"{name}\" is a choice input and cannot take a link from \"{target_id}\""
                                            ),
                                        ),
                                    },
                                }
                            }
                        },
                    }
                    if is_model_input {
                        unknown_models.push(ComfyGraphModelRequirement {
                            name: None,
                            status: "unknown".to_string(),
                            detail: format!(
                                "model input \"{name}\" of node \"{node_id}\" is supplied by a link; the model file is dynamic"
                            ),
                        });
                    }
                    continue;
                }
                // Literal value: check it against the raw
                // observed type, verbatim. Custom raw types
                // accept their literal (preserved); only the
                // known link types refuse literals.
                let literal_ok = match (choice_values, named_type) {
                    (Some(choices), _) => choices.iter().any(|choice| choice == value),
                    (None, Some("INT")) => value.as_i64().is_some() || value.as_u64().is_some(),
                    (None, Some("FLOAT")) => value.as_f64().is_some(),
                    (None, Some("STRING")) => value.is_string(),
                    (None, Some("BOOLEAN")) => value.is_boolean(),
                    (None, Some(kind)) if PROMPT_LINK_TYPES.contains(&kind) => false,
                    (None, Some(_)) => true,
                    (None, None) => {
                        push_prompt_diag(
                            &mut diagnostics,
                            COMFY_PROMPT_UNRESOLVED,
                            "unknown",
                            Some(node_id.clone()),
                            Some(name.clone()),
                            format!(
                                "node \"{node_id}\" input \"{name}\" has no typed spec head in catalog revision {}; the value is preserved unverified",
                                self.revision
                            ),
                        );
                        push_unresolved(
                            &mut unresolved,
                            format!(
                                "node \"{node_id}\" input \"{name}\" spec is untyped in catalog revision {}",
                                self.revision
                            ),
                        );
                        true
                    }
                };
                if !literal_ok {
                    let expected = match (choice_values, named_type) {
                        (Some(_), _) => "one of the observed choice values".to_string(),
                        (_, Some(kind)) => format!("raw type \"{kind}\""),
                        _ => "a typed value".to_string(),
                    };
                    push_prompt_diag(
                        &mut diagnostics,
                        COMFY_PROMPT_TYPE_MISMATCH,
                        "error",
                        Some(node_id.clone()),
                        Some(name.clone()),
                        format!(
                            "node \"{node_id}\" input \"{name}\" expects {expected} but the literal does not match catalog revision {}",
                            self.revision
                        ),
                    );
                }
                if is_model_input {
                    match value.as_str() {
                        Some(model) if literal_ok => {
                            declared_models
                                .entry(model.to_string())
                                .or_insert_with(|| ComfyGraphModelRequirement {
                                    name: Some(model.to_string()),
                                    status: "declared".to_string(),
                                    detail: String::new(),
                                });
                        }
                        _ => unknown_models.push(ComfyGraphModelRequirement {
                            name: None,
                            status: "unknown".to_string(),
                            detail: format!(
                                "model input \"{name}\" of node \"{node_id}\" does not literally declare a cataloged model"
                            ),
                        }),
                    }
                }
            }
        }

        packages.sort();
        let mut models: Vec<ComfyGraphModelRequirement> = declared_models.into_values().collect();
        unknown_models.sort_by(|a, b| a.detail.cmp(&b.detail));
        unknown_models.dedup();
        models.extend(unknown_models);
        unresolved.sort();
        unresolved.truncate(MAX_PROMPT_UNRESOLVED);
        let valid = diagnostics.iter().all(|diag| diag.severity != "error");
        Ok(ComfyPromptValidationReport {
            schema: COMFY_PROMPT_VALIDATION_SCHEMA.to_string(),
            catalog_revision: self.revision.clone(),
            workflow_digest: blake3_hex(canonical_json(graph).as_bytes()),
            valid,
            diagnostics,
            requirements: ComfyGraphRequirements {
                schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
                catalog_revision: self.revision.clone(),
                nodes: requirements,
                node_packages: packages,
                models,
                unresolved,
            },
        })
    }
}

/// Live typed prompt validation over the adopted endpoint:
/// fetch one snapshot, then the same pure validation. GET
/// probes only — nothing is submitted or executed.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and
/// [`ComfyCatalogSnapshot::validate_prompt`].
pub fn validate_prompt_catalog(
    config: &ComfyConfig,
    graph: &Value,
    expected_revision: Option<&str>,
) -> Result<ComfyPromptValidationReport, JobError> {
    fetch_catalog_snapshot(config)?.validate_prompt(graph, expected_revision)
}

/// Attributable evidence of one rendered image, returned beside
/// the job receipt (which stays jobs-owned): server version,
/// prompt identity, workflow digest and measured duration.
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

/// Loads and validates a bounded workflow template file
/// (ComfyUI API format with saiakera sentinels allowed).
///
/// # Errors
/// [`COMFY_INVALID_WORKFLOW`] when unreadable, oversized or
/// not JSON; shape validation happens in
/// [`ComfyImageMaterial::validate`].
pub fn load_workflow_file(path: &Path) -> Result<Value, JobError> {
    let bytes = std::fs::read(path).map_err(|e| {
        job_err(
            COMFY_INVALID_WORKFLOW,
            format!("cannot read workflow {}: {e}", path.display()),
        )
    })?;
    if bytes.len() > MAX_WORKFLOW_BYTES {
        return Err(job_err(
            COMFY_INVALID_WORKFLOW,
            format!(
                "workflow {} is {} bytes, over the {MAX_WORKFLOW_BYTES}-byte bound",
                path.display(),
                bytes.len()
            ),
        ));
    }
    serde_json::from_slice(&bytes).map_err(|e| {
        job_err(
            COMFY_INVALID_WORKFLOW,
            format!("workflow {} is not JSON: {e}", path.display()),
        )
    })
}

/// Loads and validates a bounded workflow document from any
/// reader (the CLI's stdin `-` spelling included), with the
/// same [`MAX_WORKFLOW_BYTES`] bound as a workflow file.
///
/// # Errors
/// [`COMFY_INVALID_WORKFLOW`] when unreadable, oversized or
/// not JSON; shape validation happens in
/// [`ComfyCatalogSnapshot::validate_prompt`] or
/// [`ComfyImageMaterial::validate`].
pub fn load_workflow_reader<R: Read>(mut reader: R) -> Result<Value, JobError> {
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take((MAX_WORKFLOW_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            job_err(
                COMFY_INVALID_WORKFLOW,
                format!("cannot read workflow document: {e}"),
            )
        })?;
    if bytes.len() > MAX_WORKFLOW_BYTES {
        return Err(job_err(
            COMFY_INVALID_WORKFLOW,
            format!("workflow document exceeds the {MAX_WORKFLOW_BYTES}-byte bound"),
        ));
    }
    serde_json::from_slice(&bytes).map_err(|e| {
        job_err(
            COMFY_INVALID_WORKFLOW,
            format!("workflow document is not JSON: {e}"),
        )
    })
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

    fn render(&mut self, input: &RenderInput, ctx: &OperationContext) -> Result<Vec<u8>, JobError> {
        let started = Instant::now();
        let params = ImageParams::from_input(input)?;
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
        let reference = self.poll_until_done(&client, &prompt_id, ctx, started)?;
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
    /// prompt untouched — no `/interrupt`, ever.
    fn poll_until_done(
        &self,
        client: &HttpClient,
        prompt_id: &str,
        ctx: &OperationContext,
        started: Instant,
    ) -> Result<ImageRef, JobError> {
        let mut failures: u32 = 0;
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
                    let value = parse_json_body(&response.body).ok_or_else(|| {
                        ambiguous(format!("history for prompt {prompt_id} was not JSON"))
                    })?;
                    match parse_history(&value, prompt_id) {
                        HistoryVerdict::Pending => {}
                        HistoryVerdict::Success(reference) => return Ok(reference),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> ImageParams {
        ImageParams {
            seed: 42,
            steps: 20,
            width: 512,
            height: 512,
        }
    }

    fn material() -> ComfyImageMaterial {
        ComfyImageMaterial::builtin("a red cube", "blurry", "model.safetensors", 7.0)
    }

    #[test]
    fn endpoint_adoption_is_loopback_http_only() {
        let ok = ComfyConfig::new("http://127.0.0.1:8188").expect("loopback");
        assert_eq!(ok.endpoint, "http://127.0.0.1:8188");
        let defaulted = ComfyConfig::new("http://localhost").expect("localhost");
        assert_eq!(defaulted.authority, "localhost:8188");
        assert!(ComfyConfig::new("http://[::1]:8188").is_ok());
        assert!(ComfyConfig::new("http://127.0.0.2:8188").is_ok());
        for refused in [
            "https://127.0.0.1:8188",
            "http://192.168.1.9:8188",
            "http://10.0.0.5:8188",
            "http://example.com:8188",
            "http://user@127.0.0.1:8188",
            "http://127.0.0.1:8188/prompt",
            "http://127.0.0.1:8188?client=1",
            "127.0.0.1:8188",
            "",
        ] {
            let err = ComfyConfig::new(refused).expect_err("refused endpoint");
            assert_eq!(err.code, COMFY_UNPROTECTED_TRANSPORT, "{refused}");
        }
    }

    #[test]
    fn params_roundtrip_through_the_shared_input() {
        let p = params();
        assert_eq!(
            ImageParams::from_input(&p.to_input()).expect("roundtrip"),
            p
        );
        let zero = RenderInput {
            frame: 1,
            count: 0,
            fps: 512,
            end_cm: 512,
        };
        assert!(ImageParams::from_input(&zero).is_err());
    }

    #[test]
    fn material_identity_binds_prompt_and_workflow() {
        let a = material();
        let other_prompt =
            ComfyImageMaterial::builtin("a blue cube", "blurry", "model.safetensors", 7.0);
        assert_ne!(a.backend_name(), other_prompt.backend_name());
        assert_ne!(a.fingerprint(), other_prompt.fingerprint());
        assert!(a.backend_name().starts_with("comfy-image-v1+wf-"));
        assert!(a.base_revision().starts_with("comfy-workflow-"));
        assert_eq!(a.base_revision().len(), "comfy-workflow-".len() + 64);
        let input = params().to_input();
        assert_eq!(a.client_id(&input), a.client_id(&input));
        let other_seed = ImageParams {
            seed: 43,
            ..params()
        };
        assert_ne!(a.client_id(&input), a.client_id(&other_seed.to_input()));
        assert!(is_comfy_backend(&a.backend_name()));
        assert!(!is_comfy_backend("cpu-render-v1"));
    }

    #[test]
    fn bind_substitutes_typed_values_and_refuses_leftovers() {
        let bound = material().bind(params()).expect("bind");
        let sampler = &bound["3"]["inputs"];
        assert_eq!(sampler["seed"], serde_json::json!(42));
        assert_eq!(sampler["steps"], serde_json::json!(20));
        assert_eq!(sampler["cfg"], serde_json::json!(7.0));
        assert_eq!(
            bound["6"]["inputs"]["text"],
            serde_json::json!("a red cube")
        );
        assert_eq!(bound["5"]["inputs"]["width"], serde_json::json!(512));
        let mut broken = material();
        broken.workflow =
            serde_json::json!({"1": {"class_type": "X", "inputs": {"v": "{{saiakera.nope}}"}}});
        let err = broken.bind(params()).expect_err("unknown sentinel refuses");
        assert_eq!(err.code, COMFY_INVALID_WORKFLOW);
    }

    #[test]
    fn validate_refuses_modeless_builtin_and_nodeless_graphs() {
        let modeless = ComfyImageMaterial::builtin("p", "", "", 7.0);
        assert_eq!(
            modeless.validate().expect_err("needs model").code,
            COMFY_INVALID_WORKFLOW
        );
        let mut nodeless = material();
        nodeless.workflow = serde_json::json!({"1": {"inputs": {}}});
        assert_eq!(
            nodeless.validate().expect_err("no class_type").code,
            COMFY_INVALID_WORKFLOW
        );
        material().validate().expect("built-in material validates");
    }

    #[test]
    fn history_parsing_covers_pending_success_and_error() {
        let pending = serde_json::json!({});
        assert!(matches!(
            parse_history(&pending, "p1"),
            HistoryVerdict::Pending
        ));
        let success = serde_json::json!({
            "p1": {
                "status": {"status_str": "success", "completed": true},
                "outputs": {"9": {"images": [{"filename": "a.png", "subfolder": "sub", "type": "output"}]}}
            }
        });
        match parse_history(&success, "p1") {
            HistoryVerdict::Success(found) => {
                assert_eq!(found.filename, "a.png");
                assert_eq!(found.subfolder, "sub");
            }
            other => panic!("expected success, got {other:?}"),
        }
        let failed = serde_json::json!({
            "p1": {"status": {"status_str": "error", "completed": true, "messages": [["execution_error", {"exception_message": "boom"}]]}}
        });
        match parse_history(&failed, "p1") {
            HistoryVerdict::Failed(detail) => assert!(detail.contains("boom"), "{detail}"),
            other => panic!("expected failure, got {other:?}"),
        }
        let running =
            serde_json::json!({"p1": {"status": {"status_str": "running", "completed": false}}});
        assert!(matches!(
            parse_history(&running, "p1"),
            HistoryVerdict::Pending
        ));
    }

    #[test]
    fn http_framing_decodes_length_and_chunked() {
        let framed = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let parsed = try_parse(framed, 1024, false)
            .expect("complete")
            .expect("ok");
        assert_eq!(parsed.status, 200);
        assert_eq!(parsed.body, b"hello");
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n3\r\n!!&\r\n0\r\n\r\n";
        let parsed = try_parse(chunked, 1024, false)
            .expect("complete")
            .expect("ok");
        assert_eq!(parsed.body, b"hi!!&");
        let partial = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe";
        assert!(try_parse(partial, 1024, false).is_none());
        let oversized = b"HTTP/1.1 200 OK\r\nContent-Length: 99999\r\n\r\n";
        assert!(
            try_parse(oversized, 1024, false)
                .expect("answered")
                .is_err()
        );
    }

    fn catalog_fixture() -> Value {
        serde_json::json!({
            "CheckpointLoaderSimple": {
                "input": {"required": {"ckpt_name": [["pinned.safetensors", "other.safetensors"], {"tooltip": "m"}]}},
                "output": ["MODEL", "CLIP", "VAE"],
                "python_module": "comfy.sd",
                "category": "model/loaders",
                "display_name": "Load Checkpoint"
            },
            "AcmeCustomWidget": {
                "input": {
                    "required": {"widget": ["ACME_WIDGET", {"default": "x"}], "count": ["INT", {"default": 1}]},
                    "optional": {"gadget": ["ACME_GADGET_TYPE", {}]}
                },
                "output": ["ACME_OUTPUT"],
                "output_name": ["result"],
                "python_module": "custom_nodes.acme.widgets",
                "category": "acme",
                "description": "acme fixture"
            }
        })
    }

    #[test]
    fn catalog_revision_is_key_order_independent_and_stale_is_refused() {
        let a = ComfyCatalogSnapshot::from_object_info(&catalog_fixture()).expect("snapshot");
        let reordered: Value = serde_json::from_str(
            r#"{"AcmeCustomWidget":{"input":{"required":{"widget":["ACME_WIDGET",{"default":"x"}],"count":["INT",{"default":1}]},"optional":{"gadget":["ACME_GADGET_TYPE",{}]}},"output":["ACME_OUTPUT"],"output_name":["result"],"python_module":"custom_nodes.acme.widgets","category":"acme","description":"acme fixture"},"CheckpointLoaderSimple":{"input":{"required":{"ckpt_name":[["pinned.safetensors","other.safetensors"],{"tooltip":"m"}]}},"output":["MODEL","CLIP","VAE"],"python_module":"comfy.sd","category":"model/loaders","display_name":"Load Checkpoint"}}"#,
        )
        .expect("reordered fixture json");
        let b = ComfyCatalogSnapshot::from_object_info(&reordered).expect("snapshot");
        assert_eq!(a.revision(), b.revision());
        assert_eq!(a.node_count(), 2);
        assert_eq!(a.model_count(), 2);
        let stale = ComfyCatalogOptions {
            expected_revision: Some("0".repeat(64)),
            ..Default::default()
        };
        let err = a
            .search(&ComfyCatalogSearchRequest::default(), &stale)
            .expect_err("stale revision refuses");
        assert_eq!(err.code, COMFY_CATALOG_STALE);
        let current = ComfyCatalogOptions {
            expected_revision: Some(a.revision().to_string()),
            ..Default::default()
        };
        a.search(&ComfyCatalogSearchRequest::default(), &current)
            .expect("current revision searches");
    }

    #[test]
    fn catalog_search_separates_axes_and_paginates() {
        let snapshot =
            ComfyCatalogSnapshot::from_object_info(&catalog_fixture()).expect("snapshot");
        let options = ComfyCatalogOptions {
            required_models: vec!["pinned.safetensors".to_string(), "absent.gguf".to_string()],
            required_nodes: vec!["KSampler".to_string()],
            required_node_packages: vec![
                "custom_nodes.acme".to_string(),
                "no.such.pkg".to_string(),
            ],
            authorized: vec!["AcmeCustomWidget".to_string()],
            ..Default::default()
        };
        let page1 = snapshot
            .search(
                &ComfyCatalogSearchRequest {
                    query: String::new(),
                    kind: None,
                    limit: 3,
                    offset: 0,
                },
                &options,
            )
            .expect("page1");
        assert_eq!(page1.limit, 3);
        assert_eq!(page1.next_offset, Some(3));
        assert!(page1.total_matches > 3, "{}", page1.total_matches);
        let codes: Vec<&str> = page1
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect();
        assert_eq!(
            codes,
            vec![
                COMFY_DIAGNOSTIC_MODEL_MISSING,
                COMFY_DIAGNOSTIC_NODE_UNAVAILABLE,
                COMFY_DIAGNOSTIC_NODE_PACKAGE_MISSING
            ]
        );
        let acme = snapshot
            .search(
                &ComfyCatalogSearchRequest {
                    query: "acme".to_string(),
                    kind: Some("node".to_string()),
                    limit: 50,
                    offset: 0,
                },
                &options,
            )
            .expect("acme search");
        assert_eq!(acme.total_matches, 1);
        let entry = &acme.entries[0];
        assert_eq!(entry.id, "AcmeCustomWidget");
        assert!(entry.flags.custom && !entry.flags.known);
        assert!(entry.flags.observed && entry.flags.installed && entry.flags.compatible);
        assert!(entry.flags.authorized, "explicitly authorized only");
        assert!(!entry.flags.verified, "presence is not verification");
        assert_eq!(entry.output_types, vec!["ACME_OUTPUT".to_string()]);
        let missing = snapshot
            .search(
                &ComfyCatalogSearchRequest {
                    query: "KSampler".to_string(),
                    kind: None,
                    limit: 0,
                    offset: 0,
                },
                &options,
            )
            .expect("declared missing node searches");
        assert_eq!(missing.total_matches, 1);
        let entry = &missing.entries[0];
        assert!(entry.flags.declared && entry.flags.known);
        assert!(!entry.flags.observed && !entry.flags.installed);
        assert!(!entry.flags.obtainable && !entry.flags.compatible && !entry.flags.verified);
    }

    #[test]
    fn catalog_describe_preserves_unknown_custom_types_verbatim() {
        let snapshot =
            ComfyCatalogSnapshot::from_object_info(&catalog_fixture()).expect("snapshot");
        let card = snapshot
            .describe("AcmeCustomWidget", &ComfyCatalogOptions::default())
            .expect("describe custom");
        let widget = card
            .inputs
            .iter()
            .find(|input| input.name == "widget")
            .expect("widget input");
        assert_eq!(widget.input_type, "ACME_WIDGET");
        assert_eq!(widget.section, "required");
        let gadget = card
            .inputs
            .iter()
            .find(|input| input.name == "gadget")
            .expect("gadget input");
        assert_eq!(gadget.input_type, "ACME_GADGET_TYPE");
        assert_eq!(gadget.section, "optional");
        assert_eq!(card.outputs.len(), 1);
        assert_eq!(card.outputs[0].output_type, "ACME_OUTPUT");
        assert_eq!(card.outputs[0].name.as_deref(), Some("result"));
        assert!(!card.flags.verified && !card.flags.authorized);
        let model = snapshot
            .describe("pinned.safetensors", &ComfyCatalogOptions::default())
            .expect("describe model");
        assert_eq!(model.kind, "model");
        assert_eq!(
            model.loader_nodes,
            vec!["CheckpointLoaderSimple".to_string()]
        );
        let loader = snapshot
            .describe("CheckpointLoaderSimple", &ComfyCatalogOptions::default())
            .expect("describe loader");
        let ckpt = loader
            .inputs
            .iter()
            .find(|input| input.name == "ckpt_name")
            .expect("ckpt input");
        assert_eq!(ckpt.input_type, "list");
        assert_eq!(ckpt.values_total, 2);
        assert_eq!(ckpt.values[0], "pinned.safetensors");
        let err = snapshot
            .describe("KSampler", &ComfyCatalogOptions::default())
            .expect_err("declared but unobserved node");
        assert_eq!(err.code, COMFY_NODE_UNAVAILABLE);
        assert!(
            err.message.contains("declared but not observed"),
            "{}",
            err.message
        );
        let err = snapshot
            .describe("NeverDeclaredNode", &ComfyCatalogOptions::default())
            .expect_err("unknown node");
        assert_eq!(err.code, COMFY_NODE_UNAVAILABLE);
        assert!(err.message.contains("was not declared"), "{}", err.message);
    }

    fn prompt_fixture() -> Value {
        serde_json::json!({
            "CheckpointLoaderSimple": {
                "input": {"required": {"ckpt_name": [["pinned.safetensors", "other.safetensors"], {}]}},
                "output": ["MODEL", "CLIP", "VAE"],
                "python_module": "comfy.sd",
                "category": "model/loaders"
            },
            "CLIPTextEncode": {
                "input": {"required": {"text": ["STRING", {}], "clip": ["CLIP", {}]}},
                "output": ["CONDITIONING"],
                "python_module": "comfy.sd",
                "category": "conditioning"
            },
            "EmptyLatentImage": {
                "input": {"required": {"width": ["INT", {}], "height": ["INT", {}], "batch_size": ["INT", {}]}},
                "output": ["LATENT"],
                "python_module": "comfy.latent_formats",
                "category": "latent"
            },
            "KSampler": {
                "input": {"required": {
                    "seed": ["INT", {}], "steps": ["INT", {}], "cfg": ["FLOAT", {}],
                    "sampler_name": [["euler", "ddim"], {}], "scheduler": [["normal"], {}],
                    "denoise": ["FLOAT", {}], "model": ["MODEL", {}],
                    "positive": ["CONDITIONING", {}], "negative": ["CONDITIONING", {}],
                    "latent_image": ["LATENT", {}]
                }},
                "output": ["LATENT"],
                "python_module": "comfy.samplers",
                "category": "sampling"
            },
            "VAEDecode": {
                "input": {"required": {"samples": ["LATENT", {}], "vae": ["VAE", {}]}},
                "output": ["IMAGE"],
                "python_module": "comfy.latent",
                "category": "latent"
            },
            "SaveImage": {
                "input": {"required": {"filename_prefix": ["STRING", {}], "images": ["IMAGE", {}]}},
                "output": ["IMAGE"],
                "python_module": "comfy.nodes",
                "category": "image"
            },
            "AcmeCustomWidget": {
                "input": {
                    "required": {"widget": ["ACME_WIDGET", {}], "count": ["INT", {}]},
                    "optional": {"gadget": ["ACME_GADGET_TYPE", {}]}
                },
                "output": ["ACME_OUTPUT"],
                "output_name": ["result"],
                "python_module": "custom_nodes.acme.widgets",
                "category": "acme"
            }
        })
    }

    fn concrete_graph(seed: Value) -> Value {
        serde_json::json!({
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
            "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 64, "height": 64, "batch_size": 1}},
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red cube", "clip": ["4", 1]}},
            "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}},
            "3": {"class_type": "KSampler", "inputs": {
                "seed": seed, "steps": 4, "cfg": 7.0, "sampler_name": "euler",
                "scheduler": "normal", "denoise": 1.0, "model": ["4", 0],
                "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]
            }},
            "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
            "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "saiakera", "images": ["8", 0]}},
            "10": {"class_type": "AcmeCustomWidget", "inputs": {"widget": "anything-custom", "count": 3}}
        })
    }

    #[test]
    fn prompt_concrete_graph_validates_with_declared_requirements() {
        let snapshot = ComfyCatalogSnapshot::from_object_info(&prompt_fixture()).expect("snapshot");
        let graph = concrete_graph(serde_json::json!(42));
        let report = snapshot.validate_prompt(&graph, None).expect("report");
        assert_eq!(report.schema, COMFY_PROMPT_VALIDATION_SCHEMA);
        assert_eq!(report.catalog_revision, snapshot.revision());
        assert!(report.valid, "{:?}", report.diagnostics);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let req = &report.requirements;
        assert_eq!(req.schema, COMFY_GRAPH_REQUIREMENTS_SCHEMA);
        assert_eq!(req.nodes.len(), 8);
        assert!(req.nodes.iter().all(|node| node.status == "observed"));
        assert_eq!(
            req.node_packages,
            vec![
                "comfy.latent",
                "comfy.latent_formats",
                "comfy.nodes",
                "comfy.samplers",
                "comfy.sd",
                "custom_nodes.acme.widgets"
            ]
        );
        assert_eq!(req.models.len(), 1);
        assert_eq!(req.models[0].name.as_deref(), Some("pinned.safetensors"));
        assert_eq!(req.models[0].status, "declared");
        assert!(req.unresolved.is_empty(), "{:?}", req.unresolved);
    }

    #[test]
    fn prompt_stale_revision_is_refused_before_validation() {
        let snapshot = ComfyCatalogSnapshot::from_object_info(&prompt_fixture()).expect("snapshot");
        let err = snapshot
            .validate_prompt(
                &concrete_graph(serde_json::json!(42)),
                Some("0".repeat(64).as_str()),
            )
            .expect_err("stale refuses");
        assert_eq!(err.code, COMFY_PROMPT_STALE, "{err:?}");
        snapshot
            .validate_prompt(
                &concrete_graph(serde_json::json!(42)),
                Some(snapshot.revision()),
            )
            .expect("current revision validates");
    }

    #[test]
    fn prompt_semantic_faults_are_bounded_error_diagnostics() {
        let snapshot = ComfyCatalogSnapshot::from_object_info(&prompt_fixture()).expect("snapshot");
        let graph = serde_json::json!({
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
            "3": {"class_type": "KSampler", "inputs": {
                "seed": "not-a-number", "cfg": 7.0, "sampler_name": "euler",
                "scheduler": "normal", "denoise": 1.0, "model": ["4", 1],
                "positive": ["99", 0], "negative": ["4", 0], "latent_image": ["4", 9]
            }},
            "11": {"class_type": "GhostNode", "inputs": {}}
        });
        let report = snapshot.validate_prompt(&graph, None).expect("report");
        assert!(!report.valid);
        let codes: Vec<&str> = report
            .diagnostics
            .iter()
            .filter(|diag| diag.severity == "error")
            .map(|diag| diag.code.as_str())
            .collect();
        for expected in [
            COMFY_PROMPT_UNKNOWN_NODE,
            COMFY_PROMPT_MISSING_INPUT,
            COMFY_PROMPT_TYPE_MISMATCH,
            COMFY_PROMPT_DANGLING,
        ] {
            assert!(codes.contains(&expected), "{expected} in {codes:?}");
        }
        let ghost = report
            .requirements
            .nodes
            .iter()
            .find(|node| node.node_id == "11")
            .expect("ghost requirement");
        assert_eq!(ghost.status, "unknown");
        assert_eq!(ghost.python_module, None);
        assert!(
            report
                .requirements
                .unresolved
                .iter()
                .any(|entry| entry.contains("GhostNode")),
            "{:?}",
            report.requirements.unresolved
        );
    }

    #[test]
    fn prompt_unknown_fields_and_custom_types_are_preserved() {
        let snapshot = ComfyCatalogSnapshot::from_object_info(&prompt_fixture()).expect("snapshot");
        let mut graph = concrete_graph(serde_json::json!(42));
        graph["3"]["inputs"]["future_field"] = serde_json::json!({"new": [1, 2]});
        graph["10"]["inputs"]["gadget"] = serde_json::json!("literal-gadget");
        let report = snapshot.validate_prompt(&graph, None).expect("report");
        assert!(report.valid, "{:?}", report.diagnostics);
        assert!(
            report.diagnostics.iter().any(|diag| {
                diag.code == COMFY_PROMPT_UNKNOWN_INPUT && diag.severity == "unknown"
            }),
            "{:?}",
            report.diagnostics
        );
        assert!(
            canonical_json(&graph).contains("\"future_field\":{\"new\":[1,2]}"),
            "unknown field preserved verbatim"
        );
        // Custom port types compare verbatim: ACME_OUTPUT into
        // the ACME_WIDGET input is a mismatch, never coerced.
        graph["10"]["inputs"]["widget"] = serde_json::json!(["10", 0]);
        let report = snapshot.validate_prompt(&graph, None).expect("report");
        assert!(!report.valid);
        assert!(report.diagnostics.iter().any(|diag| {
            diag.code == COMFY_PROMPT_TYPE_MISMATCH && diag.node_id.as_deref() == Some("10")
        }));
    }

    #[test]
    fn prompt_u64_seed_is_preserved_digit_for_digit() {
        let snapshot = ComfyCatalogSnapshot::from_object_info(&prompt_fixture()).expect("snapshot");
        let graph = concrete_graph(Value::Number(u64::MAX.into()));
        let report = snapshot.validate_prompt(&graph, None).expect("report");
        assert!(report.valid, "{:?}", report.diagnostics);
        assert!(
            canonical_json(&graph).contains("18446744073709551615"),
            "u64 seed must not narrow or round at graph level"
        );
        // The declared v1 jobs tension stays explicit: the
        // same seed through the shared job input is refused
        // by RenderInput validation (frame clock 0..=65535),
        // which SAI-228 does not widen.
        let params = ImageParams {
            seed: 42,
            steps: 4,
            width: 64,
            height: 64,
        };
        assert_eq!(params.to_input().frame, 42);
    }

    #[test]
    fn prompt_template_sentinels_stay_unknown_not_errors() {
        let snapshot = ComfyCatalogSnapshot::from_object_info(&prompt_fixture()).expect("snapshot");
        let report = snapshot
            .validate_prompt(&builtin_workflow(), None)
            .expect("report");
        assert!(report.valid, "{:?}", report.diagnostics);
        assert!(
            report
                .diagnostics
                .iter()
                .all(|diag| diag.severity == "unknown")
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diag| diag.code == COMFY_PROMPT_UNRESOLVED),
            "{:?}",
            report.diagnostics
        );
        assert!(
            report
                .requirements
                .models
                .iter()
                .any(|model| { model.status == "unknown" && model.name.is_none() }),
            "{:?}",
            report.requirements.models
        );
        assert!(!report.requirements.unresolved.is_empty());
    }

    #[test]
    fn workflow_reader_enforces_the_byte_bound() {
        let ok = load_workflow_reader(std::io::Cursor::new(b"{\"1\":{}}".as_slice()))
            .expect("small document");
        assert!(ok.is_object());
        let oversized = vec![b'x'; MAX_WORKFLOW_BYTES + 1];
        let err =
            load_workflow_reader(std::io::Cursor::new(oversized)).expect_err("oversized refuses");
        assert_eq!(err.code, COMFY_INVALID_WORKFLOW);
    }

    #[test]
    fn canonical_json_sorts_keys_at_every_depth() {
        let a: Value =
            serde_json::from_str(r#"{"b":{"d":1,"c":2},"a":[3,{"y":1,"x":2}]}"#).expect("json");
        let b: Value =
            serde_json::from_str(r#"{"a":[3,{"x":2,"y":1}],"b":{"c":2,"d":1}}"#).expect("json");
        assert_eq!(canonical_json(&a), canonical_json(&b));
    }
}
