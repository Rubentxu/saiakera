//! Media provenance recovery: evidence is not approval
//! (SAI-239, key M10 of Media 2026-12-23 v2).
//!
//! [`inspect_artifact`] reads one artifact file and the
//! independent receipts a caller supplies beside it, and
//! publishes one typed [`ProvenanceReport`] in which every
//! field carries its own attribution:
//!
//! - `measured`: recomputed during this inspection over
//!   the bytes on disk — the artifact Blake3 digest, its
//!   size, its PNG dimensions, whether a receipt digest
//!   agrees with the measured digest, and the digest
//!   recomputed over the recovered embedded prompt graph.
//! - `declared`: taken verbatim from a supplied artifact
//!   or receipt — the embedded PNG prompt/workflow text
//!   the artifact itself declares, the generation
//!   receipt's requested workflow, versions, seed and
//!   reported measurements (SAI-225 [`crate::media_comfy::ComfyEvidence`]
//!   shape, the jobs publication receipt/handle shape and
//!   the SAI-238 candidate receipt shape are all read),
//!   and the runtime lock / provisioning receipt fields.
//!   A receipt-only model digest is `declared`: stated by
//!   the receipt, never a fresh measurement (SAI-246).
//! - `observed_historical` (SAI-246): observed earlier by
//!   the runtime-lock capture or the provisioning receipt
//!   and published here WITHOUT recomputation. A lock or
//!   provisioned-checkpoint model digest observed when
//!   that evidence was captured is historical observation,
//!   not a measurement of the installed bytes at
//!   inspection time; its `source` names the capturing
//!   evidence (`runtime_lock:models`,
//!   `provision_receipt:checkpoints`), and disagreement or
//!   absence against the other evidence stays visible in
//!   the source instead of a mute digest. The same holds
//!   for lock environment fields the capture observed
//!   (platform / python / torch with status `observed`,
//!   SAI-254): captured earlier, never re-observed here.
//! - `unknown`: absent or not verifiable in this
//!   inspection. An unknown model hash is reported
//!   `unknown`, never invented (AC3/AC5).
//!
//! **Current model measurement (SAI-246).** When the
//! caller supplies `installed_model_path`, the model
//! digest is recomputed in this inspection by streaming
//! that file (the same bounded-memory hashing the lock
//! capture uses) and published `measured` with source
//! `installed_model_bytes`, `...:matches_<historical>`
//! when it agrees with the lock/provision observation, or
//! `...:changed_since_<historical>:<historical digest>`
//! when the installed bytes moved. A supplied path that
//! is absent or unreadable is visible
//! (`...:installed_model_bytes:absent`), never silently
//! replaced by a declared digest. Without a supplied
//! path no fresh model measurement is invented: the
//! historical observation, if any, stays labelled
//! historical.
//!
//! **Embedded metadata recovery (AC2).** PNG text chunks
//! (`tEXt`, `zTXt`, `iTXt`) are recovered when present —
//! ComfyUI embeds its API `prompt` graph (and usually a
//! visual `workflow`) this way — and the KSampler /
//! checkpoint / text-encode facts they declare are
//! extracted. When the metadata was stripped, the
//! embedded section is explicitly `unknown` while the
//! independent generation receipt still recovers its own
//! requested facts; neither source overwrites the other,
//! and a value present in both keeps both provenances
//! visible (receipt-declared seed/steps resolve the
//! generation fields; the embedded graph stays published
//! in full).
//!
//! **No bitwise-determinism claim (AC2).** The identity
//! published here is the digest of the inspected bytes.
//! Nothing claims a regeneration would reproduce them:
//! `bitwise_deterministic_claim` is always `false`.
//!
//! **Evidence never approves (AC4).** The visual
//! evaluation is a reported status
//! (`not_evaluated` / `incomplete` / `evaluated`) carried
//! separately from any approval, and
//! `cinematic_approval` is always `false`: this module
//! cannot approve an artifact cinematographically. The
//! only approval path remains the Director promotion in
//! [`crate::rehearsal_exchange::promote_candidate`],
//! untouched here.
//!
//! **Linkage (AC5).** The generation receipt is linked
//! to the observed SAI-230 runtime lock
//! ([`crate::media_deps::ComfyRuntimeLock`]) and the
//! SAI-232 provisioning receipt
//! ([`crate::media_install::ComfyInstallReceipt`]) when
//! supplied: lock digest, native-lock digest, model
//! digests from the lock (or the provisioned checkpoints)
//! and the provisioned instance/versions are published
//! with their own attribution, and a receipt-declared
//! `runtime_lock_digest` is compared against the lock
//! presented.
//!
//! **Surfaces (AC4).** The typed report is the public
//! library API; the CLI mirror is `provenance ARTIFACT`
//! next to `conditioning` (SAI-238), with `--summary`
//! publishing the bounded projection. SAI-247 registers
//! that same bounded summary
//! ([`ProvenanceSurfaceSummary`]) on the granted agent
//! surfaces — MCP (`media_provenance` discovery door over
//! the host-fixed `--provenance` artifact), Code Mode
//! (`media_provenance` broker function over the media
//! binding) and the TypeScript SDK — through
//! [`inspect_granted_artifact`], which accepts only the
//! fixed artifact's digest reference, never a client path.
//! The full report (embedded graphs included) stays on
//! the library/CLI surfaces; granted surfaces publish the
//! budgeted summary only and approve nothing.
//!
//! **Multiple candidates per session (SAI-255).** A host
//! may fix up to [`MAX_GRANTED_CANDIDATES`] candidates for
//! one session (MCP repeats `--provenance`; a Code Mode
//! binding registers each with
//! `with_provenance_candidate`). Every candidate is pinned
//! by the Blake3 digest computed when the host fixed it,
//! and discovery publishes those digests as the references
//! a granted call may present — the same digest-reference
//! vocabulary SAI-247 already used for one artifact, now
//! emitted per candidate.
//!
//! **Mid-session store references (SAI-255 review).** The
//! host that owns the stores (the MCP process, a Code
//! Mode binding) may also grant resolution by the
//! references those stores already emitted, so an
//! artifact produced *during* the session — a job the
//! jobs endpoint just ran, a candidate just stored — is
//! inspectable without restarting or reconfiguring the
//! surface: `job:<job_id>:<digest>` resolves through the
//! job store under the session's job grant (status view,
//! then the handle's own project/expiry/digest
//! re-verification in
//! [`crate::jobs::JobStore::open_artifact`], the digest
//! in the reference checked against the digest pinned in
//! the handle before any inspection), and
//! `candidate:<candidate_id>` resolves the sealed
//! rehearsal record and its referenced bytes inside a
//! host-fixed store directory. Facts the job publication
//! does not carry (prompt, versions, duration) publish
//! `unknown` per field through the usual receipt shaping
//! — absence of a fact is attribution, never a refusal
//! of the reference. A reference naming another
//! project/session's store content, an unknown id or a
//! path-like value is foreign; moved bytes, an expired
//! or superseded handle, a tampered candidate record or
//! a digest disagreement is stale; a deleted artifact or
//! a store the session never fixed is unavailable. No
//! client-named path is ever read and no second artifact
//! store is created; the single-artifact
//! [`inspect_granted_artifact`] path is preserved verbatim
//! for compatibility, and the fixed candidate set above
//! remains available beside the store references.
//! [`inspect_granted_reference`] is the one dispatch the
//! granted surfaces call.

use crate::media_comfy::{blake3_hex, canonical_json};
use crate::media_deps::ComfyRuntimeLock;
use crate::media_install::ComfyInstallReceipt;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Schema of the provenance report.
pub const PROVENANCE_SCHEMA: &str = "saiakera.media-provenance.v1";
/// Attribution of a field taken verbatim from the
/// artifact or a supplied receipt: stated, not verified
/// against an independent source in this inspection.
pub const STATUS_DECLARED: &str = "declared";
/// Attribution of a field recomputed or verified during
/// this inspection over the inspected bytes (artifact
/// digest/size/dimensions, receipt-digest agreement, a
/// model digest recomputed over caller-supplied installed
/// model bytes). Lock/provision model digests are NOT
/// `measured` (SAI-246), and neither are lock environment
/// values observed at capture (SAI-254): they were
/// computed or observed when that evidence was captured,
/// not in this inspection.
pub const STATUS_MEASURED: &str = "measured";
/// Attribution of a field observed earlier by a supplied
/// runtime lock or provisioning receipt and republished
/// here without recomputation (SAI-246). The value is a
/// historical observation with its capturing source named;
/// it is never presented as a fresh measurement of the
/// installed bytes at inspection time. Lock environment
/// fields observed at capture carry this status too
/// (SAI-254).
pub const STATUS_OBSERVED_HISTORICAL: &str = "observed_historical";
/// Attribution of a field that is absent or not
/// verifiable in this inspection. Never invented.
pub const STATUS_UNKNOWN: &str = "unknown";
/// Cap on one inspected artifact, in bytes.
pub const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
/// Cap on one decompressed PNG text value, in bytes.
pub const MAX_TEXT_VALUE_BYTES: usize = 4 * 1024 * 1024;
/// Scope of every report: what the evidence does and
/// does not establish.
pub const PROVENANCE_SCOPE: &str = "Provenance evidence only: measured fields were recomputed over the inspected bytes, \
declared fields are taken verbatim from the artifact or the supplied receipts, \
observed_historical fields were observed when the runtime lock or provisioning receipt \
was captured and were NOT recomputed in this inspection \
(only a caller-supplied installed model file is measured fresh, with its source naming \
any match or change against the historical observation), and unknown fields were absent \
or not verifiable. This report makes no bitwise-determinism claim \
(identity is the digest of the inspected bytes) and never approves an artifact \
cinematographically; approval remains the Director promotion of SAI-238 alone";
/// The artifact cannot be read (missing, a directory or
/// over the size cap).
pub const PROV_ARTIFACT_UNREADABLE: &str = "provenance_artifact_unreadable";
/// The generation receipt sidecar is not JSON, not an
/// object, or names fields outside its known shapes.
/// Refused before inspection so a malformed receipt is
/// never silently half-read.
pub const PROV_RECEIPT_INVALID: &str = "provenance_receipt_invalid";
/// The runtime lock file does not parse as the SAI-230
/// aggregate lock or its schema differs.
pub const PROV_LOCK_INVALID: &str = "provenance_lock_invalid";
/// The provisioning receipt file does not parse as the
/// SAI-232 install receipt or its schema differs.
pub const PROV_PROVISION_INVALID: &str = "provenance_provision_invalid";
/// The visual-evaluation status word is not one of
/// `not_evaluated` / `incomplete` / `evaluated`.
pub const PROV_VISUAL_INVALID: &str = "provenance_visual_invalid";
/// A sealed report does not re-verify (digest mismatch,
/// an approval or bitwise claim flipped true, or an
/// attribution/status inconsistency).
pub const PROV_REPORT_INVALID: &str = "provenance_report_invalid";
/// The supplied reference is not the host-fixed artifact
/// digest (SAI-247): a foreign, malformed or path-like
/// reference was never granted on this surface. Refusing
/// it mutates nothing and reads no client-named path.
pub const PROV_FOREIGN_REFERENCE: &str = "provenance_foreign_reference";
/// The reference matched the host-fixed digest, but the
/// inspected bytes moved since it was fixed, or a
/// caller-declared `expected_digest` disagrees with the
/// freshly measured digest (SAI-247). Refusing it mutates
/// nothing; the stale bytes are never published as current.
pub const PROV_STALE_REFERENCE: &str = "provenance_stale_reference";
/// No provenance artifact is fixed for this session, or
/// the fixed artifact is no longer available to read
/// (SAI-247). Nothing is inspected and nothing mutates.
pub const PROV_UNAVAILABLE: &str = "provenance_unavailable";
/// Schema of the bounded surface summary (SAI-247): the
/// compact attributed projection the granted MCP, Code
/// Mode, SDK and CLI `--summary` surfaces publish. It
/// never carries host paths or embedded workflow graphs.
pub const PROVENANCE_SURFACE_SCHEMA: &str = "saiakera.media-provenance-summary.v1";
/// Maximum compact bytes of one bounded surface summary
/// (SAI-247): the same order as the neighbor recipe caps,
/// so a granted inspection answer is budgeted before it
/// travels, never the whole report unbounded.
pub const PROVENANCE_SURFACE_MAX_BYTES: usize = 8192;
/// Character cap of one free-text field (prompt texts,
/// origin references) inside the bounded summary
/// (SAI-247); truncation is always named in
/// `truncated_fields`, never silent.
pub const PROVENANCE_SURFACE_TEXT_CHARS: usize = 256;
/// Entry cap of one list field (keywords, origin
/// references) inside the bounded summary (SAI-247).
pub const PROVENANCE_SURFACE_LIST_MAX: usize = 8;
/// Maximum provenance candidates one granted session may
/// fix (SAI-255): a host fixes each candidate and its
/// pinned digest at session start; beyond this cap the
/// host must split sessions instead of widening the grant.
/// The cap bounds discovery output (one 64-hex digest per
/// candidate) before it travels.
pub const MAX_GRANTED_CANDIDATES: usize = 8;

/// Provenance refusal, with the stable code the client reads.
#[derive(Debug, Clone)]
pub struct ProvenanceError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, when one applies.
    pub path: Option<String>,
}
impl ProvenanceError {
    fn new(code: &'static str, message: impl Into<String>, path: Option<&str>) -> Self {
        Self {
            code,
            message: message.into(),
            path: path.map(str::to_string),
        }
    }
}
impl fmt::Display for ProvenanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ProvenanceError {}
impl Serialize for ProvenanceError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}

/// Result of a provenance operation.
pub type ProvenanceResult<T> = Result<T, ProvenanceError>;

/// One attributed field: its value when known, the
/// [`STATUS_DECLARED`] / [`STATUS_MEASURED`] /
/// [`STATUS_OBSERVED_HISTORICAL`] /
/// [`STATUS_UNKNOWN`] attribution, and the source that
/// produced it (`inspected_artifact_bytes`,
/// `embedded_png:prompt`, `generation_receipt`,
/// `runtime_lock:models`, `provision_receipt:checkpoints`,
/// `installed_model_bytes`, `caller_override`,
/// `not_provided`, ...). An `unknown` field always
/// carries `value: null` and the reason in `source`; a
/// known field always carries a value. The serialized
/// field set (`status`/`value`/`source`) is unchanged by
/// SAI-246: `observed_historical` extends the status
/// vocabulary additively, so legacy consumers reading
/// `value`/`source` keep working unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Attributed<T> {
    /// `declared`, `measured`, `observed_historical` or
    /// `unknown`.
    pub status: String,
    /// The field value; `null` exactly when `unknown`.
    pub value: Option<T>,
    /// Where the value came from, or why it is unknown.
    pub source: String,
}
impl<T> Attributed<T> {
    /// A field taken verbatim from the artifact or a
    /// supplied receipt.
    pub fn declared(value: T, source: impl Into<String>) -> Self {
        Self {
            status: STATUS_DECLARED.to_string(),
            value: Some(value),
            source: source.into(),
        }
    }
    /// A field recomputed or verified in this inspection.
    pub fn measured(value: T, source: impl Into<String>) -> Self {
        Self {
            status: STATUS_MEASURED.to_string(),
            value: Some(value),
            source: source.into(),
        }
    }
    /// A field observed earlier by a supplied lock or
    /// provisioning receipt and republished here without
    /// recomputation (SAI-246; lock environment fields
    /// since SAI-254). Never presented as a fresh
    /// measurement of the installed bytes or environment.
    pub fn observed_historical(value: T, source: impl Into<String>) -> Self {
        Self {
            status: STATUS_OBSERVED_HISTORICAL.to_string(),
            value: Some(value),
            source: source.into(),
        }
    }
    /// A field absent or not verifiable; `source` says why.
    pub fn unknown(source: impl Into<String>) -> Self {
        Self {
            status: STATUS_UNKNOWN.to_string(),
            value: None,
            source: source.into(),
        }
    }
    /// Whether the field resolved to a value.
    pub fn is_known(&self) -> bool {
        self.value.is_some()
    }
    /// The value, when known.
    pub fn as_ref(&self) -> Option<&T> {
        self.value.as_ref()
    }
}

/// The caller's visual-evaluation statement about the
/// artifact. Reported verbatim as a status; it is never
/// an approval (AC4) and defaults to `not_evaluated`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VisualEvaluationInput {
    /// Status word: `not_evaluated`, `incomplete` or
    /// `evaluated` (see [`VisualEvaluationInput::parse_status`]).
    pub status: String,
    /// Free-text detail (what was or was not looked at).
    pub detail: Option<String>,
    /// Who evaluated, when a person or tool did.
    pub evaluator: Option<String>,
}
impl VisualEvaluationInput {
    /// Parses a status word, refusing anything outside
    /// the closed vocabulary ([`PROV_VISUAL_INVALID`]).
    pub fn parse_status(word: &str) -> ProvenanceResult<String> {
        match word {
            "not_evaluated" | "incomplete" | "evaluated" => Ok(word.to_string()),
            other => Err(ProvenanceError::new(
                PROV_VISUAL_INVALID,
                format!(
                    "visual evaluation status `{other}` is not not_evaluated, incomplete or evaluated"
                ),
                Some("visual.status"),
            )),
        }
    }
    /// The resolved status word (empty input reads as
    /// `not_evaluated`, the honest default).
    pub fn resolved_status(&self) -> String {
        if self.status.trim().is_empty() {
            "not_evaluated".to_string()
        } else {
            self.status.clone()
        }
    }
}

/// The visual evaluation as published in the report:
/// a status carried separately from approval. An
/// `incomplete` (or absent) evaluation still publishes
/// full provenance evidence; it approves nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualEvaluation {
    /// `not_evaluated`, `incomplete` or `evaluated`.
    pub status: String,
    /// Detail supplied by the caller, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Evaluator supplied by the caller, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluator: Option<String>,
}

/// The independent generation receipt beside the
/// artifact: requested workflow/versions/seed, origin
/// references, reported output digest and reported
/// measurements. Parsed flexibly from the known receipt
/// shapes this codebase already writes:
///
/// - SAI-225 `ComfyEvidence` (server version, prompt/client
///   ids, workflow digest, duration, image digest/bytes,
///   poll counts, cached nodes);
/// - the jobs publication receipt + artifact handle
///   (`job_id`, `base_id`, `blake3_hex`, `size_bytes`,
///   `provider_binding`, `generation`);
/// - the SAI-238 candidate receipt (`requested` /
///   `effective` facts, `artifact_digest`);
/// - this module's own flat sidecar spelling (the same
///   keys at top level).
///
/// Nested objects under `receipt`, `evidence`, `artifact`,
/// `handle`, `generation` or `candidate` are merged
/// (top level wins). Every field is optional: what the
/// receipt does not carry stays `unknown` downstream,
/// never invented.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GenerationReceipt {
    /// Job/record id (`job-…`), when carried.
    pub job_id: Option<String>,
    /// Deterministic base id of the intention.
    pub base_id: Option<String>,
    /// Backend that produced the artifact, in words.
    pub backend: Option<String>,
    /// Project the artifact belongs to.
    pub project_id: Option<String>,
    /// Declared workflow digest (template identity).
    pub workflow_digest: Option<String>,
    /// Requested workflow graph, when the receipt carries one.
    pub requested_workflow: Option<Value>,
    /// Server prompt id this image came from.
    pub prompt_id: Option<String>,
    /// Deterministic client id presented at submission.
    pub client_id: Option<String>,
    /// Adopted server origin, when carried.
    pub endpoint: Option<String>,
    /// ComfyUI server version observed at generation.
    pub server_version: Option<String>,
    /// Checkpoint/model filename the workflow loaded.
    pub model: Option<String>,
    /// Model digest the receipt itself declares.
    pub model_digest: Option<String>,
    /// KSampler seed, verbatim JSON (exact integers kept).
    pub seed: Option<Value>,
    /// Sampling steps.
    pub steps: Option<Value>,
    /// Classifier-free guidance scale.
    pub cfg: Option<Value>,
    /// Sampler name.
    pub sampler_name: Option<String>,
    /// Scheduler name.
    pub scheduler: Option<String>,
    /// Requested/rendered width in pixels.
    pub width: Option<Value>,
    /// Requested/rendered height in pixels.
    pub height: Option<Value>,
    /// Positive prompt text.
    pub prompt_text: Option<String>,
    /// Negative prompt text.
    pub negative_text: Option<String>,
    /// Render wall time in milliseconds, as reported.
    pub duration_ms: Option<u64>,
    /// History polls issued, as reported.
    pub poll_count: Option<u64>,
    /// Polls that found the prompt pending, as reported.
    pub pending_polls: Option<u64>,
    /// Whether an earlier submission was adopted.
    pub adopted_existing: Option<bool>,
    /// Node ids the server reported as cached.
    pub server_reported_cached_nodes: Vec<String>,
    /// Artifact digest the receipt claims (Blake3 hex).
    pub artifact_digest: Option<String>,
    /// Artifact size in bytes the receipt claims.
    pub size_bytes: Option<u64>,
    /// Runtime lock digest the generation was bound to.
    pub runtime_lock_digest: Option<String>,
    /// Source revision (SAI-238 candidate linkage).
    pub source_revision: Option<String>,
    /// Conditioning pack digest (SAI-238 linkage).
    pub pack_digest: Option<String>,
    /// Candidate identifier (SAI-238 linkage).
    pub candidate_id: Option<String>,
    /// Candidate digest (SAI-238 linkage).
    pub candidate_digest: Option<String>,
    /// Shot of a conditioned candidate frame.
    pub shot: Option<String>,
}

fn receipt_err(message: impl Into<String>, path: &str) -> ProvenanceError {
    ProvenanceError::new(PROV_RECEIPT_INVALID, message, Some(path))
}

/// Merges the known nested receipt objects into one flat
/// map (top level wins), for [`parse_generation_receipt`].
fn merged_receipt_object(root: &Value) -> ProvenanceResult<serde_json::Map<String, Value>> {
    let Some(top) = root.as_object() else {
        return Err(receipt_err("generation receipt must be a JSON object", "$"));
    };
    let mut merged: serde_json::Map<String, Value> = serde_json::Map::new();
    for key in [
        "receipt",
        "evidence",
        "artifact",
        "handle",
        "generation",
        "candidate",
    ] {
        if let Some(nested) = top.get(key).and_then(Value::as_object) {
            for (k, v) in nested {
                merged.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
    if let Some(requested) = top.get("requested").and_then(Value::as_object) {
        for (k, v) in requested {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    if let Some(effective) = top.get("effective").and_then(Value::as_object) {
        for (k, v) in effective {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    for (k, v) in top {
        merged.insert(k.clone(), v.clone());
    }
    Ok(merged)
}

fn pick_str(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| map.get(*k).and_then(Value::as_str))
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

fn pick_val(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<Value> {
    keys.iter().find_map(|k| map.get(*k).cloned())
}

fn pick_u64(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| {
        map.get(*k).and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        })
    })
}

/// Parses one independent generation receipt from its
/// JSON bytes (see [`GenerationReceipt`] for the shapes
/// read). Unknown top-level keys are tolerated — receipts
/// in the wild carry their own fields beside the ones
/// read here — but a non-object document refuses.
pub fn parse_generation_receipt(bytes: &[u8]) -> ProvenanceResult<GenerationReceipt> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|e| receipt_err(format!("generation receipt is not JSON: {e}"), "$"))?;
    let map = merged_receipt_object(&root)?;
    let nested_str = |obj_key: &str, inner_key: &str| -> Option<String> {
        map.get(obj_key)
            .and_then(Value::as_object)
            .and_then(|o| o.get(inner_key))
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty())
    };
    let cached_nodes = map
        .get("server_reported_cached_nodes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(GenerationReceipt {
        job_id: pick_str(&map, &["job_id", "jobId"]),
        base_id: pick_str(&map, &["base_id"]),
        backend: pick_str(&map, &["backend"]),
        project_id: pick_str(&map, &["project_id"]),
        workflow_digest: pick_str(&map, &["workflow_digest", "workflowDigest"]),
        requested_workflow: pick_val(&map, &["requested_workflow", "workflow_requested"]),
        prompt_id: pick_str(&map, &["prompt_id"]),
        client_id: pick_str(&map, &["client_id"]),
        endpoint: pick_str(&map, &["endpoint"]),
        server_version: pick_str(&map, &["server_version", "comfyui_version"]),
        model: pick_str(&map, &["model", "model_name", "ckpt_name", "checkpoint"])
            .or_else(|| nested_str("requested", "model")),
        model_digest: pick_str(
            &map,
            &["model_digest", "model_blake3", "model_digest_blake3"],
        ),
        seed: pick_val(&map, &["seed"]),
        steps: pick_val(&map, &["steps"]),
        cfg: pick_val(&map, &["cfg"]),
        sampler_name: pick_str(&map, &["sampler_name", "sampler"]),
        scheduler: pick_str(&map, &["scheduler"]),
        width: pick_val(&map, &["width"])
            .or_else(|| nested_str("requested", "width").map(Value::String)),
        height: pick_val(&map, &["height"]),
        prompt_text: pick_str(&map, &["prompt_text", "prompt", "positive_prompt"]),
        negative_text: pick_str(&map, &["negative_text", "negative_prompt", "negative"]),
        duration_ms: pick_u64(&map, &["duration_ms"]),
        poll_count: pick_u64(&map, &["poll_count", "polls"]),
        pending_polls: pick_u64(&map, &["pending_polls"]),
        adopted_existing: map.get("adopted_existing").and_then(Value::as_bool),
        server_reported_cached_nodes: cached_nodes,
        artifact_digest: pick_str(
            &map,
            &[
                "artifact_digest",
                "blake3_hex",
                "image_blake3",
                "artifact_blake3",
                "digest",
            ],
        ),
        size_bytes: pick_u64(&map, &["size_bytes", "image_bytes"]),
        runtime_lock_digest: pick_str(
            &map,
            &["runtime_lock_digest", "runtimeLockDigest", "lock_digest"],
        ),
        source_revision: pick_str(&map, &["source_revision"])
            .or_else(|| nested_str("requested", "source_revision")),
        pack_digest: pick_str(&map, &["pack_digest"])
            .or_else(|| nested_str("requested", "pack_digest")),
        candidate_id: pick_str(&map, &["candidate_id"]),
        candidate_digest: pick_str(&map, &["candidate_digest"]),
        shot: pick_str(&map, &["shot"]),
    })
}

/// Loads and parses a generation receipt sidecar file.
pub fn load_generation_receipt(path: &Path) -> ProvenanceResult<GenerationReceipt> {
    let bytes = fs::read(path).map_err(|e| {
        receipt_err(
            format!("cannot read generation receipt {}: {e}", path.display()),
            "receipt",
        )
    })?;
    parse_generation_receipt(&bytes)
}

/// Loads a SAI-230 aggregate runtime lock file. The lock
/// must parse as [`ComfyRuntimeLock`] with its own schema;
/// its fields stay lock-declared/observed downstream.
pub fn load_runtime_lock(path: &Path) -> ProvenanceResult<ComfyRuntimeLock> {
    let bytes = fs::read(path).map_err(|e| {
        ProvenanceError::new(
            PROV_LOCK_INVALID,
            format!("cannot read runtime lock {}: {e}", path.display()),
            Some("runtime_lock"),
        )
    })?;
    let lock: ComfyRuntimeLock = serde_json::from_slice(&bytes).map_err(|e| {
        ProvenanceError::new(
            PROV_LOCK_INVALID,
            format!("runtime lock is not the SAI-230 aggregate lock: {e}"),
            Some("runtime_lock"),
        )
    })?;
    if lock.schema != crate::media_deps::COMFY_RUNTIME_LOCK_SCHEMA {
        return Err(ProvenanceError::new(
            PROV_LOCK_INVALID,
            format!(
                "runtime lock schema `{}` is not the aggregate lock schema",
                lock.schema
            ),
            Some("runtime_lock.schema"),
        ));
    }
    Ok(lock)
}

/// Loads a SAI-232 provisioning receipt file. The receipt
/// must parse as [`ComfyInstallReceipt`] with its schema.
pub fn load_provision_receipt(path: &Path) -> ProvenanceResult<ComfyInstallReceipt> {
    let bytes = fs::read(path).map_err(|e| {
        ProvenanceError::new(
            PROV_PROVISION_INVALID,
            format!("cannot read provisioning receipt {}: {e}", path.display()),
            Some("provision_receipt"),
        )
    })?;
    let receipt: ComfyInstallReceipt = serde_json::from_slice(&bytes).map_err(|e| {
        ProvenanceError::new(
            PROV_PROVISION_INVALID,
            format!("provisioning receipt is not the SAI-232 install receipt: {e}"),
            Some("provision_receipt"),
        )
    })?;
    if receipt.schema != crate::media_install::COMFY_INSTALL_RECEIPT_SCHEMA {
        return Err(ProvenanceError::new(
            PROV_PROVISION_INVALID,
            format!(
                "provisioning receipt schema `{}` is not the install receipt schema",
                receipt.schema
            ),
            Some("provision_receipt.schema"),
        ));
    }
    Ok(receipt)
}

/// Everything an inspection needs beside the artifact
/// bytes: the independent generation receipt, the
/// observed runtime lock, the provisioning receipt, an
/// optional caller-declared model digest override, and
/// the caller's visual-evaluation statement.
#[derive(Clone, Debug, Default)]
pub struct InspectionInputs {
    /// Independent generation receipt, when supplied.
    pub receipt: Option<GenerationReceipt>,
    /// Observed SAI-230 runtime lock, when supplied.
    pub runtime_lock: Option<ComfyRuntimeLock>,
    /// SAI-232 provisioning receipt, when supplied.
    pub provision_receipt: Option<ComfyInstallReceipt>,
    /// Caller-declared model digest (Blake3 hex), or the
    /// literal `unknown`. Declared attribution only; it
    /// never overrides an observed lock digest.
    pub model_digest_override: Option<String>,
    /// Installed model file whose Blake3 the inspection
    /// recomputes by streaming (SAI-246), when the caller
    /// supplies one: the fresh digest publishes `measured`
    /// and names any match/change against the historical
    /// lock/provision observation. Hashed only when the
    /// generation model name is known; a supplied path
    /// that is absent or unreadable is reported visibly
    /// and is never replaced by a declared digest. `None`
    /// (the default) invents no fresh measurement.
    pub installed_model_path: Option<PathBuf>,
    /// Visual-evaluation statement (status separate from
    /// approval; defaults to `not_evaluated`).
    pub visual: VisualEvaluationInput,
}

/// One recovered PNG text entry: its keyword and decoded
/// text value. Recovery is reported, never trusted
/// blindly — the text is the artifact's own declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngTextEntry {
    /// Text keyword (`prompt`, `workflow`, ...).
    pub keyword: String,
    /// Decoded text value.
    pub value: String,
    /// Chunk kind it was recovered from (`tEXt`/`zTXt`/`iTXt`).
    pub kind: String,
}

/// What the PNG parser recovered from one artifact:
/// IHDR dimensions (measured) and every text entry whose
/// CRC checks out and whose value decodes within bounds.
/// A truncated or corrupt tail stops recovery at the last
/// sound chunk; entries already recovered stay recovered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PngRecovery {
    /// `true` when the PNG signature matched.
    pub is_png: bool,
    /// IHDR width in pixels, when an IHDR was read.
    pub width: Option<u32>,
    /// IHDR height in pixels, when an IHDR was read.
    pub height: Option<u32>,
    /// Recovered text entries, in file order.
    pub texts: Vec<PngTextEntry>,
}

fn crc32_ieee(bytes: &[u8], mut crc: u32) -> u32 {
    crc = !crc;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Bounded DEFLATE/zlib decoder for `zTXt`/`iTXt`
/// payloads (RFC 1950/1951): stored, fixed-Huffman and
/// dynamic-Huffman blocks, output capped at
/// `max_output`. Returns `None` on any malformed input;
/// the caller reports that text entry as unrecovered,
/// never as silently empty.
fn inflate_zlib(data: &[u8], max_output: usize) -> Option<Vec<u8>> {
    if data.len() < 2 || data[0] & 0x0F != 8 {
        return None;
    }
    let header = u32::from(data[0]) * 256 + u32::from(data[1]);
    if header % 31 != 0 || data[1] & 0x20 != 0 {
        return None;
    }
    let mut reader = BitReader::new(&data[2..]);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let bfinal = reader.bits(1)?;
        let btype = reader.bits(2)?;
        match btype {
            0 => {
                reader.align_byte();
                let len = reader.len16()?;
                let nlen = reader.len16()?;
                if len != !nlen {
                    return None;
                }
                for _ in 0..len {
                    let byte = reader.byte()?;
                    out.push(byte);
                    if out.len() > max_output {
                        return None;
                    }
                }
            }
            1 | 2 => {
                let (lit, dist) = if btype == 1 {
                    fixed_tables()
                } else {
                    dynamic_tables(&mut reader)?
                };
                loop {
                    let sym = decode(&lit, &mut reader)?;
                    if sym < 256 {
                        out.push(u8::try_from(sym).ok()?);
                        if out.len() > max_output {
                            return None;
                        }
                    } else if sym == 256 {
                        break;
                    } else {
                        let idx = usize::try_from(sym - 257).ok()?;
                        if idx >= LENGTH_BASE.len() {
                            return None;
                        }
                        let length = LENGTH_BASE[idx] + reader.bits(LENGTH_EXTRA[idx])?;
                        let dsym = decode(&dist, &mut reader)?;
                        if dsym as usize >= DISTANCE_BASE.len() {
                            return None;
                        }
                        let distance = DISTANCE_BASE[dsym as usize]
                            + reader.bits(DISTANCE_EXTRA[dsym as usize])?;
                        if distance == 0 || distance as usize > out.len() {
                            return None;
                        }
                        let start = out.len() - distance as usize;
                        for i in 0..length as usize {
                            let byte = out[start + i];
                            out.push(byte);
                            if out.len() > max_output {
                                return None;
                            }
                        }
                    }
                }
            }
            _ => return None,
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
}
impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit: 0,
        }
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut value = 0u32;
        for i in 0..n {
            let byte = *self.data.get(self.pos)?;
            value |= u32::from((byte >> self.bit) & 1) << i;
            self.bit += 1;
            if self.bit == 8 {
                self.bit = 0;
                self.pos += 1;
            }
        }
        Some(value)
    }
    fn align_byte(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.pos += 1;
        }
    }
    fn byte(&mut self) -> Option<u8> {
        let value = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(value)
    }
    fn len16(&mut self) -> Option<u16> {
        let lo = u32::from(self.byte()?);
        let hi = u32::from(self.byte()?);
        u16::try_from(lo | hi << 8).ok()
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}
fn build_huffman(lengths: &[u8]) -> Option<Huffman> {
    let mut counts = [0u16; 16];
    for &len in lengths {
        if len > 15 {
            return None;
        }
        counts[len as usize] += 1;
    }
    counts[0] = 0;
    let mut offs = [0u16; 16];
    for i in 1..16 {
        offs[i] = offs[i - 1] + counts[i - 1];
    }
    let total = usize::from(offs[15] + counts[15]);
    let mut symbols = vec![0u16; total];
    for (sym, &len) in lengths.iter().enumerate() {
        if len != 0 {
            let slot = offs[len as usize];
            symbols[usize::from(slot)] = u16::try_from(sym).ok()?;
            offs[len as usize] += 1;
        }
    }
    Some(Huffman { counts, symbols })
}
fn decode(h: &Huffman, reader: &mut BitReader<'_>) -> Option<u32> {
    let mut code: i32 = 0;
    let mut first: i32 = 0;
    let mut index: i32 = 0;
    for len in 1..16 {
        code |= reader.bits(1)? as i32;
        let count = i32::from(h.counts[len]);
        if code - first < count {
            let at = usize::try_from(index + (code - first)).ok()?;
            return h.symbols.get(at).map(|s| u32::from(*s));
        }
        index += count;
        first = (first + count) << 1;
        code <<= 1;
    }
    None
}
fn fixed_tables() -> (Huffman, Huffman) {
    let mut lit_lengths = [0u8; 288];
    for (i, slot) in lit_lengths.iter_mut().enumerate() {
        *slot = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    (
        build_huffman(&lit_lengths).expect("fixed literal table"),
        build_huffman(&[5u8; 32]).expect("fixed distance table"),
    )
}
fn dynamic_tables(reader: &mut BitReader<'_>) -> Option<(Huffman, Huffman)> {
    let hlit = reader.bits(5)? as usize + 257;
    let hdist = reader.bits(5)? as usize + 1;
    let hclen = reader.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for &idx in ORDER.iter().take(hclen) {
        code_lengths[idx] = u8::try_from(reader.bits(3)?).ok()?;
    }
    let code_huff = build_huffman(&code_lengths)?;
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0;
    while i < total {
        let sym = decode(&code_huff, reader)?;
        match sym {
            0..=15 => {
                lengths[i] = u8::try_from(sym).ok()?;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return None;
                }
                let prev = lengths[i - 1];
                let repeat = 3 + reader.bits(2)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return None;
                    }
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let repeat = 3 + reader.bits(3)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return None;
                    }
                    lengths[i] = 0;
                    i += 1;
                }
            }
            18 => {
                let repeat = 11 + reader.bits(7)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return None;
                    }
                    lengths[i] = 0;
                    i += 1;
                }
            }
            _ => return None,
        }
    }
    let lit = build_huffman(&lengths[..hlit])?;
    let dist = build_huffman(&lengths[hlit..])?;
    Some((lit, dist))
}

const LENGTH_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u32; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// Recovers PNG text metadata (AC2): walks chunks with
/// bounds checks, verifies each text chunk's CRC, and
/// decodes `tEXt` (Latin-1), `zTXt` (zlib) and `iTXt`
/// (UTF-8, optionally compressed). Non-PNG input yields
/// `is_png: false` and no entries — the caller reports
/// the embedded section `unknown`, never an error.
pub fn recover_png_text(bytes: &[u8]) -> PngRecovery {
    let mut recovery = PngRecovery::default();
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 8 || bytes[..8] != SIGNATURE {
        return recovery;
    }
    recovery.is_png = true;
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let length = usize::try_from(u32::from_be_bytes([
            bytes[pos],
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
        ]))
        .unwrap_or(usize::MAX);
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(length);
        if data_end > bytes.len() || data_end + 4 > bytes.len() {
            break;
        }
        let kind = &bytes[pos + 4..pos + 8];
        let data = &bytes[data_start..data_end];
        let stored_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        let mut crc = crc32_ieee(kind, 0);
        crc = crc32_ieee(data, crc);
        let crc_ok = crc == stored_crc;
        if kind == b"IHDR" && crc_ok && data.len() >= 8 {
            recovery.width = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
            recovery.height = Some(u32::from_be_bytes([data[4], data[5], data[6], data[7]]));
        }
        if crc_ok && (kind == b"tEXt" || kind == b"zTXt" || kind == b"iTXt") {
            recovery.texts.extend(decode_text_chunk(kind, data));
        }
        pos = data_end + 4;
        if kind == b"IEND" {
            break;
        }
    }
    recovery
}

fn decode_text_chunk(kind: &[u8], data: &[u8]) -> Option<PngTextEntry> {
    let nul = data.iter().position(|b| *b == 0)?;
    let keyword = latin1(&data[..nul]);
    if keyword.is_empty() || keyword.len() > 79 {
        return None;
    }
    let rest = &data[nul + 1..];
    let value = match kind {
        b"tEXt" => latin1(rest),
        b"zTXt" => {
            if rest.first() != Some(&0) {
                return None;
            }
            let raw = inflate_zlib(&rest[1..], MAX_TEXT_VALUE_BYTES)?;
            latin1(&raw)
        }
        b"iTXt" => {
            // keyword\0 flag method language\0 translated\0 text
            let flag = *rest.first()?;
            let method = *rest.get(1)?;
            if method != 0 {
                return None;
            }
            let after = &rest[2..];
            let lang_end = after.iter().position(|b| *b == 0)?;
            let after = &after[lang_end + 1..];
            let trans_end = after.iter().position(|b| *b == 0)?;
            let text = &after[trans_end + 1..];
            if flag == 1 {
                let raw = inflate_zlib(text, MAX_TEXT_VALUE_BYTES)?;
                String::from_utf8_lossy(&raw).into_owned()
            } else if flag == 0 {
                String::from_utf8_lossy(text).into_owned()
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if value.len() > MAX_TEXT_VALUE_BYTES {
        return None;
    }
    Some(PngTextEntry {
        keyword,
        value,
        kind: String::from_utf8_lossy(kind).into_owned(),
    })
}

/// Facts extracted from one embedded ComfyUI prompt
/// graph (the `prompt` text chunk): KSampler parameters,
/// the checkpoint name and the linked positive/negative
/// texts. Every fact is the artifact's own declaration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmbeddedPromptFacts {
    /// KSampler seed, verbatim JSON.
    pub seed: Option<Value>,
    /// KSampler steps.
    pub steps: Option<Value>,
    /// KSampler cfg.
    pub cfg: Option<Value>,
    /// KSampler sampler_name.
    pub sampler_name: Option<String>,
    /// KSampler scheduler.
    pub scheduler: Option<String>,
    /// Checkpoint filename from the loader node.
    pub model: Option<String>,
    /// Positive prompt text (linked from KSampler).
    pub prompt_text: Option<String>,
    /// Negative prompt text (linked from KSampler).
    pub negative_text: Option<String>,
    /// EmptyLatentImage width, when present.
    pub width: Option<Value>,
    /// EmptyLatentImage height, when present.
    pub height: Option<Value>,
}

fn node_inputs<'a>(graph: &'a Value, node_id: &str) -> Option<&'a serde_json::Map<String, Value>> {
    graph.get(node_id)?.get("inputs")?.as_object()
}

fn linked_text(graph: &Value, link: Option<&Value>) -> Option<String> {
    let target = link?.as_array()?.first()?.as_str()?;
    node_inputs(graph, target)?
        .get("text")?
        .as_str()
        .map(str::to_string)
}

/// Extracts the generation facts an embedded ComfyUI API
/// prompt graph declares. A graph that is not an object
/// of nodes yields no facts (the graph itself is still
/// published declared in the report).
pub fn embedded_prompt_facts(graph: &Value) -> EmbeddedPromptFacts {
    let mut facts = EmbeddedPromptFacts::default();
    let Some(nodes) = graph.as_object() else {
        return facts;
    };
    for node in nodes.values() {
        let class = node.get("class_type").and_then(Value::as_str).unwrap_or("");
        let Some(inputs) = node.get("inputs").and_then(Value::as_object) else {
            continue;
        };
        match class {
            "KSampler" => {
                facts.seed = inputs.get("seed").cloned().or(facts.seed);
                facts.steps = inputs.get("steps").cloned().or(facts.steps);
                facts.cfg = inputs.get("cfg").cloned().or(facts.cfg);
                facts.sampler_name = inputs
                    .get("sampler_name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(facts.sampler_name);
                facts.scheduler = inputs
                    .get("scheduler")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(facts.scheduler);
                facts.prompt_text =
                    linked_text(graph, inputs.get("positive")).or(facts.prompt_text);
                facts.negative_text =
                    linked_text(graph, inputs.get("negative")).or(facts.negative_text);
                let linked_model = inputs
                    .get("model")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .and_then(|target| node_inputs(graph, target))
                    .and_then(|i| i.get("ckpt_name"))
                    .and_then(Value::as_str);
                if let Some(name) = linked_model {
                    facts.model = Some(name.to_string());
                }
            }
            "CheckpointLoaderSimple" => {
                if facts.model.is_none() {
                    facts.model = inputs
                        .get("ckpt_name")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
            }
            "EmptyLatentImage" => {
                facts.width = inputs.get("width").cloned().or(facts.width);
                facts.height = inputs.get("height").cloned().or(facts.height);
            }
            _ => {}
        }
    }
    facts
}

/// Embedded-metadata section of the report (AC2): what
/// the artifact itself declares, recovered from its PNG
/// text chunks. `status` is `measured` (`recovered`)
/// when a `prompt` or `workflow` entry was recovered in
/// this inspection, and `unknown` when none was — stripped
/// metadata never fabricates an embedded claim, and the
/// independent generation receipt still stands beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddedProvenance {
    /// `recovered` (measured) or `unknown` with the reason.
    pub status: Attributed<String>,
    /// Text-chunk keywords recovered, in file order.
    pub keywords: Vec<String>,
    /// Embedded API prompt graph (`prompt` keyword).
    pub prompt_graph: Attributed<Value>,
    /// Embedded visual workflow (`workflow` keyword).
    pub workflow: Attributed<Value>,
    /// Blake3 of the canonical embedded prompt graph,
    /// recomputed in this inspection (measured). This is
    /// the bound/effective graph digest, distinct from a
    /// receipt's declared template `workflow_digest`.
    pub prompt_graph_digest: Attributed<String>,
}

/// Generation section of the report (AC1/AC5): requested
/// vs effective workflow, versions, seed, origin
/// references, reported output digest and reported
/// measurements, each with its attribution. Receipt
/// fields are `declared` (the receipt's own statement);
/// agreements with the inspected bytes are `measured`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationProvenance {
    /// Workflow the receipt says was requested.
    pub requested_workflow: Attributed<Value>,
    /// Workflow graph recovered embedded (effective).
    pub effective_workflow: Attributed<Value>,
    /// Template workflow digest the receipt declares.
    pub workflow_digest_requested: Attributed<String>,
    /// Backend name the receipt declares.
    pub backend: Attributed<String>,
    /// Job/record id the receipt declares.
    pub job_id: Attributed<String>,
    /// Base id the receipt declares.
    pub base_id: Attributed<String>,
    /// Project the receipt declares.
    pub project_id: Attributed<String>,
    /// Server prompt id the receipt declares.
    pub prompt_id: Attributed<String>,
    /// Client id the receipt declares.
    pub client_id: Attributed<String>,
    /// Endpoint the receipt declares.
    pub endpoint: Attributed<String>,
    /// ComfyUI server version at generation.
    pub server_version: Attributed<String>,
    /// KSampler seed (exact JSON number preserved).
    pub seed: Attributed<Value>,
    /// Sampling steps.
    pub steps: Attributed<Value>,
    /// Guidance scale.
    pub cfg: Attributed<Value>,
    /// Sampler name.
    pub sampler_name: Attributed<String>,
    /// Scheduler name.
    pub scheduler: Attributed<String>,
    /// Positive prompt text.
    pub prompt_text: Attributed<String>,
    /// Negative prompt text.
    pub negative_text: Attributed<String>,
    /// Checkpoint/model filename.
    pub model_name: Attributed<String>,
    /// Model digest resolved from installed bytes (fresh
    /// `measured`, SAI-246), lock/provision observation
    /// (`observed_historical`, not recomputed here),
    /// caller/receipt statement (`declared`), or
    /// `unknown` explicitly when none is known; the
    /// `source` names the evidence, any match/change
    /// against it, and any lock-capture absence.
    pub model_digest: Attributed<String>,
    /// Render duration the receipt reports, milliseconds.
    pub duration_ms: Attributed<u64>,
    /// History polls the receipt reports.
    pub poll_count: Attributed<u64>,
    /// Pending polls the receipt reports.
    pub pending_polls: Attributed<u64>,
    /// Whether the receipt reports an adopted submission.
    pub adopted_existing: Attributed<bool>,
    /// Node ids the server reported cached, as reported.
    pub server_reported_cached_nodes: Attributed<Vec<String>>,
    /// Artifact digest the receipt claims.
    pub artifact_digest_reported: Attributed<String>,
    /// Measured agreement: reported digest == inspected digest.
    pub artifact_digest_matches_inspected: Attributed<bool>,
    /// Artifact size the receipt claims, bytes.
    pub size_reported: Attributed<u64>,
    /// Measured agreement: reported size == inspected size.
    pub size_matches_inspected: Attributed<bool>,
    /// Origin references assembled from the receipt and
    /// linkage digests (`job:…`, `prompt:…`, `lock:…`, …).
    pub origin_refs: Vec<String>,
}

/// Provisioning linkage of the report (AC5): the SAI-232
/// receipt fields, each `declared` by that receipt, or
/// the whole section `unknown` when none was supplied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvisionLinkage {
    /// Whether a provisioning receipt was supplied.
    pub present: bool,
    /// Provisioned instance id the receipt declares.
    pub instance_id: Attributed<String>,
    /// Reviewed plan digest the receipt discharged.
    pub plan_digest: Attributed<String>,
    /// ComfyUI version the staged probe observed.
    pub comfyui_version: Attributed<String>,
    /// Server version the staged probe observed.
    pub server_version: Attributed<String>,
    /// Workspace Python version observed at provision.
    pub python_version: Attributed<String>,
    /// Workspace torch version observed at provision.
    pub torch_version: Attributed<String>,
    /// Catalog revision at probe time.
    pub catalog_revision: Attributed<String>,
    /// Expanded staged bytes committed.
    pub staged_bytes: Attributed<u64>,
    /// Provisioning wall-clock milliseconds reported.
    pub provision_duration_ms: Attributed<u64>,
}

/// Runtime section of the report (AC5): the observed
/// SAI-230 aggregate lock, linked to the generation
/// receipt. The lock-observed model digest itself is
/// published in the generation section as
/// `observed_historical` (SAI-246), never as a fresh
/// measurement; lock environment fields observed at
/// capture publish `observed_historical` too (SAI-254),
/// and everything else the lock declares stays `declared`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeProvenance {
    /// Whether a runtime lock was supplied.
    pub present: bool,
    /// Aggregate lock digest the lock file declares.
    pub lock_digest: Attributed<String>,
    /// Measured agreement: receipt-declared lock digest
    /// == presented lock digest, when both are known.
    pub lock_digest_matches_receipt: Attributed<bool>,
    /// Native `uv.lock` digest the aggregate lock references.
    pub native_lock_digest: Attributed<String>,
    /// Resolving tool for the native lock.
    pub native_tool: Attributed<String>,
    /// Native lock package count the lock declares.
    pub native_package_count: Attributed<usize>,
    /// Node packs in the aggregate lock.
    pub node_pack_count: Attributed<usize>,
    /// Platform identity: `observed_historical` when the
    /// lock capture observed it, else `declared`/`unknown`.
    pub platform: Attributed<String>,
    /// Python identity, with the same capture-time scope.
    pub python: Attributed<String>,
    /// Torch identity, with the same capture-time scope.
    pub torch: Attributed<String>,
    /// License status summary the lock declares.
    pub license_status: Attributed<String>,
    /// Provisioning receipt linkage, when supplied.
    pub provision: ProvisionLinkage,
}

/// The typed provenance report (AC1–AC5), sealed by
/// `report_digest` (Blake3 of the canonical report with
/// the digest field empty). It proves evidence, never
/// approval: `cinematic_approval` and
/// `bitwise_deterministic_claim` are always `false` and
/// [`ProvenanceReport::validate`] refuses a report where
/// either flips true.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceReport {
    /// Report schema ([`PROVENANCE_SCHEMA`]).
    pub schema: String,
    /// Artifact reference as inspected (path as given).
    pub artifact_reference: String,
    /// Blake3 of the inspected bytes (measured).
    pub artifact_digest: Attributed<String>,
    /// Inspected size in bytes (measured).
    pub artifact_bytes: Attributed<u64>,
    /// Container format (`png` measured, else unknown).
    pub artifact_format: Attributed<String>,
    /// IHDR width in pixels (measured), or unknown.
    pub width_px: Attributed<u32>,
    /// IHDR height in pixels (measured), or unknown.
    pub height_px: Attributed<u32>,
    /// Embedded-metadata recovery section.
    pub embedded: EmbeddedProvenance,
    /// Generation provenance section.
    pub generation: GenerationProvenance,
    /// Runtime lock + provisioning linkage section.
    pub runtime: RuntimeProvenance,
    /// Visual evaluation status, separate from approval.
    pub visual_evaluation: VisualEvaluation,
    /// Always `false`: inspection never approves. The
    /// only approval path is Director promotion (SAI-238).
    pub cinematic_approval: bool,
    /// Always `false`: no regeneration-bitwise claim is
    /// made; identity is the inspected digest.
    pub bitwise_deterministic_claim: bool,
    /// Scope statement ([`PROVENANCE_SCOPE`]).
    pub evidence_scope: String,
    /// Dotted paths of every `unknown` field, explicit.
    pub unknowns: Vec<String>,
    /// Blake3 of the canonical report (this field empty).
    pub report_digest: String,
}
impl ProvenanceReport {
    /// Recomputed report digest (this report with the
    /// digest field empty).
    pub fn compute_digest(&self) -> String {
        let mut probe = self.clone();
        probe.report_digest = String::new();
        blake3_hex(canonical_json(&serde_json::to_value(&probe).unwrap_or(Value::Null)).as_bytes())
    }
    /// Always `false`: a provenance report cannot
    /// cinematically approve its artifact.
    pub fn cinematically_approved(&self) -> bool {
        false
    }
    /// Refuses a report whose seal does not recompute,
    /// whose approval/bitwise flags flipped, whose schema
    /// differs, or whose attributions are inconsistent
    /// (unknown with a value, known declared/measured
    /// without one, or an unlisted status word).
    pub fn validate(&self) -> ProvenanceResult<()> {
        let bad = |message: &str, path: &str| {
            ProvenanceError::new(PROV_REPORT_INVALID, message.to_string(), Some(path))
        };
        if self.schema != PROVENANCE_SCHEMA {
            return Err(bad("unknown provenance report schema", "schema"));
        }
        if self.cinematic_approval || self.bitwise_deterministic_claim {
            return Err(bad(
                "a provenance report never approves nor claims bitwise determinism",
                "cinematic_approval",
            ));
        }
        if self.compute_digest() != self.report_digest {
            return Err(bad(
                "report digest does not recompute over the report",
                "report_digest",
            ));
        }
        let mut fields: Vec<(&str, &str, bool)> = Vec::new();
        macro_rules! field {
            ($name:expr, $attr:expr) => {
                fields.push(($name, &$attr.status, $attr.value.is_some()))
            };
        }
        field!("artifact_digest", self.artifact_digest);
        field!("artifact_bytes", self.artifact_bytes);
        field!("artifact_format", self.artifact_format);
        field!("width_px", self.width_px);
        field!("height_px", self.height_px);
        field!("embedded.status", self.embedded.status);
        field!("embedded.prompt_graph", self.embedded.prompt_graph);
        field!("embedded.workflow", self.embedded.workflow);
        field!(
            "embedded.prompt_graph_digest",
            self.embedded.prompt_graph_digest
        );
        field!(
            "generation.requested_workflow",
            self.generation.requested_workflow
        );
        field!(
            "generation.effective_workflow",
            self.generation.effective_workflow
        );
        field!(
            "generation.workflow_digest_requested",
            self.generation.workflow_digest_requested
        );
        field!("generation.backend", self.generation.backend);
        field!("generation.job_id", self.generation.job_id);
        field!("generation.base_id", self.generation.base_id);
        field!("generation.project_id", self.generation.project_id);
        field!("generation.prompt_id", self.generation.prompt_id);
        field!("generation.client_id", self.generation.client_id);
        field!("generation.endpoint", self.generation.endpoint);
        field!("generation.server_version", self.generation.server_version);
        field!("generation.seed", self.generation.seed);
        field!("generation.steps", self.generation.steps);
        field!("generation.cfg", self.generation.cfg);
        field!("generation.sampler_name", self.generation.sampler_name);
        field!("generation.scheduler", self.generation.scheduler);
        field!("generation.prompt_text", self.generation.prompt_text);
        field!("generation.negative_text", self.generation.negative_text);
        field!("generation.model_name", self.generation.model_name);
        field!("generation.model_digest", self.generation.model_digest);
        field!("generation.duration_ms", self.generation.duration_ms);
        field!("generation.poll_count", self.generation.poll_count);
        field!("generation.pending_polls", self.generation.pending_polls);
        field!(
            "generation.adopted_existing",
            self.generation.adopted_existing
        );
        field!(
            "generation.server_reported_cached_nodes",
            self.generation.server_reported_cached_nodes
        );
        field!(
            "generation.artifact_digest_reported",
            self.generation.artifact_digest_reported
        );
        field!(
            "generation.artifact_digest_matches_inspected",
            self.generation.artifact_digest_matches_inspected
        );
        field!("generation.size_reported", self.generation.size_reported);
        field!(
            "generation.size_matches_inspected",
            self.generation.size_matches_inspected
        );
        field!("runtime.lock_digest", self.runtime.lock_digest);
        field!(
            "runtime.lock_digest_matches_receipt",
            self.runtime.lock_digest_matches_receipt
        );
        field!(
            "runtime.native_lock_digest",
            self.runtime.native_lock_digest
        );
        field!("runtime.native_tool", self.runtime.native_tool);
        field!(
            "runtime.native_package_count",
            self.runtime.native_package_count
        );
        field!("runtime.node_pack_count", self.runtime.node_pack_count);
        field!("runtime.platform", self.runtime.platform);
        field!("runtime.python", self.runtime.python);
        field!("runtime.torch", self.runtime.torch);
        field!("runtime.license_status", self.runtime.license_status);
        field!(
            "runtime.provision.instance_id",
            self.runtime.provision.instance_id
        );
        field!(
            "runtime.provision.plan_digest",
            self.runtime.provision.plan_digest
        );
        field!(
            "runtime.provision.comfyui_version",
            self.runtime.provision.comfyui_version
        );
        field!(
            "runtime.provision.server_version",
            self.runtime.provision.server_version
        );
        field!(
            "runtime.provision.python_version",
            self.runtime.provision.python_version
        );
        field!(
            "runtime.provision.torch_version",
            self.runtime.provision.torch_version
        );
        field!(
            "runtime.provision.catalog_revision",
            self.runtime.provision.catalog_revision
        );
        field!(
            "runtime.provision.staged_bytes",
            self.runtime.provision.staged_bytes
        );
        field!(
            "runtime.provision.provision_duration_ms",
            self.runtime.provision.provision_duration_ms
        );
        for (name, status, known) in fields {
            let valid = matches!(
                (status, known),
                (STATUS_UNKNOWN, false)
                    | (STATUS_DECLARED, true)
                    | (STATUS_MEASURED, true)
                    | (STATUS_OBSERVED_HISTORICAL, true)
            );
            if !valid {
                return Err(bad(
                    "attribution inconsistent: unknown must carry no value, declared/measured/observed_historical must carry one",
                    name,
                ));
            }
        }
        if !matches!(
            self.visual_evaluation.status.as_str(),
            "not_evaluated" | "incomplete" | "evaluated"
        ) {
            return Err(bad(
                "visual evaluation status outside its vocabulary",
                "visual_evaluation.status",
            ));
        }
        Ok(())
    }
}

fn is_hex64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn resolve_str(
    receipt: Option<&String>,
    embedded: Option<&String>,
    unknown_source: &str,
) -> Attributed<String> {
    if let Some(value) = receipt {
        Attributed::declared(value.clone(), "generation_receipt")
    } else if let Some(value) = embedded {
        Attributed::declared(value.clone(), "embedded_png:prompt")
    } else {
        Attributed::unknown(unknown_source)
    }
}

fn resolve_val(
    receipt: Option<&Value>,
    embedded: Option<&Value>,
    unknown_source: &str,
) -> Attributed<Value> {
    if let Some(value) = receipt {
        Attributed::declared(value.clone(), "generation_receipt")
    } else if let Some(value) = embedded {
        Attributed::declared(value.clone(), "embedded_png:prompt")
    } else {
        Attributed::unknown(unknown_source)
    }
}

fn receipt_str<T>(value: &Option<T>, unknown_source: &str) -> Attributed<String>
where
    T: AsRef<str>,
{
    match value {
        Some(v) => Attributed::declared(v.as_ref().to_string(), "generation_receipt"),
        None => Attributed::unknown(unknown_source),
    }
}

/// Streams one file through Blake3 with bounded memory
/// (the lock capture's hashing shape). `None` on any
/// open/read failure: the caller reports the installed
/// bytes absent, never a digest of something else.
fn recompute_file_blake3(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65536];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Some(hasher.finalize().to_hex().to_string())
}

/// Resolves the model digest (AC5, attribution SAI-246).
/// Three scopes stay distinct and never borrow each
/// other's authority:
///
/// 1. **Fresh measurement** — only when the caller
///    supplied `installed_model_path` (and the model name
///    is known): the file is rehashed in this inspection
///    and publishes `measured`, naming any match or
///    change against the historical observation. A
///    supplied path that cannot be read publishes the
///    historical digest flagged `:installed_model_bytes:
///    absent`, or explicit `unknown` — never a declared
///    digest in its place.
/// 2. **Historical observation** — a lock entry hashed at
///    capture (`runtime_lock:models`) beats a provisioned
///    checkpoint (`provision_receipt:checkpoints`); both
///    publish `observed_historical`, and lock/provision
///    disagreement names the conflicting digest.
/// 3. **Declaration** — caller override, then the
///    generation receipt's own digest, publish `declared`
///    (a receipt-only digest is never fresh). When the
///    lock names the model without an observed hash
///    (absent or not hashed at capture), a declared digest
///    still publishes but its source flags
///    `:runtime_lock:models:absent_at_capture`.
///
/// When none knows it — literal `unknown`, malformed or
/// absent — the result is explicit `unknown` with the
/// cause in `source`, never an invented hash (AC3).
/// Unrelated lock/provision entries (other filenames)
/// resolve exactly like absent evidence.
fn resolve_model_digest(model_name: Option<&str>, inputs: &InspectionInputs) -> Attributed<String> {
    let receipt = inputs.receipt.as_ref();
    let lock_entry = inputs
        .runtime_lock
        .as_ref()
        .zip(model_name)
        .and_then(|(lock, name)| lock.models.iter().find(|m| m.name == name));
    let lock_observed = lock_entry.filter(|e| e.status == "observed" && is_hex64(&e.digest));
    let provision_found =
        inputs
            .provision_receipt
            .as_ref()
            .zip(model_name)
            .and_then(|(provision, name)| {
                provision
                    .checkpoints
                    .iter()
                    .find(|c| c.filename == name && is_hex64(&c.blake3))
            });
    // The historical observation, lock first (legacy priority).
    let historical: Option<(&str, &str)> = match (lock_observed, provision_found) {
        (Some(entry), _) => Some(("runtime_lock:models", entry.digest.as_str())),
        (None, Some(found)) => Some(("provision_receipt:checkpoints", found.blake3.as_str())),
        (None, None) => None,
    };
    // 1. Fresh measurement over supplied installed bytes.
    if let (Some(path), Some(_name)) = (&inputs.installed_model_path, model_name) {
        return match recompute_file_blake3(path) {
            Some(fresh) => match historical {
                Some((source, old)) if fresh == old => {
                    Attributed::measured(fresh, format!("installed_model_bytes:matches_{source}"))
                }
                Some((source, old)) => Attributed::measured(
                    fresh,
                    format!("installed_model_bytes:changed_since_{source}:{old}"),
                ),
                None => Attributed::measured(fresh, "installed_model_bytes"),
            },
            None => match historical {
                Some((source, old)) => Attributed::observed_historical(
                    old.to_string(),
                    format!("{source}:installed_model_bytes:absent"),
                ),
                None => Attributed::unknown("installed_model_bytes:absent_or_unreadable"),
            },
        };
    }
    // 2. Historical observation, republished unrecomputed.
    if let Some(entry) = lock_observed {
        return match provision_found.filter(|c| c.blake3 != entry.digest) {
            Some(conflict) => Attributed::observed_historical(
                entry.digest.clone(),
                format!(
                    "runtime_lock:models:conflicts_provision_receipt:checkpoints:{}",
                    conflict.blake3
                ),
            ),
            None => Attributed::observed_historical(entry.digest.clone(), "runtime_lock:models"),
        };
    }
    if let Some(found) = provision_found {
        return Attributed::observed_historical(
            found.blake3.clone(),
            "provision_receipt:checkpoints",
        );
    }
    // A lock entry naming the model without an observed
    // hash recorded absence (or non-hashing) at capture;
    // a declared digest below still publishes, flagged.
    let lock_absent_suffix = if lock_entry.is_some() {
        ":runtime_lock:models:absent_at_capture"
    } else {
        ""
    };
    // 3. Caller/receipt declaration.
    if let Some(declared) = &inputs.model_digest_override {
        if declared == "unknown" {
            return Attributed::unknown("caller_override:declared_unknown");
        }
        if is_hex64(declared) {
            return Attributed::declared(
                declared.clone(),
                format!("caller_override{lock_absent_suffix}"),
            );
        }
        return Attributed::unknown("caller_override:not_a_blake3_hex_digest");
    }
    if let Some(declared) = receipt.and_then(|r| r.model_digest.as_ref()) {
        if is_hex64(declared) {
            return Attributed::declared(
                declared.clone(),
                format!("generation_receipt{lock_absent_suffix}"),
            );
        }
        return Attributed::unknown("generation_receipt:model_digest_not_a_blake3_hex");
    }
    if let Some(entry) = lock_entry {
        return Attributed::unknown(format!(
            "runtime_lock:models:absent_at_capture:status `{}` digest `{}` is not an observed hash",
            entry.status, entry.digest
        ));
    }
    if inputs.runtime_lock.is_some() && model_name.is_none() {
        return Attributed::unknown(
            "runtime_lock:models present but generation model_name unknown; not guessing",
        );
    }
    Attributed::unknown("no_runtime_lock_model_no_provision_checkpoint_no_receipt_digest")
}

/// One lock environment field (SAI-254): the lock capture
/// already observed or declared this value earlier, so
/// this inspection republishes it without re-observing
/// the environment. A capture-time `observed` value is
/// historical observation (`observed_historical`, never a
/// fresh `measured`), a `declared` value stays `declared`,
/// and an absent/`unknown` value stays `unknown`. The
/// source names the capturing evidence either way.
fn lock_env(value: &str, status_word: &str, field: &str) -> Attributed<String> {
    if value.trim().is_empty() || value == "unknown" || status_word == "unknown" {
        Attributed::unknown(format!("runtime_lock:environment.{field}:unknown"))
    } else if status_word == "observed" {
        Attributed::observed_historical(
            value.to_string(),
            format!("runtime_lock:environment.{field}"),
        )
    } else {
        Attributed::declared(
            value.to_string(),
            format!("runtime_lock:environment.{field}"),
        )
    }
}

/// Inspects artifact bytes already in memory and seals
/// the provenance report (AC1–AC5). `reference` is the
/// artifact name published verbatim. Bytes over
/// [`MAX_ARTIFACT_BYTES`] refuse
/// ([`PROV_ARTIFACT_UNREADABLE`]); a non-PNG artifact is
/// not an error — its measured digest/size still publish
/// and its embedded section reads `unknown`.
pub fn inspect_artifact_bytes(
    reference: &str,
    bytes: &[u8],
    inputs: &InspectionInputs,
) -> ProvenanceResult<ProvenanceReport> {
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(ProvenanceError::new(
            PROV_ARTIFACT_UNREADABLE,
            format!(
                "artifact is {} bytes, over the {MAX_ARTIFACT_BYTES}-byte inspection cap",
                bytes.len()
            ),
            Some("artifact"),
        ));
    }
    let visual_status = VisualEvaluationInput::parse_status(&inputs.visual.resolved_status())?;
    let receipt = inputs.receipt.as_ref();
    let measured_digest = blake3_hex(bytes);
    let measured_size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let recovery = recover_png_text(bytes);

    // Embedded section (AC2).
    let prompt_text_raw = recovery
        .texts
        .iter()
        .find(|t| t.keyword == "prompt")
        .map(|t| t.value.clone());
    let workflow_raw = recovery
        .texts
        .iter()
        .find(|t| t.keyword == "workflow")
        .map(|t| t.value.clone());
    let parse_embedded = |raw: &Option<String>| -> Option<Value> {
        raw.as_ref().map(|text| {
            serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.clone()))
        })
    };
    let prompt_graph = parse_embedded(&prompt_text_raw);
    let workflow_graph = parse_embedded(&workflow_raw);
    let facts = prompt_graph
        .as_ref()
        .map(embedded_prompt_facts)
        .unwrap_or_default();
    let embedded_status = if prompt_graph.is_some() || workflow_graph.is_some() {
        Attributed::measured("recovered".to_string(), "embedded_png:text_chunks")
    } else if !recovery.is_png {
        Attributed::unknown("embedded_png:not_a_png")
    } else {
        Attributed::unknown("embedded_png:no_prompt_or_workflow_keyword")
    };
    let prompt_graph_digest = match &prompt_graph {
        Some(graph) if !graph.is_string() => Attributed::measured(
            blake3_hex(canonical_json(graph).as_bytes()),
            "embedded_png:prompt:recomputed",
        ),
        _ => Attributed::unknown("embedded_png:no_prompt_graph"),
    };
    let embedded = EmbeddedProvenance {
        status: embedded_status,
        keywords: recovery.texts.iter().map(|t| t.keyword.clone()).collect(),
        prompt_graph: match &prompt_graph {
            Some(g) => Attributed::declared(g.clone(), "embedded_png:prompt"),
            None => Attributed::unknown("embedded_png:no_prompt_keyword"),
        },
        workflow: match &workflow_graph {
            Some(g) => Attributed::declared(g.clone(), "embedded_png:workflow"),
            None => Attributed::unknown("embedded_png:no_workflow_keyword"),
        },
        prompt_graph_digest,
    };

    // Generation section (AC1): receipt-declared first,
    // embedded-declared as the independent fallback.
    let no_receipt = "generation_receipt:not_provided";
    let model_name = resolve_str(
        receipt.and_then(|r| r.model.as_ref()),
        facts.model.as_ref(),
        "generation_receipt_and_embedded_png:absent",
    );
    let model_digest = resolve_model_digest(model_name.as_ref().map(String::as_str), inputs);
    let reported_digest = receipt.and_then(|r| r.artifact_digest.clone());
    let digest_matches = match &reported_digest {
        Some(reported) => Attributed::measured(
            reported == &measured_digest,
            "inspected_artifact_bytes:generation_receipt",
        ),
        None => Attributed::unknown(no_receipt),
    };
    let reported_size = receipt.and_then(|r| r.size_bytes);
    let size_matches = match reported_size {
        Some(reported) => Attributed::measured(
            reported == measured_size,
            "inspected_artifact_bytes:generation_receipt",
        ),
        None => Attributed::unknown(no_receipt),
    };
    let cached = receipt.map(|r| r.server_reported_cached_nodes.clone());
    let generation = GenerationProvenance {
        requested_workflow: match receipt.and_then(|r| r.requested_workflow.as_ref()) {
            Some(w) => Attributed::declared(w.clone(), "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        effective_workflow: match &prompt_graph {
            Some(g) => Attributed::declared(g.clone(), "embedded_png:prompt"),
            None => Attributed::unknown("embedded_png:no_prompt_keyword"),
        },
        workflow_digest_requested: receipt_str(
            &receipt.and_then(|r| r.workflow_digest.as_ref()),
            no_receipt,
        ),
        backend: receipt_str(&receipt.and_then(|r| r.backend.as_ref()), no_receipt),
        job_id: receipt_str(&receipt.and_then(|r| r.job_id.as_ref()), no_receipt),
        base_id: receipt_str(&receipt.and_then(|r| r.base_id.as_ref()), no_receipt),
        project_id: receipt_str(&receipt.and_then(|r| r.project_id.as_ref()), no_receipt),
        prompt_id: receipt_str(&receipt.and_then(|r| r.prompt_id.as_ref()), no_receipt),
        client_id: receipt_str(&receipt.and_then(|r| r.client_id.as_ref()), no_receipt),
        endpoint: receipt_str(&receipt.and_then(|r| r.endpoint.as_ref()), no_receipt),
        server_version: receipt_str(&receipt.and_then(|r| r.server_version.as_ref()), no_receipt),
        seed: resolve_val(
            receipt.and_then(|r| r.seed.as_ref()),
            facts.seed.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        steps: resolve_val(
            receipt.and_then(|r| r.steps.as_ref()),
            facts.steps.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        cfg: resolve_val(
            receipt.and_then(|r| r.cfg.as_ref()),
            facts.cfg.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        sampler_name: resolve_str(
            receipt.and_then(|r| r.sampler_name.as_ref()),
            facts.sampler_name.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        scheduler: resolve_str(
            receipt.and_then(|r| r.scheduler.as_ref()),
            facts.scheduler.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        prompt_text: resolve_str(
            receipt.and_then(|r| r.prompt_text.as_ref()),
            facts.prompt_text.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        negative_text: resolve_str(
            receipt.and_then(|r| r.negative_text.as_ref()),
            facts.negative_text.as_ref(),
            "generation_receipt_and_embedded_png:absent",
        ),
        model_name,
        model_digest,
        duration_ms: match receipt.and_then(|r| r.duration_ms) {
            Some(v) => Attributed::declared(v, "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        poll_count: match receipt.and_then(|r| r.poll_count) {
            Some(v) => Attributed::declared(v, "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        pending_polls: match receipt.and_then(|r| r.pending_polls) {
            Some(v) => Attributed::declared(v, "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        adopted_existing: match receipt.and_then(|r| r.adopted_existing) {
            Some(v) => Attributed::declared(v, "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        server_reported_cached_nodes: match &cached {
            Some(nodes) if !nodes.is_empty() => {
                Attributed::declared(nodes.clone(), "generation_receipt")
            }
            Some(_) => Attributed::declared(Vec::new(), "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        artifact_digest_reported: match &reported_digest {
            Some(d) => Attributed::declared(d.clone(), "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        artifact_digest_matches_inspected: digest_matches,
        size_reported: match reported_size {
            Some(v) => Attributed::declared(v, "generation_receipt"),
            None => Attributed::unknown(no_receipt),
        },
        size_matches_inspected: size_matches,
        origin_refs: Vec::new(),
    };

    // Runtime + provisioning linkage (AC5).
    let (lock_digest_sha, provision) = runtime_linkage(inputs, receipt);
    let mut generation = generation;
    let mut refs: Vec<String> = Vec::new();
    if let Some(v) = generation.job_id.as_ref() {
        refs.push(format!("job:{v}"));
    }
    if let Some(v) = generation.prompt_id.as_ref() {
        refs.push(format!("prompt:{v}"));
    }
    if let Some(v) = generation.client_id.as_ref() {
        refs.push(format!("client:{v}"));
    }
    if let Some(r) = receipt {
        if let Some(v) = &r.source_revision {
            refs.push(format!("source_revision:{v}"));
        }
        if let Some(v) = &r.pack_digest {
            refs.push(format!("pack_digest:{v}"));
        }
        if let Some(v) = &r.candidate_id {
            refs.push(format!("candidate:{v}"));
        }
        if let Some(v) = &r.workflow_digest {
            refs.push(format!("workflow_digest:{v}"));
        }
    }
    if let Some(v) = lock_digest_sha.as_ref() {
        refs.push(format!("lock:{v}"));
    }
    if let Some(v) = provision.instance_id.as_ref() {
        refs.push(format!("provision_instance:{v}"));
    }
    generation.origin_refs = refs;

    let mut report = ProvenanceReport {
        schema: PROVENANCE_SCHEMA.to_string(),
        artifact_reference: reference.to_string(),
        artifact_digest: Attributed::measured(measured_digest, "inspected_artifact_bytes"),
        artifact_bytes: Attributed::measured(measured_size, "inspected_artifact_bytes"),
        artifact_format: if recovery.is_png {
            Attributed::measured("png".to_string(), "inspected_artifact_bytes:signature")
        } else {
            Attributed::unknown("inspected_artifact_bytes:not_a_png_signature")
        },
        width_px: match recovery.width {
            Some(w) => Attributed::measured(w, "embedded_png:IHDR"),
            None => Attributed::unknown("embedded_png:no_IHDR"),
        },
        height_px: match recovery.height {
            Some(h) => Attributed::measured(h, "embedded_png:IHDR"),
            None => Attributed::unknown("embedded_png:no_IHDR"),
        },
        embedded,
        generation,
        runtime: runtime_section(inputs, receipt, provision),
        visual_evaluation: VisualEvaluation {
            status: visual_status,
            detail: inputs.visual.detail.clone(),
            evaluator: inputs.visual.evaluator.clone(),
        },
        cinematic_approval: false,
        bitwise_deterministic_claim: false,
        evidence_scope: PROVENANCE_SCOPE.to_string(),
        unknowns: Vec::new(),
        report_digest: String::new(),
    };
    report.unknowns = collect_unknowns(&report);
    report.report_digest = report.compute_digest();
    report.validate()?;
    Ok(report)
}

fn runtime_linkage(
    inputs: &InspectionInputs,
    receipt: Option<&GenerationReceipt>,
) -> (Option<String>, ProvisionLinkage) {
    let provision = match &inputs.provision_receipt {
        Some(p) => ProvisionLinkage {
            present: true,
            instance_id: Attributed::declared(p.instance_id.clone(), "provision_receipt"),
            plan_digest: Attributed::declared(p.plan_digest.clone(), "provision_receipt"),
            comfyui_version: Attributed::declared(p.comfyui_version.clone(), "provision_receipt"),
            server_version: Attributed::declared(p.server_version.clone(), "provision_receipt"),
            python_version: Attributed::declared(p.python_version.clone(), "provision_receipt"),
            torch_version: Attributed::declared(p.torch_version.clone(), "provision_receipt"),
            catalog_revision: Attributed::declared(p.catalog_revision.clone(), "provision_receipt"),
            staged_bytes: Attributed::declared(p.staged_bytes, "provision_receipt"),
            provision_duration_ms: Attributed::declared(
                p.provision_duration_ms,
                "provision_receipt",
            ),
        },
        None => ProvisionLinkage {
            present: false,
            instance_id: Attributed::unknown("provision_receipt:not_provided"),
            plan_digest: Attributed::unknown("provision_receipt:not_provided"),
            comfyui_version: Attributed::unknown("provision_receipt:not_provided"),
            server_version: Attributed::unknown("provision_receipt:not_provided"),
            python_version: Attributed::unknown("provision_receipt:not_provided"),
            torch_version: Attributed::unknown("provision_receipt:not_provided"),
            catalog_revision: Attributed::unknown("provision_receipt:not_provided"),
            staged_bytes: Attributed::unknown("provision_receipt:not_provided"),
            provision_duration_ms: Attributed::unknown("provision_receipt:not_provided"),
        },
    };
    let lock_digest = inputs
        .runtime_lock
        .as_ref()
        .map(|lock| lock.lock_digest.clone())
        .filter(|d| !d.trim().is_empty())
        .or_else(|| receipt.and_then(|r| r.runtime_lock_digest.clone()));
    let _ = receipt;
    (lock_digest, provision)
}

fn runtime_section(
    inputs: &InspectionInputs,
    receipt: Option<&GenerationReceipt>,
    provision: ProvisionLinkage,
) -> RuntimeProvenance {
    let Some(lock) = &inputs.runtime_lock else {
        return RuntimeProvenance {
            present: false,
            lock_digest: Attributed::unknown("runtime_lock:not_provided"),
            lock_digest_matches_receipt: Attributed::unknown("runtime_lock:not_provided"),
            native_lock_digest: Attributed::unknown("runtime_lock:not_provided"),
            native_tool: Attributed::unknown("runtime_lock:not_provided"),
            native_package_count: Attributed::unknown("runtime_lock:not_provided"),
            node_pack_count: Attributed::unknown("runtime_lock:not_provided"),
            platform: Attributed::unknown("runtime_lock:not_provided"),
            python: Attributed::unknown("runtime_lock:not_provided"),
            torch: Attributed::unknown("runtime_lock:not_provided"),
            license_status: Attributed::unknown("runtime_lock:not_provided"),
            provision,
        };
    };
    let lock_matches = match receipt.and_then(|r| r.runtime_lock_digest.as_ref()) {
        Some(declared) => Attributed::measured(
            declared == &lock.lock_digest,
            "runtime_lock:generation_receipt",
        ),
        None => Attributed::unknown("generation_receipt:not_provided"),
    };
    RuntimeProvenance {
        present: true,
        lock_digest: Attributed::declared(lock.lock_digest.clone(), "runtime_lock"),
        lock_digest_matches_receipt: lock_matches,
        native_lock_digest: Attributed::declared(
            lock.native_lock.digest_blake3.clone(),
            "runtime_lock:native_lock",
        ),
        native_tool: Attributed::declared(
            lock.native_lock.tool.clone(),
            "runtime_lock:native_lock",
        ),
        native_package_count: Attributed::declared(
            lock.native_lock.package_count,
            "runtime_lock:native_lock",
        ),
        node_pack_count: Attributed::declared(lock.node_packs.len(), "runtime_lock"),
        platform: lock_env(
            &lock.environment.platform,
            &lock.environment.platform_status,
            "platform",
        ),
        python: lock_env(
            &lock.environment.python,
            &lock.environment.python_status,
            "python",
        ),
        torch: lock_env(
            &lock.environment.torch,
            &lock.environment.torch_status,
            "torch",
        ),
        license_status: Attributed::declared(lock.license_status.clone(), "runtime_lock"),
        provision,
    }
}

fn collect_unknowns(report: &ProvenanceReport) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    macro_rules! check {
        ($name:expr, $attr:expr) => {
            if $attr.status == STATUS_UNKNOWN {
                out.push($name.to_string());
            }
        };
    }
    check!("artifact_digest", report.artifact_digest);
    check!("artifact_bytes", report.artifact_bytes);
    check!("artifact_format", report.artifact_format);
    check!("width_px", report.width_px);
    check!("height_px", report.height_px);
    check!("embedded.status", report.embedded.status);
    check!("embedded.prompt_graph", report.embedded.prompt_graph);
    check!("embedded.workflow", report.embedded.workflow);
    check!(
        "embedded.prompt_graph_digest",
        report.embedded.prompt_graph_digest
    );
    check!(
        "generation.requested_workflow",
        report.generation.requested_workflow
    );
    check!(
        "generation.effective_workflow",
        report.generation.effective_workflow
    );
    check!(
        "generation.workflow_digest_requested",
        report.generation.workflow_digest_requested
    );
    check!("generation.backend", report.generation.backend);
    check!("generation.job_id", report.generation.job_id);
    check!("generation.base_id", report.generation.base_id);
    check!("generation.project_id", report.generation.project_id);
    check!("generation.prompt_id", report.generation.prompt_id);
    check!("generation.client_id", report.generation.client_id);
    check!("generation.endpoint", report.generation.endpoint);
    check!(
        "generation.server_version",
        report.generation.server_version
    );
    check!("generation.seed", report.generation.seed);
    check!("generation.steps", report.generation.steps);
    check!("generation.cfg", report.generation.cfg);
    check!("generation.sampler_name", report.generation.sampler_name);
    check!("generation.scheduler", report.generation.scheduler);
    check!("generation.prompt_text", report.generation.prompt_text);
    check!("generation.negative_text", report.generation.negative_text);
    check!("generation.model_name", report.generation.model_name);
    check!("generation.model_digest", report.generation.model_digest);
    check!("generation.duration_ms", report.generation.duration_ms);
    check!("generation.poll_count", report.generation.poll_count);
    check!("generation.pending_polls", report.generation.pending_polls);
    check!(
        "generation.adopted_existing",
        report.generation.adopted_existing
    );
    check!(
        "generation.server_reported_cached_nodes",
        report.generation.server_reported_cached_nodes
    );
    check!(
        "generation.artifact_digest_reported",
        report.generation.artifact_digest_reported
    );
    check!(
        "generation.artifact_digest_matches_inspected",
        report.generation.artifact_digest_matches_inspected
    );
    check!("generation.size_reported", report.generation.size_reported);
    check!(
        "generation.size_matches_inspected",
        report.generation.size_matches_inspected
    );
    check!("runtime.lock_digest", report.runtime.lock_digest);
    check!(
        "runtime.lock_digest_matches_receipt",
        report.runtime.lock_digest_matches_receipt
    );
    check!(
        "runtime.native_lock_digest",
        report.runtime.native_lock_digest
    );
    check!("runtime.native_tool", report.runtime.native_tool);
    check!(
        "runtime.native_package_count",
        report.runtime.native_package_count
    );
    check!("runtime.node_pack_count", report.runtime.node_pack_count);
    check!("runtime.platform", report.runtime.platform);
    check!("runtime.python", report.runtime.python);
    check!("runtime.torch", report.runtime.torch);
    check!("runtime.license_status", report.runtime.license_status);
    check!(
        "runtime.provision.instance_id",
        report.runtime.provision.instance_id
    );
    check!(
        "runtime.provision.plan_digest",
        report.runtime.provision.plan_digest
    );
    check!(
        "runtime.provision.comfyui_version",
        report.runtime.provision.comfyui_version
    );
    check!(
        "runtime.provision.server_version",
        report.runtime.provision.server_version
    );
    check!(
        "runtime.provision.python_version",
        report.runtime.provision.python_version
    );
    check!(
        "runtime.provision.torch_version",
        report.runtime.provision.torch_version
    );
    check!(
        "runtime.provision.catalog_revision",
        report.runtime.provision.catalog_revision
    );
    check!(
        "runtime.provision.staged_bytes",
        report.runtime.provision.staged_bytes
    );
    check!(
        "runtime.provision.provision_duration_ms",
        report.runtime.provision.provision_duration_ms
    );
    out
}

/// Reads one artifact file (bounded by
/// [`MAX_ARTIFACT_BYTES`]) and inspects it; see
/// [`inspect_artifact_bytes`].
pub fn inspect_artifact(
    path: &Path,
    inputs: &InspectionInputs,
) -> ProvenanceResult<ProvenanceReport> {
    let bytes = fs::read(path).map_err(|e| {
        ProvenanceError::new(
            PROV_ARTIFACT_UNREADABLE,
            format!("cannot read artifact {}: {e}", path.display()),
            Some("artifact"),
        )
    })?;
    inspect_artifact_bytes(&path.display().to_string(), &bytes, inputs)
}

/// The bounded surface summary (SAI-247): the compact
/// attributed projection of a [`ProvenanceReport`] the
/// granted surfaces publish — MCP (`media_provenance`
/// discovery door), Code Mode (`media_provenance` broker
/// function), the TypeScript SDK and the CLI `--summary`
/// mirror. Every field keeps the report's own attribution
/// (`status`/`value`/`source`); host paths, embedded
/// workflow graphs and cached-node lists never cross, and
/// free text is truncated only with the field named in
/// `truncated_fields`. [`ProvenanceSurfaceSummary::bounded_value`]
/// enforces [`PROVENANCE_SURFACE_MAX_BYTES`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProvenanceSurfaceSummary {
    /// Summary schema ([`PROVENANCE_SURFACE_SCHEMA`]).
    pub schema: String,
    /// Blake3 of the inspected bytes (measured).
    pub artifact_digest: Attributed<String>,
    /// Inspected size in bytes (measured).
    pub artifact_bytes: Attributed<u64>,
    /// Container format (`png` measured, else unknown).
    pub artifact_format: Attributed<String>,
    /// IHDR width in pixels (measured), or unknown.
    pub width_px: Attributed<u32>,
    /// IHDR height in pixels (measured), or unknown.
    pub height_px: Attributed<u32>,
    /// Embedded recovery status (`recovered` or unknown).
    pub embedded_status: Attributed<String>,
    /// Text-chunk keywords recovered, list-capped.
    pub embedded_keywords: Vec<String>,
    /// Blake3 of the canonical embedded prompt graph,
    /// recomputed in this inspection (measured).
    pub prompt_graph_digest: Attributed<String>,
    /// Template workflow digest the receipt declares.
    pub workflow_digest_requested: Attributed<String>,
    /// Backend name the receipt declares.
    pub backend: Attributed<String>,
    /// Job/record id the receipt declares.
    pub job_id: Attributed<String>,
    /// Server prompt id the receipt declares.
    pub prompt_id: Attributed<String>,
    /// ComfyUI server version at generation.
    pub server_version: Attributed<String>,
    /// KSampler seed (exact JSON scalar preserved).
    pub seed: Attributed<Value>,
    /// Sampling steps.
    pub steps: Attributed<Value>,
    /// Guidance scale.
    pub cfg: Attributed<Value>,
    /// Sampler name.
    pub sampler_name: Attributed<String>,
    /// Scheduler name.
    pub scheduler: Attributed<String>,
    /// Positive prompt text, character-capped.
    pub prompt_text: Attributed<String>,
    /// Negative prompt text, character-capped.
    pub negative_text: Attributed<String>,
    /// Checkpoint/model filename.
    pub model_name: Attributed<String>,
    /// Model digest with its evidence attribution
    /// (measured fresh, `observed_historical`, declared
    /// or explicit unknown, SAI-246).
    pub model_digest: Attributed<String>,
    /// Render duration the receipt reports, milliseconds.
    pub duration_ms: Attributed<u64>,
    /// Artifact digest the receipt claims.
    pub artifact_digest_reported: Attributed<String>,
    /// Measured agreement: reported digest == inspected.
    pub artifact_digest_matches_inspected: Attributed<bool>,
    /// Measured agreement: reported size == inspected size.
    pub size_matches_inspected: Attributed<bool>,
    /// Origin references, entry- and character-capped.
    pub origin_refs: Vec<String>,
    /// Aggregate runtime-lock digest, when supplied.
    pub lock_digest: Attributed<String>,
    /// Measured agreement: receipt lock digest == lock.
    pub lock_digest_matches_receipt: Attributed<bool>,
    /// Whether a provisioning receipt was supplied.
    pub provision_present: bool,
    /// Visual-evaluation status word, separate from any
    /// approval (`not_evaluated`/`incomplete`/`evaluated`).
    pub visual_status: String,
    /// Always `false`: inspection never approves.
    pub cinematic_approval: bool,
    /// Always `false`: no regeneration-bitwise claim.
    pub bitwise_deterministic_claim: bool,
    /// Scope statement, truncated only by the budget
    /// ladder of [`ProvenanceSurfaceSummary::bounded_value`].
    pub evidence_scope: String,
    /// Fields truncated to fit the surface budget, named
    /// explicitly; empty when nothing was truncated.
    pub truncated_fields: Vec<String>,
    /// Seal of the full report this summary projects.
    pub report_digest: String,
}

impl ProvenanceSurfaceSummary {
    /// The summary as a JSON value within
    /// [`PROVENANCE_SURFACE_MAX_BYTES`] compact bytes
    /// (SAI-247): a deterministic degrade ladder — scope,
    /// list tails, then free texts — records every further
    /// truncation in `truncated_fields` and never changes a
    /// field's type, so the value always re-reads as a
    /// [`ProvenanceSurfaceSummary`].
    pub fn bounded_value(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        let byte_len = |current: &Value| {
            serde_json::to_string(current).map_or(0, |text| text.len())
        };
        let note = |value: &mut Value, field: &str| {
            if let Some(list) = value.get_mut("truncated_fields").and_then(Value::as_array_mut)
                && !list.iter().any(|seen| seen.as_str() == Some(field))
            {
                list.push(Value::String(field.to_string()));
            }
        };
        let shrink_text = |value: &mut Value, field: &str, keep: usize| {
            let mut truncated: Vec<String> = Vec::new();
            if let Some(text) = value
                .get(field)
                .and_then(|entry| entry.get("value"))
                .and_then(Value::as_str)
            {
                let bounded = bounded_text(text, keep, &mut truncated, field);
                if let Some(slot) = value
                    .get_mut(field)
                    .and_then(|entry| entry.get_mut("value"))
                {
                    *slot = Value::String(bounded);
                }
            }
            if !truncated.is_empty() {
                let name = field.to_string();
                note(value, &name);
            }
        };
        // Step 1: the scope sentence is the longest prose.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES
            && let Some(scope) = value.get("evidence_scope").and_then(Value::as_str)
        {
            let mut truncated: Vec<String> = Vec::new();
            let bounded = bounded_text(scope, 200, &mut truncated, "evidence_scope");
            if let Some(slot) = value.get_mut("evidence_scope") {
                *slot = Value::String(bounded);
            }
            if !truncated.is_empty() {
                note(&mut value, "evidence_scope");
            }
        }
        // Step 2: list tails.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES {
            for field in ["origin_refs", "embedded_keywords"] {
                if let Some(list) = value.get(field).and_then(Value::as_array)
                    && list.len() > 4
                {
                    value[field] = json_list(&list[..4]);
                    note(&mut value, field);
                }
            }
        }
        // Step 3: free texts, tighter.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES {
            shrink_text(&mut value, "prompt_text", 128);
            shrink_text(&mut value, "negative_text", 128);
        }
        // Step 4: last resort — empty lists and scope, texts
        // at 64 characters. Field count and types stay.
        if byte_len(&value) > PROVENANCE_SURFACE_MAX_BYTES {
            value["origin_refs"] = json_list(&[]);
            value["embedded_keywords"] = json_list(&[]);
            note(&mut value, "origin_refs");
            note(&mut value, "embedded_keywords");
            if let Some(slot) = value.get_mut("evidence_scope") {
                *slot = Value::String("...".to_string());
            }
            note(&mut value, "evidence_scope");
            shrink_text(&mut value, "prompt_text", 64);
            shrink_text(&mut value, "negative_text", 64);
        }
        value
    }
}

fn json_list(items: &[Value]) -> Value {
    Value::Array(items.to_vec())
}

/// Bounds one text to `max_chars` characters (SAI-247),
/// recording `field` in `truncated` when anything was cut.
/// The bound is character-based, never byte-splitting.
fn bounded_text(
    text: &str,
    max_chars: usize,
    truncated: &mut Vec<String>,
    field: &str,
) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if !truncated.iter().any(|seen| seen == field) {
        truncated.push(field.to_string());
    }
    if max_chars <= 3 {
        return "...".chars().take(max_chars).collect();
    }
    let keep: String = text.chars().take(max_chars - 3).collect();
    format!("{keep}...")
}

/// Bounds one attributed JSON scalar for the summary
/// (SAI-247): strings cap by characters; arrays/objects
/// travel as their bounded canonical text, named in
/// `truncated`; numbers, booleans and null pass verbatim.
fn bounded_json_scalar(
    value: &Value,
    field: &str,
    truncated: &mut Vec<String>,
) -> Value {
    match value {
        Value::String(text) => {
            Value::String(bounded_text(text, PROVENANCE_SURFACE_TEXT_CHARS, truncated, field))
        }
        Value::Array(_) | Value::Object(_) => {
            let wire = serde_json::to_string(value).unwrap_or_default();
            Value::String(bounded_text(
                &wire,
                PROVENANCE_SURFACE_TEXT_CHARS,
                truncated,
                field,
            ))
        }
        other => other.clone(),
    }
}

fn bound_attributed_json(
    attributed: &Attributed<Value>,
    field: &str,
    truncated: &mut Vec<String>,
) -> Attributed<Value> {
    match &attributed.value {
        Some(value) => Attributed {
            status: attributed.status.clone(),
            value: Some(bounded_json_scalar(value, field, truncated)),
            source: attributed.source.clone(),
        },
        None => attributed.clone(),
    }
}

fn bound_attributed_text(
    attributed: &Attributed<String>,
    field: &str,
    truncated: &mut Vec<String>,
) -> Attributed<String> {
    match &attributed.value {
        Some(value) => Attributed {
            status: attributed.status.clone(),
            value: Some(bounded_text(
                value,
                PROVENANCE_SURFACE_TEXT_CHARS,
                truncated,
                field,
            )),
            source: attributed.source.clone(),
        },
        None => attributed.clone(),
    }
}

fn bound_refs(refs: &[String], truncated: &mut Vec<String>) -> Vec<String> {
    if refs.len() > PROVENANCE_SURFACE_LIST_MAX
        && !truncated.iter().any(|seen| seen == "origin_refs")
    {
        truncated.push("origin_refs".to_string());
    }
    refs.iter()
        .take(PROVENANCE_SURFACE_LIST_MAX)
        .map(|entry| bounded_text(entry, 128, truncated, "origin_refs"))
        .collect()
}

impl ProvenanceReport {
    /// The bounded surface summary of this report
    /// (SAI-247): attribution-preserving, path-free and
    /// graph-free. Two inspections of the same bytes with
    /// the same receipts project the same summary on every
    /// surface, which is what the equivalence legs compare.
    pub fn surface_summary(&self) -> ProvenanceSurfaceSummary {
        let mut truncated: Vec<String> = Vec::new();
        if self.embedded.keywords.len() > PROVENANCE_SURFACE_LIST_MAX {
            truncated.push("embedded_keywords".to_string());
        }
        ProvenanceSurfaceSummary {
            schema: PROVENANCE_SURFACE_SCHEMA.to_string(),
            artifact_digest: self.artifact_digest.clone(),
            artifact_bytes: self.artifact_bytes.clone(),
            artifact_format: self.artifact_format.clone(),
            width_px: self.width_px.clone(),
            height_px: self.height_px.clone(),
            embedded_status: self.embedded.status.clone(),
            embedded_keywords: self
                .embedded
                .keywords
                .iter()
                .take(PROVENANCE_SURFACE_LIST_MAX)
                .cloned()
                .collect(),
            prompt_graph_digest: self.embedded.prompt_graph_digest.clone(),
            workflow_digest_requested: self.generation.workflow_digest_requested.clone(),
            backend: self.generation.backend.clone(),
            job_id: self.generation.job_id.clone(),
            prompt_id: self.generation.prompt_id.clone(),
            server_version: self.generation.server_version.clone(),
            seed: bound_attributed_json(&self.generation.seed, "seed", &mut truncated),
            steps: bound_attributed_json(&self.generation.steps, "steps", &mut truncated),
            cfg: bound_attributed_json(&self.generation.cfg, "cfg", &mut truncated),
            sampler_name: self.generation.sampler_name.clone(),
            scheduler: self.generation.scheduler.clone(),
            prompt_text: bound_attributed_text(
                &self.generation.prompt_text,
                "prompt_text",
                &mut truncated,
            ),
            negative_text: bound_attributed_text(
                &self.generation.negative_text,
                "negative_text",
                &mut truncated,
            ),
            model_name: self.generation.model_name.clone(),
            model_digest: self.generation.model_digest.clone(),
            duration_ms: self.generation.duration_ms.clone(),
            artifact_digest_reported: self.generation.artifact_digest_reported.clone(),
            artifact_digest_matches_inspected: self
                .generation
                .artifact_digest_matches_inspected
                .clone(),
            size_matches_inspected: self.generation.size_matches_inspected.clone(),
            origin_refs: bound_refs(&self.generation.origin_refs, &mut truncated),
            lock_digest: self.runtime.lock_digest.clone(),
            lock_digest_matches_receipt: self.runtime.lock_digest_matches_receipt.clone(),
            provision_present: self.runtime.provision.present,
            visual_status: self.visual_evaluation.status.clone(),
            cinematic_approval: self.cinematic_approval,
            bitwise_deterministic_claim: self.bitwise_deterministic_claim,
            evidence_scope: self.evidence_scope.clone(),
            truncated_fields: truncated,
            report_digest: self.report_digest.clone(),
        }
    }
}

/// Whether `reference` has the exact shape of a minted
/// artifact reference (SAI-247): 64 lowercase hex chars —
/// a Blake3 digest. Anything path-like, empty or otherwise
/// shaped was never granted and reads foreign, never as a
/// filesystem request.
pub fn is_digest_reference(reference: &str) -> bool {
    reference.len() == 64
        && reference
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The Blake3 digest of the host-fixed artifact file,
/// bounded by [`MAX_ARTIFACT_BYTES`] (SAI-247): the digest
/// a session fixes at grant time and later references must
/// match. Unreadable or over-cap files refuse with
/// [`PROV_ARTIFACT_UNREADABLE`].
pub fn fixed_artifact_digest(path: &Path) -> ProvenanceResult<String> {
    let mut file = fs::File::open(path).map_err(|e| {
        ProvenanceError::new(
            PROV_ARTIFACT_UNREADABLE,
            format!("cannot read artifact {}: {e}", path.display()),
            Some("artifact"),
        )
    })?;
    let mut bytes = Vec::new();
    Read::take(
        &mut file,
        u64::try_from(MAX_ARTIFACT_BYTES.saturating_add(1)).unwrap_or(u64::MAX),
    )
    .read_to_end(&mut bytes)
    .map_err(|e| {
        ProvenanceError::new(
            PROV_ARTIFACT_UNREADABLE,
            format!("cannot read artifact {}: {e}", path.display()),
            Some("artifact"),
        )
    })?;
    if bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(ProvenanceError::new(
            PROV_ARTIFACT_UNREADABLE,
            format!(
                "artifact is over the {MAX_ARTIFACT_BYTES}-byte inspection cap"
            ),
            Some("artifact"),
        ));
    }
    Ok(blake3_hex(&bytes))
}

/// Bounded echo of a client-supplied reference for error
/// messages (SAI-247): the full string never travels back.
fn reference_echo(reference: &str) -> String {
    if reference.chars().count() <= 72 {
        reference.to_string()
    } else {
        let head: String = reference.chars().take(64).collect();
        format!("{head}...")
    }
}

/// The granted-surface inspection (SAI-247): inspects the
/// one host-fixed artifact (and its host-fixed generation
/// receipt, when any) only when `reference` is exactly
/// the digest fixed for this session. The client names a
/// digest, never a path — the path is host state
/// (`artifact_path`), so a path-like reference is foreign
/// by construction. Stable refusals, mutating nothing:
///
/// - [`PROV_UNAVAILABLE`]: no artifact was fixed
///   (`fixed_digest` is `None`), or the fixed file is no
///   longer readable;
/// - [`PROV_FOREIGN_REFERENCE`]: `reference` is not the
///   fixed digest (foreign, malformed or path-like);
/// - [`PROV_STALE_REFERENCE`]: the reference matched the
///   fixed digest but the bytes moved since, or
///   `expected_digest` disagrees with the freshly
///   measured digest.
///
/// On success the bounded [`ProvenanceSurfaceSummary`] of
/// the fresh inspection is returned; the full report stays
/// on the library/CLI surfaces.
pub fn inspect_granted_artifact(
    fixed_digest: Option<&str>,
    artifact_path: &Path,
    receipt_path: Option<&Path>,
    reference: &str,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    let Some(fixed) = fixed_digest else {
        return Err(ProvenanceError::new(
            PROV_UNAVAILABLE,
            "no provenance artifact is fixed for this session; \
             the host fixes one with --provenance (MCP) or the media \
             binding (Code Mode) before inspection is granted"
                .to_string(),
            Some("reference"),
        ));
    };
    if !is_digest_reference(reference) || reference != fixed {
        return Err(ProvenanceError::new(
            PROV_FOREIGN_REFERENCE,
            format!(
                "reference `{}` is not the host-fixed artifact digest of this session; \
                 only the granted artifact may be inspected and no path is accepted",
                reference_echo(reference)
            ),
            Some("reference"),
        ));
    }
    let receipt = match receipt_path {
        Some(path) => Some(load_generation_receipt(path)?),
        None => None,
    };
    // SAI-255 review: the reference matched the fixed
    // digest above, so the pinned-digest core publishes
    // exactly the SAI-247 inspection.
    inspect_pinned_digest(fixed, artifact_path, receipt, expected_digest)
}

/// The pinned-digest inspection core (SAI-255 review):
/// inspects the artifact at a host-resolved path only
/// when its freshly measured digest equals the digest
/// pinned by the granting reference (a fixed candidate,
/// a job handle or a sealed candidate record), with the
/// already-parsed generation receipt shaping attribution.
/// Unreadable bytes are unavailable; moved bytes and a
/// mismatched `expected_digest` are stale; nothing is
/// published on refusal and nothing mutates.
fn inspect_pinned_digest(
    pinned_digest: &str,
    artifact_path: &Path,
    receipt: Option<GenerationReceipt>,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    let mut inputs = InspectionInputs::default();
    inputs.receipt = receipt;
    let report = inspect_artifact(artifact_path, &inputs).map_err(|e| {
        if e.code == PROV_ARTIFACT_UNREADABLE {
            ProvenanceError::new(
                PROV_UNAVAILABLE,
                "the granted provenance artifact is not available to read; \
                 nothing was inspected",
                Some("artifact"),
            )
        } else {
            e
        }
    })?;
    let measured = report
        .artifact_digest
        .value
        .clone()
        .unwrap_or_default();
    if measured != pinned_digest {
        return Err(ProvenanceError::new(
            PROV_STALE_REFERENCE,
            format!(
                "the artifact bytes measured `{}` in this inspection, which does not \
                 match the pinned digest `{}`; the reference is stale and nothing is published",
                reference_echo(&measured),
                reference_echo(pinned_digest)
            ),
            Some("reference"),
        ));
    }
    if let Some(expected) = expected_digest
        && expected != measured.as_str()
    {
        return Err(ProvenanceError::new(
            PROV_STALE_REFERENCE,
            format!(
                "expected_digest `{}` disagrees with the freshly measured digest `{}`; \
                 the reference is stale and nothing is published",
                reference_echo(expected),
                reference_echo(&measured)
            ),
            Some("expected_digest"),
        ));
    }
    Ok(report.surface_summary())
}

/// One host-fixed provenance candidate of a granted
/// session (SAI-255): an artifact file, its optional
/// host-fixed generation receipt, and the Blake3 digest
/// pinned when the host fixed it. The paths are host state
/// and never cross to the client; the digest is the only
/// reference a granted call may present for this candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantedProvenanceCandidate {
    /// Blake3 digest pinned at fix time (64 lowercase hex).
    pub digest: String,
    /// Host-fixed artifact path (never client-supplied).
    pub artifact_path: PathBuf,
    /// Host-fixed generation receipt beside the artifact.
    pub receipt_path: Option<PathBuf>,
}

/// Fixes one granted candidate (SAI-255): computes the
/// pinned digest over the artifact bytes now, bounded by
/// [`MAX_ARTIFACT_BYTES`] through
/// [`fixed_artifact_digest`]. An unreadable or over-cap
/// file refuses with [`PROV_ARTIFACT_UNREADABLE`] before
/// any session grants inspection over it.
pub fn granted_candidate(
    artifact_path: impl Into<PathBuf>,
    receipt_path: Option<impl Into<PathBuf>>,
) -> ProvenanceResult<GrantedProvenanceCandidate> {
    let artifact_path = artifact_path.into();
    Ok(GrantedProvenanceCandidate {
        digest: fixed_artifact_digest(&artifact_path)?,
        artifact_path,
        receipt_path: receipt_path.map(Into::into),
    })
}

/// The granted multi-candidate inspection (SAI-255):
/// resolves `reference` against the candidates the host
/// fixed for the current session and inspects only the
/// matching one, through the same per-candidate seam as
/// SAI-247 ([`inspect_granted_artifact`]). Stable
/// refusals, mutating nothing:
///
/// - [`PROV_UNAVAILABLE`]: no candidate is fixed for this
///   session, or the matched candidate's file is gone;
/// - [`PROV_FOREIGN_REFERENCE`]: `reference` is not a
///   digest-shaped value, or matches no fixed candidate —
///   a digest of another session or project is foreign
///   here and reveals nothing about it;
/// - [`PROV_STALE_REFERENCE`]: the candidate's bytes moved
///   since its digest was pinned, or `expected_digest`
///   disagrees with the freshly measured digest.
///
/// On success the bounded [`ProvenanceSurfaceSummary`] of
/// that one candidate is returned; a session may repeat
/// the call per candidate without reconfiguring.
pub fn inspect_granted_candidate(
    candidates: &[GrantedProvenanceCandidate],
    reference: &str,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    if candidates.is_empty() {
        return Err(ProvenanceError::new(
            PROV_UNAVAILABLE,
            "no provenance candidate is fixed for this session; \
             the host fixes candidates before inspection is granted"
                .to_string(),
            Some("reference"),
        ));
    }
    if !is_digest_reference(reference) {
        return Err(ProvenanceError::new(
            PROV_FOREIGN_REFERENCE,
            format!(
                "reference `{}` is not a Blake3 digest reference; \
                 only a digest emitted for a host-fixed candidate of this \
                 session may be inspected and no path is accepted",
                reference_echo(reference)
            ),
            Some("reference"),
        ));
    }
    let Some(candidate) = candidates.iter().find(|entry| entry.digest == reference) else {
        return Err(ProvenanceError::new(
            PROV_FOREIGN_REFERENCE,
            format!(
                "reference `{}` is not one of the host-fixed candidate \
                 digests of this session; only granted candidates may be \
                 inspected and no path is accepted",
                reference_echo(reference)
            ),
            Some("reference"),
        ));
    };
    inspect_granted_artifact(
        Some(&candidate.digest),
        &candidate.artifact_path,
        candidate.receipt_path.as_deref(),
        reference,
        expected_digest,
    )
}

/// One granted provenance reference (SAI-255 review), in
/// the only shapes the stores already emit:
///
/// - a bare Blake3 digest ([`GrantedReference::Digest`]):
///   a host-fixed candidate of this session (SAI-247/255);
/// - `job:<job_id>:<digest>` ([`GrantedReference::Job`]):
///   the job store handle binding (job id plus the digest
///   pinned in its [`crate::jobs::ArtifactHandle`]);
/// - `candidate:<candidate_id>` ([`GrantedReference::Candidate`]):
///   the sealed rehearsal-exchange candidate identifier.
///
/// Anything else — path-like included — parses to `None`
/// and refuses foreign at dispatch; no shape carries a
/// filesystem path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrantedReference {
    /// Bare digest of a host-fixed candidate.
    Digest(String),
    /// Job-store reference: record id plus handle digest.
    Job {
        /// Job record id (`job-…` or a `-gN` generation).
        job_id: String,
        /// Digest the caller binds from the emitted handle.
        digest: String,
    },
    /// Rehearsal candidate identifier (64 lowercase hex).
    Candidate(String),
}

/// Parses one granted provenance reference (SAI-255
/// review; see [`GrantedReference`]). Malformed values —
/// empty, path-like, wrong digest shape, identifiers with
/// whitespace, controls or path separators — return
/// `None` and read foreign, never as a filesystem request.
pub fn parse_granted_reference(reference: &str) -> Option<GrantedReference> {
    if is_digest_reference(reference) {
        return Some(GrantedReference::Digest(reference.to_string()));
    }
    if let Some(rest) = reference.strip_prefix("job:") {
        let (job_id, digest) = rest.rsplit_once(':')?;
        let valid_id = !job_id.is_empty()
            && job_id.len() <= 128
            && job_id
                .chars()
                .all(|c| !c.is_whitespace() && !c.is_control() && c != '/' && c != '\\' && c != ':');
        if valid_id && is_digest_reference(digest) {
            return Some(GrantedReference::Job {
                job_id: job_id.to_string(),
                digest: digest.to_string(),
            });
        }
        return None;
    }
    if let Some(rest) = reference.strip_prefix("candidate:") {
        if is_digest_reference(rest) {
            return Some(GrantedReference::Candidate(rest.to_string()));
        }
        return None;
    }
    None
}

/// Bounds every artifact byte read through a resolved
/// store reference inside one of its host-fixed roots
/// (SAI-255 review): the candidate's declared reference
/// must be relative and its canonical destination must
/// stay under the canonical store root. Returns the
/// resolved path, or `None` when no base contains it.
fn resolve_inside_store(reference: &str, bases: &[&Path]) -> Option<PathBuf> {
    let relative = Path::new(reference);
    if relative.is_absolute() {
        return None;
    }
    for base in bases {
        let Ok(canonical_base) = fs::canonicalize(base) else {
            continue;
        };
        let Ok(canonical) = fs::canonicalize(base.join(relative)) else {
            continue;
        };
        if canonical.starts_with(&canonical_base) && canonical.is_file() {
            return Some(canonical);
        }
    }
    None
}

/// Resolves one job-store reference (SAI-255 review):
/// `job:<job_id>:<digest>` against the host's job store
/// under the session's job grant. The digest in the
/// reference must equal the digest pinned in the job's
/// published handle, and
/// [`crate::jobs::JobStore::open_artifact`] re-verifies
/// project, owner grant, handle currency, expiry and
/// bytes before the inspection reads them. The receipt
/// shaping the summary comes from the handle and status
/// view (backend, job/base ids, project, seed when the
/// intention bound one, artifact digest and size); facts
/// a job publication never carried stay `unknown` per
/// field. Refusals keep the stable provenance codes and
/// mutate nothing: unknown job, another project's or
/// owner's job reads foreign; a superseded or expired
/// handle or a digest disagreement reads stale; a
/// deleted artifact reads unavailable.
pub fn inspect_job_reference(
    store: &crate::jobs::JobStore,
    grant: &crate::jobs::JobGrant,
    today: &str,
    job_id: &str,
    reference_digest: &str,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    use crate::jobs::{DIGEST_MISMATCH, HANDLE_EXPIRED, HANDLE_INVALID, JOB_NOT_FOUND};
    let foreign = |message: String| {
        ProvenanceError::new(PROV_FOREIGN_REFERENCE, message, Some("reference"))
    };
    let view = store.status(job_id, grant).map_err(|e| match e.code {
        JOB_NOT_FOUND | crate::jobs::PERMISSION_DENIED | crate::jobs::PROJECT_MISMATCH => {
            foreign(format!(
                "reference names no job artifact granted to this session; \
                 only jobs of this session's store project and owner may be inspected"
            ))
        }
        _ => ProvenanceError::new(
            PROV_UNAVAILABLE,
            format!("the job store cannot answer for this reference ({})", e.code),
            Some("reference"),
        ),
    })?;
    let Some(handle) = view.artifact.clone() else {
        return Err(ProvenanceError::new(
            PROV_STALE_REFERENCE,
            format!(
                "job `{job_id}` has no published artifact handle; \
                 the reference is stale and nothing is published"
            ),
            Some("reference"),
        ));
    };
    if handle.blake3_hex != reference_digest {
        return Err(ProvenanceError::new(
            PROV_STALE_REFERENCE,
            format!(
                "reference digest `{}` disagrees with the digest pinned in the job \
                 handle `{}`; the reference is stale and nothing is published",
                reference_echo(reference_digest),
                reference_echo(&handle.blake3_hex)
            ),
            Some("reference"),
        ));
    }
    let path = store.open_artifact(&handle, grant, today).map_err(|e| match e.code {
        JOB_NOT_FOUND | crate::jobs::PERMISSION_DENIED | crate::jobs::PROJECT_MISMATCH => {
            foreign(
                "reference names no job artifact granted to this session; \
                 only jobs of this session's store project and owner may be inspected"
                    .to_string(),
            )
        }
        HANDLE_INVALID | HANDLE_EXPIRED => ProvenanceError::new(
            PROV_STALE_REFERENCE,
            format!(
                "the job handle no longer resolves as current ({})",
                e.code
            ),
            Some("reference"),
        ),
        DIGEST_MISMATCH => {
            let resolved = store
                .ledger_path()
                .parent()
                .map(|dir| dir.join(&handle.path))
                .unwrap_or_default();
            if resolved.is_file() {
                ProvenanceError::new(
                    PROV_STALE_REFERENCE,
                    "the job artifact bytes no longer match the digest pinned \
                     in its handle; the reference is stale and nothing is published"
                        .to_string(),
                    Some("reference"),
                )
            } else {
                ProvenanceError::new(
                    PROV_UNAVAILABLE,
                    "the job artifact is not available to read; nothing was inspected"
                        .to_string(),
                    Some("artifact"),
                )
            }
        }
        _ => ProvenanceError::new(
            PROV_UNAVAILABLE,
            format!("the job store cannot answer for this reference ({})", e.code),
            Some("reference"),
        ),
    })?;
    let receipt = GenerationReceipt {
        job_id: Some(handle.job_id.clone()),
        base_id: Some(handle.base_id.clone()),
        backend: Some(view.backend.clone()),
        project_id: Some(handle.project_id.clone()),
        seed: view.input.seed.map(|seed| serde_json::json!(seed.get())),
        artifact_digest: Some(handle.blake3_hex.clone()),
        size_bytes: Some(handle.size_bytes),
        ..GenerationReceipt::default()
    };
    inspect_pinned_digest(
        &handle.blake3_hex,
        &path,
        Some(receipt),
        expected_digest,
    )
}

/// Resolves one rehearsal candidate reference (SAI-255
/// review): `candidate:<candidate_id>` loads the sealed
/// record from the host-fixed candidate store (re-verifying
/// its digests), then resolves the artifact reference the
/// record declares inside the candidate store itself or
/// the host-fixed job store directory — never a
/// client-named path — and inspects the bytes only when
/// they still measure the record's pinned artifact
/// digest. The candidate record, through the usual
/// receipt parser, shapes attribution (backend, pack,
/// shot, source revision, artifact digest; generation
/// facts the candidate never carried stay `unknown`).
/// Refusals keep the stable provenance codes and mutate
/// nothing: an unknown candidate id is foreign, a record
/// that no longer re-verifies is stale, and a record
/// whose bytes are in no host-fixed store (for example a
/// labelled fake reference) is unavailable.
pub fn inspect_candidate_reference(
    candidate_store: &Path,
    job_store_dir: Option<&Path>,
    candidate_id: &str,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    use crate::rehearsal_exchange::{CANDIDATE_CORRUPT, CANDIDATE_NOT_FOUND};
    if !is_digest_reference(candidate_id) {
        return Err(ProvenanceError::new(
            PROV_FOREIGN_REFERENCE,
            format!(
                "reference `{}` is not a candidate identifier; \
                 only a candidate granted to this session may be inspected",
                reference_echo(candidate_id)
            ),
            Some("reference"),
        ));
    }
    let candidate =
        crate::rehearsal_exchange::load_candidate(candidate_store, candidate_id).map_err(|e| {
            match e.code {
                CANDIDATE_NOT_FOUND => ProvenanceError::new(
                    PROV_FOREIGN_REFERENCE,
                    format!(
                        "reference names no candidate granted to this session; \
                         only candidates of this session's fixed store may be inspected"
                    ),
                    Some("reference"),
                ),
                CANDIDATE_CORRUPT => ProvenanceError::new(
                    PROV_STALE_REFERENCE,
                    "the candidate record no longer re-verifies; \
                     the reference is stale and nothing is published"
                        .to_string(),
                    Some("reference"),
                ),
                _ => ProvenanceError::new(
                    PROV_UNAVAILABLE,
                    format!(
                        "the candidate store cannot answer for this reference ({})",
                        e.code
                    ),
                    Some("reference"),
                ),
            }
        })?;
    let mut bases: Vec<&Path> = vec![candidate_store];
    if let Some(dir) = job_store_dir {
        bases.push(dir);
    }
    let Some(path) = resolve_inside_store(&candidate.reference, &bases) else {
        return Err(ProvenanceError::new(
            PROV_UNAVAILABLE,
            format!(
                "candidate `{}` is granted, but its artifact bytes are not present \
                 in any host-fixed store of this session; nothing was inspected",
                reference_echo(candidate_id)
            ),
            Some("artifact"),
        ));
    };
    let receipt = serde_json::to_vec(&candidate)
        .ok()
        .and_then(|bytes| parse_generation_receipt(&bytes).ok());
    inspect_pinned_digest(
        &candidate.artifact_digest,
        &path,
        receipt,
        expected_digest,
    )
}

/// The stores one granted session may resolve references
/// against (SAI-255 review): the host-fixed artifact set
/// (SAI-247/255), the host's job store under the session
/// job grant with its injected date, and the host-fixed
/// rehearsal candidate store (with the job store
/// directory as a second base for candidate artifact
/// references). Every field is host state; clients
/// present only emitted references.
#[derive(Clone, Copy)]
pub struct GrantedProvenanceStores<'a> {
    /// Host-fixed candidates by pinned digest.
    pub fixed: &'a [GrantedProvenanceCandidate],
    /// Job store, session grant and injected date.
    pub jobs: Option<(&'a crate::jobs::JobStore, &'a crate::jobs::JobGrant, &'a str)>,
    /// Host-fixed rehearsal candidate store directory.
    pub candidate_store: Option<&'a Path>,
    /// Job store directory base for candidate references.
    pub candidate_job_base: Option<&'a Path>,
}

impl GrantedProvenanceStores<'_> {
    /// Whether any route is fixed for this session.
    pub fn any_route(&self) -> bool {
        !self.fixed.is_empty()
            || self.jobs.is_some()
            || self.candidate_store.is_some()
    }
}

/// The one granted dispatch (SAI-255 review): parses the
/// reference with [`parse_granted_reference`] and resolves
/// it against the session's fixed candidates and/or
/// host-fixed stores under the current grant, per
/// [`inspect_granted_candidate`], [`inspect_job_reference`]
/// and [`inspect_candidate_reference`]. A reference form
/// whose store this session never fixed reads
/// unavailable; a session with no route at all reads
/// unavailable for every form; anything unparseable or
/// naming another session's content reads foreign.
pub fn inspect_granted_reference(
    stores: &GrantedProvenanceStores<'_>,
    reference: &str,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    let Some(parsed) = parse_granted_reference(reference) else {
        return Err(ProvenanceError::new(
            PROV_FOREIGN_REFERENCE,
            format!(
                "reference `{}` is not a granted provenance reference of this \
                 session; only emitted digests, job handles and candidate ids \
                 may be inspected and no path is accepted",
                reference_echo(reference)
            ),
            Some("reference"),
        ));
    };
    if !stores.any_route() {
        return Err(ProvenanceError::new(
            PROV_UNAVAILABLE,
            "no provenance candidate or store is fixed for this session; \
             the host fixes candidates or stores before inspection is granted"
                .to_string(),
            Some("reference"),
        ));
    }
    match parsed {
        GrantedReference::Digest(digest) => {
            if stores.fixed.is_empty() {
                return Err(ProvenanceError::new(
                    PROV_FOREIGN_REFERENCE,
                    format!(
                        "reference `{}` is not one of the host-fixed candidate \
                         digests of this session; digest references address \
                         the fixed set only",
                        reference_echo(&digest)
                    ),
                    Some("reference"),
                ));
            }
            inspect_granted_candidate(stores.fixed, &digest, expected_digest)
        }
        GrantedReference::Job { job_id, digest } => match stores.jobs {
            Some((store, grant, today)) => {
                inspect_job_reference(store, grant, today, &job_id, &digest, expected_digest)
            }
            None => Err(ProvenanceError::new(
                PROV_UNAVAILABLE,
                "no job store is fixed for this session; \
                 job references cannot resolve here",
                Some("reference"),
            )),
        },
        GrantedReference::Candidate(candidate_id) => match stores.candidate_store {
            Some(dir) => inspect_candidate_reference(
                dir,
                stores.candidate_job_base,
                &candidate_id,
                expected_digest,
            ),
            None => Err(ProvenanceError::new(
                PROV_UNAVAILABLE,
                "no rehearsal candidate store is fixed for this session; \
                 candidate references cannot resolve here",
                Some("reference"),
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_deps::{
        ComfyRuntimeLock, LockEnvironment, LockModel, LockNodePack, NativeLockRef,
    };
    use crate::media_install::{CheckpointObservation, ComfyInstallReceipt, InstallCounters};

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = crc32_ieee(kind, 0);
        crc = crc32_ieee(data, crc);
        out.extend_from_slice(&crc.to_be_bytes());
        out
    }

    fn png_with_texts(texts: &[(&str, &str)], width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        bytes.extend(chunk(b"IHDR", &ihdr));
        for (keyword, value) in texts {
            let mut data = keyword.as_bytes().to_vec();
            data.push(0);
            data.extend_from_slice(value.as_bytes());
            bytes.extend(chunk(b"tEXt", &data));
        }
        bytes.extend(chunk(b"IDAT", &[1, 2, 3, 4]));
        bytes.extend(chunk(b"IEND", &[]));
        bytes
    }

    fn prompt_graph_json() -> String {
        serde_json::json!({
            "3": {"class_type": "KSampler", "inputs": {
                "seed": 18446744073709551615u64, "steps": 12, "cfg": 7.0,
                "sampler_name": "euler", "scheduler": "normal",
                "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0],
                "latent_image": ["5", 0]}},
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "model.safetensors"}},
            "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 512, "height": 384, "batch_size": 1}},
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red cube", "clip": ["4", 1]}},
            "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}}
        })
        .to_string()
    }

    fn receipt_fixture(artifact_digest: &str, size: u64) -> GenerationReceipt {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "job_id": "job-abc123",
            "base_id": "job-abc123-base",
            "backend": "comfy-image-v1+wf-0123456789abcdef-mt-0123456789abcdef",
            "project_id": "proj-1",
            "workflow_digest": "d".repeat(64),
            "requested_workflow": {"3": {"class_type": "KSampler"}},
            "prompt_id": "prompt-1",
            "client_id": "client-1",
            "endpoint": "http://127.0.0.1:8188",
            "server_version": "0.49.3",
            "model": "model.safetensors",
            "seed": 42,
            "steps": 12,
            "cfg": 7.0,
            "duration_ms": 7392,
            "poll_count": 31,
            "pending_polls": 29,
            "adopted_existing": false,
            "server_reported_cached_nodes": ["6"],
            "artifact_digest": artifact_digest,
            "size_bytes": size,
            "runtime_lock_digest": "a".repeat(64),
            "source_revision": "e".repeat(64)
        }))
        .unwrap();
        parse_generation_receipt(&bytes).unwrap()
    }

    fn inputs_with(receipt: GenerationReceipt) -> InspectionInputs {
        InspectionInputs {
            receipt: Some(receipt),
            ..InspectionInputs::default()
        }
    }

    #[test]
    fn ac1_registers_requested_effective_versions_seed_refs_digest_and_measurements() {
        let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], 512, 384);
        let digest = blake3_hex(&bytes);
        let receipt = receipt_fixture(&digest, bytes.len() as u64);
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs_with(receipt)).unwrap();
        report.validate().unwrap();
        // Measured identity of the inspected bytes.
        assert_eq!(report.artifact_digest.status, STATUS_MEASURED);
        assert_eq!(
            report.artifact_digest.value.as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(report.artifact_bytes.value, Some(bytes.len() as u64));
        assert_eq!(report.width_px.value, Some(512));
        assert_eq!(report.height_px.value, Some(384));
        // Requested (receipt) vs effective (embedded) stay distinct.
        assert_eq!(report.generation.requested_workflow.status, STATUS_DECLARED);
        assert_eq!(
            report.generation.requested_workflow.source,
            "generation_receipt"
        );
        assert_eq!(
            report.generation.effective_workflow.source,
            "embedded_png:prompt"
        );
        assert_eq!(
            report.generation.workflow_digest_requested.value.as_deref(),
            Some("d".repeat(64).as_str())
        );
        assert_eq!(
            report.generation.server_version.value.as_deref(),
            Some("0.49.3")
        );
        // Receipt seed resolves generation; exact embedded seed stays in the graph.
        assert_eq!(report.generation.seed.value, Some(serde_json::json!(42)));
        let graph = report.embedded.prompt_graph.value.clone().unwrap();
        assert_eq!(
            graph["3"]["inputs"]["seed"],
            serde_json::json!(18446744073709551615u64)
        );
        assert_eq!(
            report.generation.model_name.value.as_deref(),
            Some("model.safetensors")
        );
        assert_eq!(
            report.generation.prompt_text.value.as_deref(),
            Some("a red cube")
        );
        // Reported measurements + measured agreements.
        assert_eq!(report.generation.duration_ms.value, Some(7392));
        assert_eq!(report.generation.poll_count.value, Some(31));
        assert_eq!(
            report.generation.artifact_digest_matches_inspected.status,
            STATUS_MEASURED
        );
        assert_eq!(
            report.generation.artifact_digest_matches_inspected.value,
            Some(true)
        );
        assert_eq!(report.generation.size_matches_inspected.value, Some(true));
        assert!(
            report
                .generation
                .origin_refs
                .contains(&"job:job-abc123".to_string())
        );
        assert!(
            report
                .generation
                .origin_refs
                .contains(&"prompt:prompt-1".to_string())
        );
        assert!(!report.bitwise_deterministic_claim);
        assert!(!report.unknowns.contains(&"generation.seed".to_string()));
    }

    #[test]
    fn ac2_recovers_embedded_metadata_and_preserves_independent_receipt() {
        let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], 512, 384);
        let digest = blake3_hex(&bytes);
        let report = inspect_artifact_bytes(
            "fixture.png",
            &bytes,
            &inputs_with(receipt_fixture(&digest, 0)),
        )
        .unwrap();
        assert_eq!(report.embedded.status.value.as_deref(), Some("recovered"));
        assert_eq!(report.embedded.keywords, vec!["prompt".to_string()]);
        assert_eq!(report.embedded.prompt_graph_digest.status, STATUS_MEASURED);
        assert!(report.embedded.prompt_graph_digest.value.unwrap().len() == 64);
        // Receipt preserved beside the recovered metadata.
        assert_eq!(
            report.generation.job_id.value.as_deref(),
            Some("job-abc123")
        );
        assert_eq!(
            report.generation.server_version.source,
            "generation_receipt"
        );
        // zTXt recovery: zlib payload produced offline (python zlib.compress
        // of b'{"seed": 7}') exercised through the bounded inflate.
        let zlib_payload: [u8; 19] = [
            120, 156, 171, 86, 42, 78, 77, 77, 81, 178, 82, 48, 175, 5, 0, 21, 211, 3, 111,
        ];
        let mut zdata = b"prompt\0".to_vec();
        zdata.push(0);
        zdata.extend_from_slice(&zlib_payload);
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend(chunk(b"zTXt", &zdata));
        png.extend(chunk(b"IEND", &[]));
        let recovery = recover_png_text(&png);
        assert_eq!(recovery.texts.len(), 1);
        assert_eq!(recovery.texts[0].keyword, "prompt");
        assert_eq!(recovery.texts[0].value, "{\"seed\": 7}");
        // iTXt uncompressed recovery beside it.
        let mut idata = b"workflow\0".to_vec();
        idata.extend_from_slice(&[0, 0]);
        idata.extend_from_slice(b"en\0\0{\"nodes\": []}");
        let mut png2 = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png2.extend(chunk(b"iTXt", &idata));
        png2.extend(chunk(b"IEND", &[]));
        let report2 =
            inspect_artifact_bytes("itxt.png", &png2, &InspectionInputs::default()).unwrap();
        assert_eq!(report2.embedded.keywords, vec!["workflow".to_string()]);
        assert!(report2.embedded.workflow.is_known());
    }

    #[test]
    fn ac3_stripped_metadata_unknown_model_hash_and_incomplete_visual() {
        // Stripped: no text chunks at all.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.visual = VisualEvaluationInput {
            status: "incomplete".to_string(),
            detail: Some("only the thumbnail was looked at".to_string()),
            evaluator: None,
        };
        inputs.runtime_lock = Some(lock_fixture("declared", "unknown"));
        let report = inspect_artifact_bytes("stripped.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(report.embedded.status.status, STATUS_UNKNOWN);
        assert!(
            report
                .embedded
                .status
                .source
                .contains("no_prompt_or_workflow")
        );
        assert_eq!(report.embedded.prompt_graph.status, STATUS_UNKNOWN);
        assert_eq!(report.generation.effective_workflow.status, STATUS_UNKNOWN);
        // The independent receipt still recovers its own facts.
        assert_eq!(report.generation.seed.value, Some(serde_json::json!(42)));
        assert_eq!(
            report.generation.server_version.value.as_deref(),
            Some("0.49.3")
        );
        assert_eq!(
            report.generation.artifact_digest_matches_inspected.value,
            Some(true)
        );
        // Unknown model hash is explicit, never invented.
        assert_eq!(report.generation.model_digest.status, STATUS_UNKNOWN);
        assert_eq!(report.generation.model_digest.value, None);
        assert!(
            report
                .generation
                .model_digest
                .source
                .contains("runtime_lock:models:absent_at_capture")
        );
        assert!(
            report
                .generation
                .model_digest
                .source
                .contains("not an observed hash")
        );
        assert!(
            report
                .unknowns
                .contains(&"generation.model_digest".to_string())
        );
        // Incomplete visual evaluation: reported, never approval.
        assert_eq!(report.visual_evaluation.status, "incomplete");
        assert!(!report.cinematic_approval);
        assert!(!report.cinematically_approved());
    }

    #[test]
    fn ac4_inspection_never_approves_even_when_evaluated() {
        let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], 512, 384);
        let inputs = InspectionInputs {
            visual: VisualEvaluationInput {
                status: "evaluated".to_string(),
                detail: Some("looked at full size".to_string()),
                evaluator: Some("director".to_string()),
            },
            ..InspectionInputs::default()
        };
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        assert_eq!(report.visual_evaluation.status, "evaluated");
        assert!(!report.cinematic_approval);
        assert!(!report.cinematically_approved());
        // A tampered approval flag — even resealed — is refused.
        let mut tampered = report.clone();
        tampered.cinematic_approval = true;
        tampered.report_digest = tampered.compute_digest();
        let err = tampered.validate().unwrap_err();
        assert_eq!(err.code, PROV_REPORT_INVALID);
        // Invalid visual status refuses at inspection.
        let bad = InspectionInputs {
            visual: VisualEvaluationInput {
                status: "approved".to_string(),
                detail: None,
                evaluator: None,
            },
            ..InspectionInputs::default()
        };
        let err = inspect_artifact_bytes("x.png", &bytes, &bad).unwrap_err();
        assert_eq!(err.code, PROV_VISUAL_INVALID);
    }

    fn lock_fixture(model_status: &str, model_digest: &str) -> ComfyRuntimeLock {
        ComfyRuntimeLock {
            schema: "saiakera.comfy-runtime-lock.v1".to_string(),
            plan_digest: "f".repeat(64),
            lock_digest: "a".repeat(64),
            native_lock: NativeLockRef {
                tool: "uv".to_string(),
                tool_version: "0.9.0".to_string(),
                digest_blake3: "b".repeat(64),
                requires_python: ">=3.12".to_string(),
                package_count: 3,
            },
            wheels: Vec::new(),
            node_packs: vec![LockNodePack {
                pack: "comfyui-manager".to_string(),
                state: "installed".to_string(),
                hash: "unknown".to_string(),
                version: None,
                status: "observed".to_string(),
            }],
            models: vec![LockModel {
                name: "model.safetensors".to_string(),
                digest: model_digest.to_string(),
                digest_algorithm: "blake3".to_string(),
                status: model_status.to_string(),
                detail: "fixture".to_string(),
            }],
            environment: LockEnvironment {
                platform: "linux-x86_64-gnu".to_string(),
                platform_status: "observed".to_string(),
                python: "3.12.15".to_string(),
                python_status: "declared".to_string(),
                torch: "unknown".to_string(),
                torch_status: "unknown".to_string(),
            },
            license_status: "unknown".to_string(),
            sources: vec!["fixture".to_string()],
        }
    }

    fn provision_fixture() -> ComfyInstallReceipt {
        ComfyInstallReceipt {
            schema: "saiakera.comfy-install-receipt.v1".to_string(),
            plan_digest: "c".repeat(64),
            instance_id: "instance-1".to_string(),
            previous_instance_id: None,
            active: true,
            comfyui_version: "0.49.3".to_string(),
            comfyui_commit: "abc123".to_string(),
            python_version: "3.12.15".to_string(),
            torch_version: "2.14.1+cu126".to_string(),
            comfy_cli_version: "1.8.0".to_string(),
            uv_version: "0.9.0".to_string(),
            checkpoints: vec![CheckpointObservation {
                filename: "model.safetensors".to_string(),
                size_bytes: 10,
                blake3: "9".repeat(64),
            }],
            server_version: "0.49.3".to_string(),
            node_count: 42,
            catalog_revision: "e".repeat(64),
            devices: vec!["cuda:0".to_string()],
            download_budget_bytes: 1000,
            download_bytes_observed: 10,
            disk_budget_bytes: 2000,
            staged_bytes: 12345,
            provision_duration_ms: 100,
            probe_duration_ms: 50,
            counters: InstallCounters {
                comfy_cli_runs: 1,
                staging_writes: 3,
                duration_ms: 150,
                new_world_samples: 0,
            },
        }
    }

    #[test]
    fn ac5_links_generation_receipt_runtime_lock_and_provision() {
        let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], 512, 384);
        let digest = blake3_hex(&bytes);
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock_fixture("observed", &"7".repeat(64)));
        inputs.provision_receipt = Some(provision_fixture());
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        // Lock linkage: declared by the lock, matched measured vs receipt.
        assert!(report.runtime.present);
        assert_eq!(
            report.runtime.lock_digest.value.as_deref(),
            Some("a".repeat(64).as_str())
        );
        assert_eq!(report.runtime.lock_digest_matches_receipt.value, Some(true));
        assert_eq!(
            report.runtime.lock_digest_matches_receipt.status,
            STATUS_MEASURED
        );
        assert_eq!(
            report.runtime.native_lock_digest.value.as_deref(),
            Some("b".repeat(64).as_str())
        );
        // Lock-observed model digest wins as a historical
        // observation (SAI-246), never a fresh measurement;
        // the provision checkpoint disagrees (9s vs 7s), so
        // the conflict and its digest stay visible in source.
        assert_eq!(
            report.generation.model_digest.status,
            STATUS_OBSERVED_HISTORICAL
        );
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("7".repeat(64).as_str())
        );
        assert_eq!(
            report.generation.model_digest.source,
            format!(
                "runtime_lock:models:conflicts_provision_receipt:checkpoints:{}",
                "9".repeat(64)
            )
        );
        // Environment provenance distinguished per field:
        // platform was observed at lock capture, so it is a
        // historical observation (SAI-254), never measured.
        assert_eq!(report.runtime.platform.status, STATUS_OBSERVED_HISTORICAL);
        assert_eq!(
            report.runtime.platform.value.as_deref(),
            Some("linux-x86_64-gnu")
        );
        assert_eq!(
            report.runtime.platform.source,
            "runtime_lock:environment.platform"
        );
        assert_eq!(report.runtime.python.status, STATUS_DECLARED);
        assert_eq!(report.runtime.torch.status, STATUS_UNKNOWN);
        assert!(report.unknowns.contains(&"runtime.torch".to_string()));
        // Provision linkage declared by its receipt.
        assert!(report.runtime.provision.present);
        assert_eq!(
            report.runtime.provision.instance_id.value.as_deref(),
            Some("instance-1")
        );
        assert_eq!(report.runtime.provision.instance_id.status, STATUS_DECLARED);
        assert_eq!(report.runtime.provision.staged_bytes.value, Some(12345));
        // Origin refs carry the linkage.
        assert!(
            report
                .generation
                .origin_refs
                .contains(&format!("lock:{}", "a".repeat(64)))
        );
        assert!(
            report
                .generation
                .origin_refs
                .contains(&"provision_instance:instance-1".to_string())
        );
        assert!(!report.cinematic_approval);
    }

    #[test]
    fn receipt_parser_reads_jobs_and_candidate_shapes() {
        // Jobs receipt + handle nested shape.
        let bytes = serde_json::to_vec(&serde_json::json!({
            "receipt": {"job_id": "job-9", "base_id": "base-9", "project_id": "p1",
                        "blake3_hex": "a".repeat(64), "size_bytes": 99, "generation": 2},
            "artifact": {"job_id": "job-9", "blake3_hex": "a".repeat(64), "size_bytes": 99}
        }))
        .unwrap();
        let parsed = parse_generation_receipt(&bytes).unwrap();
        assert_eq!(parsed.job_id.as_deref(), Some("job-9"));
        assert_eq!(parsed.size_bytes, Some(99));
        // SAI-238 candidate receipt shape.
        let bytes = serde_json::to_vec(&serde_json::json!({
            "requested": {"source_revision": "e".repeat(64), "pack_digest": "f".repeat(64), "shot": "S01"},
            "effective": {"backend": "deterministic-fake-mock", "reference": "ref"},
            "artifact_digest": "b".repeat(64)
        }))
        .unwrap();
        let parsed = parse_generation_receipt(&bytes).unwrap();
        assert_eq!(
            parsed.source_revision.as_deref(),
            Some("e".repeat(64).as_str())
        );
        assert_eq!(parsed.shot.as_deref(), Some("S01"));
        assert_eq!(parsed.backend.as_deref(), Some("deterministic-fake-mock"));
        // Non-object receipts refuse.
        assert_eq!(
            parse_generation_receipt(b"[1,2]").unwrap_err().code,
            PROV_RECEIPT_INVALID
        );
    }

    #[test]
    fn non_png_and_oversized_inputs_stay_honest() {
        let report = inspect_artifact_bytes(
            "blob.bin",
            b"not a png at all",
            &InspectionInputs::default(),
        )
        .unwrap();
        report.validate().unwrap();
        assert_eq!(report.artifact_format.status, STATUS_UNKNOWN);
        assert_eq!(report.width_px.status, STATUS_UNKNOWN);
        assert_eq!(report.embedded.status.status, STATUS_UNKNOWN);
        assert!(report.embedded.status.source.contains("not_a_png"));
        let big = vec![0u8; MAX_ARTIFACT_BYTES + 1];
        let err =
            inspect_artifact_bytes("big.png", &big, &InspectionInputs::default()).unwrap_err();
        assert_eq!(err.code, PROV_ARTIFACT_UNREADABLE);
    }

    fn receipt_with_model_digest(digest: &str) -> GenerationReceipt {
        parse_generation_receipt(
            &serde_json::to_vec(&serde_json::json!({
                "job_id": "job-model-1",
                "backend": "comfy-image-v1",
                "model": "model.safetensors",
                "model_digest": digest
            }))
            .unwrap(),
        )
        .unwrap()
    }

    fn installed_model_fixture(name: &str, bytes: &[u8]) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("saiakera-sai246-{}-{name}", std::process::id()));
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn sai246_receipt_only_digest_is_declared_never_fresh() {
        // AC1: a receipt-only digest is a declaration, never
        // a fresh measurement of the installed bytes.
        let bytes = png_with_texts(&[], 512, 384);
        let mut inputs = inputs_with(receipt_with_model_digest(&"e".repeat(64)));
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_DECLARED);
        assert_eq!(report.generation.model_digest.source, "generation_receipt");
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("e".repeat(64).as_str())
        );
        assert!(
            !report
                .unknowns
                .contains(&"generation.model_digest".to_string())
        );
        // Caller override alone is likewise declared only.
        inputs = InspectionInputs {
            model_digest_override: Some("f".repeat(64)),
            receipt: Some(receipt_with_model_digest(&"e".repeat(64))),
            ..InspectionInputs::default()
        };
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_DECLARED);
        assert_eq!(report.generation.model_digest.source, "caller_override");
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("f".repeat(64).as_str())
        );
    }

    #[test]
    fn sai246_matching_lock_and_provision_are_historical_observed() {
        // AC2 matching: lock and provision agree; the digest
        // is their capture-time observation, source-named,
        // not recomputed in this inspection.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock_fixture("observed", &"7".repeat(64)));
        let mut provision = provision_fixture();
        provision.checkpoints[0].blake3 = "7".repeat(64);
        inputs.provision_receipt = Some(provision);
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(
            report.generation.model_digest.status,
            STATUS_OBSERVED_HISTORICAL
        );
        assert_eq!(report.generation.model_digest.source, "runtime_lock:models");
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("7".repeat(64).as_str())
        );
        // Provision alone is historical too, under its source.
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.provision_receipt = Some(provision_fixture());
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        assert_eq!(
            report.generation.model_digest.status,
            STATUS_OBSERVED_HISTORICAL
        );
        assert_eq!(
            report.generation.model_digest.source,
            "provision_receipt:checkpoints"
        );
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("9".repeat(64).as_str())
        );
    }

    #[test]
    fn sai246_lock_absent_at_capture_is_visible_beside_a_declared_digest() {
        // AC2 absent: the lock names the model but recorded
        // no observed hash at capture (absent under the model
        // directory when hashed). A receipt declaration still
        // publishes, but flagged — never a mute declared digest.
        let bytes = png_with_texts(&[], 512, 384);
        let mut inputs = inputs_with(receipt_with_model_digest(&"e".repeat(64)));
        inputs.runtime_lock = Some(lock_fixture("declared", "unknown"));
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_DECLARED);
        assert_eq!(
            report.generation.model_digest.source,
            "generation_receipt:runtime_lock:models:absent_at_capture"
        );
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("e".repeat(64).as_str())
        );
    }

    #[test]
    fn sai246_fresh_installed_bytes_match_and_change_against_the_lock() {
        // AC2 matching/changed with a current measurement:
        // supplied installed bytes are rehashed here.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let installed = installed_model_fixture("fresh-match", b"installed model bytes");
        let fresh_hex = blake3_hex(b"installed model bytes");
        // Matching the lock observation: measured, matches named.
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock_fixture("observed", &fresh_hex));
        inputs.installed_model_path = Some(installed.clone());
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_MEASURED);
        assert_eq!(
            report.generation.model_digest.source,
            "installed_model_bytes:matches_runtime_lock:models"
        );
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some(fresh_hex.as_str())
        );
        // Changed since the lock: the fresh digest publishes
        // measured and the historical digest stays in source.
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock_fixture("observed", &"7".repeat(64)));
        inputs.installed_model_path = Some(installed.clone());
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_MEASURED);
        assert_eq!(
            report.generation.model_digest.source,
            format!(
                "installed_model_bytes:changed_since_runtime_lock:models:{}",
                "7".repeat(64)
            )
        );
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some(fresh_hex.as_str())
        );
        // Fresh bytes with no historical evidence: plain
        // installed measurement, still measured.
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.installed_model_path = Some(installed);
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_MEASURED);
        assert_eq!(
            report.generation.model_digest.source,
            "installed_model_bytes"
        );
        let _ = fs::remove_file(std::env::temp_dir().join(format!(
            "saiakera-sai246-{}-fresh-match",
            std::process::id()
        )));
    }

    #[test]
    fn sai246_supplied_installed_path_absent_is_visible_never_declared() {
        // AC2 absent in the installed bytes: the historical
        // digest publishes flagged absent; without history
        // the result is unknown — a receipt declaration does
        // not paper over a missing installed file.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let missing = std::env::temp_dir().join(format!(
            "saiakera-sai246-{}-no-such-model",
            std::process::id()
        ));
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock_fixture("observed", &"7".repeat(64)));
        inputs.installed_model_path = Some(missing.clone());
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(
            report.generation.model_digest.status,
            STATUS_OBSERVED_HISTORICAL
        );
        assert_eq!(
            report.generation.model_digest.source,
            "runtime_lock:models:installed_model_bytes:absent"
        );
        assert_eq!(
            report.generation.model_digest.value.as_deref(),
            Some("7".repeat(64).as_str())
        );
        let mut inputs = inputs_with(receipt_with_model_digest(&"e".repeat(64)));
        inputs.installed_model_path = Some(missing);
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_UNKNOWN);
        assert_eq!(
            report.generation.model_digest.source,
            "installed_model_bytes:absent_or_unreadable"
        );
        assert_eq!(report.generation.model_digest.value, None);
    }

    #[test]
    fn sai246_unrelated_lock_and_provision_evidence_is_unknown_with_cause() {
        // AC2 unrelated: lock/provision entries for other
        // filenames are not evidence for this model.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        let mut lock = lock_fixture("observed", &"7".repeat(64));
        lock.models[0].name = "other.safetensors".to_string();
        inputs.runtime_lock = Some(lock);
        let mut provision = provision_fixture();
        provision.checkpoints[0].filename = "other.safetensors".to_string();
        inputs.provision_receipt = Some(provision);
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        assert_eq!(report.generation.model_digest.status, STATUS_UNKNOWN);
        assert_eq!(
            report.generation.model_digest.source,
            "no_runtime_lock_model_no_provision_checkpoint_no_receipt_digest"
        );
        assert!(
            report
                .unknowns
                .contains(&"generation.model_digest".to_string())
        );
    }

    #[test]
    fn sai246_resealed_tampered_model_attribution_is_refused() {
        // AC3: the new status word opens no reseal surface —
        // validate() still refuses value/attribution
        // inconsistencies and approval/bitwise flips.
        let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], 512, 384);
        let digest = blake3_hex(&bytes);
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock_fixture("observed", &"7".repeat(64)));
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        assert_eq!(
            report.generation.model_digest.status,
            STATUS_OBSERVED_HISTORICAL
        );
        // Resealed unknown-with-value is refused.
        let mut tampered = report.clone();
        tampered.generation.model_digest.status = STATUS_UNKNOWN.to_string();
        tampered.unknowns = Vec::new();
        tampered.report_digest = tampered.compute_digest();
        assert_eq!(tampered.validate().unwrap_err().code, PROV_REPORT_INVALID);
        // Resealed observed_historical-without-value is refused.
        let mut tampered = report.clone();
        tampered.generation.model_digest.value = None;
        tampered.report_digest = tampered.compute_digest();
        assert_eq!(tampered.validate().unwrap_err().code, PROV_REPORT_INVALID);
        // A valid digest or report still implies neither
        // cinematic approval nor bitwise reproducibility.
        let mut tampered = report.clone();
        tampered.bitwise_deterministic_claim = true;
        tampered.report_digest = tampered.compute_digest();
        assert_eq!(tampered.validate().unwrap_err().code, PROV_REPORT_INVALID);
        assert!(!report.cinematic_approval);
        assert!(!report.bitwise_deterministic_claim);
    }

    #[test]
    fn sai254_lock_env_observed_is_historical_never_measured() {
        // AC1/AC2 (unit matrix): a capture-time `observed`
        // environment value is a historical observation,
        // published with its value and capturing source;
        // `declared` stays declared and absent/`unknown`
        // stays unknown. The serialized shape is unchanged.
        let observed = lock_env("3.12.15", "observed", "python");
        assert_eq!(observed.status, STATUS_OBSERVED_HISTORICAL);
        assert_eq!(observed.value.as_deref(), Some("3.12.15"));
        assert_eq!(observed.source, "runtime_lock:environment.python");
        let observed_torch = lock_env("2.14.1+cu126", "observed", "torch");
        assert_eq!(observed_torch.status, STATUS_OBSERVED_HISTORICAL);
        assert_eq!(observed_torch.source, "runtime_lock:environment.torch");
        let declared = lock_env("3.12.15", "declared", "python");
        assert_eq!(declared.status, STATUS_DECLARED);
        assert_eq!(declared.value.as_deref(), Some("3.12.15"));
        assert_eq!(declared.source, "runtime_lock:environment.python");
        for (value, word, field) in [
            ("2.14.1", "unknown", "torch"),
            ("unknown", "observed", "torch"),
            ("unknown", "declared", "platform"),
            ("  ", "observed", "platform"),
        ] {
            let absent = lock_env(value, word, field);
            assert_eq!(absent.status, STATUS_UNKNOWN, "{field} {word}");
            assert_eq!(absent.value, None, "{field} {word}");
            assert_eq!(
                absent.source,
                format!("runtime_lock:environment.{field}:unknown")
            );
        }
        // Legacy shape: exactly status/value/source.
        let wire = serde_json::to_value(&observed).unwrap();
        let keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["source", "status", "value"]);
    }

    #[test]
    fn sai254_lock_observed_env_fields_are_historical_in_report_and_summary() {
        // AC1/AC3 (integration): every lock environment
        // field observed at capture publishes
        // `observed_historical` in the full report; fresh
        // `measured` stays reserved to this inspection's
        // recomputations; the SAI-247 summary carries the
        // historical status verbatim, never promoted.
        let bytes = png_with_texts(&[], 512, 384);
        let digest = blake3_hex(&bytes);
        let mut lock = lock_fixture("observed", &"7".repeat(64));
        lock.environment.python_status = "observed".to_string();
        lock.environment.torch = "2.14.1+cu126".to_string();
        lock.environment.torch_status = "observed".to_string();
        let mut inputs = inputs_with(receipt_fixture(&digest, bytes.len() as u64));
        inputs.runtime_lock = Some(lock);
        let report = inspect_artifact_bytes("fixture.png", &bytes, &inputs).unwrap();
        report.validate().unwrap();
        for (field, value) in [
            (&report.runtime.platform, "linux-x86_64-gnu"),
            (&report.runtime.python, "3.12.15"),
            (&report.runtime.torch, "2.14.1+cu126"),
        ] {
            assert_eq!(field.status, STATUS_OBSERVED_HISTORICAL);
            assert_eq!(field.value.as_deref(), Some(value));
        }
        assert_eq!(report.runtime.torch.source, "runtime_lock:environment.torch");
        for name in ["runtime.platform", "runtime.python", "runtime.torch"] {
            assert!(!report.unknowns.contains(&name.to_string()), "{name}");
        }
        // Fresh measurement stays reserved to this
        // inspection; the SAI-246 model scope is unchanged.
        assert_eq!(report.artifact_digest.status, STATUS_MEASURED);
        assert_eq!(report.generation.model_digest.status, STATUS_OBSERVED_HISTORICAL);
        // Resealed value/attribution inconsistencies on the
        // new historical use are still refused.
        let mut tampered = report.clone();
        tampered.runtime.platform.value = None;
        tampered.report_digest = tampered.compute_digest();
        assert_eq!(tampered.validate().unwrap_err().code, PROV_REPORT_INVALID);
        let mut tampered = report.clone();
        tampered.runtime.python.status = STATUS_UNKNOWN.to_string();
        tampered.report_digest = tampered.compute_digest();
        assert_eq!(tampered.validate().unwrap_err().code, PROV_REPORT_INVALID);
        // The bounded surface summary (CLI --summary, MCP,
        // Code Mode, SDK) clones each status verbatim: the
        // historical model digest is not promoted to fresh.
        let summary = report.surface_summary();
        assert_eq!(summary.model_digest, report.generation.model_digest);
        assert_eq!(summary.model_digest.status, STATUS_OBSERVED_HISTORICAL);
        assert_eq!(summary.artifact_digest.status, STATUS_MEASURED);
        let bounded = summary.bounded_value();
        assert_eq!(bounded["model_digest"]["status"], "observed_historical");
        assert_eq!(bounded["artifact_digest"]["status"], "measured");
    }

    #[test]
    fn sai247_surface_summary_is_bounded_path_free_and_attributed() {
        // AC1/AC2 (library seam): the summary keeps each
        // field's attribution, drops host paths and the
        // embedded graphs, truncates long free text with
        // the field named, and stays within the surface
        // byte budget on the bounded value.
        let long_prompt = "x".repeat(900);
        let graph = serde_json::json!({
            "3": {"class_type": "KSampler", "inputs": {
                "seed": 42, "steps": 12, "cfg": 7.0,
                "sampler_name": "euler", "scheduler": "normal",
                "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0],
                "latent_image": ["5", 0]}},
            "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "model.safetensors"}},
            "5": {"class_type": "EmptyLatentImage", "inputs": {"width": 512, "height": 384, "batch_size": 1}},
            "6": {"class_type": "CLIPTextEncode", "inputs": {"text": long_prompt, "clip": ["4", 1]}},
            "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "blurry", "clip": ["4", 1]}}
        })
        .to_string();
        let bytes = png_with_texts(&[("prompt", &graph)], 512, 384);
        let digest = blake3_hex(&bytes);
        let report = inspect_artifact_bytes(
            "/some/host/path/fixture.png",
            &bytes,
            &inputs_with(receipt_fixture(&digest, bytes.len() as u64)),
        )
        .unwrap();
        let summary = report.surface_summary();
        assert_eq!(summary.schema, PROVENANCE_SURFACE_SCHEMA);
        assert_eq!(summary.artifact_digest.value.as_deref(), Some(digest.as_str()));
        assert_eq!(summary.artifact_digest.status, STATUS_MEASURED);
        assert!(!summary.cinematic_approval);
        assert!(!summary.bitwise_deterministic_claim);
        assert_eq!(summary.report_digest, report.report_digest);
        assert!(summary.truncated_fields.contains(&"prompt_text".to_string()));
        assert!(
            summary
                .prompt_text
                .value
                .as_deref()
                .is_some_and(|text| text.chars().count() <= PROVENANCE_SURFACE_TEXT_CHARS)
        );
        let bounded = summary.bounded_value();
        let wire = serde_json::to_string(&bounded).unwrap();
        assert!(
            wire.len() <= PROVENANCE_SURFACE_MAX_BYTES,
            "bounded summary is {} bytes, over the {} cap",
            wire.len(),
            PROVENANCE_SURFACE_MAX_BYTES
        );
        assert!(!wire.contains("/some/host/path"), "no host paths: {wire}");
        assert!(!wire.contains("class_type"), "no embedded graph crosses: {wire}");
        // The bounded value re-reads as the typed summary.
        let reread: ProvenanceSurfaceSummary =
            serde_json::from_value(bounded).expect("summary re-reads");
        assert_eq!(reread.artifact_digest, summary.artifact_digest);
    }

    #[test]
    fn sai247_granted_inspection_foreign_stale_unavailable() {
        // AC2 (library seam): only the fixed digest
        // resolves; foreign (other digest or path-like),
        // stale (moved bytes or mismatched expected) and
        // unavailable (nothing fixed) refuse with stable
        // codes and inspect nothing.
        let dir = std::env::temp_dir().join(format!(
            "saiakera-prov247-{}-{}",
            std::process::id(),
            "granted"
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let artifact = dir.join("artifact.png");
        let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], 512, 384);
        fs::write(&artifact, &bytes).unwrap();
        let digest = blake3_hex(&bytes);
        let receipt_path = dir.join("receipt.json");
        fs::write(
            &receipt_path,
            serde_json::to_vec(&serde_json::json!({
                "job_id": "job-abc123",
                "blake3_hex": digest,
                "size_bytes": bytes.len(),
            }))
            .unwrap(),
        )
        .unwrap();
        let ok = inspect_granted_artifact(
            Some(&digest),
            &artifact,
            Some(&receipt_path),
            &digest,
            Some(&digest),
        )
        .unwrap();
        assert_eq!(ok.artifact_digest.value.as_deref(), Some(digest.as_str()));
        assert_eq!(ok.job_id.value.as_deref(), Some("job-abc123"));
        // Foreign: another digest, and a path-like reference.
        let foreign_digest = "0".repeat(64);
        for foreign in [foreign_digest.as_str(), "artifact.png", "/tmp/artifact.png"] {
            let err = inspect_granted_artifact(
                Some(&digest),
                &artifact,
                Some(&receipt_path),
                foreign,
                None,
            )
            .unwrap_err();
            assert_eq!(err.code, PROV_FOREIGN_REFERENCE, "ref {foreign}");
        }
        // Stale: expected_digest disagrees with measured.
        let err = inspect_granted_artifact(
            Some(&digest),
            &artifact,
            Some(&receipt_path),
            &digest,
            Some(&"1".repeat(64)),
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Stale: bytes moved after the digest was fixed.
        fs::write(&artifact, png_with_texts(&[], 64, 64)).unwrap();
        let err = inspect_granted_artifact(
            Some(&digest),
            &artifact,
            Some(&receipt_path),
            &digest,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Unavailable: nothing fixed, and fixed file gone.
        let err = inspect_granted_artifact(None, &artifact, None, &digest, None)
            .unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        let err = inspect_granted_artifact(
            Some(&digest),
            &dir.join("missing.png"),
            None,
            &digest,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-255 (library seam): one session with two fixed
    /// candidates inspects each by its pinned digest and
    /// attributes it through its own receipt; a digest of
    /// a third, unfixed candidate reads foreign exactly
    /// like a path-like or unknown digest, moved bytes and
    /// a mismatched expected digest read stale, an empty
    /// set and a deleted file read unavailable, and
    /// nothing mutates.
    #[test]
    fn sai255_granted_candidates_inspect_each_and_refuse_stably() {
        let dir = std::env::temp_dir().join(format!(
            "saiakera-prov255-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let stage = |name: &str, job: &str, seed: u64, width: u32| {
            let bytes = png_with_texts(&[("prompt", &prompt_graph_json())], width, 384);
            let artifact = dir.join(format!("{name}.png"));
            fs::write(&artifact, &bytes).unwrap();
            let digest = blake3_hex(&bytes);
            let receipt = dir.join(format!("{name}.receipt.json"));
            fs::write(
                &receipt,
                serde_json::to_vec(&serde_json::json!({
                    "job_id": job, "seed": seed,
                    "blake3_hex": digest, "size_bytes": bytes.len(),
                }))
                .unwrap(),
            )
            .unwrap();
            (artifact, receipt, digest, bytes)
        };
        let (path_a, receipt_a, digest_a, bytes_a) = stage("cand-a", "job-a", 42, 512);
        let (path_b, receipt_b, digest_b, bytes_b) = stage("cand-b", "job-b", 7, 256);
        let third = png_with_texts(&[], 64, 64);
        let digest_third = blake3_hex(&third);
        assert_ne!(digest_a, digest_b);
        let candidates = vec![
            granted_candidate(&path_a, Some(&receipt_a)).unwrap(),
            granted_candidate(&path_b, Some(&receipt_b)).unwrap(),
        ];
        assert_eq!(candidates[0].digest, digest_a);
        assert_eq!(candidates[1].digest, digest_b);
        let hashes_before: Vec<String> = [&path_a, &path_b, &receipt_a, &receipt_b]
            .iter()
            .map(|path| blake3_hex(&fs::read(path).unwrap()))
            .collect();

        // Both candidates inspect in the same session, each
        // attributed through its own receipt.
        let summary_a = inspect_granted_candidate(&candidates, &digest_a, Some(&digest_a)).unwrap();
        let summary_b = inspect_granted_candidate(&candidates, &digest_b, None).unwrap();
        assert_eq!(summary_a.artifact_digest.value.as_deref(), Some(digest_a.as_str()));
        assert_eq!(summary_b.artifact_digest.value.as_deref(), Some(digest_b.as_str()));
        assert_eq!(summary_a.job_id.value.as_deref(), Some("job-a"));
        assert_eq!(summary_b.job_id.value.as_deref(), Some("job-b"));
        assert_eq!(summary_a.seed.value, Some(serde_json::json!(42)));
        assert_eq!(summary_b.seed.value, Some(serde_json::json!(7)));
        assert_eq!(summary_a.cinematic_approval, false);
        assert_eq!(summary_b.cinematic_approval, false);
        // The multi-candidate seam delegates per candidate:
        // identical to the single-artifact SAI-247 path.
        let single_b = inspect_granted_artifact(
            Some(&digest_b),
            &path_b,
            Some(&receipt_b),
            &digest_b,
            None,
        )
        .unwrap();
        assert_eq!(summary_b, single_b);
        let bytes_a_now = fs::read(&path_a).unwrap();
        assert_eq!(bytes_a_now, bytes_a);
        let bytes_b_now = fs::read(&path_b).unwrap();
        assert_eq!(bytes_b_now, bytes_b);

        // Foreign: unfixed third candidate, unknown digest
        // and path-like values — one stable code, no bytes.
        for foreign in [digest_third.as_str(), "0".repeat(64).as_str(), "cand-a.png", "/tmp/cand-a.png"] {
            let err = inspect_granted_candidate(&candidates, foreign, None).unwrap_err();
            assert_eq!(err.code, PROV_FOREIGN_REFERENCE, "ref {foreign}");
        }
        // Stale: expected_digest disagrees with measured.
        let err = inspect_granted_candidate(&candidates, &digest_a, Some(&digest_b)).unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Stale: candidate bytes moved after pinning.
        fs::write(&path_b, png_with_texts(&[], 32, 32)).unwrap();
        let err = inspect_granted_candidate(&candidates, &digest_b, None).unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        fs::write(&path_b, &bytes_b).unwrap();
        // Unavailable: empty set, and deleted candidate file.
        let err = inspect_granted_candidate(&[], &digest_a, None).unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        let gone = granted_candidate(&path_a, Some(&receipt_a)).unwrap();
        fs::remove_file(&path_a).unwrap();
        let err = inspect_granted_candidate(&[gone], &digest_a, None).unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        fs::write(&path_a, &bytes_a).unwrap();

        // Nothing mutated by inspection or refusals.
        let hashes_after: Vec<String> = [&path_a, &path_b, &receipt_a, &receipt_b]
            .iter()
            .map(|path| blake3_hex(&fs::read(path).unwrap()))
            .collect();
        assert_eq!(hashes_before, hashes_after);
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-255 review (library seam): a job produced
    /// *after* the session's stores were fixed inspects by
    /// its emitted `job:<id>:<digest>` reference in the
    /// same session, through the handle-pinned digest and
    /// the session job grant; facts the job publication
    /// never carried publish unknown per field. Wrong
    /// digest in the reference reads stale, an unknown or
    /// other-project job reads foreign, moved bytes read
    /// stale and a deleted artifact reads unavailable.
    /// Candidate references: unknown id foreign, corrupt
    /// record stale. Malformed references never parse.
    #[test]
    fn sai255_review_mid_session_job_and_candidate_references() {
        use crate::budget::Amount;
        use crate::jobs::{FakeRenderer, JobGrant, JobIntention, JobStore, RenderInput};
        use crate::operation::OperationContext;
        // Reference grammar: only emitted shapes parse.
        let digest = "a".repeat(64);
        assert_eq!(
            parse_granted_reference(&digest),
            Some(GrantedReference::Digest(digest.clone()))
        );
        assert_eq!(
            parse_granted_reference(&format!("job:job-abc:{digest}")),
            Some(GrantedReference::Job {
                job_id: "job-abc".to_string(),
                digest: digest.clone(),
            })
        );
        assert_eq!(
            parse_granted_reference(&format!("candidate:{digest}")),
            Some(GrantedReference::Candidate(digest.clone()))
        );
        for malformed in [
            "artifact.png",
            "/tmp/artifact.png",
            "job:job-abc",
            "job::abc",
            "job:../etc:abc",
            "candidate:xyz",
            "",
        ] {
            assert_eq!(parse_granted_reference(malformed), None, "{malformed}");
        }

        let dir = std::env::temp_dir().join(format!(
            "saiakera-prov255-mid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = JobStore::open(
            dir.join("jobs"),
            "project-sai255",
            crate::jobs::default_cap(),
        )
        .unwrap();
        let grant = JobGrant::owner("alice");
        let today = "2026-12-24";
        // The session's stores are fixed BEFORE any job exists.
        let stores = GrantedProvenanceStores {
            fixed: &[],
            jobs: Some((&store, &grant, today)),
            candidate_store: None,
            candidate_job_base: None,
        };
        assert!(stores.any_route());
        let produce = |frame: u32, key: &str| {
            let input = RenderInput {
                frame,
                count: 960,
                fps: 24,
                end_cm: 550,
                seed: None,
            };
            let intention = JobIntention {
                project_id: "project-sai255".to_string(),
                owner: "alice".to_string(),
                idempotency_key: key.to_string(),
                base_revision: "revision-sai255".to_string(),
                backend: crate::jobs::FAKE_BACKEND.to_string(),
                input,
                input_digest: crate::jobs::input_digest(&input),
                quota: Amount {
                    amount_value: 1,
                    unit: "frames".to_string(),
                },
                expires_on: "2999-12-31".to_string(),
            };
            let submitted = store.submit(&intention, &grant, today).unwrap();
            let mut backend = FakeRenderer;
            let mut hook = |_: crate::jobs::ExecPoint| Ok(());
            let ctx = OperationContext::with_default_budget();
            let done = store
                .execute(
                    &submitted.view.job_id,
                    &grant,
                    &mut backend,
                    &ctx,
                    today,
                    &mut hook,
                )
                .unwrap();
            (done.handle.job_id.clone(), done.handle.blake3_hex.clone())
        };
        // Produced during the session, inspected in it.
        let (job1, digest1) = produce(72, "sai255-mid-1");
        let summary1 = inspect_granted_reference(
            &stores,
            &format!("job:{job1}:{digest1}"),
            None,
        )
        .unwrap();
        assert_eq!(summary1.artifact_digest.value.as_deref(), Some(digest1.as_str()));
        assert_eq!(summary1.job_id.value.as_deref(), Some(job1.as_str()));
        assert_eq!(
            summary1.backend.value.as_deref(),
            Some(crate::jobs::FAKE_BACKEND)
        );
        assert_eq!(summary1.artifact_digest_matches_inspected.value, Some(true));
        // Facts a job publication never carried stay unknown.
        assert_eq!(summary1.prompt_text.status, STATUS_UNKNOWN);
        assert_eq!(summary1.seed.status, STATUS_UNKNOWN);
        assert_eq!(summary1.cinematic_approval, false);
        // A second job produced later in the same session too.
        let (job2, digest2) = produce(73, "sai255-mid-2");
        assert_ne!(job1, job2);
        let summary2 = inspect_job_reference(&store, &grant, today, &job2, &digest2, None).unwrap();
        assert_eq!(summary2.artifact_digest.value.as_deref(), Some(digest2.as_str()));
        // Stale: digest in the reference disagrees with the handle.
        let err = inspect_granted_reference(
            &stores,
            &format!("job:{job1}:{digest2}"),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Stale: expected_digest disagrees with measured.
        let err = inspect_granted_reference(
            &stores,
            &format!("job:{job1}:{digest1}"),
            Some(&digest2),
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Foreign: unknown job, and a path-like value.
        let err = inspect_granted_reference(
            &stores,
            &format!("job:job-unknown:{digest1}"),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        let err = inspect_granted_reference(&stores, "artifacts/job1.bin", None).unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        // Foreign: a job of another project's store.
        let other_dir = dir.join("other-jobs");
        let other = JobStore::open(&other_dir, "project-other", crate::jobs::default_cap()).unwrap();
        let foreign_input = RenderInput {
            frame: 1,
            count: 960,
            fps: 24,
            end_cm: 550,
            seed: None,
        };
        let foreign_intention = JobIntention {
            project_id: "project-other".to_string(),
            owner: "alice".to_string(),
            idempotency_key: "foreign-1".to_string(),
            base_revision: "revision-other".to_string(),
            backend: crate::jobs::FAKE_BACKEND.to_string(),
            input: foreign_input,
            input_digest: crate::jobs::input_digest(&foreign_input),
            quota: Amount {
                amount_value: 1,
                unit: "frames".to_string(),
            },
            expires_on: "2999-12-31".to_string(),
        };
        let foreign_done = {
            let submitted = other.submit(&foreign_intention, &grant, today).unwrap();
            let mut backend = FakeRenderer;
            let mut hook = |_: crate::jobs::ExecPoint| Ok(());
            let ctx = OperationContext::with_default_budget();
            other
                .execute(
                    &submitted.view.job_id,
                    &grant,
                    &mut backend,
                    &ctx,
                    today,
                    &mut hook,
                )
                .unwrap()
        };
        let err = inspect_granted_reference(
            &stores,
            &format!(
                "job:{}:{}",
                foreign_done.handle.job_id, foreign_done.handle.blake3_hex
            ),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        // Unavailable: job route not fixed in a fixed-only session.
        let fixed_only = GrantedProvenanceStores {
            fixed: &[],
            jobs: None,
            candidate_store: None,
            candidate_job_base: None,
        };
        assert!(!fixed_only.any_route());
        let err = inspect_granted_reference(
            &fixed_only,
            &format!("job:{job1}:{digest1}"),
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        // Stale: bytes moved; unavailable: artifact deleted.
        let artifact1 = dir.join("jobs").join(format!("artifacts/{job1}.bin"));
        let bytes1 = fs::read(&artifact1).unwrap();
        fs::write(&artifact1, b"tampered").unwrap();
        let err =
            inspect_job_reference(&store, &grant, today, &job1, &digest1, None).unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        fs::write(&artifact1, &bytes1).unwrap();
        fs::remove_file(&artifact1).unwrap();
        let err =
            inspect_job_reference(&store, &grant, today, &job1, &digest1, None).unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        fs::write(&artifact1, &bytes1).unwrap();
        // Candidate references: unknown id foreign, corrupt record stale.
        let cand_dir = dir.join("candidates");
        fs::create_dir_all(cand_dir.join("candidates")).unwrap();
        let unknown_id = "c".repeat(64);
        let err = inspect_candidate_reference(&cand_dir, None, &unknown_id, None).unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        fs::write(
            cand_dir.join("candidates").join(format!("{unknown_id}.json")),
            b"not json",
        )
        .unwrap();
        let err = inspect_candidate_reference(&cand_dir, None, &unknown_id, None).unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Unavailable: a sealed candidate whose declared
        // reference is a labelled fake (no bytes in any
        // host-fixed store) resolves the record but no bytes.
        let fake_requested = crate::rehearsal_exchange::RequestedFacts {
            source_revision: "revision-sai255".to_string(),
            pack_digest: "d".repeat(64),
            shot: "shot-1".to_string(),
            montage_frame: 0,
            local_frame: 0,
            world_frame: 0,
            fps: 24,
            width: 256,
            height: 256,
            pose_digest: "e".repeat(64),
            shot_dependency_digest: "f".repeat(64),
        };
        let mut fake = crate::rehearsal_exchange::MediaCandidate {
            schema: crate::rehearsal_exchange::CANDIDATE_SCHEMA.to_string(),
            candidate_id: String::new(),
            source_revision: fake_requested.source_revision.clone(),
            pack_digest: fake_requested.pack_digest.clone(),
            shot: fake_requested.shot.clone(),
            montage_frame: 0,
            local_frame: 0,
            world_frame: 0,
            fps: 24,
            width: 256,
            height: 256,
            pose_digest: fake_requested.pose_digest.clone(),
            shot_dependency_digest: fake_requested.shot_dependency_digest.clone(),
            artifact_digest: "a".repeat(64),
            reference: "deterministic-fake://deadbeef".to_string(),
            backend: crate::rehearsal_exchange::FAKE_BACKEND.to_string(),
            receipt: crate::rehearsal_exchange::CandidateReceipt {
                schema: crate::rehearsal_exchange::CANDIDATE_RECEIPT_SCHEMA.to_string(),
                requested: fake_requested.clone(),
                effective: crate::rehearsal_exchange::EffectiveFacts {
                    backend: crate::rehearsal_exchange::FAKE_BACKEND.to_string(),
                    reference: "deterministic-fake://deadbeef".to_string(),
                    width: 256,
                    height: 256,
                },
                artifact_digest: "a".repeat(64),
                evidence_scope: "sai255 fake candidate".to_string(),
            },
            candidate_digest: String::new(),
        };
        fake.candidate_id = fake.compute_id();
        fake.candidate_digest = fake.compute_digest();
        let fake_id = fake.candidate_id.clone();
        crate::rehearsal_exchange::store_candidate(&cand_dir, &fake).unwrap();
        let err = inspect_candidate_reference(&cand_dir, None, &fake_id, None).unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        let _ = fs::remove_dir_all(&dir);
    }
}
