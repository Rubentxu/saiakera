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
//! The film frame comes from the effectively selected assembly (the original or the store's selected take),
//! never from a path. Its view replicates `Film::view_of` with the public API, as `guide::film_view` does;
//! the scene one is `Brief::view`, the same as `still`'s.

use crate::diagnose::{self, DiagnoseError};
use crate::film::{self, Film, FilmError, FilmPatch, Placement};
use crate::planner::{Brief, Patch};
use crate::render;
use crate::scene::{H, Layout, View, W};
use crate::takes::{self, TakesError};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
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
            INVALID_ARGUMENTS => -32602,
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
    /// Reads `--root DIR --scene REL --film REL --store DIR`, fixes the project and validates documents at startup (an invalid startup does not open
    /// the protocol: the error goes to stderr by the usual CLI route).
    pub fn parse(args: &[String]) -> Result<Self, Box<dyn Error>> {
        let mut root: Option<String> = None;
        let mut scene: Option<String> = None;
        let mut film: Option<String> = None;
        let mut store: Option<String> = None;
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
        if scene.is_none() && film.is_none() {
            return Err("mcp requires at least --scene or --film fixed by the host".into());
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
        let store_path = match &store {
            Some(path) if Path::new(path).is_absolute() => PathBuf::from(path),
            Some(path) => root.join(path),
            None => root.join(".saiakera-takes"),
        };
        let config = Self {
            root,
            scene: scene_path,
            scene_label,
            film: film_path,
            film_label,
            store: store_path,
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
        Ok(())
    }

    fn load_scene(&self) -> Result<Brief, DomainError> {
        let path = self
            .scene
            .as_ref()
            .ok_or_else(|| DomainError::not_configured("a scene (--scene)"))?;
        let raw = fs::read(path).map_err(|e| {
            DomainError::new(
                diagnose::INVALID_SCENE,
                format!("Cannot read the fixed scene: {e}"),
            )
        })?;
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

/// JSON schemas of the project documents, the same `saiakera schema` publishes on the CLI (capability discovery).
fn schemas() -> Value {
    json!({
        "brief": schemars::schema_for!(Brief),
        "patch": schemars::schema_for!(Patch),
        "diagnose": schemars::schema_for!(diagnose::Report),
        "diagnose_error": schemars::schema_for!(diagnose::ErrorResponse),
        "film": schemars::schema_for!(Film),
        "film_patch": schemars::schema_for!(FilmPatch),
        "repair_report": schemars::schema_for!(film::RepairReport),
        "check_report": schemars::schema_for!(film::CheckReport),
        "take": schemars::schema_for!(takes::TakeRecord),
        "selection": schemars::schema_for!(takes::Selection),
        "takes_report": schemars::schema_for!(takes::TakesReport),
        "selection_report": schemars::schema_for!(takes::SelectionReport),
    })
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
    /// Discovery: fixed project, revisions and schemas, with no host paths beyond the relative names it fixed itself.
    fn discover(&self) -> Result<Value, DomainError> {
        let mut out = json!({
            "schema": "saiakera.mcp.discover.v1",
            "server": {"name": "saiakera", "version": env!("CARGO_PKG_VERSION")},
            "protocol": {
                "supported": SUPPORTED_VERSIONS,
                "default": PROTOCOL_VERSION,
            },
            "tools": tool_names(),
            "schemas": schemas(),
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
        Ok(out)
    }

    /// CLI `diagnose` over the fixed scene: verdict, first failure and, if requested, the queried frame. The proposal travels as
    /// data (`end_cm` + `base_revision`), never as a path.
    fn diagnose(&self, arguments: &Value) -> Result<Value, DomainError> {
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
        let opts = diagnose::Options {
            scene: self.scene_label.clone(),
            patch: None,
            frame: args.frame,
            subject: None,
        };
        let report = diagnose::report_with(&brief, &opts, patch.as_ref())?;
        value_of(&report, "el informe")
    }

    /// CLI `film` over the effectively selected assembly.
    fn film_report(&self) -> Result<Value, DomainError> {
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        let report = effective.report()?;
        value_of(&report, "el informe")
    }

    /// CLI `repair`: computed proposal, never written.
    fn repair(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: RepairArgs = args_of(arguments)?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        if let Some(revision) = &args.base_revision
            && *revision != effective.revision()
        {
            return Err(DomainError::stale(
                "The indicated revision is not the selected assembly's; ask saiakera_discover",
            ));
        }
        let report = effective.repair(&args.shot, &args.candidate_ends_cm)?;
        value_of(&report, "el informe")
    }

    /// CLI `check-film`: independent verification, writing nothing.
    fn check_film(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: CheckFilmArgs = args_of(arguments)?;
        let patch: FilmPatch = serde_json::from_value(args.patch.clone()).map_err(|e| {
            DomainError::new(
                film::INVALID_PATCH,
                format!("The patch is not a repair patch: {e}"),
            )
        })?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        let report = effective.check_film_patch(&patch, &args.shot, &args.candidate_ends_cm)?;
        value_of(&report, "el informe")
    }

    /// CLI `takes` in read mode; the store path is replaced by its visible name, with no host path.
    fn list_takes(&self) -> Result<Value, DomainError> {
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

    /// Authorized frame: in scene, the CLI's `still` (with proposal validated as in `still`, even if it does not pass); in film, the
    /// selected assembly's frame, requiring its current revision.
    fn read_frame(&self, arguments: &Value) -> Result<ToolOutcome, DomainError> {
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
            self.read_scene_frame(&args)
        } else {
            self.read_film_frame(&args)
        }
    }

    fn read_scene_frame(&self, args: &ReadFrameArgs) -> Result<ToolOutcome, DomainError> {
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
        let jpeg = render::jpeg(&brief.view(frame, end_cm)).map_err(|e| {
            DomainError::new(
                INTERNAL_ERROR,
                format!("No se pudo renderizar el fotograma: {e}"),
            )
        })?;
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

    fn read_film_frame(&self, args: &ReadFrameArgs) -> Result<ToolOutcome, DomainError> {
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
        let jpeg = render::jpeg(&film_view(&effective, &placement)).map_err(|e| {
            DomainError::new(
                INTERNAL_ERROR,
                format!("No se pudo renderizar el fotograma: {e}"),
            )
        })?;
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

/// Names of served tools, in `tools/list` order.
fn tool_names() -> Vec<&'static str> {
    vec![
        "saiakera_discover",
        "saiakera_diagnose",
        "saiakera_film_report",
        "saiakera_repair",
        "saiakera_check_film",
        "saiakera_list_takes",
        "saiakera_open_take",
        "saiakera_read_frame",
    ]
}

fn tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {"readOnlyHint": true, "destructiveHint": false},
    })
}

/// The list the client sees when negotiating: read-only, proposal, verification and the authorized frame; nothing that writes or sends.
fn tools_list() -> Value {
    let object = |properties: Value, required: &[&str]| {
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    };
    let u16_array = json!({"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 65535}, "maxItems": 24});
    json!([
        tool_def(
            "saiakera_discover",
            "Discover the project fixed by the host: scene and film, their revisions, the selected take and the saiakera schema schemas. Read-only.",
            object(json!({}), &[])
        ),
        tool_def(
            "saiakera_diagnose",
            "Compact diagnosis of the fixed scene (mirror of diagnose): verdict, first failure and queried frame. With end_cm and base_revision it evaluates the proposal like the CLI patch.",
            object(
                json!({
                    "shot": {"type": "string"},
                    "end_cm": {"type": "integer", "minimum": 0, "maximum": 900},
                    "base_revision": {"type": "string"},
                    "frame": {"type": "integer", "minimum": 0, "maximum": 65535},
                }),
                &[]
            )
        ),
        tool_def(
            "saiakera_film_report",
            "Report of the effectively selected assembly (mirror of film): shots, cuts and verdict with its first failure. Read-only.",
            object(json!({}), &[])
        ),
        tool_def(
            "saiakera_repair",
            "Proposes a camera repair for a shot (mirror of repair): returns candidates and proposed patch without writing the film.",
            object(
                json!({
                    "shot": {"type": "string"},
                    "candidate_ends_cm": u16_array,
                    "base_revision": {"type": "string"},
                }),
                &["shot", "candidate_ends_cm"]
            )
        ),
        tool_def(
            "saiakera_check_film",
            "Verifies a repair patch (mirror of check-film) via the independent route, writing nothing. The patch travels as data.",
            object(
                json!({
                    "patch": {"type": "object"},
                    "shot": {"type": "string"},
                    "candidate_ends_cm": u16_array,
                }),
                &["patch", "shot", "candidate_ends_cm"]
            )
        ),
        tool_def(
            "saiakera_list_takes",
            "Lists the fixed store's takes and which is selected (mirror of takes). Read-only.",
            object(json!({}), &[])
        ),
        tool_def(
            "saiakera_open_take",
            "Reopens a take by its identifier (mirror of open-take): rebuilds the assembly and rechecks what was saved on acceptance. Read-only.",
            object(json!({"take_id": {"type": "string"}}), &["take_id"])
        ),
        tool_def(
            "saiakera_read_frame",
            "Reads the authorized frame as a JPEG image: in scene, the CLI still; in film, a frame of the selected assembly (original or take), requiring its current revision. Never accepts paths.",
            object(
                json!({
                    "surface": {"type": "string", "enum": ["scene", "film"]},
                    "frame": {"type": "integer", "minimum": 0},
                    "end_cm": {"type": "integer", "minimum": 0, "maximum": 900},
                    "base_revision": {"type": "string"},
                }),
                &["frame"]
            )
        ),
    ])
}

/// Dispatches `tools/call`: our tools, explicit rejection of forbidden ones and structured error for any other name.
fn call_tool(config: &Config, name: &str, arguments: &Value) -> Result<ToolOutcome, DomainError> {
    let outcome = match name {
        "saiakera_discover" => ToolOutcome::text(config.discover()?),
        "saiakera_diagnose" => ToolOutcome::text(config.diagnose(arguments)?),
        "saiakera_film_report" => ToolOutcome::text(config.film_report()?),
        "saiakera_repair" => ToolOutcome::text(config.repair(arguments)?),
        "saiakera_check_film" => ToolOutcome::text(config.check_film(arguments)?),
        "saiakera_list_takes" => ToolOutcome::text(config.list_takes()?),
        "saiakera_open_take" => ToolOutcome::text(config.open_take(arguments)?),
        "saiakera_read_frame" => config.read_frame(arguments)?,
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

/// Drains without blocking the complete lines already in the stdin buffer: cancellations register immediately (also valid for requests still
/// queued) and the rest passes to the queue in order. This makes cancellation cooperative between messages: a request cancelled before
/// dispatch is neither computed nor answered. Cancellation mid-computation does not interrupt the compute in this increment (declared);
/// the service stays usable afterwards.
fn drain_buffered<R: Read>(
    reader: &mut BufReader<R>,
    pending: &mut VecDeque<String>,
    cancelled: &mut HashSet<String>,
) {
    loop {
        if !reader.buffer().contains(&b'\n') {
            return;
        }
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                if let Some(key) = cancel_key(&line) {
                    cancelled.insert(key);
                } else {
                    pending.push_back(line);
                }
            }
        }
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
        "tools/list" => Ok(json!({"tools": tools_list()})),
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
                call_tool(config, name, &arguments).and_then(tool_result)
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

/// Main loop over given in/out: reads messages by lines, drains buffered cancellations before dispatching and writes only JSON-RPC to stdout.
pub fn serve<R: Read, W: Write>(
    config: &Config,
    input: R,
    mut out: W,
) -> Result<(), Box<dyn Error>> {
    let mut reader = BufReader::new(input);
    let mut pending: VecDeque<String> = VecDeque::new();
    let mut cancelled: HashSet<String> = HashSet::new();
    loop {
        let line = match pending.pop_front() {
            Some(line) => line,
            None => {
                let mut line = String::new();
                if reader.read_line(&mut line)? == 0 {
                    break;
                }
                line
            }
        };
        drain_buffered(&mut reader, &mut pending, &mut cancelled);
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = process_line(config, &line, &mut cancelled) {
            writeln!(out, "{}", serde_json::to_string(&response)?)?;
            out.flush()?;
        }
    }
    Ok(())
}

/// Starts the server over the process stdio; a client closing output (broken pipe) is EOF in practice, not an error.
pub fn run_stdio(config: &Config) -> Result<(), Box<dyn Error>> {
    eprintln!(
        "saiakera-mcp: project {} fixed (scene: {}, film: {}, store: {}); default protocol {PROTOCOL_VERSION}",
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
}
