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
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod catalog;
mod workflow;

use catalog::node_output_types;

pub use catalog::{
    COMFY_CATALOG_DESCRIBE_SCHEMA, COMFY_CATALOG_SEARCH_SCHEMA, ComfyCatalogDescribeReport,
    ComfyCatalogDiagnostic, ComfyCatalogEntry, ComfyCatalogFlags, ComfyCatalogInput,
    ComfyCatalogOptions, ComfyCatalogOutput, ComfyCatalogSearchReport,
    ComfyCatalogSearchRequest, ComfyCatalogSnapshot, DEFAULT_CATALOG_PAGE, MAX_CATALOG_BYTES,
    MAX_CATALOG_DESCRIBE_INPUTS, MAX_CATALOG_DIAGNOSTICS, MAX_CATALOG_NODES, MAX_CATALOG_PAGE,
    MAX_CATALOG_QUERY_BYTES, MAX_CATALOG_REQUIREMENTS, MAX_CATALOG_VALUES, describe_catalog,
    fetch_catalog_snapshot, search_catalog,
};
pub use workflow::{
    BLUEPRINT_SOURCE_API, BLUEPRINT_SOURCE_VISUAL, COMFY_BLUEPRINT_COMPOSITION_SCHEMA,
    COMFY_BLUEPRINT_CONNECTION_INVALID, COMFY_BLUEPRINT_DANGLING, COMFY_BLUEPRINT_FRONTEND_FIELD,
    COMFY_BLUEPRINT_FRONTEND_UNSUPPORTED, COMFY_BLUEPRINT_INVALID_SOURCE,
    COMFY_BLUEPRINT_PORT_UNKNOWN, COMFY_BLUEPRINT_SCHEMA, COMFY_BLUEPRINT_UNKNOWN_FIELD,
    COMFY_BLUEPRINT_WIDGET_MISMATCH, COMFY_GRAPH_REQUIREMENTS_SCHEMA,
    COMFY_PROMPT_VALIDATION_SCHEMA, ComfyBlueprint, ComfyBlueprintConnection,
    ComfyBlueprintDiagnostic, ComfyBlueprintError, ComfyBlueprintIdMap, ComfyBlueprintPort,
    ComfyComposedBlueprint, ComfyComposedSource, ComfyGraphModelRequirement,
    ComfyGraphNodeRequirement, ComfyGraphRequirements, ComfyPromptDiagnostic,
    ComfyPromptValidationReport, MAX_BLUEPRINT_DIAGNOSTICS, MAX_BLUEPRINT_SUBGRAPH_DEPTH,
    MAX_PROMPT_DIAGNOSTICS, MAX_PROMPT_UNRESOLVED, compose_blueprints, import_api_prompt,
    import_api_prompt_catalog, import_visual_workflow, import_visual_workflow_catalog,
    validate_prompt_catalog,
};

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
