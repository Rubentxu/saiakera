//! Authorized resolution (SAI-265 split of SAI-247/255):
//! granted references — a host-fixed digest, `job:<id>:<digest>`
//! or `candidate:<id>` — resolve against host-fixed stores
//! to (bytes, receipt, pinned digest). Pure inspection and
//! bounded presentation are delegated to the sibling layers,
//! never reimplemented here; refusals keep the stable
//! foreign/stale/unavailable codes and mutate nothing.

use super::inspection::{
    GenerationReceipt, InspectionInputs, MAX_ARTIFACT_BYTES, PROV_ARTIFACT_UNREADABLE,
    PROV_LOCK_INVALID, PROV_PROVISION_INVALID, ProvenanceError, ProvenanceReport, ProvenanceResult,
    inspect_artifact_bytes, parse_generation_receipt, receipt_err,
};
use super::presentation::ProvenanceSurfaceSummary;
use crate::media_comfy::blake3_hex;
use crate::media_deps::ComfyRuntimeLock;
use crate::media_install::ComfyInstallReceipt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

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

/// Maximum provenance candidates one granted session may
/// fix (SAI-255): a host fixes each candidate and its
/// pinned digest at session start; beyond this cap the
/// host must split sessions instead of widening the grant.
/// The cap bounds discovery output (one 64-hex digest per
/// candidate) before it travels.
pub const MAX_GRANTED_CANDIDATES: usize = 8;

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
            format!("artifact is over the {MAX_ARTIFACT_BYTES}-byte inspection cap"),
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
/// published on refusal and nothing mutates. Resolution
/// reads the bytes once and hands them to the pure
/// [`inspect_artifact_bytes`]; the pinned-digest check is
/// the authorization gate (SAI-265 seam).
fn inspect_pinned_digest(
    pinned_digest: &str,
    artifact_path: &Path,
    receipt: Option<GenerationReceipt>,
    expected_digest: Option<&str>,
) -> ProvenanceResult<ProvenanceSurfaceSummary> {
    let bytes = fs::read(artifact_path).map_err(|_| {
        ProvenanceError::new(
            PROV_UNAVAILABLE,
            "the granted provenance artifact is not available to read; \
             nothing was inspected"
                .to_string(),
            Some("artifact"),
        )
    })?;
    let inputs = InspectionInputs {
        receipt,
        ..InspectionInputs::default()
    };
    let report = inspect_artifact_bytes(&artifact_path.display().to_string(), &bytes, &inputs)
        .map_err(|e| {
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
    let measured = report.artifact_digest.value().cloned().unwrap_or_default();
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
            && job_id.chars().all(|c| {
                !c.is_whitespace() && !c.is_control() && c != '/' && c != '\\' && c != ':'
            });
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
    let foreign =
        |message: String| ProvenanceError::new(PROV_FOREIGN_REFERENCE, message, Some("reference"));
    let view = store.status(job_id, grant).map_err(|e| match e.code {
        JOB_NOT_FOUND | crate::jobs::PERMISSION_DENIED | crate::jobs::PROJECT_MISMATCH => foreign(
            "reference names no job artifact granted to this session; \
                 only jobs of this session's store project and owner may be inspected"
                .to_string(),
        ),
        _ => ProvenanceError::new(
            PROV_UNAVAILABLE,
            format!(
                "the job store cannot answer for this reference ({})",
                e.code
            ),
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
    let path = store
        .open_artifact(&handle, grant, today)
        .map_err(|e| match e.code {
            JOB_NOT_FOUND | crate::jobs::PERMISSION_DENIED | crate::jobs::PROJECT_MISMATCH => {
                foreign(
                    "reference names no job artifact granted to this session; \
                 only jobs of this session's store project and owner may be inspected"
                        .to_string(),
                )
            }
            HANDLE_INVALID | HANDLE_EXPIRED => ProvenanceError::new(
                PROV_STALE_REFERENCE,
                format!("the job handle no longer resolves as current ({})", e.code),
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
                format!(
                    "the job store cannot answer for this reference ({})",
                    e.code
                ),
                Some("reference"),
            ),
        })?;
    let receipt = GenerationReceipt {
        job_id: Some(handle.job_id.clone()),
        base_id: Some(handle.base_id.clone()),
        backend: Some(view.backend.clone()),
        project_id: Some(handle.project_id.clone()),
        seed: match &view.input {
            crate::jobs::JobInput::Media(media) => Some(serde_json::json!(media.seed.get())),
            crate::jobs::JobInput::Legacy(legacy) => {
                legacy.seed.map(|seed| serde_json::json!(seed.get()))
            }
            crate::jobs::JobInput::Cinematic(_) => None,
        },
        artifact_digest: Some(handle.blake3_hex.clone()),
        size_bytes: Some(handle.size_bytes),
        ..GenerationReceipt::default()
    };
    inspect_pinned_digest(&handle.blake3_hex, &path, Some(receipt), expected_digest)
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
    let candidate = crate::rehearsal_exchange::load_candidate(candidate_store, candidate_id)
        .map_err(|e| match e.code {
            CANDIDATE_NOT_FOUND => ProvenanceError::new(
                PROV_FOREIGN_REFERENCE,
                "reference names no candidate granted to this session; \
                     only candidates of this session's fixed store may be inspected"
                    .to_string(),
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
    inspect_pinned_digest(&candidate.artifact_digest, &path, receipt, expected_digest)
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
    pub jobs: Option<(
        &'a crate::jobs::JobStore,
        &'a crate::jobs::JobGrant,
        &'a str,
    )>,
    /// Host-fixed rehearsal candidate store directory.
    pub candidate_store: Option<&'a Path>,
    /// Job store directory base for candidate references.
    pub candidate_job_base: Option<&'a Path>,
}

impl GrantedProvenanceStores<'_> {
    /// Whether any route is fixed for this session.
    pub fn any_route(&self) -> bool {
        !self.fixed.is_empty() || self.jobs.is_some() || self.candidate_store.is_some()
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
    use crate::media_provenance::inspection::STATUS_UNKNOWN;
    use crate::media_provenance::test_support::{png_with_texts, prompt_graph_json};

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
        assert_eq!(
            ok.artifact_digest.value().map(|v| v.as_str()),
            Some(digest.as_str())
        );
        assert_eq!(ok.job_id.value().map(|v| v.as_str()), Some("job-abc123"));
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
        let err =
            inspect_granted_artifact(Some(&digest), &artifact, Some(&receipt_path), &digest, None)
                .unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Unavailable: nothing fixed, and fixed file gone.
        let err = inspect_granted_artifact(None, &artifact, None, &digest, None).unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        let err =
            inspect_granted_artifact(Some(&digest), &dir.join("missing.png"), None, &digest, None)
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
        assert_eq!(
            summary_a.artifact_digest.value().map(|v| v.as_str()),
            Some(digest_a.as_str())
        );
        assert_eq!(
            summary_b.artifact_digest.value().map(|v| v.as_str()),
            Some(digest_b.as_str())
        );
        assert_eq!(summary_a.job_id.value().map(|v| v.as_str()), Some("job-a"));
        assert_eq!(summary_b.job_id.value().map(|v| v.as_str()), Some("job-b"));
        assert_eq!(summary_a.seed.value().cloned(), Some(serde_json::json!(42)));
        assert_eq!(summary_b.seed.value().cloned(), Some(serde_json::json!(7)));
        assert!(!summary_a.cinematic_approval);
        assert!(!summary_b.cinematic_approval);
        // The multi-candidate seam delegates per candidate:
        // identical to the single-artifact SAI-247 path.
        let single_b =
            inspect_granted_artifact(Some(&digest_b), &path_b, Some(&receipt_b), &digest_b, None)
                .unwrap();
        assert_eq!(summary_b, single_b);
        let bytes_a_now = fs::read(&path_a).unwrap();
        assert_eq!(bytes_a_now, bytes_a);
        let bytes_b_now = fs::read(&path_b).unwrap();
        assert_eq!(bytes_b_now, bytes_b);

        // Foreign: unfixed third candidate, unknown digest
        // and path-like values — one stable code, no bytes.
        for foreign in [
            digest_third.as_str(),
            "0".repeat(64).as_str(),
            "cand-a.png",
            "/tmp/cand-a.png",
        ] {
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
        use crate::jobs::{
            CinematicInput, FakeRenderer, JobGrant, JobInput, JobIntention, JobStore,
        };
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
            let input = JobInput::Cinematic(CinematicInput {
                frame,
                count: 960,
                fps: 24,
                end_cm: 550,
            });
            let intention = JobIntention {
                project_id: "project-sai255".to_string(),
                owner: "alice".to_string(),
                idempotency_key: key.to_string(),
                base_revision: "revision-sai255".to_string(),
                backend: crate::jobs::FAKE_BACKEND.to_string(),
                input,
                input_digest: crate::jobs::job_input_digest(&input),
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
        let summary1 =
            inspect_granted_reference(&stores, &format!("job:{job1}:{digest1}"), None).unwrap();
        assert_eq!(
            summary1.artifact_digest.value().map(|v| v.as_str()),
            Some(digest1.as_str())
        );
        assert_eq!(
            summary1.job_id.value().map(|v| v.as_str()),
            Some(job1.as_str())
        );
        assert_eq!(
            summary1.backend.value().map(|v| v.as_str()),
            Some(crate::jobs::FAKE_BACKEND)
        );
        assert_eq!(
            summary1.artifact_digest_matches_inspected.value().cloned(),
            Some(true)
        );
        // Facts a job publication never carried stay unknown.
        assert_eq!(summary1.prompt_text.status(), STATUS_UNKNOWN);
        assert_eq!(summary1.seed.status(), STATUS_UNKNOWN);
        assert!(!summary1.cinematic_approval);
        // A second job produced later in the same session too.
        let (job2, digest2) = produce(73, "sai255-mid-2");
        assert_ne!(job1, job2);
        let summary2 = inspect_job_reference(&store, &grant, today, &job2, &digest2, None).unwrap();
        assert_eq!(
            summary2.artifact_digest.value().map(|v| v.as_str()),
            Some(digest2.as_str())
        );
        // Stale: digest in the reference disagrees with the handle.
        let err =
            inspect_granted_reference(&stores, &format!("job:{job1}:{digest2}"), None).unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Stale: expected_digest disagrees with measured.
        let err =
            inspect_granted_reference(&stores, &format!("job:{job1}:{digest1}"), Some(&digest2))
                .unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        // Foreign: unknown job, and a path-like value.
        let err = inspect_granted_reference(&stores, &format!("job:job-unknown:{digest1}"), None)
            .unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        let err = inspect_granted_reference(&stores, "artifacts/job1.bin", None).unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        // Foreign: a job of another project's store.
        let other_dir = dir.join("other-jobs");
        let other =
            JobStore::open(&other_dir, "project-other", crate::jobs::default_cap()).unwrap();
        let foreign_input = JobInput::Cinematic(CinematicInput {
            frame: 1,
            count: 960,
            fps: 24,
            end_cm: 550,
        });
        let foreign_intention = JobIntention {
            project_id: "project-other".to_string(),
            owner: "alice".to_string(),
            idempotency_key: "foreign-1".to_string(),
            base_revision: "revision-other".to_string(),
            backend: crate::jobs::FAKE_BACKEND.to_string(),
            input: foreign_input,
            input_digest: crate::jobs::job_input_digest(&foreign_input),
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
        let err = inspect_granted_reference(&fixed_only, &format!("job:{job1}:{digest1}"), None)
            .unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        // Stale: bytes moved; unavailable: artifact deleted.
        let artifact1 = dir.join("jobs").join(format!("artifacts/{job1}.bin"));
        let bytes1 = fs::read(&artifact1).unwrap();
        fs::write(&artifact1, b"tampered").unwrap();
        let err = inspect_job_reference(&store, &grant, today, &job1, &digest1, None).unwrap_err();
        assert_eq!(err.code, PROV_STALE_REFERENCE);
        fs::write(&artifact1, &bytes1).unwrap();
        fs::remove_file(&artifact1).unwrap();
        let err = inspect_job_reference(&store, &grant, today, &job1, &digest1, None).unwrap_err();
        assert_eq!(err.code, PROV_UNAVAILABLE);
        fs::write(&artifact1, &bytes1).unwrap();
        // Candidate references: unknown id foreign, corrupt record stale.
        let cand_dir = dir.join("candidates");
        fs::create_dir_all(cand_dir.join("candidates")).unwrap();
        let unknown_id = "c".repeat(64);
        let err = inspect_candidate_reference(&cand_dir, None, &unknown_id, None).unwrap_err();
        assert_eq!(err.code, PROV_FOREIGN_REFERENCE);
        fs::write(
            cand_dir
                .join("candidates")
                .join(format!("{unknown_id}.json")),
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
