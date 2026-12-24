//! Local MCP surface over stdio (SAI-021).
//!
//! An MCP client speaks JSON-RPC 2.0 by lines over stdin/stdout; server logs
//! always go to stderr, so stdout only carries protocol messages. No MCP crate: it is
//! minimal JSON-RPC over `serde_json`, already present in the product, and the whole surface lives
//! behind the optional `mcp` feature (without it the default binary does not change). Negotiation
//! is `initialize` → `tools/list` → `tools/call`.
//!
//! Bounded permissions (decision-004): the host fixes at startup the project root, the
//! documents (relative to that root) and the take store; the client never provides host paths, only
//! domain identifiers (shots, takes, revisions, frames) and proposals as data. Tools are read,
//! proposal and verification: they mirror `schema`, `diagnose`, `film`, `repair`, `check-film`, `takes`,
//! `open-take` and the `still`/`frame` frame without reimplementing them.
//! There is no persistent acceptance, selection, publication, sending, spending nor arbitrary commands:
//! those operations are rejected with a structured error and no state change (the server never writes).
//!
//! SAI-064 adds the read-only cinematic mirrors (`--catalog`,
//! `--composition`, `--timeline`, all resolved inside the fixed
//! root): context, scoped impact, continuity, a compose
//! preview that computes and returns the document the CLI
//! would write, and proposal preview with current and proposal
//! as data. Their structured content and error codes are the
//! CLI adapter's, unchanged; `discovery::CINEMATIC_OPERATIONS`
//! records which operations are mirrored and which write.
//!
//! The film frame comes from the effectively selected assembly (the original or the store's selected take),
//! never from a path. Its view replicates `Film::view_of` with the public API, as `guide::film_view` does;
//! the scene one is `Brief::view`, the same as `still`'s.
//!
//! Resource limits (SAI-048): one stdio line (one JSON-RPC message)
//! may not exceed [`MAX_MESSAGE_BYTES`] bytes excluding the newline;
//! an excess is consumed whole and rejected before dispatch with the
//! structured `message_too_large` error (id `null`, framing recovers
//! at the next line). Host-fixed documents are read bounded to
//! [`MAX_DOCUMENT_BYTES`]. Each `tools/call` runs under a shared
//! operation budget ([`crate::operation`]) consulted by the
//! measuring tools at every frame boundary; cancellation arriving
//! before dispatch is honored as before, while a cancellation that
//! arrives mid-computation cannot interrupt this single-threaded
//! ordered loop (declared limit, unchanged for the synchronous
//! tools: their per-call token has no clone outside the loop, so
//! only the parent deadline and budget checkpoints bound them).
//! SAI-221 validated that limit against this loop and resolves
//! the obsolete-computation case through the authorized jobs
//! route below, whose worker runs under the same shared budget
//! but observes a recorded cancellation at its next checkpoint
//! (see [`crate::jobs`]). `saiakera_discover` publishes these
//! limits under `limits`.
//!
//! **Parent allowance (SAI-146).** A `tools/call` may carry an
//! optional `operation_id` string in its JSON-RPC `params` (never
//! in the tool arguments): calls sharing one identity draw on one
//! parent allowance over calls, samples, variants, pixels, result
//! bytes and time, however widely a recipe fans the intent out, so
//! splitting work across calls cannot renew it. Calls without an
//! identity keep the legacy fresh per-call budget. The allowance
//! is local compute accounting only; it grants no publishing,
//! GPU or provider-spending authority beyond this surface.
//!
//! **Opt-in jobs endpoint (SAI-159).** This default server is
//! read-only and stays so: it cannot start jobs or publish, and
//! no job tool is advertised. A *separately enabled* invocation
//! (`--jobs DIR`, optionally `--job-actions=submit,status,cancel`,
//! a subset) additionally serves `saiakera_job_submit`,
//! `saiakera_job_status` and `saiakera_job_cancel` over the local
//! [`crate::jobs`] store fixed by the host — matching `job submit
//! --run`, `job status` and `job cancel`, with the host-fixed
//! principal `mcp-host` as owner and the granted actions as its
//! grant. A status-only grant reads status and can never submit
//! or cancel. No remote or paid call occurs on any path; the
//! render backends are the local ones of `crate::jobs`. A job
//! running in any client (this server's synchronous submit, the
//! CLI or an embedder) that becomes obsolete is stopped through
//! this same grant-checked `saiakera_job_cancel` (or its CLI
//! mirror) from another client: the worker observes the
//! recorded cancellation at its next operation checkpoint,
//! within the jobs worker poll interval plus one checkpoint
//! (SAI-221), publishes no partial success and charges no
//! refund against the parent allowance. Within this single
//! session a submit already running cannot be cancelled by a
//! pipelined notification — the declared synchronous limit
//! above — only by another client over the same store.
//!
//! **Reviewed recipes (SAI-156).** One additional read-only
//! tool, `saiakera_run_recipe`, runs the reviewed recipes
//! registered in [`crate::discovery::RECIPES`] — the same
//! registry topic search and targeted describe read — by
//! typed id over typed arguments. Program text is rejected
//! (`program_text_not_allowed`), never executed: no sandbox
//! and no generated code exist on this surface (that is the
//! separate, explicitly enabled code mode). A recipe result
//! is a `CallToolResult` whose `structuredContent` is the
//! `saiakera.recipe-result.v1` envelope (recipe id, ok flag,
//! compact domain result or a domain error with a safe next
//! action, internal call/sample/byte counters kept apart
//! from the MCP exchange sizes) and whose text content is a
//! bounded fallback derived from that same envelope;
//! `isError` marks domain refusals, while malformed calls
//! stay JSON-RPC protocol errors — the two channels never
//! merge. Compare and review results are compact
//! projections of the SDK reports (candidate tuples and
//! lean events/still references within the published caps);
//! full facts stay behind the opaque references the picks
//! and stills mint, resolved by `orrery-inspect` as a pure
//! read over the session-retained report: it redraws and
//! re-encodes nothing and advances no job. The server
//! still writes nothing: no recipe commits, selects or
//! approves a proposal. SAI-191 registers the SAI-169
//! `evade-and-fall` descriptor on the same door: the brief
//! intent (or its explicit parameters) resolves through
//! the Rust descriptor validator — the same terms, settings
//! and tolerances the TypeScript mirror expands — and the
//! compact plan facts travel under their own published cap
//! with zero encoded images and no physics started. SAI-183
//! registers the reusable 2D character on the same door:
//! one whole-character call poses a beat and may swap the
//! expression as data — there is no per-joint argument —
//! and the projected semantic hand anchors travel under
//! their own published cap with zero encoded images.

use crate::cinematic_composition::{self, Catalog, Composition};
use crate::creative_proposal::{self, Proposal};
use crate::diagnose::{self, DiagnoseError};
use crate::film::{self, Film, FilmError, FilmPatch, Placement};
use crate::narrative_continuity::{self, Timeline};
use crate::operation::{
    CancellationToken, OperationContext, OperationError, OperationRegistry, ResourceAllowance,
    WorkUnits,
};
use crate::planner::{Brief, Patch};
use crate::render;
use crate::scene::{H, Layout, View, W};
use crate::takes::{self, TakesError};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::error::Error;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

/// Default MCP protocol version (the most recent supported).
pub const PROTOCOL_VERSION: &str = "2025-03-26";
/// Protocol versions negotiation accepts as is.
const SUPPORTED_VERSIONS: [&str; 2] = ["2025-03-26", "2024-11-05"];

/// Stable error code: operation not allowed by the surface.
const OPERATION_NOT_ALLOWED: &str = "operation_not_allowed";
/// Stable error code: the indicated revision is not the current one.
const STALE_REVISION: &str = "stale_revision";
/// Stable error code: unusable client argument.
const INVALID_ARGUMENTS: &str = "invalid_arguments";
/// Stable error code: unknown tool.
const UNKNOWN_TOOL: &str = "unknown_tool";
/// Stable error code: the surface did not fix that document at startup.
const NOT_CONFIGURED: &str = "not_configured";
/// Maximum bytes of one stdio line (one JSON-RPC message), excluding
/// the newline (SAI-048). Legitimate requests are a few KiB at most
/// (arguments are identifiers, candidate lists of at most 24 ends
/// and one patch object); 1 MiB bounds the memory a client can force
/// the loop to hold while staying far above every real request.
/// SAI-064: the value lives in the shared discovery registry;
/// this alias keeps the published MCP name.
pub const MAX_MESSAGE_BYTES: usize = crate::discovery::MAX_MESSAGE_BYTES;
/// Stable error code: the message exceeded [`MAX_MESSAGE_BYTES`]
/// and was rejected before dispatch.
const MESSAGE_TOO_LARGE: &str = "message_too_large";
/// Byte cap of a host-fixed document read at startup or per request
/// (SAI-048): the CLI boundary's 16 MiB (SAI-039), now aliased
/// from the shared discovery registry (SAI-064) so the CLI and
/// MCP caps are one constant, not two that can drift.
pub const MAX_DOCUMENT_BYTES: u64 = crate::discovery::MAX_INPUT_BYTES;
/// Stable error code: a fixed document exceeds [`MAX_DOCUMENT_BYTES`]
/// (same vocabulary as the CLI's `input_too_large`).
const INPUT_TOO_LARGE: &str = "input_too_large";

/// Domain error with stable code, the same vocabulary as the CLI (`stale_revision`, `unknown_reference`, `take_not_found`, ...).
#[derive(Debug, Clone)]
struct DomainError {
    code: String,
    message: String,
}

impl DomainError {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    fn invalid_arguments(message: impl Into<String>) -> Self {
        Self::new(INVALID_ARGUMENTS, message)
    }
    fn operation_not_allowed(message: impl Into<String>) -> Self {
        Self::new(OPERATION_NOT_ALLOWED, message)
    }
    fn stale(message: impl Into<String>) -> Self {
        Self::new(STALE_REVISION, message)
    }
    fn not_configured(what: &str) -> Self {
        Self::new(
            NOT_CONFIGURED,
            format!("The host did not fix {what} at MCP server startup"),
        )
    }
    /// JSON-RPC code per domain error class.
    fn rpc_code(&self) -> i64 {
        match self.code.as_str() {
            INVALID_ARGUMENTS | MESSAGE_TOO_LARGE => -32602,
            UNKNOWN_TOOL | "method_not_found" => -32601,
            "parse_error" => -32700,
            _ => -32000,
        }
    }
    fn to_rpc_error(&self) -> Value {
        json!({
            "code": self.rpc_code(),
            "message": self.message,
            "data": {"code": self.code, "message": self.message},
        })
    }
}

impl std::fmt::Display for DomainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for DomainError {}

impl From<FilmError> for DomainError {
    fn from(e: FilmError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<DiagnoseError> for DomainError {
    fn from(e: DiagnoseError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<TakesError> for DomainError {
    fn from(e: TakesError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<OperationError> for DomainError {
    fn from(e: OperationError) -> Self {
        Self::new(e.code, e.message)
    }
}
// SAI-064: the cinematic core errors keep their stable codes
// verbatim on this surface, exactly as the CLI renders them.
impl From<cinematic_composition::CompositionError> for DomainError {
    fn from(e: cinematic_composition::CompositionError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<crate::cinematic_context::ContextError> for DomainError {
    fn from(e: crate::cinematic_context::ContextError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<narrative_continuity::ContinuityError> for DomainError {
    fn from(e: narrative_continuity::ContinuityError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl From<creative_proposal::ProposalError> for DomainError {
    fn from(e: creative_proposal::ProposalError) -> Self {
        Self::new(e.code, e.message)
    }
}
// SAI-247: provenance errors keep their stable codes
// verbatim (`provenance_foreign_reference`,
// `provenance_stale_reference`, `provenance_unavailable`).
impl From<crate::media_provenance::ProvenanceError> for DomainError {
    fn from(e: crate::media_provenance::ProvenanceError) -> Self {
        Self::new(e.code, e.message)
    }
}
// SAI-159: job errors keep their stable codes verbatim.
impl From<crate::jobs::JobError> for DomainError {
    fn from(e: crate::jobs::JobError) -> Self {
        Self::new(e.code, e.message)
    }
}

/// Reads a host-fixed document bounded to `max_bytes` (SAI-048): at
/// most one byte past the limit is read and an excess is rejected
/// with `input_too_large` before parsing; a read failure keeps
/// `invalid_scene`, never the budget code.
fn read_document_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, DomainError> {
    let mut file = fs::File::open(path).map_err(|e| {
        DomainError::new(
            diagnose::INVALID_SCENE,
            format!("Cannot read the fixed scene: {e}"),
        )
    })?;
    let mut raw = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| {
            DomainError::new(
                diagnose::INVALID_SCENE,
                format!("Cannot read the fixed scene: {e}"),
            )
        })?;
    if raw.len() as u64 > max_bytes {
        return Err(DomainError::new(
            INPUT_TOO_LARGE,
            format!("The fixed scene exceeds the document maximum of {max_bytes} bytes"),
        ));
    }
    Ok(raw)
}

/// Configuration fixed by the host at startup; the client does not see it as paths and cannot change it during the session.
pub struct Config {
    /// Project root already resolved; every document lives inside.
    root: PathBuf,
    /// Fixed v1 scene (absolute path inside the root) and its relative name, the one traveling in image references.
    scene: Option<PathBuf>,
    scene_label: String,
    /// Fixed film (absolute path inside the root) and its name.
    film: Option<PathBuf>,
    film_label: String,
    /// Fixed take store; only read (list and reopen).
    store: PathBuf,
    /// Host-fixed cinematic catalog (SAI-064, `--catalog`) and
    /// its relative name; resolved inside the root at startup.
    catalog: Option<PathBuf>,
    catalog_label: String,
    /// Host-fixed cinematic composition (`--composition`).
    composition: Option<PathBuf>,
    composition_label: String,
    /// Host-fixed continuity timeline (`--timeline`).
    timeline: Option<PathBuf>,
    timeline_label: String,
    /// Parent allowances keyed by operation identity (SAI-146):
    /// calls carrying one `operation_id` share one budget for the
    /// session; calls without one keep a legacy fresh budget.
    parents: OperationRegistry,
    /// Opt-in local jobs store directory (SAI-159, `--jobs`):
    /// `None` on the default read-only server, which then
    /// advertises no job tool and refuses every job call.
    jobs: Option<PathBuf>,
    /// Host-granted job actions when the endpoint is enabled
    /// (SAI-159, `--job-actions` subset; all three by default).
    job_actions: JobActions,
    /// Session-retained recipe results (SAI-156): the last
    /// compare and review reports of this server session, so
    /// `orrery-inspect` can resolve one opaque reference as
    /// a pure read without recomputing or redrawing. Single
    /// threaded serve loop; never persisted.
    retained: RefCell<RetainedRecipes>,
    /// Last-verified isolated-route evidence recorded by the
    /// embedding host after a real disposable-host verification
    /// (SAI-203); `None` until one is recorded. Discovery
    /// rechecks it before reporting the route `verified`.
    isolated_verification: Option<crate::discovery::IsolatedVerification>,
    /// Host-fixed adopted ComfyUI endpoint for the bounded
    /// catalog door (SAI-227, `--comfy-endpoint`); `None`
    /// adopts `SAIAKERA_COMFY_ENDPOINT` or the loopback
    /// default per call. Clients never supply the endpoint.
    comfy_endpoint: Option<String>,
    /// Host-fixed media-provenance artifact (SAI-247,
    /// `--provenance REL`, resolved inside the root like
    /// every fixed document) and its relative name; clients
    /// reference it only by its digest, never by path.
    provenance: Option<PathBuf>,
    provenance_label: String,
    /// Host-fixed generation receipt beside the artifact
    /// (SAI-247, `--provenance-receipt REL`); requires the
    /// artifact flag.
    provenance_receipt: Option<PathBuf>,
    /// Blake3 digest of the fixed artifact computed at
    /// startup (SAI-247): the only reference a granted
    /// inspection call may present. `None` when no artifact
    /// is fixed (or it could not be read at startup, which
    /// fails startup instead).
    provenance_digest: Option<String>,
    /// Every host-fixed provenance candidate of this
    /// session (SAI-255, repeated `--provenance`): the
    /// first entry mirrors the single-artifact fields
    /// above for compatibility; each entry's pinned
    /// digest is a reference one granted call may present.
    provenance_candidates: Vec<crate::media_provenance::GrantedProvenanceCandidate>,
    /// Relative names of the fixed candidates, in fix
    /// order (SAI-255); the first mirrors
    /// `provenance_label`.
    provenance_labels: Vec<String>,
    /// Host-fixed rehearsal candidate store directory
    /// (SAI-255 review, `--candidate-store REL`, resolved
    /// inside the root): `candidate:<id>` references
    /// resolve sealed records and bytes from it at call
    /// time, so candidates stored during the session
    /// inspect without reconfiguring.
    candidate_store: Option<PathBuf>,
}

/// Retained recipe state of one MCP session (SAI-156).
#[derive(Default)]
struct RetainedRecipes {
    compare: Option<crate::compare::CompareReport>,
    review: Option<crate::review::ReviewReport>,
    review_session: crate::review::ReviewSession,
}

/// Host-granted actions of the opt-in jobs endpoint (SAI-159).
/// The fixed principal is [`JOB_PRINCIPAL`]; a subset such as
/// status-only reads status and can never submit or cancel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobActions {
    /// May submit (and run) local jobs.
    pub submit: bool,
    /// May read job status.
    pub status: bool,
    /// May cancel jobs explicitly.
    pub cancel: bool,
}

impl Default for JobActions {
    fn default() -> Self {
        Self {
            submit: true,
            status: true,
            cancel: true,
        }
    }
}

/// Fixed owner principal of MCP-submitted jobs (SAI-159).
pub const JOB_PRINCIPAL: &str = "mcp-host";

/// Project identity of the jobs store bound to this server's
/// fixed root: `project-` plus 32 hex of the canonical root
/// path hash (the same derivation the `job` CLI uses for its
/// store directory). A store created for another root is
/// refused by `crate::jobs` as a foreign project.
fn jobs_project(root: &Path) -> String {
    format!(
        "project-{}",
        &blake3::hash(root.to_string_lossy().as_bytes())
            .to_hex()
            .as_str()[..32]
    )
}

/// The current UTC date (`AAAA-MM-DD`) injected by this
/// host adapter, mirroring the CLI adapter: the jobs
/// logic itself never reads the clock, and a provenance
/// job resolution re-verifies handle expiry against the
/// date the host process observes at call time.
fn today_utc_yyyy_mm_dd() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil-from-days (Hinnant), days since 1970-01-01.
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// Resolves a host document inside the root: relative and with canonical destination under the root; any escape is rejected at startup.
fn resolve_inside(root: &Path, rel: &str, flag: &str) -> Result<PathBuf, Box<dyn Error>> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(format!("{flag} debe ser una ruta relativa dentro de --root").into());
    }
    let joined = root.join(rel_path);
    let canonical = fs::canonicalize(&joined).map_err(|e| {
        format!(
            "No se puede leer el documento de {flag} {}: {e}",
            joined.display()
        )
    })?;
    if !canonical.starts_with(root) {
        return Err(format!("{flag} points outside the fixed project root").into());
    }
    Ok(canonical)
}

impl Config {
    /// Reads `--root DIR --scene REL --film REL --store DIR
    /// [--catalog REL --composition REL --timeline REL]`, fixes
    /// the project and validates documents at startup (an
    /// invalid startup does not open the protocol: the error
    /// goes to stderr by the usual CLI route). Every document
    /// must be relative and resolve inside the root (SAI-064
    /// cinematic documents included, same `resolve_inside`).
    pub fn parse(args: &[String]) -> Result<Self, Box<dyn Error>> {
        let mut root: Option<String> = None;
        let mut scene: Option<String> = None;
        let mut film: Option<String> = None;
        let mut store: Option<String> = None;
        let mut catalog: Option<String> = None;
        let mut composition: Option<String> = None;
        let mut timeline: Option<String> = None;
        let mut jobs: Option<String> = None;
        let mut job_actions: Option<String> = None;
        let mut comfy_endpoint: Option<String> = None;
        let mut candidate_store: Option<String> = None;
        // SAI-255: `--provenance` and `--provenance-receipt`
        // may repeat (receipts pair positionally with
        // artifacts); every other flag stays single-use.
        let mut provenance: Vec<String> = Vec::new();
        let mut provenance_receipt: Vec<String> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            let (flag, inline) = match arg.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value)),
                _ => (arg.as_str(), None),
            };
            // SAI-255: the provenance flags collect into
            // vectors (bounded below); all others are
            // single-use slots.
            let slot = match flag {
                "--root" => &mut root,
                "--scene" => &mut scene,
                "--film" => &mut film,
                "--store" => &mut store,
                "--catalog" => &mut catalog,
                "--composition" => &mut composition,
                "--timeline" => &mut timeline,
                "--jobs" => &mut jobs,
                "--job-actions" => &mut job_actions,
                "--comfy-endpoint" => &mut comfy_endpoint,
                "--candidate-store" => &mut candidate_store,
                "--provenance" | "--provenance-receipt" => {
                    if inline.is_some() && inline == Some("") {
                        return Err(format!("Option {flag} may only appear once and with a value").into());
                    }
                    let value = match inline {
                        Some(value) => value,
                        None => args.get(i + 1).map_or("", String::as_str),
                    };
                    if inline.is_none() {
                        i += 1;
                    }
                    if value.is_empty() {
                        return Err(format!("Missing the value of {flag}").into());
                    }
                    if flag == "--provenance" {
                        provenance.push(value.to_string());
                    } else {
                        provenance_receipt.push(value.to_string());
                    }
                    i += 1;
                    continue;
                }
                other => return Err(format!("Unrecognized mcp option: {other}").into()),
            };
            if slot.is_some() || (inline.is_some() && inline == Some("")) {
                return Err(format!("Option {flag} may only appear once and with a value").into());
            }
            let value = match inline {
                Some(value) => value,
                None => args.get(i + 1).map_or("", String::as_str),
            };
            if inline.is_none() {
                i += 1;
            }
            if value.is_empty() {
                return Err(format!("Missing the value of {flag}").into());
            }
            *slot = Some(value.to_string());
            i += 1;
        }
        let root_arg = root.ok_or("mcp requires --root DIR with the project fixed by the host")?;
        let cinematic_pair = catalog.is_some() && composition.is_some();
        if scene.is_none()
            && film.is_none()
            && timeline.is_none()
            && !cinematic_pair
            && provenance.is_empty()
        {
            return Err(
                "mcp requires at least --scene, --film, --timeline, --provenance, or --catalog with --composition fixed by the host"
                    .into(),
            );
        }
        let root = fs::canonicalize(&root_arg)
            .map_err(|e| format!("Cannot read the project root {root_arg}: {e}"))?;
        if !root.is_dir() {
            return Err(format!("The project root {root_arg} is not a directory").into());
        }
        let (scene_path, scene_label) = match &scene {
            Some(rel) => (Some(resolve_inside(&root, rel, "--scene")?), rel.clone()),
            None => (None, String::new()),
        };
        let (film_path, film_label) = match &film {
            Some(rel) => (Some(resolve_inside(&root, rel, "--film")?), rel.clone()),
            None => (None, String::new()),
        };
        let (catalog_path, catalog_label) = match &catalog {
            Some(rel) => (Some(resolve_inside(&root, rel, "--catalog")?), rel.clone()),
            None => (None, String::new()),
        };
        let (composition_path, composition_label) = match &composition {
            Some(rel) => (
                Some(resolve_inside(&root, rel, "--composition")?),
                rel.clone(),
            ),
            None => (None, String::new()),
        };
        let (timeline_path, timeline_label) = match &timeline {
            Some(rel) => (Some(resolve_inside(&root, rel, "--timeline")?), rel.clone()),
            None => (None, String::new()),
        };
        // SAI-247/SAI-255: each provenance artifact and its
        // receipt resolve inside the root exactly like
        // every other fixed document. Receipts pair
        // positionally: the first --provenance-receipt
        // belongs to the first --provenance, and so on; a
        // receipt is meaningless alone.
        if provenance_receipt.len() > provenance.len() {
            return Err("--provenance-receipt requires --provenance (one receipt per artifact, in order)".into());
        }
        if provenance.len() > crate::media_provenance::MAX_GRANTED_CANDIDATES {
            return Err(format!(
                "--provenance fixes at most {} candidates per session (SAI-255)",
                crate::media_provenance::MAX_GRANTED_CANDIDATES
            )
            .into());
        }
        let mut provenance_candidates: Vec<
            crate::media_provenance::GrantedProvenanceCandidate,
        > = Vec::new();
        let mut provenance_labels: Vec<String> = Vec::new();
        for (index, rel) in provenance.iter().enumerate() {
            let path = resolve_inside(&root, rel, "--provenance")?;
            let receipt_path = match provenance_receipt.get(index) {
                Some(receipt_rel) => Some(resolve_inside(&root, receipt_rel, "--provenance-receipt")?),
                None => None,
            };
            let candidate = crate::media_provenance::GrantedProvenanceCandidate {
                digest: crate::media_provenance::fixed_artifact_digest(&path)
                    .map_err(|error| -> Box<dyn Error> { error.message.into() })?,
                artifact_path: path,
                receipt_path,
            };
            if provenance_candidates
                .iter()
                .any(|existing| existing.digest == candidate.digest)
            {
                return Err(format!(
                    "--provenance candidate {rel} duplicates the digest of an earlier candidate"
                )
                .into());
            }
            provenance_candidates.push(candidate);
            provenance_labels.push(rel.clone());
        }
        // Compatibility mirrors of the first candidate
        // (SAI-247 single-artifact fields).
        let (provenance_path, provenance_label, provenance_receipt_path, provenance_digest) =
            match provenance_candidates.first() {
                Some(first) => (
                    Some(first.artifact_path.clone()),
                    provenance_labels.first().cloned().unwrap_or_default(),
                    first.receipt_path.clone(),
                    Some(first.digest.clone()),
                ),
                None => (None, String::new(), None, None),
            };
        // SAI-255 review: the candidate store resolves
        // inside the root like every fixed document; it
        // must exist as a directory at startup (its
        // contents may be produced during the session).
        let candidate_store_path = match &candidate_store {
            Some(rel) => {
                let path = resolve_inside(&root, rel, "--candidate-store")?;
                if !path.is_dir() {
                    return Err("--candidate-store REL must name a directory inside --root".into());
                }
                Some(path)
            }
            None => None,
        };
        let store_path = match &store {
            Some(path) if Path::new(path).is_absolute() => PathBuf::from(path),
            Some(path) => root.join(path),
            None => root.join(".saiakera-takes"),
        };
        // SAI-159: the jobs endpoint is separately enabled by
        // the host fixing a store directory (`--jobs`); granted
        // actions default to all three and narrow by subset.
        if jobs.is_none() && job_actions.is_some() {
            return Err(
                "--job-actions requires --jobs (the jobs endpoint is enabled by --jobs)".into(),
            );
        }
        let jobs_path = match &jobs {
            Some(path) if Path::new(path).is_absolute() => Some(PathBuf::from(path)),
            Some(path) => Some(root.join(path)),
            None => None,
        };
        let job_actions = match &job_actions {
            Some(text) => {
                let mut actions = JobActions {
                    submit: false,
                    status: false,
                    cancel: false,
                };
                for part in text.split(',') {
                    let part = part.trim();
                    let slot = match part {
                        "submit" => &mut actions.submit,
                        "status" => &mut actions.status,
                        "cancel" => &mut actions.cancel,
                        other => {
                            return Err(format!(
                                "Unrecognized job action: {other} (expected a subset of submit,status,cancel)"
                            )
                            .into());
                        }
                    };
                    if *slot {
                        return Err(format!("Job action {part} appears twice").into());
                    }
                    *slot = true;
                }
                if !actions.submit && !actions.status && !actions.cancel {
                    return Err("job actions must name at least one action".into());
                }
                actions
            }
            None => JobActions::default(),
        };
        let config = Self {
            root,
            scene: scene_path,
            scene_label,
            film: film_path,
            film_label,
            store: store_path,
            catalog: catalog_path,
            catalog_label,
            composition: composition_path,
            composition_label,
            timeline: timeline_path,
            timeline_label,
            parents: OperationRegistry::new(),
            jobs: jobs_path,
            job_actions,
            retained: RefCell::new(RetainedRecipes::default()),
            isolated_verification: None,
            comfy_endpoint,
            provenance: provenance_path,
            provenance_label,
            provenance_receipt: provenance_receipt_path,
            provenance_digest,
            provenance_candidates,
            provenance_labels,
            candidate_store: candidate_store_path,
        };
        config.validate_startup()?;
        Ok(config)
    }

    /// Loads and validates what is fixed once at startup; each request reads documents again, so a revision changed on disk is detected
    /// as `stale_revision` against the one the client indicated.
    fn validate_startup(&self) -> Result<(), Box<dyn Error>> {
        // SAI-227: a host-fixed comfy endpoint must already be
        // a valid loopback origin; clients can never widen it.
        if let Some(endpoint) = &self.comfy_endpoint {
            crate::media_comfy::ComfyConfig::new(endpoint)
                .map_err(|error| -> Box<dyn Error> { error.message.into() })?;
        }
        if self.scene.is_some() {
            self.load_scene()?;
        }
        if self.film.is_some() {
            let film = self.load_film()?;
            let _ = self.effective_film(&film)?;
        }
        // SAI-064: whatever cinematic documents the host fixed
        // must load at startup, through the same bounded
        // loaders the CLI adapter uses; a broken one never
        // opens the protocol.
        let ctx = OperationContext::with_default_budget();
        if self.catalog.is_some() {
            self.load_catalog(&ctx)?;
        }
        if self.composition.is_some() {
            self.load_composition(&ctx)?;
        }
        if self.timeline.is_some() {
            self.load_timeline()?;
        }
        // SAI-247/SAI-255: every fixed candidate receipt
        // must parse at startup; a broken one never opens
        // the protocol. Digests were fixed in parse;
        // re-reading here proves each artifact is still
        // readable.
        for candidate in &self.provenance_candidates {
            if let Some(receipt) = &candidate.receipt_path {
                crate::media_provenance::load_generation_receipt(receipt)
                    .map_err(|error| -> Box<dyn Error> { error.message.into() })?;
            }
            crate::media_provenance::fixed_artifact_digest(&candidate.artifact_path)
                .map_err(|error| -> Box<dyn Error> { error.message.into() })?;
        }
        // SAI-159: an enabled jobs endpoint fails fast at
        // startup when its store cannot be opened for this
        // project (foreign project or cap included).
        if self.jobs.is_some() {
            self.jobs_store()?;
        }
        Ok(())
    }

    fn load_catalog(&self, ctx: &OperationContext) -> Result<Catalog, DomainError> {
        let path = self
            .catalog
            .as_ref()
            .ok_or_else(|| DomainError::not_configured("a catalog (--catalog)"))?;
        Ok(cinematic_composition::load_catalog(path, ctx)?)
    }

    fn load_composition(&self, ctx: &OperationContext) -> Result<Composition, DomainError> {
        let path = self
            .composition
            .as_ref()
            .ok_or_else(|| DomainError::not_configured("a composition (--composition)"))?;
        Ok(cinematic_composition::load_composition(path, ctx)?)
    }

    fn load_cinematic_pair(
        &self,
        ctx: &OperationContext,
    ) -> Result<(Catalog, Composition), DomainError> {
        Ok((self.load_catalog(ctx)?, self.load_composition(ctx)?))
    }

    fn load_timeline(&self) -> Result<Timeline, DomainError> {
        let path = self
            .timeline
            .as_ref()
            .ok_or_else(|| DomainError::not_configured("a timeline (--timeline)"))?;
        let bytes = cinematic_composition::read_document_bytes(path)?;
        Ok(cinematic_composition::parse_document(&bytes)?)
    }

    /// The host-fixed jobs store (SAI-159), or the structured
    /// refusal of the read-only server: without `--jobs` no job
    /// tool is advertised and every job call is denied here,
    /// before any store is touched.
    fn jobs_store(&self) -> Result<crate::jobs::JobStore, DomainError> {
        let dir = self.jobs.as_ref().ok_or_else(|| {
            DomainError::operation_not_allowed(
                "The jobs endpoint is not enabled by the host (mcp --jobs DIR): the read-only server cannot start jobs or publish",
            )
        })?;
        Ok(crate::jobs::JobStore::open(
            dir,
            jobs_project(&self.root),
            crate::jobs::default_cap(),
        )?)
    }

    /// The host grant presented to the jobs store: fixed
    /// principal, host-granted actions (SAI-159).
    fn jobs_grant(&self) -> crate::jobs::JobGrant {
        crate::jobs::JobGrant {
            principal: JOB_PRINCIPAL.to_string(),
            submit: self.job_actions.submit,
            status: self.job_actions.status,
            cancel: self.job_actions.cancel,
        }
    }

    /// `saiakera_job_submit` (SAI-159, mirror of `job submit
    /// --run`): binds the intention in the host-fixed store and
    /// runs it locally to completion under this call's shared
    /// operation context, returning job, receipt and handle.
    fn job_submit(&self, arguments: &Value, ctx: &OperationContext) -> Result<Value, DomainError> {
        let args: JobSubmitArgs = args_of(arguments)?;
        let store = self.jobs_store()?;
        let grant = self.jobs_grant();
        // SAI-260: the preserved flat MCP argument contract
        // maps onto the discriminated union here — seedless
        // submissions are evolved cinematic inputs (own
        // versioned digest); a declared seed keeps the exact
        // SAI-252 flat identity as a legacy input.
        let input = match args.seed {
            Some(seed) => crate::jobs::JobInput::Legacy(crate::jobs::RenderInput {
                frame: args.frame,
                count: args.count,
                fps: args.fps,
                end_cm: args.end_cm,
                seed: Some(crate::jobs::ExecutableSeed(seed)),
            }),
            None => crate::jobs::JobInput::Cinematic(crate::jobs::CinematicInput {
                frame: args.frame,
                count: args.count,
                fps: args.fps,
                end_cm: args.end_cm,
            }),
        };
        let digest = crate::jobs::job_input_digest(&input);
        if let Some(declared) = &args.input_digest
            && declared != &digest
        {
            return Err(DomainError::invalid_arguments(format!(
                "input_digest \"{declared}\" does not correspond to the declared input (computed \"{digest}\")"
            )));
        }
        let intention = crate::jobs::JobIntention {
            project_id: store.project_id().to_string(),
            owner: JOB_PRINCIPAL.to_string(),
            idempotency_key: args.idempotency_key,
            base_revision: args.base_revision,
            backend: args.backend.clone(),
            input_digest: digest,
            input,
            quota: crate::budget::Amount {
                amount_value: args.quota_amount,
                unit: args.quota_unit,
            },
            expires_on: args.expires_on,
        };
        let submitted = store.submit(&intention, &grant, &args.date)?;
        let mut backend = crate::jobs::backend_by_name(&args.backend)?;
        let mut hook = |_: crate::jobs::ExecPoint| Ok(());
        let done = store.execute(
            &submitted.view.job_id,
            &grant,
            &mut *backend,
            ctx,
            &args.date,
            &mut hook,
        )?;
        Ok(json!({
            "job": done.view,
            "receipt": done.receipt,
            "handle": done.handle,
            "rendered": done.rendered,
            "created": submitted.created,
        }))
    }

    /// `saiakera_job_status` (SAI-159, mirror of `job status`).
    fn job_status(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: JobStatusArgs = args_of(arguments)?;
        let store = self.jobs_store()?;
        let view = store.status(&args.job_id, &self.jobs_grant())?;
        value_of(&view, "job status")
    }

    /// `saiakera_job_cancel` (SAI-159, mirror of `job cancel`).
    fn job_cancel(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: JobCancelArgs = args_of(arguments)?;
        let store = self.jobs_store()?;
        let cancelled = store.cancel(&args.job_id, &self.jobs_grant(), &args.date, &args.reason)?;
        Ok(json!({"job": cancelled.view, "applied": cancelled.applied}))
    }

    fn load_scene(&self) -> Result<Brief, DomainError> {
        let path = self
            .scene
            .as_ref()
            .ok_or_else(|| DomainError::not_configured("a scene (--scene)"))?;
        let raw = read_document_bounded(path, MAX_DOCUMENT_BYTES)?;
        let brief: Brief = serde_json::from_slice(&raw).map_err(|e| {
            DomainError::new(
                diagnose::INVALID_SCENE,
                format!("The fixed scene is not a readable Brief: {e}"),
            )
        })?;
        brief
            .validate()
            .map_err(|e| DomainError::new(diagnose::INVALID_SCENE, e))?;
        Ok(brief)
    }

    fn load_film(&self) -> Result<Film, DomainError> {
        let path = self
            .film
            .as_ref()
            .ok_or_else(|| DomainError::not_configured("a film (--film)"))?;
        let path_str = path.to_str().ok_or_else(|| {
            DomainError::new(film::INVALID_SCENE, "The fixed film path is not valid")
        })?;
        Ok(film::load(path_str)?)
    }

    /// Effectively selected assembly: the fixed one or the take ruling in the store, rebuilt from its reopen report (the only
    /// fields a patch can move are camera ends, so the copy coincides with the reapplied assembly).
    fn effective_film(&self, film: &Film) -> Result<(Film, Option<String>), DomainError> {
        let list = takes::list(film, &self.store)?;
        let Some(take_id) = list.selected_take_id else {
            return Ok((film.clone(), None));
        };
        let open = takes::open_take(film, &take_id, &self.store)?;
        let mut patched = film.clone();
        for shot in &mut patched.shots {
            if let Some(info) = open.report.shots.iter().find(|s| s.id == shot.id) {
                shot.camera_end_cm = info.camera_end_cm;
            }
        }
        if patched.revision() != open.patched_revision {
            return Err(DomainError::new(
                takes::TAKE_CORRUPT,
                format!("Selected take {take_id} does not reproduce its revision"),
            ));
        }
        Ok((patched, Some(take_id.to_string())))
    }

    /// Visible name of the fixed root, without the host path.
    fn root_label(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project".to_string())
    }

    /// Visible name of the store without the host path.
    fn store_label(&self) -> String {
        self.store
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "store".to_string())
    }
}

/// Arguments of `saiakera_diagnose` (mirror of `diagnose SCENE [PATCH] [F]`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnoseArgs {
    /// Shot the proposal points at; by default the fixed scene's.
    shot: Option<String>,
    /// Proposed camera end; requires `base_revision`.
    end_cm: Option<u16>,
    /// Revision the proposal is valid over.
    base_revision: Option<String>,
    /// Queried frame in particular.
    frame: Option<u16>,
}

/// Arguments of `saiakera_repair` (mirror of `repair FILM SHOT ENDS`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepairArgs {
    /// Target shot of the repair.
    shot: String,
    /// Camera ends whose candidacy is authorized in this call.
    candidate_ends_cm: Vec<u16>,
    /// Expected revision of the selected assembly, if fixed.
    base_revision: Option<String>,
}

/// Arguments of `saiakera_check_film` (mirror of `check-film`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckFilmArgs {
    /// Patch as data, with the same shape `check-film` reads from a file.
    patch: Value,
    /// Authorized shot: must coincide with the patch's.
    shot: String,
    /// Authorized ends for this check.
    candidate_ends_cm: Vec<u16>,
}

/// Arguments of `saiakera_open_take` (identifier, never a path).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenTakeArgs {
    /// Identifier of the take in the fixed store.
    take_id: String,
}

/// Arguments of `saiakera_cinematic_impact` (mirror of
/// `cinematic --impact PROJECT COMPOSITION TARGET [flags]`).
/// `scope` keeps the CLI syntax verbatim: `project`,
/// `instances:ID,...` or `shots:ID,...`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImpactArgs {
    /// Qualified `kind:id` or bare target node.
    target: String,
    /// Scope in CLI syntax; absent means `project`.
    scope: Option<String>,
    /// Maximum BFS depth (CLI `--max-depth=N`).
    max_depth: Option<usize>,
    /// Maximum visited nodes (CLI `--max-nodes=N`).
    max_nodes: Option<usize>,
}

/// Arguments of `saiakera_cinematic_preview_proposal` (mirror
/// of `cinematic --preview-proposal CURRENT PROPOSAL`). Both
/// documents travel as data, never as paths.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewProposalArgs {
    /// Current document the proposal was made against.
    current: Value,
    /// Proposal as data, with the Proposal shape the CLI reads.
    proposal: Value,
}

/// Parses an impact scope in CLI syntax, with the core's
/// stable `invalid_scope` code for every rejection (the CLI
/// adapter returns the same code for the same inputs).
fn parse_impact_scope(
    scope: Option<&str>,
) -> Result<crate::cinematic_context::ImpactScope, DomainError> {
    use crate::cinematic_context::{INVALID_SCOPE, ImpactScope};
    let invalid = |message: String| DomainError::new(INVALID_SCOPE, message);
    let ids = |list: &str| -> Result<BTreeSet<String>, DomainError> {
        let mut set = BTreeSet::new();
        for id in list.split(',') {
            if id.is_empty() {
                return Err(invalid("scope ids must be non-empty".to_string()));
            }
            set.insert(id.to_owned());
        }
        Ok(set)
    };
    match scope {
        None | Some("project") => Ok(ImpactScope::Project),
        Some(value) => {
            if let Some(list) = value.strip_prefix("instances:") {
                Ok(ImpactScope::Instances(ids(list)?))
            } else if let Some(list) = value.strip_prefix("shots:") {
                Ok(ImpactScope::Shots(ids(list)?))
            } else {
                Err(invalid(format!("unknown impact scope: {value}")))
            }
        }
    }
}

/// Arguments of `saiakera_read_frame` (mirror of `still` and `frame`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFrameArgs {
    /// `scene` or `film`; by default the film if fixed.
    surface: Option<String>,
    /// Frame: shot frame in scene, assembly frame in film.
    frame: u32,
    /// Proposed end, only on the scene surface (like `still`'s patch).
    end_cm: Option<u16>,
    /// Current revision the client claims to have inspected.
    base_revision: Option<String>,
}

/// `comfy_catalog_search` arguments (SAI-227): one bounded
/// page of the host-fixed adopted ComfyUI catalog. The
/// endpoint is never a client argument (host startup fixes
/// it); every other field mirrors the CLI/SDK request.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyCatalogSearchArgs {
    /// Case-insensitive substring (empty matches all).
    query: Option<String>,
    /// `"node"` or `"model"`.
    kind: Option<String>,
    /// Page size (0/absent means 20, clamped to 50).
    limit: Option<usize>,
    /// Offset into the deterministic match order.
    offset: Option<usize>,
    /// Catalog revision from an earlier search.
    expected_revision: Option<String>,
    /// Required model filenames.
    required_models: Option<Vec<String>>,
    /// Required node class types.
    required_nodes: Option<Vec<String>>,
    /// Required node packages (`python_module` prefixes).
    required_node_packages: Option<Vec<String>>,
    /// Resource ids the caller authorizes.
    authorized: Option<Vec<String>>,
}

/// `comfy_catalog_describe` arguments (SAI-227): one card.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyCatalogDescribeArgs {
    /// Exact node class type or model filename.
    id: String,
    /// Catalog revision from an earlier search.
    expected_revision: Option<String>,
    /// Required model filenames.
    required_models: Option<Vec<String>>,
    /// Required node class types.
    required_nodes: Option<Vec<String>>,
    /// Required node packages (`python_module` prefixes).
    required_node_packages: Option<Vec<String>>,
    /// Resource ids the caller authorizes.
    authorized: Option<Vec<String>>,
}

fn comfy_catalog_options(
    expected_revision: Option<String>,
    required_models: Option<Vec<String>>,
    required_nodes: Option<Vec<String>>,
    required_node_packages: Option<Vec<String>>,
    authorized: Option<Vec<String>>,
) -> crate::media_comfy::ComfyCatalogOptions {
    crate::media_comfy::ComfyCatalogOptions {
        expected_revision,
        required_models: required_models.unwrap_or_default(),
        required_nodes: required_nodes.unwrap_or_default(),
        required_node_packages: required_node_packages.unwrap_or_default(),
        authorized: authorized.unwrap_or_default(),
    }
}

/// Arguments of `saiakera_discover` (SAI-144): with no
/// arguments the legacy full discovery is returned unchanged;
/// `topic` asks for the compact shortlist, `describe` for one
/// operation's machine-readable card, and
/// `expected_cache_key` guards a cached answer against a
/// changed build, schema, grant or feature set. SAI-201 adds
/// `projection`: `film` asks for the bounded projection (at
/// most 2048 compact bytes) carrying the effective film
/// revision and selected take a clock-range call needs, so a
/// cold clock client never pays the full discovery sweep.
/// SAI-212 adds `why`: a capability name asks which
/// operations it affects, an operation key asks whether it
/// is ready/degraded/blocked/unknown under probed evidence;
/// `profile` scopes the operation question (for example
/// `rgb-master`). The `why` answer probes the shared
/// bounded probe once per fingerprint per session and
/// reuses the matching evidence warm on later calls.
/// SAI-227 adds `comfy_catalog_search`/`comfy_catalog_describe`:
/// one bounded page or card of the host-adopted ComfyUI
/// catalog through the same pure snapshot the CLI and SDK use.
/// SAI-231 adds `comfy_recipe_describe`/`comfy_recipe_plan`:
/// the versioned media-recipe descriptor with readiness, or
/// a compiled declarative recipe plan, over the same
/// host-fixed endpoint snapshot — byte-identical to the CLI
/// and SDK reports. Execution stays on the CLI/SDK job
/// transports: this surface is read-only by design.
/// SAI-232 adds `comfy_install_plan`/`comfy_install_status`:
/// the read-only private-install plan and store status,
/// byte-identical to the CLI and SDK reports. Applying or
/// rolling back an install is maintenance and stays on
/// the CLI only; this surface can never trigger it.
/// SAI-234 adds `comfy_update_plan`: the read-only
/// managed-update plan (nested install plan plus the
/// current generation's exact environment references),
/// byte-identical to the CLI report. Applying, rolling
/// back or reconciling an update is maintenance and
/// stays on the CLI only; this surface can never
/// trigger it.
/// SAI-247 adds `media_provenance`: the bounded attributed
/// provenance summary of the host-fixed artifact
/// (`--provenance`, referenced by digest only — never a
/// client path), byte-equivalent to the CLI `--summary`
/// projection over the same bytes and receipt. Without a
/// fixed artifact it refuses `provenance_unavailable`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverArgs {
    /// Compact topic query (at most five results, 2048 bytes).
    topic: Option<String>,
    /// Canonical or legacy operation name to describe.
    describe: Option<String>,
    /// Bounded projection name (`film`).
    projection: Option<String>,
    /// Cache key captured from an earlier discovery answer.
    expected_cache_key: Option<String>,
    /// Capability name or operation key to explain (SAI-212).
    why: Option<String>,
    /// Request profile for an operation `why` (SAI-212).
    profile: Option<String>,
    /// Bounded Comfy catalog search page (SAI-227), over the
    /// host-fixed adopted endpoint.
    comfy_catalog_search: Option<ComfyCatalogSearchArgs>,
    /// One Comfy catalog resource card (SAI-227).
    comfy_catalog_describe: Option<ComfyCatalogDescribeArgs>,
    /// Versioned media-recipe descriptor plus readiness
    /// (SAI-231), over the host-fixed adopted endpoint.
    comfy_recipe_describe: Option<ComfyRecipeDescribeArgs>,
    /// Compiled declarative media-recipe plan (SAI-231),
    /// over the host-fixed adopted endpoint.
    comfy_recipe_plan: Option<ComfyRecipePlanArgs>,
    /// Read-only private-install plan (SAI-232).
    comfy_install_plan: Option<ComfyInstallPlanArgs>,
    /// Read-only private-install store status (SAI-232).
    comfy_install_status: Option<ComfyInstallStatusArgs>,
    /// Read-only managed-update plan (SAI-234).
    comfy_update_plan: Option<ComfyUpdatePlanArgs>,
    /// Bounded provenance summary of the host-fixed
    /// artifact (SAI-247), referenced by digest only.
    // SAI-264: arguments come from the canonical
    // `media-provenance` declaration in discovery; this
    // transport owns only the session grant below.
    media_provenance: Option<crate::discovery::MediaProvenanceCall>,
}

/// `comfy_recipe_describe` arguments (SAI-231): the recipe
/// descriptor with readiness. The endpoint is never a client
/// argument (host startup fixes it); the recipe id defaults
/// to the shipped portrait recipe.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyRecipeDescribeArgs {
    /// Recipe id (default `character-portrait`).
    recipe_id: Option<String>,
    /// Checkpoint filename readiness is judged for.
    model: Option<String>,
    /// Resource ids the caller authorizes.
    authorized: Option<Vec<String>>,
}

/// `comfy_recipe_plan` arguments (SAI-231): one typed recipe
/// authoring request compiled against the host-fixed
/// endpoint's catalog. Execution is not offered here (the
/// MCP surface is read-only); the returned plan executes
/// through `media recipe run` / the SDK.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyRecipePlanArgs {
    /// Recipe id (default `character-portrait`).
    recipe_id: Option<String>,
    /// Short semantic request.
    prompt: String,
    /// Negative prompt text.
    negative_prompt: Option<String>,
    /// Checkpoint filename in the server catalog.
    model: String,
    /// KSampler seed (`0..=65535` in v1, generative seed field; default 42).
    seed: Option<u32>,
    /// Sampling steps (default 20).
    steps: Option<u32>,
    /// Classifier-free guidance scale (default 7.0).
    cfg: Option<f64>,
    /// Width in pixels (default 512).
    width: Option<u16>,
    /// Height in pixels (default 512).
    height: Option<u16>,
    /// Resource ids the caller explicitly authorizes.
    authorized: Option<Vec<String>>,
    /// Optional aggregate runtime lock digest recorded in the plan.
    runtime_lock_digest: Option<String>,
}

/// `comfy_install_plan` arguments (SAI-232): the
/// read-only pinned install plan. Applying the plan is
/// maintenance and is never offered here.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyInstallPlanArgs {
    /// Private store root the plan binds.
    cache: Option<String>,
    /// Named comfy-cli binary path.
    comfy_cli: Option<String>,
    /// Named uv binary path.
    uv: Option<String>,
    /// Grant-bound download budget override in bytes.
    download_budget: Option<u64>,
    /// Grant-bound disk budget override in bytes.
    disk_budget: Option<u64>,
}

/// `comfy_install_status` arguments (SAI-232): read-only
/// store diagnostics over retained generations.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyInstallStatusArgs {
    /// Private store root to inspect.
    cache: Option<String>,
}

/// `comfy_update_plan` arguments (SAI-234): the read-only
/// managed-update plan. Applying, rolling back or
/// reconciling an update is maintenance and is never
/// offered here.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComfyUpdatePlanArgs {
    /// Private store root the plan binds.
    cache: Option<String>,
    /// Named comfy-cli binary path.
    comfy_cli: Option<String>,
    /// Named uv binary path.
    uv: Option<String>,
    /// Grant-bound download budget override in bytes.
    download_budget: Option<u64>,
    /// Grant-bound disk budget override in bytes.
    disk_budget: Option<u64>,
}

/// Resolves one recipe id for the MCP recipe door (SAI-231);
/// an unknown id is an invalid-arguments refusal naming the
/// stable code, never a silent substitution.
fn mcp_recipe_by_id(
    recipe_id: Option<&str>,
) -> Result<crate::media_recipe::MediaRecipeDescriptor, DomainError> {
    let id = recipe_id.unwrap_or(crate::media_recipe::PORTRAIT_RECIPE_ID);
    crate::media_recipe::recipe_by_id(id).ok_or_else(|| {
        DomainError::invalid_arguments(format!(
            "comfy_recipe_unknown: recipe \"{id}\" is not shipped by this build; shipped recipes: {}",
            crate::media_recipe::media_recipes()
                .iter()
                .map(|recipe| recipe.recipe_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })
}

/// Rejects any argument for a tool whose published schema
/// admits none (SAI-144): an extra field must not succeed
/// under a schema that forbids it, in either direction of
/// the signature agreement between `tools/list` and dispatch.
fn reject_extra_args(tool: &str, arguments: &Value) -> Result<(), DomainError> {
    let empty = matches!(arguments, Value::Object(map) if map.is_empty())
        || matches!(arguments, Value::Null);
    if empty {
        Ok(())
    } else {
        Err(DomainError::invalid_arguments(format!(
            "{tool} admits no arguments under its published schema; got {arguments}"
        )))
    }
}

/// Arguments of `saiakera_job_submit` (SAI-159, mirror of
/// `job submit --run`): intention fields as data (never paths);
/// project and owner are host-fixed. `input_digest` is optional
/// and, when declared, must equal the computed digest.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobSubmitArgs {
    /// Caller idempotency key for this intention.
    idempotency_key: String,
    /// Bound base revision.
    base_revision: String,
    /// Local backend name (`fake-render-v1`/`cpu-render-v1`).
    backend: String,
    /// Declared input frame.
    frame: u32,
    /// Declared input count.
    count: u32,
    /// Declared input rate.
    fps: u16,
    /// Declared camera end in centimeters.
    end_cm: u16,
    /// Generative seed field (SAI-252, media route only):
    /// `0..=65535` in v1; omitted on cinematic and legacy
    /// media inputs. Over-bound values refuse whole at job
    /// validation with a seed-named diagnostic.
    seed: Option<u64>,
    /// Declared input digest, if the client computed one.
    input_digest: Option<String>,
    /// Reserved quota amount (integer of the declared unit).
    quota_amount: u64,
    /// Reserved quota unit (exact, e.g. `frames`).
    quota_unit: String,
    /// Bounded artifact expiry (`AAAA-MM-DD`).
    expires_on: String,
    /// Injected current date (`AAAA-MM-DD`).
    date: String,
}

/// Arguments of `saiakera_job_status` (SAI-159).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobStatusArgs {
    /// Job record id to read.
    job_id: String,
}

/// Arguments of `saiakera_job_cancel` (SAI-159).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobCancelArgs {
    /// Job record id to cancel.
    job_id: String,
    /// Declared cancellation reason code.
    reason: String,
    /// Injected current date (`AAAA-MM-DD`).
    date: String,
}

/// Arguments of `saiakera_read_clock_range` (mirror of `clock-range`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadClockRangeArgs {
    /// First montage frame of the range (included).
    start: u32,
    /// First montage frame after the range (excluded).
    end: u32,
    /// Effective selected film revision the client claims to have inspected.
    base_revision: Option<String>,
}

/// Result of a tool that did run: structured content and, for the frame, the JPEG image in base64.
struct ToolOutcome {
    structured: Value,
    image: Option<(String, String)>,
    /// Domain refusal carried as a tool result (`isError`):
    /// recipe calls only (SAI-156 AC5). Protocol failures
    /// never take this channel; they stay JSON-RPC errors.
    is_error: bool,
    /// Bounded text fallback derived from the same
    /// structured content (recipe calls, SAI-156 AC5);
    /// `None` keeps the legacy full serialization.
    text_override: Option<String>,
}

impl ToolOutcome {
    fn text(structured: Value) -> Self {
        Self {
            structured,
            image: None,
            is_error: false,
            text_override: None,
        }
    }
}

/// Arguments of `saiakera_run_recipe` (SAI-156): a typed
/// recipe id plus its typed arguments as data. Program
/// text has no field to travel in.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRecipeArgs {
    /// Canonical or aliased published recipe id.
    recipe_id: String,
    /// Typed arguments of that recipe, never script text.
    arguments: Value,
}

/// Reference intent over the installed descriptor
/// (SAI-156 AC6): the `sai.direct({scene, seed})` form,
/// expanded server-side from the descriptor defaults.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipeIntent {
    /// Installed direction descriptor (`orrery`).
    scene: String,
    /// Exact seed as decimal wire text.
    seed: String,
}

/// Typed arguments of `orrery-compare` (SAI-156): exactly
/// one plan source (intent or installed plan wire), with
/// the SDK plan defaults read for every omitted field.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareRecipeArgs {
    /// Reference intent over the descriptor defaults.
    intent: Option<RecipeIntent>,
    /// Installed orrery plan wire, as data.
    orrery_plan: Option<crate::compare::OrreryPlanWire>,
    /// Director goals; default: the plan goals.
    goals: Option<Vec<String>>,
    /// Declared yaw axis; default: the orrery sweep.
    yaw_axis: Option<crate::compare::YawAxisSpec>,
    /// Maximum picks; default 2 (the SDK facade profile).
    limit: Option<u32>,
    /// Requested encoded images; only zero is admitted.
    images: Option<u32>,
    /// Revision the caller expects the plan to bind to.
    expected_revision: Option<String>,
}

/// Typed arguments of `orrery-review` (SAI-156): exactly
/// one plan source, with the SDK preview defaults read
/// for every omitted field.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewRecipeArgs {
    /// Reference intent over the descriptor defaults.
    intent: Option<RecipeIntent>,
    /// Installed orrery plan wire, as data.
    orrery_plan: Option<crate::compare::OrreryPlanWire>,
    /// Explicit ordered frames; default: decisive events.
    frames: Option<Vec<u32>>,
    /// Maximum events per page; default 8.
    limit: Option<u32>,
    /// Stills to encode; default 0 (references only).
    images: Option<u32>,
    /// Declared look word; default `neutral`.
    look: Option<String>,
    /// Continuation offset for the default selection.
    cursor: Option<u32>,
    /// Revision the caller expects the plan to bind to.
    expected_revision: Option<String>,
}

/// Typed arguments of `orrery-animatic` (SAI-182): exactly
/// one plan source, the page limit, the explicit gap policy
/// and an optional exact output rate. The recipe publishes
/// the validated range manifest only; encoding a movie is
/// the local CLI/SDK surface, never this transport.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnimaticRecipeArgs {
    /// Reference intent over the descriptor defaults.
    intent: Option<RecipeIntent>,
    /// Installed orrery plan wire, as data.
    orrery_plan: Option<crate::compare::OrreryPlanWire>,
    /// Maximum events per page; default 8.
    limit: Option<u32>,
    /// Gap policy word; default `refuse`.
    gap_policy: Option<String>,
    /// Exact output rate; default the source rate.
    output_rate: Option<crate::film::FrameRate>,
    /// Revision the caller expects the plan to bind to.
    expected_revision: Option<String>,
}

/// Typed arguments of `orrery-comic-pages` (SAI-188):
/// exactly one plan source and the page limit. The recipe
/// publishes the bounded two-page layout only; exporting
/// the HTML pages is the local CLI/SDK surface, never this
/// transport (stated as `export: not_attached_local_only`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComicRecipeArgs {
    /// Reference intent over the descriptor defaults.
    intent: Option<RecipeIntent>,
    /// Installed orrery plan wire, as data.
    orrery_plan: Option<crate::compare::OrreryPlanWire>,
    /// Maximum events per board page; default 8.
    limit: Option<u32>,
    /// Revision the caller expects the plan to bind to.
    expected_revision: Option<String>,
    /// Declared speakers by stable event id.
    #[serde(default)]
    speakers: std::collections::BTreeMap<String, crate::comic::SpeakerDecl>,
    /// Declared dialogue by stable event id.
    #[serde(default)]
    dialogue: std::collections::BTreeMap<String, String>,
    /// Local ink treatment switch (decorative only).
    #[serde(default)]
    ink: bool,
    /// Local halftone decoration switch (decorative only).
    #[serde(default)]
    halftone: bool,
}

/// Typed arguments of `k8s-service-lesson` (SAI-189): the
/// single typed lesson brief as data, never a path or
/// program text. The brief validates in the lesson planner
/// with its stable codes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LessonRecipeArgs {
    /// The typed lesson brief wire.
    brief: crate::lesson::LessonBrief,
    /// Must be 0; this recipe encodes no image.
    #[serde(default)]
    images: Option<i64>,
    /// Must equal the lesson descriptor revision.
    #[serde(default)]
    expected_revision: Option<String>,
}

/// Typed arguments of `toon-ink` (SAI-193): bounded
/// toon settings and capability names as data, never
/// program text and never image bytes. Omitted
/// settings read the installed `cartoon-ink` look; the
/// settings wire itself refuses unknown fields (user
/// shader text) at parse time.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ToonRecipeArgs {
    /// Typed ToonSettings wire; default: cartoon-ink.
    #[serde(default)]
    settings: Option<crate::toon::ToonSettings>,
    /// Requested passes by name; halftone and shader
    /// names refuse typed in the toon core.
    #[serde(default)]
    capabilities: Vec<String>,
    /// Must be 0; this recipe encodes no image.
    #[serde(default)]
    images: Option<i64>,
    /// Must equal the current describe revision.
    #[serde(default)]
    expected_revision: Option<String>,
}

/// Typed arguments of `orrery-inspect` (SAI-156): one
/// opaque reference minted by a compare pick or a review
/// still in this session.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectRecipeArgs {
    /// Opaque retained reference to resolve.
    #[serde(rename = "ref")]
    reference: String,
}

/// Brief-form intent of `evade-and-fall` (SAI-191): the SDK
/// `sai.direct` vocabulary over the installed descriptor.
/// Every term but `scene` is optional and reads the
/// descriptor default, exactly as the TypeScript mirror
/// (`planEvadeFallDirect`) resolves it; the resolved intent
/// is then validated by the Rust descriptor validator, so
/// both surfaces refuse the same terms with the same codes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvadeIntentArgs {
    /// Installed scene descriptor (`rooftop`).
    scene: String,
    /// Actor identity; default: the descriptor actor.
    actor: Option<String>,
    /// Action identifier; default: the descriptor action.
    action: Option<String>,
    /// Camera preset; default: the descriptor camera.
    camera: Option<String>,
    /// Look preset; default: the descriptor look.
    look: Option<String>,
    /// Shot duration in seconds; default: the authored 6 s.
    duration: Option<f32>,
    /// Guide constraint names; default: all five.
    constraints: Option<Vec<String>>,
    /// Actor height in meters; default: the authored height.
    #[serde(rename = "actorHeightM")]
    actor_height_m: Option<f32>,
    /// Outfit preset identifier; default: long-jacket.
    outfit: Option<String>,
    /// World frame of the second impact; default 48.
    #[serde(rename = "impactWorldFrame")]
    impact_world_frame: Option<u32>,
    /// Rooftop size in meters; default: the authored 30 m.
    #[serde(rename = "rooftopSizeM")]
    rooftop_size_m: Option<f32>,
    /// Author the skyline blocks; default true.
    skyline: Option<bool>,
    /// Author the antennae; default true.
    antennas: Option<bool>,
    /// Author the railings; default true.
    railings: Option<bool>,
}

/// Typed arguments of `evade-and-fall` (SAI-191): exactly
/// one form — the brief `intent`, or the explicit expanded
/// parameters (the SDK `sai.recipe("evade-and-fall", …)`
/// vocabulary) at the top level — plus the shared image and
/// revision guards. Program text has no field to travel in.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvadeRecipeArgs {
    /// Brief-form intent over the descriptor defaults.
    intent: Option<EvadeIntentArgs>,
    /// Actor height in meters (explicit form).
    #[serde(rename = "actorHeightM")]
    actor_height_m: Option<f32>,
    /// Outfit preset identifier (explicit form).
    outfit: Option<String>,
    /// World frame of the second impact (explicit form).
    #[serde(rename = "impactWorldFrame")]
    impact_world_frame: Option<u32>,
    /// Rooftop size in meters (explicit form).
    #[serde(rename = "rooftopSizeM")]
    rooftop_size_m: Option<f32>,
    /// Author the skyline blocks (explicit form).
    skyline: Option<bool>,
    /// Author the antennae (explicit form).
    antennas: Option<bool>,
    /// Author the railings (explicit form).
    railings: Option<bool>,
    /// Guide constraint names (explicit form).
    constraints: Option<Vec<String>>,
    /// Requested encoded images; only zero is admitted.
    images: Option<u32>,
    /// Revision the caller expects the descriptor to bind to.
    expected_revision: Option<String>,
}

/// Typed arguments of `station-concept-sheet` (SAI-181):
/// the installed axes at one seed, with display, thumbnail,
/// framing and shared image/revision guards. Program text
/// has no field to travel in.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConceptRecipeArgs {
    /// Base variation seed; default 0.
    seed: Option<u64>,
    /// Display rows 1..=6; default 6.
    limit: Option<usize>,
    /// Image-free thumbnails requested 0..=3; default 0.
    thumbnails: Option<usize>,
    /// Framing envelope extents `[x, y, z]` in meters.
    frame_max_size_m: Option<[f32; 3]>,
    /// Requested encoded images; only zero is admitted.
    images: Option<u32>,
    /// Station source revision the caller expects.
    expected_revision: Option<String>,
}

/// Typed arguments of `pose-2d-character` (SAI-183): one
/// whole-character pose — a beat (or an explicit frame),
/// an optional whole-face expression selection and an
/// optional shot scale. There is deliberately no joint
/// or angle field: unknown keys (per-joint calls) refuse
/// as `invalid_arguments`. Program text has no field.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CharacterRecipeArgs {
    /// Beat name to pose at its key frame.
    beat: Option<String>,
    /// Expression selected for the whole pose. Named
    /// `expression_id`, not `expression`: the recipe
    /// door's program-text guard refuses a bare
    /// `expression` key as supplied code.
    expression_id: Option<String>,
    /// Clock frame to sample instead of the beat key.
    frame: Option<u32>,
    /// Uniform actor shot scale; positive when present.
    scale: Option<f64>,
    /// Requested encoded images; only zero is admitted.
    images: Option<u32>,
    /// Descriptor revision the caller expects.
    expected_revision: Option<String>,
}

/// Typed arguments of `hold-drawings` (SAI-184): one
/// output frame of the installed twos-and-threes
/// schedule. There is deliberately no per-frame host,
/// launch or drawing-replacement field: unknown keys
/// refuse as `invalid_arguments`, and the schedule is
/// read, never driven frame by frame. Program text has
/// no field.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DrawingHoldsRecipeArgs {
    /// Output frame to sample (default 0).
    frame: Option<u32>,
    /// Requested encoded images; only zero is admitted.
    images: Option<u32>,
    /// Descriptor revision the caller expects.
    expected_revision: Option<String>,
}

/// Typed arguments of `parallax-landscape`
/// (SAI-185): one frame at one pan, an optional
/// viewport, an optional plate view inside the
/// declared cone, and an optional vegetation-
/// scoped reseed. There is deliberately no
/// per-layer or per-element field: unknown keys
/// refuse as `invalid_arguments`. Program text
/// has no field.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParallaxRecipeArgs {
    /// Clock frame for the subject track (default 0).
    frame: Option<u32>,
    /// Pan X in design pixels (default 0).
    pan_x_px: Option<f64>,
    /// Pan Y in design pixels (default 0).
    pan_y_px: Option<f64>,
    /// Seed scoped to the vegetation layer only.
    vegetation_seed: Option<u64>,
    /// Viewport width in render pixels (default 960).
    viewport_width_px: Option<u32>,
    /// Viewport height in render pixels (default 540).
    viewport_height_px: Option<u32>,
    /// Flat-plate yaw in degrees (default 0).
    plate_yaw_deg: Option<f64>,
    /// Flat-plate pitch in degrees (default 0).
    plate_pitch_deg: Option<f64>,
    /// Requested encoded images; only zero is admitted.
    images: Option<u32>,
    /// Descriptor revision the caller expects.
    expected_revision: Option<String>,
}

impl EvadeRecipeArgs {
    /// Whether any explicit-form parameter travelled.
    fn has_explicit(&self) -> bool {
        self.actor_height_m.is_some()
            || self.outfit.is_some()
            || self.impact_world_frame.is_some()
            || self.rooftop_size_m.is_some()
            || self.skyline.is_some()
            || self.antennas.is_some()
            || self.railings.is_some()
            || self.constraints.is_some()
    }
}

/// Safe recovery step shared by recipe domain refusals
/// (SAI-156 AC3): it names no project path, because paths
/// never travel on this surface.
const RECIPE_NEXT_ACTION: &str = "describe the recipe with saiakera_discover and retry with typed arguments; no project path is needed";

/// First program-text key in a recipe call, when one is
/// supplied anywhere in the arguments (SAI-156 AC6): keys
/// that name code (`script`, `code`, `program`, ...) are
/// refused before any typed parsing, so supplied program
/// text can never become an invocation.
fn program_text_key(value: &Value) -> Option<String> {
    const KEYS: [&str; 8] = [
        "script",
        "code",
        "program",
        "source",
        "eval",
        "expression",
        "shell",
        "command",
    ];
    match value {
        Value::Object(map) => {
            for (key, nested) in map {
                if KEYS.contains(&key.to_lowercase().as_str()) {
                    return Some(key.clone());
                }
                if let Some(found) = program_text_key(nested) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(program_text_key),
        _ => None,
    }
}

/// Bounded text fallback derived from a structured result
/// (SAI-156 AC5): the compact serialization itself, cut at
/// the published cap on a char boundary.
fn bounded_text(value: &Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_default();
    let cap = crate::discovery::RECIPE_TEXT_FALLBACK_MAX_BYTES;
    if text.len() <= cap {
        return text;
    }
    let mut prefix = String::new();
    for character in text.chars() {
        if prefix.len() + character.len_utf8() > cap {
            break;
        }
        prefix.push(character);
    }
    prefix.push_str("…[truncated]");
    prefix
}

/// Internal counters of a refused recipe call (SAI-156
/// AC4): counted apart from the MCP exchange, all zero
/// because nothing ran.
fn internal_zero() -> Value {
    json!({
        "calls": 0, "samples": 0, "preparations": 0, "worlds_resolved": 0,
        "projections": 0, "encodings": 0, "encoded_bytes": 0,
        "bytes_attached": 0, "images_encoded": 0,
    })
}

/// Builds a recipe `CallToolResult` envelope (SAI-156):
/// structured content plus its bounded text fallback, the
/// domain result or refusal, the internal counters and
/// the MCP exchange sizes kept apart. `response_bytes`
/// and `text_bytes` are settled over the final envelope.
fn recipe_envelope(
    recipe_id: &str,
    result: Option<Value>,
    error: Option<(String, String, String)>,
    internal: Value,
    request_bytes: usize,
) -> ToolOutcome {
    let ok = error.is_none();
    let mut envelope = json!({
        "schema": "saiakera.recipe-result.v1",
        "recipe_id": recipe_id,
        "ok": ok,
        "exchange": {"request_bytes": request_bytes, "response_bytes": 0, "text_bytes": 0},
        "internal": internal,
    });
    if let Value::Object(map) = &mut envelope {
        if let Some(result) = result {
            map.insert("result".to_string(), result);
        }
        if let Some((code, message, next_action)) = error {
            map.insert(
                "error".to_string(),
                json!({"code": code, "message": message, "next_action": next_action}),
            );
        }
    }
    let mut text = String::new();
    for _ in 0..3 {
        let response_bytes = serde_json::to_string(&envelope).map_or(0, |s| s.len());
        text = bounded_text(&envelope);
        if let Value::Object(map) = &mut envelope
            && let Some(exchange) = map.get_mut("exchange")
        {
            exchange["response_bytes"] = json!(response_bytes);
            exchange["text_bytes"] = json!(text.len());
        }
    }
    ToolOutcome {
        structured: envelope,
        image: None,
        is_error: !ok,
        text_override: Some(text),
    }
}

/// A recipe domain refusal as a tool result (SAI-156 AC5):
/// `isError` with the stable code and the safe next action
/// in structured content, never a JSON-RPC protocol error.
fn recipe_error(
    recipe_id: &str,
    code: impl Into<String>,
    message: impl Into<String>,
    next_action: impl Into<String>,
    request_bytes: usize,
) -> ToolOutcome {
    recipe_envelope(
        recipe_id,
        None,
        Some((code.into(), message.into(), next_action.into())),
        internal_zero(),
        request_bytes,
    )
}

/// Parses one recipe's typed arguments; a shape failure is
/// a domain refusal of that recipe, with its typed
/// contract named instead of a protocol error.
fn parse_recipe_args<T: serde::de::DeserializeOwned>(
    recipe_id: &str,
    arguments: &Value,
    request_bytes: usize,
) -> Result<T, ToolOutcome> {
    serde_json::from_value(arguments.clone()).map_err(|error| {
        recipe_error(
            recipe_id,
            INVALID_ARGUMENTS,
            format!("The recipe arguments do not meet the typed contract: {error}"),
            RECIPE_NEXT_ACTION,
            request_bytes,
        )
    })
}

/// Resolves the one plan source of a recipe call (SAI-156
/// AC6): either the reference intent, expanded from the
/// installed descriptor defaults exactly as the SDK
/// expands `sai.direct`, or an installed plan wire through
/// the compare wire reader. Both or neither refuse.
fn recipe_plan(
    recipe_id: &str,
    intent: Option<RecipeIntent>,
    wire: Option<crate::compare::OrreryPlanWire>,
    request_bytes: usize,
) -> Result<crate::procedural::orrery::OrreryPlan, ToolOutcome> {
    use crate::procedural::orrery::{ORRERY_ID, OrreryParams};
    use crate::procedural::schema::ParameterValues;
    match (intent, wire) {
        (Some(intent), None) => {
            if intent.scene != ORRERY_ID {
                return Err(recipe_error(
                    recipe_id,
                    crate::discovery::UNKNOWN_RECIPE,
                    format!(
                        "unknown direction descriptor `{}`; published descriptors: orrery",
                        intent.scene
                    ),
                    "name the installed descriptor in scene, or send its expanded orrery_plan wire",
                    request_bytes,
                ));
            }
            let seed: u64 = intent.seed.parse().map_err(|_| {
                recipe_error(
                    recipe_id,
                    "invalid_plan_wire",
                    format!("seed `{}` is not decimal u64 wire text", intent.seed),
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                )
            })?;
            let resolved = OrreryParams::resolve(&ParameterValues::new()).map_err(|error| {
                recipe_error(
                    recipe_id,
                    error.code.to_string(),
                    error.message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                )
            })?;
            resolved.expand(seed).map_err(|error| {
                recipe_error(
                    recipe_id,
                    error.code.to_string(),
                    error.message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                )
            })
        }
        (None, Some(wire)) => crate::compare::orrery_plan_from_wire(&wire).map_err(|error| {
            recipe_error(
                recipe_id,
                error.code,
                error.message,
                RECIPE_NEXT_ACTION,
                request_bytes,
            )
        }),
        (Some(_), Some(_)) => Err(recipe_error(
            recipe_id,
            "invalid_plan_wire",
            "a recipe names one plan source (intent or orrery_plan), not both",
            RECIPE_NEXT_ACTION,
            request_bytes,
        )),
        (None, None) => Err(recipe_error(
            recipe_id,
            INVALID_ARGUMENTS,
            "a recipe names no plan source; send intent or orrery_plan",
            RECIPE_NEXT_ACTION,
            request_bytes,
        )),
    }
}

/// The compact fraction of a candidate summary: the SDK
/// stores full precision; the compact transport rounds to
/// four decimals and says so in the registry legend.
fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn goal_words(goals: &[crate::compare::Goal]) -> Vec<&'static str> {
    goals.iter().map(|goal| goal.word()).collect()
}

/// Compact compare projection (SAI-156 AC2): the SDK
/// summary with per-candidate frame arrays replaced by
/// summary tuples `[worst_frame, worst_fraction,
/// occluded_frames, measured_frames, satisfied_goals,
/// eligible]` under each candidate id (failures keep
/// their located object), so a normal Orbe comparison
/// fits the published 2 KiB domain cap with zero encoded
/// images. Full frame facts stay behind each pick ref.
fn compact_compare(report: &crate::compare::CompareReport) -> Value {
    use crate::compare::CandidateOutcome;
    let mut candidates = serde_json::Map::new();
    for (id, outcome) in &report.candidates {
        let summary = match outcome {
            CandidateOutcome::Evaluated(fact) => json!([
                fact.worst_frame,
                round4(fact.worst_fraction),
                fact.occluded_frames,
                fact.measured_frames,
                goal_words(&fact.satisfied_goals),
                fact.eligible,
            ]),
            CandidateOutcome::Failed(failure) => json!({
                "id": failure.id, "code": failure.code, "message": failure.message,
            }),
        };
        candidates.insert(id.clone(), summary);
    }
    json!({
        "schema": report.schema,
        "status": match report.status {
            crate::compare::CompareStatus::Review => "review",
            crate::compare::CompareStatus::NoMatch => "no_match",
            crate::compare::CompareStatus::Incomplete => "incomplete",
        },
        "revision": report.revision,
        "subject": report.subject,
        "seed": report.seed.to_string(),
        "goals": goal_words(&report.goals),
        "limit": report.limit,
        "claim": report.claim,
        "picks": report.picks.iter().map(|pick| json!({
            "id": pick.id,
            "yaw_deg": pick.yaw_deg,
            "goals": goal_words(&pick.goals),
            "reasons": pick.reasons,
            "worst_frame": pick.worst_frame,
            "worst_fraction": round4(pick.worst_fraction),
            "ref": pick.reference,
        })).collect::<Vec<_>>(),
        "deferred_goals": goal_words(&report.deferred_goals),
        "candidates": Value::Object(candidates),
        "rejected": report.rejected.iter().map(|failure| json!({
            "id": failure.id, "code": failure.code, "message": failure.message,
        })).collect::<Vec<_>>(),
        "gaps": report.gaps.iter().map(|gap| json!({
            "code": gap.code,
            "candidate_id": gap.candidate_id,
            "frames": gap.frames,
            "message": gap.message,
            "next_step": gap.next_step,
        })).collect::<Vec<_>>(),
        "totals": {
            "candidates_requested": report.totals.candidates_requested,
            "candidates_evaluated": report.totals.candidates_evaluated,
            "candidates_failed": report.totals.candidates_failed,
            "frames_per_candidate": report.totals.frames_per_candidate,
            "view_checks": report.totals.view_checks,
            "world_instants_resolved": report.totals.world_instants_resolved,
            "preparations": report.totals.preparations,
        },
    })
}

/// Compact review projection (SAI-156 AC3): lean events
/// and still references with the coverage and the
/// sampling/projection/encoding counters counted apart;
/// pose digests and frame facts stay behind each still
/// reference, resolved by `orrery-inspect`.
fn compact_review(report: &crate::review::ReviewReport) -> Value {
    json!({
        "schema": report.schema,
        "revision": report.revision,
        "subject": report.subject,
        "seed": report.seed.to_string(),
        "mode": report.mode,
        "look": report.look,
        "coverage": {
            "kind": report.coverage.kind,
            "covers_all_frames": report.coverage.covers_all_frames,
            "complete_interval_check": report.coverage.complete_interval_check,
            "checked_frames": report.coverage.checked_frames,
            "total_frames": report.coverage.total_frames,
        },
        "events": report.events.iter().map(|event| json!({
            "event_id": event.event_id,
            "shot": event.shot,
            "shot_range": event.shot_range,
            "montage": event.montage,
            "local": event.local,
            "world": event.world,
            "reason": event.reason,
            "ref": event.evidence_ref,
        })).collect::<Vec<_>>(),
        "stills": report.stills.iter().map(|still| {
            let mut entry = json!({
                "ref": still.reference,
                "montage": still.montage,
                "shot": still.shot,
                "local": still.local,
                "world": still.world,
                "encoded": still.encoded,
            });
            if let Some(digest) = &still.payload_digest {
                entry["payload_digest"] = json!(digest);
                entry["encoded_bytes"] = json!(still.encoded_bytes);
            }
            entry
        }).collect::<Vec<_>>(),
        "omitted": report.omitted,
        "continuation": report.continuation,
        "next_step": report.next_step,
        "counters": report.counters,
        "reuse": report.reuse,
    })
}

/// Compact evade-and-fall projection (SAI-191): the
/// descriptor facts and the resolved brief intent of the
/// validated plan, with beats as `[name, world]` tuples,
/// rig sizes as counts, and intent terms the validator
/// pins to the descriptor (scene/actor/action/camera/look)
/// stated once at the top level instead of twice. The
/// declared tolerances and capability absences travel
/// verbatim, under the published 2 KiB domain cap. No
/// frame data, no rig geometry and no encoded image
/// travel: this is the planning fact set the SDK mirror
/// expands from the same descriptor, counted here as
/// data, never drawn.
fn compact_evade(plan: &crate::motion::evade_fall::EvadeFallPlan) -> Value {
    let descriptor = &plan.descriptor;
    let intent = &plan.intent;
    let capabilities = &descriptor.capabilities;
    // Serialize the typed descriptor/intent once, as the
    // SAI-169 fixture mirror does (string round-trip): f32
    // fields then travel in their shortest round-trip form
    // (0.02, not the exact f64 expansion a `json!` f32
    // literal or a direct `to_value` would print), so the
    // compact facts match the SDK mirror on every number.
    let descriptor_json: Value = serde_json::to_string(descriptor)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    let mut intent_json: Value = serde_json::to_string(intent)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    if let Value::Object(map) = &mut intent_json {
        // Validator-pinned terms already stated at the top
        // level; the intent object keeps only its own facts.
        for key in ["scene", "actor", "action", "camera", "look", "constraints"] {
            map.remove(key);
        }
    }
    json!({
        "schema": "saiakera.evade-fall.v1",
        "recipe": descriptor.recipe,
        "descriptor_version": descriptor.version,
        "revision": crate::discovery::BUILD_REVISION,
        "root": descriptor.root,
        "scene": descriptor.scene,
        "environment": descriptor.environment,
        "actor": descriptor.actor,
        "action": descriptor.action,
        "camera": descriptor.camera,
        "look": descriptor.look,
        "outfit_presets": descriptor.outfit_presets,
        "fps": descriptor.fps,
        "local_frames": descriptor.local_frames,
        "world_frames": descriptor.world_frames,
        "hold": {"from": descriptor.hold.from, "until": descriptor.hold.until},
        "beats": descriptor.beats.iter().map(|beat| json!([beat.name, beat.world])).collect::<Vec<_>>(),
        "orbit": descriptor_json["orbit"].clone(),
        "constraints": intent.constraints,
        "tolerances": descriptor_json["tolerances"].clone(),
        "rig_bone_count": descriptor.rig_bones.len(),
        "rig_joint_count": descriptor.rig_joints.len(),
        "hand_anchors": descriptor.hand_anchors,
        "authored_actor_height_m": descriptor_json["actor_height_m"].clone(),
        "authored_rooftop_size_m": descriptor_json["rooftop_size_m"].clone(),
        "capabilities": descriptor_json["capabilities"].clone(),
        "intent": intent_json,
        "time_mapping": {
            "hold_local_frames": descriptor.hold.until - descriptor.hold.from,
            "first_resumed_local": descriptor.hold.until,
            "first_new_world_local": descriptor.hold.until + 1,
            "consecutive_dodge_readings": descriptor.hold.until - descriptor.hold.from + 1,
        },
        "anchor_support": {
            "anchors": "baked_track_pure_reading",
            "planar_mapping": capabilities.planar_mapping,
            "planar_cutout_rig": capabilities.planar_cutout_rig,
            "skin_deformation": capabilities.skin_deformation,
        },
    })
}

/// Compact concept-sheet projection (SAI-181): lean
/// candidate rows (identity, fingerprints, bounds, framing
/// verdict — display-bounded), picks with their reasons,
/// image-free thumbnail references, omitted count and work
/// counters, under the published 8 KiB domain cap. No
/// geometry, material maps or encoded image travel: full
/// facts stay behind bounded references in the session.
fn compact_concept(report: &crate::concept_sheet::ConceptSheetReport) -> Value {
    let displayed = report.candidates.iter().take(report.displayed_count);
    json!({
        "schema": report.schema,
        "recipe": report.recipe_id,
        "status": report.status,
        "complete": report.complete,
        "source_revision": report.source_revision,
        "sheet_revision": report.sheet_revision,
        "candidates": displayed.map(|candidate| json!({
            "concept_id": candidate.concept_id,
            "silhouette": candidate.silhouette,
            "palette": candidate.palette,
            "geometry_fingerprint": candidate.geometry_fingerprint,
            "look_fingerprint": candidate.look_fingerprint,
            "seed": candidate.seed,
            "bounds": candidate.bounds.as_ref().map(|bounds| json!({
                "min": bounds.min,
                "max": bounds.max,
            })),
            "cache_hit": candidate.cache_hit,
            "fits_frame": candidate.fits_frame,
            "reference": candidate.reference,
        })).collect::<Vec<_>>(),
        "total_concepts": report.candidates.len(),
        "displayed": report.displayed_count,
        "omitted": report.omitted_count,
        "picks": report.picks.iter().map(|pick| json!({
            "concept_id": pick.concept_id,
            "reasons": pick.reasons,
            "reference": pick.reference,
        })).collect::<Vec<_>>(),
        "thumbnails": report.thumbnails.iter().map(|thumbnail| json!({
            "concept_id": thumbnail.concept_id,
            "bounds": {"min": thumbnail.bounds.min, "max": thumbnail.bounds.max},
            "geometry_fingerprint": thumbnail.geometry_fingerprint,
            "look_fingerprint": thumbnail.look_fingerprint,
            "reference": thumbnail.reference,
            "encoded": thumbnail.encoded,
        })).collect::<Vec<_>>(),
        "failed_rule": report.failed_rule,
        "missing_capability": report.missing_capability,
        "counters": {
            "concepts": report.counters.concepts,
            "charged_variants": report.counters.charged_variants,
            "cache_hits": report.counters.cache_hits,
            "generations": report.counters.generations,
            "visits": report.counters.visits,
            "thumbnails_rendered": report.counters.thumbnails_rendered,
            "encodings": report.counters.encodings,
        },
    })
}

/// Compact character-pose projection (SAI-183): lean
/// per-part rows (pivot, angle, draw order), the resolved
/// draw order, projected semantic hand anchors and
/// counters, under the published 8 KiB domain cap. No
/// geometry or encoded image travels: part geometry
/// stays in the typed recipe, pixels stay behind the
/// SAI-179 vector pipeline in the Rust consumer.
fn compact_character(report: &crate::character2d::CharacterReport) -> Value {
    json!({
        "schema": report.schema,
        "recipe": crate::character2d::RECIPE_ID,
        "actor_id": report.actor_id,
        "viewpoint": report.viewpoint,
        "frame": report.frame,
        "beat": report.beat,
        "expression": report.expression,
        "canvas": {"width_px": report.canvas.width_px, "height_px": report.canvas.height_px},
        "actor_scale": report.actor_scale,
        "parts": report.parts.iter().map(|part| json!({
            "part_id": part.part_id,
            "pivot": part.pivot_world,
            "angle_deg": part.angle_deg,
            "draw_order": part.draw_order,
        })).collect::<Vec<_>>(),
        "draw_order": report.draw_order,
        "hand_anchors": report.hand_anchors.iter().map(|anchor| json!({
            "anchor_id": anchor.anchor_id,
            "part_id": anchor.part_id,
            "at": anchor.world,
        })).collect::<Vec<_>>(),
        "contact": report.contact,
        "counters": {
            "parts": report.counters.parts,
            "joints": report.counters.joints,
            "beats": report.counters.beats,
            "expressions": report.counters.expressions,
            "samples_read": report.counters.samples_read,
            "encodings": report.counters.encodings,
        },
    })
}

/// Compact drawing-holds projection (SAI-184): the
/// sampled output frame (exposed drawing, slice
/// rectangle, exposure window, camera and background
/// positions, speed accent, squash affine), the
/// run-length schedule and the work counters, under
/// the published 8 KiB domain cap. No pixels travel,
/// no image is encoded and no host is launched.
fn compact_drawing_holds(
    plan: &crate::drawing_holds::HoldPlan,
    sample: &crate::drawing_holds::FrameSample,
) -> Value {
    let estimate = plan.estimate();
    json!({
        "schema": crate::drawing_holds::SCHEMA,
        "recipe": crate::drawing_holds::RECIPE_ID,
        "revision": crate::drawing_holds::source_revision(),
        "frame": sample.output_frame,
        "time": {"numerator": sample.time.numerator.to_string(), "denominator": sample.time.denominator},
        "drawing_id": sample.drawing_id,
        "drawing_index": sample.drawing_index,
        "slice_id": sample.slice_id,
        "slice_rect": sample.slice_rect,
        "role": sample.role.as_str(),
        "span_index": sample.span_index,
        "exposure": {"start_frame": sample.exposure_start_frame, "hold_frames": sample.exposure_hold_frames},
        "speed_accent": sample.speed_accent,
        "camera_position_px": sample.camera_position_px,
        "camera_speed_px_per_frame": sample.camera_speed_px_per_frame,
        "background_offset_px": sample.background_offset_px,
        "squash": {
            "applied": sample.squash_applied,
            "affine": [sample.squash.a, sample.squash.b, sample.squash.c, sample.squash.d, sample.squash.e, sample.squash.f],
        },
        "schedule": plan.schedule().iter().map(|entry| json!({
            "drawing_id": entry.drawing_id,
            "drawing_index": entry.drawing_index,
            "start_frame": entry.start_frame,
            "hold_frames": entry.hold_frames,
        })).collect::<Vec<_>>(),
        "counters": {
            "outputs": estimate.outputs,
            "spans": estimate.spans,
            "unique_drawings": estimate.unique_drawings,
            "unique_slices": estimate.unique_slices,
            "drawing_decodes": estimate.drawing_decodes,
            "decoded_bytes": estimate.decoded_bytes,
            "composites": estimate.composites,
            "reused_outputs": estimate.reused_outputs,
            "host_launches": estimate.host_launches,
            "encodings": estimate.encodings,
            "remote_resources_opened": estimate.remote_resources_opened,
        },
    })
}

/// Compact parallax projection (SAI-185): one
/// row per named layer (factor, exact shift,
/// coverage gaps, fingerprint), the anchored
/// subject with measured readability, fixed
/// screen labels, the flat-plate declaration
/// and the scoped-reseed reuse account, under
/// the published 8 KiB domain cap. Element
/// anchors stay in the typed report; no image
/// travels and no back side is claimed.
fn compact_parallax(
    plan: &crate::parallax::ParallaxPlan,
    report: &crate::parallax::ParallaxReport,
    reuse: Option<&crate::parallax::ReuseReport>,
) -> Value {
    let (regenerated, reused, generations): (Vec<String>, Vec<String>, u32) = match reuse {
        Some(report) => (
            report.regenerated_layers.clone(),
            report.reused_layers.clone(),
            report.generations,
        ),
        None => (
            Vec::new(),
            plan.recipe().layers.iter().map(|l| l.id.clone()).collect(),
            0,
        ),
    };
    json!({
        "schema": crate::parallax::SCHEMA,
        "recipe": crate::parallax::RECIPE_ID,
        "revision": crate::parallax::source_revision(),
        "frame": report.frame,
        "pan_px": report.pan_px,
        "viewport": {"width_px": report.viewport.width_px, "height_px": report.viewport.height_px},
        "viewport_scale": report.viewport_scale,
        "visible_design_rect": report.visible_design_rect,
        "layers": report.layers.iter().map(|layer| json!({
            "layer_id": layer.layer_id,
            "factor": layer.factor,
            "shift_px": layer.shift_px,
            "covers_viewport": layer.covers_viewport,
            "gaps_px": {
                "left": layer.gap_left_px, "right": layer.gap_right_px,
                "top": layer.gap_top_px, "bottom": layer.gap_bottom_px,
            },
            "elements": layer.elements.len(),
            "fingerprint": layer.fingerprint,
        })).collect::<Vec<_>>(),
        "subject": {
            "subject_id": report.subject.subject_id,
            "plane_layer_id": report.subject.plane_layer_id,
            "position_design_px": report.subject.position_design_px,
            "inside_visible": report.subject.inside_visible,
            "readable": report.subject.readable,
            "foreground_occlusion_fraction": round4(report.subject.foreground_occlusion_fraction),
            "vegetation_occlusion_fraction": round4(report.subject.vegetation_occlusion_fraction),
        },
        "screen_labels": report.screen_labels.iter().map(|label| json!({
            "label_id": label.label_id,
            "text": label.text,
            "position_design_px": label.position_design_px,
        })).collect::<Vec<_>>(),
        "plate": {
            "asset_id": report.plate.asset_id,
            "layer_id": report.plate.layer_id,
            "scale_px_per_unit": report.plate.scale_px_per_unit,
            "yaw_deg": report.plate.yaw_deg,
            "pitch_deg": report.plate.pitch_deg,
            "allowed_yaw_deg": report.plate.allowed_yaw_deg,
            "allowed_pitch_deg": report.plate.allowed_pitch_deg,
            "depth_claim": report.plate.depth_claim,
            "unseen_sides_claimed": report.plate.unseen_sides_claimed,
            "volumetric_depth_claimed": report.plate.volumetric_depth_claimed,
        },
        "occlusion_order": report.occlusion_order,
        "depth_claim": report.depth_claim,
        "reuse": {
            "regenerated_layers": regenerated,
            "reused_layers": reused,
            "generations": generations,
        },
        "counters": {
            "layers": report.counters.layers,
            "elements": report.counters.elements,
            "samples_read": report.counters.samples_read,
            "layers_generated": report.counters.layers_generated,
            "environment_generations": report.counters.environment_generations,
            "generation_count": plan.generation_count(),
            "encodings": report.counters.encodings,
        },
    })
}

/// Compact k8s-service-lesson projection (SAI-189): beats,
/// cue endpoint tuples with their safe-area verdicts, arrow
/// endpoints and the honesty declarations, under the published
/// 8 KiB domain cap. Caption texts and bounds stay in the
/// typed report; no image travels.
fn compact_lesson(report: &crate::lesson::LessonReport) -> Value {
    json!({
        "schema": crate::lesson::SCHEMA,
        "recipe": crate::lesson::RECIPE_ID,
        "revision": report.revision,
        "frames": report.frames,
        "fps": report.fps,
        "canvas": {"width_px": report.canvas[0], "height_px": report.canvas[1]},
        "beats": report.beats.iter().map(|(name, start, end)| json!([name, start, end])).collect::<Vec<_>>(),
        "cues": report.cues.iter().zip(report.caption_bounds.iter()).map(|(cue, bounds)| json!([
            cue.id, cue.start_frame, cue.end_frame, cue.start_ms, cue.end_ms, bounds.fits_safe_area,
        ])).collect::<Vec<_>>(),
        "arrows": report.arrows.iter().map(|arrow| json!({
            "id": arrow.id, "kind": arrow.kind, "from": arrow.from, "to": arrow.to,
        })).collect::<Vec<_>>(),
        "chosen_pod": report.chosen_pod,
        "chosen_pod_label": report.chosen_pod_label,
        "implies_fan_out": report.implies_fan_out,
        "guarantees_round_robin": report.guarantees_round_robin,
        "code_font_px": round4(report.code_font_px),
        "highlight_line": report.highlight_line,
        "measurer_id": report.measurer_id,
        "counters": {
            "images_encoded": report.counters.images_encoded,
            "frames_sampled": report.counters.frames_sampled,
            "frames_recomposed": report.counters.frames_recomposed,
            "frames_encoded": report.counters.frames_encoded,
        },
    })
}

/// Compact cartoon-ink projection (SAI-193): the
/// style delta, capability requirements, effective
/// settings and fingerprint, pass plan and device-run
/// account of the portable evaluation, plus the one
/// fixture still reference by digest, under the
/// published 8 KiB domain cap. No pixel and no shader
/// text travels.
fn compact_toon(
    result: &crate::toon::ToonRecipeResult,
    still: &crate::toon::ToonStillReference,
) -> Value {
    json!({
        "schema": crate::toon::SCHEMA,
        "recipe": crate::toon::RECIPE_ID,
        "look_id": result.look_id,
        "revision": crate::discovery::BUILD_REVISION,
        "descriptor_version": crate::toon::TOON_SEMANTICS_VERSION,
        "settings_fingerprint": result.settings_fingerprint,
        "settings": result.settings,
        "style_delta": result.style_delta,
        "capability_requirements": result.capability_requirements,
        "plan": result.plan,
        "device_run": result.device_run,
        "fixture": {
            "kind": "gradient-fixture",
            "width_px": crate::toon::REFERENCE_WIDTH,
            "height_px": crate::toon::REFERENCE_HEIGHT,
        },
        "still_references": [serde_json::to_value(still).unwrap_or(Value::Null)],
        "simulation_steps": {
            "before": result.simulation_steps_before,
            "after": result.simulation_steps_after,
            "delta": result.simulation_steps_delta,
        },
    })
}

/// Parses a tool's arguments rejecting foreign fields, so an invented key does not become a different operation.
fn args_of<T: serde::de::DeserializeOwned>(arguments: &Value) -> Result<T, DomainError> {
    serde_json::from_value(arguments.clone()).map_err(|e| {
        DomainError::invalid_arguments(format!("The arguments do not meet the contract: {e}"))
    })
}

/// JSON schemas of the project documents: the shared
/// discovery registry map (SAI-064), the same values the CLI
/// `schema` command publishes for every shared key.
fn schemas() -> Value {
    Value::Object(crate::discovery::schema_values())
}

/// Serializes a CLI report for the MCP client.
fn value_of<T: serde::Serialize>(value: &T, what: &str) -> Result<Value, DomainError> {
    serde_json::to_value(value)
        .map_err(|e| DomainError::new(INTERNAL_ERROR, format!("Could not serialize {what}: {e}")))
}

/// View of an assembly frame replicating `Film::view_of` with the public API (the same trick as `guide::film_view`), with the exact
/// instants of `time_at_frame`/`time_at_world_frame`.
fn film_view(film: &Film, p: &Placement) -> View {
    let frames = p.shot.end - p.shot.start;
    let layout = Layout::puerto();
    let montage_seconds = film
        .time_at_frame(u64::from(p.shot.start + p.local_frame))
        .to_f64() as f32;
    let mut view = View::with_layout_clock(
        p.local_frame,
        frames,
        montage_seconds,
        p.shot.camera_end_cm,
        layout,
    );
    let world_seconds = film.time_at_world_frame(u64::from(p.world_frame)).to_f64() as f32;
    let world = View::with_layout_clock(
        p.world_frame,
        frames,
        world_seconds,
        p.shot.camera_end_cm,
        layout,
    );
    view.drone = world.drone;
    view.seconds = world.seconds;
    view
}

/// Encodes a JPEG as MCP image content with its provenance.
fn image_outcome(jpeg: Vec<u8>, mut structured: Value) -> ToolOutcome {
    if let Value::Object(map) = &mut structured {
        map.insert("media_type".into(), json!("image/jpeg"));
        map.insert("width".into(), json!(W));
        map.insert("height".into(), json!(H));
        map.insert("bytes".into(), json!(jpeg.len()));
        map.insert(
            "blake3".into(),
            json!(blake3::hash(&jpeg).to_hex().to_string()),
        );
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    ToolOutcome {
        structured,
        image: Some(("image/jpeg".to_string(), data)),
        is_error: false,
        text_override: None,
    }
}

impl Config {
    /// Effective discovery grant of this session (SAI-144):
    /// the compiled `mcp` feature, the documents the host
    /// fixed and their loaded revisions. The MCP surface fixes
    /// a planner Brief, never a modules Assembly, so it offers
    /// no `rig` capability: rehearsal describe answers report
    /// the missing capability instead of planning against it.
    fn discovery_grant(&self) -> crate::discovery::DiscoveryGrant {
        let ctx = OperationContext::with_default_budget();
        let mut revisions = Vec::new();
        let mut film_revision = None;
        let mut selected_take_id = None;
        if let Ok(brief) = self.load_scene() {
            revisions.push(brief.revision());
        }
        if let Ok(film) = self.load_film()
            && let Ok((effective, selected)) = self.effective_film(&film)
        {
            film_revision = Some(effective.revision());
            selected_take_id = selected;
            revisions.push(effective.revision());
        }
        if let Ok(catalog) = self.load_catalog(&ctx) {
            revisions.push(crate::cinematic_context::catalog_revision(&catalog));
        }
        if let Ok(composition) = self.load_composition(&ctx) {
            revisions.push(crate::cinematic_context::composition_revision(&composition));
        }
        // SAI-201: the session grant carries the jobs
        // endpoint state and granted actions beside the
        // fixed documents, so discovery (cache key, topic and
        // describe availability, the published tool inventory)
        // reconciles with what dispatch actually allows.
        let jobs_enabled = self.jobs.is_some();
        crate::discovery::DiscoveryGrant {
            mcp_feature: true,
            scene_fixed: self.scene.is_some(),
            film_fixed: self.film.is_some(),
            cinematic_pair_fixed: self.catalog.is_some() && self.composition.is_some(),
            timeline_fixed: self.timeline.is_some(),
            features: crate::discovery::enabled_features(),
            scene_fields: Vec::new(),
            document_revisions: revisions,
            jobs_enabled,
            job_submit: jobs_enabled && self.job_actions.submit,
            job_status: jobs_enabled && self.job_actions.status,
            job_cancel: jobs_enabled && self.job_actions.cancel,
            film_revision,
            selected_take_id,
            isolated_compiled: cfg!(feature = "opensandbox"),
            isolated_endpoint: crate::discovery::isolated_endpoint_from_env(),
            isolated_verification: self.isolated_verification.clone(),
            provenance_fixed: self.provenance.is_some()
                || (self.jobs.is_some() && self.job_actions.status)
                || self.candidate_store.is_some(),
            provenance_digest: self.provenance_digest.clone(),
            provenance_digests: self
                .provenance_candidates
                .iter()
                .map(|candidate| candidate.digest.clone())
                .collect(),
        }
    }

    /// Provenance inventory of this session (SAI-247, set
    /// extended SAI-255): the fixed-candidate state and
    /// every digest a granted call may present. Published
    /// by the full discovery so a client reconciles the
    /// operation with its grant. The single-artifact keys
    /// mirror the first candidate.
    fn provenance_block(&self) -> Value {
        let candidates: Vec<Value> = self
            .provenance_candidates
            .iter()
            .zip(&self.provenance_labels)
            .map(|(candidate, label)| {
                json!({
                    "name": label,
                    "artifact_digest": candidate.digest,
                    "receipt_fixed": candidate.receipt_path.is_some(),
                })
            })
            .collect();
        json!({
            "enabled": self.provenance.is_some(),
            "name": if self.provenance.is_some() {
                json!(self.provenance_label)
            } else {
                Value::Null
            },
            "artifact_digest": self.provenance_digest,
            "receipt_fixed": self.provenance_receipt.is_some(),
            "artifact_digests": self
                .provenance_candidates
                .iter()
                .map(|candidate| candidate.digest.clone())
                .collect::<Vec<_>>(),
            "candidate_count": self.provenance_candidates.len(),
            "candidates": candidates,
            "job_store": self.jobs.is_some() && self.job_actions.status,
            "candidate_store": self.candidate_store.is_some(),
        })
    }

    /// `media_provenance` (SAI-247; fixed candidates
    /// SAI-255; mid-session store references SAI-255
    /// review): the bounded attributed summary of the one
    /// artifact the emitted reference names — a fixed
    /// candidate digest, a `job:<job_id>:<digest>` handle
    /// resolved through the host-fixed jobs store under
    /// this session's grant, or a
    /// `candidate:<candidate_id>` resolved through the
    /// host-fixed candidate store. Resolution happens at
    /// call time, so artifacts produced during this
    /// session inspect without reconfiguring; the path
    /// never comes from the client. Foreign, stale and
    /// unavailable refusals keep their stable codes
    /// (`crate::media_provenance`) and mutate nothing.
    fn media_provenance_inspect(
        &self,
        args: &crate::discovery::MediaProvenanceCall,
    ) -> Result<Value, DomainError> {
        // SAI-264: shape validation from the canonical
        // declaration, before any grant or resolution.
        if let Err(message) = crate::discovery::validate_media_provenance_fields(&args.fields) {
            return Err(DomainError::invalid_arguments(message));
        }
        let job_route = self.jobs.is_some() && self.job_actions.status;
        if self.provenance_candidates.is_empty()
            && !job_route
            && self.candidate_store.is_none()
        {
            return Err(DomainError::new(
                crate::media_provenance::PROV_UNAVAILABLE,
                "no provenance candidate or store is fixed for this session; \
                 the host fixes candidates with --provenance, the jobs store \
                 with --jobs or the candidate store with --candidate-store \
                 before inspection is granted",
            ));
        }
        let job_store = if job_route {
            Some(self.jobs_store()?)
        } else {
            None
        };
        let grant = self.jobs_grant();
        // The MCP host adapter injects the wall date once,
        // exactly as the CLI adapter does, for the job
        // handle expiry re-verification.
        let today = today_utc_yyyy_mm_dd();
        let stores = crate::media_provenance::GrantedProvenanceStores {
            fixed: &self.provenance_candidates,
            jobs: job_store
                .as_ref()
                .map(|store| (store, &grant, today.as_str())),
            candidate_store: self.candidate_store.as_deref(),
            candidate_job_base: self.jobs.as_deref(),
        };
        let summary = crate::media_provenance::inspect_granted_reference(
            &stores,
            &args.reference,
            args.expected_digest.as_deref(),
        )?;
        Ok(summary.bounded_value_fields(&args.fields))
    }

    /// Record disposable-host verification evidence for the
    /// isolated route (SAI-203): the embedding host calls this
    /// after a real verification run; discovery rechecks the
    /// record on every answer and reports `verified` only
    /// while it stays current. Recording never constructs an
    /// environment and never relaxes the grant.
    pub fn set_isolated_verification(
        &mut self,
        verification: Option<crate::discovery::IsolatedVerification>,
    ) {
        self.isolated_verification = verification;
    }

    /// Jobs inventory of this session (SAI-159/SAI-201): the
    /// endpoint state, each granted action and the job tools
    /// callable versus explicitly denied under the grant, in
    /// registry order. Published by the full discovery and
    /// the bounded film projection so a client reconciles
    /// `tools/list` with the grant before calling.
    fn jobs_block(&self) -> Value {
        let enabled = self.jobs.is_some();
        let actions = self.job_actions;
        let (mut callable, mut denied) = (Vec::new(), Vec::new());
        for tool in crate::discovery::JOB_MCP_TOOLS {
            if enabled && job_tool_granted(tool.name, actions) {
                callable.push(tool.name);
            } else {
                denied.push(tool.name);
            }
        }
        json!({
            "enabled": enabled,
            "submit": enabled && actions.submit,
            "status": enabled && actions.status,
            "cancel": enabled && actions.cancel,
            "callable_tools": callable,
            "denied_tools": denied,
        })
    }

    /// Tool names this session actually advertises: the
    /// read-only registry plus the job tools its grant
    /// allows, in `tools/list` order (SAI-201).
    fn session_tool_names(&self) -> Vec<&'static str> {
        let mut names = tool_names();
        if self.jobs.is_some() {
            names.extend(
                crate::discovery::JOB_MCP_TOOLS
                    .iter()
                    .filter(|tool| job_tool_granted(tool.name, self.job_actions))
                    .map(|tool| tool.name),
            );
        }
        names
    }

    /// Bounded film projection (SAI-201): the effective
    /// selected revision, base revision and ruling take for
    /// a following `saiakera_read_clock_range`, plus the
    /// jobs inventory -- serialized within the existing
    /// 2048-byte compact topic cap, with none of the full
    /// discovery schema sweep and no frame drawn.
    fn film_projection(
        &self,
        projection: &str,
        grant: &crate::discovery::DiscoveryGrant,
    ) -> Result<Value, DomainError> {
        if projection != "film" {
            return Err(DomainError::invalid_arguments(format!(
                "unknown discovery projection \"{projection}\"; published projections: film"
            )));
        }
        let film = self.load_film()?;
        let (effective, selected) = self.effective_film(&film)?;
        let out = json!({
            "schema": "saiakera.discovery.projection.v1",
            "projection": "film",
            "film": effective.film,
            "revision": effective.revision(),
            "base_revision": film.revision(),
            "selected_take_id": selected,
            "cache_key": crate::discovery::discovery_cache_key(grant),
            "jobs": self.jobs_block(),
        });
        let bytes = serde_json::to_string(&out).map_or(0, |text| text.len());
        if bytes > crate::discovery::TOPIC_MAX_BYTES {
            return Err(DomainError::new(
                INTERNAL_ERROR,
                format!(
                    "film projection is {bytes} bytes, over the {}-byte compact cap",
                    crate::discovery::TOPIC_MAX_BYTES
                ),
            ));
        }
        Ok(out)
    }

    /// Discovery: fixed project, revisions and schemas, with no host paths beyond the relative names it fixed itself.
    /// SAI-144: with `topic` or `describe` arguments the answer
    /// is the compact card instead; a stale
    /// `expected_cache_key` is rejected before either form.
    /// Bounded probe evidence for every process-probed
    /// capability of the registry (SAI-212): at most four
    /// cached probes per fingerprint per session — cold on
    /// the first `why`, warm (zero launches) afterwards.
    /// The Bevy qualification has no probe of this build and
    /// reads unknown until a qualified caller attests it.
    fn probe_capability_evidence(
        cache: &crate::headless_encode::CapabilityProbeCache,
    ) -> Vec<crate::headless_encode::CapabilityEvidence> {
        use crate::headless_encode::{AUDIO_ENCODER, GUIDE_ENCODER, RGB_ENCODER};
        let ffmpeg = std::path::Path::new(crate::headless_encode::FFMPEG_PROGRAM);
        let ffprobe = std::path::Path::new(crate::headless_encode::FFPROBE_PROGRAM);
        let mut evidence = Vec::new();
        for (capability, encoder, profile) in [
            (
                crate::discovery::CAPABILITY_LIBX264,
                GUIDE_ENCODER,
                "default",
            ),
            (
                crate::discovery::CAPABILITY_LIBX264RGB,
                RGB_ENCODER,
                "rgb-master",
            ),
            (crate::discovery::CAPABILITY_AAC, AUDIO_ENCODER, "default"),
        ] {
            let (item, _) = cache.encoder_evidence(capability, encoder, ffmpeg, profile);
            evidence.push(item);
        }
        let (item, _) = cache.provider_evidence(
            crate::discovery::CAPABILITY_FFPROBE,
            crate::headless_encode::FFPROBE_PROGRAM,
            ffprobe,
            "default",
        );
        evidence.push(item);
        evidence
    }

    /// The `why` door (SAI-212): one bounded capability
    /// view over probed evidence, from the one registry the
    /// CLI describe block and the TypeScript SDK read. A
    /// capability name answers in the impact direction, an
    /// operation key in the assessment direction; both
    /// carry the same operation, reasons and grant-filtered
    /// next action. The whole dependency graph is never
    /// sent: only the asked capability's affected
    /// operations, or the asked operation's edges, plus the
    /// bounded remaining list.
    fn why_view(
        &self,
        why: &str,
        profile: Option<&str>,
        grant: &crate::discovery::DiscoveryGrant,
        cache: &crate::headless_encode::CapabilityProbeCache,
    ) -> Result<Value, DomainError> {
        let is_capability = crate::discovery::capability_names().contains(&why);
        let is_operation = crate::discovery::capability_operations().contains(&why);
        if !is_capability && !is_operation {
            return Err(DomainError::new(
                "unknown_capability",
                format!(
                    "No capability or operation named '{why}'; try one of the capabilities ({}) or operations ({})",
                    crate::discovery::capability_names().join(", "),
                    crate::discovery::capability_operations().join(", ")
                ),
            ));
        }
        let now_unix_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        let evidence = Self::probe_capability_evidence(cache);
        let mut out = if is_capability {
            crate::discovery::capability_impact_value(why, grant, &evidence, now_unix_secs)
        } else {
            crate::discovery::operation_capability_value(
                why,
                profile,
                grant,
                &evidence,
                now_unix_secs,
            )
        };
        let totals = cache.totals();
        out["probe_totals"] = json!({
            "hits": totals.hits,
            "misses": totals.misses,
            "runs": totals.runs,
            "output_bytes": totals.output_bytes,
        });
        Ok(out)
    }

    /// Adopted ComfyUI config (SAI-227): the host-fixed
    /// `--comfy-endpoint` when set, else the shared env/default
    /// adoption. Job errors keep their stable codes verbatim.
    fn comfy_config(&self) -> Result<crate::media_comfy::ComfyConfig, DomainError> {
        match &self.comfy_endpoint {
            Some(endpoint) => crate::media_comfy::ComfyConfig::new(endpoint),
            None => crate::media_comfy::ComfyConfig::adopted(),
        }
        .map_err(DomainError::from)
    }

    fn discover(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: DiscoverArgs = args_of(arguments)?;
        let grant = self.discovery_grant();
        if let Some(expected) = &args.expected_cache_key
            && crate::discovery::discovery_is_stale(expected, &grant)
        {
            return Err(DomainError::new(
                crate::discovery::STALE_DISCOVERY,
                "The cached discovery result is stale: build, schema, grant or features changed; refetch discovery",
            ));
        }
        if let Some(topic) = &args.topic {
            return Ok(crate::discovery::topic_value(topic, &grant));
        }
        if let Some(name) = &args.describe {
            return crate::discovery::describe_operation(name, &grant).map_err(|error| {
                let message = match &error.hint {
                    Some(hint) => format!("{}; {hint}", error.message),
                    None => error.message.clone(),
                };
                DomainError::new(error.code, message)
            });
        }
        if let Some(why) = &args.why {
            return self.why_view(
                why,
                args.profile.as_deref(),
                &grant,
                crate::headless_encode::shared_capability_cache(),
            );
        }
        if let Some(projection) = &args.projection {
            return self.film_projection(projection, &grant);
        }
        if let Some(search) = &args.comfy_catalog_search {
            let config = self.comfy_config()?;
            let request = crate::media_comfy::ComfyCatalogSearchRequest {
                query: search.query.clone().unwrap_or_default(),
                kind: search.kind.clone(),
                limit: search.limit.unwrap_or(0),
                offset: search.offset.unwrap_or(0),
            };
            let options = comfy_catalog_options(
                search.expected_revision.clone(),
                search.required_models.clone(),
                search.required_nodes.clone(),
                search.required_node_packages.clone(),
                search.authorized.clone(),
            );
            return Ok(json!(crate::media_comfy::search_catalog(
                &config, &request, &options
            )?));
        }
        if let Some(describe) = &args.comfy_catalog_describe {
            let config = self.comfy_config()?;
            let options = comfy_catalog_options(
                describe.expected_revision.clone(),
                describe.required_models.clone(),
                describe.required_nodes.clone(),
                describe.required_node_packages.clone(),
                describe.authorized.clone(),
            );
            return Ok(json!(crate::media_comfy::describe_catalog(
                &config,
                &describe.id,
                &options
            )?));
        }
        if let Some(describe) = &args.comfy_recipe_describe {
            let config = self.comfy_config()?;
            let descriptor = mcp_recipe_by_id(describe.recipe_id.as_deref())?;
            let snapshot = crate::media_comfy::fetch_catalog_snapshot(&config)?;
            let authorized = describe.authorized.clone().unwrap_or_default();
            return Ok(json!(crate::media_recipe::describe_recipe(
                &descriptor,
                Some(&snapshot),
                describe.model.as_deref(),
                &authorized,
            )));
        }
        if let Some(plan) = &args.comfy_recipe_plan {
            let config = self.comfy_config()?;
            let descriptor = mcp_recipe_by_id(plan.recipe_id.as_deref())?;
            let snapshot = crate::media_comfy::fetch_catalog_snapshot(&config)?;
            let request = crate::media_recipe::ComfyRecipeRequest {
                prompt: plan.prompt.clone(),
                negative_prompt: plan.negative_prompt.clone().unwrap_or_default(),
                model: plan.model.clone(),
                seed: plan.seed.unwrap_or(42),
                steps: plan.steps.unwrap_or(20),
                cfg: plan.cfg.unwrap_or(7.0),
                width: plan.width.unwrap_or(512),
                height: plan.height.unwrap_or(512),
                authorized: plan.authorized.clone().unwrap_or_default(),
                runtime_lock_digest: plan.runtime_lock_digest.clone(),
            };
            return Ok(json!(crate::media_recipe::compile_recipe_plan(
                &descriptor,
                &request,
                Some(&snapshot),
                None,
            )?));
        }
        if let Some(plan) = &args.comfy_install_plan {
            // SAI-232: read-only planning only. No grant
            // exists on this surface, so nothing here can
            // ever apply or roll back an install.
            let cache_dir = crate::media_install::comfy_cache_root(
                plan.cache.as_deref().map(std::path::Path::new),
            );
            let mut request = crate::media_install::minimal_install_request(cache_dir);
            if let Some(value) = plan.download_budget {
                request.download_budget_bytes = value;
            }
            if let Some(value) = plan.disk_budget {
                request.disk_budget_bytes = value;
            }
            let mut toolchain = crate::media_install::ComfyInstallToolchain::from_path_dirs(&[]);
            if let Some(path) = &plan.comfy_cli {
                toolchain.comfy_cli = Some(std::path::PathBuf::from(path));
            }
            if let Some(path) = &plan.uv {
                toolchain.uv = Some(std::path::PathBuf::from(path));
            }
            return Ok(json!(crate::media_install::plan_comfy_install(
                &request, &toolchain,
            )?));
        }
        if let Some(status) = &args.comfy_install_status {
            let cache_dir = crate::media_install::comfy_cache_root(
                status.cache.as_deref().map(std::path::Path::new),
            );
            return Ok(json!(crate::media_install::comfy_install_status(
                &cache_dir,
            )?));
        }
        if let Some(plan) = &args.comfy_update_plan {
            // SAI-234: read-only planning only. No grant
            // exists on this surface, so nothing here can
            // ever apply, roll back or reconcile an update.
            let cache_dir = crate::media_install::comfy_cache_root(
                plan.cache.as_deref().map(std::path::Path::new),
            );
            let mut request = crate::media_install::minimal_install_request(cache_dir);
            if let Some(value) = plan.download_budget {
                request.download_budget_bytes = value;
            }
            if let Some(value) = plan.disk_budget {
                request.disk_budget_bytes = value;
            }
            let mut toolchain = crate::media_install::ComfyInstallToolchain::from_path_dirs(&[]);
            if let Some(path) = &plan.comfy_cli {
                toolchain.comfy_cli = Some(std::path::PathBuf::from(path));
            }
            if let Some(path) = &plan.uv {
                toolchain.uv = Some(std::path::PathBuf::from(path));
            }
            return Ok(json!(crate::media_update::plan_comfy_update(
                &request, &toolchain,
            )?));
        }
        if let Some(inspect) = &args.media_provenance {
            return self.media_provenance_inspect(inspect);
        }
        let mut out = json!({
            "schema": "saiakera.mcp.discover.v1",
            "server": {"name": "saiakera", "version": env!("CARGO_PKG_VERSION")},
            "protocol": {
                "supported": SUPPORTED_VERSIONS,
                "default": PROTOCOL_VERSION,
            },
            // SAI-201: the advertised inventory reconciles
            // with tools/list and the jobs grant -- granted
            // job tools included, denied ones named in the
            // jobs block below instead of silently omitted
            // or falsely advertised.
            "tools": self.session_tool_names(),
            "jobs": self.jobs_block(),
            // SAI-247: the provenance inventory, like jobs.
            "media_provenance": self.provenance_block(),
            // SAI-203: the one isolated-route projection, the
            // same object the CLI route/describe answers carry.
            "isolated_route": crate::discovery::isolated_route_projection(&grant),
            // SAI-156: the reviewed recipe registry this
            // session can run, from the same discovery data
            // topic and describe read.
            "recipes": crate::discovery::RECIPES.iter().map(|recipe| json!({
                "id": recipe.id,
                "operation": recipe.operation,
                "descriptor": recipe.descriptor,
                "summary": recipe.summary,
            })).collect::<Vec<_>>(),
            "schemas": schemas(),
            // SAI-064: the exact object `capabilities --json`
            // publishes, from the one registry source.
            "limits": crate::discovery::limits_value(),
            // SAI-144: cache the full answer under this key; a
            // later topic/describe call carrying it as
            // expected_cache_key is rejected once stale.
            "cache_key": crate::discovery::discovery_cache_key(&grant),
        });
        if self.scene.is_some() {
            let brief = self.load_scene()?;
            out["scene"] = json!({
                "name": self.scene_label,
                "shot": brief.shot,
                "revision": brief.revision(),
                "frames": brief.frames,
                "camera_end_cm": brief.camera_end_cm,
                "candidate_ends_cm": brief.candidate_ends_cm,
            });
        }
        if self.film.is_some() {
            let film = self.load_film()?;
            let (effective, selected) = self.effective_film(&film)?;
            let takes = takes::list(&film, &self.store)?;
            out["film"] = json!({
                "name": self.film_label,
                "film": film.film,
                "revision": effective.revision(),
                "base_revision": film.revision(),
                "selected_take_id": selected,
                "fps": film.fps,
                "shots": effective.shots.iter().map(|s| json!({
                    "id": s.id,
                    "start": s.start,
                    "end": s.end,
                    "camera_end_cm": s.camera_end_cm,
                })).collect::<Vec<_>>(),
            });
            out["store"] = json!({
                "name": self.store_label(),
                "selected_take_id": selected,
                "selected_revision": effective.revision(),
                "takes": takes.takes.iter().map(|t| t.take_id.as_str()).collect::<Vec<_>>(),
            });
        }
        if self.catalog.is_some() || self.composition.is_some() || self.timeline.is_some() {
            let ctx = OperationContext::with_default_budget();
            let mut cinematic = json!({});
            if self.catalog.is_some() {
                let loaded = self.load_catalog(&ctx)?;
                cinematic["catalog"] = json!({
                    "name": self.catalog_label,
                    "revision": crate::cinematic_context::catalog_revision(&loaded),
                });
            }
            if self.composition.is_some() {
                let loaded = self.load_composition(&ctx)?;
                cinematic["composition"] = json!({
                    "name": self.composition_label,
                    "revision": crate::cinematic_context::composition_revision(&loaded),
                });
            }
            if self.timeline.is_some() {
                cinematic["timeline"] = json!({"name": self.timeline_label});
            }
            out["cinematic"] = cinematic;
        }
        Ok(out)
    }

    /// CLI `diagnose` over the fixed scene: verdict, first failure and, if requested, the queried frame. The proposal travels as
    /// data (`end_cm` + `base_revision`), never as a path.
    fn diagnose(&self, arguments: &Value, ctx: &OperationContext) -> Result<Value, DomainError> {
        let brief = self.load_scene()?;
        let args: DiagnoseArgs = args_of(arguments)?;
        let patch = match args.end_cm {
            Some(end_cm) => {
                let base_revision = args.base_revision.clone().ok_or_else(|| {
                    DomainError::invalid_arguments(
                        "diagnose with end_cm requires base_revision: the host fixes the revision",
                    )
                })?;
                Some(Patch::SetCameraEnd {
                    shot: args.shot.clone().unwrap_or_else(|| brief.shot.clone()),
                    base_revision,
                    end_cm,
                })
            }
            None => {
                if args.shot.as_deref().is_some_and(|s| s != brief.shot) {
                    return Err(DomainError::new(
                        film::UNKNOWN_REFERENCE,
                        format!(
                            "El plano {} no es el de la escena fijada {}",
                            args.shot.as_deref().unwrap_or_default(),
                            brief.shot
                        ),
                    ));
                }
                None
            }
        };
        if patch.is_some() {
            // SAI-146: a proposed end is one variant opened from
            // the parent intent.
            ctx.charge_work(WorkUnits::variants(1))?;
        }
        let opts = diagnose::Options {
            scene: self.scene_label.clone(),
            patch: None,
            frame: args.frame,
            subject: None,
        };
        let report = diagnose::report_with_ctx(&brief, &opts, patch.as_ref(), ctx)?;
        value_of(&report, "el informe")
    }

    /// CLI `film` over the effectively selected assembly.
    fn film_report(&self, arguments: &Value, ctx: &OperationContext) -> Result<Value, DomainError> {
        reject_extra_args("saiakera_film_report", arguments)?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        let report = effective.report_with_ctx(ctx)?;
        value_of(&report, "el informe")
    }

    /// CLI `repair`: computed proposal, never written.
    fn repair(&self, arguments: &Value, ctx: &OperationContext) -> Result<Value, DomainError> {
        let args: RepairArgs = args_of(arguments)?;
        // SAI-146: the candidate set is the fan-out opened by this
        // call; charge it against the parent allowance before the
        // sweep starts expanding it.
        ctx.charge_work(WorkUnits::variants(args.candidate_ends_cm.len() as u64))?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        if let Some(revision) = &args.base_revision
            && *revision != effective.revision()
        {
            return Err(DomainError::stale(
                "The indicated revision is not the selected assembly's; ask saiakera_discover",
            ));
        }
        let report = effective.repair_with_ctx(&args.shot, &args.candidate_ends_cm, ctx)?;
        value_of(&report, "el informe")
    }

    /// CLI `check-film`: independent verification, writing nothing.
    fn check_film(&self, arguments: &Value, ctx: &OperationContext) -> Result<Value, DomainError> {
        let args: CheckFilmArgs = args_of(arguments)?;
        ctx.charge_work(WorkUnits::variants(args.candidate_ends_cm.len() as u64))?;
        let patch: FilmPatch = serde_json::from_value(args.patch.clone()).map_err(|e| {
            DomainError::new(
                film::INVALID_PATCH,
                format!("The patch is not a repair patch: {e}"),
            )
        })?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        let report = effective.check_film_patch_with_ctx(
            &patch,
            &args.shot,
            &args.candidate_ends_cm,
            ctx,
        )?;
        value_of(&report, "el informe")
    }

    /// CLI `takes` in read mode; the store path is replaced by its visible name, with no host path.
    fn list_takes(&self, arguments: &Value) -> Result<Value, DomainError> {
        reject_extra_args("saiakera_list_takes", arguments)?;
        let film = self.load_film()?;
        let mut value = serde_json::to_value(takes::list(&film, &self.store)?).map_err(|e| {
            DomainError::new(
                INTERNAL_ERROR,
                format!("Could not serialize the store: {e}"),
            )
        })?;
        if let Value::Object(map) = &mut value {
            map.insert("store".into(), json!(self.store_label()));
        }
        Ok(value)
    }

    /// CLI `open-take` in read mode: rebuilds and rechecks.
    fn open_take(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: OpenTakeArgs = args_of(arguments)?;
        let film = self.load_film()?;
        let open = takes::open_take(&film, &args.take_id, &self.store)?;
        value_of(&open, "el informe")
    }

    /// CLI `cinematic --context` over the host-fixed pair:
    /// the same revision-bound report, unchanged.
    fn cinematic_context(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<Value, DomainError> {
        reject_extra_args("saiakera_cinematic_context", arguments)?;
        let (catalog, composition) = self.load_cinematic_pair(ctx)?;
        let report = crate::cinematic_context::build_context(&catalog, &composition, ctx)?;
        value_of(&report, "the context report")
    }

    /// CLI `cinematic --impact` over the host-fixed pair: same
    /// target, scope syntax and traversal caps, same report.
    fn cinematic_impact(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<Value, DomainError> {
        let args: ImpactArgs = args_of(arguments)?;
        let scope = parse_impact_scope(args.scope.as_deref())?;
        let mut options = crate::cinematic_context::ImpactOptions::default();
        if let Some(max_depth) = args.max_depth {
            options.max_depth = max_depth;
        }
        if let Some(max_nodes) = args.max_nodes {
            options.max_nodes = max_nodes;
        }
        let (catalog, composition) = self.load_cinematic_pair(ctx)?;
        let report = crate::cinematic_context::impact_for_documents(
            &catalog,
            &composition,
            &args.target,
            &scope,
            &options,
            None,
            ctx,
        )?;
        value_of(&report, "the impact report")
    }

    /// CLI `cinematic --continuity` over the host-fixed
    /// timeline: the same wrapper object the CLI prints
    /// (`declared_narrative_state` evaluation, no catalog).
    fn cinematic_continuity(&self, arguments: &Value) -> Result<Value, DomainError> {
        reject_extra_args("saiakera_cinematic_continuity", arguments)?;
        let timeline = self.load_timeline()?;
        let diagnostics = narrative_continuity::evaluate(&timeline)?;
        let conflict = diagnostics.iter().any(|d| d.status == "conflict");
        Ok(json!({
            "scope": "declared_narrative_state",
            "diagnostics": diagnostics,
            "conflict": conflict,
            "visual_validation": "not_run",
        }))
    }

    /// Preview of CLI compose: the document the CLI would
    /// write, computed and returned, never written.
    fn cinematic_compose_preview(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<Value, DomainError> {
        reject_extra_args("saiakera_cinematic_compose_preview", arguments)?;
        let (catalog, composition) = self.load_cinematic_pair(ctx)?;
        let composed = cinematic_composition::compose_with_context(&catalog, &composition, ctx)?;
        Ok(composed)
    }

    /// CLI `cinematic --preview-proposal`: the candidate
    /// document for current + proposal as data, under the same
    /// freshness rules; writes and approves nothing.
    fn cinematic_preview_proposal(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<Value, DomainError> {
        let args: PreviewProposalArgs = args_of(arguments)?;
        let proposal: Proposal = serde_json::from_value(args.proposal.clone()).map_err(|e| {
            DomainError::new(
                creative_proposal::INVALID_PROPOSAL,
                format!("The proposal does not meet the Proposal contract: {e}"),
            )
        })?;
        Ok(creative_proposal::candidate(
            &args.current,
            &proposal,
            None,
            ctx,
        )?)
    }

    /// Authorized frame: in scene, the CLI's `still` (with proposal validated as in `still`, even if it does not pass); in film, the
    /// selected assembly's frame, requiring its current revision.
    fn read_frame(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<ToolOutcome, DomainError> {
        let args: ReadFrameArgs = args_of(arguments)?;
        let surface = match args.surface.as_deref() {
            Some(value @ ("scene" | "film")) => value.to_string(),
            Some(other) => {
                return Err(DomainError::invalid_arguments(format!(
                    "surface debe ser scene o film, no {other}"
                )));
            }
            None if self.film.is_some() => "film".to_string(),
            None => "scene".to_string(),
        };
        if surface == "scene" {
            self.read_scene_frame(&args, ctx)
        } else {
            self.read_film_frame(&args, ctx)
        }
    }

    fn read_scene_frame(
        &self,
        args: &ReadFrameArgs,
        ctx: &OperationContext,
    ) -> Result<ToolOutcome, DomainError> {
        let brief = self.load_scene()?;
        let frame = u16::try_from(args.frame).map_err(|_| {
            DomainError::new(
                diagnose::FRAME_OUT_OF_RANGE,
                format!("Frame {} is outside the shot", args.frame),
            )
        })?;
        if frame >= brief.frames {
            return Err(DomainError::new(
                diagnose::FRAME_OUT_OF_RANGE,
                format!(
                    "Frame {frame} is outside the shot of {} frames",
                    brief.frames
                ),
            ));
        }
        let revision = brief.revision();
        let end_cm = match (args.end_cm, &args.base_revision) {
            (Some(end_cm), Some(given)) => {
                if *given != revision {
                    return Err(DomainError::stale(
                        "The indicated revision is not the fixed scene's",
                    ));
                }
                if !brief.candidate_ends_cm.contains(&end_cm) {
                    return Err(DomainError::new(
                        diagnose::END_NOT_ALLOWED,
                        "The camera end is not authorized for this shot",
                    ));
                }
                end_cm
            }
            (Some(_), None) => {
                return Err(DomainError::invalid_arguments(
                    "read_frame with end_cm requires base_revision: the host fixes the revision",
                ));
            }
            (None, Some(given)) => {
                if *given != revision {
                    return Err(DomainError::stale(
                        "The indicated revision is not the fixed scene's",
                    ));
                }
                brief.camera_end_cm
            }
            (None, None) => brief.camera_end_cm,
        };
        // SAI-146: charge the image's sample and pixels before
        // rendering it, so an exhausted parent allowance rejects
        // the expansion instead of paying for it.
        ctx.charge_work(WorkUnits {
            samples: 1,
            pixels: (W * H) as u64,
            ..WorkUnits::default()
        })?;
        let jpeg = render::jpeg(&brief.view(frame, end_cm)).map_err(|e| {
            DomainError::new(
                INTERNAL_ERROR,
                format!("No se pudo renderizar el fotograma: {e}"),
            )
        })?;
        ctx.charge_work(WorkUnits::result_bytes(jpeg.len() as u64))?;
        Ok(image_outcome(
            jpeg,
            json!({
                "schema": "saiakera.mcp.frame.v1",
                "surface": "scene",
                "shot": brief.shot,
                "frame": frame,
                "end_cm": end_cm,
                "revision": revision,
            }),
        ))
    }

    fn read_film_frame(
        &self,
        args: &ReadFrameArgs,
        ctx: &OperationContext,
    ) -> Result<ToolOutcome, DomainError> {
        if args.end_cm.is_some() {
            return Err(DomainError::invalid_arguments(
                "end_cm solo aplica a surface scene; en film manda el montaje seleccionado",
            ));
        }
        let given = args.base_revision.as_ref().ok_or_else(|| {
            DomainError::invalid_arguments(
                "film read_frame requires base_revision: only the inspected revision's frame is delivered",
            )
        })?;
        let film = self.load_film()?;
        let (effective, selected) = self.effective_film(&film)?;
        let revision = effective.revision();
        if *given != revision {
            return Err(DomainError::stale(
                "The indicated revision is not the selected assembly's; ask saiakera_discover",
            ));
        }
        let placement = effective.locate(args.frame)?;
        ctx.charge_work(WorkUnits {
            samples: 1,
            pixels: (W * H) as u64,
            ..WorkUnits::default()
        })?;
        let jpeg = render::jpeg(&film_view(&effective, &placement)).map_err(|e| {
            DomainError::new(
                INTERNAL_ERROR,
                format!("No se pudo renderizar el fotograma: {e}"),
            )
        })?;
        ctx.charge_work(WorkUnits::result_bytes(jpeg.len() as u64))?;
        Ok(image_outcome(
            jpeg,
            json!({
                "schema": "saiakera.mcp.frame.v1",
                "surface": "film",
                "film": effective.film,
                "frame": args.frame,
                "shot": placement.shot.id,
                "local_frame": placement.local_frame,
                "world_frame": placement.world_frame,
                "camera_end_cm": placement.shot.camera_end_cm,
                "revision": revision,
                "selected_take_id": selected,
            }),
        ))
    }

    /// Film clock range (SAI-143): one bounded `[start, end)`
    /// reading of the effectively selected assembly — ordered
    /// montage, shot, local and world indices plus the declared
    /// pauses intersecting the range — resolving the selected
    /// take exactly once and drawing nothing. Mirrors the CLI
    /// `clock-range` envelope: same rows, same pauses, under the
    /// effective selected revision (which differs from the base
    /// film's whenever a take rules in the store).
    fn read_clock_range(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<Value, DomainError> {
        let args: ReadClockRangeArgs = args_of(arguments)?;
        let given = args.base_revision.as_ref().ok_or_else(|| {
            DomainError::invalid_arguments(
                "film clock range requires base_revision: only the inspected revision's clock is read",
            )
        })?;
        let film = self.load_film()?;
        let (effective, selected) = self.effective_film(&film)?;
        let revision = effective.revision();
        if *given != revision {
            return Err(DomainError::stale(
                "The indicated revision is not the selected assembly's; ask saiakera_discover",
            ));
        }
        let range = film::FrameInterval {
            start: args.start,
            end: args.end,
        };
        let clock = effective.clock_range_with_ctx(range, ctx)?;
        let mut out = json!({
            "schema": "saiakera.film.clock-range.v1",
            "film": effective.film,
            "revision": revision,
            "selected_take_id": selected,
        });
        if let Value::Object(map) = &mut out
            && let Value::Object(clock_map) = value_of(&clock, "the clock range")?
        {
            map.extend(clock_map);
        }
        Ok(out)
    }

    /// Reviewed recipe invocation (SAI-156): one typed door
    /// over the shared [`crate::discovery::RECIPES`]
    /// registry. Malformed top-level arguments stay protocol
    /// errors; every domain outcome — unknown recipe,
    /// program text, stale or foreign references, typed
    /// refusals, oversized results — is a tool result with
    /// `isError`, its stable code and a safe next action.
    fn run_recipe(
        &self,
        arguments: &Value,
        ctx: &OperationContext,
    ) -> Result<ToolOutcome, DomainError> {
        let request_bytes = serde_json::to_string(arguments).map_or(0, |text| text.len());
        let args: RunRecipeArgs = args_of(arguments)?;
        let Some(recipe) = crate::discovery::lookup_recipe(&args.recipe_id) else {
            return Ok(recipe_error(
                &args.recipe_id,
                crate::discovery::UNKNOWN_RECIPE,
                format!("No published recipe named '{}'", args.recipe_id),
                format!(
                    "name one of the published recipes ({}) by its typed id",
                    crate::discovery::recipe_ids().join(", ")
                ),
                request_bytes,
            ));
        };
        if let Some(key) = program_text_key(&args.arguments) {
            return Ok(recipe_error(
                recipe.id,
                crate::discovery::PROGRAM_TEXT_NOT_ALLOWED,
                format!(
                    "program text is not accepted (field `{key}`): recipes run from a typed id and typed arguments, never supplied code"
                ),
                RECIPE_NEXT_ACTION,
                request_bytes,
            ));
        }
        Ok(match recipe.id {
            "orrery-compare" => self.recipe_compare(recipe.id, &args.arguments, ctx, request_bytes),
            "orrery-review" => self.recipe_review(recipe.id, &args.arguments, ctx, request_bytes),
            "orrery-inspect" => self.recipe_inspect(recipe.id, &args.arguments, request_bytes),
            "evade-and-fall" => self.recipe_evade_fall(recipe.id, &args.arguments, request_bytes),
            "station-concept-sheet" => {
                self.recipe_concept_sheet(recipe.id, &args.arguments, ctx, request_bytes)
            }
            "pose-2d-character" => {
                self.recipe_pose_character(recipe.id, &args.arguments, request_bytes)
            }
            "hold-drawings" => self.recipe_hold_drawings(recipe.id, &args.arguments, request_bytes),
            "parallax-landscape" => {
                self.recipe_parallax_landscape(recipe.id, &args.arguments, request_bytes)
            }
            "k8s-service-lesson" => {
                self.recipe_k8s_lesson(recipe.id, &args.arguments, request_bytes)
            }
            "toon-ink" => self.recipe_toon_ink(recipe.id, &args.arguments, request_bytes),
            "orrery-animatic" => {
                self.recipe_animatic(recipe.id, &args.arguments, ctx, request_bytes)
            }
            "orrery-comic-pages" => {
                self.recipe_comic_pages(recipe.id, &args.arguments, ctx, request_bytes)
            }
            "finish-visibility" => {
                self.recipe_finish_visibility(recipe.id, &args.arguments, request_bytes)
            }
            _ => recipe_error(
                recipe.id,
                crate::discovery::UNKNOWN_RECIPE,
                format!("No published recipe named '{}'", recipe.id),
                RECIPE_NEXT_ACTION,
                request_bytes,
            ),
        })
    }

    /// `orrery-compare` (SAI-156 AC2/AC6): the intent-aware
    /// comparison over the installed plan, with the SDK
    /// plan defaults (plan goals, published yaw axis, limit
    /// 2, zero images) read for omitted fields — the same
    /// profile `findBestTakes` delegates to. The full
    /// report is retained in this session for detail
    /// fetches; the compact projection travels.
    fn recipe_compare(
        &self,
        recipe_id: &str,
        arguments: &Value,
        ctx: &OperationContext,
        request_bytes: usize,
    ) -> ToolOutcome {
        use crate::compare::{CompareRequest, Goal, evaluate_compare, orrery_yaw_axis};
        let args: CompareRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        let plan = match recipe_plan(recipe_id, args.intent, args.orrery_plan, request_bytes) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        let goal_words = args.goals.unwrap_or_else(|| plan.goals.clone());
        let mut goals = Vec::with_capacity(goal_words.len());
        for word in &goal_words {
            match Goal::parse(word) {
                Ok(goal) => goals.push(goal),
                Err(error) => {
                    return recipe_error(
                        recipe_id,
                        error.code,
                        error.message,
                        RECIPE_NEXT_ACTION,
                        request_bytes,
                    );
                }
            }
        }
        let axis = args.yaw_axis.unwrap_or_else(orrery_yaw_axis);
        let mut request = match CompareRequest::from_axis(
            plan.document.clone(),
            plan.subject.clone(),
            plan.seed,
            goals,
            &axis,
            args.limit.unwrap_or(2),
            args.images.unwrap_or(0),
        ) {
            Ok(request) => request,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        request.expected_revision = args.expected_revision;
        let report = match evaluate_compare(&request, ctx) {
            Ok(report) => report,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        let compact = compact_compare(&report);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_COMPARE_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact comparison is {compact_bytes} bytes over the {}-byte cap; nothing was retained for detail fetches",
                    crate::discovery::RECIPE_COMPARE_COMPACT_MAX_BYTES
                ),
                "narrow the yaw axis or goals and retry; full facts stay behind detail references",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1,
            "samples": report.totals.view_checks,
            "preparations": report.totals.preparations,
            "worlds_resolved": report.totals.world_instants_resolved,
            "projections": report.totals.view_checks,
            "encodings": 0,
            "encoded_bytes": 0,
            "bytes_attached": 0,
            "images_encoded": 0,
        });
        self.retained.borrow_mut().compare = Some(report);
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `orrery-review` (SAI-156 AC3): the decisive-review
    /// preview over the installed plan in the retained
    /// session, with the SDK preview defaults (limit 8,
    /// images 0, look neutral) for omitted fields. Encoded
    /// stills stay in the session; payloads never attach.
    fn recipe_review(
        &self,
        recipe_id: &str,
        arguments: &Value,
        ctx: &OperationContext,
        request_bytes: usize,
    ) -> ToolOutcome {
        let args: ReviewRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        let plan = match recipe_plan(recipe_id, args.intent, args.orrery_plan, request_bytes) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        let request = crate::review::ReviewRequest {
            document: plan.document.clone(),
            subject: plan.subject.clone(),
            seed: plan.seed,
            frames: args.frames,
            limit: args.limit.unwrap_or(crate::review::MAX_REVIEW_LIMIT),
            images: args.images.unwrap_or(0),
            look: args.look.unwrap_or_else(|| "neutral".to_string()),
            cursor: args.cursor,
            expected_revision: args.expected_revision,
        };
        let outcome = {
            let mut retained = self.retained.borrow_mut();
            retained.review_session.preview(&request, ctx)
        };
        let report = match outcome {
            Ok(report) => report,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    error
                        .next_action
                        .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                    request_bytes,
                );
            }
        };
        let compact = compact_review(&report);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_REVIEW_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact preview is {compact_bytes} bytes over the {}-byte cap; nothing was retained for detail fetches",
                    crate::discovery::RECIPE_REVIEW_COMPACT_MAX_BYTES
                ),
                "lower the limit or name fewer frames and retry; still facts stay behind still references",
                request_bytes,
            );
        }
        let counters = report.counters;
        let internal = json!({
            "calls": 1,
            "samples": counters.projections,
            "preparations": counters.preparations,
            "worlds_resolved": counters.worlds_resolved,
            "clock_rows": counters.clock_rows,
            "projections": counters.projections,
            "encodings": counters.encodings,
            "encoded_bytes": counters.encoded_bytes,
            "bytes_attached": counters.bytes_attached,
            "images_encoded": counters.encodings,
        });
        self.retained.borrow_mut().review = Some(report);
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `orrery-animatic` (SAI-182): builds the board over
    /// the installed orrery plan and publishes the validated
    /// animatic range manifest, compact and bounded. It
    /// encodes nothing and writes nothing — no movie travels
    /// over MCP; encoding is the local `animatic` CLI/SDK
    /// surface, and this absence is stated in the result
    /// (`movie: not_encoded_local_only`), never counted as
    /// live transport integration. Range refusals keep their
    /// stable animatic codes as domain results.
    fn recipe_animatic(
        &self,
        recipe_id: &str,
        arguments: &Value,
        ctx: &OperationContext,
        request_bytes: usize,
    ) -> ToolOutcome {
        let args: AnimaticRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes)
        {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        let plan = match recipe_plan(recipe_id, args.intent, args.orrery_plan, request_bytes) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        let gap_policy = match args.gap_policy.as_deref() {
            Some(word) => match crate::animatic::GapPolicy::from_word(word) {
                Ok(policy) => policy,
                Err(error) => {
                    return recipe_error(
                        recipe_id,
                        error.code,
                        error.message,
                        error
                            .next_action
                            .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                        request_bytes,
                    );
                }
            },
            None => crate::animatic::GapPolicy::Refuse,
        };
        let request = crate::storyboard::StoryboardRequest {
            document: plan.document.clone(),
            subject: plan.subject.clone(),
            seed: plan.seed,
            limit: args.limit.unwrap_or(crate::storyboard::MAX_BOARD_PANELS),
            look: "neutral".to_string(),
            cursor: None,
            dialogue: std::collections::BTreeMap::new(),
            expected_revision: args.expected_revision,
        };
        let source_rate = plan.document.film.rate();
        let manifest = {
            let mut board = crate::storyboard::StoryboardSession::new();
            let built = board.build_manifest(&request, ctx);
            match built {
                Ok(_) => {
                    let mut session = crate::animatic::AnimaticSession::new();
                    let plan_animatic = crate::animatic::AnimaticPlan {
                        gap_policy,
                        output_rate: args.output_rate,
                        edges: Vec::new(),
                        undo_last: false,
                    };
                    match crate::animatic::prepare_animatic(
                        &mut session,
                        &board,
                        &plan_animatic,
                        source_rate,
                    ) {
                        Ok(manifest) => (
                            manifest.clone(),
                            board.view().map(|view| view.rasterizations).unwrap_or(0),
                        ),
                        Err(error) => {
                            return recipe_error(
                                recipe_id,
                                error.code,
                                error.message,
                                error
                                    .next_action
                                    .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                                request_bytes,
                            );
                        }
                    }
                }
                Err(error) => {
                    return recipe_error(
                        recipe_id,
                        error.code,
                        error.message,
                        error
                            .next_action
                            .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                        request_bytes,
                    );
                }
            }
        };
        let (manifest, rasterizations) = manifest;
        let compact = json!({
            "schema": manifest.schema,
            "artifact_kind": manifest.artifact_kind,
            "certifies_continuous_action": manifest.certifies_continuous_action,
            "source_revision": manifest.source_revision,
            "board_revision": manifest.board_revision,
            "animatic_revision": manifest.animatic_revision,
            "manifest_digest": manifest.manifest_digest,
            "total_source_frames": manifest.total_source_frames,
            "source_rate": {"numerator": manifest.source_rate.numerator, "denominator": manifest.source_rate.denominator},
            "output_rate": {"numerator": manifest.output_rate.numerator, "denominator": manifest.output_rate.denominator},
            "output_frames": manifest.output_frames,
            "duration_seconds": manifest.duration.seconds,
            "gap_policy": manifest.gap_policy.name(),
            "fills": manifest.fills,
            "ranges": manifest.ranges.iter().map(|range| json!({
                "panel": range.panel_index,
                "event_id": range.event_id,
                "shot": range.shot,
                "source": [range.source_start, range.source_end],
                "source_montage": range.source_montage,
                "world": range.world,
                "still_ref": range.still_ref,
            })).collect::<Vec<_>>(),
            "output_ranges": manifest.output_ranges,
            "distinct_source_stills": manifest.distinct_source_stills,
            "held_source_frames": manifest.held_source_frames,
            "movie": "not_encoded_local_only",
            "approves_take": manifest.approves_take,
        });
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_REVIEW_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact animatic manifest is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_REVIEW_COMPACT_MAX_BYTES
                ),
                "lower the limit and retry; the full manifest stays on the local animatic surface",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1,
            "samples": 0,
            "preparations": 1,
            "worlds_resolved": 0,
            "projections": 0,
            "encodings": 0,
            "encoded_bytes": 0,
            "bytes_attached": 0,
            "images_encoded": 0,
            "scene_renders": 0,
            "rasterizations": rasterizations,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `orrery-comic-pages` (SAI-188): builds the board
    /// over the installed orrery plan and publishes the
    /// bounded two-page layout, compact. It encodes
    /// nothing and writes nothing — no exported page
    /// travels over MCP; export is the local `comic`
    /// CLI/SDK surface, and this absence is stated in the
    /// result (`export: not_attached_local_only`), never
    /// counted as live transport integration. Comic
    /// refusals keep their stable codes as domain results
    /// and name page/panel by opaque reference.
    fn recipe_comic_pages(
        &self,
        recipe_id: &str,
        arguments: &Value,
        ctx: &OperationContext,
        request_bytes: usize,
    ) -> ToolOutcome {
        let args: ComicRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        let plan = match recipe_plan(recipe_id, args.intent, args.orrery_plan, request_bytes) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        let request = crate::storyboard::StoryboardRequest {
            document: plan.document.clone(),
            subject: plan.subject.clone(),
            seed: plan.seed,
            limit: args.limit.unwrap_or(crate::storyboard::MAX_BOARD_PANELS),
            look: "neutral".to_string(),
            cursor: None,
            dialogue: std::collections::BTreeMap::new(),
            expected_revision: args.expected_revision.clone(),
        };
        let mut board = crate::storyboard::StoryboardSession::new();
        if let Err(error) = board.build_manifest(&request, ctx) {
            return recipe_error(
                recipe_id,
                error.code,
                error.message,
                error
                    .next_action
                    .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                request_bytes,
            );
        }
        let view = match board.view() {
            Ok(view) => view,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        let comic_request = crate::comic::ComicRequest {
            expected_source_revision: args.expected_revision,
            speakers: args.speakers,
            dialogue: args.dialogue,
            external_refs: std::collections::BTreeMap::new(),
            ink: args.ink,
            halftone: args.halftone,
        };
        let layout = match crate::comic::layout_comic_pages(&view, &comic_request) {
            Ok(layout) => layout,
            Err(error) => {
                let mut message = error.message.clone();
                if let (Some(page), Some(panel)) = (&error.page_ref, &error.panel_ref) {
                    message = format!("{message} (page {page}, panel {panel})");
                }
                return recipe_error(
                    recipe_id,
                    error.code,
                    message,
                    error
                        .next_action
                        .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                    request_bytes,
                );
            }
        };
        let compact = json!({
            "schema": layout.schema,
            "source_revision": layout.source_revision,
            "comic_revision": layout.comic_revision,
            "edit_count": layout.edit_count,
            "approves_take": layout.approves_take,
            "certifies_source_shot": layout.certifies_source_shot,
            "ink_applied": layout.ink_applied,
            "halftone_applied": layout.halftone_applied,
            "measurer": layout.measurer,
            "reading_order": layout.reading_order,
            "pages": layout.pages.iter().map(|page| json!({
                "page": page.page,
                "page_ref": page.page_ref,
                "preset": page.preset,
                "trim_pt": [page.trim_w_pt, page.trim_h_pt],
                "bleed_pt": page.bleed_pt,
                "safe_rect": page.safe_rect,
                "gutters": page.gutters,
                "panels": page.panels.iter().map(|panel| json!({
                    "reading_order": panel.reading_order,
                    "panel": panel.panel_index,
                    "event_id": panel.event_id,
                    "shot": panel.shot,
                    "subject": panel.subject,
                    "montage": panel.montage,
                    "panel_ref": panel.panel_ref,
                    "dest": panel.dest,
                    "crop_scale": [panel.crop.scale_x, panel.crop.scale_y],
                    "crop_translate": [panel.crop.translate_x, panel.crop.translate_y],
                })).collect::<Vec<_>>(),
                "balloons": page.balloons.iter().map(|balloon| json!({
                    "panel": balloon.panel_index,
                    "event_id": balloon.event_id,
                    "speaker": balloon.speaker,
                    "status": balloon.status,
                    "rect": balloon.rect,
                    "glyph_bounds": balloon.glyph_bounds,
                    "tail": balloon.tail,
                    "alternatives": balloon.alternatives.iter().map(|alt| json!({
                        "collides_face": alt.collides_face,
                        "exceeds_safe_area": alt.exceeds_safe_area,
                        "exceeds_trim": alt.exceeds_trim,
                        "collides_balloon": alt.collides_balloon,
                        "accepted": alt.accepted,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "transcript": layout.transcript.iter().map(|entry| json!({
                "reading_order": entry.reading_order,
                "event_id": entry.event_id,
                "speaker": entry.speaker,
                "text": entry.text,
            })).collect::<Vec<_>>(),
            "counters": layout.counters,
            "export": "not_attached_local_only",
        });
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_REVIEW_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact comic layout is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_REVIEW_COMPACT_MAX_BYTES
                ),
                "lower the limit and retry; the full layout stays on the local comic surface",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1,
            "samples": 0,
            "preparations": 1,
            "worlds_resolved": view.panels.len(),
            "projections": 0,
            "encodings": 0,
            "encoded_bytes": 0,
            "bytes_attached": 0,
            "images_encoded": 0,
            "scene_renders": 0,
            "pose_renders": layout.counters.pose_renders,
            "still_renders": layout.counters.still_renders,
            "rasterizations": view.rasterizations,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `orrery-inspect` (SAI-156 AC3/AC5): resolves one
    /// opaque retained reference to its retained facts as
    /// a pure read. Compare detail handles and review
    /// still references dispatch by their minted prefixes;
    /// stale revisions and foreign handles keep the SDK
    /// codes, a session with no retained result of that
    /// kind denies before anything is resolved, and no
    /// path redraws, re-encodes or advances a job.
    fn recipe_inspect(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        let args: InspectRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        let reference = args.reference.as_str();
        let internal = json!({
            "calls": 0, "samples": 0, "preparations": 0, "worlds_resolved": 0,
            "projections": 0, "encodings": 0, "encoded_bytes": 0,
            "bytes_attached": 0, "images_encoded": 0, "redrawn": false,
        });
        let detail: Result<Value, (String, String, String)> = if reference
            .starts_with(crate::compare::DETAIL_PREFIX)
        {
            let retained = self.retained.borrow();
            match &retained.compare {
                None => Err((
                    crate::discovery::NO_RETAINED_RESULT.to_string(),
                    "no comparison is retained in this session".to_string(),
                    "run orrery-compare first, then inspect one of its pick references".to_string(),
                )),
                Some(report) => report.detail(reference).map_err(|error| {
                    (
                        error.code.to_string(),
                        error.message.clone(),
                        "re-run the recipe against the current revision and inspect its references"
                            .to_string(),
                    )
                }),
            }
            .map(|fact| serde_json::to_value(fact).unwrap_or(Value::Null))
        } else if reference.starts_with(crate::review::STILL_PREFIX) {
            let retained = self.retained.borrow();
            match &retained.review {
                None => Err((
                    crate::discovery::NO_RETAINED_RESULT.to_string(),
                    "no review preview is retained in this session".to_string(),
                    "run orrery-review first, then inspect one of its still references".to_string(),
                )),
                Some(report) => report.inspect(reference).map_err(|error| {
                    (
                        error.code.to_string(),
                        error.message.clone(),
                        error
                            .next_action
                            .clone()
                            .unwrap_or_else(|| RECIPE_NEXT_ACTION.to_string()),
                    )
                }),
            }
            .map(|detail| serde_json::to_value(&detail).unwrap_or(Value::Null))
        } else {
            Err((
                crate::discovery::FOREIGN_REFERENCE.to_string(),
                format!("reference `{reference}` was not minted by a recipe in this session"),
                "inspect a ref returned by orrery-compare picks or orrery-review stills"
                    .to_string(),
            ))
        };
        match detail {
            Ok(detail) => {
                let detail_bytes = serde_json::to_string(&detail).map_or(usize::MAX, |s| s.len());
                if detail_bytes > crate::discovery::RECIPE_DETAIL_MAX_BYTES {
                    return recipe_error(
                        recipe_id,
                        crate::discovery::RESULT_TOO_LARGE,
                        format!(
                            "the retained detail is {detail_bytes} bytes over the {}-byte cap",
                            crate::discovery::RECIPE_DETAIL_MAX_BYTES
                        ),
                        "inspect the compact summary instead; no detail was redrawn",
                        request_bytes,
                    );
                }
                recipe_envelope(recipe_id, Some(detail), None, internal, request_bytes)
            }
            Err((code, message, next_action)) => recipe_envelope(
                recipe_id,
                None,
                Some((code, message, next_action)),
                internal,
                request_bytes,
            ),
        }
    }

    /// `evade-and-fall` (SAI-191): the typed brief (or the
    /// explicit expanded parameters) over the installed
    /// SAI-169 descriptor, resolved with the SDK defaults
    /// and validated by the Rust descriptor validator, so
    /// MCP and the TypeScript mirror refuse the same terms
    /// with the same stable codes. Pure planning: no bake,
    /// no physics, no drawing and no encoding run, and the
    /// compact facts travel under the published cap with
    /// every internal counter at zero.
    fn recipe_evade_fall(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        use crate::motion::evade_fall::{
            EvadeFallIntent, direct_evade_fall, evade_fall_descriptor,
        };
        let args: EvadeRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        if let Some(expected) = &args.expected_revision
            && expected != crate::discovery::BUILD_REVISION
        {
            return recipe_error(
                recipe_id,
                STALE_REVISION,
                "the expected revision is not the current describe revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let descriptor = evade_fall_descriptor();
        let defaults = EvadeFallIntent::brief();
        let has_explicit = args.has_explicit();
        let intent = match (args.intent, has_explicit) {
            (Some(intent), false) => EvadeFallIntent {
                scene: intent.scene,
                actor: intent.actor.unwrap_or_else(|| defaults.actor.clone()),
                action: intent.action.unwrap_or_else(|| defaults.action.clone()),
                camera: intent.camera.unwrap_or_else(|| defaults.camera.clone()),
                look: intent.look.unwrap_or_else(|| defaults.look.clone()),
                duration_seconds: intent.duration.unwrap_or(defaults.duration_seconds),
                constraints: intent
                    .constraints
                    .unwrap_or_else(|| defaults.constraints.clone()),
                actor_height_m: intent.actor_height_m.unwrap_or(defaults.actor_height_m),
                outfit: intent.outfit.unwrap_or_else(|| defaults.outfit.clone()),
                impact_world_frame: intent
                    .impact_world_frame
                    .unwrap_or(defaults.impact_world_frame),
                rooftop_size_m: intent.rooftop_size_m.unwrap_or(defaults.rooftop_size_m),
                skyline: intent.skyline.unwrap_or(defaults.skyline),
                antennas: intent.antennas.unwrap_or(defaults.antennas),
                railings: intent.railings.unwrap_or(defaults.railings),
            },
            (None, true) => EvadeFallIntent {
                actor_height_m: args.actor_height_m.unwrap_or(defaults.actor_height_m),
                outfit: args.outfit.unwrap_or_else(|| defaults.outfit.clone()),
                impact_world_frame: args
                    .impact_world_frame
                    .unwrap_or(defaults.impact_world_frame),
                rooftop_size_m: args.rooftop_size_m.unwrap_or(defaults.rooftop_size_m),
                skyline: args.skyline.unwrap_or(defaults.skyline),
                antennas: args.antennas.unwrap_or(defaults.antennas),
                railings: args.railings.unwrap_or(defaults.railings),
                constraints: args
                    .constraints
                    .unwrap_or_else(|| defaults.constraints.clone()),
                ..defaults.clone()
            },
            (Some(_), true) => {
                return recipe_error(
                    recipe_id,
                    INVALID_ARGUMENTS,
                    "a recipe names one form (intent or explicit typed parameters), not both",
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
            (None, false) => {
                return recipe_error(
                    recipe_id,
                    INVALID_ARGUMENTS,
                    "a recipe names no form; send intent (brief form) or explicit typed parameters",
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        let plan = match direct_evade_fall(intent, crate::discovery::BUILD_REVISION) {
            Ok(plan) => plan,
            Err(error) => {
                let message = match &error.path {
                    Some(path) => format!("{} ({path})", error.message),
                    None => error.message.clone(),
                };
                return recipe_error(
                    recipe_id,
                    error.code,
                    message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        assert_eq!(plan.descriptor, descriptor);
        let compact = compact_evade(&plan);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_EVADE_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact evade-and-fall plan is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_EVADE_COMPACT_MAX_BYTES
                ),
                "narrow the intent and retry; descriptor facts stay behind saiakera_discover describe",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1, "samples": 0, "preparations": 0, "worlds_resolved": 0,
            "projections": 0, "encodings": 0, "encoded_bytes": 0,
            "bytes_attached": 0, "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `station-concept-sheet` (SAI-181): the installed
    /// three-by-two axes at one seed, evaluated as one
    /// shared-budget batch with zero encoded images.
    /// Domain refusals (invalid limit/thumbnails/framing,
    /// stale source, excessive product) return typed
    /// recipe errors; a `no_match` sheet (no candidate fits
    /// the envelope) is a successful envelope naming the
    /// failed rule, never an invented winner. Selection,
    /// reopen and undo stay in the Rust session.
    fn recipe_concept_sheet(
        &self,
        recipe_id: &str,
        arguments: &Value,
        ctx: &crate::operation::OperationContext,
        request_bytes: usize,
    ) -> ToolOutcome {
        use crate::concept_sheet::{
            ConceptRequest, FramingRule, evaluate_concept_sheet, source_revision, station_catalog,
        };
        let args: ConceptRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let catalog = station_catalog();
        let current = match source_revision(&catalog) {
            Ok(revision) => revision,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        if let Some(expected) = &args.expected_revision
            && expected != &current
        {
            return recipe_error(
                recipe_id,
                crate::concept_sheet::STALE_SOURCE,
                "the expected revision is not the current station source revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let mut request = ConceptRequest::installed(args.seed.unwrap_or(0));
        if let Some(limit) = args.limit {
            request.display_limit = limit;
        }
        if let Some(thumbnails) = args.thumbnails {
            request.thumbnails = thumbnails;
        }
        if let Some(max_size_m) = args.frame_max_size_m {
            request.framing = FramingRule {
                id: crate::concept_sheet::FRAMING_RULE_ID.to_string(),
                max_size_m,
            };
        }
        request.expected_source_revision = Some(current);
        let mut cache = crate::procedural::resolve::ResolutionCache::new();
        let report = match evaluate_concept_sheet(
            &catalog,
            &request,
            &crate::geometry::Budget::default(),
            ctx,
            &mut cache,
        ) {
            Ok(report) => report,
            Err(error) => {
                let message = match &error.path {
                    Some(path) => format!("{} ({path})", error.message),
                    None => error.message.clone(),
                };
                return recipe_error(
                    recipe_id,
                    error.code,
                    message,
                    error.next_action.as_deref().unwrap_or(RECIPE_NEXT_ACTION),
                    request_bytes,
                );
            }
        };
        let compact = compact_concept(&report);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_CONCEPT_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact concept sheet is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_CONCEPT_COMPACT_MAX_BYTES
                ),
                "narrow the display limit and retry; full facts stay behind bounded references",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1, "samples": 0, "preparations": 0, "worlds_resolved": 0,
            "projections": 0,
            "variants": report.counters.charged_variants,
            "cache_hits": report.counters.cache_hits,
            "generations": report.counters.generations,
            "visits": report.counters.visits,
            "thumbnails_rendered": report.counters.thumbnails_rendered,
            "encodings": 0, "encoded_bytes": 0,
            "bytes_attached": 0, "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `pose-2d-character` (SAI-183): one whole-character
    /// pose of the installed biped — a beat at its key
    /// frame (or an explicit frame), an optional
    /// expression selected for the whole face, and an
    /// optional shot scale. There is no per-joint
    /// argument: unknown keys refuse as
    /// `invalid_arguments`. Domain refusals return the
    /// first per-part failure code with its bounded
    /// repair and name the failed parts; the full
    /// per-part list and its one corrected-still request
    /// stay in the Rust [`crate::character2d::PoseFailure`].
    /// Zero images are encoded either way.
    fn recipe_pose_character(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        use crate::character2d::{
            INSTALLED_CANVAS, INSTALLED_POSITION, evaluate_character, installed_recipe,
            source_revision,
        };
        let args: CharacterRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes)
        {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let current = source_revision();
        if let Some(expected) = &args.expected_revision
            && expected != &current
        {
            return recipe_error(
                recipe_id,
                STALE_REVISION,
                "the expected revision is not the current character2d descriptor revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let recipe = installed_recipe(
            args.scale.unwrap_or(1.0),
            INSTALLED_POSITION,
            INSTALLED_CANVAS,
        );
        let frame = match args.frame {
            Some(frame) => frame,
            None => {
                let beat_name = args.beat.as_deref().unwrap_or("neutral");
                match recipe.beats.iter().find(|b| b.name == beat_name) {
                    Some(beat) => beat.frame,
                    None => {
                        return recipe_error(
                            recipe_id,
                            crate::character2d::UNKNOWN_BEAT,
                            format!("beat '{beat_name}' is not declared"),
                            format!(
                                "name a declared beat ({})",
                                recipe
                                    .beats
                                    .iter()
                                    .map(|b| b.name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            request_bytes,
                        );
                    }
                }
            }
        };
        let report = match evaluate_character(&recipe, frame, args.expression_id.as_deref()) {
            Ok(report) => report,
            Err(failure) => {
                let first = failure.failures.first();
                let code = first
                    .map(|f| f.code)
                    .unwrap_or(crate::character2d::INVALID_CHARACTER_RECIPE);
                let named = failure
                    .failures
                    .iter()
                    .take(4)
                    .map(|f| match &f.part_id {
                        Some(part) => format!("{}@{part}", f.code),
                        None => f.code.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let still = failure
                    .corrected_still_requests
                    .first()
                    .map(|r| r.reference.as_str())
                    .unwrap_or_default();
                return recipe_error(
                    recipe_id,
                    code,
                    format!(
                        "{named}; exactly one corrected still is requested by reference ({still}); no image is encoded"
                    ),
                    first
                        .and_then(|f| f.next_action.as_deref())
                        .unwrap_or(RECIPE_NEXT_ACTION),
                    request_bytes,
                );
            }
        };
        let compact = compact_character(&report);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_CHARACTER2D_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact character pose is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_CHARACTER2D_COMPACT_MAX_BYTES
                ),
                "the part table is bounded by the recipe; report the overflow instead of truncating pivots",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1, "samples": report.counters.samples_read, "preparations": 0,
            "worlds_resolved": 0, "projections": report.counters.parts as u64,
            "variants": 0, "cache_hits": 0, "generations": 0, "visits": 0,
            "thumbnails_rendered": 0, "encodings": 0, "encoded_bytes": 0,
            "bytes_attached": 0, "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `hold-drawings` (SAI-184): one output frame of
    /// the installed twos-and-threes schedule — the
    /// exposed drawing and slice, its declared exposure
    /// window, the independent camera and background
    /// positions, the speed accent and the pivot squash
    /// in force — with the run-length schedule and the
    /// work counters. There is no per-frame host or
    /// launch argument: unknown keys refuse as
    /// `invalid_arguments`. The installed recipe passes
    /// the AC3 preflight by construction; a domain
    /// refusal still returns its stable code. Zero
    /// images are encoded and nothing remote is opened.
    fn recipe_hold_drawings(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        use crate::drawing_holds::{installed_recipe, plan, source_revision};
        let args: DrawingHoldsRecipeArgs =
            match parse_recipe_args(recipe_id, arguments, request_bytes) {
                Ok(args) => args,
                Err(outcome) => return outcome,
            };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image and launches no host per frame; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let current = source_revision();
        if let Some(expected) = &args.expected_revision
            && expected != &current
        {
            return recipe_error(
                recipe_id,
                STALE_REVISION,
                "the expected revision is not the current drawing-holds descriptor revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let planned = match plan(&installed_recipe()) {
            Ok(planned) => planned,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    error.next_action.as_deref().unwrap_or(RECIPE_NEXT_ACTION),
                    request_bytes,
                );
            }
        };
        let frame = args.frame.unwrap_or(0);
        let sample = match planned.sample(frame) {
            Ok(sample) => sample,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    error.next_action.as_deref().unwrap_or(RECIPE_NEXT_ACTION),
                    request_bytes,
                );
            }
        };
        let compact = compact_drawing_holds(&planned, &sample);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_DRAWING_HOLDS_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact drawing-holds sample is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_DRAWING_HOLDS_COMPACT_MAX_BYTES
                ),
                "the schedule is bounded by the recipe; report the overflow instead of truncating entries",
                request_bytes,
            );
        }
        let estimate = planned.estimate();
        let internal = json!({
            "calls": 1, "samples": 1, "preparations": 0,
            "worlds_resolved": 0, "projections": 0,
            "variants": 0, "cache_hits": 0, "generations": 0, "visits": 0,
            "thumbnails_rendered": 0, "encodings": 0, "encoded_bytes": 0,
            "bytes_attached": 0, "images_encoded": 0,
            "host_launches": estimate.host_launches,
            "remote_resources_opened": estimate.remote_resources_opened,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `parallax-landscape` (SAI-185): one frame
    /// at one pan over the installed seeded
    /// landscape — exact per-layer shifts, strip
    /// coverage, the anchored subject, fixed
    /// labels and the flat-plate cone — with an
    /// optional vegetation-scoped reseed that
    /// regenerates only that layer. There is no
    /// per-element argument: unknown keys refuse
    /// as `invalid_arguments`. Domain refusals
    /// (pan outside limits, view outside the
    /// cone) return their stable code with the
    /// nearest bound as the next action. Zero
    /// images are encoded.
    fn recipe_parallax_landscape(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        use crate::parallax::{
            EvaluationRequest, INSTALLED_CANVAS, PlateView, installed_recipe, plan, source_revision,
        };
        use crate::vector::CanvasSize;
        let args: ParallaxRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes)
        {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let current = source_revision();
        if let Some(expected) = &args.expected_revision
            && expected != &current
        {
            return recipe_error(
                recipe_id,
                STALE_REVISION,
                "the expected revision is not the current parallax descriptor revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let base_plan = match plan(&installed_recipe()) {
            Ok(planned) => planned,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    error.next_action.as_deref().unwrap_or(RECIPE_NEXT_ACTION),
                    request_bytes,
                );
            }
        };
        let (planned, reuse) = match args.vegetation_seed {
            Some(seed) => match base_plan.reseed_layer(crate::parallax::VEGETATION_LAYER, seed) {
                Ok((reseeded, report)) => (reseeded, Some(report)),
                Err(error) => {
                    return recipe_error(
                        recipe_id,
                        error.code,
                        error.message,
                        error.next_action.as_deref().unwrap_or(RECIPE_NEXT_ACTION),
                        request_bytes,
                    );
                }
            },
            None => (base_plan, None),
        };
        let request = EvaluationRequest {
            frame: args.frame.unwrap_or(0),
            pan_px: [args.pan_x_px.unwrap_or(0.0), args.pan_y_px.unwrap_or(0.0)],
            viewport: CanvasSize {
                width_px: args.viewport_width_px.unwrap_or(INSTALLED_CANVAS.width_px),
                height_px: args
                    .viewport_height_px
                    .unwrap_or(INSTALLED_CANVAS.height_px),
            },
            plate_view: PlateView {
                yaw_deg: args.plate_yaw_deg.unwrap_or(0.0),
                pitch_deg: args.plate_pitch_deg.unwrap_or(0.0),
            },
        };
        let report = match planned.evaluate(&request) {
            Ok(report) => report,
            Err(error) => {
                return recipe_error(
                    recipe_id,
                    error.code,
                    error.message,
                    error.next_action.as_deref().unwrap_or(RECIPE_NEXT_ACTION),
                    request_bytes,
                );
            }
        };
        let compact = compact_parallax(&planned, &report, reuse.as_ref());
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_PARALLAX_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact parallax evaluation is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_PARALLAX_COMPACT_MAX_BYTES
                ),
                "layer rows are bounded by the recipe; report the overflow instead of truncating shifts",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1, "samples": report.counters.samples_read, "preparations": 0,
            "worlds_resolved": 0, "projections": report.counters.layers as u64,
            "variants": 0, "cache_hits": 0,
            "generations": planned.generation_count(),
            "visits": 0, "thumbnails_rendered": 0, "encodings": 0,
            "encoded_bytes": 0, "bytes_attached": 0, "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `finish-visibility` (SAI-192): the published
    /// finish-visibility evaluation over the installed
    /// native opaque rail fixture, through the same
    /// [`crate::finish_publication`] request the CLI
    /// `finish` command and the SDK consume — so verdicts,
    /// counts, evidence keys and rejection codes are the
    /// Rust API's own on every transport. The transport
    /// adds only its image guard, read in the published
    /// input shape (`integer`, must be 0; SAI-220): integer
    /// 0 is stripped and proceeds, any nonzero integer
    /// refuses as `images_not_supported` before measuring
    /// whatever its sign, and a non-integer `images`
    /// refuses as `invalid_arguments` naming the field —
    /// never the misleading unknown-field fallthrough the
    /// old unsigned-only peel produced for `-1` or `1.5`.
    /// An over-cap compact report refuses as
    /// `result_too_large` instead of truncating keys.
    /// Zero images are encoded.
    fn recipe_finish_visibility(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        let mut wire = arguments.clone();
        if let Value::Object(map) = &mut wire
            && map.contains_key("images")
        {
            let images = map.get("images").expect("presence checked above");
            if !images.is_i64() && !images.is_u64() {
                return recipe_error(
                    recipe_id,
                    INVALID_ARGUMENTS,
                    "this recipe encodes no image; images must be the integer 0",
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
            let is_zero = images.as_u64() == Some(0) || images.as_i64() == Some(0);
            map.remove("images");
            if !is_zero {
                return recipe_error(
                    recipe_id,
                    "images_not_supported",
                    "this recipe encodes no image; images must be 0",
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        }
        let args: crate::finish_publication::FinishVisibilityRequest =
            match parse_recipe_args(recipe_id, &wire, request_bytes) {
                Ok(args) => args,
                Err(outcome) => return outcome,
            };
        let outcome = match crate::finish_publication::run(&args) {
            Ok(outcome) => outcome,
            Err(error) => {
                let message = match &error.path {
                    Some(path) => format!("{} ({path})", error.message),
                    None => error.message.clone(),
                };
                return recipe_error(
                    recipe_id,
                    error.code,
                    message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        let compact = crate::finish_publication::report_value(&outcome);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_FINISH_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact finish-visibility report is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_FINISH_COMPACT_MAX_BYTES
                ),
                "narrow the placement series and retry; evidence keys are never truncated",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1,
            "samples": outcome.comparison.measured_samples * 2,
            "preparations": 0, "worlds_resolved": 0, "projections": 0,
            "encodings": 0, "encoded_bytes": 0, "bytes_attached": 0,
            "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }
    /// `k8s-service-lesson` (SAI-189): one typed brief
    /// planned through the declared measurer — the 60 s /
    /// 24 fps beat table, cue endpoints on the montage clock,
    /// safe-area verdicts and arrow endpoints, with zero
    /// encoded images. The video encode, preview
    /// rasterization and cue-manifest export are the local
    /// CLI/library surface only; this read-only transport
    /// never integrates them and never counts them.
    fn recipe_k8s_lesson(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        let args: LessonRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let current = crate::lesson::source_revision();
        if let Some(expected) = &args.expected_revision
            && expected != &current
        {
            return recipe_error(
                recipe_id,
                STALE_REVISION,
                "the expected revision is not the current k8s-service-lesson descriptor revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let plan = match crate::lesson::direct_lesson_declared(args.brief) {
            Ok(plan) => plan,
            Err(error) => {
                let message = match &error.field {
                    Some(field) => format!("{} ({field})", error.message),
                    None => error.message.clone(),
                };
                return recipe_error(
                    recipe_id,
                    error.code,
                    message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        let report = crate::lesson::lesson_report(&plan);
        let compact = compact_lesson(&report);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_LESSON_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact k8s-service-lesson plan is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_LESSON_COMPACT_MAX_BYTES
                ),
                "narrow the brief labels and retry; the full report stays on the local lesson plan surface",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1, "samples": report.counters.frames_sampled, "preparations": 0,
            "worlds_resolved": 0, "projections": 0, "variants": 0, "cache_hits": 0,
            "generations": 0, "visits": 0, "thumbnails_rendered": 0, "encodings": 0,
            "encoded_bytes": 0, "bytes_attached": 0, "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }

    /// `toon-ink` (SAI-193): the installed cartoon-ink
    /// evaluation over the canonical gradient fixture at
    /// the reference size, through the same
    /// [`crate::toon::evaluate_toon_recipe`] the library
    /// publishes — so the style delta, capability
    /// requirements and settings fingerprint are the
    /// Rust API's own. No image byte and no user shader
    /// text travels: settings are bounded typed data, a
    /// nonzero `images` refuses as `images_not_supported`
    /// before measuring, and unavailable capability names
    /// (halftone, shader) refuse with the toon core's
    /// typed code. Measuring a real frame and any device
    /// run stay on the library/adapter surface; this
    /// read-only transport never claims them.
    fn recipe_toon_ink(
        &self,
        recipe_id: &str,
        arguments: &Value,
        request_bytes: usize,
    ) -> ToolOutcome {
        let args: ToonRecipeArgs = match parse_recipe_args(recipe_id, arguments, request_bytes) {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if args.images.is_some_and(|images| images != 0) {
            return recipe_error(
                recipe_id,
                "images_not_supported",
                "this recipe encodes no image; images must be 0",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        if let Some(expected) = &args.expected_revision
            && expected != crate::discovery::BUILD_REVISION
        {
            return recipe_error(
                recipe_id,
                STALE_REVISION,
                "the expected revision is not the current describe revision; ask saiakera_discover",
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let settings = args
            .settings
            .unwrap_or_else(crate::toon::cartoon_ink_settings);
        if let Err(error) = crate::toon::named_toon_settings(&settings.look_id) {
            let message = match &error.path {
                Some(path) => format!("{} ({path})", error.message),
                None => error.message.clone(),
            };
            return recipe_error(
                recipe_id,
                error.code,
                message,
                RECIPE_NEXT_ACTION,
                request_bytes,
            );
        }
        let capabilities: Vec<&str> = args.capabilities.iter().map(String::as_str).collect();
        let fixture = crate::toon::gradient_fixture(
            crate::toon::REFERENCE_WIDTH,
            crate::toon::REFERENCE_HEIGHT,
        );
        let (result, frame) = match crate::toon::evaluate_toon_recipe(
            &fixture,
            &settings,
            &capabilities,
            Vec::new(),
            0,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                let message = match &error.path {
                    Some(path) => format!("{} ({path})", error.message),
                    None => error.message.clone(),
                };
                return recipe_error(
                    recipe_id,
                    error.code,
                    message,
                    RECIPE_NEXT_ACTION,
                    request_bytes,
                );
            }
        };
        let still = crate::toon::ToonStillReference {
            label: "gradient-fixture".to_string(),
            pose_digest: None,
            frame_digest: frame.frame_digest(),
            representation: crate::toon::RECIPE_ID.to_string(),
        };
        let compact = compact_toon(&result, &still);
        let compact_bytes = serde_json::to_string(&compact).map_or(usize::MAX, |s| s.len());
        if compact_bytes > crate::discovery::RECIPE_TOON_COMPACT_MAX_BYTES {
            return recipe_error(
                recipe_id,
                crate::discovery::RESULT_TOO_LARGE,
                format!(
                    "the compact cartoon-ink evaluation is {compact_bytes} bytes over the {}-byte cap",
                    crate::discovery::RECIPE_TOON_COMPACT_MAX_BYTES
                ),
                "settings are bounded by the toon core; report the overflow instead of truncating the delta",
                request_bytes,
            );
        }
        let internal = json!({
            "calls": 1, "samples": 1, "preparations": 0,
            "worlds_resolved": 0, "projections": 0, "variants": 0, "cache_hits": 0,
            "generations": 0, "visits": 0, "thumbnails_rendered": 0, "encodings": 0,
            "encoded_bytes": 0, "bytes_attached": 0, "images_encoded": 0,
        });
        recipe_envelope(recipe_id, Some(compact), None, internal, request_bytes)
    }
}

/// Stable error code: internal serialization or rendering failure.
const INTERNAL_ERROR: &str = "internal_error";

/// Tool names the surface recognizes and forbids on purpose: persistent acceptance, selection, publication, sending, spending or shell.
const FORBIDDEN_TOOLS: [&str; 18] = [
    "accept",
    "saiakera_accept",
    "select",
    "saiakera_select",
    "publish",
    "saiakera_publish",
    "send",
    "saiakera_send",
    "spend",
    "saiakera_spend",
    "buy",
    "saiakera_buy",
    "purchase",
    "shell",
    "saiakera_shell",
    "exec",
    "run_command",
    "saiakera_run_command",
];

/// Does the name ask for an operation excluded by bounded permissions? The exact list rules; the verbal-stem cut closes reasonable variants
/// (`saiakera_accept_take`, `run_shell`, ...) without touching our own tools, none of which contains those verbs.
fn is_forbidden_tool(name: &str) -> bool {
    if FORBIDDEN_TOOLS.contains(&name) {
        return true;
    }
    const VERBS: [&str; 8] = [
        "accept", "select", "publish", "send", "spend", "shell", "exec", "spawn",
    ];
    VERBS.iter().any(|verb| name.contains(verb))
}

/// Names of served tools, in `tools/list` order. Derived from the
/// shared discovery registry (SAI-052), the single source the CLI
/// `capabilities` report also derives from.
pub fn tool_names() -> Vec<&'static str> {
    crate::discovery::mcp_tool_names()
}

/// Whether the host grant allows one job tool (SAI-201): the
/// single mapping every inventory surface (tools/list, the
/// discovery `tools` and `jobs` blocks) filters through, so
/// an advertised job tool is always a callable one.
fn job_tool_granted(name: &str, actions: JobActions) -> bool {
    match name {
        "saiakera_job_submit" => actions.submit,
        "saiakera_job_status" => actions.status,
        "saiakera_job_cancel" => actions.cancel,
        _ => false,
    }
}

fn tool_def(name: &str, description: &str, read_only: bool, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {"readOnlyHint": read_only, "destructiveHint": false},
    })
}

/// The list the client sees when negotiating: read-only, proposal, verification and the authorized frame; nothing that writes or sends.
/// Names and descriptions are derived from the shared discovery
/// registry (SAI-052); only the input schemas live here, keyed by
/// tool name, so `tools/list`, `tool_names` and the CLI
/// `capabilities` report cannot drift apart. SAI-159: the opt-in
/// job tools append only when the host enabled the jobs
/// endpoint; SAI-201 narrows them further to the actions the
/// host grant allows (`jobs` carries them), so a status-only
/// server advertises status alone. The read-only server
/// therefore advertises exactly the registry's read-only tools.
fn tools_list(jobs: Option<JobActions>) -> Value {
    let object = |properties: Value, required: &[&str]| {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    };
    let u16_array = json!({"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 65535}, "maxItems": 24});
    let tools: Vec<Value> = crate::discovery::MCP_TOOLS
        .iter()
        .map(|tool| {
            let schema = match tool.name {
                "saiakera_discover" => object(
                    json!({
                        "topic": {"type": "string"},
                        "describe": {"type": "string"},
                        "projection": {"type": "string"},
                        "expected_cache_key": {"type": "string"},
                        "why": {"type": "string"},
                        "profile": {"type": "string"},
                        // SAI-227: bounded Comfy catalog door over
                        // the host-fixed adopted endpoint (never a
                        // client-supplied endpoint); schemas mirror
                        // the dispatch structs field for field.
                        "comfy_catalog_search": {
                            "type": "object",
                            "properties": {
                                "query": {"type": "string"},
                                "kind": {"type": "string", "enum": ["node", "model"]},
                                "limit": {"type": "integer", "minimum": 0},
                                "offset": {"type": "integer", "minimum": 0},
                                "expected_revision": {"type": "string"},
                                "required_models": {"type": "array", "items": {"type": "string"}},
                                "required_nodes": {"type": "array", "items": {"type": "string"}},
                                "required_node_packages": {"type": "array", "items": {"type": "string"}},
                                "authorized": {"type": "array", "items": {"type": "string"}},
                            },
                            "additionalProperties": false,
                        },
                        "comfy_catalog_describe": {
                            "type": "object",
                            "properties": {
                                "id": {"type": "string"},
                                "expected_revision": {"type": "string"},
                                "required_models": {"type": "array", "items": {"type": "string"}},
                                "required_nodes": {"type": "array", "items": {"type": "string"}},
                                "required_node_packages": {"type": "array", "items": {"type": "string"}},
                                "authorized": {"type": "array", "items": {"type": "string"}},
                            },
                            "required": ["id"],
                            "additionalProperties": false,
                        },
                        // SAI-231: versioned media-recipe door
                        // over the host-fixed adopted endpoint
                        // (never a client-supplied endpoint or
                        // path); schemas mirror the dispatch
                        // structs field for field. Execution
                        // stays on the CLI/SDK job transports.
                        "comfy_recipe_describe": {
                            "type": "object",
                            "properties": {
                                "recipe_id": {"type": "string"},
                                "model": {"type": "string"},
                                "authorized": {"type": "array", "items": {"type": "string"}},
                            },
                            "additionalProperties": false,
                        },
                        "comfy_recipe_plan": {
                            "type": "object",
                            "properties": {
                                "recipe_id": {"type": "string"},
                                "prompt": {"type": "string"},
                                "negative_prompt": {"type": "string"},
                                "model": {"type": "string"},
                                "seed": {"type": "integer", "minimum": 0, "maximum": 4294967295_u64},
                                "steps": {"type": "integer", "minimum": 0, "maximum": 4294967295_u64},
                                "cfg": {"type": "number"},
                                "width": {"type": "integer", "minimum": 0, "maximum": 65535},
                                "height": {"type": "integer", "minimum": 0, "maximum": 65535},
                                "authorized": {"type": "array", "items": {"type": "string"}},
                                "runtime_lock_digest": {"type": "string"},
                            },
                            "required": ["prompt", "model"],
                            "additionalProperties": false,
                        },
                        // SAI-232: read-only install doors.
                        // Applying a plan or rolling back is
                        // maintenance and stays CLI-only;
                        // schemas mirror the dispatch structs
                        // field for field.
                        "comfy_install_plan": {
                            "type": "object",
                            "properties": {
                                "cache": {"type": "string"},
                                "comfy_cli": {"type": "string"},
                                "uv": {"type": "string"},
                                "download_budget": {"type": "integer", "minimum": 0},
                                "disk_budget": {"type": "integer", "minimum": 0},
                            },
                            "additionalProperties": false,
                        },
                        "comfy_install_status": {
                            "type": "object",
                            "properties": {
                                "cache": {"type": "string"},
                            },
                            "additionalProperties": false,
                        },
                        "comfy_update_plan": {
                            "type": "object",
                            "properties": {
                                "cache": {"type": "string"},
                                "comfy_cli": {"type": "string"},
                                "uv": {"type": "string"},
                                "download_budget": {"type": "integer", "minimum": 0},
                                "disk_budget": {"type": "integer", "minimum": 0},
                            },
                            "additionalProperties": false,
                        },
                        // SAI-247: bounded provenance summary
                        // of the host-fixed artifact (--provenance
                        // at startup), referenced by digest only;
                        // never a client-supplied path. SAI-264:
                        // the schema derives from the canonical
                        // declaration in discovery.
                        "media_provenance": crate::discovery::media_provenance_input_schema(),
                    }),
                    &[],
                ),
                "saiakera_film_report"
                | "saiakera_list_takes"
                | "saiakera_cinematic_context"
                | "saiakera_cinematic_continuity"
                | "saiakera_cinematic_compose_preview" => object(json!({}), &[]),
                "saiakera_diagnose" => object(
                    json!({
                        "shot": {"type": "string"},
                        "end_cm": {"type": "integer", "minimum": 0, "maximum": 900},
                        "base_revision": {"type": "string"},
                        "frame": {"type": "integer", "minimum": 0, "maximum": 65535},
                    }),
                    &[],
                ),
                "saiakera_repair" => object(
                    json!({
                        "shot": {"type": "string"},
                        "candidate_ends_cm": u16_array,
                        "base_revision": {"type": "string"},
                    }),
                    &["shot", "candidate_ends_cm"],
                ),
                "saiakera_check_film" => object(
                    json!({
                        "patch": {"type": "object"},
                        "shot": {"type": "string"},
                        "candidate_ends_cm": u16_array,
                    }),
                    &["patch", "shot", "candidate_ends_cm"],
                ),
                "saiakera_cinematic_impact" => object(
                    json!({
                        "target": {"type": "string"},
                        "scope": {"type": "string"},
                        "max_depth": {"type": "integer", "minimum": 0},
                        "max_nodes": {"type": "integer", "minimum": 0},
                    }),
                    &["target"],
                ),
                "saiakera_cinematic_preview_proposal" => object(
                    json!({
                        "current": {},
                        "proposal": {"type": "object"},
                    }),
                    &["current", "proposal"],
                ),
                "saiakera_open_take" => {
                    object(json!({"take_id": {"type": "string"}}), &["take_id"])
                }
                "saiakera_read_frame" => object(
                    json!({
                        "surface": {"type": "string", "enum": ["scene", "film"]},
                        "frame": {"type": "integer", "minimum": 0},
                        "end_cm": {"type": "integer", "minimum": 0, "maximum": 900},
                        "base_revision": {"type": "string"},
                    }),
                    &["frame"],
                ),
                "saiakera_read_clock_range" => object(
                    json!({
                        "start": {"type": "integer", "minimum": 0},
                        "end": {"type": "integer", "minimum": 0},
                        "base_revision": {"type": "string"},
                    }),
                    &["start", "end", "base_revision"],
                ),
                // SAI-156: the one recipe door. The id enum
                // derives from the registry data, so adding
                // a recipe updates this schema with no new
                // tool and no hand-kept list.
                "saiakera_run_recipe" => json!({
                    "type": "object",
                    "properties": {
                        "recipe_id": {"type": "string", "enum": crate::discovery::recipe_ids()},
                        "arguments": {"type": "object"},
                    },
                    "required": ["recipe_id", "arguments"],
                    "additionalProperties": false,
                }),
                _ => object(json!({}), &[]),
            };
            if tool.name == "saiakera_run_recipe" {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "inputSchema": schema,
                    "outputSchema": {
                        "type": "object",
                        "required": ["schema", "recipe_id", "ok", "exchange", "internal"],
                        "properties": {
                            "schema": {"type": "string"},
                            "recipe_id": {"type": "string"},
                            "ok": {"type": "boolean"},
                            "result": {"type": "object"},
                            "error": {"type": "object"},
                            "exchange": {"type": "object"},
                            "internal": {"type": "object"},
                        },
                        "additionalProperties": true,
                    },
                    "annotations": {"readOnlyHint": tool.read_only, "destructiveHint": false},
                })
            } else {
                tool_def(tool.name, tool.description, tool.read_only, schema)
            }
        })
        .collect();
    let mut tools = tools;
    if let Some(actions) = jobs {
        for tool in crate::discovery::JOB_MCP_TOOLS
            .iter()
            .filter(|tool| job_tool_granted(tool.name, actions))
        {
            let schema = match tool.name {
                "saiakera_job_submit" => object(
                    json!({
                        "idempotency_key": {"type": "string"},
                        "base_revision": {"type": "string"},
                        "backend": {"type": "string", "enum": ["fake-render-v1", "cpu-render-v1"]},
                        "frame": {"type": "integer", "minimum": 0, "maximum": 65535},
                        "count": {"type": "integer", "minimum": 1, "maximum": 65535},
                        "fps": {"type": "integer", "minimum": 1, "maximum": 65535},
                        "end_cm": {"type": "integer", "minimum": 0, "maximum": 65535},
                        "seed": {"type": "integer", "minimum": 0, "maximum": 65535},
                        "input_digest": {"type": "string"},
                        "quota_amount": {"type": "integer", "minimum": 1},
                        "quota_unit": {"type": "string"},
                        "expires_on": {"type": "string"},
                        "date": {"type": "string"},
                    }),
                    &[
                        "idempotency_key",
                        "base_revision",
                        "backend",
                        "frame",
                        "count",
                        "fps",
                        "end_cm",
                        "quota_amount",
                        "quota_unit",
                        "expires_on",
                        "date",
                    ],
                ),
                "saiakera_job_status" => object(json!({"job_id": {"type": "string"}}), &["job_id"]),
                _ => object(
                    json!({
                        "job_id": {"type": "string"},
                        "reason": {"type": "string"},
                        "date": {"type": "string"},
                    }),
                    &["job_id", "reason", "date"],
                ),
            };
            tools.push(tool_def(
                tool.name,
                tool.description,
                tool.read_only,
                schema,
            ));
        }
    }
    json!(tools)
}

/// Dispatches `tools/call`: our tools, explicit rejection of forbidden ones and structured error for any other name.
fn call_tool(
    config: &Config,
    name: &str,
    arguments: &Value,
    ctx: &OperationContext,
) -> Result<ToolOutcome, DomainError> {
    // SAI-146: every dispatched call charges one `calls` unit
    // against the shared parent allowance (a no-op cap under the
    // legacy per-call budget). Cancellation and the deadline are
    // consulted here, before any tool runs.
    ctx.charge_work(WorkUnits::call())?;
    let outcome = match name {
        "saiakera_discover" => ToolOutcome::text(config.discover(arguments)?),
        "saiakera_diagnose" => ToolOutcome::text(config.diagnose(arguments, ctx)?),
        "saiakera_film_report" => ToolOutcome::text(config.film_report(arguments, ctx)?),
        "saiakera_repair" => ToolOutcome::text(config.repair(arguments, ctx)?),
        "saiakera_check_film" => ToolOutcome::text(config.check_film(arguments, ctx)?),
        "saiakera_list_takes" => ToolOutcome::text(config.list_takes(arguments)?),
        "saiakera_open_take" => ToolOutcome::text(config.open_take(arguments)?),
        "saiakera_read_frame" => config.read_frame(arguments, ctx)?,
        "saiakera_read_clock_range" => ToolOutcome::text(config.read_clock_range(arguments, ctx)?),
        "saiakera_cinematic_context" => {
            ToolOutcome::text(config.cinematic_context(arguments, ctx)?)
        }
        "saiakera_cinematic_impact" => ToolOutcome::text(config.cinematic_impact(arguments, ctx)?),
        "saiakera_cinematic_continuity" => {
            ToolOutcome::text(config.cinematic_continuity(arguments)?)
        }
        "saiakera_cinematic_compose_preview" => {
            ToolOutcome::text(config.cinematic_compose_preview(arguments, ctx)?)
        }
        "saiakera_cinematic_preview_proposal" => {
            ToolOutcome::text(config.cinematic_preview_proposal(arguments, ctx)?)
        }
        // SAI-156: the reviewed recipe door. Domain outcomes
        // travel as envelope results; only a malformed call
        // shape stays a JSON-RPC protocol error.
        "saiakera_run_recipe" => config.run_recipe(arguments, ctx)?,
        // SAI-159: job tools dispatch only to the host-enabled
        // endpoint's store; `jobs_store` refuses on the
        // read-only server before anything is touched.
        "saiakera_job_submit" => ToolOutcome::text(config.job_submit(arguments, ctx)?),
        "saiakera_job_status" => ToolOutcome::text(config.job_status(arguments)?),
        "saiakera_job_cancel" => ToolOutcome::text(config.job_cancel(arguments)?),
        other if is_forbidden_tool(other) => {
            return Err(DomainError::operation_not_allowed(format!(
                "Operation {other} is outside the local MCP surface: with no persistent acceptance, publication, sending, spending nor commands (decision-004)"
            )));
        }
        other => {
            return Err(DomainError::new(
                UNKNOWN_TOOL,
                format!("No hay ninguna herramienta {other} en la superficie MCP local"),
            ));
        }
    };
    Ok(outcome)
}

/// Converts a tool result to MCP's `CallToolResult`: JSON text plus the same object as structured content, or the JPEG image with its
/// provenance when the tool reads a frame.
fn tool_result(outcome: ToolOutcome) -> Result<Value, DomainError> {
    let content = match &outcome.image {
        Some((mime, data)) => {
            json!([{"type": "image", "data": data, "mimeType": mime}])
        }
        None => {
            // SAI-156: recipe results carry their bounded
            // text fallback derived from the same structured
            // content; every other tool keeps the legacy
            // full serialization unchanged.
            let text = match &outcome.text_override {
                Some(text) => text.clone(),
                None => serde_json::to_string(&outcome.structured).map_err(|e| {
                    DomainError::new(
                        INTERNAL_ERROR,
                        format!("No se pudo serializar el resultado: {e}"),
                    )
                })?,
            };
            json!([{"type": "text", "text": text}])
        }
    };
    Ok(json!({
        "content": content,
        "structuredContent": outcome.structured,
        "isError": outcome.is_error,
    }))
}

fn error_response(id: Value, error: DomainError) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": error.to_rpc_error()})
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Canonical key of a JSON-RPC identifier for the cancelled set.
fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

/// Extracts the cancelled key from a line if it is a cancellation notification (`$/cancelRequest` of JSON-RPC or `notifications/cancelled`
/// of MCP); any other line returns `None`.
fn cancel_key(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    let method = value.get("method").and_then(Value::as_str)?;
    if !matches!(method, "$/cancelRequest" | "notifications/cancelled") {
        return None;
    }
    let params = value.get("params")?;
    let request_id = params.get("requestId").or_else(|| params.get("id"))?;
    Some(id_key(request_id))
}

/// One stdio line as read by [`serve`]: a complete message within
/// the cap, or a message already discarded whole for exceeding it
/// (SAI-048). Discarding happens at read time, so an oversized
/// message is never queued for dispatch.
enum PendingLine {
    Line(String),
    TooLarge,
}

/// Reads one `\n`-terminated line bounded to `cap` bytes (excluding
/// the newline): `None` at clean EOF, [`PendingLine::TooLarge`]
/// when the line exceeded the cap — the rest of the line is
/// consumed and discarded, so framing recovers at the next line —
/// else the line (a final line without newline at EOF included).
/// Held memory stays within `cap` plus one reader buffer.
fn read_line_bounded<R: Read>(
    reader: &mut BufReader<R>,
    cap: usize,
) -> io::Result<Option<PendingLine>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut too_large = false;
    loop {
        let (consumed, at_eof, line_done) = {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                (0, true, false)
            } else if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                if !too_large {
                    if buf.len() + pos > cap {
                        too_large = true;
                        buf.clear();
                    } else {
                        buf.extend_from_slice(&available[..pos]);
                    }
                }
                (pos + 1, false, true)
            } else {
                if !too_large {
                    if buf.len() + available.len() > cap {
                        too_large = true;
                        buf.clear();
                    } else {
                        buf.extend_from_slice(available);
                    }
                }
                (available.len(), false, false)
            }
        };
        if consumed > 0 {
            reader.consume(consumed);
        }
        let utf8 = |bytes: Vec<u8>| {
            String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        };
        if at_eof {
            if too_large {
                return Ok(Some(PendingLine::TooLarge));
            }
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(PendingLine::Line(utf8(buf)?)));
        }
        if line_done {
            if too_large {
                return Ok(Some(PendingLine::TooLarge));
            }
            return Ok(Some(PendingLine::Line(utf8(buf)?)));
        }
    }
}

/// Drains without blocking the complete lines already in the stdin buffer: cancellations register immediately (also valid for requests still
/// queued) and the rest passes to the queue in order. This makes cancellation cooperative between messages: a request cancelled before
/// dispatch is neither computed nor answered. Cancellation mid-computation does not interrupt a synchronous tool in this
/// loop (declared limit; SAI-221 routes obsolete *job* computations
/// through the grant-checked jobs cancellation instead, whose
/// worker polls its ledger checkpoint while rendering); the
/// service stays usable afterwards. Since SAI-048 the drained
/// lines obey the same message cap: an oversized buffered line is
/// queued as [`PendingLine::TooLarge`], never for dispatch.
fn drain_buffered<R: Read>(
    reader: &mut BufReader<R>,
    pending: &mut VecDeque<PendingLine>,
    cancelled: &mut HashSet<String>,
) {
    loop {
        let Some(pos) = reader.buffer().iter().position(|&b| b == b'\n') else {
            return;
        };
        let line_bytes: Vec<u8> = reader.buffer()[..pos].to_vec();
        reader.consume(pos + 1);
        if line_bytes.len() > MAX_MESSAGE_BYTES {
            pending.push_back(PendingLine::TooLarge);
            continue;
        }
        match String::from_utf8(line_bytes) {
            Ok(line) => {
                if let Some(key) = cancel_key(&line) {
                    cancelled.insert(key);
                } else {
                    pending.push_back(PendingLine::Line(line));
                }
            }
            Err(_) => return,
        }
    }
}

/// Maximum length of a client-supplied operation identity.
const MAX_OPERATION_IDENTITY_LEN: usize = 128;

/// Operation context of one `tools/call` (SAI-146). Without an
/// `operation_id` in `params`, the legacy fresh per-call budget.
/// With one, the shared parent budget registered for that identity
/// (created under the default parent allowance on first use) and
/// a fresh per-attempt token: earlier calls under the identity
/// have already spent from the same allowance, deadline included.
fn parent_context(config: &Config, params: &Value) -> Result<OperationContext, DomainError> {
    match params.get("operation_id") {
        None => Ok(OperationContext::with_default_budget()),
        Some(Value::String(identity))
            if !identity.is_empty()
                && identity.len() <= MAX_OPERATION_IDENTITY_LEN
                && !identity
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()) =>
        {
            let budget = config
                .parents
                .budget_for(identity, ResourceAllowance::parent_default())?;
            Ok(OperationContext::with_shared_budget(
                CancellationToken::new(),
                budget,
            ))
        }
        Some(_) => Err(DomainError::invalid_arguments(
            "operation_id must be a non-empty string of at most 128 characters without whitespace",
        )),
    }
}

/// Processes an already read JSON-RPC message. Returns the response to write to stdout, or `None` for notifications, cancellations and requests
/// cancelled before dispatch (which get no response nor trigger any computation).
fn process_line(config: &Config, line: &str, cancelled: &mut HashSet<String>) -> Option<Value> {
    let value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(e) => {
            return Some(error_response(
                Value::Null,
                DomainError::new("parse_error", format!("Parse error: {e}")),
            ));
        }
    };
    let Some(id) = value.get("id").cloned() else {
        // Notification: only matters if it cancels something.
        if let Some(key) = cancel_key(line) {
            eprintln!("saiakera-mcp: cancelled request {key}");
            cancelled.insert(key);
        }
        return None;
    };
    if cancelled.remove(&id_key(&id)) {
        eprintln!(
            "saiakera-mcp: request {} cancelled before being computed",
            id_key(&id)
        );
        return None;
    }
    let method = value
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
    let result: Result<Value, DomainError> = match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str);
            let negotiated = match requested {
                Some(version) if SUPPORTED_VERSIONS.contains(&version) => version,
                _ => PROTOCOL_VERSION,
            };
            Ok(json!({
                "protocolVersion": negotiated,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "saiakera", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Local read-only, proposal and verification surface over the project fixed by the host. With no persistent acceptance, publication, sending, spending nor commands.",
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": tools_list(
                if config.jobs.is_some() {
                    Some(config.job_actions)
                } else {
                    None
                },
            )
        })),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if name.is_empty() || !arguments.is_object() {
                Err(DomainError::invalid_arguments(
                    "tools/call exige name y arguments como objeto",
                ))
            } else {
                // SAI-048/SAI-146: the shared budget of this call —
                // fresh unless params carry an operation identity,
                // in which case earlier calls under it already
                // spent from the same parent allowance. The token
                // starts uncancelled (a request cancelled before
                // dispatch was already dropped above).
                match parent_context(config, &params) {
                    Ok(ctx) => call_tool(config, name, &arguments, &ctx).and_then(tool_result),
                    Err(error) => Err(error),
                }
            }
        }
        "prompts/list" => Ok(json!({"prompts": []})),
        "resources/list" => Ok(json!({"resources": []})),
        "resources/templates/list" => Ok(json!({"resourceTemplates": []})),
        _ => Err(DomainError::new(
            "method_not_found",
            format!("Method {method} unsupported by the local MCP surface"),
        )),
    };
    Some(match result {
        Ok(result) => ok_response(id, result),
        Err(error) => error_response(id, error),
    })
}

/// Main loop over given in/out: reads messages by lines bounded to
/// [`MAX_MESSAGE_BYTES`] (SAI-048; an excess is answered with
/// `message_too_large` and never dispatched), drains buffered
/// cancellations before dispatching and writes only JSON-RPC to stdout.
pub fn serve<R: Read, W: Write>(
    config: &Config,
    input: R,
    mut out: W,
) -> Result<(), Box<dyn Error>> {
    let mut reader = BufReader::new(input);
    let mut pending: VecDeque<PendingLine> = VecDeque::new();
    let mut cancelled: HashSet<String> = HashSet::new();
    loop {
        let next = match pending.pop_front() {
            Some(next) => next,
            None => match read_line_bounded(&mut reader, MAX_MESSAGE_BYTES)? {
                None => break,
                Some(next) => next,
            },
        };
        drain_buffered(&mut reader, &mut pending, &mut cancelled);
        match next {
            PendingLine::TooLarge => {
                let response = error_response(
                    Value::Null,
                    DomainError::new(
                        MESSAGE_TOO_LARGE,
                        format!(
                            "Message exceeds the {MAX_MESSAGE_BYTES}-byte limit; \
                             rejected before dispatch"
                        ),
                    ),
                );
                writeln!(out, "{}", serde_json::to_string(&response)?)?;
                out.flush()?;
            }
            PendingLine::Line(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                if let Some(response) = process_line(config, &line, &mut cancelled) {
                    writeln!(out, "{}", serde_json::to_string(&response)?)?;
                    out.flush()?;
                }
            }
        }
    }
    Ok(())
}

/// Starts the server over the process stdio; a client closing output (broken pipe) is EOF in practice, not an error.
pub fn run_stdio(config: &Config) -> Result<(), Box<dyn Error>> {
    eprintln!(
        "saiakera-mcp: project {} fixed (scene: {}, film: {}, catalog: {}, timeline: {}, store: {}); default protocol {PROTOCOL_VERSION}",
        config.root_label(),
        if config.scene.is_some() {
            config.scene_label.as_str()
        } else {
            "-"
        },
        if config.film.is_some() {
            config.film_label.as_str()
        } else {
            "-"
        },
        if config.catalog.is_some() {
            config.catalog_label.as_str()
        } else {
            "-"
        },
        if config.timeline.is_some() {
            config.timeline_label.as_str()
        } else {
            "-"
        },
        config.store_label(),
    );
    let stdin = io::stdin();
    let stdout = io::stdout();
    match serve(config, stdin.lock(), stdout.lock()) {
        Ok(()) => Ok(()),
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::BrokenPipe) =>
        {
            Ok(())
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::DEFAULT_OPERATION_BUDGET;
    use base64::Engine;
    use std::io::Cursor;

    fn examples_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")
    }

    fn test_config(store: PathBuf) -> Config {
        let root = fs::canonicalize(examples_root()).expect("examples root");
        Config {
            root: root.clone(),
            scene: Some(root.join("puerto.json")),
            scene_label: "puerto.json".to_string(),
            film: Some(root.join("film-repara-libre.json")),
            film_label: "film-repara-libre.json".to_string(),
            store,
            catalog: None,
            catalog_label: String::new(),
            composition: None,
            composition_label: String::new(),
            timeline: None,
            timeline_label: String::new(),
            parents: OperationRegistry::new(),
            jobs: None,
            job_actions: JobActions::default(),
            retained: RefCell::new(RetainedRecipes::default()),
            isolated_verification: None,
            comfy_endpoint: None,
            provenance: None,
            provenance_label: String::new(),
            provenance_receipt: None,
            provenance_digest: None,
            provenance_candidates: Vec::new(),
            provenance_labels: Vec::new(),
            candidate_store: None,
        }
    }

    fn cinematic_config(store: PathBuf) -> Config {
        let root = fs::canonicalize(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/examples/action-cinema"),
        )
        .expect("action-cinema root");
        Config {
            root: root.clone(),
            scene: None,
            scene_label: String::new(),
            film: None,
            film_label: String::new(),
            store,
            catalog: Some(root.join("project.json")),
            catalog_label: "project.json".to_string(),
            composition: Some(root.join("04-station-duel/solution.composition.json")),
            composition_label: "04-station-duel/solution.composition.json".to_string(),
            timeline: Some(root.join("06-narrative-continuity/solution.json")),
            timeline_label: "06-narrative-continuity/solution.json".to_string(),
            parents: OperationRegistry::new(),
            jobs: None,
            job_actions: JobActions::default(),
            retained: RefCell::new(RetainedRecipes::default()),
            isolated_verification: None,
            comfy_endpoint: None,
            provenance: None,
            provenance_label: String::new(),
            provenance_receipt: None,
            provenance_digest: None,
            provenance_candidates: Vec::new(),
            provenance_labels: Vec::new(),
            candidate_store: None,
        }
    }

    fn temp_store(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("saiakera-mcp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Runs the full session in memory and returns responses; each output line must be valid JSON-RPC (stdout with no logs).
    fn run_session(config: &Config, input: &str) -> Vec<Value> {
        let mut out: Vec<u8> = Vec::new();
        serve(config, Cursor::new(input.as_bytes()), &mut out).expect("serve the session");
        let text = String::from_utf8(out).expect("stdout utf8");
        text.lines()
            .map(|line| {
                let value: Value = serde_json::from_str(line)
                    .unwrap_or_else(|_| panic!("stdout no es JSON-RPC: {line}"));
                assert_eq!(value["jsonrpc"], "2.0", "sin registros en stdout: {line}");
                value
            })
            .collect()
    }

    fn by_id(responses: &[Value], id: i64) -> &Value {
        responses
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("sin respuesta para id {id}: {responses:?}"))
    }

    fn lines(messages: &[Value]) -> String {
        messages
            .iter()
            .map(|m| m.to_string())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    fn scene_revision() -> String {
        let brief: Brief =
            serde_json::from_reader(fs::File::open(examples_root().join("puerto.json")).unwrap())
                .unwrap();
        brief.revision()
    }

    fn film_revision() -> String {
        film::load("film-repara-libre.json")
            .unwrap_or_else(|_| {
                film::load(
                    &examples_root()
                        .join("film-repara-libre.json")
                        .to_string_lossy(),
                )
                .unwrap()
            })
            .revision()
    }

    fn call(id: i64, tool: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": tool, "arguments": arguments}})
    }

    fn call_with_identity(id: i64, tool: &str, arguments: Value, identity: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
               "params": {"name": tool, "arguments": arguments,
                          "operation_id": identity}})
    }

    /// SAI-212: the `why` door explains the FIRST CHECK from
    /// the one registry in both directions, over evidence
    /// seeded into a session cache: removing only
    /// `libx264rgb` blocks the RGB master with the stable
    /// reason while the ordinary H.264 guide stays ready,
    /// and warm repeats launch nothing (every lookup hits).
    #[test]
    fn discover_why_explains_capability_impact_with_warm_reuse() {
        use crate::discovery::{
            CAPABILITY_AAC, CAPABILITY_FFPROBE, CAPABILITY_LIBX264, CAPABILITY_LIBX264RGB,
        };
        use crate::headless_encode::{
            CAPABILITY_PROBE_POLICY, CapabilityEvidence, CapabilityProbeCache, ENCODER_NOT_LISTED,
            capability_fingerprint, provider_identity_fingerprint,
        };
        let store = temp_store("capability-why");
        let config = test_config(store.clone());
        let cache = CapabilityProbeCache::new();
        let seed = |capability: &str,
                    program: &str,
                    profile: &str,
                    present: bool,
                    reason: Option<&'static str>| {
            let identity = provider_identity_fingerprint(program, std::path::Path::new(program));
            let fingerprint = capability_fingerprint(
                capability,
                identity.as_deref(),
                CAPABILITY_PROBE_POLICY,
                crate::discovery::BUILD_REVISION,
                None,
                profile,
            );
            cache.put(CapabilityEvidence::attested(
                capability,
                profile,
                present,
                reason,
                fingerprint,
            ));
        };
        seed(CAPABILITY_LIBX264, "ffmpeg", "default", true, None);
        seed(
            CAPABILITY_LIBX264RGB,
            "ffmpeg",
            "rgb-master",
            false,
            Some(ENCODER_NOT_LISTED),
        );
        seed(
            CAPABILITY_AAC,
            "ffmpeg",
            "default",
            false,
            Some(ENCODER_NOT_LISTED),
        );
        seed(CAPABILITY_FFPROBE, "ffprobe", "default", true, None);
        let grant = config.discovery_grant();
        let impact = config
            .why_view(CAPABILITY_LIBX264RGB, None, &grant, &cache)
            .expect("capability why answers");
        assert_eq!(impact["schema"], json!("saiakera.capability-impact.v1"));
        assert_eq!(
            impact["affected_operations"][0]["operation"],
            json!("guide")
        );
        assert_eq!(impact["affected_operations"][0]["state"], json!("blocked"));
        assert_eq!(
            impact["affected_operations"][0]["reasons"],
            json!([ENCODER_NOT_LISTED])
        );
        assert_eq!(
            impact["affected_operations"][0]["next_action"],
            json!("call guide")
        );
        let rgb = config
            .why_view("guide", Some("rgb-master"), &grant, &cache)
            .expect("operation why answers");
        assert_eq!(rgb["state"], json!("blocked"), "{rgb}");
        assert_eq!(rgb["reasons"], json!([ENCODER_NOT_LISTED]));
        assert_eq!(rgb["next_action"], json!("call guide"));
        assert_eq!(rgb["production_authorized"], json!(false));
        let ordinary = config
            .why_view("guide", None, &grant, &cache)
            .expect("ordinary guide answers");
        assert_eq!(ordinary["state"], json!("ready"), "{ordinary}");
        assert_eq!(ordinary["next_action"], json!("call guide"));
        let totals = cache.totals();
        assert_eq!(
            totals.misses, 0,
            "seeded evidence is never re-probed: {totals:?}"
        );
        assert!(totals.hits >= 4, "warm reuse across calls: {totals:?}");
        assert_eq!(impact["probe_totals"]["misses"], json!(0));
        let error = config
            .why_view("ffmpeg.libx265", None, &grant, &cache)
            .expect_err("unknown capability is rejected");
        assert_eq!(error.code, "unknown_capability");
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-203: the MCP discover answer carries the one
    /// isolated-route projection the CLI carries, computed from
    /// the same session grant — and a recorded-but-false
    /// verification (substring enforcement) never promotes it
    /// to callable.
    #[test]
    fn discover_publishes_the_isolated_route_projection() {
        let store = temp_store("isolated-route");
        let mut config = test_config(store.clone());
        let run_discover = |config: &Config| -> Value {
            let input = lines(&[
                call(1, "saiakera_discover", json!({})),
                call(2, "saiakera_discover", json!({"describe": "compare"})),
            ]);
            let responses = run_session(config, &input);
            by_id(&responses, 1)["result"]["structuredContent"]["isolated_route"].clone()
        };
        let expected = crate::discovery::isolated_route_projection(&config.discovery_grant());
        let carried = run_discover(&config);
        assert_eq!(carried, expected, "MCP carries the CLI projection verbatim");
        assert_eq!(carried["callable"], false, "{carried}");
        // A forged verification record (endpoint matches nothing,
        // enforcement is a substring fake) stays uncallable.
        config.set_isolated_verification(Some(crate::discovery::IsolatedVerification {
            endpoint: "http://127.0.0.1:18099".to_string(),
            image_by_digest: format!("docker.io/library/node@sha256:{}", "a".repeat(64)),
            recipe_digest: "b".repeat(64),
            stance: "broker_only".to_string(),
            target_ip: "169.254.1.2".to_string(),
            port: 38117,
            policy_mode: "enforcing".to_string(),
            enforcement_mode: "foonft".to_string(),
            backend_type: "docker".to_string(),
            cleanup_confirmed: true,
            verified_unix_secs: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or(0),
        }));
        let forged = run_discover(&config);
        assert_eq!(forged["callable"], false, "{forged}");
        assert_ne!(forged["state"], "verified", "{forged}");
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-146 AC1/AC4: calls sharing one operation identity draw
    /// on one parent allowance — two frames fit the seeded pixels,
    /// the third is rejected naming pixels before rendering —
    /// while another identity and the legacy identity-less call
    /// keep their own budgets.
    #[test]
    fn parent_identity_caps_pixels_across_calls_without_renewal() {
        let store = temp_store("parent-pixels");
        let config = test_config(store.clone());
        config.parents.register(
            "intent-pixels",
            std::sync::Arc::new(crate::operation::OperationBudget::with_allowance(
                ResourceAllowance {
                    pixels: 2 * (W * H) as u64,
                    ..ResourceAllowance::unlimited()
                },
            )),
        );
        let frame = || json!({"surface": "scene", "frame": 0});
        let input = lines(&[
            call_with_identity(1, "saiakera_read_frame", frame(), "intent-pixels"),
            call_with_identity(2, "saiakera_read_frame", frame(), "intent-pixels"),
            call_with_identity(3, "saiakera_read_frame", frame(), "intent-pixels"),
            call_with_identity(4, "saiakera_read_frame", frame(), "intent-other"),
            call(5, "saiakera_read_frame", frame()),
        ]);
        let responses = run_session(&config, &input);
        assert!(by_id(&responses, 1).get("error").is_none(), "{responses:?}");
        assert!(by_id(&responses, 2).get("error").is_none(), "{responses:?}");
        let exhausted = by_id(&responses, 3);
        assert_eq!(
            exhausted["error"]["data"]["code"], "operation_budget_exceeded",
            "{exhausted}"
        );
        assert!(
            exhausted["error"]["data"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("pixels")),
            "{exhausted}"
        );
        assert!(
            by_id(&responses, 4).get("error").is_none(),
            "another identity keeps its own allowance: {responses:?}"
        );
        assert!(
            by_id(&responses, 5).get("error").is_none(),
            "legacy identity-less calls keep the fresh budget: {responses:?}"
        );
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn tool_list_matches_the_discovery_registry() {
        // SAI-052: tools/list, tool_names and the shared registry
        // are one surface — same names, same order, descriptions
        // from the registry.
        let listed = tools_list(None);
        let names: Vec<&str> = listed
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, crate::discovery::mcp_tool_names());
        assert_eq!(names, tool_names());
        // SAI-201: a status-only grant advertises status
        // alone; the full grant appends all three job tools.
        let names_of = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .expect("tools array")
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .filter(|name| name.contains("job"))
                .collect()
        };
        assert_eq!(
            names_of(&tools_list(Some(JobActions {
                submit: false,
                status: true,
                cancel: false,
            }))),
            ["saiakera_job_status"]
        );
        assert_eq!(
            names_of(&tools_list(Some(JobActions::default()))),
            crate::discovery::job_mcp_tool_names()
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        );
        for (entry, spec) in listed
            .as_array()
            .unwrap()
            .iter()
            .zip(crate::discovery::MCP_TOOLS.iter())
        {
            assert_eq!(entry["name"], spec.name);
            assert_eq!(entry["description"], spec.description);
        }
    }

    /// SAI-227 AC4: the comfy catalog door over
    /// `saiakera_discover` publishes the identical report the
    /// SDK live call computes against the same pinned server
    /// snapshot, and a stale revision surfaces the same stable
    /// code. The endpoint is host-fixed on the config; the
    /// client arguments carry no endpoint field.
    #[test]
    fn discover_comfy_catalog_matches_sdk_against_pinned_snapshot() {
        use std::io::{Read as _, Write as _};
        let payload = json!({
            "CheckpointLoaderSimple": {
                "input": {"required": {"ckpt_name": [["pinned.safetensors"], {}]}},
                "output": ["MODEL", "CLIP", "VAE"],
                "python_module": "comfy.sd",
                "category": "model/loaders"
            },
            "AcmeCustomWidget": {
                "input": {"required": {"widget": ["ACME_WIDGET", {}]}},
                "output": ["ACME_OUTPUT"],
                "output_name": ["result"],
                "python_module": "custom_nodes.acme.widgets",
                "category": "acme"
            }
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake ComfyUI");
        let port = listener.local_addr().expect("addr").port();
        let endpoint = format!("http://127.0.0.1:{port}");
        let server_payload = payload.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let document = server_payload.clone();
                std::thread::spawn(move || {
                    let mut buffer: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        if buffer.windows(4).position(|w| w == b"\r\n\r\n").is_some() {
                            break;
                        }
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buffer).to_string();
                    let path = head
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .to_string();
                    let body: Vec<u8> = if path == "/system_stats" {
                        serde_json::to_vec(&json!({
                            "system": {"os": "Linux", "comfyui_version": "0.49.3-pinned-fixture"},
                            "devices": [{"name": "mock gpu"}],
                        }))
                        .expect("stats json")
                    } else if path == "/object_info" {
                        serde_json::to_vec(&document).expect("catalog json")
                    } else {
                        Vec::new()
                    };
                    let status = if body.is_empty() { 404 } else { 200 };
                    let head_out = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head_out.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                });
            }
        });
        let store = temp_store("comfy-catalog");
        let mut config = test_config(store.clone());
        config.comfy_endpoint = Some(endpoint.clone());
        let sdk_config = crate::media_comfy::ComfyConfig::with_timeouts(
            &endpoint,
            std::time::Duration::from_secs(2),
            std::time::Duration::from_millis(5),
            std::time::Duration::from_secs(10),
        )
        .expect("sdk config");
        let options = crate::media_comfy::ComfyCatalogOptions {
            required_models: vec!["absent.gguf".to_string()],
            authorized: vec!["AcmeCustomWidget".to_string()],
            ..Default::default()
        };
        let request = crate::media_comfy::ComfyCatalogSearchRequest {
            query: "acme".to_string(),
            kind: Some("node".to_string()),
            limit: 10,
            offset: 0,
        };
        let sdk_search = crate::media_comfy::search_catalog(&sdk_config, &request, &options)
            .expect("sdk search");
        let responses = run_session(
            &config,
            &lines(&[
                call(
                    1,
                    "saiakera_discover",
                    json!({"comfy_catalog_search": {
                        "query": "acme",
                        "kind": "node",
                        "limit": 10,
                        "required_models": ["absent.gguf"],
                        "authorized": ["AcmeCustomWidget"]
                    }}),
                ),
                call(
                    2,
                    "saiakera_discover",
                    json!({"comfy_catalog_describe": {"id": "AcmeCustomWidget"}}),
                ),
                call(
                    3,
                    "saiakera_discover",
                    json!({"comfy_catalog_search": {
                        "expected_revision": "0000000000000000000000000000000000000000000000000000000000000000"
                    }}),
                ),
            ]),
        );
        let structured = &by_id(&responses, 1)["result"]["structuredContent"];
        assert_eq!(
            *structured,
            serde_json::to_value(&sdk_search).expect("sdk search value"),
            "MCP and SDK publish the identical search report"
        );
        assert_eq!(structured["catalog_revision"], sdk_search.catalog_revision);
        let card = &by_id(&responses, 2)["result"]["structuredContent"];
        assert_eq!(card["id"], "AcmeCustomWidget");
        assert_eq!(card["inputs"][0]["type"], "ACME_WIDGET");
        assert_eq!(card["outputs"][0]["type"], "ACME_OUTPUT");
        assert_eq!(card["catalog_revision"], sdk_search.catalog_revision);
        let stale = &by_id(&responses, 3)["error"]["data"]["code"];
        assert_eq!(*stale, "comfy_catalog_stale", "{responses:?}");
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-231 AC2: the media-recipe door over
    /// `saiakera_discover` publishes the identical describe
    /// report and compiled plan the library (CLI/SDK leg)
    /// computes against the same pinned snapshot, and a
    /// missing model surfaces the same stable code. The
    /// endpoint is host-fixed; no client argument names one.
    #[test]
    fn discover_comfy_recipe_matches_library_against_pinned_snapshot() {
        use std::io::{Read as _, Write as _};
        const PINNED: &str = include_str!("../sdk/typescript/fixtures/comfy-object-info.json");
        let payload: Value = serde_json::from_str(PINNED).expect("pinned catalog parses");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake ComfyUI");
        let port = listener.local_addr().expect("addr").port();
        let endpoint = format!("http://127.0.0.1:{port}");
        let server_payload = payload.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { continue };
                let document = server_payload.clone();
                std::thread::spawn(move || {
                    let mut buffer: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        if buffer.windows(4).position(|w| w == b"\r\n\r\n").is_some() {
                            break;
                        }
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buffer).to_string();
                    let path = head
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .to_string();
                    let body: Vec<u8> = if path == "/system_stats" {
                        serde_json::to_vec(&json!({
                            "system": {"os": "Linux", "comfyui_version": "0.49.3-pinned-fixture"},
                            "devices": [{"name": "mock gpu"}],
                        }))
                        .expect("stats json")
                    } else if path == "/object_info" {
                        serde_json::to_vec(&document).expect("catalog json")
                    } else {
                        Vec::new()
                    };
                    let status = if body.is_empty() { 404 } else { 200 };
                    let head_out = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head_out.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                });
            }
        });
        let store = temp_store("comfy-recipe");
        let mut config = test_config(store.clone());
        config.comfy_endpoint = Some(endpoint.clone());
        let snapshot = crate::media_comfy::ComfyCatalogSnapshot::from_object_info(&payload)
            .expect("pinned snapshot");
        let descriptor = crate::media_recipe::portrait_recipe();
        let library_report = crate::media_recipe::describe_recipe(
            &descriptor,
            Some(&snapshot),
            Some("pinned.safetensors"),
            &[],
        );
        assert_eq!(library_report.readiness.status, "ready");
        let request = crate::media_recipe::ComfyRecipeRequest {
            prompt: "portrait of a lighthouse keeper at dawn".to_string(),
            model: "pinned.safetensors".to_string(),
            seed: 7,
            ..Default::default()
        };
        let library_plan =
            crate::media_recipe::compile_recipe_plan(&descriptor, &request, Some(&snapshot), None)
                .expect("library plan");
        let responses = run_session(
            &config,
            &lines(&[
                call(
                    1,
                    "saiakera_discover",
                    json!({"comfy_recipe_describe": {"model": "pinned.safetensors"}}),
                ),
                call(
                    2,
                    "saiakera_discover",
                    json!({"comfy_recipe_plan": {
                        "prompt": "portrait of a lighthouse keeper at dawn",
                        "model": "pinned.safetensors",
                        "seed": 7
                    }}),
                ),
                call(
                    3,
                    "saiakera_discover",
                    json!({"comfy_recipe_plan": {
                        "prompt": "portrait of a lighthouse keeper at dawn",
                        "model": "absent.safetensors"
                    }}),
                ),
                call(
                    4,
                    "saiakera_discover",
                    json!({"comfy_recipe_describe": {"recipe_id": "no-such-recipe"}}),
                ),
            ]),
        );
        let described = &by_id(&responses, 1)["result"]["structuredContent"];
        assert_eq!(
            *described,
            serde_json::to_value(&library_report).expect("library report value"),
            "MCP and library publish the identical recipe describe report"
        );
        assert_eq!(described["recipe"]["capability"], "comfy-image-v1");
        assert_eq!(described["recipe"]["recipe_id"], "character-portrait");
        let planned = &by_id(&responses, 2)["result"]["structuredContent"];
        assert_eq!(
            *planned,
            serde_json::to_value(&library_plan).expect("library plan value"),
            "MCP and library publish the identical compiled recipe plan"
        );
        assert_eq!(planned["plan_digest"], library_plan.plan_digest);
        let missing = &by_id(&responses, 3)["error"]["data"]["code"];
        assert_eq!(*missing, "comfy_model_missing", "{responses:?}");
        let unknown_text = by_id(&responses, 4)["error"]["data"]["message"].to_string();
        assert!(
            unknown_text.contains("comfy_recipe_unknown"),
            "unknown recipe names its code: {unknown_text}"
        );
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-232: the MCP install door publishes the same
    /// read-only plan/status reports as the library, over
    /// explicitly named (absent) tools and an empty store,
    /// and offers no apply/rollback field at all.
    #[test]
    fn discover_comfy_install_matches_library_reports() {
        let store = temp_store("comfy-install");
        let missing_tool = store.join("no-such-comfy").display().to_string();
        let missing_uv = store.join("no-such-uv").display().to_string();
        let cache = store.join("cache");
        let config = test_config(store.clone());
        let responses = run_session(
            &config,
            &lines(&[
                json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
                call(
                    2,
                    "saiakera_discover",
                    json!({"comfy_install_plan": {"cache": cache.display().to_string(), "comfy_cli": missing_tool, "uv": missing_uv}}),
                ),
                call(
                    3,
                    "saiakera_discover",
                    json!({"comfy_install_status": {"cache": cache.display().to_string()}}),
                ),
            ]),
        );
        let listed = &by_id(&responses, 1)["result"]["tools"]
            .as_array()
            .expect("tools list");
        let discover_tool = listed
            .iter()
            .find(|tool| tool["name"] == "saiakera_discover")
            .expect("discover tool");
        let schema_text = discover_tool["inputSchema"].to_string();
        assert!(schema_text.contains("comfy_install_plan"), "{schema_text}");
        assert!(
            schema_text.contains("comfy_install_status"),
            "{schema_text}"
        );
        assert!(
            !schema_text.contains("comfy_install_apply"),
            "maintenance stays off this surface: {schema_text}"
        );

        let library_toolchain = crate::media_install::ComfyInstallToolchain::new(
            Some(store.join("no-such-comfy")),
            Some(store.join("no-such-uv")),
        );
        let library_request = crate::media_install::minimal_install_request(cache.clone());
        let library_plan =
            crate::media_install::plan_comfy_install(&library_request, &library_toolchain)
                .expect("library plan");
        assert_eq!(library_plan.status, "degraded");
        let planned = &by_id(&responses, 2)["result"]["structuredContent"];
        assert_eq!(
            *planned,
            serde_json::to_value(&library_plan).expect("library plan value"),
            "MCP and library publish the identical install plan"
        );
        let library_status =
            crate::media_install::comfy_install_status(&cache).expect("library status");
        assert!(!library_status.installed);
        let reported = &by_id(&responses, 3)["result"]["structuredContent"];
        assert_eq!(
            *reported,
            serde_json::to_value(&library_status).expect("library status value"),
            "MCP and library publish the identical install status"
        );
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-247 AC1/AC2: over a host-fixed artifact and
    /// receipt, `media_provenance` publishes the identical
    /// bounded summary the library inspection computes;
    /// foreign and stale references refuse with their
    /// stable codes, a session without a fixed artifact
    /// refuses unavailable, and discovery advertises the
    /// operation only when the artifact is fixed. The
    /// fixture bytes are the committed SAI-225 evidence
    /// PNG copied into a temp root — no generation runs.
    #[test]
    fn discover_media_provenance_matches_library_and_refuses() {
        let root = temp_store("provenance247");
        fs::create_dir_all(&root).expect("temp root");
        let png = include_bytes!("../evidence/sai225-comfy-real.png");
        fs::write(root.join("artifact.png"), png).expect("artifact copy");
        let digest = crate::media_provenance::fixed_artifact_digest(&root.join("artifact.png"))
            .expect("fixed digest");
        // The committed artifact's known Blake3 (SAI-225).
        assert_eq!(
            digest,
            "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881"
        );
        fs::write(
            root.join("receipt.json"),
            serde_json::to_vec(&json!({
                "job_id": "job-5b6dba5a9108c3ec09b62ebf5a350bea",
                "backend": "comfy-image-v1",
                "workflow_digest": "4785120ffdd88b99600013e84457b2edf2ed75ef9ae87d988f17411b08e0f548",
                "prompt_id": "972693fe-9377-4798-8fdc-28fc7cad9346",
                "client_id": "c131452f4514516ed4fb79e56c6a497011e1e30b58d000996317b8e7bcd594c7",
                "endpoint": "http://127.0.0.1:8188",
                "server_version": "0.49.3",
                "seed": 42,
                "steps": 12,
                "cfg": 7.0,
                "prompt_text": "a red cube on a table, soft studio light",
                "negative_text": "blurry, deformed",
                "model_name": "v1-5-pruned-emaonly.safetensors",
                "duration_ms": 7392,
                "blake3_hex": digest,
                "size_bytes": png.len(),
                "adopted_existing": false,
            }))
            .expect("receipt json"),
        )
        .expect("receipt copy");
        let args: Vec<String> = [
            "--root",
            &root.display().to_string(),
            "--provenance",
            "artifact.png",
            "--provenance-receipt",
            "receipt.json",
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        let config = Config::parse(&args).expect("provenance session parses");
        let responses = run_session(
            &config,
            &lines(&[
                json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
                call(
                    2,
                    "saiakera_discover",
                    json!({"topic": "media provenance artifact digest"}),
                ),
                call(
                    3,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest}}),
                ),
                call(
                    4,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": "0".repeat(64)}}),
                ),
                call(
                    5,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": "artifact.png"}}),
                ),
                call(
                    6,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest, "expected_digest": "1".repeat(64)}}),
                ),
                call(7, "saiakera_discover", json!({})),
                // SAI-264 pilot argument, via the canonical
                // declaration: subset publishes only the
                // requested fields (plus schema); an unknown
                // field name refuses invalid_arguments.
                call(
                    8,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest, "fields": ["artifact_digest", "seed"]}}),
                ),
                call(
                    9,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest, "fields": ["nope"]}}),
                ),
            ]),
        );
        let discover_tool = by_id(&responses, 1)["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|tool| tool["name"] == "saiakera_discover")
            .expect("discover tool")
            .clone();
        let schema_text = discover_tool["inputSchema"].to_string();
        assert!(schema_text.contains("media_provenance"), "{schema_text}");
        assert!(schema_text.contains("expected_digest"), "{schema_text}");
        assert!(!schema_text.contains("\"path\""), "no path field: {schema_text}");

        let topic = &by_id(&responses, 2)["result"]["structuredContent"];
        let entry = topic["results"]
            .as_array()
            .expect("topic results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance topic entry");
        assert_eq!(entry["available"], true, "{topic}");
        assert_eq!(entry["provenance_digest"], json!(digest));

        let library = crate::media_provenance::inspect_granted_artifact(
            Some(&digest),
            &root.join("artifact.png"),
            Some(&root.join("receipt.json")),
            &digest,
            None,
        )
        .expect("library inspection")
        .bounded_value();
        let published = &by_id(&responses, 3)["result"]["structuredContent"];
        assert_eq!(
            *published, library,
            "MCP and library publish the identical bounded summary"
        );
        assert_eq!(published["schema"], "saiakera.media-provenance-summary.v1");
        assert_eq!(
            published["artifact_digest"]["value"],
            json!(digest)
        );
        assert_eq!(published["artifact_digest"]["status"], "measured");
        assert_eq!(published["cinematic_approval"], false);
        assert_eq!(published["bitwise_deterministic_claim"], false);
        assert_eq!(published["seed"]["value"], json!(42));
        assert_eq!(
            published["artifact_digest_matches_inspected"]["value"],
            true
        );
        let wire = serde_json::to_string(published).expect("serializes");
        assert!(
            wire.len() <= crate::media_provenance::PROVENANCE_SURFACE_MAX_BYTES,
            "summary over budget: {}", wire.len()
        );
        assert!(!wire.contains(&root.display().to_string()), "no host paths");

        assert_eq!(
            by_id(&responses, 4)["error"]["data"]["code"],
            "provenance_foreign_reference",
            "{responses:?}"
        );
        assert_eq!(
            by_id(&responses, 5)["error"]["data"]["code"],
            "provenance_foreign_reference",
            "path-like refs are foreign: {responses:?}"
        );
        assert_eq!(
            by_id(&responses, 6)["error"]["data"]["code"],
            "provenance_stale_reference",
            "{responses:?}"
        );
        // SAI-264: the subset answer is the library summary
        // restricted to schema + requested fields, values
        // identical; unknown names refuse before resolution.
        let subset = &by_id(&responses, 8)["result"]["structuredContent"];
        let subset_keys: std::collections::BTreeSet<&str> = subset
            .as_object()
            .expect("subset object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            subset_keys,
            ["artifact_digest", "schema", "seed"]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
        );
        assert_eq!(subset["artifact_digest"], published["artifact_digest"]);
        assert_eq!(subset["seed"], published["seed"]);
        assert_eq!(
            by_id(&responses, 9)["error"]["data"]["code"],
            "invalid_arguments",
            "{responses:?}"
        );
        let full = &by_id(&responses, 7)["result"]["structuredContent"];
        assert_eq!(full["media_provenance"]["enabled"], true);
        assert_eq!(full["media_provenance"]["artifact_digest"], json!(digest));
        assert_eq!(full["media_provenance"]["receipt_fixed"], true);

        // Without a fixed artifact: unavailable, and topic
        // never claims the operation callable.
        let bare = test_config(temp_store("provenance247-bare"));
        let responses = run_session(
            &bare,
            &lines(&[
                call(
                    1,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest}}),
                ),
                call(
                    2,
                    "saiakera_discover",
                    json!({"topic": "media provenance artifact digest"}),
                ),
            ]),
        );
        assert_eq!(
            by_id(&responses, 1)["error"]["data"]["code"],
            "provenance_unavailable",
            "{responses:?}"
        );
        let entry = by_id(&responses, 2)["result"]["structuredContent"]["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(entry["available"], false, "{responses:?}");
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-255 AC1/AC2 (MCP surface): one session fixing
    /// two candidates (the committed SAI-225 and SAI-232
    /// PNGs, each with its derived receipt, paired
    /// positionally) inspects both by digest — identical
    /// to the library multi-candidate seam — while an
    /// unknown digest, a path-like ref and a stale
    /// expected digest refuse with their stable codes.
    /// Discovery names both digests only in this session.
    #[test]
    fn discover_media_provenance_multiple_candidates_one_session() {
        let root = temp_store("provenance255");
        fs::create_dir_all(&root).expect("temp root");
        let png_a = include_bytes!("../evidence/sai225-comfy-real.png");
        let png_b = include_bytes!("../evidence/sai232-comfy-real.png");
        fs::write(root.join("cand-a.png"), png_a).expect("candidate A copy");
        fs::write(root.join("cand-b.png"), png_b).expect("candidate B copy");
        let digest_a = crate::media_provenance::fixed_artifact_digest(&root.join("cand-a.png"))
            .expect("digest A");
        let digest_b = crate::media_provenance::fixed_artifact_digest(&root.join("cand-b.png"))
            .expect("digest B");
        assert_eq!(
            digest_a,
            "fe45b57c1c24d2ab5a349f74ee6ff3c488c45e00695b3ae7b5ffd3dd96b95881"
        );
        assert_eq!(
            digest_b,
            "1b8b4c8be24adc135c8ef2593af030c3cad8b5fec5fba0754444b547ffd4ea50"
        );
        fs::write(
            root.join("receipt-a.json"),
            serde_json::to_vec(&json!({
                "job_id": "job-5b6dba5a9108c3ec09b62ebf5a350bea",
                "backend": "comfy-image-v1",
                "workflow_digest": "4785120ffdd88b99600013e84457b2edf2ed75ef9ae87d988f17411b08e0f548",
                "prompt_id": "972693fe-9377-4798-8fdc-28fc7cad9346",
                "seed": 42, "steps": 12, "cfg": 7.0,
                "prompt_text": "a red cube on a table, soft studio light",
                "negative_text": "blurry, deformed",
                "blake3_hex": digest_a, "size_bytes": png_a.len(),
            }))
            .expect("receipt A json"),
        )
        .expect("receipt A copy");
        fs::write(
            root.join("receipt-b.json"),
            serde_json::to_vec(&json!({
                "job_id": "job-3230c7d786395a9e18bd0f7253106b83",
                "backend": "comfy-image-v1+wf-4785120ffdd88b99-mt-fe249735ebef7708",
                "workflow_digest": "4785120ffdd88b99600013e84457b2edf2ed75ef9ae87d988f17411b08e0f548",
                "prompt_id": "f1d89385-5854-4317-88d8-92abdd7e4ab4",
                "seed": 42, "steps": 4, "cfg": 7.0,
                "prompt_text": "a red cube on a table, soft studio light",
                "negative_text": "blurry, deformed",
                "blake3_hex": digest_b, "size_bytes": png_b.len(),
            }))
            .expect("receipt B json"),
        )
        .expect("receipt B copy");
        let args: Vec<String> = [
            "--root",
            &root.display().to_string(),
            "--provenance",
            "cand-a.png",
            "--provenance",
            "cand-b.png",
            "--provenance-receipt",
            "receipt-a.json",
            "--provenance-receipt",
            "receipt-b.json",
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        let config = Config::parse(&args).expect("two-candidate session parses");
        assert_eq!(config.provenance_candidates.len(), 2);
        let responses = run_session(
            &config,
            &lines(&[
                call(
                    1,
                    "saiakera_discover",
                    json!({"topic": "media provenance artifact digest"}),
                ),
                call(
                    2,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest_a}}),
                ),
                call(
                    3,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest_b}}),
                ),
                call(
                    4,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": "2".repeat(64)}}),
                ),
                call(
                    5,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": "cand-b.png"}}),
                ),
                call(
                    6,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest_b, "expected_digest": digest_a}}),
                ),
                call(7, "saiakera_discover", json!({})),
            ]),
        );
        let topic = &by_id(&responses, 1)["result"]["structuredContent"];
        let entry = topic["results"]
            .as_array()
            .expect("topic results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance topic entry");
        assert_eq!(entry["available"], true, "{topic}");
        assert_eq!(entry["provenance_digest"], json!(digest_a));
        assert_eq!(
            entry["provenance_digests"],
            json!([digest_a, digest_b]),
            "{topic}"
        );

        let library = crate::media_provenance::inspect_granted_candidate(
            &config.provenance_candidates,
            &digest_b,
            None,
        )
        .expect("library inspection B")
        .bounded_value();
        let published_a = &by_id(&responses, 2)["result"]["structuredContent"];
        assert_eq!(published_a["artifact_digest"]["value"], json!(digest_a));
        assert_eq!(
            published_a["job_id"]["value"],
            json!("job-5b6dba5a9108c3ec09b62ebf5a350bea")
        );
        let published_b = &by_id(&responses, 3)["result"]["structuredContent"];
        assert_eq!(*published_b, library, "MCP candidate B == library summary");
        assert_eq!(published_b["artifact_digest"]["value"], json!(digest_b));
        assert_eq!(
            published_b["job_id"]["value"],
            json!("job-3230c7d786395a9e18bd0f7253106b83")
        );
        assert_eq!(published_b["steps"]["value"], json!(4));
        assert_eq!(published_b["cinematic_approval"], false);
        for published in [published_a, published_b] {
            let wire = serde_json::to_string(published).expect("serializes");
            assert!(
                wire.len() <= crate::media_provenance::PROVENANCE_SURFACE_MAX_BYTES,
                "summary over budget: {}",
                wire.len()
            );
            assert!(!wire.contains(&root.display().to_string()), "no host paths");
        }
        assert_eq!(
            by_id(&responses, 4)["error"]["data"]["code"],
            "provenance_foreign_reference",
            "{responses:?}"
        );
        assert_eq!(
            by_id(&responses, 5)["error"]["data"]["code"],
            "provenance_foreign_reference",
            "path-like refs are foreign: {responses:?}"
        );
        assert_eq!(
            by_id(&responses, 6)["error"]["data"]["code"],
            "provenance_stale_reference",
            "{responses:?}"
        );
        let block = &by_id(&responses, 7)["result"]["structuredContent"]["media_provenance"];
        assert_eq!(block["enabled"], true);
        assert_eq!(block["artifact_digests"], json!([digest_a, digest_b]));
        assert_eq!(block["candidate_count"], 2);
        assert_eq!(block["candidates"][0]["name"], "cand-a.png");
        assert_eq!(block["candidates"][1]["name"], "cand-b.png");
        assert_eq!(block["candidates"][1]["receipt_fixed"], true);
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-255 review (MCP surface): in ONE session, a
    /// job submitted and executed through this server's
    /// own jobs endpoint (fake backend, labelled) inspects
    /// by its emitted `job:<id>:<digest>` reference
    /// without restarting or reconfiguring, beside the
    /// fixed candidate and a rehearsal candidate from the
    /// host-fixed candidate store. A wrong digest in a
    /// job reference is stale; unknown job/candidate
    /// references are foreign.
    #[test]
    fn discover_media_provenance_mid_session_job_and_candidate() {
        use crate::operation::OperationContext;
        let root = temp_store("provenance255-mid");
        fs::create_dir_all(&root).expect("temp root");
        let png_a = include_bytes!("../evidence/sai225-comfy-real.png");
        let png_b = include_bytes!("../evidence/sai232-comfy-real.png");
        fs::write(root.join("cand-a.png"), png_a).expect("fixed candidate copy");
        let digest_a = crate::media_provenance::fixed_artifact_digest(&root.join("cand-a.png"))
            .expect("digest A");
        fs::write(
            root.join("receipt-a.json"),
            serde_json::to_vec(&json!({
                "job_id": "job-5b6dba5a9108c3ec09b62ebf5a350bea",
                "backend": "comfy-image-v1",
                "seed": 42,
                "blake3_hex": digest_a, "size_bytes": png_a.len(),
            }))
            .expect("receipt A json"),
        )
        .expect("receipt A copy");
        // Candidate store inside the root, with one sealed
        // candidate whose bytes sit beside its record.
        let cand_store = root.join("candstore");
        fs::create_dir_all(&cand_store).expect("candidate store dir");
        let digest_b = blake3::hash(png_b).to_hex().to_string();
        assert_eq!(
            digest_b,
            "1b8b4c8be24adc135c8ef2593af030c3cad8b5fec5fba0754444b547ffd4ea50"
        );
        fs::write(cand_store.join("cand-b.bin"), png_b).expect("candidate bytes");
        let requested = crate::rehearsal_exchange::RequestedFacts {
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
        let candidate = crate::rehearsal_exchange::MediaCandidate {
            schema: crate::rehearsal_exchange::CANDIDATE_SCHEMA.to_string(),
            candidate_id: String::new(),
            source_revision: requested.source_revision.clone(),
            pack_digest: requested.pack_digest.clone(),
            shot: requested.shot.clone(),
            montage_frame: 0,
            local_frame: 0,
            world_frame: 0,
            fps: 24,
            width: 256,
            height: 256,
            pose_digest: requested.pose_digest.clone(),
            shot_dependency_digest: requested.shot_dependency_digest.clone(),
            artifact_digest: digest_b.clone(),
            reference: "cand-b.bin".to_string(),
            backend: "sai255-test-bytes".to_string(),
            receipt: crate::rehearsal_exchange::CandidateReceipt {
                schema: crate::rehearsal_exchange::CANDIDATE_RECEIPT_SCHEMA.to_string(),
                requested: requested.clone(),
                effective: crate::rehearsal_exchange::EffectiveFacts {
                    backend: "sai255-test-bytes".to_string(),
                    reference: "cand-b.bin".to_string(),
                    width: 256,
                    height: 256,
                },
                artifact_digest: digest_b.clone(),
                evidence_scope: "sai255 test candidate".to_string(),
            },
            candidate_digest: String::new(),
        };
        let mut candidate = candidate;
        candidate.candidate_id = candidate.compute_id();
        candidate.candidate_digest = candidate.compute_digest();
        let candidate_id = candidate.candidate_id.clone();
        crate::rehearsal_exchange::store_candidate(&cand_store, &candidate)
            .expect("candidate stored");

        // The job this session will produce: its emitted
        // reference is deterministic (intention-bound id,
        // fake-renderer bytes), computed here only so the
        // scripted session can present it after submit.
        let canonical_root = fs::canonicalize(&root).expect("canonical root");
        let input = crate::jobs::JobInput::Cinematic(crate::jobs::CinematicInput {
            frame: 72,
            count: 960,
            fps: 24,
            end_cm: 550,
        });
        let intention = crate::jobs::JobIntention {
            project_id: jobs_project(&canonical_root),
            owner: JOB_PRINCIPAL.to_string(),
            idempotency_key: "sai255-mid-1".to_string(),
            base_revision: "revision-puerto-v1".to_string(),
            backend: "fake-render-v1".to_string(),
            input,
            input_digest: crate::jobs::job_input_digest(&input),
            quota: crate::budget::Amount {
                amount_value: 120,
                unit: "frames".to_string(),
            },
            expires_on: "2999-12-31".to_string(),
        };
        let job_id = crate::jobs::job_id_for(&intention);
        let mut backend = crate::jobs::backend_by_name("fake-render-v1").expect("fake backend");
        let job_bytes = backend
            .render(&input, &OperationContext::with_default_budget())
            .expect("fake render");
        let job_digest = blake3::hash(&job_bytes).to_hex().to_string();
        let job_ref = format!("job:{job_id}:{job_digest}");

        let args: Vec<String> = [
            "--root",
            &root.display().to_string(),
            "--provenance",
            "cand-a.png",
            "--provenance-receipt",
            "receipt-a.json",
            "--jobs",
            "jobs",
            "--candidate-store",
            "candstore",
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        let config = Config::parse(&args).expect("mid-session config parses");
        let responses = run_session(
            &config,
            &lines(&[
                call(
                    1,
                    "saiakera_discover",
                    json!({"topic": "media provenance artifact digest"}),
                ),
                call(
                    2,
                    "saiakera_job_submit",
                    json!({
                        "idempotency_key": "sai255-mid-1",
                        "base_revision": "revision-puerto-v1",
                        "backend": "fake-render-v1",
                        "frame": 72, "count": 960, "fps": 24, "end_cm": 550,
                        "quota_amount": 120, "quota_unit": "frames",
                        "expires_on": "2999-12-31", "date": "2026-12-24"
                    }),
                ),
                call(
                    3,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": job_ref}}),
                ),
                call(
                    4,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": digest_a}}),
                ),
                call(
                    5,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": format!("candidate:{candidate_id}")}}),
                ),
                call(
                    6,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": format!("job:{job_id}:{}", "2".repeat(64))}}),
                ),
                call(
                    7,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": format!("job:job-unknown:{job_digest}")}}),
                ),
                call(
                    8,
                    "saiakera_discover",
                    json!({"media_provenance": {"ref": format!("candidate:{}", "3".repeat(64))}}),
                ),
                call(9, "saiakera_discover", json!({})),
            ]),
        );
        // The submit inside this session really produced the job.
        let submit_wire = by_id(&responses, 2).to_string();
        assert!(submit_wire.contains(&job_id), "submit produced {job_id}: {responses:?}");
        assert!(submit_wire.contains(&job_digest), "submit pinned digest: {responses:?}");

        let topic = &by_id(&responses, 1)["result"]["structuredContent"];
        let entry = topic["results"]
            .as_array()
            .expect("topic results")
            .iter()
            .find(|entry| entry["name"] == "media-provenance")
            .expect("provenance topic entry");
        assert_eq!(entry["available"], true, "{topic}");
        assert_eq!(entry["provenance_digests"], json!([digest_a]));

        let job_summary = &by_id(&responses, 3)["result"]["structuredContent"];
        assert_eq!(job_summary["artifact_digest"]["value"], json!(job_digest), "{responses:?}");
        assert_eq!(job_summary["job_id"]["value"], json!(job_id));
        assert_eq!(job_summary["backend"]["value"], json!("fake-render-v1"));
        assert_eq!(job_summary["backend"]["status"], "declared");
        assert_eq!(job_summary["prompt_text"]["status"], "unknown");
        assert_eq!(job_summary["seed"]["status"], "unknown");
        assert_eq!(job_summary["cinematic_approval"], false);

        let fixed_summary = &by_id(&responses, 4)["result"]["structuredContent"];
        assert_eq!(fixed_summary["artifact_digest"]["value"], json!(digest_a));

        let cand_summary = &by_id(&responses, 5)["result"]["structuredContent"];
        assert_eq!(cand_summary["artifact_digest"]["value"], json!(digest_b), "{responses:?}");
        assert_eq!(cand_summary["backend"]["value"], json!("sai255-test-bytes"));
        assert_eq!(cand_summary["artifact_digest_matches_inspected"]["value"], true);

        assert_eq!(
            by_id(&responses, 6)["error"]["data"]["code"],
            "provenance_stale_reference",
            "wrong digest in job ref: {responses:?}"
        );
        assert_eq!(
            by_id(&responses, 7)["error"]["data"]["code"],
            "provenance_foreign_reference",
            "unknown job: {responses:?}"
        );
        assert_eq!(
            by_id(&responses, 8)["error"]["data"]["code"],
            "provenance_foreign_reference",
            "unknown candidate: {responses:?}"
        );
        let block = &by_id(&responses, 9)["result"]["structuredContent"]["media_provenance"];
        assert_eq!(block["job_store"], true);
        assert_eq!(block["candidate_store"], true);
        assert_eq!(block["artifact_digests"], json!([digest_a]));
        let _ = fs::remove_dir_all(&root);
    }

    /// SAI-159 AC4: the default read-only server advertises no
    /// job tool and refuses every job call without touching a
    /// store; the separately enabled endpoint serves matching
    /// submit/status/cancel within its grant, and a
    /// status-only grant can neither submit nor cancel.
    #[test]
    fn jobs_endpoint_is_opt_in_and_status_grant_cannot_cancel() {
        let root = examples_root().to_string_lossy().into_owned();
        let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let submit_args = json!({
            "idempotency_key": "mcp-k1",
            "base_revision": "revision-puerto-v1",
            "backend": "fake-render-v1",
            "frame": 72, "count": 960, "fps": 24, "end_cm": 550,
            "quota_amount": 120, "quota_unit": "frames",
            "expires_on": "2026-12-31", "date": "2026-12-21"
        });

        // Read-only server: no job tools listed, calls refused.
        let store = temp_store("jobs-readonly");
        let config = test_config(store.clone());
        let responses = run_session(
            &config,
            &lines(&[
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
                call(3, "saiakera_job_submit", submit_args.clone()),
                call(4, "saiakera_job_status", json!({"job_id": "job-x"})),
            ]),
        );
        let listed: Vec<&str> = by_id(&responses, 2)["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(listed, tool_names(), "the read-only list is unchanged");
        assert!(
            !listed.iter().any(|n| n.contains("job")),
            "no job tool is advertised read-only: {listed:?}"
        );
        for id in [3, 4] {
            assert_eq!(
                by_id(&responses, id)["error"]["data"]["code"],
                "operation_not_allowed",
                "the read-only server refuses job calls"
            );
        }
        let _ = fs::remove_dir_all(&store);

        // Opt-in endpoint: submit runs locally, status reads,
        // cancel of the completed job is a safe no-op.
        let jobs_dir = temp_store("jobs-enabled");
        let _ = fs::remove_dir_all(&jobs_dir);
        let config = Config::parse(&args(&[
            "--root",
            &root,
            "--scene",
            "puerto.json",
            "--jobs",
            jobs_dir.to_str().expect("utf8 jobs dir"),
        ]))
        .expect("jobs-enabled configuration");
        let responses = run_session(
            &config,
            &lines(&[
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "0"}}}),
                json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
                call(3, "saiakera_job_submit", submit_args.clone()),
            ]),
        );
        let listed: Vec<&str> = by_id(&responses, 2)["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(
            crate::discovery::job_mcp_tool_names()
                .iter()
                .all(|name| listed.contains(name)),
            "the enabled endpoint advertises the job tools: {listed:?}"
        );
        let submitted = &by_id(&responses, 3)["result"]["structuredContent"];
        assert_eq!(submitted["job"]["state"], "complete", "{submitted}");
        assert_eq!(submitted["created"], true);
        let job_id = submitted["job"]["job_id"]
            .as_str()
            .expect("job id")
            .to_string();
        let handle: crate::jobs::ArtifactHandle =
            serde_json::from_value(submitted["handle"].clone()).expect("handle");
        let receipt: crate::jobs::PublishReceipt =
            serde_json::from_value(submitted["receipt"].clone()).expect("receipt");
        crate::jobs::verify_receipt(&receipt, &handle).expect("receipt matches handle");

        // Status-only grant over the same store: status reads,
        // submit and cancel are denied by the jobs store.
        let watcher = Config::parse(&args(&[
            "--root",
            &root,
            "--scene",
            "puerto.json",
            "--jobs",
            jobs_dir.to_str().expect("utf8 jobs dir"),
            "--job-actions=status",
        ]))
        .expect("status-only configuration");
        let responses = run_session(
            &watcher,
            &lines(&[
                call(1, "saiakera_job_status", json!({"job_id": job_id})),
                call(
                    2,
                    "saiakera_job_cancel",
                    json!({"job_id": job_id, "reason": "nope", "date": "2026-12-21"}),
                ),
                call(3, "saiakera_job_submit", submit_args),
            ]),
        );
        assert_eq!(
            by_id(&responses, 1)["result"]["structuredContent"]["state"],
            "complete",
            "status alone can read: {responses:?}"
        );
        for id in [2, 3] {
            assert_eq!(
                by_id(&responses, id)["error"]["data"]["code"],
                "permiso_denegado",
                "status alone can neither cancel nor submit"
            );
        }
        let _ = fs::remove_dir_all(&jobs_dir);
    }

    #[test]
    fn negociacion_diagnostico_y_fotograma_autorizado() {
        let store = temp_store("negocia");
        let config = test_config(store);
        let revision = scene_revision();
        assert_eq!(revision.len(), 64);
        let input = lines(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                   "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            call(
                3,
                "saiakera_diagnose",
                json!({"end_cm": 500, "base_revision": revision}),
            ),
            call(
                4,
                "saiakera_read_frame",
                json!({"surface": "scene", "frame": 72, "end_cm": 500, "base_revision": revision}),
            ),
            json!({"jsonrpc": "2.0", "id": 5, "method": "initialize",
                   "params": {"protocolVersion": "1999-01-01", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}),
        ]);
        let responses = run_session(&config, &input);
        assert_eq!(
            by_id(&responses, 1)["result"]["protocolVersion"],
            "2025-03-26"
        );
        assert_eq!(
            by_id(&responses, 1)["result"]["serverInfo"]["name"],
            "saiakera"
        );
        assert_eq!(
            by_id(&responses, 5)["result"]["protocolVersion"],
            PROTOCOL_VERSION
        );
        let tools = by_id(&responses, 2)["result"]["tools"]
            .as_array()
            .expect("tools");
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for expected in tool_names() {
            assert!(names.contains(&expected), "falta {expected} en {names:?}");
        }
        assert!(
            !names.iter().any(|n| is_forbidden_tool(n)),
            "prohibida en lista: {names:?}"
        );
        let diag = &by_id(&responses, 3)["result"]["structuredContent"];
        assert_eq!(diag["passed"], false);
        assert_eq!(diag["base_revision"], revision);
        assert_eq!(diag["first_failure"]["frame"], 72);
        assert_eq!(diag["first_failure"]["reason"], "occluded");
        assert_eq!(diag["first_failure"]["visible_px"], 8268);
        let frame = &by_id(&responses, 4)["result"];
        assert_eq!(frame["structuredContent"]["revision"], revision);
        assert_eq!(frame["structuredContent"]["media_type"], "image/jpeg");
        let data = frame["content"][0]["data"]
            .as_str()
            .expect("imagen en base64");
        assert_eq!(frame["content"][0]["mimeType"], "image/jpeg");
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(data)
            .expect("base64");
        let brief: Brief =
            serde_json::from_reader(fs::File::open(examples_root().join("puerto.json")).unwrap())
                .unwrap();
        assert_eq!(
            jpeg,
            render::jpeg(&brief.view(72, 500)).expect("jpeg still")
        );
        let _ = fs::remove_dir_all(&config.store);
    }

    #[test]
    fn errores_estructurados_ajeno_caducada_y_prohibida() {
        let store = temp_store("errores");
        let config = test_config(store.clone());
        let revision = scene_revision();
        let foreign_take = "a".repeat(64);
        let input = lines(&[
            call(
                11,
                "saiakera_diagnose",
                json!({"end_cm": 500, "base_revision": "0".repeat(64)}),
            ),
            call(
                12,
                "saiakera_repair",
                json!({"shot": "ZZZ", "candidate_ends_cm": [400, 500]}),
            ),
            call(13, "saiakera_accept", json!({})),
            call(14, "saiakera_open_take", json!({"take_id": foreign_take})),
            call(
                15,
                "saiakera_read_frame",
                json!({"surface": "film", "frame": 102, "base_revision": "0".repeat(64)}),
            ),
            call(16, "saiakera_hack", json!({})),
            call(
                17,
                "saiakera_repair",
                json!({"shot": "B", "candidate_ends_cm": [500], "ruta": "/etc/passwd"}),
            ),
        ]);
        let responses = run_session(&config, &input);
        let code = |id: i64| {
            by_id(&responses, id)["error"]["data"]["code"]
                .as_str()
                .expect("code")
                .to_string()
        };
        assert_eq!(code(11), "stale_revision");
        assert_eq!(code(12), film::UNKNOWN_REFERENCE);
        assert_eq!(code(13), OPERATION_NOT_ALLOWED);
        assert_eq!(code(14), takes::TAKE_NOT_FOUND);
        assert_eq!(code(15), "stale_revision");
        assert_eq!(code(16), UNKNOWN_TOOL);
        assert_eq!(code(17), INVALID_ARGUMENTS);
        for response in &responses {
            assert!(
                response["error"]["message"]
                    .as_str()
                    .is_some_and(|m| !m.is_empty())
            );
            assert!(response["error"]["code"].is_number());
        }
        // No error wrote to the store: the directory was not even created.
        let _ = revision;
        assert!(!store.exists(), "the surface must not create the store");
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn cancelacion_pipelinada_deja_el_servicio_utilizable() {
        let store = temp_store("cancela");
        let config = test_config(store);
        let ends: Vec<u16> = (400..424).collect();
        let input = lines(&[
            call(
                50,
                "saiakera_repair",
                json!({"shot": "B", "candidate_ends_cm": ends}),
            ),
            json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"requestId": 50}}),
            call(51, "saiakera_discover", json!({})),
            call(
                52,
                "saiakera_diagnose",
                json!({"end_cm": 500, "base_revision": scene_revision()}),
            ),
        ]);
        let responses = run_session(&config, &input);
        assert!(
            responses.iter().all(|r| r["id"] != 50),
            "the cancelled request gets no response: {responses:?}"
        );
        assert_eq!(
            by_id(&responses, 51)["result"]["structuredContent"]["schema"],
            "saiakera.mcp.discover.v1"
        );
        assert_eq!(
            by_id(&responses, 52)["result"]["structuredContent"]["first_failure"]["frame"],
            72
        );
        let _ = fs::remove_dir_all(&config.store);
    }

    #[test]
    fn fotograma_de_pelicula_sale_de_la_toma_seleccionada() {
        let store = temp_store("seleccionada");
        let film = film::load(
            &examples_root()
                .join("film-repara-libre.json")
                .to_string_lossy(),
        )
        .expect("fixed film");
        let repair = film.repair("B", &[400, 500, 550, 900]).expect("repair");
        assert_eq!(repair.status, "proposed");
        let patch = repair.patch.expect("parche propuesto");
        let accept = takes::accept(&film, &patch, "B", &[400, 500, 550, 900], &store)
            .expect("accept in the temporary store");
        assert!(accept.selected);
        let config = test_config(store.clone());
        let input = lines(&[
            call(
                21,
                "saiakera_read_frame",
                json!({"surface": "film", "frame": 102, "base_revision": accept.patched_revision}),
            ),
            call(
                22,
                "saiakera_read_frame",
                json!({"surface": "film", "frame": 102, "base_revision": film_revision()}),
            ),
            call(23, "saiakera_open_take", json!({"take_id": accept.take_id})),
        ]);
        let responses = run_session(&config, &input);
        let frame = &by_id(&responses, 21)["result"]["structuredContent"];
        assert_eq!(frame["camera_end_cm"], 500);
        assert_eq!(frame["selected_take_id"], accept.take_id.as_str());
        assert_eq!(frame["revision"], accept.patched_revision);
        assert_eq!(frame["shot"], "B");
        // With the original's revision it already expired: another take ruled.
        assert_eq!(
            by_id(&responses, 22)["error"]["data"]["code"],
            "stale_revision"
        );
        let open = &by_id(&responses, 23)["result"]["structuredContent"];
        assert_eq!(open["patched_revision"], accept.patched_revision);
        assert_eq!(open["check_matches"], true);
        let _ = fs::remove_dir_all(&store);
    }

    /// SAI-143: the clock-range tool reads the selected film's
    /// clock in one call with no image delivered, rejects stale,
    /// missing-revision, oversized and reversed ranges with their
    /// stable codes, never answers a pipelined-cancelled range,
    /// and leaves the legacy film `read_frame` image untouched in
    /// the same session. The fixed film is identity-mapped with
    /// shot B at origin 30, so montage 100 reads local 40/world 70.
    #[test]
    fn rango_de_reloj_sin_imagen_y_legado_intacto() {
        let store = temp_store("reloj");
        let config = test_config(store);
        let revision = film_revision();
        let input = lines(&[
            call(
                31,
                "saiakera_read_clock_range",
                json!({"start": 100, "end": 103, "base_revision": revision}),
            ),
            call(
                32,
                "saiakera_read_clock_range",
                json!({"start": 100, "end": 103, "base_revision": "0".repeat(64)}),
            ),
            call(
                33,
                "saiakera_read_clock_range",
                json!({"start": 100, "end": 103}),
            ),
            call(
                34,
                "saiakera_read_clock_range",
                json!({"start": 0, "end": 257, "base_revision": revision}),
            ),
            call(
                35,
                "saiakera_read_clock_range",
                json!({"start": 103, "end": 100, "base_revision": revision}),
            ),
            call(
                36,
                "saiakera_read_clock_range",
                json!({"start": 100, "end": 103, "base_revision": revision}),
            ),
            json!({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"requestId": 36}}),
            call(
                37,
                "saiakera_read_frame",
                json!({"surface": "film", "frame": 100, "base_revision": revision}),
            ),
            call(38, "saiakera_discover", json!({})),
        ]);
        let responses = run_session(&config, &input);
        let clock = &by_id(&responses, 31)["result"];
        let structured = &clock["structuredContent"];
        assert_eq!(structured["schema"], "saiakera.film.clock-range.v1");
        assert_eq!(structured["revision"], revision);
        assert_eq!(structured["selected_take_id"], Value::Null);
        assert_eq!(structured["start"], 100);
        assert_eq!(structured["end"], 103);
        assert_eq!(
            structured["rows"],
            json!([
                {"montage": 100, "shot": "B", "local": 40, "world": 70},
                {"montage": 101, "shot": "B", "local": 41, "world": 71},
                {"montage": 102, "shot": "B", "local": 42, "world": 72},
            ])
        );
        assert_eq!(structured["pauses"], json!([]));
        assert_eq!(
            clock["content"][0]["type"], "text",
            "the clock range delivers text only, no image: {clock}"
        );
        let code = |id: i64| {
            by_id(&responses, id)["error"]["data"]["code"]
                .as_str()
                .expect("code")
                .to_string()
        };
        assert_eq!(code(32), "stale_revision");
        assert_eq!(code(33), INVALID_ARGUMENTS);
        assert_eq!(code(34), film::FRAME_BUDGET_EXCEEDED);
        assert_eq!(code(35), film::INVALID_ARGUMENT);
        assert!(
            responses.iter().all(|r| r["id"] != 36),
            "a cancelled clock range gets no response: {responses:?}"
        );
        let frame = &by_id(&responses, 37)["result"];
        assert_eq!(frame["content"][0]["type"], "image");
        assert_eq!(frame["content"][0]["mimeType"], "image/jpeg");
        assert_eq!(frame["structuredContent"]["media_type"], "image/jpeg");
        assert_eq!(frame["structuredContent"]["world_frame"], 70);
        assert_eq!(frame["structuredContent"]["local_frame"], 40);
        assert_eq!(
            by_id(&responses, 38)["result"]["structuredContent"]["schema"],
            "saiakera.mcp.discover.v1"
        );
        let _ = fs::remove_dir_all(&config.store);
    }

    /// SAI-143 (AC5): with a take ruling in the store, the clock
    /// range resolves the effective selected revision — the
    /// patched take's, not the base film's — and the base revision
    /// is already stale for it, exactly as for `read_frame`.
    #[test]
    fn rango_de_reloj_sobre_la_toma_seleccionada() {
        let store = temp_store("reloj-seleccionada");
        let film = film::load(
            &examples_root()
                .join("film-repara-libre.json")
                .to_string_lossy(),
        )
        .expect("fixed film");
        let repair = film.repair("B", &[400, 500, 550, 900]).expect("repair");
        let patch = repair.patch.expect("parche propuesto");
        let accept = takes::accept(&film, &patch, "B", &[400, 500, 550, 900], &store)
            .expect("accept in the temporary store");
        assert!(accept.selected);
        assert_ne!(accept.patched_revision, film_revision());
        let config = test_config(store.clone());
        let input = lines(&[
            call(
                41,
                "saiakera_read_clock_range",
                json!({"start": 100, "end": 103, "base_revision": accept.patched_revision}),
            ),
            call(
                42,
                "saiakera_read_clock_range",
                json!({"start": 100, "end": 103, "base_revision": film_revision()}),
            ),
        ]);
        let responses = run_session(&config, &input);
        let structured = &by_id(&responses, 41)["result"]["structuredContent"];
        assert_eq!(structured["revision"], accept.patched_revision);
        assert_eq!(structured["selected_take_id"], accept.take_id.as_str());
        assert_eq!(
            structured["rows"],
            json!([
                {"montage": 100, "shot": "B", "local": 40, "world": 70},
                {"montage": 101, "shot": "B", "local": 41, "world": 71},
                {"montage": 102, "shot": "B", "local": 42, "world": 72},
            ])
        );
        assert_eq!(
            by_id(&responses, 42)["error"]["data"]["code"],
            "stale_revision",
            "the base film revision expired once the take ruled"
        );
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn parse_config_fija_el_proyecto_y_rechaza_escapes() {
        let root = examples_root().to_string_lossy().into_owned();
        let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let config = Config::parse(&args(&["--root", &root, "--scene", "puerto.json"]))
            .expect("valid configuration");
        assert_eq!(config.scene_label, "puerto.json");
        assert!(
            Config::parse(&args(&["--scene", "puerto.json"])).is_err(),
            "with no root there is no project"
        );
        assert!(
            Config::parse(&args(&["--root", &root, "--scene", "../fuera.json"])).is_err(),
            "escape outside the root"
        );
        assert!(
            Config::parse(&args(&["--root", &root, "--scene", "/etc/passwd"])).is_err(),
            "absolute host-client path"
        );
        assert!(
            Config::parse(&args(&["--root", &root])).is_err(),
            "scene or film is required"
        );
        assert!(
            Config::parse(&args(&["--root", &root, "--shell", "x"])).is_err(),
            "foreign option"
        );
    }

    /// SAI-048: a message over the cap is consumed whole and
    /// rejected before dispatch with the structured
    /// `message_too_large` error — the forbidden tool it names is
    /// never reached, no response carries its id, and the framing
    /// recovers at the next line. Discover publishes the limits.
    #[test]
    fn mensaje_sobre_el_tope_se_rechaza_antes_de_despachar() {
        let store = temp_store("sobretope");
        let config = test_config(store);
        let ping = |id: i64| {
            json!({"jsonrpc": "2.0", "id": id, "method": "ping", "params": {}}).to_string()
        };
        let huge = json!({"jsonrpc": "2.0", "id": 99, "method": "tools/call",
            "params": {"name": "saiakera_accept",
                       "arguments": {"pad": "a".repeat(MAX_MESSAGE_BYTES)}}})
        .to_string();
        assert!(huge.len() > MAX_MESSAGE_BYTES);
        let discover = call(3, "saiakera_discover", json!({})).to_string();
        let input = format!("{}\n{huge}\n{discover}\n{}\n", ping(1), ping(2));
        let responses = run_session(&config, &input);
        assert_eq!(by_id(&responses, 1)["result"], json!({}));
        let too_large = responses
            .iter()
            .find(|r| r["error"]["data"]["code"] == MESSAGE_TOO_LARGE)
            .expect("structured too-large error");
        assert_eq!(too_large["id"], Value::Null);
        assert_eq!(too_large["error"]["code"], -32602);
        assert!(
            responses.iter().all(|r| r["id"] != 99),
            "rejected before dispatch, never answered as accepted tool: {responses:?}"
        );
        assert_eq!(
            by_id(&responses, 2)["result"],
            json!({}),
            "framing recovers after the discarded line"
        );
        let limits = &by_id(&responses, 3)["result"]["structuredContent"]["limits"];
        assert_eq!(limits["max_message_bytes"], MAX_MESSAGE_BYTES);
        assert_eq!(limits["max_document_bytes"], MAX_DOCUMENT_BYTES);
        assert_eq!(limits["operation_budget_frames"], DEFAULT_OPERATION_BUDGET);
        assert_eq!(limits["message_too_large_code"], MESSAGE_TOO_LARGE);
        assert_eq!(limits["operation_cancelled_code"], "operation_cancelled");
        assert_eq!(
            limits["operation_budget_exceeded_code"],
            "operation_budget_exceeded"
        );
        let _ = fs::remove_dir_all(&config.store);
    }

    /// SAI-048 boundary: a message of exactly the cap dispatches; one
    /// byte over is rejected before dispatch and the session goes on.
    #[test]
    fn mensaje_en_el_tope_despacha_y_el_siguiente_no() {
        fn ping_sized(id: i64, total: usize) -> String {
            let base = json!({"jsonrpc": "2.0", "id": id, "method": "ping", "params": {"pad": ""}})
                .to_string();
            let pad = total - base.len();
            json!({"jsonrpc": "2.0", "id": id, "method": "ping",
                   "params": {"pad": "a".repeat(pad)}})
            .to_string()
        }
        let store = temp_store("entope");
        let config = test_config(store);
        let at = ping_sized(7, MAX_MESSAGE_BYTES);
        assert_eq!(at.len(), MAX_MESSAGE_BYTES);
        let over = ping_sized(8, MAX_MESSAGE_BYTES + 1);
        assert_eq!(over.len(), MAX_MESSAGE_BYTES + 1);
        let input = format!(
            "{at}\n{over}\n{}\n",
            json!({"jsonrpc": "2.0", "id": 9, "method": "ping", "params": {}})
        );
        let responses = run_session(&config, &input);
        assert_eq!(by_id(&responses, 7)["result"], json!({}));
        assert!(
            responses.iter().all(|r| r["id"] != 8),
            "one byte over never dispatches: {responses:?}"
        );
        let err = responses
            .iter()
            .find(|r| r["error"]["data"]["code"] == MESSAGE_TOO_LARGE)
            .expect("structured too-large error");
        assert_eq!(err["id"], Value::Null);
        assert_eq!(by_id(&responses, 9)["result"], json!({}));
        let _ = fs::remove_dir_all(&config.store);
    }

    /// SAI-064: cinematic mirrors run over the host-fixed pair
    /// and timeline; invalid arguments and core rejections keep
    /// the CLI codes, and an unconfigured host answers
    /// `not_configured` instead of inventing documents.
    #[test]
    fn cinematic_tools_read_only_over_fixed_documents() {
        let store = temp_store("cinematic");
        let config = cinematic_config(store.clone());
        let current = json!({"a": 1});
        let proposal =
            creative_proposal::propose(current.clone(), json!({"a": 2}), "test intent".to_string())
                .expect("proposal builds");
        let proposal_value = serde_json::to_value(&proposal).expect("proposal serializes");
        let stale_proposal = {
            let mut p = proposal.clone();
            p.after = json!({"a": 3});
            serde_json::to_value(&p).expect("stale proposal serializes")
        };
        let input = lines(&[
            call(1, "saiakera_cinematic_context", json!({})),
            call(
                2,
                "saiakera_cinematic_impact",
                json!({"target": "character:traveller"}),
            ),
            call(
                3,
                "saiakera_cinematic_impact",
                json!({"target": "traveller"}),
            ),
            call(
                4,
                "saiakera_cinematic_impact",
                json!({"target": "character:traveller", "scope": "bogus"}),
            ),
            call(5, "saiakera_cinematic_impact", json!({})),
            call(6, "saiakera_cinematic_continuity", json!({})),
            call(7, "saiakera_cinematic_compose_preview", json!({})),
            call(
                8,
                "saiakera_cinematic_preview_proposal",
                json!({"current": current, "proposal": proposal_value}),
            ),
            call(
                9,
                "saiakera_cinematic_preview_proposal",
                json!({"current": {"a": 99}, "proposal": stale_proposal}),
            ),
            call(
                10,
                "saiakera_cinematic_preview_proposal",
                json!({"current": current, "proposal": {"bogus": 1}}),
            ),
            call(11, "saiakera_discover", json!({})),
        ]);
        let responses = run_session(&config, &input);
        let context = &by_id(&responses, 1)["result"]["structuredContent"];
        assert_eq!(context["schema"], crate::cinematic_context::CONTEXT_SCHEMA);
        let impact = &by_id(&responses, 2)["result"]["structuredContent"];
        assert_eq!(impact["target"], "character:traveller");
        assert_eq!(
            by_id(&responses, 3)["error"]["data"]["code"],
            crate::cinematic_context::AMBIGUOUS_REFERENCE
        );
        assert_eq!(
            by_id(&responses, 4)["error"]["data"]["code"],
            crate::cinematic_context::INVALID_SCOPE
        );
        assert_eq!(
            by_id(&responses, 5)["error"]["data"]["code"],
            INVALID_ARGUMENTS
        );
        let continuity = &by_id(&responses, 6)["result"]["structuredContent"];
        assert_eq!(continuity["scope"], "declared_narrative_state");
        assert_eq!(continuity["visual_validation"], "not_run");
        assert!(continuity["diagnostics"].is_array());
        let composed = &by_id(&responses, 7)["result"]["structuredContent"];
        let ids: Vec<&str> = composed["scene"]["instances"]
            .as_array()
            .expect("instances")
            .iter()
            .filter_map(|i| i["id"].as_str())
            .collect();
        assert_eq!(ids, ["traveller", "rival", "column"]);
        assert_eq!(
            by_id(&responses, 8)["result"]["structuredContent"],
            json!({"a": 2})
        );
        assert_eq!(
            by_id(&responses, 9)["error"]["data"]["code"],
            creative_proposal::STALE_PROPOSAL
        );
        assert_eq!(
            by_id(&responses, 10)["error"]["data"]["code"],
            creative_proposal::INVALID_PROPOSAL
        );
        let discover = &by_id(&responses, 11)["result"]["structuredContent"];
        assert_eq!(discover["limits"], crate::discovery::limits_value());
        assert!(discover["schemas"]["cinematic_timeline"].is_object());
        assert!(discover["cinematic"]["catalog"]["revision"].is_string());
        assert!(!store.exists(), "read-only tools create nothing");

        // Same calls without host-fixed cinematic documents:
        // structured `not_configured`, never invented data.
        let plain = test_config(temp_store("cinematic-plain"));
        let input = lines(&[
            call(1, "saiakera_cinematic_context", json!({})),
            call(2, "saiakera_cinematic_continuity", json!({})),
        ]);
        let responses = run_session(&plain, &input);
        assert_eq!(
            by_id(&responses, 1)["error"]["data"]["code"],
            NOT_CONFIGURED
        );
        assert_eq!(
            by_id(&responses, 2)["error"]["data"]["code"],
            NOT_CONFIGURED
        );
        let _ = fs::remove_dir_all(&store);
        let _ = fs::remove_dir_all(&plain.store);
    }

    /// SAI-064: `--catalog`/`--composition`/`--timeline` resolve
    /// inside the root like every fixed document, and a
    /// cinematic-only host (no scene/film) still starts.
    #[test]
    fn parse_config_accepts_cinematic_documents_inside_root() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/examples/action-cinema");
        let root_text = root.to_str().expect("root is utf8").to_string();
        let config = Config::parse(&[
            "--root".to_string(),
            root_text.clone(),
            "--catalog".to_string(),
            "project.json".to_string(),
            "--composition".to_string(),
            "04-station-duel/solution.composition.json".to_string(),
            "--timeline".to_string(),
            "06-narrative-continuity/solution.json".to_string(),
        ])
        .expect("cinematic-only config parses");
        assert!(config.catalog.is_some());
        assert!(config.composition.is_some());
        assert!(config.timeline.is_some());
        // An escape attempt is refused at startup, before the
        // protocol opens.
        let escape = Config::parse(&[
            "--root".to_string(),
            root_text.clone(),
            "--catalog".to_string(),
            "../../../examples/puerto.json".to_string(),
            "--composition".to_string(),
            "04-station-duel/solution.composition.json".to_string(),
        ]);
        assert!(escape.is_err(), "catalog escape must be refused");
        // A catalog without its composition does not fix a project.
        let lonely = Config::parse(&[
            "--root".to_string(),
            root_text,
            "--catalog".to_string(),
            "project.json".to_string(),
        ]);
        assert!(lonely.is_err(), "catalog alone must not start");
    }

    /// SAI-048: a host-fixed document over the cap is rejected with
    /// `input_too_large` before parsing.
    #[test]
    fn documento_fijo_sobre_el_tope_se_rechaza() {
        let dir = temp_store("doc-tope");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grande.json");
        fs::write(&path, "this is not JSON and is larger than the test cap").unwrap();
        let err = read_document_bounded(&path, 8).unwrap_err();
        assert_eq!(err.code, INPUT_TOO_LARGE, "{err}");
        assert_eq!(MAX_DOCUMENT_BYTES, 16 * 1024 * 1024);
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-156 AC2: the compact compare projection of a
    /// synthetic seventeen-candidate report fits the 2 KiB
    /// domain cap, keeps every candidate id with its tuple
    /// facts, and a sixty-four-candidate report exceeds the
    /// cap the dispatcher enforces.
    #[test]
    fn receta_compare_compacto_cabe_y_los_tuples_conservan_los_hechos() {
        use crate::compare::{
            CandidateFact, CandidateOutcome, CompareReport, CompareStatus, CompareTotals, Goal,
            Pick,
        };
        use std::collections::BTreeMap;
        fn synthetic(candidates: usize) -> CompareReport {
            let mut outcomes = BTreeMap::new();
            for index in 0..candidates {
                let yaw = -150 + 5 * index as i32;
                let id = crate::compare::yaw_candidate_id(yaw);
                outcomes.insert(
                    id.clone(),
                    CandidateOutcome::Evaluated(CandidateFact {
                        id,
                        yaw_deg: yaw,
                        frames: Vec::new(),
                        bands: Vec::new(),
                        worst_frame: Some(19),
                        worst_fraction: 0.16066666666666668,
                        occluded_frames: 11,
                        measured_frames: 84,
                        clipped_frames: Vec::new(),
                        occluders: BTreeMap::new(),
                        satisfied_goals: vec![Goal::ShowTransit],
                        eligible: true,
                    }),
                );
            }
            CompareReport {
                schema: crate::compare::COMPARE_SCHEMA,
                status: CompareStatus::Review,
                revision: "r".repeat(64),
                subject: "sol".to_string(),
                seed: 7,
                goals: vec![Goal::ShowTransit, Goal::ClearSubject],
                limit: 2,
                claim: crate::compare::COMPARE_CLAIM,
                picks: vec![Pick {
                    id: "yaw+135".to_string(),
                    yaw_deg: 135,
                    goals: vec![Goal::ClearSubject],
                    reasons: vec!["satisfies:clear-subject".to_string()],
                    worst_frame: Some(0),
                    worst_fraction: 0.0,
                    reference: crate::compare::detail_handle("yaw+135", &"r".repeat(64)),
                }],
                deferred_goals: Vec::new(),
                candidates: outcomes,
                rejected: Vec::new(),
                gaps: Vec::new(),
                totals: CompareTotals {
                    candidates_requested: candidates,
                    candidates_evaluated: candidates,
                    candidates_failed: 0,
                    frames_per_candidate: 84,
                    view_checks: candidates * 84,
                    world_instants_resolved: 48,
                    preparations: 1,
                },
            }
        }
        let compact = compact_compare(&synthetic(17));
        let text = serde_json::to_string(&compact).expect("compact serializes");
        assert!(
            text.len() <= crate::discovery::RECIPE_COMPARE_COMPACT_MAX_BYTES,
            "{} bytes over the compact cap: {text}",
            text.len()
        );
        assert_eq!(compact["candidates"].as_object().expect("map").len(), 17);
        assert_eq!(
            compact["candidates"]["yaw-150"],
            json!([19, 0.1607, 11, 84, ["show-transit"], true])
        );
        assert_eq!(compact["picks"][0]["ref"], compact["picks"][0]["ref"]);
        let wide = compact_compare(&synthetic(64));
        assert!(
            serde_json::to_string(&wide).expect("wide serializes").len()
                > crate::discovery::RECIPE_COMPARE_COMPACT_MAX_BYTES,
            "a wide axis must exceed the cap the dispatcher denies"
        );
    }

    /// SAI-156 AC5/AC6: the text fallback is bounded and
    /// derived from the same structured content; program
    /// text keys are found anywhere in a recipe call.
    #[test]
    fn receta_texto_acotado_y_programa_rechazado() {
        let big = json!({"blob": "x".repeat(5000)});
        let text = bounded_text(&big);
        assert!(text.len() <= crate::discovery::RECIPE_TEXT_FALLBACK_MAX_BYTES + 16);
        assert!(text.contains("[truncated]"), "{text}");
        assert_eq!(
            program_text_key(&json!({"intent": {"scene": "orrery", "seed": "7"}})),
            None
        );
        assert_eq!(
            program_text_key(&json!({"intent": {"script": "run()"}})).as_deref(),
            Some("script")
        );
        // A parameter merely named "code" rides as a value
        // under `name`, never as a program-text key.
        assert_eq!(
            program_text_key(&json!({"orrery_plan": {"parameters": [{"name": "code"}]}})),
            None
        );
    }

    /// SAI-189: the k8s-service-lesson recipe plans the
    /// typed brief read-only (beats, cue endpoints, arrow
    /// endpoints, zero encodes) and refuses typed domain
    /// errors (ineligible Pod, stale revision, images) as
    /// envelope results with their stable codes.
    #[test]
    fn receta_k8s_lesson_plan_y_rechazos() {
        let config = test_config(temp_store("recipe-lesson"));
        let ctx = OperationContext::with_default_budget();
        let brief = serde_json::to_value(crate::lesson::sample_brief()).expect("brief serializes");
        let ok = config
            .run_recipe(
                &json!({"recipe_id": "k8s-service-lesson", "arguments": {"brief": brief}}),
                &ctx,
            )
            .expect("lesson door answers as a result");
        assert!(!ok.is_error, "{}", ok.structured);
        assert_eq!(ok.structured["ok"], true);
        let result = &ok.structured["result"];
        assert_eq!(result["schema"], crate::lesson::SCHEMA);
        assert_eq!(result["frames"], 1440);
        assert_eq!(result["fps"], json!([24, 1]));
        assert_eq!(
            result["cues"][0],
            json!(["cue-001", 0, 240, 0, 10000, true])
        );
        assert_eq!(result["cues"][2][1], 480);
        assert_eq!(result["implies_fan_out"], false);
        assert_eq!(result["guarantees_round_robin"], false);
        assert_eq!(result["counters"]["images_encoded"], 0);
        assert_eq!(ok.structured["internal"]["encodings"], 0);

        let mut ineligible = crate::lesson::sample_brief();
        ineligible.pods[0].eligible = false;
        let denied = config
            .run_recipe(
                &json!({
                    "recipe_id": "k8s-service-lesson",
                    "arguments": {"brief": serde_json::to_value(ineligible).expect("brief")},
                }),
                &ctx,
            )
            .expect("refusal is a result");
        assert!(denied.is_error);
        assert_eq!(
            denied.structured["error"]["code"],
            crate::lesson::POD_NOT_ELIGIBLE
        );

        let stale = config
            .run_recipe(
                &json!({
                    "recipe_id": "k8s-service-lesson",
                    "arguments": {"brief": brief, "expected_revision": "stale"},
                }),
                &ctx,
            )
            .expect("stale is a result");
        assert!(stale.is_error);
        assert_eq!(stale.structured["error"]["code"], STALE_REVISION);

        let images = config
            .run_recipe(
                &json!({
                    "recipe_id": "k8s-service-lesson",
                    "arguments": {"brief": brief, "images": 2},
                }),
                &ctx,
            )
            .expect("images refusal is a result");
        assert!(images.is_error);
        assert_eq!(images.structured["error"]["code"], "images_not_supported");
    }

    /// SAI-193: the cartoon-ink recipe evaluates the
    /// bounded typed settings over the canonical
    /// gradient fixture through the same
    /// `evaluate_toon_recipe` the library publishes — the
    /// envelope style delta is that oracle's, verbatim —
    /// and refuses typed (unknown recipe/look, shader or
    /// halftone capability, shader-text field, unbounded
    /// settings, images, stale revision) with no image
    /// attached.
    #[test]
    fn receta_toon_ink_delta_y_rechazos() {
        let config = test_config(temp_store("recipe-toon"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("toon door answers as a result")
        };
        let fixture = crate::toon::gradient_fixture(
            crate::toon::REFERENCE_WIDTH,
            crate::toon::REFERENCE_HEIGHT,
        );
        let (oracle, oracle_frame) = crate::toon::evaluate_toon_recipe(
            &fixture,
            &crate::toon::cartoon_ink_settings(),
            &["ink", "bands"],
            Vec::new(),
            0,
        )
        .expect("oracle evaluation");
        let ok = call(json!({
            "recipe_id": "toon-ink",
            "arguments": {"capabilities": ["ink", "bands"]},
        }));
        assert!(!ok.is_error, "{}", ok.structured);
        assert!(ok.image.is_none(), "no image travels on the transport");
        assert_eq!(ok.structured["ok"], true);
        assert_eq!(ok.structured["recipe_id"], "toon-ink");
        let result = &ok.structured["result"];
        assert_eq!(result["schema"], crate::toon::SCHEMA);
        assert_eq!(result["recipe"], crate::toon::RECIPE_ID);
        assert_eq!(result["look_id"], crate::toon::CARTOON_INK);
        assert_eq!(
            result["style_delta"],
            serde_json::to_value(&oracle.style_delta).expect("delta serializes"),
            "the envelope delta is evaluate_toon_recipe's own"
        );
        assert_eq!(
            result["capability_requirements"],
            serde_json::to_value(&oracle.capability_requirements).expect("capabilities serialize")
        );
        assert_eq!(result["settings_fingerprint"], oracle.settings_fingerprint);
        assert_eq!(result["simulation_steps"]["delta"], 0);
        assert_eq!(result["device_run"]["user_shader_text"], false);
        assert_eq!(result["device_run"]["status"], "not_run");
        assert_eq!(
            result["still_references"][0]["frame_digest"],
            oracle_frame.frame_digest()
        );
        assert_eq!(
            result["still_references"][0]["representation"],
            crate::toon::RECIPE_ID
        );
        assert_eq!(ok.structured["internal"]["encodings"], 0);
        assert_eq!(ok.structured["internal"]["images_encoded"], 0);
        assert!(
            !serde_json::to_string(&ok.structured)
                .expect("envelope serializes")
                .contains("data:image"),
            "no image bytes in the envelope"
        );

        // The cartoon-ink alias resolves to the same door
        // with the descriptor defaults.
        let aliased = call(json!({"recipe_id": "cartoon-ink", "arguments": {}}));
        assert!(!aliased.is_error, "{}", aliased.structured);
        assert_eq!(aliased.structured["recipe_id"], "toon-ink");
        assert_eq!(
            aliased.structured["result"]["settings_fingerprint"],
            oracle.settings_fingerprint
        );

        // Typed settings edits rotate the fingerprint and
        // the measured delta, still with zero new steps.
        let mut edited = crate::toon::cartoon_ink_settings();
        edited.ink_width_ref_px = 5;
        let edited_value = serde_json::to_value(&edited).expect("settings serialize");
        let edited_call = call(json!({
            "recipe_id": "toon-ink",
            "arguments": {"settings": edited_value, "capabilities": ["ink", "bands"]},
        }));
        assert!(!edited_call.is_error, "{}", edited_call.structured);
        let edited_result = &edited_call.structured["result"];
        assert_ne!(
            edited_result["settings_fingerprint"], oracle.settings_fingerprint,
            "a wider ink rotates the settings fingerprint"
        );
        assert!(
            edited_result["style_delta"]["ink_px"]
                .as_u64()
                .expect("ink_px")
                > result["style_delta"]["ink_px"].as_u64().expect("ink_px"),
            "a wider declared ink paints more ink pixels: {}",
            edited_result["style_delta"]
        );
        assert_eq!(edited_result["simulation_steps"]["delta"], 0);

        let denied = |arguments: Value| {
            let outcome = call(arguments);
            assert!(outcome.is_error, "{}", outcome.structured);
            outcome.structured["error"]["code"].clone()
        };
        assert_eq!(
            denied(json!({"recipe_id": "toon-bogus", "arguments": {}})),
            crate::discovery::UNKNOWN_RECIPE
        );
        let mut foreign_look = crate::toon::cartoon_ink_settings();
        foreign_look.look_id = "halftone-pop".to_string();
        assert_eq!(
            denied(json!({
                "recipe_id": "toon-ink",
                "arguments": {"settings": serde_json::to_value(foreign_look).expect("settings")},
            })),
            crate::toon::UNKNOWN_TOON_LOOK
        );
        assert_eq!(
            denied(json!({
                "recipe_id": "toon-ink",
                "arguments": {"capabilities": ["halftone"]},
            })),
            crate::toon::UNSUPPORTED_SETTING
        );
        let mut shader_settings =
            serde_json::to_value(crate::toon::cartoon_ink_settings()).expect("settings");
        shader_settings["shader_text"] = json!("void main() {}");
        assert_eq!(
            denied(json!({
                "recipe_id": "toon-ink",
                "arguments": {"settings": shader_settings},
            })),
            INVALID_ARGUMENTS
        );
        let mut unbounded = crate::toon::cartoon_ink_settings();
        unbounded.ink_width_ref_px = 99;
        assert_eq!(
            denied(json!({
                "recipe_id": "toon-ink",
                "arguments": {"settings": serde_json::to_value(unbounded).expect("settings")},
            })),
            crate::toon::INVALID_INK_WIDTH
        );
        assert_eq!(
            denied(json!({
                "recipe_id": "toon-ink",
                "arguments": {"images": 1},
            })),
            "images_not_supported"
        );
        assert_eq!(
            denied(json!({
                "recipe_id": "toon-ink",
                "arguments": {"expected_revision": "stale"},
            })),
            STALE_REVISION
        );
    }

    /// SAI-220 parity (finish-visibility): the recipe's
    /// `images` guard reads the published input shape
    /// (`integer`, must be 0), so the refusal code depends
    /// only on the requested count, never on its JSON
    /// representation: integer 0 proceeds, any nonzero
    /// integer refuses `images_not_supported` before
    /// measuring, and a non-integer `images` refuses
    /// `invalid_arguments` naming the field. Domain codes
    /// stay the finish module's own (SAI-192).
    #[test]
    fn receta_finish_visibility_imagenes_uniformes() {
        let config = test_config(temp_store("recipe-finish-parity"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(
                    &json!({"recipe_id": "finish-visibility", "arguments": arguments}),
                    &ctx,
                )
                .expect("finish door answers as a result")
        };
        let code = |arguments: Value| {
            let outcome = call(arguments);
            outcome.structured["error"]["code"]
                .as_str()
                .map(str::to_string)
        };
        let ok = call(json!({"finish_placements": ["front"]}));
        assert!(!ok.is_error, "{}", ok.structured);
        assert_eq!(ok.structured["result"]["finish_verdict"], "fail");
        assert!(ok.image.is_none(), "no image travels on the transport");
        for images in [json!(0), json!(-0)] {
            let ok = call(json!({"finish_placements": ["rear"], "images": images}));
            assert!(!ok.is_error, "images {images}: {}", ok.structured);
            assert_eq!(ok.structured["result"]["finish_verdict"], "pass");
        }
        for images in [json!(1), json!(2), json!(-1), json!(-7)] {
            assert_eq!(
                code(json!({"finish_placements": ["front"], "images": images})),
                Some("images_not_supported".to_string()),
                "images {images} refuses before measuring"
            );
        }
        for images in [json!(1.5), json!(0.0), json!("1"), json!(true), Value::Null] {
            let outcome = call(json!({"images": images}));
            assert!(outcome.is_error, "images {images}");
            assert_eq!(
                outcome.structured["error"]["code"], "invalid_arguments",
                "images {images}"
            );
            assert!(
                outcome.structured["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("images")),
                "images {images} names the field: {}",
                outcome.structured["error"]["message"]
            );
        }
        // Negative control: without the guard the same domain
        // refusals keep the finish module's codes.
        assert_eq!(
            code(json!({"finish_placements": ["rear"], "revision": ""})),
            Some("incomplete_finish_attribution".to_string())
        );
        assert_eq!(
            code(json!({"bogus": 1})),
            Some("invalid_arguments".to_string())
        );
    }

    /// SAI-156 AC3/AC5: an inspect before any recipe ran is
    /// a domain refusal (`no_retained_result`) carried as
    /// an envelope result, never a protocol error; unknown
    /// recipes and supplied program text refuse the same
    /// way, and a malformed top level stays protocol.
    #[test]
    fn receta_inspeccion_sin_retener_y_rechazos_de_dominio() {
        let config = test_config(temp_store("recipe-denials"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("recipe door answers as a result")
        };
        let inspect = call(json!({
            "recipe_id": "orrery-inspect",
            "arguments": {"ref": "sai-review-still/v1:0:abc"},
        }));
        assert!(inspect.is_error);
        assert_eq!(
            inspect.structured["error"]["code"],
            crate::discovery::NO_RETAINED_RESULT
        );
        let unknown = call(json!({"recipe_id": "orrery-bogus", "arguments": {}}));
        assert!(unknown.is_error);
        assert_eq!(
            unknown.structured["error"]["code"],
            crate::discovery::UNKNOWN_RECIPE
        );
        let script = call(json!({
            "recipe_id": "orrery-compare",
            "arguments": {"intent": {"scene": "orrery", "seed": "7"}, "script": "evil()"},
        }));
        assert!(script.is_error);
        assert_eq!(
            script.structured["error"]["code"],
            crate::discovery::PROGRAM_TEXT_NOT_ALLOWED
        );
        let foreign = call(json!({
            "recipe_id": "orrery-inspect",
            "arguments": {"ref": "not-a-reference"},
        }));
        assert_eq!(
            foreign.structured["error"]["code"],
            crate::discovery::FOREIGN_REFERENCE
        );
        let protocol = config.run_recipe(&json!({"arguments": {}}), &ctx);
        assert!(protocol.is_err(), "malformed top level stays protocol");
    }

    /// SAI-182: the `orrery-animatic` recipe publishes the
    /// validated range manifest (eight held ranges covering
    /// 0..84 exactly once, movie explicitly not encoded over
    /// this transport) with zero encodes; an unknown gap
    /// policy refuses as a typed domain result.
    #[test]
    fn receta_animatic_manifiesto_y_rechazo_tipado() {
        let config = test_config(temp_store("recipe-animatic"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("recipe door answers as a result")
        };
        let ok = call(json!({
            "recipe_id": "orrery-animatic",
            "arguments": {"intent": {"scene": "orrery", "seed": "7"}},
        }));
        assert!(
            !ok.is_error,
            "animatic manifest succeeds: {}",
            ok.text_override.unwrap_or_default()
        );
        let result = &ok.structured["result"];
        assert_eq!(result["schema"], "saiakera.animatic.v1");
        assert_eq!(result["artifact_kind"], "animatic");
        assert_eq!(result["certifies_continuous_action"], false);
        assert_eq!(result["movie"], "not_encoded_local_only");
        assert_eq!(result["total_source_frames"], 84);
        assert_eq!(result["output_frames"], 84);
        assert_eq!(result["distinct_source_stills"], 8);
        let ranges = result["ranges"].as_array().expect("ranges travel");
        assert_eq!(ranges.len(), 8);
        let expected: Vec<(u32, u32)> = vec![
            (0, 13),
            (13, 19),
            (19, 23),
            (23, 24),
            (24, 42),
            (42, 60),
            (60, 83),
            (83, 84),
        ];
        for (range, &(start, end)) in ranges.iter().zip(&expected) {
            assert_eq!(range["source"], json!([start, end]));
        }
        assert_eq!(ok.structured["internal"]["encodings"], 0);
        assert_eq!(ok.structured["internal"]["scene_renders"], 0);

        let bad = call(json!({
            "recipe_id": "orrery-animatic",
            "arguments": {
                "intent": {"scene": "orrery", "seed": "7"},
                "gap_policy": "smear",
            },
        }));
        assert!(bad.is_error);
        assert_eq!(bad.structured["error"]["code"], "invalid_animatic");
    }

    /// SAI-188: the `orrery-comic-pages` recipe publishes
    /// the bounded two-page layout (8 panels, explicit
    /// reading order, ordered transcript) with zero encodes
    /// and the export explicitly not attached over this
    /// transport; a dialogue line without a declared
    /// speaker refuses as a typed domain result.
    #[test]
    fn receta_comic_paginas_y_rechazo_tipado() {
        let config = test_config(temp_store("recipe-comic"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("recipe door answers as a result")
        };
        let ok = call(json!({
            "recipe_id": "orrery-comic-pages",
            "arguments": {"intent": {"scene": "orrery", "seed": "7"}},
        }));
        assert!(
            !ok.is_error,
            "comic layout succeeds: {}",
            ok.text_override.unwrap_or_default()
        );
        let result = &ok.structured["result"];
        assert_eq!(result["schema"], "saiakera.comic.v1");
        assert_eq!(result["export"], "not_attached_local_only");
        assert_eq!(result["certifies_source_shot"], false);
        assert_eq!(result["approves_take"], false);
        assert_eq!(result["reading_order"], json!([0, 1, 2, 3, 4, 5, 6, 7]));
        let pages = result["pages"].as_array().expect("pages travel");
        assert_eq!(pages.len(), 2, "two pages");
        for page in pages {
            assert_eq!(page["panels"].as_array().expect("panels").len(), 4);
            assert_eq!(page["gutters"].as_array().expect("gutters").len(), 2);
        }
        let transcript = result["transcript"].as_array().expect("transcript");
        assert_eq!(transcript.len(), 8);
        for (index, entry) in transcript.iter().enumerate() {
            assert_eq!(entry["reading_order"], index + 1);
        }
        assert_eq!(ok.structured["internal"]["encodings"], 0);
        assert_eq!(ok.structured["internal"]["pose_renders"], 0);
        assert_eq!(ok.structured["internal"]["still_renders"], 0);

        // Dialogue without a declared speaker refuses typed.
        let bad = call(json!({
            "recipe_id": "orrery-comic-pages",
            "arguments": {
                "intent": {"scene": "orrery", "seed": "7"},
                "dialogue": {"uno:occlusion-peak": "Espera, ¿qué es eso?"},
            },
        }));
        assert!(bad.is_error);
        assert_eq!(bad.structured["error"]["code"], "unknown_speaker");
    }

    /// SAI-191 AC1/AC2: the brief evade-and-fall invocation
    /// returns the descriptor facts and declared tolerances
    /// the SDK mirror expands (same descriptor, same
    /// resolved defaults), compact under the published cap
    /// with zero encoded images; program text, unexpected
    /// fields, unknown terms/settings and a stale expected
    /// revision refuse as domain results with stable codes
    /// and no project path in the recovery text.
    #[test]
    fn receta_evade_fall_brief_o_explicito_y_rechazos_de_dominio() {
        use crate::motion::evade_fall::{EvadeFallIntent, evade_fall_descriptor};
        let config = test_config(temp_store("recipe-evade-fall"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("recipe door answers as a result")
        };
        let brief = json!({
            "scene": "rooftop", "actor": "Lur", "action": "evade-and-fall",
            "camera": "bullet-time", "look": "wet-night", "duration": 6,
            "constraints": [
                "continuous-camera", "natural-body-motion", "visible-hands",
                "grounded-feet", "remain-grounded",
            ],
        });
        let outcome =
            call(json!({"recipe_id": "evade-and-fall", "arguments": {"intent": brief.clone()}}));
        assert!(!outcome.is_error, "{:?}", outcome.structured);
        assert!(outcome.image.is_none(), "zero encoded images");
        assert_eq!(outcome.structured["schema"], "saiakera.recipe-result.v1");
        assert_eq!(outcome.structured["recipe_id"], "evade-and-fall");
        assert_eq!(outcome.structured["internal"]["images_encoded"], 0);
        assert_eq!(outcome.structured["internal"]["encodings"], 0);
        assert_eq!(outcome.structured["internal"]["samples"], 0);
        let result = &outcome.structured["result"];
        let compact_len = serde_json::to_string(result).expect("serializes").len();
        assert!(
            compact_len <= crate::discovery::RECIPE_EVADE_COMPACT_MAX_BYTES,
            "compact domain JSON {compact_len} bytes over cap"
        );
        // The same facts the Rust descriptor declares and
        // the SDK mirror mirrors (fixture-cross-checked).
        let descriptor = evade_fall_descriptor();
        // String round-trip, as the SAI-169 fixture mirror:
        // f32 fields normalize to their shortest wire form.
        let descriptor_json: Value = serde_json::from_str(
            &serde_json::to_string(&descriptor).expect("descriptor text serializes"),
        )
        .expect("descriptor serializes");
        assert_eq!(result["recipe"], descriptor.recipe);
        assert_eq!(result["descriptor_version"], descriptor.version);
        assert_eq!(result["root"], descriptor_json["root"]);
        assert_eq!(result["environment"], descriptor_json["environment"]);
        assert_eq!(result["fps"], descriptor_json["fps"]);
        assert_eq!(result["local_frames"], descriptor_json["local_frames"]);
        assert_eq!(result["world_frames"], descriptor_json["world_frames"]);
        assert_eq!(result["hold"], descriptor_json["hold"]);
        assert_eq!(result["orbit"], descriptor_json["orbit"]);
        assert_eq!(result["tolerances"], descriptor_json["tolerances"]);
        assert_eq!(result["capabilities"], descriptor_json["capabilities"]);
        assert_eq!(
            result["rig_bone_count"],
            descriptor_json["rig_bones"]
                .as_array()
                .expect("bones")
                .len()
        );
        assert_eq!(
            result["rig_joint_count"],
            descriptor_json["rig_joints"]
                .as_array()
                .expect("joints")
                .len()
        );
        assert_eq!(result["hand_anchors"], descriptor_json["hand_anchors"]);
        assert_eq!(
            result["constraints"],
            json!(EvadeFallIntent::brief().constraints)
        );
        let beats: Vec<Value> = descriptor
            .beats
            .iter()
            .map(|beat| json!([beat.name, beat.world]))
            .collect();
        assert_eq!(result["beats"], json!(beats));
        assert_eq!(
            result["intent"]["actor_height_m"],
            descriptor.actor_height_m
        );
        assert_eq!(result["intent"]["impact_world_frame"], 48);
        assert_eq!(result["intent"]["outfit"], "long-jacket");
        assert_eq!(result["time_mapping"]["hold_local_frames"], 48);
        assert_eq!(result["time_mapping"]["consecutive_dodge_readings"], 49);
        assert_eq!(result["anchor_support"]["planar_mapping"], "absent");
        assert_eq!(
            result["anchor_support"]["skin_deformation"],
            "unsupported_rigid_part_pose_mapping_only"
        );

        // The explicit form resolves to the same compact facts.
        let explicit = call(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {"impactWorldFrame": 52, "expected_revision": crate::discovery::BUILD_REVISION},
        }));
        assert!(!explicit.is_error, "{:?}", explicit.structured);
        assert_eq!(
            explicit.structured["result"]["intent"]["impact_world_frame"],
            52
        );
        assert_eq!(
            explicit.structured["result"]["tolerances"],
            outcome.structured["result"]["tolerances"]
        );

        // Domain refusals: stable codes, tool-result channel.
        let refusal = |arguments: Value| {
            let refused = call(arguments);
            assert!(refused.is_error, "{:?}", refused.structured);
            (
                refused.structured["error"]["code"]
                    .as_str()
                    .expect("code")
                    .to_string(),
                refused.structured["error"]["next_action"]
                    .as_str()
                    .expect("next_action")
                    .to_string(),
            )
        };
        let (code, next_action) = refusal(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {"intent": brief.clone(), "script": "evil()"},
        }));
        assert_eq!(code, crate::discovery::PROGRAM_TEXT_NOT_ALLOWED);
        assert!(!next_action.contains('/'), "no project path: {next_action}");

        let (code, _) = refusal(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {"intent": brief.clone(), "bogus": 1},
        }));
        assert_eq!(code, INVALID_ARGUMENTS);

        let mut unknown_term = brief.clone();
        unknown_term["camera"] = json!("orbit-rise");
        let (code, _) = refusal(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {"intent": unknown_term},
        }));
        assert_eq!(code, "unsupported_evade_fall_term");

        let mut bad_setting = brief.clone();
        bad_setting["duration"] = json!(7);
        let (code, _) = refusal(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {"intent": bad_setting},
        }));
        assert_eq!(code, "unsupported_evade_fall_setting");

        let (code, _) = refusal(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {
                "intent": {"scene": "rooftop"},
                "expected_revision": "stale-revision",
            },
        }));
        assert_eq!(code, STALE_REVISION);

        let (code, _) = refusal(json!({
            "recipe_id": "evade-and-fall",
            "arguments": {"intent": {"scene": "rooftop"}, "images": 1},
        }));
        assert_eq!(code, "images_not_supported");
    }

    /// SAI-183: one whole-character call poses a beat and
    /// swaps the expression as data — hand anchors match
    /// the Rust evaluation exactly and do not move with
    /// the expression — compact under the published cap
    /// with zero encodings; per-joint arguments, unknown
    /// beats/expressions, out-of-range frames, stale
    /// revisions and nonzero images refuse with stable
    /// codes and no project path in the recovery text.
    #[test]
    fn receta_character2d_pose_swap_y_rechazos_de_dominio() {
        let config = test_config(temp_store("recipe-character2d"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("recipe door answers as a result")
        };
        let outcome = call(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"beat": "evasive", "expression_id": "smile"},
        }));
        assert!(!outcome.is_error, "{:?}", outcome.structured);
        assert!(outcome.image.is_none(), "zero encoded images");
        assert_eq!(outcome.structured["recipe_id"], "pose-2d-character");
        assert_eq!(outcome.structured["internal"]["encodings"], 0);
        assert_eq!(outcome.structured["internal"]["images_encoded"], 0);
        let result = &outcome.structured["result"];
        let compact_len = serde_json::to_string(result).expect("serializes").len();
        assert!(
            compact_len <= crate::discovery::RECIPE_CHARACTER2D_COMPACT_MAX_BYTES,
            "compact domain JSON {compact_len} bytes over cap"
        );
        assert_eq!(result["schema"], crate::character2d::SCHEMA);
        assert_eq!(result["actor_id"], "Mira");
        assert_eq!(result["beat"], "evasive");
        assert_eq!(result["expression"], "smile");
        assert_eq!(result["contact"], crate::character2d::CONTACT_CLAIM);
        assert_eq!(result["counters"]["encodings"], 0);
        // The compact anchors are the Rust evaluation's
        // anchors at the same beat and expression.
        let recipe = crate::character2d::installed_recipe(
            1.0,
            crate::character2d::INSTALLED_POSITION,
            crate::character2d::INSTALLED_CANVAS,
        );
        let expected = recipe.evaluate(32, Some("smile")).unwrap();
        let anchors = result["hand_anchors"].as_array().expect("anchors travel");
        assert_eq!(anchors.len(), 2);
        for (got, want) in anchors.iter().zip(&expected.hand_anchors) {
            assert_eq!(got["anchor_id"], want.anchor_id);
            assert_eq!(got["part_id"], want.part_id);
            assert!((got["at"][0].as_f64().unwrap() - want.world[0]).abs() < 1e-9);
            assert!((got["at"][1].as_f64().unwrap() - want.world[1]).abs() < 1e-9);
        }
        // Expression swap through the door: anchors equal.
        let swapped = call(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"beat": "evasive", "expression_id": "neutral"},
        }));
        assert_eq!(
            swapped.structured["result"]["hand_anchors"], result["hand_anchors"],
            "hand anchors do not move when the expression changes"
        );
        assert_eq!(swapped.structured["result"]["parts"], result["parts"]);

        let refusal = |arguments: Value| {
            let refused = call(arguments);
            assert!(refused.is_error, "{:?}", refused.structured);
            (
                refused.structured["error"]["code"]
                    .as_str()
                    .expect("refusal code")
                    .to_string(),
                refused.structured["error"]["next_action"]
                    .as_str()
                    .expect("refusal repair")
                    .to_string(),
            )
        };
        // No per-joint calls from the model: a joint
        // argument is not in the typed contract.
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"joint": "elbow-l", "angle_deg": 40},
        }));
        assert_eq!(code, INVALID_ARGUMENTS);
        // The bare `expression` key stays reserved by the
        // program-text guard (hence `expression_id` above).
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"expression": "smile"},
        }));
        assert_eq!(code, crate::discovery::PROGRAM_TEXT_NOT_ALLOWED);
        let (code, next) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"beat": "somersault"},
        }));
        assert_eq!(code, crate::character2d::UNKNOWN_BEAT);
        assert!(next.contains("evasive"), "repair names the beats: {next}");
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"expression_id": "grumpy"},
        }));
        assert_eq!(code, crate::character2d::UNKNOWN_EXPRESSION);
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"frame": 48},
        }));
        assert_eq!(code, crate::character2d::FRAME_OUT_OF_RANGE);
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"scale": 0},
        }));
        assert_eq!(code, crate::character2d::INVALID_CHARACTER_RECIPE);
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"expected_revision": "stale-revision"},
        }));
        assert_eq!(code, STALE_REVISION);
        let (code, _) = refusal(json!({
            "recipe_id": "pose-2d-character",
            "arguments": {"images": 1},
        }));
        assert_eq!(code, "images_not_supported");
    }

    /// SAI-184 door: one typed call samples one output
    /// frame of the installed twos-and-threes schedule
    /// (F27 exposes drawing-13 on threes with the pivot
    /// squash applied, camera and background advanced),
    /// compact under the published cap with zero
    /// encodings, host launches and remote opens; a
    /// per-frame host argument, out-of-range frames,
    /// stale revisions and nonzero images refuse with
    /// stable codes.
    #[test]
    fn receta_drawing_holds_frame_y_rechazos_de_dominio() {
        let config = test_config(temp_store("recipe-drawing-holds"));
        let ctx = OperationContext::with_default_budget();
        let call = |arguments: Value| {
            config
                .run_recipe(&arguments, &ctx)
                .expect("recipe door answers as a result")
        };
        let outcome = call(json!({
            "recipe_id": "hold-drawings",
            "arguments": {"frame": 27},
        }));
        assert!(!outcome.is_error, "{:?}", outcome.structured);
        assert!(outcome.image.is_none(), "zero encoded images");
        assert_eq!(outcome.structured["recipe_id"], "hold-drawings");
        assert_eq!(outcome.structured["internal"]["encodings"], 0);
        assert_eq!(outcome.structured["internal"]["host_launches"], 0);
        assert_eq!(outcome.structured["internal"]["remote_resources_opened"], 0);
        assert_eq!(outcome.structured["internal"]["images_encoded"], 0);
        let result = &outcome.structured["result"];
        let compact_len = serde_json::to_string(result).expect("serializes").len();
        assert!(
            compact_len <= crate::discovery::RECIPE_DRAWING_HOLDS_COMPACT_MAX_BYTES,
            "compact domain JSON {compact_len} bytes over cap"
        );
        assert_eq!(result["schema"], crate::drawing_holds::SCHEMA);
        assert_eq!(result["frame"], 27);
        assert_eq!(result["drawing_id"], "drawing-13");
        assert_eq!(result["drawing_index"], 13);
        assert_eq!(result["slice_id"], "slice-13");
        assert_eq!(result["exposure"]["start_frame"], 27);
        assert_eq!(result["exposure"]["hold_frames"], 3);
        assert_eq!(result["squash"]["applied"], true);
        assert_eq!(result["counters"]["unique_drawings"], 20);
        assert_eq!(result["counters"]["outputs"], 48);
        assert_eq!(result["counters"]["host_launches"], 0);
        assert_eq!(result["counters"]["remote_resources_opened"], 0);
        assert_eq!(result["schedule"].as_array().expect("schedule").len(), 20);
        // The compact sample is the Rust sample at F27.
        let planned = crate::drawing_holds::plan(&crate::drawing_holds::installed_recipe())
            .expect("installed recipe plans");
        let expected = planned.sample(27).unwrap();
        assert_eq!(
            result["camera_position_px"][0].as_f64().unwrap(),
            expected.camera_position_px[0]
        );

        let refusal = |arguments: Value| {
            let refused = call(arguments);
            assert!(refused.is_error, "{:?}", refused.structured);
            refused.structured["error"]["code"]
                .as_str()
                .expect("refusal code")
                .to_string()
        };
        // No per-frame host launch argument exists.
        assert_eq!(
            refusal(json!({
                "recipe_id": "hold-drawings",
                "arguments": {"frame": 27, "host": "launch-per-frame"},
            })),
            INVALID_ARGUMENTS
        );
        assert_eq!(
            refusal(json!({
                "recipe_id": "hold-drawings",
                "arguments": {"frame": 48},
            })),
            crate::drawing_holds::FRAME_OUT_OF_RANGE
        );
        assert_eq!(
            refusal(json!({
                "recipe_id": "hold-drawings",
                "arguments": {"expected_revision": "stale-revision"},
            })),
            STALE_REVISION
        );
        assert_eq!(
            refusal(json!({
                "recipe_id": "hold-drawings",
                "arguments": {"images": 1},
            })),
            "images_not_supported"
        );
    }
}
