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
    JobError, JobInput, JobIntention, MediaInput, OUTCOME_UNKNOWN, RenderInput,
    job_input_digest,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::Path;

mod catalog;
mod execution;
mod transport;
mod variations;
mod workflow;

pub use catalog::{
    COMFY_CATALOG_DESCRIBE_SCHEMA, COMFY_CATALOG_SEARCH_SCHEMA, ComfyCatalogDescribeReport,
    ComfyCatalogDiagnostic, ComfyCatalogEntry, ComfyCatalogFlags, ComfyCatalogInput,
    ComfyCatalogOptions, ComfyCatalogOutput, ComfyCatalogSearchReport,
    ComfyCatalogSearchRequest, ComfyCatalogSnapshot, DEFAULT_CATALOG_PAGE, MAX_CATALOG_BYTES,
    MAX_CATALOG_DESCRIBE_INPUTS, MAX_CATALOG_DIAGNOSTICS, MAX_CATALOG_NODES, MAX_CATALOG_PAGE,
    MAX_CATALOG_QUERY_BYTES, MAX_CATALOG_REQUIREMENTS, MAX_CATALOG_VALUES, describe_catalog,
    fetch_catalog_snapshot, search_catalog,
};
pub use execution::{
    ComfyEvidence, ComfyOutcome, ComfyOutputEvidence,
    ComfyRenderer, resume_execute, submit_and_execute, submit_intention,
};
pub use transport::{ComfyConfig, ComfyDoctorReport, doctor};
pub use variations::{
    COMFY_COLD_WARM_SCHEMA, COMFY_INPUT_CLASSIFICATION_SCHEMA, COMFY_RUN_OBSERVATION_SCHEMA,
    MAX_VARIATIONS, AffinityContext, ClassifiedInput, ComfyAffinity, ComfyColdWarmComparison,
    ComfyOutputTarget, ComfyRunObservation, ComfyVariation, InputClass,
    InputClassificationReport, ParamOverride, VariationOutcome, VariationSpec, affinity_of,
    affinity_relation, classify_graph_inputs, compare_runs, derive_variation, derive_variations,
    execute_variation, observe_variation_run, select_output_targets,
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
/// Smallest classifier-free guidance scale material
/// validation accepts (SAI-267; published to the SDK
/// through the discovery limits vocabulary).
pub const COMFY_CFG_MIN: f64 = 0.0;
/// Largest classifier-free guidance scale material
/// validation accepts (SAI-267). See [`COMFY_CFG_MIN`].
pub const COMFY_CFG_MAX: f64 = 100.0;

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
        // SAI-267: wording and bound are owned by
        // `ExecutableSeed` in `jobs.rs`; this seam delegates
        // so it can never drift from the canonical message.
        message: crate::jobs::ExecutableSeed::exceeds_message(value),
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
        if !(crate::jobs::MEDIA_MIN_DIMENSION_PX..=crate::jobs::MEDIA_MAX_DIMENSION_PX)
            .contains(&u32::from(self.width))
            || !(crate::jobs::MEDIA_MIN_DIMENSION_PX..=crate::jobs::MEDIA_MAX_DIMENSION_PX)
                .contains(&u32::from(self.height))
        {
            return Err(bad(&format!(
                "width and height must be within {}..={} pixels",
                crate::jobs::MEDIA_MIN_DIMENSION_PX,
                crate::jobs::MEDIA_MAX_DIMENSION_PX
            )));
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
        if !self.cfg.is_finite() || !(COMFY_CFG_MIN..=COMFY_CFG_MAX).contains(&self.cfg) {
            return Err(bad(format!(
                "cfg must be a finite value within {COMFY_CFG_MIN}..={COMFY_CFG_MAX}"
            )));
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

#[cfg(test)]
mod tests {
    use super::*;
    use super::execution::{HistoryVerdict, parse_history};
    use super::transport::try_parse;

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
