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
//! digest proves the unchanged parameters. Since SAI-260 the
//! declared [`crate::jobs::JobInput::Media`] carries the image
//! parameters for this backend under their own names
//! (`seed` — `0..=65535` in v1, the SAI-245 bound owned by the
//! seed field — `steps`, `width_px`, `height_px`); no
//! cinematic field carries generative meaning on this route.
//! Flat v1 inputs written before the union (with or without
//! the SAI-252 seed field) keep their legacy reading —
//! `seed <- frame`, `count`=steps, `fps`=width,
//! `end_cm`=height — exclusively in the legacy adapter
//! [`ImageParams::from_legacy_input`], so saved stores still
//! verify and resume. Prompt material that cannot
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
//! [`ImageParams`] binds the seed through the shared job
//! input's own seed field (`jobs.rs`, SAI-252), whose v1
//! executable range caps it at `0..=65535`; a graph with a
//! larger seed validates here but is refused at job submission
//! with a seed-named diagnostic. Validation never
//! submits, polls or executes (authoring stays execution-free).
//!
//! **Parameter variations with measured cache affinity
//! (SAI-236, key M07).** A generation can be iterated by
//! deriving immutable parameter variations from one approved
//! base ([`derive_variations`]): each variation clones the
//! base material and parameters, applies typed
//! [`ParamOverride`]s, revalidates through the same paths as
//! submission, and mints a deterministic variation id, so the
//! base is never mutated and the same derivation always
//! yields the same variation. Requested output targets are
//! selected against what the graph and catalog actually
//! support ([`select_output_targets`]); an explicit target
//! that is not a supported image sink refuses derivation.
//! Execution reuses this adapter and the job store wholesale
//! ([`execute_variation`] is a thin wrapper over
//! [`submit_and_execute`]): there is no new scheduler and no
//! Saiakera-owned cache — ComfyUI owns node caching and VRAM,
//! so this module only *measures*: what the server's history
//! actually reported ([`ComfyRunObservation`]), how long each
//! phase took, which outputs actually arrived, and which
//! instance/revision affinity the run measured against
//! ([`affinity_of`]). A run may claim reuse eligibility only
//! when every bound input classifies deterministic
//! ([`classify_graph_inputs`]); unknown or non-idempotent
//! inputs block the claim even when the server reports
//! cached nodes, and a warm timing alone never becomes a
//! cache hit. Partial-graph execution is not offered by the
//! legacy API, so subset requests are reported as
//! `unsupported_by_legacy_api` with full/partial delivery
//! measured against both the request and the supported
//! sinks. Incompatible profiles (different endpoint,
//! runtime instance or revision) never share mutable state:
//! each variation is an independent job, and affinity is a
//! measured label on its evidence, never a sharing channel.
use crate::jobs::{
    ExecPoint, JobError, JobGrant, JobInput, JobIntention, JobStore, MediaInput, OUTCOME_UNKNOWN,
    RenderBackend, RenderInput, SubmitOutcome, job_input_digest,
};
use crate::operation::{OperationContext, WorkUnits};
use schemars::JsonSchema;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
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
/// SAI-236: a variation derivation fell outside its stated
/// bounds (empty or oversized batch, a field overridden
/// twice, duplicate variation ids, or invalid parameters).
pub const COMFY_VARIATION_INVALID: &str = "comfy_variation_invalid";
/// SAI-236: an explicitly requested output target is not a
/// supported image sink of the bound graph; derivation is
/// refused instead of silently satisfying a different set.
pub const COMFY_OUTPUT_TARGET_UNSUPPORTED: &str = "comfy_output_target_unsupported";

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
pub(crate) fn canonical_json(value: &Value) -> String {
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

pub(crate) fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Image parameters carried by the shared job input for this
/// backend: `seed` (its own field since SAI-252), `count`=steps,
/// `fps`=width, `end_cm`=height (see the module docs for the
/// seed bound and the legacy reading).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ImageParams {
    /// KSampler seed (`0..=65535` in v1; carried by the job
    /// input's dedicated seed field, never by its frame).
    pub seed: u32,
    /// Sampling steps (`1..=65535`).
    pub steps: u32,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
}

/// The stable over-bound seed refusal (SAI-245, wording owned
/// by the SAI-252 seed field): whole value named, exact-graph
/// alternative stated, nothing submitted. Shared by
/// [`ImageParams::from_job_input`] and the legacy adapter
/// (values past `u32`) and validation, so every execution
/// seam refuses identically.
fn seed_bound_error(value: u64) -> JobError {
    JobError {
        code: crate::jobs::INVALID_INTENTION,
        message: format!(
            "seed {value} exceeds the v1 executable range 0..=65535 (generative seed field); \
             exact u64 seeds stay valid in graph authoring and validation, but \
             submission needs a seed within 0..=65535 — nothing was submitted"
        ),
        path: Some("comfy.params".to_string()),
    }
}

impl ImageParams {
    /// The evolved job input carrying these parameters
    /// (SAI-260): a [`JobInput::Media`] under the parameters'
    /// own names and units (`seed`, `steps`, `width_px`,
    /// `height_px`). No cinematic field is written: there is
    /// no `frame=0` placeholder and no `count`/`fps`/`end_cm`
    /// carrying steps or pixels. The raw seed value is
    /// carried unchecked, exactly as before, so validation at
    /// submission still refuses an over-bound seed whole with
    /// its stable diagnostic.
    pub fn to_job_input(self) -> JobInput {
        JobInput::Media(MediaInput {
            seed: crate::jobs::ExecutableSeed(u64::from(self.seed)),
            steps: self.steps,
            width_px: self.width,
            height_px: self.height,
        })
    }

    /// Reads the parameters back from an evolved media job
    /// input, field by own name, re-running the shared bounds
    /// validation. A legacy flat input is delegated to the
    /// legacy adapter ([`Self::from_legacy_input`]) — the only
    /// place the v1 aliasing is interpreted. A cinematic
    /// input declares no image parameters and refuses.
    ///
    /// # Errors
    /// [`crate::jobs::INVALID_INTENTION`] when the input is
    /// cinematic, a field cannot be an image parameter (zero
    /// steps or size) or the seed exceeds the v1 executable
    /// range.
    pub fn from_job_input(input: &JobInput) -> Result<Self, JobError> {
        match input {
            JobInput::Media(media) => {
                let seed_value = media.seed.get();
                let seed = u32::try_from(seed_value).map_err(|_| seed_bound_error(seed_value))?;
                let params = Self {
                    seed,
                    steps: media.steps,
                    width: media.width_px,
                    height: media.height_px,
                };
                params.validate()?;
                Ok(params)
            }
            JobInput::Legacy(legacy) => Self::from_legacy_input(legacy),
            JobInput::Cinematic(_) => Err(JobError {
                code: crate::jobs::INVALID_INTENTION,
                message: "a cinematic job input declares no image parameters (seed/steps/width_px/height_px); the comfy backend requires a media input".to_string(),
                path: Some("input.kind".to_string()),
            }),
        }
    }

    /// Legacy adapter (SAI-260): reads the parameters from a
    /// flat v1 job input, the only surviving interpretation
    /// of the old aliasing — steps from `count`, width from
    /// `fps`, height from `end_cm`, and the seed from the
    /// dedicated seed field when present, otherwise `seed <-
    /// frame` (pre-SAI-252 inputs, this backend only). No
    /// evolved route writes this form; it exists so stores
    /// saved before the union still verify, resume and render
    /// byte-identically (legacy digests are unchanged).
    ///
    /// # Errors
    /// [`crate::jobs::INVALID_INTENTION`] when a field cannot
    /// be an image parameter (zero steps or size) or the seed
    /// exceeds the v1 executable range.
    pub fn from_legacy_input(input: &RenderInput) -> Result<Self, JobError> {
        let seed_value = input.generative_seed();
        let seed = u32::try_from(seed_value).map_err(|_| seed_bound_error(seed_value))?;
        let params = Self {
            seed,
            steps: input.count,
            width: input.fps,
            height: input.end_cm,
        };
        params.validate()?;
        Ok(params)
    }

    pub(crate) fn validate(self) -> Result<(), JobError> {
        let bad = |message: &str| JobError {
            code: crate::jobs::INVALID_INTENTION,
            message: message.to_string(),
            path: Some("comfy.params".to_string()),
        };
        // SAI-245 bound, SAI-252 ownership: the executable seed
        // range is enforced here, at every execution-bound seam
        // (submit, recipe compile and run, variation
        // derivation), never by narrowing — the value is
        // refused whole, before any effect. The bound belongs
        // to the generative seed field, not to the cinematic
        // frame clock. Exact u64 seeds remain valid in graph
        // authoring/validation (`validate_prompt`).
        if self.seed > u32::from(u16::MAX) {
            return Err(seed_bound_error(u64::from(self.seed)));
        }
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
    pub fn client_id(&self, input: &JobInput) -> String {
        blake3_hex(
            format!(
                "saiakera-comfy-v1:{}:{}:{}",
                self.workflow_digest(),
                self.fingerprint(),
                job_input_digest(input)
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
        let input = params.to_job_input();
        JobIntention {
            project_id: project_id.into(),
            owner: owner.into(),
            idempotency_key: idempotency_key.into(),
            base_revision: self.base_revision(),
            backend: self.backend_name(),
            input_digest: job_input_digest(&input),
            input,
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

/// One delivered image output, attributed to the graph node
/// that produced it (SAI-236: every output is measured, not
/// just the first, so full/partial delivery is observable).
#[derive(Clone, Debug, PartialEq, Eq)]
struct NamedImageRef {
    node_id: String,
    reference: ImageRef,
}

#[derive(Debug)]
enum HistoryVerdict {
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
    /// Input names per class in `/object_info` document order
    /// (required section entries in served order, then optional
    /// ones), when the snapshot was built from the served text
    /// (SAI-229 visual widget mapping). From a parsed `Value`
    /// the order is map order and is marked unordered: the
    /// frontend lays widgets out in served order, so an
    /// unordered snapshot must not guess a mapping.
    input_order: std::collections::BTreeMap<String, Vec<String>>,
    /// True when `input_order` follows the served document.
    input_order_document_ordered: bool,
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

/// Input names per class read from a parsed document value
/// (required entries, then optional), in map order. Marks a
/// snapshot whose order is *not* trusted as served order.
fn value_input_order(document: &Value) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let Some(classes) = document.as_object() else {
        return out;
    };
    for (class, raw) in classes {
        let mut names: Vec<String> = Vec::new();
        if let Some(sections) = raw.get("input").and_then(Value::as_object) {
            for section in ["required", "optional"] {
                if let Some(fields) = sections.get(section).and_then(Value::as_object) {
                    for name in fields.keys() {
                        if !names.contains(name) {
                            names.push(name.clone());
                        }
                    }
                }
            }
        }
        out.insert(class.clone(), names);
    }
    out
}

/// Order-collecting parse of an `/object_info` document:
/// class -> input names in served order. `serde_json` hands
/// map keys to the visitor in document order regardless of
/// the `Value` map representation, so this recovers the
/// frontend widget order from the served text alone.
struct OrderedInputNames(std::collections::BTreeMap<String, Vec<String>>);

/// One input-section map (`required`/`optional`): its input
/// names in served order, specs ignored.
struct OrderedNameMap(Vec<String>);

impl<'de> Deserialize<'de> for OrderedNameMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedNameMap;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an input section object")
            }
            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut names = Vec::new();
                while let Some(name) = access.next_key::<String>()? {
                    let _ = access.next_value::<IgnoredAny>()?;
                    names.push(name);
                }
                Ok(OrderedNameMap(names))
            }
        }
        deserializer.deserialize_map(V)
    }
}

/// The `input` object of one class: section names in served
/// order, flattened to input names in served order.
struct OrderedSections(Vec<String>);

impl<'de> Deserialize<'de> for OrderedSections {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedSections;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an input sections object")
            }
            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut names: Vec<String> = Vec::new();
                while let Some(_section) = access.next_key::<String>()? {
                    for name in access.next_value::<OrderedNameMap>()?.0 {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
                Ok(OrderedSections(names))
            }
        }
        deserializer.deserialize_map(V)
    }
}

impl<'de> Deserialize<'de> for OrderedInputNames {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ClassInputs(Vec<String>);
        impl<'de> Deserialize<'de> for ClassInputs {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = ClassInputs;
                    fn expecting(
                        &self,
                        formatter: &mut std::fmt::Formatter<'_>,
                    ) -> std::fmt::Result {
                        formatter.write_str("one node class entry")
                    }
                    fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
                    where
                        A: MapAccess<'de>,
                    {
                        let mut names: Vec<String> = Vec::new();
                        while let Some(key) = access.next_key::<String>()? {
                            if key == "input" {
                                let sections = access.next_value::<OrderedSections>()?.0;
                                for name in sections {
                                    if !names.contains(&name) {
                                        names.push(name);
                                    }
                                }
                            } else {
                                let _ = access.next_value::<IgnoredAny>()?;
                            }
                        }
                        Ok(ClassInputs(names))
                    }
                }
                deserializer.deserialize_map(V)
            }
        }
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedInputNames;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an /object_info catalog object")
            }
            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut out: std::collections::BTreeMap<String, Vec<String>> =
                    std::collections::BTreeMap::new();
                while let Some(class) = access.next_key::<String>()? {
                    // Class entry: only its `input` order
                    // matters; every other field is ignored.
                    let inputs = access.next_value::<ClassInputs>()?;
                    out.insert(class, inputs.0);
                }
                Ok(OrderedInputNames(out))
            }
        }
        deserializer.deserialize_map(V)
    }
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
            input_order: value_input_order(document),
            input_order_document_ordered: false,
        })
    }

    /// Like [`Self::from_object_info`] from the served
    /// `/object_info` text: the same snapshot and revision,
    /// plus each class's input names in served document order
    /// (the order the frontend lays out widgets, SAI-229).
    /// Parsing the text with an order-collecting visitor
    /// recovers that order without changing `Value` semantics
    /// anywhere else.
    ///
    /// # Errors
    /// As [`Self::from_object_info`], plus
    /// [`COMFY_INCOMPATIBLE`] when the text is not JSON.
    pub fn from_object_info_text(text: &str) -> Result<Self, JobError> {
        let document: Value = serde_json::from_str(text)
            .map_err(|_| job_err(COMFY_INCOMPATIBLE, "/object_info did not return JSON"))?;
        let mut snapshot = Self::from_object_info(&document)?;
        if let Ok(ordered) = serde_json::from_str::<OrderedInputNames>(text) {
            snapshot.input_order = ordered.0;
            snapshot.input_order_document_ordered = true;
        }
        Ok(snapshot)
    }

    /// Input names of one observed class in served document
    /// order, when this snapshot carries it.
    pub fn input_order(&self, class_type: &str) -> Option<&[String]> {
        self.input_order.get(class_type).map(Vec::as_slice)
    }

    /// Whether [`Self::input_order`] follows served document
    /// order (built from text or a live fetch) rather than
    /// parsed-map order.
    pub fn inputs_document_ordered(&self) -> bool {
        self.input_order_document_ordered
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

    /// Whether this snapshot catalogs node class
    /// `class_type` at all (SAI-230 catalog comparison).
    pub fn catalogs_node(&self, class_type: &str) -> bool {
        self.nodes.contains_key(class_type)
    }

    /// Observed `python_module` of one cataloged class
    /// (SAI-230 catalog comparison); `None` when the
    /// class is not cataloged, `Some("")` when the
    /// server spelled no module for it.
    pub fn node_python_module(&self, class_type: &str) -> Option<&str> {
        self.nodes
            .get(class_type)
            .map(|node| node.python_module.as_str())
    }

    /// Whether this snapshot catalogs model file `name`
    /// (SAI-230 catalog comparison).
    pub fn catalogs_model(&self, name: &str) -> bool {
        self.models.contains_key(name)
    }

    /// Node class types cataloged in this snapshot, in
    /// sorted order (SAI-234 staged-runtime smoke: the
    /// exact cataloged set a recipe smoke verifies
    /// against, without re-fetching the catalog).
    pub fn node_class_types(&self) -> Vec<String> {
        self.nodes.keys().cloned().collect()
    }

    /// Model filenames cataloged in this snapshot, in
    /// sorted order (SAI-234 staged-runtime smoke).
    pub fn model_names(&self) -> Vec<String> {
        self.models.keys().cloned().collect()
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
    // SAI-229: keep the served input order for visual widget
    // mapping; the parsed value alone has already lost it.
    if let Ok(text) = std::str::from_utf8(&response.body)
        && let Ok(ordered) = serde_json::from_str::<OrderedInputNames>(text)
    {
        snapshot.input_order = ordered.0;
        snapshot.input_order_document_ordered = true;
    }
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

// ---------------------------------------------------------------------------
// SAI-229: blueprint import and composition. API prompts and
// visual (frontend) workflow JSON import separately into one
// blueprint record that preserves the source document verbatim
// beside the compiled API graph (AC1), expands supported
// subgraphs (upstream `definitions.subgraphs` shape), and
// refuses unsupported frontend-only behavior with actionable
// diagnostics instead of dropping fields silently (AC3).
// Dependency extraction reuses the SAI-228 requirements shape:
// with a catalog snapshot the compiled prompt is validated by
// `validate_prompt` and its requirements are carried over;
// without one, nodes/models stay `unknown` and are reported,
// never invented (AC5). Nothing here submits or executes: a
// compiled blueprint prompt submits through the same job
// contract as any composed graph (`media image --workflow=-`).

/// Schema of one imported blueprint record.
pub const COMFY_BLUEPRINT_SCHEMA: &str = "saiakera.comfy-blueprint.v1";
/// Schema of a composed two-fragment blueprint manifest.
pub const COMFY_BLUEPRINT_COMPOSITION_SCHEMA: &str = "saiakera.comfy-blueprint-composition.v1";
/// Diagnostic code for unsupported frontend-only behavior
/// (muted/bypassed nodes, App Mode bindings, group nodes,
/// unexpandable subgraphs): import refuses the document.
pub const COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED: &str = "comfy_blueprint_frontend_unsupported";
/// Diagnostic code (severity `unknown`) for a classified
/// frontend-only field that does not reach the compiled
/// prompt (canvas groups, the seed control widget): it is
/// named here and preserved verbatim in the retained source,
/// never dropped silently.
pub const COMFY_BLUEPRINT_FRONTEND_FIELD: &str = "comfy_blueprint_frontend_field";
/// Diagnostic code for a source document that is not a
/// bounded API prompt or visual workflow at all.
pub const COMFY_BLUEPRINT_INVALID_SOURCE: &str = "comfy_blueprint_invalid_source";
/// Diagnostic code for `widgets_values` that cannot be mapped
/// onto the observed widget inputs of a node class.
pub const COMFY_BLUEPRINT_WIDGET_MISMATCH: &str = "comfy_blueprint_widget_mismatch";
/// Diagnostic code for a link naming a node the document
/// does not contain (or a boundary that cannot be resolved).
pub const COMFY_BLUEPRINT_DANGLING: &str = "comfy_blueprint_dangling_reference";
/// Diagnostic code for a composition connection naming a port
/// the fragment does not spell.
pub const COMFY_BLUEPRINT_PORT_UNKNOWN: &str = "comfy_blueprint_port_unknown";
/// Diagnostic code for a malformed composition connection
/// (unknown fragment, duplicate target, bad fragment name).
pub const COMFY_BLUEPRINT_CONNECTION_INVALID: &str = "comfy_blueprint_connection_invalid";
/// Diagnostic code (severity `unknown`) for a document field
/// outside the imported shape; the field stays verbatim in
/// the retained source and in the compiled prompt where the
/// API format carries it.
pub const COMFY_BLUEPRINT_UNKNOWN_FIELD: &str = "comfy_blueprint_unknown_field";
/// Maximum diagnostics kept in one blueprint import/compose.
pub const MAX_BLUEPRINT_DIAGNOSTICS: usize = 256;
/// Maximum subgraph expansion depth (nesting levels).
pub const MAX_BLUEPRINT_SUBGRAPH_DEPTH: usize = 8;
/// Source kind of an API-format prompt import.
pub const BLUEPRINT_SOURCE_API: &str = "api_prompt";
/// Source kind of a visual workflow import.
pub const BLUEPRINT_SOURCE_VISUAL: &str = "visual_workflow";

/// One bounded blueprint finding. Severity `error` refuses
/// the import or composition; severity `unknown` records a
/// classified-but-preserved field or unresolved requirement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintDiagnostic {
    /// Stable code (`comfy_blueprint_*` and siblings).
    pub code: String,
    /// `"error"` or `"unknown"`.
    pub severity: String,
    /// Visual or graph node id the finding is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Input or document field the finding is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// One-line English explanation.
    pub message: String,
}

/// One explicit output port of an imported or composed
/// blueprint. `name` is `"<node>.<output_name>"` when the
/// catalog snapshot spells the output name, otherwise
/// `"<node>#<index>"`; `port_type` is the raw observed type
/// verbatim, or `"unknown"` when unobserved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintPort {
    /// Port addressable name, unique within the blueprint.
    pub name: String,
    /// Graph node id the port originates from.
    pub node_id: String,
    /// Output index on that node.
    pub output_index: usize,
    /// Raw output type verbatim, or `"unknown"`.
    pub port_type: String,
    /// `"observed"` or `"unknown"`.
    pub status: String,
}

/// One imported blueprint: the verbatim source document, the
/// compiled API graph beside it, explicit ports, declared
/// requirements and classified diagnostics. Serializing and
/// re-reading this record changes nothing (round-trip).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprint {
    /// Blueprint schema (`saiakera.comfy-blueprint.v1`).
    pub schema: String,
    /// `"api_prompt"` or `"visual_workflow"`.
    pub source_kind: String,
    /// Blake3 of the canonical source document.
    pub source_digest: String,
    /// The original document, verbatim.
    pub source: Value,
    /// Catalog revision requirements were derived under;
    /// empty when no snapshot was supplied.
    pub catalog_revision: String,
    /// Compiled API-format graph (`{id: {class_type, inputs}}`).
    pub prompt: Value,
    /// Blake3 of the canonical compiled prompt.
    pub workflow_digest: String,
    /// Explicit output ports, in node-id order.
    pub ports: Vec<ComfyBlueprintPort>,
    /// Declared requirements (`saiakera.comfy-graph-requirements.v1`).
    pub requirements: ComfyGraphRequirements,
    /// Bounded classified findings, deterministic order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyBlueprintDiagnostic>,
    /// Expanded subgraph instance ids, in expansion order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded_subgraphs: Vec<String>,
}

/// One explicit composition connection: rewires one target
/// input of one fragment to one named output port of another
/// (or the same) fragment. The replaced value stays
/// recoverable from the retained fragment sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintConnection {
    /// Fragment name spelling `from_port`.
    pub from_fragment: String,
    /// Named port in that fragment's port list.
    pub from_port: String,
    /// Fragment name owning the target input.
    pub to_fragment: String,
    /// Original node id of the target input in its fragment.
    pub to_node_id: String,
    /// Input name to rewire.
    pub to_input: String,
}

/// Retained provenance of one composed fragment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyComposedSource {
    /// Fragment name chosen at composition.
    pub name: String,
    /// `"api_prompt"` or `"visual_workflow"`.
    pub source_kind: String,
    /// Source digest recorded at import.
    pub source_digest: String,
    /// Compiled-prompt digest recorded at import.
    pub prompt_digest: String,
    /// The fragment's original document, verbatim.
    pub source: Value,
}

/// Stable id mapping of one composed node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyBlueprintIdMap {
    /// Fragment the node came from.
    pub fragment: String,
    /// Node id inside its fragment prompt.
    pub original_id: String,
    /// Node id in the composed prompt (`"<fragment>/<original>"`).
    pub composed_id: String,
}

/// A composed two-fragment blueprint: the executable merged
/// prompt, the applied connections, the stable id map and
/// the retained sources with their dependency manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyComposedBlueprint {
    /// Composition schema (`saiakera.comfy-blueprint-composition.v1`).
    pub schema: String,
    /// Catalog revision requirements were derived under;
    /// empty when no snapshot was supplied.
    pub catalog_revision: String,
    /// Merged API-format graph, ready to submit unchanged.
    pub prompt: Value,
    /// Blake3 of the canonical composed prompt.
    pub workflow_digest: String,
    /// Retained fragment sources, in composition order.
    pub sources: Vec<ComfyComposedSource>,
    /// Stable remapped node ids, fragment then node order.
    pub id_map: Vec<ComfyBlueprintIdMap>,
    /// Connections applied, in caller order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<ComfyBlueprintConnection>,
    /// Explicit ports of the composed prompt.
    pub ports: Vec<ComfyBlueprintPort>,
    /// Declared requirements of the composed prompt.
    pub requirements: ComfyGraphRequirements,
    /// Bounded classified findings, deterministic order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<ComfyBlueprintDiagnostic>,
}

/// Blueprint import/composition refusal carrying every
/// bounded diagnostic collected, so a caller sees all
/// actionable findings at once instead of the first only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComfyBlueprintError {
    /// Collected diagnostics (at least one, first is headline).
    pub diagnostics: Vec<ComfyBlueprintDiagnostic>,
}

impl ComfyBlueprintError {
    /// Headline stable code: the first error diagnostic's
    /// code (classified `unknown` findings never headline a
    /// refusal), else the first diagnostic's.
    pub fn code(&self) -> &str {
        self.diagnostics
            .iter()
            .find(|diag| diag.severity == "error")
            .or_else(|| self.diagnostics.first())
            .map(|diag| diag.code.as_str())
            .unwrap_or(COMFY_BLUEPRINT_INVALID_SOURCE)
    }

    fn from_job(error: JobError) -> Self {
        Self {
            diagnostics: vec![ComfyBlueprintDiagnostic {
                code: error.code.to_string(),
                severity: "error".to_string(),
                node_id: None,
                field: error.path.clone(),
                message: error.message.clone(),
            }],
        }
    }
}

impl std::fmt::Display for ComfyBlueprintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let errors: Vec<&str> = self
            .diagnostics
            .iter()
            .filter(|diag| diag.severity == "error")
            .map(|diag| diag.message.as_str())
            .collect();
        let messages: Vec<&str> = if errors.is_empty() {
            self.diagnostics
                .iter()
                .map(|diag| diag.message.as_str())
                .collect()
        } else {
            errors
        };
        write!(formatter, "{}: {}", self.code(), messages.join("; "))
    }
}

impl std::error::Error for ComfyBlueprintError {}

impl Serialize for ComfyBlueprintError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: String,
            diagnostics: &'a [ComfyBlueprintDiagnostic],
        }
        Body {
            error: Detail {
                code: self.code(),
                message: self.to_string(),
                diagnostics: &self.diagnostics,
            },
        }
        .serialize(serializer)
    }
}

impl From<JobError> for ComfyBlueprintError {
    fn from(error: JobError) -> Self {
        Self::from_job(error)
    }
}

fn push_blueprint_diag(
    diagnostics: &mut Vec<ComfyBlueprintDiagnostic>,
    code: &str,
    severity: &str,
    node_id: Option<String>,
    field: Option<String>,
    message: String,
) {
    if diagnostics.len() < MAX_BLUEPRINT_DIAGNOSTICS {
        diagnostics.push(ComfyBlueprintDiagnostic {
            code: code.to_string(),
            severity: severity.to_string(),
            node_id,
            field,
            message,
        });
    }
}

fn blueprint_diagnostic_from_prompt(diag: &ComfyPromptDiagnostic) -> ComfyBlueprintDiagnostic {
    ComfyBlueprintDiagnostic {
        code: diag.code.clone(),
        severity: diag.severity.clone(),
        node_id: diag.node_id.clone(),
        field: diag.input.clone(),
        message: diag.message.clone(),
    }
}

/// Structural link check shared by snapshot-less imports:
/// every `[target, index]` input must name a graph node.
fn check_prompt_links(prompt: &Value, diagnostics: &mut Vec<ComfyBlueprintDiagnostic>) {
    let Some(nodes) = prompt.as_object() else {
        return;
    };
    for (node_id, node) in nodes {
        let Some(inputs) = node.get("inputs").and_then(Value::as_object) else {
            continue;
        };
        for (name, value) in inputs {
            if let Some((target, _index)) = as_prompt_link(value)
                && !nodes.contains_key(&target)
            {
                push_blueprint_diag(
                    diagnostics,
                    COMFY_BLUEPRINT_DANGLING,
                    "error",
                    Some(node_id.clone()),
                    Some(name.clone()),
                    format!(
                        "node \"{node_id}\" input \"{name}\" links from \"{target}\", which is not a graph node"
                    ),
                );
            }
        }
    }
}

/// Explicit ports of a compiled prompt: every observed
/// output of a snapshot-seen class (named when spelled,
/// indexed otherwise), plus every referenced output index of
/// an unobserved class at status `unknown`.
fn derive_blueprint_ports(
    prompt: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Vec<ComfyBlueprintPort> {
    let mut ports: Vec<ComfyBlueprintPort> = Vec::new();
    let Some(nodes) = prompt.as_object() else {
        return ports;
    };
    let mut referenced: std::collections::BTreeMap<String, Vec<usize>> =
        std::collections::BTreeMap::new();
    for node in nodes.values() {
        if let Some(inputs) = node.get("inputs").and_then(Value::as_object) {
            for value in inputs.values() {
                if let Some((target, index)) = as_prompt_link(value) {
                    let seen = referenced.entry(target).or_default();
                    if !seen.contains(&index) {
                        seen.push(index);
                    }
                }
            }
        }
    }
    for (node_id, node) in nodes {
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let observed = snapshot.and_then(|snap| snap.nodes.get(class_type));
        match observed {
            Some(catalog) => {
                let types = node_output_types(&catalog.raw);
                let names = raw_string_list(catalog.raw.get("output_name"), 16);
                for (index, port_type) in types.iter().enumerate() {
                    let spelled = names.get(index).filter(|name| !name.is_empty());
                    let name = match spelled {
                        Some(spelled) => format!("{node_id}.{spelled}"),
                        None => format!("{node_id}#{index}"),
                    };
                    ports.push(ComfyBlueprintPort {
                        name,
                        node_id: node_id.clone(),
                        output_index: index,
                        port_type: port_type.clone(),
                        status: "observed".to_string(),
                    });
                }
            }
            None => {
                if let Some(indices) = referenced.get(node_id) {
                    for index in indices {
                        ports.push(ComfyBlueprintPort {
                            name: format!("{node_id}#{index}"),
                            node_id: node_id.clone(),
                            output_index: *index,
                            port_type: "unknown".to_string(),
                            status: "unknown".to_string(),
                        });
                    }
                }
            }
        }
    }
    ports
}

/// Snapshot-less requirements: every node stays `unknown`
/// with a bounded unresolved entry; literal model filenames
/// are still extracted where a string input plainly names
/// one (the suffix heuristic the catalog collects models
/// with), reported, never upgraded to observed.
fn shallow_blueprint_requirements(prompt: &Value) -> ComfyGraphRequirements {
    let mut nodes: Vec<ComfyGraphNodeRequirement> = Vec::new();
    let mut models: std::collections::BTreeMap<String, ComfyGraphModelRequirement> =
        std::collections::BTreeMap::new();
    let mut unresolved: Vec<String> = Vec::new();
    if let Some(graph) = prompt.as_object() {
        for (node_id, node) in graph {
            let class_type = node
                .get("class_type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            nodes.push(ComfyGraphNodeRequirement {
                node_id: node_id.clone(),
                class_type: class_type.clone(),
                python_module: None,
                status: "unknown".to_string(),
            });
            push_unresolved(
                &mut unresolved,
                format!(
                    "node \"{node_id}\" class \"{class_type}\" has no observed node package or schema"
                ),
            );
            if let Some(inputs) = node.get("inputs").and_then(Value::as_object) {
                for value in inputs.values() {
                    if let Some(text) = value.as_str() {
                        let lower = text.to_ascii_lowercase();
                        if MODEL_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix)) {
                            models.entry(text.to_string()).or_insert_with(|| {
                                ComfyGraphModelRequirement {
                                    name: Some(text.to_string()),
                                    status: "declared".to_string(),
                                    detail: String::new(),
                                }
                            });
                        }
                    }
                }
            }
        }
    }
    ComfyGraphRequirements {
        schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
        catalog_revision: String::new(),
        nodes,
        node_packages: Vec::new(),
        models: models.into_values().collect(),
        unresolved,
    }
}

/// Shared import tail: structural link check, then (with a
/// snapshot) authoritative SAI-228 validation whose errors
/// refuse the import and whose requirements are carried
/// over; without one, shallow `unknown` requirements.
#[allow(clippy::too_many_arguments)]
fn finish_blueprint_import(
    source_kind: &str,
    source: Value,
    prompt: Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
    mut diagnostics: Vec<ComfyBlueprintDiagnostic>,
    expanded_subgraphs: Vec<String>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    check_prompt_links(&prompt, &mut diagnostics);
    let source_digest = blake3_hex(canonical_json(&source).as_bytes());
    let workflow_digest = blake3_hex(canonical_json(&prompt).as_bytes());
    let (catalog_revision, requirements) = match snapshot {
        Some(snapshot) => {
            let report = snapshot
                .validate_prompt(&prompt, expected_revision)
                .map_err(ComfyBlueprintError::from_job)?;
            for diag in &report.diagnostics {
                diagnostics.push(blueprint_diagnostic_from_prompt(diag));
            }
            if !report.valid {
                return Err(ComfyBlueprintError { diagnostics });
            }
            (
                report.requirements.catalog_revision.clone(),
                report.requirements,
            )
        }
        None => (String::new(), shallow_blueprint_requirements(&prompt)),
    };
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    let ports = derive_blueprint_ports(&prompt, snapshot);
    Ok(ComfyBlueprint {
        schema: COMFY_BLUEPRINT_SCHEMA.to_string(),
        source_kind: source_kind.to_string(),
        source_digest,
        source,
        catalog_revision,
        prompt,
        workflow_digest,
        ports,
        requirements,
        diagnostics,
        expanded_subgraphs,
    })
}

/// Imports one ComfyUI API-format prompt
/// (`{id: {class_type, inputs}}`) as a blueprint, separately
/// from visual workflow import. The source document is
/// preserved verbatim beside the compiled graph (here the
/// same document: API prompts need no conversion), unknown
/// node fields stay in the graph and are named as `unknown`
/// diagnostics, and dangling links refuse the import. With
/// `snapshot`, the graph is additionally validated against
/// that authoritative revision (stale expected revisions and
/// semantic errors refuse, SAI-228 codes carried over).
///
/// # Errors
/// [`ComfyBlueprintError`] with bounded diagnostics:
/// [`COMFY_BLUEPRINT_INVALID_SOURCE`] for a non-graph
/// document, [`COMFY_BLUEPRINT_DANGLING`] for links to absent
/// nodes, [`COMFY_PROMPT_STALE`] for a revision mismatch,
/// and the SAI-228 validation codes for snapshot errors.
pub fn import_api_prompt(
    source: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let mut diagnostics: Vec<ComfyBlueprintDiagnostic> = Vec::new();
    let invalid = |diagnostics: &mut Vec<ComfyBlueprintDiagnostic>, message: String| {
        push_blueprint_diag(
            diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            None,
            message,
        );
    };
    let Some(nodes) = source.as_object() else {
        invalid(
            &mut diagnostics,
            "API prompt must be a JSON object of nodes".to_string(),
        );
        return Err(ComfyBlueprintError { diagnostics });
    };
    if nodes.is_empty() || nodes.len() > 512 {
        invalid(
            &mut diagnostics,
            format!("API prompt node count {} is outside 1..=512", nodes.len()),
        );
        return Err(ComfyBlueprintError { diagnostics });
    }
    for (node_id, node) in nodes {
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty());
        if class_type.is_none() {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_INVALID_SOURCE,
                "error",
                Some(node_id.clone()),
                Some("class_type".to_string()),
                format!("prompt node \"{node_id}\" has no class_type string"),
            );
            continue;
        }
        if let Some(inputs) = node.get("inputs")
            && !inputs.is_object()
        {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_INVALID_SOURCE,
                "error",
                Some(node_id.clone()),
                Some("inputs".to_string()),
                format!("prompt node \"{node_id}\" inputs must be an object"),
            );
        }
        if let Some(fields) = node.as_object() {
            for field in fields.keys() {
                if field != "class_type" && field != "inputs" {
                    push_blueprint_diag(
                        &mut diagnostics,
                        COMFY_BLUEPRINT_UNKNOWN_FIELD,
                        "unknown",
                        Some(node_id.clone()),
                        Some(field.clone()),
                        format!(
                            "prompt node \"{node_id}\" field \"{field}\" is outside the API node shape; preserved verbatim in the graph"
                        ),
                    );
                }
            }
        }
    }
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    finish_blueprint_import(
        BLUEPRINT_SOURCE_API,
        source.clone(),
        source.clone(),
        snapshot,
        expected_revision,
        diagnostics,
        Vec::new(),
    )
}

/// Visual node/link ids print as integers in saved workflows
/// and as strings after frontend rewrites; both name the same
/// node. Canonical form here is the plain string form.
fn vis_id_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => number
            .as_i64()
            .map(|id| id.to_string())
            .or_else(|| number.as_u64().map(|id| id.to_string()))
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|float| float.fract() == 0.0)
                    .map(|float| format!("{}", float as i64))
            }),
        _ => None,
    }
}

fn vis_usize(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| value.as_i64().and_then(|n| usize::try_from(n).ok()))
}

/// One parsed visual link, either the 0.4 tuple form
/// `[id, origin, origin_slot, target, target_slot, type]` or
/// the v1 object form (subgraph-internal links always use
/// the object form upstream).
#[derive(Clone, Debug)]
struct VisLink {
    id: i64,
    src: String,
    src_slot: usize,
    dst: String,
    dst_slot: usize,
    #[allow(dead_code)]
    typ: String,
}

fn parse_vis_link(value: &Value) -> Option<VisLink> {
    if let Some(cells) = value.as_array() {
        if cells.len() < 5 {
            return None;
        }
        return Some(VisLink {
            id: cells[0].as_i64()?,
            src: vis_id_string(&cells[1])?,
            src_slot: vis_usize(&cells[2])?,
            dst: vis_id_string(&cells[3])?,
            dst_slot: vis_usize(&cells[4])?,
            typ: cells
                .get(5)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        });
    }
    let field = |names: &[&str]| -> Option<Value> {
        names.iter().find_map(|name| value.get(*name).cloned())
    };
    Some(VisLink {
        id: field(&["id"])?.as_i64()?,
        src: vis_id_string(&field(&["origin_id", "src", "source_id"])?)?,
        src_slot: vis_usize(&field(&["origin_slot", "src_slot", "source_slot"])?)?,
        dst: vis_id_string(&field(&["target_id", "dst", "target"])?)?,
        dst_slot: vis_usize(&field(&["target_slot", "dst_slot"])?)?,
        typ: field(&["type"])
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
    })
}

fn parse_vis_links(raw: Option<&Value>) -> (Vec<VisLink>, usize) {
    let Some(entries) = raw.and_then(Value::as_array) else {
        return (Vec::new(), 0);
    };
    let mut links = Vec::new();
    let mut malformed = 0usize;
    for entry in entries {
        match parse_vis_link(entry) {
            Some(link) => links.push(link),
            None => malformed += 1,
        }
    }
    (links, malformed)
}

/// Raw observed type head of one snapshot input: `"list"`
/// for a choice list, the spelled type string otherwise.
fn snapshot_input_head_type(node: &CatalogNode, name: &str) -> Option<String> {
    let sections = node.raw.get("input")?.as_object()?;
    for section in ["required", "optional"] {
        if let Some(spec) = sections
            .get(section)
            .and_then(Value::as_object)
            .and_then(|fields| fields.get(name))
        {
            return match spec.as_array().and_then(|cells| cells.first()) {
                Some(Value::Array(_)) => Some("list".to_string()),
                Some(Value::String(text)) => Some(text.clone()),
                _ => None,
            };
        }
    }
    None
}

fn is_primitive_widget_head(head: &str) -> bool {
    matches!(head, "INT" | "FLOAT" | "STRING" | "BOOLEAN" | "list")
}

/// A value feeding a subgraph boundary input inside an
/// expansion: a literal (promoted widget) or a compiled
/// link to an already-expanded node.
#[derive(Clone, Debug)]
enum BoundaryValue {
    Literal(Value),
    Link(String, usize),
}

type BoundaryMap = std::collections::BTreeMap<usize, BoundaryValue>;

/// Stateful visual converter (SAI-229 AC1/AC3/AC5). Diagnostics
/// accumulate so one refusal names every unsupported field;
/// the retained source always keeps the original document.
struct BlueprintConverter<'a> {
    snapshot: Option<&'a ComfyCatalogSnapshot>,
    definitions: std::collections::BTreeMap<String, Value>,
    used_definitions: Vec<String>,
    diagnostics: Vec<ComfyBlueprintDiagnostic>,
    expanded: Vec<String>,
}

impl<'a> BlueprintConverter<'a> {
    fn error(
        &mut self,
        code: &str,
        node_id: Option<String>,
        field: Option<String>,
        message: String,
    ) {
        push_blueprint_diag(
            &mut self.diagnostics,
            code,
            "error",
            node_id,
            field,
            message,
        );
    }

    fn unknown(
        &mut self,
        code: &str,
        node_id: Option<String>,
        field: Option<String>,
        message: String,
    ) {
        push_blueprint_diag(
            &mut self.diagnostics,
            code,
            "unknown",
            node_id,
            field,
            message,
        );
    }

    /// Resolves one link source in a scope to a compiled
    /// boundary value: plain nodes link by expanded id,
    /// reroutes pass through (upstream conversion), subgraph
    /// instances resolve through their output boundary to
    /// the inner source, and the `-10` input boundary
    /// resolves to whatever feeds this port. `None` means
    /// unresolvable (missing node, cycle, unbound port).
    #[allow(clippy::too_many_arguments)]
    fn resolve_source(
        &mut self,
        nodes: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        src: &str,
        slot: usize,
        seen: &mut Vec<String>,
    ) -> Option<BoundaryValue> {
        if src == "-10" {
            return boundary.get(&slot).cloned();
        }
        let marker = format!("{prefix}{src}#{slot}");
        if seen.contains(&marker) || depth > MAX_BLUEPRINT_SUBGRAPH_DEPTH {
            return None;
        }
        seen.push(marker);
        let node = nodes.get(src)?;
        let ty = node.get("type").and_then(Value::as_str).unwrap_or_default();
        let resolved = if ty == "Reroute" {
            let link_id = node
                .get("inputs")
                .and_then(Value::as_array)
                .and_then(|entries| entries.first())
                .and_then(|entry| entry.get("link"))
                .and_then(Value::as_i64)?;
            let rec = links.iter().find(|link| link.id == link_id)?;
            self.resolve_source(
                nodes,
                links,
                prefix,
                boundary,
                depth,
                stack,
                &rec.src.clone(),
                rec.src_slot,
                seen,
            )
        } else if let Some(def) = self.definitions.get(ty).cloned() {
            let outputs = def.get("outputs").and_then(Value::as_array)?;
            if slot >= outputs.len() {
                return None;
            }
            let inner_nodes = vis_scope_map(def.get("nodes"));
            let (inner_links, _) = parse_vis_links(def.get("links"));
            let inner_prefix = format!("{prefix}{src}/");
            let inner_boundary =
                self.instance_boundary(nodes, links, prefix, boundary, depth, stack, node, &def);
            let mut inner_stack = stack.to_vec();
            inner_stack.push(ty.to_string());
            let mut found = None;
            for rec in &inner_links {
                if rec.dst == "-20" && rec.dst_slot == slot {
                    found = self.resolve_source(
                        &inner_nodes,
                        &inner_links,
                        &inner_prefix,
                        &inner_boundary,
                        depth + 1,
                        &inner_stack,
                        &rec.src.clone(),
                        rec.src_slot,
                        seen,
                    );
                    break;
                }
            }
            found
        } else {
            Some(BoundaryValue::Link(format!("{prefix}{src}"), slot))
        };
        seen.pop();
        resolved
    }

    /// Boundary values feeding one subgraph instance: linked
    /// ports resolve in the enclosing scope; promoted widget
    /// ports (primitive-typed or carrying a `widget` entry)
    /// take the instance `widgets_values` in definition
    /// order (array) or by port name (record).
    #[allow(clippy::too_many_arguments)]
    fn instance_boundary(
        &mut self,
        nodes: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        instance: &Value,
        def: &Value,
    ) -> BoundaryMap {
        let mut out: BoundaryMap = std::collections::BTreeMap::new();
        let def_inputs: Vec<Value> = def
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let inst_inputs: Vec<Value> = instance
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let is_widget_port = |entry: &Value| -> bool {
            entry.get("widget").is_some()
                || entry
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(is_primitive_widget_head)
        };
        let widget_ports: Vec<usize> = def_inputs
            .iter()
            .enumerate()
            .filter(|(_, entry)| is_widget_port(entry))
            .map(|(index, _)| index)
            .collect();
        let widget_values: std::collections::BTreeMap<usize, Value> =
            match instance.get("widgets_values") {
                Some(Value::Array(values)) => widget_ports
                    .iter()
                    .copied()
                    .zip(values.iter().cloned())
                    .collect(),
                Some(Value::Object(map)) => widget_ports
                    .iter()
                    .copied()
                    .filter_map(|index| {
                        let name = def_inputs[index].get("name").and_then(Value::as_str)?;
                        map.get(name).map(|value| (index, value.clone()))
                    })
                    .collect(),
                _ => std::collections::BTreeMap::new(),
            };
        for (index, _entry) in def_inputs.iter().enumerate() {
            let link_id = inst_inputs
                .get(index)
                .and_then(|entry| entry.get("link"))
                .and_then(Value::as_i64);
            if let Some(link_id) = link_id {
                if let Some(rec) = links.iter().find(|link| link.id == link_id)
                    && let Some(value) = self.resolve_source(
                        nodes,
                        links,
                        prefix,
                        boundary,
                        depth,
                        stack,
                        &rec.src.clone(),
                        rec.src_slot,
                        &mut Vec::new(),
                    )
                {
                    out.insert(index, value);
                }
            } else if let Some(value) = widget_values.get(&index) {
                out.insert(index, BoundaryValue::Literal(value.clone()));
            }
        }
        out
    }

    /// Compiled JSON value for one resolved link source.
    #[allow(clippy::too_many_arguments)]
    fn resolved_value(
        &mut self,
        nodes: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        rec: &VisLink,
    ) -> Option<Value> {
        match self.resolve_source(
            nodes,
            links,
            prefix,
            boundary,
            depth,
            stack,
            &rec.src,
            rec.src_slot,
            &mut Vec::new(),
        ) {
            Some(BoundaryValue::Link(node_id, slot)) => Some(serde_json::json!([node_id, slot])),
            Some(BoundaryValue::Literal(value)) => Some(value),
            None => None,
        }
    }
}

fn vis_scope_map(raw: Option<&Value>) -> std::collections::BTreeMap<String, &Value> {
    let mut map: std::collections::BTreeMap<String, &Value> = std::collections::BTreeMap::new();
    if let Some(entries) = raw.and_then(Value::as_array) {
        for entry in entries {
            if let Some(id) = entry.get("id").and_then(vis_id_string) {
                map.entry(id).or_insert(entry);
            }
        }
    }
    map
}

impl<'a> BlueprintConverter<'a> {
    /// Converts one visual scope (top level or one subgraph
    /// definition) into compiled prompt nodes under `prefix`.
    #[allow(clippy::too_many_arguments)]
    fn convert_scope(
        &mut self,
        nodes: &[Value],
        links: &[VisLink],
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        prompt: &mut serde_json::Map<String, Value>,
    ) {
        if nodes.len() > 512 {
            self.error(
                COMFY_BLUEPRINT_INVALID_SOURCE,
                None,
                Some("nodes".to_string()),
                format!(
                    "visual scope holds {} nodes, over the 512-node bound",
                    nodes.len()
                ),
            );
            return;
        }
        let nodes_by_id: std::collections::BTreeMap<String, &Value> = nodes
            .iter()
            .filter_map(|node| node.get("id").and_then(vis_id_string).map(|id| (id, node)))
            .collect();
        let links_by_id: std::collections::BTreeMap<i64, &VisLink> =
            links.iter().map(|link| (link.id, link)).collect();
        const PRESENTATION_KEYS: [&str; 13] = [
            "id",
            "type",
            "pos",
            "size",
            "flags",
            "order",
            "mode",
            "inputs",
            "outputs",
            "properties",
            "widgets_values",
            "title",
            "color",
        ];
        for node in nodes {
            let Some(id) = node.get("id").and_then(vis_id_string) else {
                self.error(
                    COMFY_BLUEPRINT_INVALID_SOURCE,
                    None,
                    Some("id".to_string()),
                    "visual node without an id cannot be imported".to_string(),
                );
                continue;
            };
            let expanded_id = format!("{prefix}{id}");
            let ty = node
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if ty.is_empty() {
                self.error(
                    COMFY_BLUEPRINT_INVALID_SOURCE,
                    Some(expanded_id),
                    Some("type".to_string()),
                    "visual node without a type string cannot be imported".to_string(),
                );
                continue;
            }
            let mode = node.get("mode").and_then(Value::as_i64).unwrap_or(0);
            if mode != 0 {
                self.error(
                    COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                    Some(expanded_id.clone()),
                    Some("mode".to_string()),
                    format!(
                        "node \"{expanded_id}\" ({ty}) has frontend mode {mode} (muted, bypassed or pinned); activate it (mode 0) in the frontend or remove it before import — disabled behavior is never compiled or silently dropped"
                    ),
                );
                continue;
            }
            if let Some(fields) = node.as_object() {
                for field in fields.keys() {
                    // `bgcolor` rides along in presentation only.
                    if !PRESENTATION_KEYS.contains(&field.as_str()) && field != "bgcolor" {
                        self.unknown(
                            COMFY_BLUEPRINT_UNKNOWN_FIELD,
                            Some(expanded_id.clone()),
                            Some(field.clone()),
                            format!(
                                "node \"{expanded_id}\" field \"{field}\" is outside the visual node shape; preserved verbatim in the retained source"
                            ),
                        );
                    }
                }
            }
            // Output link references must exist in this scope.
            if let Some(outputs) = node.get("outputs").and_then(Value::as_array) {
                for output in outputs {
                    if let Some(refs) = output.get("links").and_then(Value::as_array) {
                        for reference in refs {
                            if let Some(link_id) = reference.as_i64()
                                && !links_by_id.contains_key(&link_id)
                            {
                                self.error(
                                    COMFY_BLUEPRINT_DANGLING,
                                    Some(expanded_id.clone()),
                                    Some("outputs".to_string()),
                                    format!(
                                        "node \"{expanded_id}\" output references link {link_id}, which is not in this scope's links"
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            if ty == "Reroute" {
                continue;
            }
            if ty == "GroupNode" || ty.ends_with("GroupNode") {
                self.error(
                    COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                    Some(expanded_id.clone()),
                    Some("type".to_string()),
                    format!(
                        "node \"{expanded_id}\" is a frontend group node (\"{ty}\"); expand the group in the frontend or import its inner nodes directly"
                    ),
                );
                continue;
            }
            if let Some(def) = self.definitions.get(&ty).cloned() {
                if stack.iter().any(|entry| entry == &ty) {
                    self.error(
                        COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                        Some(expanded_id.clone()),
                        Some("type".to_string()),
                        format!(
                            "subgraph \"{ty}\" expands itself (cycle through the current expansion stack); break the cycle in the frontend before import"
                        ),
                    );
                    continue;
                }
                if depth >= MAX_BLUEPRINT_SUBGRAPH_DEPTH {
                    self.error(
                        COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                        Some(expanded_id.clone()),
                        Some("type".to_string()),
                        format!(
                            "subgraph nesting at node \"{expanded_id}\" exceeds the {MAX_BLUEPRINT_SUBGRAPH_DEPTH}-level expansion bound"
                        ),
                    );
                    continue;
                }
                if !self.used_definitions.contains(&ty) {
                    self.used_definitions.push(ty.clone());
                }
                let inner_boundary = self.instance_boundary(
                    &nodes_by_id,
                    links,
                    prefix,
                    boundary,
                    depth,
                    stack,
                    node,
                    &def,
                );
                // Ports actually consumed inside must be bound.
                let def_inputs = def
                    .get("inputs")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let (inner_links, _) = parse_vis_links(def.get("links"));
                let consumed: Vec<usize> = inner_links
                    .iter()
                    .filter(|rec| rec.src == "-10")
                    .map(|rec| rec.src_slot)
                    .collect();
                for port in consumed {
                    if !inner_boundary.contains_key(&port) {
                        let port_name = def_inputs
                            .get(port)
                            .and_then(|entry| entry.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("?");
                        self.error(
                            COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
                            Some(expanded_id.clone()),
                            Some(port_name.to_string()),
                            format!(
                                "subgraph instance \"{expanded_id}\" leaves input port {port} (\"{port_name}\") unbound — no parent link and no widget value feeds it; wire it or set its widget in the frontend"
                            ),
                        );
                    }
                }
                self.expanded.push(expanded_id.clone());
                let inner_prefix = format!("{expanded_id}/");
                let mut inner_stack = stack.to_vec();
                inner_stack.push(ty.clone());
                let inner_nodes: Vec<Value> = def
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                self.convert_scope(
                    &inner_nodes,
                    &inner_links,
                    &inner_prefix,
                    &inner_boundary,
                    depth + 1,
                    &inner_stack,
                    prompt,
                );
                continue;
            }
            self.emit_regular_node(
                node,
                &id,
                &expanded_id,
                &ty,
                &nodes_by_id,
                links,
                &links_by_id,
                prefix,
                boundary,
                depth,
                stack,
                prompt,
            );
        }
    }

    /// Compiles one ordinary visual node: widgets mapped by
    /// served input order (seed control widget classified,
    /// never silently dropped), links resolved through
    /// reroutes and subgraph boundaries.
    #[allow(clippy::too_many_arguments)]
    fn emit_regular_node(
        &mut self,
        node: &Value,
        id: &str,
        expanded_id: &str,
        ty: &str,
        nodes_by_id: &std::collections::BTreeMap<String, &Value>,
        links: &[VisLink],
        links_by_id: &std::collections::BTreeMap<i64, &VisLink>,
        prefix: &str,
        boundary: &BoundaryMap,
        depth: usize,
        stack: &[String],
        prompt: &mut serde_json::Map<String, Value>,
    ) {
        let inputs_arr: Vec<Value> = node
            .get("inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let order_all: Vec<String> = self
            .snapshot
            .and_then(|snap| snap.input_order.get(ty).cloned())
            .unwrap_or_default();
        let input_name_at = |slot: usize, inputs_arr: &[Value]| -> Option<String> {
            inputs_arr
                .get(slot)
                .and_then(|entry| entry.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| order_all.get(slot).cloned())
        };
        // Names currently fed by a link (declared entries or
        // the scope link table) leave the widget list.
        let mut linked_names: Vec<String> = Vec::new();
        for entry in &inputs_arr {
            if entry.get("link").and_then(Value::as_i64).is_some()
                && let Some(name) = entry.get("name").and_then(Value::as_str)
            {
                linked_names.push(name.to_string());
            }
        }
        for rec in links {
            if rec.dst == id
                && let Some(name) = input_name_at(rec.dst_slot, &inputs_arr)
                && !linked_names.contains(&name)
            {
                linked_names.push(name);
            }
        }
        let widgets_present = matches!(
            node.get("widgets_values"),
            Some(Value::Array(values)) if !values.is_empty()
        ) || matches!(
            node.get("widgets_values"),
            Some(Value::Object(map)) if !map.is_empty()
        ) || matches!(node.get("widgets_values"), Some(other) if !other.is_array() && !other.is_object());
        let mut widget_names: Vec<String> = Vec::new();
        match self.snapshot {
            Some(snap) => match snap.nodes.get(ty) {
                Some(catalog) => {
                    if widgets_present && !snap.inputs_document_ordered() {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some("widgets_values".to_string()),
                            format!(
                                "node \"{expanded_id}\" ({ty}) carries widgets_values but this catalog snapshot has no served input order; rebuild it from /object_info text or a live fetch — widget order is never guessed"
                            ),
                        );
                    } else {
                        widget_names = order_all
                            .iter()
                            .filter(|name| {
                                !linked_names.contains(*name)
                                    && snapshot_input_head_type(catalog, name)
                                        .is_some_and(|head| is_primitive_widget_head(&head))
                            })
                            .cloned()
                            .collect();
                    }
                }
                None => {
                    if widgets_present {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some("widgets_values".to_string()),
                            format!(
                                "node \"{expanded_id}\" class \"{ty}\" is not observed in catalog revision {}; its widgets_values cannot be mapped to input names",
                                snap.revision()
                            ),
                        );
                    }
                }
            },
            None => {
                if widgets_present {
                    self.error(
                        COMFY_BLUEPRINT_WIDGET_MISMATCH,
                        Some(expanded_id.to_string()),
                        Some("widgets_values".to_string()),
                        format!(
                            "node \"{expanded_id}\" ({ty}) carries widgets_values; visual import needs a catalog snapshot (served /object_info text or a live endpoint) to map them onto input names"
                        ),
                    );
                }
            }
        }
        let mut compiled: serde_json::Map<String, Value> = serde_json::Map::new();
        match node.get("widgets_values") {
            None => {}
            Some(Value::Array(values)) => {
                let mut values = values.clone();
                if values.len() == widget_names.len() + 1
                    && let Some(seed_at) = widget_names.iter().position(|n| n == "seed")
                    && let Some(control) = values
                        .get(seed_at + 1)
                        .and_then(Value::as_str)
                        .filter(|text| {
                            ["fixed", "increment", "decrement", "randomize"].contains(text)
                        })
                        .map(str::to_string)
                {
                    values.remove(seed_at + 1);
                    self.unknown(
                        COMFY_BLUEPRINT_FRONTEND_FIELD,
                        Some(expanded_id.to_string()),
                        Some("control_after_generate".to_string()),
                        format!(
                            "node \"{expanded_id}\" seed control widget \"{control}\" is frontend-only (regenerate behavior); it does not reach the compiled prompt and stays verbatim in the retained source"
                        ),
                    );
                }
                if values.len() != widget_names.len() {
                    self.error(
                        COMFY_BLUEPRINT_WIDGET_MISMATCH,
                        Some(expanded_id.to_string()),
                        Some("widgets_values".to_string()),
                        format!(
                            "node \"{expanded_id}\" ({ty}) widgets_values has {} values for {} widget inputs ({}); align the frontend widgets with the observed schema or re-save the workflow",
                            values.len(),
                            widget_names.len(),
                            widget_names.join(", ")
                        ),
                    );
                } else {
                    for (name, value) in widget_names.iter().zip(values) {
                        compiled.insert(name.clone(), value);
                    }
                }
            }
            Some(Value::Object(map)) => {
                for (key, value) in map {
                    if widget_names.iter().any(|name| name == key) {
                        compiled.insert(key.clone(), value.clone());
                    } else {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some(key.clone()),
                            format!(
                                "node \"{expanded_id}\" ({ty}) widgets_values names \"{key}\", which is not one of its widget inputs ({}); the value is refused, never dropped",
                                widget_names.join(", ")
                            ),
                        );
                    }
                }
                for name in &widget_names {
                    if !map.contains_key(name) {
                        self.error(
                            COMFY_BLUEPRINT_WIDGET_MISMATCH,
                            Some(expanded_id.to_string()),
                            Some(name.clone()),
                            format!(
                                "node \"{expanded_id}\" ({ty}) widgets_values is missing widget \"{name}\""
                            ),
                        );
                    }
                }
            }
            Some(_) => {
                self.error(
                    COMFY_BLUEPRINT_WIDGET_MISMATCH,
                    Some(expanded_id.to_string()),
                    Some("widgets_values".to_string()),
                    format!(
                        "node \"{expanded_id}\" ({ty}) widgets_values must be an array or a name-keyed object"
                    ),
                );
            }
        }
        // Link-fed inputs, declared entries first.
        let mut processed: Vec<i64> = Vec::new();
        let mut link_jobs: Vec<(String, VisLink)> = Vec::new();
        for (slot, entry) in inputs_arr.iter().enumerate() {
            let Some(link_id) = entry.get("link").and_then(Value::as_i64) else {
                continue;
            };
            processed.push(link_id);
            let Some(rec) = links_by_id.get(&link_id) else {
                self.error(
                    COMFY_BLUEPRINT_DANGLING,
                    Some(expanded_id.to_string()),
                    entry
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    format!(
                        "node \"{expanded_id}\" input references link {link_id}, which is not in this scope's links"
                    ),
                );
                continue;
            };
            if rec.dst != id {
                self.error(
                    COMFY_BLUEPRINT_DANGLING,
                    Some(expanded_id.to_string()),
                    None,
                    format!(
                        "link {link_id} targets node \"{}\" but node \"{expanded_id}\" declares it; the saved link tables disagree",
                        rec.dst
                    ),
                );
                continue;
            }
            match input_name_at(slot, &inputs_arr) {
                Some(name) => link_jobs.push((name, (*rec).clone())),
                None => self.error(
                    COMFY_BLUEPRINT_INVALID_SOURCE,
                    Some(expanded_id.to_string()),
                    None,
                    format!(
                        "node \"{expanded_id}\" input slot {slot} has no name in the saved inputs or the observed schema; the link cannot be compiled"
                    ),
                ),
            }
        }
        for rec in links {
            if rec.dst == id && !processed.contains(&rec.id) {
                match input_name_at(rec.dst_slot, &inputs_arr) {
                    Some(name) => link_jobs.push((name, rec.clone())),
                    None => self.error(
                        COMFY_BLUEPRINT_INVALID_SOURCE,
                        Some(expanded_id.to_string()),
                        None,
                        format!(
                            "link {} targets slot {} of node \"{expanded_id}\", which neither the saved inputs nor the observed schema names",
                            rec.id, rec.dst_slot
                        ),
                    ),
                }
            }
        }
        for (name, rec) in link_jobs {
            match self.resolved_value(
                nodes_by_id,
                links,
                prefix,
                boundary,
                depth,
                stack,
                &rec,
            ) {
                Some(value) => {
                    compiled.insert(name, value);
                }
                None => self.error(
                    COMFY_BLUEPRINT_DANGLING,
                    Some(expanded_id.to_string()),
                    Some(name.clone()),
                    format!(
                        "node \"{expanded_id}\" input \"{name}\" link {} source \"{}\" cannot be resolved (missing node, reroute cycle, or unbound subgraph boundary)",
                        rec.id, rec.src
                    ),
                ),
            }
        }
        let node_object = serde_json::json!({
            "class_type": ty,
            "inputs": compiled,
        });
        if prompt.contains_key(expanded_id) {
            self.error(
                COMFY_BLUEPRINT_INVALID_SOURCE,
                Some(expanded_id.to_string()),
                None,
                format!(
                    "expanded node id \"{expanded_id}\" is produced twice; the source reuses a visual id inside one scope"
                ),
            );
        } else {
            prompt.insert(expanded_id.to_string(), node_object);
        }
        if prompt.len() > 512 {
            self.error(
                COMFY_BLUEPRINT_INVALID_SOURCE,
                None,
                Some("nodes".to_string()),
                format!(
                    "expanded prompt exceeds the 512-node bound ({} nodes so far)",
                    prompt.len()
                ),
            );
        }
    }
}

/// Imports one visual (frontend) workflow document as a
/// blueprint, separately from API prompt import: widget
/// values map onto observed input names in served schema
/// order, links compile to API references (reroutes pass
/// through, upstream conversion), and supported subgraphs
/// (`definitions.subgraphs`, object-form internal links,
/// `-10`/`-20` boundaries) expand under stable
/// `"<instance>/<inner>"` ids. Presentation fields (canvas
/// position, groups, `extra.ds`) never reach the prompt and
/// are classified in diagnostics; behavior the frontend
/// owns (muted/bypassed nodes, App Mode bindings, group
/// nodes, cyclic or unbound subgraphs) refuses the import
/// with an actionable diagnostic. The source is preserved
/// verbatim either way. Visual widget mapping needs a
/// snapshot built from served text or a live fetch
/// ([`ComfyCatalogSnapshot::from_object_info_text`]); a
/// snapshot parsed from a `Value` carries no served order
/// and widget-carrying nodes refuse instead of guessing.
///
/// # Errors
/// [`ComfyBlueprintError`] with bounded diagnostics; see
/// [`import_api_prompt`] for the shared codes.
pub fn import_visual_workflow(
    source: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let mut diagnostics: Vec<ComfyBlueprintDiagnostic> = Vec::new();
    let Some(doc) = source.as_object() else {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            None,
            "visual workflow must be a JSON object with a nodes array".to_string(),
        );
        return Err(ComfyBlueprintError { diagnostics });
    };
    const KNOWN_TOP: [&str; 11] = [
        "id",
        "revision",
        "last_node_id",
        "last_link_id",
        "nodes",
        "links",
        "groups",
        "config",
        "extra",
        "version",
        "definitions",
    ];
    for key in doc.keys() {
        if !KNOWN_TOP.contains(&key.as_str()) && key != "state" {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_UNKNOWN_FIELD,
                "unknown",
                None,
                Some(key.clone()),
                format!(
                    "visual workflow field \"{key}\" is outside the imported shape; preserved verbatim in the retained source"
                ),
            );
        }
    }
    if doc
        .get("extra")
        .and_then(|extra| extra.get("linearMode"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED,
            "error",
            None,
            Some("extra.linearMode".to_string()),
            "workflow carries App Mode bindings (extra.linearMode); import it with App Mode off, or bind the app inputs as regular nodes first".to_string(),
        );
    }
    if let Some(groups) = doc.get("groups").and_then(Value::as_array)
        && !groups.is_empty()
    {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_FRONTEND_FIELD,
            "unknown",
            None,
            Some("groups".to_string()),
            format!(
                "{} canvas group(s) are presentation-only; they do not reach the compiled prompt and stay verbatim in the retained source",
                groups.len()
            ),
        );
    }
    let mut definitions: std::collections::BTreeMap<String, Value> =
        std::collections::BTreeMap::new();
    if let Some(defs_doc) = doc.get("definitions") {
        if let Some(fields) = defs_doc.as_object() {
            for key in fields.keys() {
                if key != "subgraphs" {
                    push_blueprint_diag(
                        &mut diagnostics,
                        COMFY_BLUEPRINT_UNKNOWN_FIELD,
                        "unknown",
                        None,
                        Some(format!("definitions.{key}")),
                        format!(
                            "definitions field \"{key}\" is outside the imported subgraph shape; preserved verbatim in the retained source"
                        ),
                    );
                }
            }
        }
        if let Some(subgraphs) = defs_doc.get("subgraphs").and_then(Value::as_array) {
            for def in subgraphs {
                match def.get("id").and_then(Value::as_str) {
                    Some(id) if !id.is_empty() => {
                        definitions.insert(id.to_string(), def.clone());
                    }
                    _ => push_blueprint_diag(
                        &mut diagnostics,
                        COMFY_BLUEPRINT_INVALID_SOURCE,
                        "error",
                        None,
                        Some("definitions.subgraphs".to_string()),
                        "subgraph definition without a string id cannot be expanded".to_string(),
                    ),
                }
            }
        }
    }
    let Some(nodes) = doc.get("nodes").and_then(Value::as_array) else {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            Some("nodes".to_string()),
            "visual workflow has no nodes array".to_string(),
        );
        return Err(ComfyBlueprintError { diagnostics });
    };
    let (links, malformed) = parse_vis_links(doc.get("links"));
    if malformed > 0 {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_INVALID_SOURCE,
            "error",
            None,
            Some("links".to_string()),
            format!(
                "{malformed} link entr{} match neither the tuple nor the object link shape",
                if malformed == 1 { "y" } else { "ies" }
            ),
        );
    }
    let mut converter = BlueprintConverter {
        snapshot,
        definitions: definitions.clone(),
        used_definitions: Vec::new(),
        diagnostics: Vec::new(),
        expanded: Vec::new(),
    };
    let mut prompt_map: serde_json::Map<String, Value> = serde_json::Map::new();
    converter.convert_scope(
        nodes,
        &links,
        "",
        &BoundaryMap::new(),
        0,
        &[],
        &mut prompt_map,
    );
    for id in definitions.keys() {
        if !converter.used_definitions.contains(id) {
            converter.unknown(
                COMFY_BLUEPRINT_UNKNOWN_FIELD,
                None,
                Some("definitions.subgraphs".to_string()),
                format!(
                    "subgraph definition \"{id}\" is preserved in the retained source but no instance expands it"
                ),
            );
        }
    }
    diagnostics.extend(converter.diagnostics.iter().cloned());
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    finish_blueprint_import(
        BLUEPRINT_SOURCE_VISUAL,
        source.clone(),
        Value::Object(prompt_map),
        snapshot,
        expected_revision,
        diagnostics,
        converter.expanded.clone(),
    )
}

/// Live API prompt import over the adopted endpoint: fetch
/// one snapshot (served order included), then
/// [`import_api_prompt`]. GET probes only.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`import_api_prompt`].
pub fn import_api_prompt_catalog(
    config: &ComfyConfig,
    source: &Value,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let snapshot = fetch_catalog_snapshot(config)?;
    import_api_prompt(source, Some(&snapshot), expected_revision)
}

/// Live visual workflow import over the adopted endpoint:
/// fetch one snapshot (served order included), then
/// [`import_visual_workflow`]. GET probes only.
///
/// # Errors
/// As [`fetch_catalog_snapshot`] and [`import_visual_workflow`].
pub fn import_visual_workflow_catalog(
    config: &ComfyConfig,
    source: &Value,
    expected_revision: Option<&str>,
) -> Result<ComfyBlueprint, ComfyBlueprintError> {
    let snapshot = fetch_catalog_snapshot(config)?;
    import_visual_workflow(source, Some(&snapshot), expected_revision)
}

fn valid_fragment_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.contains('/')
        && name
            .chars()
            .all(|char| !char.is_whitespace() && !char.is_control())
}

/// Composes two imported fragments into one executable
/// blueprint (AC2): every node id is remapped to the stable
/// `"<fragment>/<original>"` form (recorded in `id_map`),
/// internal links follow the remap, and each connection
/// rewires one target input to one named port of the other
/// fragment. Both sources are retained verbatim in the
/// manifest beside digests, and the composed prompt carries
/// the merged dependency requirements: revalidated against
/// `snapshot` when one is supplied (SAI-228 codes refuse a
/// composing that does not type-check), otherwise merged
/// from the fragments with composed node ids and `unknown`
/// statuses preserved. A connection whose source port type
/// is `unknown` is reported, never silently accepted as
/// typed.
///
/// # Errors
/// [`ComfyBlueprintError`] with bounded diagnostics:
/// [`COMFY_BLUEPRINT_CONNECTION_INVALID`] for bad fragment
/// names, unknown fragments or duplicate targets,
/// [`COMFY_BLUEPRINT_PORT_UNKNOWN`] for unspelled ports,
/// [`COMFY_BLUEPRINT_DANGLING`] for internal links that do
/// not survive the remap, and the SAI-228 codes when
/// snapshot validation of the composed prompt fails.
pub fn compose_blueprints(
    left_name: &str,
    left: &ComfyBlueprint,
    right_name: &str,
    right: &ComfyBlueprint,
    connections: &[ComfyBlueprintConnection],
    snapshot: Option<&ComfyCatalogSnapshot>,
    expected_revision: Option<&str>,
) -> Result<ComfyComposedBlueprint, ComfyBlueprintError> {
    let mut diagnostics: Vec<ComfyBlueprintDiagnostic> = Vec::new();
    for name in [left_name, right_name] {
        if !valid_fragment_name(name) {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                None,
                Some("fragment".to_string()),
                format!("fragment name {name:?} must be 1..64 visible characters without '/'"),
            );
        }
    }
    if left_name == right_name {
        push_blueprint_diag(
            &mut diagnostics,
            COMFY_BLUEPRINT_CONNECTION_INVALID,
            "error",
            None,
            Some("fragment".to_string()),
            "the two fragment names must differ".to_string(),
        );
    }
    if !diagnostics.is_empty() {
        return Err(ComfyBlueprintError { diagnostics });
    }
    let fragments: [(&str, &ComfyBlueprint); 2] = [(left_name, left), (right_name, right)];
    let find_fragment = |name: &str| -> Option<&ComfyBlueprint> {
        fragments
            .iter()
            .find(|(entry_name, _)| *entry_name == name)
            .map(|(_, blueprint)| *blueprint)
    };
    // Stable remap: fragment order, then node-id order.
    let mut id_map: Vec<ComfyBlueprintIdMap> = Vec::new();
    let mut prompt_map: serde_json::Map<String, Value> = serde_json::Map::new();
    for (name, blueprint) in &fragments {
        let Some(nodes) = blueprint.prompt.as_object() else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_INVALID_SOURCE,
                "error",
                None,
                Some("prompt".to_string()),
                format!("fragment \"{name}\" prompt is not a node object"),
            );
            continue;
        };
        let mut remap: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        for original_id in nodes.keys() {
            let composed_id = format!("{name}/{original_id}");
            remap.insert(original_id.clone(), composed_id.clone());
            id_map.push(ComfyBlueprintIdMap {
                fragment: (*name).to_string(),
                original_id: original_id.clone(),
                composed_id,
            });
        }
        for (original_id, node) in nodes {
            let mut node = node.clone();
            if let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) {
                for (input_name, value) in inputs.iter_mut() {
                    if let Some((target, index)) = as_prompt_link(value) {
                        match remap.get(&target) {
                            Some(composed_target) => {
                                *value = serde_json::json!([composed_target, index]);
                            }
                            None => push_blueprint_diag(
                                &mut diagnostics,
                                COMFY_BLUEPRINT_DANGLING,
                                "error",
                                Some(original_id.clone()),
                                Some(input_name.clone()),
                                format!(
                                    "fragment \"{name}\" node \"{original_id}\" input \"{input_name}\" links from \"{target}\", which the remap does not contain"
                                ),
                            ),
                        }
                    }
                }
            }
            prompt_map.insert(remap[original_id].clone(), node);
        }
    }
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    // Connections: explicit ports in, explicit targets out.
    let mut targets: Vec<(String, String, String)> = Vec::new();
    for connection in connections {
        let Some(from_blueprint) = find_fragment(&connection.from_fragment) else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                None,
                Some("from_fragment".to_string()),
                format!(
                    "connection from_fragment {:?} names neither \"{left_name}\" nor \"{right_name}\"",
                    connection.from_fragment
                ),
            );
            continue;
        };
        let Some(to_blueprint) = find_fragment(&connection.to_fragment) else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                None,
                Some("to_fragment".to_string()),
                format!(
                    "connection to_fragment {:?} names neither \"{left_name}\" nor \"{right_name}\"",
                    connection.to_fragment
                ),
            );
            continue;
        };
        let Some(port) = from_blueprint
            .ports
            .iter()
            .find(|port| port.name == connection.from_port)
        else {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_PORT_UNKNOWN,
                "error",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "fragment \"{}\" spells no port {:?}; available ports: {}",
                    connection.from_fragment,
                    connection.from_port,
                    from_blueprint
                        .ports
                        .iter()
                        .map(|port| port.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            continue;
        };
        let port = port.clone();
        let to_nodes = to_blueprint.prompt.as_object();
        if !to_nodes.is_some_and(|nodes| nodes.contains_key(&connection.to_node_id)) {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "fragment \"{}\" has no node {:?} to rewire",
                    connection.to_fragment, connection.to_node_id
                ),
            );
            continue;
        }
        let target_key = (
            connection.to_fragment.clone(),
            connection.to_node_id.clone(),
            connection.to_input.clone(),
        );
        if targets.contains(&target_key) {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_CONNECTION_INVALID,
                "error",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "two connections rewire \"{}.{}\" of fragment \"{}\"; the second would silently overwrite the first",
                    connection.to_node_id, connection.to_input, connection.to_fragment
                ),
            );
            continue;
        }
        targets.push(target_key);
        if port.port_type == "unknown" && snapshot.is_none() {
            push_blueprint_diag(
                &mut diagnostics,
                COMFY_BLUEPRINT_UNKNOWN_FIELD,
                "unknown",
                Some(connection.to_node_id.clone()),
                Some(connection.to_input.clone()),
                format!(
                    "connection from port \"{}\" of fragment \"{}\" has unknown type; it is wired by name and stays unresolved until a catalog snapshot types it",
                    connection.from_port, connection.from_fragment
                ),
            );
        }
        let composed_from = format!("{}/{}", connection.from_fragment, port.node_id);
        let composed_to = format!("{}/{}", connection.to_fragment, connection.to_node_id);
        if let Some(inputs) = prompt_map
            .get_mut(&composed_to)
            .and_then(|node| node.get_mut("inputs"))
            .and_then(Value::as_object_mut)
        {
            inputs.insert(
                connection.to_input.clone(),
                serde_json::json!([composed_from, port.output_index]),
            );
        }
    }
    if diagnostics.iter().any(|diag| diag.severity == "error") {
        return Err(ComfyBlueprintError { diagnostics });
    }
    let prompt = Value::Object(prompt_map);
    let workflow_digest = blake3_hex(canonical_json(&prompt).as_bytes());
    let (catalog_revision, requirements) = match snapshot {
        Some(snapshot) => {
            let report = snapshot
                .validate_prompt(&prompt, expected_revision)
                .map_err(ComfyBlueprintError::from_job)?;
            for diag in &report.diagnostics {
                diagnostics.push(blueprint_diagnostic_from_prompt(diag));
            }
            if !report.valid {
                return Err(ComfyBlueprintError { diagnostics });
            }
            (
                report.requirements.catalog_revision.clone(),
                report.requirements,
            )
        }
        None => {
            // Merge fragment manifests under composed ids;
            // unresolved entries keep their fragment prefix.
            let mut nodes: Vec<ComfyGraphNodeRequirement> = Vec::new();
            let mut packages: Vec<String> = Vec::new();
            let mut models: Vec<ComfyGraphModelRequirement> = Vec::new();
            let mut unresolved: Vec<String> = Vec::new();
            for (name, blueprint) in &fragments {
                for node in &blueprint.requirements.nodes {
                    nodes.push(ComfyGraphNodeRequirement {
                        node_id: format!("{name}/{}", node.node_id),
                        class_type: node.class_type.clone(),
                        python_module: node.python_module.clone(),
                        status: node.status.clone(),
                    });
                }
                for package in &blueprint.requirements.node_packages {
                    if !packages.contains(package) {
                        packages.push(package.clone());
                    }
                }
                for model in &blueprint.requirements.models {
                    if !models.contains(model) {
                        models.push(model.clone());
                    }
                }
                for entry in &blueprint.requirements.unresolved {
                    push_unresolved(&mut unresolved, format!("fragment \"{name}\": {entry}"));
                }
            }
            packages.sort();
            (
                String::new(),
                ComfyGraphRequirements {
                    schema: COMFY_GRAPH_REQUIREMENTS_SCHEMA.to_string(),
                    catalog_revision: String::new(),
                    nodes,
                    node_packages: packages,
                    models,
                    unresolved,
                },
            )
        }
    };
    let ports = derive_blueprint_ports(&prompt, snapshot);
    Ok(ComfyComposedBlueprint {
        schema: COMFY_BLUEPRINT_COMPOSITION_SCHEMA.to_string(),
        catalog_revision,
        prompt,
        workflow_digest,
        sources: fragments
            .iter()
            .map(|(name, blueprint)| ComfyComposedSource {
                name: (*name).to_string(),
                source_kind: blueprint.source_kind.clone(),
                source_digest: blueprint.source_digest.clone(),
                prompt_digest: blueprint.workflow_digest.clone(),
                source: blueprint.source.clone(),
            })
            .collect(),
        id_map,
        connections: connections.to_vec(),
        ports,
        requirements,
        diagnostics,
    })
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

// ---------------------------------------------------------------------------
// SAI-236 (key M07): immutable parameter variations over one
// approved base, supported-output selection, measured cache
// observations and cold/warm affinity comparison. Everything
// here is derivation or measurement over the SAI-225 adapter:
// execution still goes through [`submit_and_execute`] and the
// job store, ComfyUI still owns node caching and VRAM, and no
// run ever claims a cache hit Saiakera did not observe.

/// Schema of the input-classification report (SAI-236).
pub const COMFY_INPUT_CLASSIFICATION_SCHEMA: &str = "saiakera.comfy-input-classification.v1";
/// Schema of one measured variation-run observation (SAI-236).
pub const COMFY_RUN_OBSERVATION_SCHEMA: &str = "saiakera.comfy-run-observation.v1";
/// Schema of the cold/warm run comparison (SAI-236).
pub const COMFY_COLD_WARM_SCHEMA: &str = "saiakera.comfy-cold-warm.v1";
/// Cap on variations derived in one batch (SAI-236).
pub const MAX_VARIATIONS: usize = 32;

/// One typed parameter change applied to a variation clone.
/// The workflow template itself is never overridden: a
/// variation changes parameters, not graph structure (a new
/// structure is a new material, derived outside this API).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum ParamOverride {
    /// KSampler seed (`0..=65535` in v1, the seed field's range).
    Seed(u32),
    /// Sampling steps.
    Steps(u32),
    /// Width in pixels.
    Width(u16),
    /// Height in pixels.
    Height(u16),
    /// Classifier-free guidance scale.
    Cfg(f64),
    /// Positive prompt text.
    Prompt(String),
    /// Negative prompt text.
    NegativePrompt(String),
    /// Checkpoint filename.
    Model(String),
}

impl ParamOverride {
    fn field(&self) -> &'static str {
        match self {
            Self::Seed(_) => "seed",
            Self::Steps(_) => "steps",
            Self::Width(_) => "width",
            Self::Height(_) => "height",
            Self::Cfg(_) => "cfg",
            Self::Prompt(_) => "prompt",
            Self::NegativePrompt(_) => "negative_prompt",
            Self::Model(_) => "model",
        }
    }
}

/// One variation derivation request: the overrides to apply
/// and the output node ids to request (empty means every
/// supported image sink of the bound graph).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariationSpec {
    /// Parameter changes, in application order; each field
    /// may appear at most once.
    #[serde(default)]
    pub overrides: Vec<ParamOverride>,
    /// Requested output node ids (empty = all supported).
    #[serde(default)]
    pub targets: Vec<String>,
}

/// One immutable derived variation: cloned material and
/// parameters with overrides applied, the overrides and
/// requested targets recorded, and a deterministic id
/// binding all of it. Deriving never mutates the base.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyVariation {
    /// Blake3 of the canonical derivation (workflow digest,
    /// material fingerprint, parameters, requested targets).
    pub variation_id: String,
    /// Workflow template digest inherited from the base.
    pub workflow_digest: String,
    /// Material fingerprint after overrides.
    pub material_fingerprint: String,
    /// Bound prompt material (clone; the base is untouched).
    pub material: ComfyImageMaterial,
    /// Bound image parameters after overrides.
    pub params: ImageParams,
    /// Overrides that produced this variation, verbatim.
    pub overrides: Vec<ParamOverride>,
    /// Requested output node ids, sorted (empty = all
    /// supported sinks).
    pub requested_targets: Vec<String>,
}

fn variation_err(message: impl Into<String>, path: Option<&str>) -> JobError {
    JobError {
        code: COMFY_VARIATION_INVALID,
        message: message.into(),
        path: path.map(str::to_string),
    }
}

/// Derives one immutable variation from a base material and
/// base parameters. Overrides apply to clones only; the
/// result is revalidated through the submission paths
/// (parameter bounds, material shape, sentinel binding).
///
/// # Errors
/// [`COMFY_VARIATION_INVALID`] for a repeated override field,
/// duplicate requested targets or invalid parameters;
/// [`COMFY_OUTPUT_TARGET_UNSUPPORTED`] when an explicitly
/// requested target is not a supported image sink of the
/// bound graph; [`COMFY_INVALID_WORKFLOW`] when the base
/// material or its binding is invalid.
pub fn derive_variation(
    base_material: &ComfyImageMaterial,
    base_params: ImageParams,
    overrides: &[ParamOverride],
    requested_targets: &[String],
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<ComfyVariation, JobError> {
    let mut material = base_material.clone();
    let mut params = base_params;
    let mut seen: Vec<&'static str> = Vec::new();
    for item in overrides {
        let field = item.field();
        if seen.contains(&field) {
            return Err(variation_err(
                format!("field \"{field}\" is overridden twice in one variation"),
                Some(field),
            ));
        }
        seen.push(field);
        match item {
            ParamOverride::Seed(value) => params.seed = *value,
            ParamOverride::Steps(value) => params.steps = *value,
            ParamOverride::Width(value) => params.width = *value,
            ParamOverride::Height(value) => params.height = *value,
            ParamOverride::Cfg(value) => material.cfg = *value,
            ParamOverride::Prompt(value) => material.prompt = value.clone(),
            ParamOverride::NegativePrompt(value) => material.negative_prompt = value.clone(),
            ParamOverride::Model(value) => material.model = value.clone(),
        }
    }
    params.validate().map_err(|error| {
        variation_err(
            format!("variation parameters are invalid: {}", error.message),
            Some("variation.params"),
        )
    })?;
    material.validate()?;
    let bound = material.bind(params)?;
    let mut targets = requested_targets.to_vec();
    targets.sort();
    if targets.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(variation_err(
            "requested output targets contain a duplicate node id",
            Some("variation.targets"),
        ));
    }
    if !targets.is_empty() {
        let supported = select_output_targets(&bound, snapshot);
        for target in &targets {
            let verdict = supported.iter().find(|entry| &entry.node_id == target);
            match verdict {
                Some(entry) if entry.supported => {}
                Some(entry) => {
                    return Err(job_err(
                        COMFY_OUTPUT_TARGET_UNSUPPORTED,
                        format!(
                            "requested output target \"{target}\" ({}) is not supported: {}",
                            entry.class_type, entry.reason
                        ),
                    ));
                }
                None => {
                    return Err(job_err(
                        COMFY_OUTPUT_TARGET_UNSUPPORTED,
                        format!(
                            "requested output target \"{target}\" is not a node of the bound graph"
                        ),
                    ));
                }
            }
        }
    }
    let canonical = serde_json::json!({
        "workflow_digest": material.workflow_digest(),
        "material_fingerprint": material.fingerprint(),
        "seed": params.seed,
        "steps": params.steps,
        "width": params.width,
        "height": params.height,
        "targets": targets,
    });
    Ok(ComfyVariation {
        variation_id: blake3_hex(canonical_json(&canonical).as_bytes()),
        workflow_digest: material.workflow_digest(),
        material_fingerprint: material.fingerprint(),
        material,
        params,
        overrides: overrides.to_vec(),
        requested_targets: targets,
    })
}

/// Derives a bounded batch of variations from one base.
/// Derivation is pure: nothing is submitted or executed, and
/// the base material/parameters are never mutated.
///
/// # Errors
/// [`COMFY_VARIATION_INVALID`] for an empty or oversized
/// batch or duplicate variation ids within it; otherwise the
/// [`derive_variation`] refusals, per spec.
pub fn derive_variations(
    base_material: &ComfyImageMaterial,
    base_params: ImageParams,
    specs: &[VariationSpec],
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<Vec<ComfyVariation>, JobError> {
    if specs.is_empty() {
        return Err(variation_err(
            "at least one variation spec is required",
            Some("variation.specs"),
        ));
    }
    if specs.len() > MAX_VARIATIONS {
        return Err(variation_err(
            format!(
                "variation batch of {} exceeds the {MAX_VARIATIONS} bound",
                specs.len()
            ),
            Some("variation.specs"),
        ));
    }
    let mut derived: Vec<ComfyVariation> = Vec::new();
    for spec in specs {
        let variation = derive_variation(
            base_material,
            base_params,
            &spec.overrides,
            &spec.targets,
            snapshot,
        )?;
        if derived
            .iter()
            .any(|entry| entry.variation_id == variation.variation_id)
        {
            return Err(variation_err(
                format!(
                    "variation {} is derived twice in one batch; each spec must change the derivation",
                    &variation.variation_id[..16]
                ),
                Some("variation.specs"),
            ));
        }
        derived.push(variation);
    }
    Ok(derived)
}

impl ComfyVariation {
    /// Deterministic idempotency key for this variation:
    /// replaying the same derivation replays the same job.
    pub fn idempotency_key(&self) -> String {
        format!("var-{}", self.variation_id)
    }

    /// The exact job intention binding this variation.
    /// Quota/expiry stay caller-declared; the store enforces
    /// cap unit, grants and idempotency as usual.
    pub fn intention(
        &self,
        project_id: impl Into<String>,
        owner: impl Into<String>,
        quota: crate::budget::Amount,
        expires_on: impl Into<String>,
    ) -> JobIntention {
        self.material.intention(
            project_id,
            owner,
            self.idempotency_key(),
            self.params,
            quota,
            expires_on,
        )
    }
}

/// Built-in node classes this adapter knows without a
/// catalog snapshot (SAI-236 snapshot-less rules; a snapshot
/// always overrides them with observed facts).
const BUILTIN_KNOWN_CLASSES: [&str; 7] = [
    "CheckpointLoaderSimple",
    "EmptyLatentImage",
    "CLIPTextEncode",
    "KSampler",
    "VAEDecode",
    "SaveImage",
    "PreviewImage",
];

/// Built-in image-sink classes (snapshot-less rule).
const BUILTIN_IMAGE_SINKS: [&str; 2] = ["SaveImage", "PreviewImage"];

/// One graph node's output-target verdict (SAI-236 AC1):
/// whether selecting this node as a requested output target
/// is supported by the bound graph and, when a snapshot is
/// given, by the server's observed catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyOutputTarget {
    /// Graph node id, verbatim.
    pub node_id: String,
    /// Node class type, verbatim.
    pub class_type: String,
    /// Whether this node is a supported image-output target.
    pub supported: bool,
    /// `image_sink`, `other` or `unknown`.
    pub kind: String,
    /// Why this verdict was reached (bounded, verbatim facts).
    pub reason: String,
}

/// Selects the supported output targets of a bound graph,
/// one verdict per graph node, sorted by node id. With a
/// snapshot, support is observed: the node must be cataloged
/// as an output node with an `IMAGE` output. Without one,
/// only the builtin sinks (`SaveImage`, `PreviewImage`)
/// qualify; unknown classes stay `unknown`, never supported.
pub fn select_output_targets(
    graph: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Vec<ComfyOutputTarget> {
    let mut targets: Vec<ComfyOutputTarget> = Vec::new();
    let Some(nodes) = graph.as_object() else {
        return targets;
    };
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort();
    for node_id in ids {
        let class_type = nodes
            .get(node_id)
            .and_then(|node| node.get("class_type"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let target = match snapshot {
            Some(snapshot) => match snapshot.nodes.get(&class_type) {
                Some(cataloged) => {
                    let output_node = cataloged
                        .raw
                        .get("output_node")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let has_image = node_output_types(&cataloged.raw)
                        .iter()
                        .any(|kind| kind.contains("IMAGE"));
                    if output_node && has_image {
                        ComfyOutputTarget {
                            node_id: node_id.clone(),
                            class_type,
                            supported: true,
                            kind: "image_sink".to_string(),
                            reason: "cataloged output node with an IMAGE output".to_string(),
                        }
                    } else if output_node {
                        ComfyOutputTarget {
                            node_id: node_id.clone(),
                            class_type,
                            supported: false,
                            kind: "other".to_string(),
                            reason: "cataloged output node without an IMAGE output".to_string(),
                        }
                    } else {
                        ComfyOutputTarget {
                            node_id: node_id.clone(),
                            class_type,
                            supported: false,
                            kind: "other".to_string(),
                            reason: "not an output node in the observed catalog".to_string(),
                        }
                    }
                }
                None => ComfyOutputTarget {
                    node_id: node_id.clone(),
                    class_type,
                    supported: false,
                    kind: "unknown".to_string(),
                    reason: format!(
                        "node class not observed in catalog revision {}; support unknown",
                        snapshot.revision()
                    ),
                },
            },
            None => {
                if BUILTIN_IMAGE_SINKS.contains(&class_type.as_str()) {
                    ComfyOutputTarget {
                        node_id: node_id.clone(),
                        class_type,
                        supported: true,
                        kind: "image_sink".to_string(),
                        reason: "builtin image sink (snapshot-less rule)".to_string(),
                    }
                } else if BUILTIN_KNOWN_CLASSES.contains(&class_type.as_str()) {
                    ComfyOutputTarget {
                        node_id: node_id.clone(),
                        class_type,
                        supported: false,
                        kind: "other".to_string(),
                        reason: "builtin node that is not an image sink".to_string(),
                    }
                } else {
                    ComfyOutputTarget {
                        node_id: node_id.clone(),
                        class_type,
                        supported: false,
                        kind: "unknown".to_string(),
                        reason: "class not observed and not a builtin sink; support unknown"
                            .to_string(),
                    }
                }
            }
        };
        targets.push(target);
    }
    targets
}

/// Determinism class of one bound graph input (SAI-236 AC3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputClass {
    /// Literal or link to a deterministic node, under the
    /// stated v1 rules; eligible for a reuse claim.
    Deterministic,
    /// The node embeds entropy, time or network access under
    /// the stated v1 rules; never eligible.
    NonIdempotent,
    /// Cannot be established from the graph and snapshot;
    /// never eligible, and never silently treated as either.
    Unknown,
}

/// One classified bound-graph input (SAI-236 AC3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClassifiedInput {
    /// Graph node id owning the input.
    pub node_id: String,
    /// Owning node class type, verbatim.
    pub class_type: String,
    /// Input field name, verbatim.
    pub input_name: String,
    /// Determinism class under the v1 rules.
    pub class: InputClass,
    /// Why this class was assigned.
    pub reason: String,
}

/// Classification of every input of one bound graph
/// (SAI-236 AC3): `reuse_eligible` is true only when every
/// classified input is deterministic. Any `unknown` or
/// `non_idempotent` input blocks the claim and is named in
/// `blockers`, even if the server later reports cached
/// nodes: eligibility is Saiakera's gate, cache events are
/// the server's facts, and the two never launder each other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputClassificationReport {
    /// Report schema (`saiakera.comfy-input-classification.v1`).
    pub schema: String,
    /// Every bound input, sorted by node id then input name.
    pub inputs: Vec<ClassifiedInput>,
    /// True only when every input is deterministic.
    pub reuse_eligible: bool,
    /// One `node/input: reason` entry per blocking input.
    pub blockers: Vec<String>,
}

/// Node-level v1 entropy rule: a node embeds entropy, time
/// or network access when its class names random/time/
/// download behavior without a literal seed input, or its
/// seed control spells `randomize`. Returning `Some` names
/// the matched rule; everything else is decided per input.
fn entropy_reason(class_type: &str, inputs: &serde_json::Map<String, Value>) -> Option<String> {
    let lowered = class_type.to_lowercase();
    let has_literal_seed = ["seed", "noise_seed", "control_seed"].iter().any(|name| {
        inputs
            .get(*name)
            .is_some_and(|value| !value.is_array() && !value.is_string())
    });
    if lowered.contains("random") && !has_literal_seed {
        return Some(format!(
            "node class \"{class_type}\" names random behavior without a literal seed input"
        ));
    }
    if lowered.contains("timestamp")
        || lowered.contains("currenttime")
        || lowered.contains("datetime")
    {
        return Some(format!(
            "node class \"{class_type}\" names time-derived values"
        ));
    }
    if lowered.contains("download") {
        return Some(format!(
            "node class \"{class_type}\" names network retrieval"
        ));
    }
    if inputs
        .get("control_after_generate")
        .and_then(Value::as_str)
        .is_some_and(|control| control == "randomize")
    {
        return Some("seed control is `randomize`".to_string());
    }
    None
}

fn snapshot_input_names(cataloged_raw: &Value) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Some(sections) = cataloged_raw.get("input").and_then(Value::as_object) {
        for section in ["required", "optional"] {
            if let Some(fields) = sections.get(section).and_then(Value::as_object) {
                for name in fields.keys() {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
        }
    }
    names
}

fn class_known(
    class_type: &str,
    graph: &serde_json::Map<String, Value>,
    node_id: &str,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> bool {
    let _ = graph;
    let _ = node_id;
    match snapshot {
        Some(snapshot) => {
            snapshot.catalogs_node(class_type) || BUILTIN_KNOWN_CLASSES.contains(&class_type)
        }
        None => BUILTIN_KNOWN_CLASSES.contains(&class_type),
    }
}

/// Classifies every input of a bound graph under the v1
/// rules documented on [`InputClass`]. Pure: no server is
/// contacted, and unknown stays unknown rather than being
/// rounded to the nearest comfortable answer.
pub fn classify_graph_inputs(
    graph: &Value,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> InputClassificationReport {
    let mut classified: Vec<ClassifiedInput> = Vec::new();
    let Some(nodes) = graph.as_object() else {
        return InputClassificationReport {
            schema: COMFY_INPUT_CLASSIFICATION_SCHEMA.to_string(),
            inputs: classified,
            reuse_eligible: false,
            blockers: vec!["graph is not a node object".to_string()],
        };
    };
    // Node-level entropy verdicts first (link propagation
    // reads them).
    let mut entropy: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for (node_id, node) in nodes {
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let empty = serde_json::Map::new();
        let inputs = node
            .get("inputs")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        if let Some(reason) = entropy_reason(class_type, inputs) {
            entropy.insert(node_id.clone(), reason);
        }
    }
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort();
    for node_id in ids {
        let node = nodes.get(node_id).expect("sorted graph keys");
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(inputs) = node.get("inputs").and_then(Value::as_object) else {
            continue;
        };
        let mut names: Vec<&String> = inputs.keys().collect();
        names.sort();
        for input_name in names {
            let value = inputs.get(input_name).expect("sorted input keys");
            let verdict = classify_one_input(
                node_id,
                &class_type,
                input_name,
                value,
                nodes,
                snapshot,
                &entropy,
            );
            classified.push(verdict);
        }
    }
    let blockers: Vec<String> = classified
        .iter()
        .filter(|entry| entry.class != InputClass::Deterministic)
        .map(|entry| format!("{}/{}: {}", entry.node_id, entry.input_name, entry.reason))
        .collect();
    let reuse_eligible = !classified.is_empty()
        && classified
            .iter()
            .all(|e| e.class == InputClass::Deterministic);
    InputClassificationReport {
        schema: COMFY_INPUT_CLASSIFICATION_SCHEMA.to_string(),
        inputs: classified,
        reuse_eligible,
        blockers,
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_one_input(
    node_id: &str,
    class_type: &str,
    input_name: &str,
    value: &Value,
    graph: &serde_json::Map<String, Value>,
    snapshot: Option<&ComfyCatalogSnapshot>,
    entropy: &std::collections::BTreeMap<String, String>,
) -> ClassifiedInput {
    let make = |class: InputClass, reason: String| ClassifiedInput {
        node_id: node_id.to_string(),
        class_type: class_type.to_string(),
        input_name: input_name.to_string(),
        class,
        reason,
    };
    if let Some(reason) = entropy.get(node_id) {
        return make(InputClass::NonIdempotent, reason.clone());
    }
    if let Some(snapshot) = snapshot {
        match snapshot.nodes.get(class_type) {
            Some(cataloged) => {
                let spelled = snapshot_input_names(&cataloged.raw);
                if !spelled.iter().any(|name| name == input_name) {
                    return make(
                        InputClass::Unknown,
                        "input is not in the observed catalog schema".to_string(),
                    );
                }
            }
            None if !BUILTIN_KNOWN_CLASSES.contains(&class_type) => {
                return make(
                    InputClass::Unknown,
                    format!(
                        "node class not observed in catalog revision {}",
                        snapshot.revision()
                    ),
                );
            }
            None => {}
        }
    } else if !BUILTIN_KNOWN_CLASSES.contains(&class_type) {
        return make(
            InputClass::Unknown,
            "node class not observed (snapshot-less classification)".to_string(),
        );
    }
    if let Some(link) = value.as_array() {
        let source_id = link.first().and_then(Value::as_str).unwrap_or_default();
        let Some(source) = graph.get(source_id) else {
            return make(
                InputClass::Unknown,
                format!("link names missing source node \"{source_id}\""),
            );
        };
        if let Some(reason) = entropy.get(source_id) {
            return make(
                InputClass::NonIdempotent,
                format!("link to non-idempotent node \"{source_id}\": {reason}"),
            );
        }
        let source_class = source
            .get("class_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !class_known(source_class, graph, source_id, snapshot) {
            return make(
                InputClass::Unknown,
                format!(
                    "link source node \"{source_id}\" class \"{source_class}\" is not observed"
                ),
            );
        }
        return make(
            InputClass::Deterministic,
            format!("link to deterministic node \"{source_id}\""),
        );
    }
    if value
        .as_str()
        .is_some_and(|text| text.contains("{{saiakera."))
    {
        return make(
            InputClass::Unknown,
            "unresolved dynamic value (unbound sentinel)".to_string(),
        );
    }
    make(InputClass::Deterministic, "literal value".to_string())
}

/// Caller-declared affinity context for one managed runtime
/// (SAI-236 AC5): the private instance id (SAI-232 manifest
/// identity) and/or catalog revision the run is measured
/// against. Both stay optional; an absent axis is reported
/// as absent, never invented.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AffinityContext {
    /// Managed runtime instance id, when the run targets a
    /// privately installed instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_instance_id: Option<String>,
    /// Catalog revision observed for the target, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_revision: Option<String>,
}

/// Measured affinity identity of one run (SAI-236 AC2/AC5):
/// endpoint, observed server version, optional catalog
/// revision and runtime instance, and the workflow digest,
/// bound into one key. Affinity is a label on evidence;
/// ComfyUI's own process still owns every cache and VRAM
/// decision, and no mutable state is shared through this key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyAffinity {
    /// Adopted server origin the run measured against.
    pub endpoint: String,
    /// Server version observed at probe time.
    pub server_version: String,
    /// Catalog revision, when the caller bound one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_revision: Option<String>,
    /// Managed runtime instance id, when bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_instance_id: Option<String>,
    /// Workflow template digest the run executed.
    pub workflow_digest: String,
    /// Blake3 of the canonical affinity fields above.
    pub key: String,
}

/// Builds the measured affinity identity of a run from its
/// endpoint, observed server version and optional revision
/// axes.
pub fn affinity_of(
    endpoint: &str,
    server_version: &str,
    catalog_revision: Option<&str>,
    runtime_instance_id: Option<&str>,
    workflow_digest: &str,
) -> ComfyAffinity {
    let canonical = serde_json::json!({
        "endpoint": endpoint,
        "server_version": server_version,
        "catalog_revision": catalog_revision,
        "runtime_instance_id": runtime_instance_id,
        "workflow_digest": workflow_digest,
    });
    ComfyAffinity {
        endpoint: endpoint.to_string(),
        server_version: server_version.to_string(),
        catalog_revision: catalog_revision.map(str::to_string),
        runtime_instance_id: runtime_instance_id.map(str::to_string),
        workflow_digest: workflow_digest.to_string(),
        key: blake3_hex(canonical_json(&canonical).as_bytes()),
    }
}

/// Relation between two measured affinities: `same_instance`
/// (identical keys), `different_instance` (different
/// endpoint or runtime instance), `different_revision`
/// (same endpoint, different server/catalog/workflow
/// revision) or `unknown` (keys differ on an axis that has
/// no declared incompatibility).
pub fn affinity_relation(a: &ComfyAffinity, b: &ComfyAffinity) -> &'static str {
    if a.key == b.key {
        return "same_instance";
    }
    let runtime_clash = match (&a.runtime_instance_id, &b.runtime_instance_id) {
        (Some(left), Some(right)) => left != right,
        _ => false,
    };
    if a.endpoint != b.endpoint || runtime_clash {
        return "different_instance";
    }
    let catalog_clash = match (&a.catalog_revision, &b.catalog_revision) {
        (Some(left), Some(right)) => left != right,
        _ => false,
    };
    if a.server_version != b.server_version
        || catalog_clash
        || a.workflow_digest != b.workflow_digest
    {
        return "different_revision";
    }
    "unknown"
}

/// One measured variation run (SAI-236 AC3/AC4): timings and
/// poll counts from the actual render, the cache nodes the
/// server itself reported (or `unknown` when it reported
/// none), the reuse-eligibility gate from input
/// classification, and full/partial delivery measured
/// against both the requested targets and every supported
/// sink. `partial_execution` names whether a subset request
/// could have run partially: the legacy API has no such
/// mode, so any strict subset is `unsupported_by_legacy_api`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyRunObservation {
    /// Observation schema (`saiakera.comfy-run-observation.v1`).
    pub schema: String,
    /// Variation this run measured.
    pub variation_id: String,
    /// Measured affinity identity of the run.
    pub affinity: ComfyAffinity,
    /// Server prompt id rendered.
    pub prompt_id: String,
    /// Deterministic client id presented.
    pub client_id: String,
    /// Whether an earlier submission was adopted (SAI-225
    /// reconciliation, not a node-cache claim).
    pub adopted_existing: bool,
    /// Render wall time in milliseconds, measured.
    pub duration_ms: u64,
    /// History polls issued until completion, measured.
    pub poll_count: u64,
    /// Polls that found the prompt still pending, measured.
    pub pending_polls: u64,
    /// Node ids the server reported as cached; empty when
    /// unreported.
    pub server_reported_cached_nodes: Vec<String>,
    /// `reported_by_server` only when the server reported
    /// cached nodes; otherwise `unknown`. Timing never
    /// promotes this to a hit.
    pub cache_claim: String,
    /// Reuse eligibility from input classification (AC3).
    pub reuse_eligible: bool,
    /// Blocking inputs when not eligible.
    pub reuse_blockers: Vec<String>,
    /// Effective requested targets (all supported sinks when
    /// the variation requested none), sorted.
    pub requested_targets: Vec<String>,
    /// Every supported image sink of the bound graph, sorted.
    pub supported_targets: Vec<String>,
    /// Node ids the server history actually delivered, sorted.
    pub delivered_targets: Vec<String>,
    /// Delivery vs the effective request: `full`, `partial`
    /// or `empty`.
    pub completeness: String,
    /// Delivery vs every supported sink: `full`, `partial`
    /// or `empty`.
    pub supported_coverage: String,
    /// `unsupported_by_legacy_api` when the effective request
    /// is a strict subset of the supported sinks, else
    /// `not_applicable`.
    pub partial_execution: String,
}

fn coverage(delivered: &[String], wanted: &[String]) -> String {
    if delivered.is_empty() {
        return "empty".to_string();
    }
    if wanted.iter().all(|id| delivered.contains(id)) {
        "full".to_string()
    } else {
        "partial".to_string()
    }
}

/// Builds the measured observation of one variation run from
/// its render evidence: the bound graph is re-derived from
/// the variation (never from server claims), inputs are
/// classified, targets are selected, and affinity is bound
/// from the evidence endpoint/version plus the caller's
/// revision axes.
///
/// # Errors
/// [`COMFY_INVALID_WORKFLOW`] when the variation no longer
/// binds (should be unreachable for a derived variation).
pub fn observe_variation_run(
    variation: &ComfyVariation,
    evidence: &ComfyEvidence,
    context: &AffinityContext,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<ComfyRunObservation, JobError> {
    let graph = variation.material.bind(variation.params)?;
    let classification = classify_graph_inputs(&graph, snapshot);
    let supported_targets: Vec<String> = select_output_targets(&graph, snapshot)
        .into_iter()
        .filter(|target| target.supported)
        .map(|target| target.node_id)
        .collect();
    let requested_targets = if variation.requested_targets.is_empty() {
        supported_targets.clone()
    } else {
        variation.requested_targets.clone()
    };
    let mut delivered_targets: Vec<String> = Vec::new();
    for output in &evidence.outputs {
        if !delivered_targets.contains(&output.node_id) {
            delivered_targets.push(output.node_id.clone());
        }
    }
    delivered_targets.sort();
    let partial_execution = if requested_targets.len() < supported_targets.len() {
        "unsupported_by_legacy_api".to_string()
    } else {
        "not_applicable".to_string()
    };
    Ok(ComfyRunObservation {
        schema: COMFY_RUN_OBSERVATION_SCHEMA.to_string(),
        variation_id: variation.variation_id.clone(),
        affinity: affinity_of(
            &evidence.endpoint,
            &evidence.server_version,
            context.catalog_revision.as_deref(),
            context.runtime_instance_id.as_deref(),
            &evidence.workflow_digest,
        ),
        prompt_id: evidence.prompt_id.clone(),
        client_id: evidence.client_id.clone(),
        adopted_existing: evidence.adopted_existing,
        duration_ms: evidence.duration_ms,
        poll_count: evidence.poll_count,
        pending_polls: evidence.pending_polls,
        server_reported_cached_nodes: evidence.server_reported_cached_nodes.clone(),
        cache_claim: if evidence.server_reported_cached_nodes.is_empty() {
            "unknown".to_string()
        } else {
            "reported_by_server".to_string()
        },
        reuse_eligible: classification.reuse_eligible,
        reuse_blockers: classification.blockers,
        completeness: coverage(&delivered_targets, &requested_targets),
        supported_coverage: coverage(&delivered_targets, &supported_targets),
        partial_execution,
        requested_targets,
        supported_targets,
        delivered_targets,
    })
}

/// Cold/warm comparison of two measured runs (SAI-236
/// AC4/AC5): durations, poll counts, cache claims and
/// delivery verdicts side by side, the affinity relation
/// between the runs, and a verdict that only ever describes
/// what was measured — a faster warm run with no server
/// cache report stays `cache_unreported`, never a hit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComfyColdWarmComparison {
    /// Report schema (`saiakera.comfy-cold-warm.v1`).
    pub schema: String,
    /// `same_instance`, `different_instance`,
    /// `different_revision` or `unknown`.
    pub affinity_relation: String,
    /// Whether both runs measured the same affinity key.
    pub same_affinity: bool,
    /// First (cold) run duration in milliseconds, measured.
    pub cold_duration_ms: u64,
    /// Second (warm) run duration in milliseconds, measured.
    pub warm_duration_ms: u64,
    /// Warm minus cold duration (negative means warm faster).
    pub duration_delta_ms: i64,
    /// History polls of the cold run.
    pub cold_poll_count: u64,
    /// History polls of the warm run.
    pub warm_poll_count: u64,
    /// Pending polls of the cold run.
    pub cold_pending_polls: u64,
    /// Pending polls of the warm run.
    pub warm_pending_polls: u64,
    /// Cache claim of the cold run (`unknown` or
    /// `reported_by_server`).
    pub cold_cache_claim: String,
    /// Cache claim of the warm run.
    pub warm_cache_claim: String,
    /// Cached nodes the cold run's server reported.
    pub cold_server_reported_cached_nodes: Vec<String>,
    /// Cached nodes the warm run's server reported.
    pub warm_server_reported_cached_nodes: Vec<String>,
    /// Reuse eligibility of the cold run's graph.
    pub cold_reuse_eligible: bool,
    /// Reuse eligibility of the warm run's graph.
    pub warm_reuse_eligible: bool,
    /// Delivery completeness of the cold run vs its request.
    pub cold_completeness: String,
    /// Delivery completeness of the warm run vs its request.
    pub warm_completeness: String,
    /// Measured verdict (see module docs): describes timing
    /// and reports, never infers a cache hit.
    pub verdict: String,
}

/// Compares a cold (first) run against a later (warm) run.
/// Pure projection of the two observations.
pub fn compare_runs(
    cold: &ComfyRunObservation,
    warm: &ComfyRunObservation,
) -> ComfyColdWarmComparison {
    let relation = affinity_relation(&cold.affinity, &warm.affinity);
    let verdict = if relation != "same_instance" {
        "incompatible_affinity_measured_without_sharing".to_string()
    } else if warm.cache_claim == "reported_by_server" {
        "same_instance_server_reported_cache".to_string()
    } else {
        "same_instance_timing_measured_cache_unreported".to_string()
    };
    ComfyColdWarmComparison {
        schema: COMFY_COLD_WARM_SCHEMA.to_string(),
        affinity_relation: relation.to_string(),
        same_affinity: cold.affinity.key == warm.affinity.key,
        cold_duration_ms: cold.duration_ms,
        warm_duration_ms: warm.duration_ms,
        duration_delta_ms: i64::try_from(warm.duration_ms).unwrap_or(i64::MAX)
            - i64::try_from(cold.duration_ms).unwrap_or(i64::MAX),
        cold_poll_count: cold.poll_count,
        warm_poll_count: warm.poll_count,
        cold_pending_polls: cold.pending_polls,
        warm_pending_polls: warm.pending_polls,
        cold_cache_claim: cold.cache_claim.clone(),
        warm_cache_claim: warm.cache_claim.clone(),
        cold_server_reported_cached_nodes: cold.server_reported_cached_nodes.clone(),
        warm_server_reported_cached_nodes: warm.server_reported_cached_nodes.clone(),
        cold_reuse_eligible: cold.reuse_eligible,
        warm_reuse_eligible: warm.reuse_eligible,
        cold_completeness: cold.completeness.clone(),
        warm_completeness: warm.completeness.clone(),
        verdict,
    }
}

/// Outcome of [`execute_variation`]: the immutable
/// variation, the SAI-225 execution outcome, and the
/// measured observation when this call actually rendered
/// (`None` on an idempotent replay, which measured nothing
/// new).
#[derive(Clone, Debug)]
pub struct VariationOutcome {
    /// Variation that was executed.
    pub variation: ComfyVariation,
    /// Submission/execution outcome from the job store.
    pub outcome: ComfyOutcome,
    /// Measured run observation, when rendered now.
    pub observation: Option<ComfyRunObservation>,
}

/// Executes one derived variation through the existing job
/// contract (a thin wrapper over [`submit_and_execute`] with
/// the variation's material, parameters and derived
/// idempotency key) and measures its observation when it
/// renders. Sequential caller loops are the scheduling
/// story: no new scheduler, no shared mutable state between
/// profiles, each variation an independent job.
///
/// # Errors
/// The [`submit_and_execute`] refusals, plus
/// [`COMFY_INVALID_WORKFLOW`] from observation binding.
#[allow(clippy::too_many_arguments)]
pub fn execute_variation(
    store: &JobStore,
    grant: &JobGrant,
    date: &str,
    variation: &ComfyVariation,
    quota: crate::budget::Amount,
    expires_on: &str,
    config: ComfyConfig,
    ctx: &OperationContext,
    hook: &mut dyn FnMut(ExecPoint) -> Result<(), JobError>,
    affinity_context: &AffinityContext,
    snapshot: Option<&ComfyCatalogSnapshot>,
) -> Result<VariationOutcome, JobError> {
    let outcome = submit_and_execute(
        store,
        grant,
        date,
        &variation.material,
        variation.params,
        quota,
        expires_on,
        &variation.idempotency_key(),
        config,
        ctx,
        hook,
    )?;
    let observation = match &outcome.evidence {
        Some(evidence) => Some(observe_variation_run(
            variation,
            evidence,
            affinity_context,
            snapshot,
        )?),
        None => None,
    };
    Ok(VariationOutcome {
        variation: variation.clone(),
        outcome,
        observation,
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
            ImageParams::from_job_input(&p.to_job_input()).expect("roundtrip"),
            p
        );
        let zero = RenderInput {
            seed: None,
            frame: 1,
            count: 0,
            fps: 512,
            end_cm: 512,
        };
        assert!(ImageParams::from_legacy_input(&zero).is_err());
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
        let input = params().to_job_input();
        assert_eq!(a.client_id(&input), a.client_id(&input));
        let other_seed = ImageParams {
            seed: 43,
            ..params()
        };
        assert_ne!(a.client_id(&input), a.client_id(&other_seed.to_job_input()));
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
            HistoryVerdict::Success {
                outputs,
                cached_nodes,
            } => {
                assert_eq!(outputs.len(), 1);
                assert_eq!(outputs[0].node_id, "9");
                assert_eq!(outputs[0].reference.filename, "a.png");
                assert_eq!(outputs[0].reference.subfolder, "sub");
                assert!(cached_nodes.is_empty());
            }
            other => panic!("expected success, got {other:?}"),
        }
        // SAI-236: every delivered output is attributed to its
        // node, and server-reported cache events are measured
        // verbatim — never inferred from timing.
        let multi = serde_json::json!({
            "p1": {
                "status": {"status_str": "success", "completed": true,
                    "messages": [["execution_cached", {"nodes": ["7", "6"]}]]},
                "outputs": {
                    "10": {"images": [{"filename": "b.png", "subfolder": "", "type": "output"}]},
                    "9": {"images": [{"filename": "a.png", "subfolder": "", "type": "output"}]}
                }
            }
        });
        match parse_history(&multi, "p1") {
            HistoryVerdict::Success {
                outputs,
                cached_nodes,
            } => {
                assert_eq!(outputs.len(), 2);
                assert_eq!(outputs[0].node_id, "10");
                assert_eq!(outputs[1].node_id, "9");
                assert_eq!(cached_nodes, vec!["6".to_string(), "7".to_string()]);
            }
            other => panic!("expected multi success, got {other:?}"),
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
        // same seed through the media job input's seed field
        // is capped at the v1 executable range (SAI-252), which
        // SAI-228 does not widen. Since SAI-260 there is no
        // cinematic frame on this route at all.
        let params = ImageParams {
            seed: 42,
            steps: 4,
            width: 64,
            height: 64,
        };
        let input = params.to_job_input();
        let media = input.as_media().expect("evolved media variant");
        assert_eq!(
            media.seed,
            crate::jobs::ExecutableSeed::new(42).expect("seed inside the bound")
        );
        assert_eq!((media.steps, media.width_px, media.height_px), (4, 64, 64));
        let wire = serde_json::to_value(input).expect("media input serializes");
        assert_eq!(wire["kind"], "media");
        for cinematic_key in ["frame", "count", "fps", "end_cm"] {
            assert!(
                wire.get(cinematic_key).is_none(),
                "no {cinematic_key} on media wire"
            );
        }
    }

    #[test]
    fn image_params_enforce_the_v1_executable_seed_bound() {
        // SAI-245: the execution-bound seed contract, at the
        // exact frontier. 0 and 65535 pass untouched; 65536 is
        // refused whole (never truncated or clamped) with the
        // stable invalid-intention code and a seed-named,
        // actionable message. Values past u32 (2^53+1,
        // u64::MAX) are unrepresentable in this typed field at
        // all — the CLI parse refuses them in the same bound
        // (see `main.rs`), and graph-level exactness above
        // stays untouched.
        let params = |seed: u32| ImageParams {
            seed,
            steps: 4,
            width: 64,
            height: 64,
        };
        for seed in [0u32, 65_535] {
            params(seed)
                .validate()
                .expect("seed inside the bound executes");
            assert_eq!(
                ImageParams::from_job_input(&params(seed).to_job_input())
                    .expect("seed inside the bound reads back"),
                params(seed),
                "seed {seed} round-trips the media input exactly"
            );
        }
        let err = params(65_536).validate().expect_err("seed 65536 refuses");
        assert_eq!(err.code, crate::jobs::INVALID_INTENTION);
        assert!(
            err.message
                .contains("seed 65536 exceeds the v1 executable range 0..=65535"),
            "{}",
            err.message
        );
        assert!(
            err.message
                .contains("exact u64 seeds stay valid in graph authoring"),
            "{}",
            err.message
        );
        let err = ImageParams::from_job_input(&params(65_536).to_job_input())
            .expect_err("the bound holds through the media input too");
        assert_eq!(err.code, crate::jobs::INVALID_INTENTION);

        // SAI-252/SAI-260: the evolved media seed never
        // depends on a frame (there is none). The legacy
        // adapter keeps both flat readings: the SAI-252 form
        // (dedicated seed field beside an untouched frame)
        // and the pre-SAI-252 form (seed read from frame),
        // and an over-bound legacy frame refuses with the
        // same stable diagnostic.
        let flat_252 = RenderInput {
            frame: 24,
            count: 4,
            fps: 64,
            end_cm: 64,
            seed: Some(crate::jobs::ExecutableSeed(65_535)),
        };
        assert_eq!(
            ImageParams::from_legacy_input(&flat_252).expect("seed-field seed reads"),
            params(65_535),
            "frame=24 must not mask seed=65535"
        );
        let legacy = RenderInput {
            frame: 42,
            count: 4,
            fps: 64,
            end_cm: 64,
            seed: None,
        };
        assert_eq!(
            ImageParams::from_legacy_input(&legacy).expect("legacy seed reads from frame"),
            params(42)
        );
        let legacy_over = RenderInput {
            frame: 65_536,
            ..legacy
        };
        let err = ImageParams::from_legacy_input(&legacy_over)
            .expect_err("legacy over-bound seed refuses whole");
        assert_eq!(err.code, crate::jobs::INVALID_INTENTION);
        assert!(
            err.message
                .contains("seed 65536 exceeds the v1 executable range 0..=65535"),
            "{}",
            err.message
        );
        // Over-bound evolved wire values past u32 refuse whole
        // with exact digits — never rounded to ...992, never
        // truncated into the bound.
        for value in [9_007_199_254_740_993u64, u64::MAX] {
            let wire = JobInput::Media(crate::jobs::MediaInput {
                seed: crate::jobs::ExecutableSeed(value),
                steps: 4,
                width_px: 64,
                height_px: 64,
            });
            let err =
                ImageParams::from_job_input(&wire).expect_err("over-u32 wire seed refuses whole");
            assert_eq!(err.code, crate::jobs::INVALID_INTENTION);
            assert!(
                err.message.contains(&value.to_string()),
                "exact digits survive: {}",
                err.message
            );
        }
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

    // SAI-229: blueprint import/compose over the pinned
    // observed document, built from served text so widget
    // order is the document order.
    const PINNED_CATALOG_TEXT: &str =
        include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
    const VISUAL_FIXTURE: &str =
        include_str!("../sdk/typescript/fixtures/comfy-visual-workflow.json");
    const BLUEPRINT_FIXTURE: &str = include_str!("../sdk/typescript/fixtures/comfy-blueprint.json");

    fn pinned_snapshot_text() -> ComfyCatalogSnapshot {
        ComfyCatalogSnapshot::from_object_info_text(PINNED_CATALOG_TEXT).expect("pinned snapshot")
    }

    fn api_fragment_graph() -> Value {
        serde_json::json!({
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "left prompt", "clip": ["4", 1]}}
        })
    }

    fn sampler_fragment_graph() -> Value {
        serde_json::json!({
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "pinned.safetensors"}},
            "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 64, "height": 64, "batch_size": 1}},
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "right prompt", "clip": ["4", 1]}},
            "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}},
            "3": {"class_type": "KSampler", "inputs": {
                "seed": 42, "steps": 4, "cfg": 7.0, "sampler_name": "euler",
                "scheduler": "normal", "denoise": 1.0, "model": ["4", 0],
                "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]
            }},
            "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
            "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "saiakera", "images": ["8", 0]}}
        })
    }

    #[test]
    fn blueprint_api_import_preserves_source_and_derives_ports() {
        let snapshot = pinned_snapshot_text();
        assert!(snapshot.inputs_document_ordered());
        assert_eq!(
            snapshot.input_order("KSampler").expect("order"),
            [
                "seed",
                "steps",
                "cfg",
                "sampler_name",
                "scheduler",
                "denoise",
                "model",
                "positive",
                "negative",
                "latent_image"
            ]
        );
        let source = api_fragment_graph();
        let blueprint = import_api_prompt(&source, Some(&snapshot), None).expect("api import");
        assert_eq!(blueprint.source_kind, BLUEPRINT_SOURCE_API);
        assert_eq!(blueprint.source, source, "source preserved verbatim");
        assert_eq!(blueprint.prompt, source);
        assert_eq!(blueprint.catalog_revision, snapshot.revision());
        assert!(blueprint.ports.iter().any(|port| {
            port.name == "4.model" && port.port_type == "MODEL" && port.status == "observed"
        }));
        assert!(blueprint.ports.iter().any(|port| port.name == "6#0"));
        assert!(blueprint.requirements.models.iter().any(|model| {
            model.name.as_deref() == Some("pinned.safetensors") && model.status == "declared"
        }));
        // Stale expected revision refuses with the SAI-228 code.
        let err =
            import_api_prompt(&source, Some(&snapshot), Some("0000")).expect_err("stale refuses");
        assert_eq!(err.code(), COMFY_PROMPT_STALE);
        // Dangling link refuses even without a snapshot.
        let dangling = serde_json::json!({
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "x", "clip": ["9", 1]}}
        });
        let err = import_api_prompt(&dangling, None, None).expect_err("dangling refuses");
        assert_eq!(err.code(), COMFY_BLUEPRINT_DANGLING);
    }

    #[test]
    fn blueprint_visual_import_compiles_widgets_links_and_reroute() {
        let snapshot = pinned_snapshot_text();
        let source: Value = serde_json::from_str(VISUAL_FIXTURE).expect("visual fixture");
        let blueprint =
            import_visual_workflow(&source, Some(&snapshot), None).expect("visual import");
        assert_eq!(blueprint.source_kind, BLUEPRINT_SOURCE_VISUAL);
        assert_eq!(blueprint.source, source, "visual source preserved verbatim");
        let prompt = &blueprint.prompt;
        assert_eq!(prompt["4"]["inputs"]["ckpt_name"], "pinned.safetensors");
        assert_eq!(prompt["6"]["inputs"]["text"], "a red cube");
        assert_eq!(prompt["3"]["inputs"]["seed"], 42);
        assert_eq!(
            prompt["3"]["inputs"]["positive"],
            serde_json::json!(["6", 0])
        );
        assert_eq!(prompt["3"]["inputs"]["model"], serde_json::json!(["4", 0]));
        // Reroute expanded away: save reads the decode output.
        assert_eq!(prompt["9"]["inputs"]["images"], serde_json::json!(["8", 0]));
        assert!(prompt.get("10").is_none(), "reroute node not emitted");
        assert_eq!(prompt.as_object().map(|nodes| nodes.len()), Some(7));
        // Frontend-only control widget and canvas groups are
        // classified, never silent; the source still holds them.
        assert!(blueprint.diagnostics.iter().any(|diag| {
            diag.code == COMFY_BLUEPRINT_FRONTEND_FIELD
                && diag.field.as_deref() == Some("control_after_generate")
        }));
        assert!(blueprint.diagnostics.iter().any(|diag| {
            diag.code == COMFY_BLUEPRINT_FRONTEND_FIELD && diag.field.as_deref() == Some("groups")
        }));
        assert!(
            blueprint
                .requirements
                .models
                .iter()
                .any(|model| { model.name.as_deref() == Some("pinned.safetensors") })
        );
        // The compiled prompt validates clean against the snapshot.
        let report = snapshot.validate_prompt(prompt, None).expect("validate");
        assert!(report.valid, "{:?}", report.diagnostics);
        assert_eq!(report.workflow_digest, blueprint.workflow_digest);
    }

    #[test]
    fn blueprint_visual_import_rejects_frontend_only_and_widget_mismatch() {
        let snapshot = pinned_snapshot_text();
        let mut source: Value = serde_json::from_str(VISUAL_FIXTURE).expect("visual fixture");
        // Muted node: frontend-only behavior refuses.
        source["nodes"][4]["mode"] = serde_json::json!(1);
        let err =
            import_visual_workflow(&source, Some(&snapshot), None).expect_err("muted node refuses");
        assert_eq!(err.code(), COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED);
        assert!(
            err.diagnostics
                .iter()
                .any(|diag| diag.node_id.as_deref() == Some("3"))
        );
        // Short widgets_values: mismatch names the expected inputs.
        let mut source: Value = serde_json::from_str(VISUAL_FIXTURE).expect("visual fixture");
        source["nodes"][4]["widgets_values"] = serde_json::json!([42, 20]);
        let err = import_visual_workflow(&source, Some(&snapshot), None)
            .expect_err("short widgets refuse");
        assert_eq!(err.code(), COMFY_BLUEPRINT_WIDGET_MISMATCH);
        assert!(
            err.diagnostics
                .iter()
                .any(|diag| diag.message.contains("seed, steps, cfg"))
        );
        // Snapshot from a parsed Value carries no served order:
        // widget mapping refuses instead of guessing.
        let unordered: Value = serde_json::from_str(PINNED_CATALOG_TEXT).expect("pinned value");
        let snapshot_value =
            ComfyCatalogSnapshot::from_object_info(&unordered).expect("value snapshot");
        assert!(!snapshot_value.inputs_document_ordered());
        let source: Value = serde_json::from_str(VISUAL_FIXTURE).expect("visual fixture");
        let err = import_visual_workflow(&source, Some(&snapshot_value), None)
            .expect_err("unordered snapshot refuses widget mapping");
        assert_eq!(err.code(), COMFY_BLUEPRINT_WIDGET_MISMATCH);
    }

    #[test]
    fn blueprint_subgraph_import_expands_instance_and_promoted_widget() {
        let snapshot = pinned_snapshot_text();
        let source: Value = serde_json::from_str(BLUEPRINT_FIXTURE).expect("blueprint fixture");
        let blueprint =
            import_visual_workflow(&source, Some(&snapshot), None).expect("blueprint import");
        assert_eq!(blueprint.source, source, "blueprint source preserved");
        assert_eq!(blueprint.expanded_subgraphs, ["20"]);
        let prompt = &blueprint.prompt;
        assert!(prompt.get("20").is_none(), "instance node expanded away");
        assert_eq!(prompt["20/1"]["inputs"]["ckpt_name"], "pinned.safetensors");
        // Promoted widget feeds the inner encode text directly.
        assert_eq!(prompt["20/2"]["inputs"]["text"], "a red cube");
        assert_eq!(
            prompt["20/2"]["inputs"]["clip"],
            serde_json::json!(["20/1", 1])
        );
        assert_eq!(prompt["20/4"]["inputs"]["seed"], 7);
        assert_eq!(
            prompt["20/4"]["inputs"]["positive"],
            serde_json::json!(["20/2", 0])
        );
        assert_eq!(
            prompt["20/4"]["inputs"]["negative"],
            serde_json::json!(["20/5", 0])
        );
        assert_eq!(prompt["20/5"]["inputs"]["text"], "blurry");
        // Instance output boundary resolves to the inner decode.
        assert_eq!(
            prompt["21"]["inputs"]["images"],
            serde_json::json!(["20/6", 0])
        );
        assert_eq!(
            prompt["21"]["inputs"]["filename_prefix"],
            "sai229-blueprint"
        );
        let report = snapshot.validate_prompt(prompt, None).expect("validate");
        assert!(report.valid, "{:?}", report.diagnostics);
    }

    #[test]
    fn blueprint_compose_rewires_ports_with_stable_ids_and_manifest() {
        let snapshot = pinned_snapshot_text();
        let left =
            import_api_prompt(&api_fragment_graph(), Some(&snapshot), None).expect("left import");
        let right = import_api_prompt(&sampler_fragment_graph(), Some(&snapshot), None)
            .expect("right import");
        let connection = ComfyBlueprintConnection {
            from_fragment: "left".to_string(),
            from_port: "6#0".to_string(),
            to_fragment: "right".to_string(),
            to_node_id: "3".to_string(),
            to_input: "positive".to_string(),
        };
        let composed = compose_blueprints(
            "left",
            &left,
            "right",
            &right,
            std::slice::from_ref(&connection),
            Some(&snapshot),
            None,
        )
        .expect("compose");
        assert_eq!(composed.schema, COMFY_BLUEPRINT_COMPOSITION_SCHEMA);
        // Stable remapped ids for colliding originals (both had "4"/"6").
        assert!(composed.prompt.get("left/4").is_some());
        assert!(composed.prompt.get("right/4").is_some());
        assert!(composed.id_map.iter().any(|entry| entry.fragment == "left"
            && entry.original_id == "6"
            && entry.composed_id == "left/6"));
        assert_eq!(
            composed.prompt["right/3"]["inputs"]["positive"],
            serde_json::json!(["left/6", 0]),
            "connection rewires the target input to the named port"
        );
        assert_eq!(
            composed.prompt["right/6"]["inputs"]["clip"],
            serde_json::json!(["right/4", 1]),
            "internal links follow the remap"
        );
        // Sources retained verbatim with digests.
        assert_eq!(composed.sources.len(), 2);
        assert_eq!(composed.sources[0].source, left.source);
        assert_eq!(composed.sources[0].source_digest, left.source_digest);
        assert_eq!(composed.sources[1].source, right.source);
        assert_eq!(composed.connections, [connection.clone()]);
        let report = snapshot
            .validate_prompt(&composed.prompt, None)
            .expect("composed validates");
        assert!(report.valid, "{:?}", report.diagnostics);
        assert_eq!(report.workflow_digest, composed.workflow_digest);
        // Unknown port and duplicate target refuse.
        let bad_port = ComfyBlueprintConnection {
            from_port: "6.nope".to_string(),
            ..connection.clone()
        };
        let err = compose_blueprints(
            "left",
            &left,
            "right",
            &right,
            std::slice::from_ref(&bad_port),
            Some(&snapshot),
            None,
        )
        .expect_err("unknown port refuses");
        assert_eq!(err.code(), COMFY_BLUEPRINT_PORT_UNKNOWN);
        let err = compose_blueprints(
            "left",
            &left,
            "right",
            &right,
            &[connection.clone(), connection],
            Some(&snapshot),
            None,
        )
        .expect_err("duplicate target refuses");
        assert_eq!(err.code(), COMFY_BLUEPRINT_CONNECTION_INVALID);
    }

    #[test]
    fn blueprint_records_round_trip_through_serde() {
        let snapshot = pinned_snapshot_text();
        let blueprint =
            import_api_prompt(&api_fragment_graph(), Some(&snapshot), None).expect("import");
        let text = serde_json::to_string(&blueprint).expect("serialize");
        let back: ComfyBlueprint = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, blueprint);
        let right = import_api_prompt(&sampler_fragment_graph(), Some(&snapshot), None)
            .expect("right import");
        let composed = compose_blueprints(
            "left",
            &blueprint,
            "right",
            &right,
            &[],
            Some(&snapshot),
            None,
        )
        .expect("compose");
        let text = serde_json::to_string(&composed).expect("serialize composed");
        let back: ComfyComposedBlueprint =
            serde_json::from_str(&text).expect("deserialize composed");
        assert_eq!(back, composed);
        assert_eq!(back.workflow_digest, composed.workflow_digest);
    }
}
