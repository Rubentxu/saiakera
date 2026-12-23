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
                return Err(HttpError::ambiguous(format!(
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
        return Some(Err(HttpError::ambiguous("response head exceeds its bound")));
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
            ChunkOutcome::Malformed(msg) => Some(Err(HttpError::ambiguous(msg))),
            ChunkOutcome::Incomplete if eof => Some(Err(HttpError::ambiguous(
                "chunked response ended before its terminal chunk",
            ))),
            ChunkOutcome::Incomplete => None,
        };
    }
    match length {
        Some(len) => {
            if len > max_body {
                return Some(Err(HttpError::ambiguous(format!(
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
                Err(HttpError::ambiguous(format!(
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

    #[test]
    fn canonical_json_sorts_keys_at_every_depth() {
        let a: Value =
            serde_json::from_str(r#"{"b":{"d":1,"c":2},"a":[3,{"y":1,"x":2}]}"#).expect("json");
        let b: Value =
            serde_json::from_str(r#"{"a":[3,{"x":2,"y":1}],"b":{"c":2,"d":1}}"#).expect("json");
        assert_eq!(canonical_json(&a), canonical_json(&b));
    }
}
