//! Reversible, revision-bound proposals for declared JSON documents
//! (SAI-063).
//!
//! A [`Proposal`] binds a candidate document (`after`) to the exact
//! document it was made against: `base_revision` is the content hash
//! ([`revision`]) of `before`, and the candidate only previews or
//! accepts while the current document still equals `before`. A
//! proposal may additionally bind its dependencies through the
//! SAI-061 [`ContextBinding`] (one SAI-047 document revision for the
//! catalog and one for the composition): while bound, preview and
//! acceptance refuse with `stale_context` whenever the supplied
//! catalog or composition no longer matches the binding, exactly as
//! [`crate::cinematic_context::verify_binding`] does. There is no
//! parallel binding type here.
//!
//! # Preview is independent of acceptance
//!
//! [`preview`] (and [`candidate`], its value-only form) is read-only:
//! it validates the proposal, verifies the base revision and the
//! dependency binding, computes a scoped diff (JSON-pointer paths,
//! charged one unit per visited node to the shared
//! [`OperationContext`], SAI-048) and returns the candidate. It
//! writes nothing, publishes nothing and approves nothing, whether
//! or not an approved take protects the document.
//!
//! [`accept`] is the explicit act. It re-verifies freshness, then
//! publishes the accepted record through the atomic publication
//! seam ([`crate::publish::publish_new`]: synced temporary plus hard
//! link, never overwriting) as `<base_revision>.json` inside the
//! caller's accepted directory. That name is a per-base claim: two
//! concurrent acceptances of different proposals on the same base
//! produce exactly one winner and one `proposal_conflict` refusal;
//! repeating the same acceptance is an idempotent replay. The
//! original document is never written — acceptance only ever adds
//! the record — and the inverse proposal ([`reverse`]) accepts back
//! toward the original under its own base claim. A crash during
//! publication leaves no destination and no visible partial record;
//! [`crate::publish::publish_new`] reclaims its provably stale
//! temporaries on the next attempt.
//!
//! # Protection derives from the take store, not the caller
//!
//! Film-backed documents use [`accept_film_proposal`], which takes
//! no caller-supplied protection flag at all: it derives the
//! effective montage from the take store itself through
//! [`crate::takes::authority`] (the selected take rebuilt from its
//! chain, or the original when nothing is selected). A proposal
//! whose `before` is not that effective document is refused —
//! `protected_take` when an approved take is selected, so the
//! approved take is preserved untouched, `stale_proposal` otherwise.
//! A proposal made against the effectively selected montage may
//! accept; publishing its record never moves the take selection.
//! Generic documents use [`accept`], which applies the same
//! freshness and dependency rules without a take store.
//!
//! # Limits
//!
//! Proposals are bounded ([`MAX_PROPOSAL_BYTES`] serialized) and
//! diffs are bounded ([`MAX_DIFF_PATHS`] entries); oversized or
//! malformed proposals are rejected with stable codes before any
//! work. This module does not approve takes, infer narrative
//! facts, or keep history beyond the accepted records — it is not
//! a version-control clone.
use crate::cinematic_composition::{Catalog, Composition};
use crate::cinematic_context::{ContextBinding, verify_binding};
use crate::film::Film;
use crate::operation::{OperationContext, OperationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

/// Stable code: the proposal itself is malformed (unknown version,
/// empty intent, no-op change, or a base revision that is not a
/// content hash).
pub const INVALID_PROPOSAL: &str = "invalid_proposal";
/// Stable code: the proposal or its scoped diff exceeds the
/// declared bounds ([`MAX_PROPOSAL_BYTES`], [`MAX_DIFF_PATHS`]).
pub const PROPOSAL_TOO_LARGE: &str = "proposal_too_large";
/// Stable code: the current document is no longer the proposal's
/// base (`before` moved).
pub const STALE_PROPOSAL: &str = "stale_proposal";
/// Stable code: an approved take is selected in the store and the
/// proposal was not made against its effective montage; accepting
/// it would clobber the approved take, so nothing is published.
pub const PROTECTED_TAKE: &str = "protected_take";
/// Stable code: another acceptance already claimed this base
/// revision with a different proposal.
pub const PROPOSAL_CONFLICT: &str = "proposal_conflict";
/// Stable code: reading or publishing the accepted record failed.
pub const PROPOSAL_STORE_ERROR: &str = "proposal_store_error";

/// Schema of preview reports.
pub const PREVIEW_SCHEMA: &str = "saiakera.proposal-preview.v1";
/// Schema of acceptance reports.
pub const ACCEPT_SCHEMA: &str = "saiakera.proposal-accept.v1";
/// Schema of the accepted-record files acceptance publishes.
pub const ACCEPTED_SCHEMA: &str = "saiakera.proposal-accepted.v1";

/// Maximum serialized size of a proposal, in bytes. A proposal over
/// the bound is rejected with [`PROPOSAL_TOO_LARGE`] before any
/// diffing; the whole proposal (before, after, intent, binding) is
/// what gets measured.
pub const MAX_PROPOSAL_BYTES: usize = 1_048_576;
/// Maximum number of entries in a scoped diff. A diff over the
/// bound is rejected with [`PROPOSAL_TOO_LARGE`] instead of being
/// truncated, so a preview never silently hides part of a change.
pub const MAX_DIFF_PATHS: usize = 1024;

/// Rejection of a proposal operation, with a stable code and the
/// same serialized shape as the other module errors:
/// `{"error": {"code", "message"}}`. Operation codes
/// (`operation_cancelled`, `operation_budget_exceeded`) propagate
/// unchanged from the shared [`OperationContext`], as do
/// `stale_context` from SAI-061 and take-store codes from
/// [`crate::takes`].
#[derive(Debug, Clone)]
pub struct ProposalError {
    /// Stable code (one of this module's constants, a
    /// `cinematic_context`, `takes` or `operation` code).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}

impl ProposalError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for ProposalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for ProposalError {}
impl Serialize for ProposalError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

impl From<OperationError> for ProposalError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<crate::takes::TakesError> for ProposalError {
    fn from(error: crate::takes::TakesError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

fn store_err(message: impl Into<String>) -> ProposalError {
    ProposalError::new(PROPOSAL_STORE_ERROR, message)
}

/// A reversible, revision-bound proposal for one declared JSON
/// document: the candidate `after`, the exact `before` it was made
/// against, its content revision, and optionally the SAI-061
/// catalog/composition [`ContextBinding`] it depends on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// Proposal format version; only version 1 is admitted.
    pub version: u32,
    /// Content revision of `before` (see [`revision`]).
    pub base_revision: String,
    /// Declared reason for the change; never empty.
    pub intent: String,
    /// The document the proposal was made against.
    pub before: Value,
    /// The candidate document.
    pub after: Value,
    /// Catalog/composition revisions this proposal depends on,
    /// when the document has such dependencies (SAI-061).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<ContextBinding>,
}

/// Content revision of a declared JSON document: Blake3 over its
/// canonical serialization (object keys in `serde_json` map order,
/// so formatting and key order never rotate it; any declared
/// content edit does). This is the SAI-047 document-revision model
/// applied to a JSON value: identity of the declared content
/// alone, decoupled from source text, caches and fingerprints —
/// the same recipe the typed `Film`/`Brief` revisions follow over
/// their canonical bytes.
pub fn revision(document: &Value) -> String {
    blake3::hash(&serde_json::to_vec(document).expect("JSON value serializes"))
        .to_hex()
        .to_string()
}

/// Whether `text` has the shape of a [`revision`] output (64
/// lowercase hex digits, so it can also name a file safely).
fn valid_revision_shape(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validates a proposal on its own terms, before any document is
/// consulted: admitted version, non-empty intent, a real change,
/// a well-shaped base revision, and the serialized size bound.
/// Fails with [`INVALID_PROPOSAL`] or [`PROPOSAL_TOO_LARGE`].
pub fn validate(proposal: &Proposal) -> Result<(), ProposalError> {
    if proposal.version != 1 {
        return Err(ProposalError::new(
            INVALID_PROPOSAL,
            format!(
                "proposal declares version {} and only version 1 is admitted",
                proposal.version
            ),
        ));
    }
    if proposal.intent.trim().is_empty() {
        return Err(ProposalError::new(
            INVALID_PROPOSAL,
            "proposal requires a non-empty intent",
        ));
    }
    if proposal.before == proposal.after {
        return Err(ProposalError::new(
            INVALID_PROPOSAL,
            "proposal requires a change: before and after are identical",
        ));
    }
    if !valid_revision_shape(&proposal.base_revision) {
        return Err(ProposalError::new(
            INVALID_PROPOSAL,
            "proposal base_revision is not a document content revision",
        ));
    }
    let bytes = serde_json::to_vec(proposal)
        .map_err(|e| ProposalError::new(INVALID_PROPOSAL, format!("proposal: {e}")))?;
    if bytes.len() > MAX_PROPOSAL_BYTES {
        return Err(ProposalError::new(
            PROPOSAL_TOO_LARGE,
            format!(
                "proposal serializes to {} bytes and the bound is {MAX_PROPOSAL_BYTES}",
                bytes.len()
            ),
        ));
    }
    Ok(())
}

/// Builds a proposal of `after` against `before` with no dependency
/// binding. Rejected when the intent is empty, the change is a
/// no-op, or the proposal exceeds [`MAX_PROPOSAL_BYTES`].
pub fn propose(before: Value, after: Value, intent: String) -> Result<Proposal, ProposalError> {
    propose_inner(before, after, intent, None)
}

/// Builds a proposal bound to catalog/composition revisions (see
/// [`crate::cinematic_context::ContextBinding`]): preview and
/// acceptance will refuse with `stale_context` once either
/// document moves from `binding`.
pub fn propose_with_binding(
    before: Value,
    after: Value,
    intent: String,
    binding: ContextBinding,
) -> Result<Proposal, ProposalError> {
    propose_inner(before, after, intent, Some(binding))
}

fn propose_inner(
    before: Value,
    after: Value,
    intent: String,
    dependencies: Option<ContextBinding>,
) -> Result<Proposal, ProposalError> {
    let proposal = Proposal {
        version: 1,
        base_revision: revision(&before),
        intent,
        before,
        after,
        dependencies,
    };
    validate(&proposal)?;
    Ok(proposal)
}

/// What one scoped-diff entry says about its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    /// The path exists only in `before`.
    Removed,
    /// The path exists only in `after`.
    Added,
    /// The path exists in both with different values.
    Changed,
}

/// One entry of a scoped diff: a JSON-pointer path (`/a/0/b`, the
/// empty path for the document root) and the values either side
/// declares there. Entries are sorted by path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiffEntry {
    /// JSON-pointer path of the change.
    pub path: String,
    /// Whether the path was removed, added or changed.
    pub kind: DiffKind,
    /// Value in `before`, when the path exists there.
    pub before: Option<Value>,
    /// Value in `after`, when the path exists there.
    pub after: Option<Value>,
}

/// Escapes one JSON-pointer segment (RFC 6901).
fn escape_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn push_entry(out: &mut Vec<DiffEntry>, entry: DiffEntry) -> Result<(), ProposalError> {
    out.push(entry);
    if out.len() > MAX_DIFF_PATHS {
        return Err(ProposalError::new(
            PROPOSAL_TOO_LARGE,
            format!(
                "the scoped diff exceeds {MAX_DIFF_PATHS} paths; \
                 the proposal is rejected instead of truncated"
            ),
        ));
    }
    Ok(())
}

/// Computes the scoped diff between `before` and `after` without
/// recursion: objects by sorted key union, arrays by index. Every
/// compared pair (and every added or removed leaf) is charged one
/// unit to `ctx` before it is examined, so cancellation and budget
/// exhaustion abort with their stable codes and no partial diff.
pub fn scoped_diff(
    before: &Value,
    after: &Value,
    ctx: &OperationContext,
) -> Result<Vec<DiffEntry>, ProposalError> {
    let mut out: Vec<DiffEntry> = Vec::new();
    let mut stack: Vec<(String, &Value, &Value)> = vec![(String::new(), before, after)];
    while let Some((path, b, a)) = stack.pop() {
        ctx.charge(1)?;
        if b == a {
            continue;
        }
        match (b, a) {
            (Value::Object(bm), Value::Object(am)) => {
                let keys: BTreeSet<&String> = bm.keys().chain(am.keys()).collect();
                for key in keys {
                    let child = format!("{path}/{}", escape_segment(key));
                    match (bm.get(key), am.get(key)) {
                        (Some(bv), Some(av)) => stack.push((child, bv, av)),
                        (Some(bv), None) => {
                            ctx.charge(1)?;
                            push_entry(
                                &mut out,
                                DiffEntry {
                                    path: child,
                                    kind: DiffKind::Removed,
                                    before: Some(bv.clone()),
                                    after: None,
                                },
                            )?;
                        }
                        (None, Some(av)) => {
                            ctx.charge(1)?;
                            push_entry(
                                &mut out,
                                DiffEntry {
                                    path: child,
                                    kind: DiffKind::Added,
                                    before: None,
                                    after: Some(av.clone()),
                                },
                            )?;
                        }
                        (None, None) => {}
                    }
                }
            }
            (Value::Array(ba), Value::Array(aa)) => {
                let common = ba.len().min(aa.len());
                for i in (0..common).rev() {
                    stack.push((format!("{path}/{i}"), &ba[i], &aa[i]));
                }
                for (i, bv) in ba.iter().enumerate().skip(common) {
                    ctx.charge(1)?;
                    push_entry(
                        &mut out,
                        DiffEntry {
                            path: format!("{path}/{i}"),
                            kind: DiffKind::Removed,
                            before: Some(bv.clone()),
                            after: None,
                        },
                    )?;
                }
                for (i, av) in aa.iter().enumerate().skip(common) {
                    ctx.charge(1)?;
                    push_entry(
                        &mut out,
                        DiffEntry {
                            path: format!("{path}/{i}"),
                            kind: DiffKind::Added,
                            before: None,
                            after: Some(av.clone()),
                        },
                    )?;
                }
            }
            _ => {
                push_entry(
                    &mut out,
                    DiffEntry {
                        path,
                        kind: DiffKind::Changed,
                        before: Some(b.clone()),
                        after: Some(a.clone()),
                    },
                )?;
            }
        }
    }
    out.sort_by(|x, y| x.path.cmp(&y.path));
    Ok(out)
}

/// Verifies the SAI-061 dependency binding of a proposal against
/// the current catalog and composition. A bound proposal with no
/// current documents supplied cannot be verified and is refused
/// with `stale_context` rather than trusted blindly; an unbound
/// proposal declares no dependencies to verify.
fn verify_dependencies(
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
) -> Result<(), ProposalError> {
    match (&proposal.dependencies, dependencies) {
        (None, _) => Ok(()),
        (Some(bound), Some((catalog, composition))) => verify_binding(bound, catalog, composition)
            .map_err(|e| ProposalError {
                code: e.code,
                message: e.message,
            }),
        (Some(_), None) => Err(ProposalError::new(
            crate::cinematic_context::STALE_CONTEXT,
            "the proposal is bound to catalog/composition revisions \
             but no current documents were supplied to verify them",
        )),
    }
}

/// Freshness shared by preview and acceptance: the proposal is
/// well-formed, `current` is still exactly its `before` (revision
/// and value), and its dependency binding still verifies. Returns
/// the charged scoped diff on success.
fn fresh_diff(
    current: &Value,
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
    ctx: &OperationContext,
) -> Result<Vec<DiffEntry>, ProposalError> {
    validate(proposal)?;
    if revision(current) != proposal.base_revision || current != &proposal.before {
        return Err(ProposalError::new(
            STALE_PROPOSAL,
            format!(
                "the document is no longer at base revision {}; \
                 the proposal was made against {}",
                revision(current),
                proposal.base_revision
            ),
        ));
    }
    verify_dependencies(proposal, dependencies)?;
    scoped_diff(&proposal.before, &proposal.after, ctx)
}

/// Report of a preview: the candidate and its scoped diff against
/// the document it was made against. Producing it has no side
/// effects and decides nothing about acceptance.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct PreviewReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Base revision the proposal was made against.
    pub base_revision: String,
    /// Content revision of the candidate document.
    pub candidate_revision: String,
    /// The candidate document (`after`), unchanged.
    pub candidate: Value,
    /// Scoped diff from `before` to `after`, sorted by path.
    pub diff: Vec<DiffEntry>,
    /// Dependency binding the proposal carries, if any.
    pub dependencies: Option<ContextBinding>,
}

/// Previews a proposal against the current document: validates it,
/// refuses a stale base revision or a stale catalog/composition
/// binding, and computes the scoped diff (charged to `ctx`).
///
/// Preview is independent of acceptance and pure: it never writes,
/// publishes or approves anything, and an approved take protecting
/// the document does not block it — protection is enforced at
/// acceptance ([`accept_film_proposal`]), where it is derived from
/// the take store.
pub fn preview(
    current: &Value,
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
    ctx: &OperationContext,
) -> Result<PreviewReport, ProposalError> {
    let diff = fresh_diff(current, proposal, dependencies, ctx)?;
    Ok(PreviewReport {
        schema: PREVIEW_SCHEMA,
        base_revision: proposal.base_revision.clone(),
        candidate_revision: revision(&proposal.after),
        candidate: proposal.after.clone(),
        diff,
        dependencies: proposal.dependencies.clone(),
    })
}

/// Returns the candidate document only; the caller must still
/// explicitly accept it (see [`accept`]) to publish anything. The
/// freshness and diff rules are exactly [`preview`]'s.
pub fn candidate(
    current: &Value,
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
    ctx: &OperationContext,
) -> Result<Value, ProposalError> {
    Ok(preview(current, proposal, dependencies, ctx)?.candidate)
}

/// The inverse proposal: `after` back to `before`, with the same
/// dependency binding. A malformed proposal — including one whose
/// base revision no longer derives from its own `before` — is
/// rejected instead of being reversed blindly.
pub fn reverse(proposal: &Proposal) -> Result<Proposal, ProposalError> {
    validate(proposal)?;
    if revision(&proposal.before) != proposal.base_revision {
        return Err(ProposalError::new(
            STALE_PROPOSAL,
            "the proposal base revision does not derive from its before document",
        ));
    }
    propose_inner(
        proposal.after.clone(),
        proposal.before.clone(),
        format!("Reverse: {}", proposal.intent),
        proposal.dependencies.clone(),
    )
}

/// Identity of an acceptance: Blake3 over the base revision, the
/// accepted content and the dependency revisions. Repeating the
/// same acceptance derives the same identity and is recognized as
/// a replay; a different change on the same base derives a
/// different identity and conflicts with the claim already there.
fn proposal_id_for(proposal: &Proposal) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:creative-proposal-accept:v1");
    h.update(proposal.base_revision.as_bytes());
    h.update(&[0]);
    h.update(&serde_json::to_vec(&proposal.after).expect("accepted document serializes"));
    h.update(&[0]);
    match &proposal.dependencies {
        Some(bound) => {
            h.update(bound.catalog_revision.as_bytes());
            h.update(&[0]);
            h.update(bound.composition_revision.as_bytes());
        }
        None => {
            h.update(b"unbound");
        }
    }
    h.finalize().to_hex().to_string()
}

/// The accepted record published by an acceptance: full provenance
/// of the act (base, candidate, intent, binding and scoped diff),
/// immutable once published under its per-base claim name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AcceptedProposal {
    /// Identifier of the record schema.
    pub schema: String,
    /// Identity of the accepted proposal (see `proposal_id_for`).
    pub proposal_id: String,
    /// Base revision the proposal was made against.
    pub base_revision: String,
    /// Content revision of the accepted document.
    pub accepted_revision: String,
    /// Declared intent of the accepted proposal.
    pub intent: String,
    /// Dependency binding the proposal carries, if any.
    pub dependencies: Option<ContextBinding>,
    /// The document it was made against.
    pub before: Value,
    /// The accepted document.
    pub after: Value,
    /// Scoped diff charged and verified at acceptance.
    pub diff: Vec<DiffEntry>,
}

/// Report of an acceptance ([`accept`], [`accept_film_proposal`]).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct AcceptReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identity of the accepted proposal.
    pub proposal_id: String,
    /// Base revision the proposal was made against.
    pub base_revision: String,
    /// Content revision of the accepted document.
    pub accepted_revision: String,
    /// Path of the published accepted record.
    pub destination: String,
    /// Whether this call replayed an already published acceptance.
    pub idempotent_replay: bool,
    /// Number of scoped-diff paths verified at acceptance.
    pub diff_paths: usize,
    /// Take selected in the store at acceptance, when the
    /// acceptance derived its authority from a take store.
    pub selected_take_id: Option<String>,
    /// Dependency binding the proposal carries, if any.
    pub dependencies: Option<ContextBinding>,
}

/// Simulated interruption point during publication. Only the
/// module tests build it; the public entry points never do.
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FailPoint {
    /// Cut with the publication temporary half-written: the
    /// destination must never appear partial.
    DuringPublishWrite,
}

/// Publishes the accepted record for a fresh proposal under its
/// per-base claim name `<base_revision>.json` in `accepted_dir`,
/// through the atomic publication seam (synced temporary plus hard
/// link; an existing destination is never overwritten). The first
/// acceptance on a base wins; repeating the same acceptance is an
/// idempotent replay, and a different proposal on the same base is
/// a [`PROPOSAL_CONFLICT`] refusal that touches nothing.
fn publish_acceptance(
    proposal: &Proposal,
    diff: Vec<DiffEntry>,
    accepted_dir: &Path,
    selected_take_id: Option<String>,
    failpoint: Option<FailPoint>,
) -> Result<AcceptReport, ProposalError> {
    let proposal_id = proposal_id_for(proposal);
    let record = AcceptedProposal {
        schema: ACCEPTED_SCHEMA.to_string(),
        proposal_id: proposal_id.clone(),
        base_revision: proposal.base_revision.clone(),
        accepted_revision: revision(&proposal.after),
        intent: proposal.intent.clone(),
        dependencies: proposal.dependencies.clone(),
        before: proposal.before.clone(),
        after: proposal.after.clone(),
        diff: diff.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&record)
        .map_err(|e| store_err(format!("Cannot serialize the accepted record: {e}")))?;
    bytes.push(b'\n');
    fs::create_dir_all(accepted_dir).map_err(|e| {
        store_err(format!(
            "Cannot create the accepted directory {}: {e}",
            accepted_dir.display()
        ))
    })?;
    // The base revision passed shape validation, so the claim name
    // is a plain file name inside the accepted directory.
    let destination = accepted_dir.join(format!("{}.json", proposal.base_revision));
    let publish_result = crate::publish::publish_new(&destination, |file| {
        use std::io::Write as _;
        if failpoint == Some(FailPoint::DuringPublishWrite) {
            // Simulated cut: half the record reaches the temporary,
            // the destination must still never appear.
            let _ = file.write_all(&bytes[..bytes.len() / 2]);
            return Err(io::Error::other(
                "simulated crash during publication (test)",
            ));
        }
        file.write_all(&bytes)
    });
    let report = |idempotent_replay: bool| AcceptReport {
        schema: ACCEPT_SCHEMA,
        proposal_id: proposal_id.clone(),
        base_revision: proposal.base_revision.clone(),
        accepted_revision: record.accepted_revision.clone(),
        destination: destination.display().to_string(),
        idempotent_replay,
        diff_paths: diff.len(),
        selected_take_id: selected_take_id.clone(),
        dependencies: proposal.dependencies.clone(),
    };
    match publish_result {
        Ok(()) => Ok(report(false)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let raw = fs::read(&destination).map_err(|read_err| {
                store_err(format!(
                    "Cannot read the accepted record {}: {read_err}",
                    destination.display()
                ))
            })?;
            let existing: AcceptedProposal = serde_json::from_slice(&raw).map_err(|_| {
                ProposalError::new(
                    PROPOSAL_CONFLICT,
                    format!(
                        "an acceptance for base revision {} already exists \
                         and is not readable as an accepted record",
                        proposal.base_revision
                    ),
                )
            })?;
            if existing.proposal_id == proposal_id
                && existing.base_revision == proposal.base_revision
                && existing.after == proposal.after
            {
                Ok(report(true))
            } else {
                Err(ProposalError::new(
                    PROPOSAL_CONFLICT,
                    format!(
                        "base revision {} was already accepted with a different \
                         proposal; this acceptance does not clobber it",
                        proposal.base_revision
                    ),
                ))
            }
        }
        Err(e) => Err(store_err(format!(
            "Cannot publish the accepted record {}: {e}",
            destination.display()
        ))),
    }
}

/// Explicitly accepts a fresh proposal for a generic document and
/// publishes its record under the per-base claim in `accepted_dir`
/// (see the module docs). The original document is never written.
/// Stale base revisions and stale dependency bindings are refused
/// before anything is created.
pub fn accept(
    current: &Value,
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
    ctx: &OperationContext,
    accepted_dir: &Path,
) -> Result<AcceptReport, ProposalError> {
    accept_inner(
        current,
        proposal,
        dependencies,
        ctx,
        accepted_dir,
        None,
        None,
    )
}

fn accept_inner(
    current: &Value,
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
    ctx: &OperationContext,
    accepted_dir: &Path,
    selected_take_id: Option<String>,
    failpoint: Option<FailPoint>,
) -> Result<AcceptReport, ProposalError> {
    let diff = fresh_diff(current, proposal, dependencies, ctx)?;
    publish_acceptance(proposal, diff, accepted_dir, selected_take_id, failpoint)
}

/// Explicitly accepts a proposal for a film-backed document,
/// deriving protection from the take store itself: the effective
/// montage is read from `store` through [`crate::takes::authority`]
/// (selected take rebuilt from its chain, or the original), never
/// from a caller-supplied flag. A proposal not made against that
/// effective document is refused — [`PROTECTED_TAKE`] while an
/// approved take is selected, [`STALE_PROPOSAL`] otherwise — and
/// nothing is published. A proposal made against the effective
/// montage accepts and publishes its record; the take selection
/// itself is never moved here, so approved takes are preserved.
pub fn accept_film_proposal(
    film: &Film,
    proposal: &Proposal,
    dependencies: Option<(&Catalog, &Composition)>,
    store: &Path,
    ctx: &OperationContext,
    accepted_dir: &Path,
) -> Result<AcceptReport, ProposalError> {
    validate(proposal)?;
    verify_dependencies(proposal, dependencies)?;
    let authority = crate::takes::authority(film, store)?;
    let current = serde_json::to_value(&authority.effective)
        .map_err(|e| store_err(format!("Cannot serialize the effective film: {e}")))?;
    if revision(&current) != proposal.base_revision || current != proposal.before {
        return Err(if authority.protected {
            ProposalError::new(
                PROTECTED_TAKE,
                format!(
                    "an approved take ({}) is selected and its effective revision is {}; \
                     the proposal was made against {} and accepting it would clobber \
                     the approved take",
                    authority
                        .selected_take_id
                        .as_ref()
                        .map(|t| t.as_str())
                        .unwrap_or("unknown"),
                    authority.effective_revision,
                    proposal.base_revision
                ),
            )
        } else {
            ProposalError::new(
                STALE_PROPOSAL,
                format!(
                    "the effective document is at revision {} and the proposal \
                     was made against {}",
                    authority.effective_revision, proposal.base_revision
                ),
            )
        });
    }
    let diff = scoped_diff(&proposal.before, &proposal.after, ctx)?;
    publish_acceptance(
        proposal,
        diff,
        accepted_dir,
        authority.selected_take_id.as_ref().map(|t| t.to_string()),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::{ExpectedMeasures, FilmPatch, ShotId};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn ctx() -> OperationContext {
        OperationContext::unlimited()
    }

    /// Unique temporary directory per test.
    fn temp_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai063-proposal-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Recursive byte-by-byte snapshot of a directory tree: a
    /// missing directory snapshots as empty.
    fn snapshot_dir(root: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .to_string();
                    out.push((rel, fs::read(&path).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// The catalog and composition of the action-cinema example,
    /// loaded through the SAI-060 bounded loaders.
    fn example_documents() -> (Catalog, Composition) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/examples/action-cinema");
        let load_ctx = ctx();
        let catalog =
            crate::cinematic_composition::load_catalog(&dir.join("project.json"), &load_ctx)
                .unwrap();
        let composition = crate::cinematic_composition::load_composition(
            &dir.join("04-station-duel/solution.composition.json"),
            &load_ctx,
        )
        .unwrap();
        (catalog, composition)
    }

    #[test]
    fn reversible_candidate() {
        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let p = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        let context = ctx();
        assert_eq!(candidate(&a, &p, None, &context).unwrap(), b);
        assert_eq!(
            candidate(&b, &reverse(&p).unwrap(), None, &context).unwrap(),
            a
        );
        let report = preview(&a, &p, None, &context).unwrap();
        assert_eq!(report.candidate, b);
        assert_eq!(report.candidate_revision, revision(&b));
        assert_eq!(report.diff.len(), 1);
        assert_eq!(report.diff[0].path, "/camera");
        assert_eq!(report.diff[0].kind, DiffKind::Changed);
    }

    #[test]
    fn stale_and_protected_rejected() {
        let a = json!({"camera":"wide"});
        let p = propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        let context = ctx();
        // A stale base is refused with its stable code. (The old
        // caller-supplied protection boolean no longer exists:
        // film protection is derived from the take store at
        // acceptance, covered by
        // `protection_derives_from_take_store_not_the_caller`.)
        let err = candidate(&json!({"camera":"other"}), &p, None, &context).unwrap_err();
        assert_eq!(err.code, STALE_PROPOSAL, "{err:?}");
    }

    /// SAI-096 P2 (pilot SAI-067): the stale message named the current
    /// revision as the base and the base revision as current. It must
    /// name the document's present revision first and the revision the
    /// proposal was made against (its `base_revision`) second.
    #[test]
    fn sai096_stale_proposal_message_labels_current_and_base_correctly() {
        let a = json!({"camera":"wide"});
        let current = json!({"camera":"other"});
        let p = propose(a, json!({"camera":"close"}), "Closer view".into()).unwrap();
        let err = candidate(&current, &p, None, &ctx()).unwrap_err();
        assert_eq!(err.code, STALE_PROPOSAL, "{err:?}");
        let expected = format!(
            "the document is no longer at base revision {}; \
             the proposal was made against {}",
            revision(&current),
            p.base_revision
        );
        assert_eq!(err.message, expected);
    }

    #[test]
    fn rejects_noop_and_tampered_base() {
        let a = json!({"camera":"wide"});
        let context = ctx();
        assert_eq!(
            propose(a.clone(), a.clone(), "No change".into())
                .unwrap_err()
                .code,
            INVALID_PROPOSAL
        );
        let mut p = propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        p.base_revision = "invalid".into();
        assert!(candidate(&a, &p, None, &context).is_err());
        assert!(reverse(&p).is_err());
        // A well-shaped but wrong base is stale, not malformed.
        let mut p = propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        p.base_revision = "0".repeat(64);
        assert_eq!(
            candidate(&a, &p, None, &context).unwrap_err().code,
            STALE_PROPOSAL
        );
        assert!(reverse(&p).is_err());
    }

    /// AC1: a stale base revision rejects both preview and
    /// acceptance, and acceptance creates nothing.
    #[test]
    fn stale_base_revision_rejects_preview_and_acceptance() {
        let a = json!({"camera":"wide"});
        let p = propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        let context = ctx();
        let moved = json!({"camera":"other"});
        assert_eq!(
            preview(&moved, &p, None, &context).unwrap_err().code,
            STALE_PROPOSAL
        );
        let root = temp_dir("stale-base");
        let accepted_dir = root.join("accepted");
        assert_eq!(
            accept(&moved, &p, None, &context, &accepted_dir)
                .unwrap_err()
                .code,
            STALE_PROPOSAL
        );
        assert!(
            !accepted_dir.exists(),
            "a refused acceptance creates no accepted directory"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// AC1: a stale catalog/composition dependency rejects preview
    /// and acceptance with the SAI-061 `stale_context` code.
    #[test]
    fn stale_dependency_rejects_preview_and_acceptance() {
        let (catalog, composition) = example_documents();
        let context = ctx();
        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let bound = crate::cinematic_context::binding(&catalog, &composition);
        let p = propose_with_binding(a.clone(), b.clone(), "Closer view".into(), bound.clone())
            .unwrap();
        assert!(preview(&a, &p, Some((&catalog, &composition)), &context).is_ok());

        // A binding that no longer matches the documents is stale.
        let mut moved = bound;
        moved.catalog_revision = "0".repeat(64);
        let stale =
            propose_with_binding(a.clone(), b.clone(), "Closer view".into(), moved).unwrap();
        let err = preview(&a, &stale, Some((&catalog, &composition)), &context).unwrap_err();
        assert_eq!(err.code, crate::cinematic_context::STALE_CONTEXT, "{err:?}");
        // A bound proposal with no documents supplied to verify
        // against is not trusted either.
        let err = preview(&a, &p, None, &context).unwrap_err();
        assert_eq!(err.code, crate::cinematic_context::STALE_CONTEXT);

        let root = temp_dir("stale-dep");
        let accepted_dir = root.join("accepted");
        let err = accept(
            &a,
            &stale,
            Some((&catalog, &composition)),
            &context,
            &accepted_dir,
        )
        .unwrap_err();
        assert_eq!(err.code, crate::cinematic_context::STALE_CONTEXT);
        assert!(!accepted_dir.exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// AC3: preview and candidate are side-effect free — a full
    /// filesystem snapshot of the working tree is unchanged, and
    /// no accepted directory or store appears.
    #[test]
    fn preview_and_candidate_have_no_side_effects() {
        let root = temp_dir("preview-pure");
        let a = json!({"camera":"wide", "nested":{"trim":1}});
        let b = json!({"camera":"close", "nested":{"trim":2}});
        fs::write(
            root.join("document.json"),
            serde_json::to_vec_pretty(&a).unwrap(),
        )
        .unwrap();
        let p = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        let before = snapshot_dir(&root);
        let context = ctx();
        assert!(preview(&a, &p, None, &context).is_ok());
        assert!(candidate(&a, &p, None, &context).is_ok());
        assert!(reverse(&p).is_ok());
        assert_eq!(snapshot_dir(&root), before, "preview changed files");
        assert!(!root.join("accepted").exists());
        assert!(!root.join("store").exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// AC3: malformed proposals are rejected, including a tampered
    /// inverse whose base no longer derives from its `before`.
    #[test]
    fn malformed_proposals_are_rejected() {
        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let context = ctx();

        let mut wrong_version = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        wrong_version.version = 99;
        assert_eq!(validate(&wrong_version).unwrap_err().code, INVALID_PROPOSAL);
        assert_eq!(
            candidate(&a, &wrong_version, None, &context)
                .unwrap_err()
                .code,
            INVALID_PROPOSAL
        );

        assert_eq!(
            propose(a.clone(), b.clone(), "   ".into())
                .unwrap_err()
                .code,
            INVALID_PROPOSAL
        );

        // Unknown fields never parse into a proposal.
        let text =
            serde_json::to_string(&propose(a.clone(), b.clone(), "Closer view".into()).unwrap())
                .unwrap();
        let with_extra = text.replace("\"version\":1", "\"version\":1,\"surprise\":true");
        assert!(serde_json::from_str::<Proposal>(&with_extra).is_err());

        // Tampering `before` without re-deriving the base makes
        // both candidate and reverse refuse (owner regression
        // guard: malformed inverses stay rejected).
        let mut tampered = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        tampered.before = json!({"camera":"forged"});
        assert!(candidate(&a, &tampered, None, &context).is_err());
        assert!(reverse(&tampered).is_err());
    }

    /// AC3: an oversized proposal is rejected at proposal time and
    /// again when a tampered oversized copy is presented.
    #[test]
    fn oversized_proposal_is_rejected() {
        let a = json!({"camera":"wide"});
        let big = "x".repeat(MAX_PROPOSAL_BYTES + 1);
        let err = propose(a.clone(), json!({"data": big.clone()}), "Huge".into()).unwrap_err();
        assert_eq!(err.code, PROPOSAL_TOO_LARGE, "{err:?}");

        let mut tampered =
            propose(a.clone(), json!({"camera":"close"}), "Closer view".into()).unwrap();
        tampered.after = json!({"data": big});
        let context = ctx();
        assert_eq!(
            candidate(&a, &tampered, None, &context).unwrap_err().code,
            PROPOSAL_TOO_LARGE
        );
    }

    /// AC2: explicit acceptance publishes an accepted record and
    /// the inverse acceptance publishes its own; the original
    /// document file is byte-identical throughout, and repeating
    /// an acceptance is an idempotent replay.
    #[test]
    fn accept_and_inverse_round_trip_preserve_original() {
        let root = temp_dir("round-trip");
        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let document = root.join("document.json");
        let original_bytes = serde_json::to_vec_pretty(&a).unwrap();
        fs::write(&document, &original_bytes).unwrap();
        let accepted_dir = root.join("accepted");
        let context = ctx();

        let p = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        let accepted = accept(&a, &p, None, &context, &accepted_dir).unwrap();
        assert!(!accepted.idempotent_replay);
        assert_eq!(accepted.accepted_revision, revision(&b));
        assert_eq!(accepted.diff_paths, 1);
        let record: AcceptedProposal =
            serde_json::from_slice(&fs::read(&accepted.destination).unwrap()).unwrap();
        assert_eq!(record.after, b);
        assert_eq!(record.before, a);
        assert_eq!(record.proposal_id, accepted.proposal_id);
        assert_eq!(fs::read(&document).unwrap(), original_bytes);

        let inverse = reverse(&p).unwrap();
        let reversed = accept(&b, &inverse, None, &context, &accepted_dir).unwrap();
        assert!(!reversed.idempotent_replay);
        assert_eq!(reversed.accepted_revision, revision(&a));
        assert_eq!(fs::read(&document).unwrap(), original_bytes);
        assert_eq!(
            snapshot_dir(&accepted_dir).len(),
            2,
            "one accepted record per base claim"
        );

        // Repeating the same acceptance replays without a new file.
        let replay = accept(&a, &p, None, &context, &accepted_dir).unwrap();
        assert!(replay.idempotent_replay);
        assert_eq!(replay.proposal_id, accepted.proposal_id);
        assert_eq!(snapshot_dir(&accepted_dir).len(), 2);
        assert_eq!(fs::read(&document).unwrap(), original_bytes);
        let _ = fs::remove_dir_all(&root);
    }

    /// AC2: two concurrent acceptances on the same base produce
    /// exactly one winner; the loser is a clean `proposal_conflict`
    /// and the published record is the winner's, complete.
    #[test]
    fn concurrent_acceptance_has_exactly_one_winner() {
        use std::sync::Barrier;
        let root = temp_dir("concurrent");
        let accepted_dir = root.join("accepted");
        let a = json!({"camera":"wide"});
        let p1 = propose(a.clone(), json!({"camera":"close"}), "Close".into()).unwrap();
        let p2 = propose(a.clone(), json!({"camera":"far"}), "Far".into()).unwrap();
        let barrier = std::sync::Arc::new(Barrier::new(2));
        let spawn = |p: Proposal| {
            let barrier = barrier.clone();
            let dir = accepted_dir.clone();
            let current = a.clone();
            std::thread::spawn(move || {
                barrier.wait();
                accept(&current, &p, None, &ctx(), &dir)
            })
        };
        let t1 = spawn(p1);
        let t2 = spawn(p2);
        let r1 = t1.join().unwrap();
        let r2 = t2.join().unwrap();
        let winners: Vec<&AcceptReport> =
            [&r1, &r2].iter().filter_map(|r| r.as_ref().ok()).collect();
        let losers: Vec<&ProposalError> =
            [&r1, &r2].iter().filter_map(|r| r.as_ref().err()).collect();
        assert_eq!(winners.len(), 1, "exactly one winner: {r1:?} {r2:?}");
        assert_eq!(losers.len(), 1);
        assert_eq!(losers[0].code, PROPOSAL_CONFLICT, "{:?}", losers[0]);
        assert_eq!(snapshot_dir(&accepted_dir).len(), 1);
        let record: AcceptedProposal =
            serde_json::from_slice(&fs::read(&winners[0].destination).unwrap()).unwrap();
        assert_eq!(record.proposal_id, winners[0].proposal_id);
        assert_eq!(record.accepted_revision, revision(&record.after));
        let _ = fs::remove_dir_all(&root);
    }

    /// AC2: a crash midway through publication leaves no
    /// destination and no partial record; retrying the same
    /// acceptance publishes it complete.
    #[test]
    fn crash_mid_publish_leaves_no_destination_and_retry_succeeds() {
        let root = temp_dir("crash-publish");
        let accepted_dir = root.join("accepted");
        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let p = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        let context = ctx();
        let err = accept_inner(
            &a,
            &p,
            None,
            &context,
            &accepted_dir,
            None,
            Some(FailPoint::DuringPublishWrite),
        )
        .unwrap_err();
        assert_eq!(err.code, PROPOSAL_STORE_ERROR, "{err:?}");
        let destination = accepted_dir.join(format!("{}.json", p.base_revision));
        assert!(!destination.exists(), "no partial destination");
        assert!(
            snapshot_dir(&accepted_dir).is_empty(),
            "no partial record or orphaned temporary: {:?}",
            snapshot_dir(&accepted_dir)
        );

        let accepted = accept(&a, &p, None, &context, &accepted_dir).unwrap();
        assert!(!accepted.idempotent_replay);
        let record: AcceptedProposal =
            serde_json::from_slice(&fs::read(&destination).unwrap()).unwrap();
        assert_eq!(record.after, b);
        let _ = fs::remove_dir_all(&root);
    }

    /// AC2: recovery — a stale publication temporary from a dead
    /// process is reclaimed by the next acceptance, which still
    /// publishes the complete record.
    #[test]
    fn recovery_reclaims_stale_temp_and_publishes_complete() {
        let root = temp_dir("recovery");
        let accepted_dir = root.join("accepted");
        fs::create_dir_all(&accepted_dir).unwrap();
        let dead = [4_194_303u32, 4_194_302, 999_999]
            .into_iter()
            .find(|pid| !Path::new(&format!("/proc/{pid}")).exists());
        let Some(dead) = dead else {
            // No provably dead pid available: recovery itself is
            // covered by `crate::publish` tests.
            return;
        };
        let stale = accepted_dir.join(format!(".saiakera-tmp-{dead}-0.part"));
        fs::write(&stale, b"half of a record from a killed process").unwrap();

        let a = json!({"camera":"wide"});
        let b = json!({"camera":"close"});
        let p = propose(a.clone(), b.clone(), "Closer view".into()).unwrap();
        let accepted = accept(&a, &p, None, &ctx(), &accepted_dir).unwrap();
        assert!(!stale.exists(), "the stale temporary is reclaimed");
        let record: AcceptedProposal =
            serde_json::from_slice(&fs::read(&accepted.destination).unwrap()).unwrap();
        assert_eq!(record.after, b);
        assert_eq!(snapshot_dir(&accepted_dir).len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    /// The scoped diff is exact, sorted, and charged: a tiny budget
    /// and a cancelled token both abort with their operation codes.
    #[test]
    fn scoped_diff_is_sorted_and_charged_to_budget() {
        let before = json!({"b":1,"a":{"x":1,"y":2},"arr":[1,2,3]});
        let after = json!({"b":9,"a":{"x":1,"z":3},"arr":[1,5],"new":true});
        let p = propose(before.clone(), after.clone(), "Reshape".into()).unwrap();
        let report = preview(&before, &p, None, &ctx()).unwrap();
        let got: Vec<(&str, DiffKind)> = report
            .diff
            .iter()
            .map(|e| (e.path.as_str(), e.kind))
            .collect();
        assert_eq!(
            got,
            [
                ("/a/y", DiffKind::Removed),
                ("/a/z", DiffKind::Added),
                ("/arr/1", DiffKind::Changed),
                ("/arr/2", DiffKind::Removed),
                ("/b", DiffKind::Changed),
                ("/new", DiffKind::Added),
            ]
        );

        let tiny = OperationContext::new(1);
        let err = preview(&before, &p, None, &tiny).unwrap_err();
        assert_eq!(err.code, crate::operation::OPERATION_BUDGET_EXCEEDED);
        let token = crate::operation::CancellationToken::new();
        token.cancel();
        let cancelled = OperationContext::with_token(token, 1_000);
        let err = preview(&before, &p, None, &cancelled).unwrap_err();
        assert_eq!(err.code, crate::operation::OPERATION_CANCELLED);
    }

    /// AC1/AC3 surface guard: no caller-supplied protection boolean
    /// and no automatic approval entry point exist in this module;
    /// film acceptance derives authority from the take store.
    #[test]
    fn no_caller_boolean_or_auto_approval_surface() {
        let source = fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/creative_proposal.rs"
        ))
        .unwrap();
        // Needles are assembled so this test's own source does not
        // contain them contiguously.
        let bool_param = ["protected", ": bool"].concat();
        assert!(
            !source.contains(&bool_param),
            "protection is never a caller boolean"
        );
        let approve_fn = ["pub fn ", "approve"].concat();
        assert!(
            !source.contains(&approve_fn),
            "there is no approval entry point to call automatically"
        );
        assert!(
            source.contains("crate::takes::authority"),
            "film acceptance derives authority from the take store"
        );
    }

    /// The SAI-007 film with the declared free direction (the same
    /// fixture the take-store tests build their patches from).
    fn free_film() -> Film {
        let mut f: Film =
            serde_json::from_str(include_str!("../examples/film-repara.json")).unwrap();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        f
    }

    /// Verifiable patch for an eligible end, from the `repair`
    /// candidate exactly as the search builds it.
    fn patch_for(f: &Film, shot: &str, ends: &[u16], end_cm: u16) -> FilmPatch {
        let report = f.repair(shot, ends).unwrap();
        let cand = report
            .candidates
            .iter()
            .find(|c| c.end_cm == end_cm)
            .expect("evaluated candidate");
        assert!(cand.eligible, "candidate {end_cm} must be eligible");
        FilmPatch::SetCameraEnd {
            shot: ShotId::from(shot),
            base_revision: f.revision(),
            end_cm,
            expected: ExpectedMeasures {
                visibility_passed: true,
                failed_frames: cand.failed_frames.unwrap(),
                reveal_min_pct: cand.reveal_min_pct.unwrap(),
                hidden_max_pct: cand.hidden_max_pct.unwrap(),
                continuity_verdict: cand.continuity_verdict.clone(),
                continuity_certified: cand.continuity_certified,
            },
        }
    }

    /// AC1/AC2/AC3 with real approved-take authority: preview of a
    /// proposal based on the original succeeds side-effect free
    /// while a take is selected, but acceptance refuses with
    /// `protected_take` (derived from the store, not the caller);
    /// a proposal based on the effectively selected montage
    /// accepts and preserves the approved take and its selection.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full montages in release")]
    fn protection_derives_from_take_store_not_the_caller() {
        let f = free_film();
        let root = temp_dir("film-protection");
        let store = root.join("store");
        let accepted_dir = root.join("accepted");
        let context = ctx();

        let patch = patch_for(&f, "B", &[400, 550, 900], 550);
        let take = crate::takes::accept(&f, &patch, "B", &[400, 550, 900], &store).unwrap();
        let authority = crate::takes::authority(&f, &store).unwrap();
        assert!(authority.protected);
        assert_eq!(
            authority.selected_take_id.as_ref().map(|t| t.as_str()),
            Some(take.take_id.as_str())
        );

        let original_value = serde_json::to_value(&f).unwrap();
        let effective_value = serde_json::to_value(&authority.effective).unwrap();
        assert_ne!(original_value, effective_value);

        // Preview is independent of acceptance: it previews against
        // the original, publishes nothing and touches no store.
        let based_on_original = propose(
            original_value.clone(),
            effective_value.clone(),
            "Based on the original".into(),
        )
        .unwrap();
        let store_before = snapshot_dir(&store);
        let previewed = preview(&original_value, &based_on_original, None, &context).unwrap();
        assert_eq!(previewed.candidate, effective_value);
        assert_eq!(snapshot_dir(&store), store_before);
        assert!(!accepted_dir.exists(), "preview approves nothing");

        // Acceptance derives protection from the store itself: the
        // caller asserts nothing, and the approved take is refused
        // protection rather than clobbered.
        let err = accept_film_proposal(
            &f,
            &based_on_original,
            None,
            &store,
            &context,
            &accepted_dir,
        )
        .unwrap_err();
        assert_eq!(err.code, PROTECTED_TAKE, "{err:?}");
        assert!(
            !accepted_dir.exists(),
            "a refused acceptance publishes nothing"
        );
        assert_eq!(snapshot_dir(&store), store_before);
        assert_eq!(
            crate::takes::list(&f, &store).unwrap().selected_take_id,
            Some(take.take_id.clone())
        );

        // A proposal made against the effectively selected montage
        // accepts, reports the selected take, and preserves it:
        // the take selection is never moved by proposal acceptance.
        let based_on_effective = propose(
            effective_value,
            original_value.clone(),
            "Back toward the original".into(),
        )
        .unwrap();
        let accepted = accept_film_proposal(
            &f,
            &based_on_effective,
            None,
            &store,
            &context,
            &accepted_dir,
        )
        .unwrap();
        assert_eq!(
            accepted.selected_take_id.as_deref(),
            Some(take.take_id.as_str())
        );
        let listing = crate::takes::list(&f, &store).unwrap();
        assert_eq!(listing.selected_take_id, Some(take.take_id.clone()));
        assert_eq!(listing.takes.len(), 1, "no take is created or lost");
        let record: AcceptedProposal =
            serde_json::from_slice(&fs::read(&accepted.destination).unwrap()).unwrap();
        assert_eq!(record.after, original_value);

        // Without a selected take the same mismatch is plain stale.
        let store_empty = root.join("store-empty");
        let based_elsewhere = propose(json!({"x":1}), json!({"x":2}), "Elsewhere".into()).unwrap();
        let err = accept_film_proposal(
            &f,
            &based_elsewhere,
            None,
            &store_empty,
            &context,
            &accepted_dir,
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_PROPOSAL, "{err:?}");
        let _ = fs::remove_dir_all(&root);
    }
}
