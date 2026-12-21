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
//! ordered loop (declared limit, unchanged). `saiakera_discover`
//! publishes these limits under `limits`.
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
//! render backends are the local ones of `crate::jobs`.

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
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            let (flag, inline) = match arg.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value)),
                _ => (arg.as_str(), None),
            };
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
        if scene.is_none() && film.is_none() && timeline.is_none() && !cinematic_pair {
            return Err(
                "mcp requires at least --scene, --film, --timeline, or --catalog with --composition fixed by the host"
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
        };
        config.validate_startup()?;
        Ok(config)
    }

    /// Loads and validates what is fixed once at startup; each request reads documents again, so a revision changed on disk is detected
    /// as `stale_revision` against the one the client indicated.
    fn validate_startup(&self) -> Result<(), Box<dyn Error>> {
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
        let input = crate::jobs::RenderInput {
            frame: args.frame,
            count: args.count,
            fps: args.fps,
            end_cm: args.end_cm,
        };
        let digest = crate::jobs::input_digest(&input);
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

/// Arguments of `saiakera_discover` (SAI-144): with no
/// arguments the legacy full discovery is returned unchanged;
/// `topic` asks for the compact shortlist, `describe` for one
/// operation's machine-readable card, and
/// `expected_cache_key` guards a cached answer against a
/// changed build, schema, grant or feature set.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverArgs {
    /// Compact topic query (at most five results, 2048 bytes).
    topic: Option<String>,
    /// Canonical or legacy operation name to describe.
    describe: Option<String>,
    /// Cache key captured from an earlier discovery answer.
    expected_cache_key: Option<String>,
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
}

impl ToolOutcome {
    fn text(structured: Value) -> Self {
        Self {
            structured,
            image: None,
        }
    }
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
        if let Ok(brief) = self.load_scene() {
            revisions.push(brief.revision());
        }
        if let Ok(film) = self.load_film()
            && let Ok((effective, _)) = self.effective_film(&film)
        {
            revisions.push(effective.revision());
        }
        if let Ok(catalog) = self.load_catalog(&ctx) {
            revisions.push(crate::cinematic_context::catalog_revision(&catalog));
        }
        if let Ok(composition) = self.load_composition(&ctx) {
            revisions.push(crate::cinematic_context::composition_revision(&composition));
        }
        crate::discovery::DiscoveryGrant {
            mcp_feature: true,
            scene_fixed: self.scene.is_some(),
            film_fixed: self.film.is_some(),
            cinematic_pair_fixed: self.catalog.is_some() && self.composition.is_some(),
            timeline_fixed: self.timeline.is_some(),
            features: crate::discovery::enabled_features(),
            scene_fields: Vec::new(),
            document_revisions: revisions,
        }
    }

    /// Discovery: fixed project, revisions and schemas, with no host paths beyond the relative names it fixed itself.
    /// SAI-144: with `topic` or `describe` arguments the answer
    /// is the compact card instead; a stale
    /// `expected_cache_key` is rejected before either form.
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
        let mut out = json!({
            "schema": "saiakera.mcp.discover.v1",
            "server": {"name": "saiakera", "version": env!("CARGO_PKG_VERSION")},
            "protocol": {
                "supported": SUPPORTED_VERSIONS,
                "default": PROTOCOL_VERSION,
            },
            "tools": tool_names(),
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
/// endpoint (`jobs_enabled`); the read-only server therefore
/// advertises exactly the registry's read-only tools.
fn tools_list(jobs_enabled: bool) -> Value {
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
                        "expected_cache_key": {"type": "string"},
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
                _ => object(json!({}), &[]),
            };
            tool_def(tool.name, tool.description, tool.read_only, schema)
        })
        .collect();
    let mut tools = tools;
    if jobs_enabled {
        for tool in crate::discovery::JOB_MCP_TOOLS {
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
            let text = serde_json::to_string(&outcome.structured).map_err(|e| {
                DomainError::new(
                    INTERNAL_ERROR,
                    format!("No se pudo serializar el resultado: {e}"),
                )
            })?;
            json!([{"type": "text", "text": text}])
        }
    };
    Ok(json!({
        "content": content,
        "structuredContent": outcome.structured,
        "isError": false,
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
/// dispatch is neither computed nor answered. Cancellation mid-computation does not interrupt the compute in this increment (declared);
/// the service stays usable afterwards. Since SAI-048 the drained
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
        "tools/list" => Ok(json!({"tools": tools_list(config.jobs.is_some())})),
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
        let listed = tools_list(false);
        let names: Vec<&str> = listed
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(names, crate::discovery::mcp_tool_names());
        assert_eq!(names, tool_names());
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
}
