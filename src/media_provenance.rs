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
//!
//! **Typed evidence states (SAI-266).** Each attributed
//! field is the typed [`Attributed`] state declaring
//! how its value is known (`Declared` / `Measured` /
//! `ObservedHistorical` with value and source, or
//! `Unknown` with only the reason), so incoherent
//! combinations are unrepresentable in memory and
//! refused when historical wire forms deserialize. The
//! published JSON and schema are byte-identical to the
//! pre-SAI-266 shape; sealed historical reports keep
//! validating, and no CLI, MCP, Code Mode or SDK surface
//! changes.

mod inspection;
mod presentation;
mod resolution;

pub use inspection::{
    Attributed, EmbeddedPromptFacts, EmbeddedProvenance, GenerationProvenance, GenerationReceipt,
    InspectionInputs, MAX_ARTIFACT_BYTES, MAX_TEXT_VALUE_BYTES, PROV_ARTIFACT_UNREADABLE,
    PROV_LOCK_INVALID, PROV_PROVISION_INVALID, PROV_RECEIPT_INVALID, PROV_REPORT_INVALID,
    PROV_VISUAL_INVALID, PROVENANCE_SCHEMA, PROVENANCE_SCOPE, PngRecovery, PngTextEntry,
    ProvenanceError, ProvenanceReport, ProvenanceResult, ProvisionLinkage, RuntimeProvenance,
    STATUS_DECLARED, STATUS_MEASURED, STATUS_OBSERVED_HISTORICAL, STATUS_UNKNOWN, VisualEvaluation,
    VisualEvaluationInput, embedded_prompt_facts, inspect_artifact_bytes, parse_generation_receipt,
    recover_png_text,
};
pub use presentation::{
    PROVENANCE_SURFACE_LIST_MAX, PROVENANCE_SURFACE_MAX_BYTES, PROVENANCE_SURFACE_SCHEMA,
    PROVENANCE_SURFACE_TEXT_CHARS, ProvenanceSurfaceSummary,
};
pub use resolution::{
    GrantedProvenanceCandidate, GrantedProvenanceStores, GrantedReference, MAX_GRANTED_CANDIDATES,
    PROV_FOREIGN_REFERENCE, PROV_STALE_REFERENCE, PROV_UNAVAILABLE, fixed_artifact_digest,
    granted_candidate, inspect_artifact, inspect_candidate_reference, inspect_granted_artifact,
    inspect_granted_candidate, inspect_granted_reference, inspect_job_reference,
    is_digest_reference, load_generation_receipt, load_provision_receipt, load_runtime_lock,
    parse_granted_reference,
};

/// Shared in-memory fixtures for the layer unit tests
/// (SAI-265): PNG bytes, prompt graph and receipt builders
/// with no filesystem, store or server involved.
#[cfg(test)]
pub(crate) mod test_support {
    use super::inspection::{
        GenerationReceipt, InspectionInputs, crc32_ieee, parse_generation_receipt,
    };

    pub(crate) fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = crc32_ieee(kind, 0);
        crc = crc32_ieee(data, crc);
        out.extend_from_slice(&crc.to_be_bytes());
        out
    }

    pub(crate) fn png_with_texts(texts: &[(&str, &str)], width: u32, height: u32) -> Vec<u8> {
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

    pub(crate) fn prompt_graph_json() -> String {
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

    pub(crate) fn receipt_fixture(artifact_digest: &str, size: u64) -> GenerationReceipt {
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

    pub(crate) fn inputs_with(receipt: GenerationReceipt) -> InspectionInputs {
        InspectionInputs {
            receipt: Some(receipt),
            ..InspectionInputs::default()
        }
    }
}
