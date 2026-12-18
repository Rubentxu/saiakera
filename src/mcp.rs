//! Superficie MCP local por stdio (SAI-021).
//!
//! Un cliente MCP habla JSON-RPC 2.0 por líneas sobre stdin/stdout; los
//! registros del servidor van siempre a stderr, así que stdout solo lleva
//! mensajes del protocolo. No hay crate MCP: es JSON-RPC mínimo sobre
//! `serde_json`, ya presente en el producto, y la superficie entera vive
//! tras la feature optativa `mcp` (sin ella el binario por defecto no
//! cambia). La negociación es `initialize` → `tools/list` → `tools/call`.
//!
//! Permisos acotados (decision-004): el anfitrión fija al arrancar la raíz
//! del proyecto, los documentos (relativos a esa raíz) y el almacén de
//! tomas; el cliente nunca aporta rutas del anfitrión, solo identificadores
//! del dominio (planos, tomas, revisiones, fotogramas) y propuestas como
//! datos. Las herramientas son de lectura, propuesta y verificación:
//! espejan `schema`, `diagnose`, `film`, `repair`, `check-film`, `takes`,
//! `open-take` y el fotograma de `still`/`frame` sin reimplementarlos.
//! No hay aceptación persistente, selección, publicación, envío, gasto ni
//! comandos arbitrarios: esas operaciones se rechazan con un error
//! estructurado y ningún cambio de estado (el servidor nunca escribe).
//!
//! El fotograma de película sale del montaje efectivamente seleccionado
//! (el original o la toma seleccionada del almacén), nunca de una ruta.
//! Su vista replica `Film::view_of` con la API pública, como ya hace
//! `guide::film_view`; la de escena es `Brief::view`, la misma de `still`.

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

/// Versión de protocolo MCP por defecto (la más reciente soportada).
pub const PROTOCOL_VERSION: &str = "2025-03-26";
/// Versiones de protocolo que la negociación acepta tal cual.
const SUPPORTED_VERSIONS: [&str; 2] = ["2025-03-26", "2024-11-05"];

/// Código estable de error: operación no permitida por la superficie.
const OPERATION_NOT_ALLOWED: &str = "operation_not_allowed";
/// Código estable de error: la revisión indicada no es la vigente.
const STALE_REVISION: &str = "stale_revision";
/// Código estable de error: argumento del cliente inutilizable.
const INVALID_ARGUMENTS: &str = "invalid_arguments";
/// Código estable de error: herramienta desconocida.
const UNKNOWN_TOOL: &str = "unknown_tool";
/// Código estable de error: la superficie no fijó ese documento al arrancar.
const NOT_CONFIGURED: &str = "not_configured";

/// Error de dominio con código estable, el mismo vocabulario que la CLI
/// (`stale_revision`, `unknown_reference`, `take_not_found`, ...).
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
            format!("El anfitrión no fijó {what} al arrancar el servidor MCP"),
        )
    }
    /// Código JSON-RPC según la clase del error de dominio.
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

/// Configuración fijada por el anfitrión al arrancar; el cliente no la ve
/// como rutas y no puede cambiarla durante la sesión.
pub struct Config {
    /// Raíz del proyecto ya resuelta; todo documento vive dentro.
    root: PathBuf,
    /// Escena v1 fijada (ruta absoluta dentro de la raíz) y su nombre
    /// relativo, que es el que viaja en las referencias de imagen.
    scene: Option<PathBuf>,
    scene_label: String,
    /// Película fijada (ruta absoluta dentro de la raíz) y su nombre.
    film: Option<PathBuf>,
    film_label: String,
    /// Almacén de tomas fijado; solo se lee (listar y reabrir).
    store: PathBuf,
}

/// Resuelve un documento del anfitrión dentro de la raíz: relativo y con
/// destino canónico bajo la raíz; cualquier escape se rechaza al arrancar.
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
        return Err(format!("{flag} señala fuera de la raíz del proyecto fijada").into());
    }
    Ok(canonical)
}

impl Config {
    /// Lee `--root DIR --scene REL --film REL --store DIR`, fija el proyecto
    /// y valida los documentos al arrancar (un arranque inválido no abre
    /// el protocolo: el error va a stderr por la vía habitual de la CLI).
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
                other => return Err(format!("Opción de mcp no reconocida: {other}").into()),
            };
            if slot.is_some() || (inline.is_some() && inline == Some("")) {
                return Err(
                    format!("La opción {flag} solo puede aparecer una vez y con valor").into(),
                );
            }
            let value = match inline {
                Some(value) => value,
                None => args.get(i + 1).map_or("", String::as_str),
            };
            if inline.is_none() {
                i += 1;
            }
            if value.is_empty() {
                return Err(format!("Falta el valor de {flag}").into());
            }
            *slot = Some(value.to_string());
            i += 1;
        }
        let root_arg =
            root.ok_or("mcp exige --root DIR con el proyecto fijado por el anfitrión")?;
        if scene.is_none() && film.is_none() {
            return Err("mcp exige al menos --scene o --film fijados por el anfitrión".into());
        }
        let root = fs::canonicalize(&root_arg)
            .map_err(|e| format!("No se puede leer la raíz del proyecto {root_arg}: {e}"))?;
        if !root.is_dir() {
            return Err(format!("La raíz del proyecto {root_arg} no es un directorio").into());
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

    /// Carga y valida lo fijado una vez al arrancar; cada petición vuelve
    /// a leer los documentos, así que una revisión cambiada en disco se
    /// detecta como `stale_revision` frente a la indicada por el cliente.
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
            .ok_or_else(|| DomainError::not_configured("una escena (--scene)"))?;
        let raw = fs::read(path).map_err(|e| {
            DomainError::new(
                diagnose::INVALID_SCENE,
                format!("No se puede leer la escena fijada: {e}"),
            )
        })?;
        let brief: Brief = serde_json::from_slice(&raw).map_err(|e| {
            DomainError::new(
                diagnose::INVALID_SCENE,
                format!("La escena fijada no es un Brief legible: {e}"),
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
            .ok_or_else(|| DomainError::not_configured("una película (--film)"))?;
        let path_str = path.to_str().ok_or_else(|| {
            DomainError::new(
                film::INVALID_SCENE,
                "La ruta de la película fijada no es válida",
            )
        })?;
        Ok(film::load(path_str)?)
    }

    /// Montaje efectivamente seleccionado: el fijado o la toma que manda
    /// en el almacén, reconstruida desde su informe de reapertura (los
    /// únicos campos que un parche puede mover son los finales de cámara,
    /// así que la copia coincide con el montaje reaplicado).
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
                format!("La toma seleccionada {take_id} no reproduce su revisión"),
            ));
        }
        Ok((patched, Some(take_id.to_string())))
    }

    /// Nombre visible de la raíz fijada, sin la ruta del anfitrión.
    fn root_label(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "proyecto".to_string())
    }

    /// Nombre visible del almacén sin la ruta del anfitrión.
    fn store_label(&self) -> String {
        self.store
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "store".to_string())
    }
}

/// Argumentos de `saiakera_diagnose` (espejo de `diagnose ESCENA [PARCHE] [F]`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagnoseArgs {
    /// Plano al que apunta la propuesta; por defecto el de la escena fijada.
    shot: Option<String>,
    /// Final de cámara propuesto; exige `base_revision`.
    end_cm: Option<u16>,
    /// Revisión sobre la que vale la propuesta.
    base_revision: Option<String>,
    /// Fotograma consultado en concreto.
    frame: Option<u16>,
}

/// Argumentos de `saiakera_repair` (espejo de `repair PELICULA PLANO FINES`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepairArgs {
    /// Plano destino de la reparación.
    shot: String,
    /// Finales de cámara cuya candidatura se autoriza en esta llamada.
    candidate_ends_cm: Vec<u16>,
    /// Revisión esperada del montaje seleccionado, si se fija.
    base_revision: Option<String>,
}

/// Argumentos de `saiakera_check_film` (espejo de `check-film`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckFilmArgs {
    /// Parche como datos, con la misma forma que lee `check-film` de un fichero.
    patch: Value,
    /// Plano autorizado: debe coincidir con el del parche.
    shot: String,
    /// Finales autorizados para esta comprobación.
    candidate_ends_cm: Vec<u16>,
}

/// Argumentos de `saiakera_open_take` (identificador, nunca una ruta).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenTakeArgs {
    /// Identificador de la toma en el almacén fijado.
    take_id: String,
}

/// Argumentos de `saiakera_read_frame` (espejo de `still` y de `frame`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFrameArgs {
    /// `scene` o `film`; por defecto la película si está fijada.
    surface: Option<String>,
    /// Fotograma: de plano en escena, de montaje en película.
    frame: u32,
    /// Final propuesto, solo en la superficie de escena (como el parche de `still`).
    end_cm: Option<u16>,
    /// Revisión vigente que el cliente afirma haber inspeccionado.
    base_revision: Option<String>,
}

/// Resultado de una herramienta que sí se ejecutó: contenido estructurado
/// y, para el fotograma, la imagen JPEG en base64.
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

/// Parsea los argumentos de una herramienta rechazando campos ajenos, para
/// que una clave inventada no se convierta en una operación distinta.
fn args_of<T: serde::de::DeserializeOwned>(arguments: &Value) -> Result<T, DomainError> {
    serde_json::from_value(arguments.clone()).map_err(|e| {
        DomainError::invalid_arguments(format!("Los argumentos no cumplen el contrato: {e}"))
    })
}

/// Esquemas JSON de los documentos del proyecto, los mismos que publica
/// `saiakera schema` en la CLI (descubrimiento de capacidades).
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

/// Serializa un informe de la CLI para el cliente MCP.
fn value_of<T: serde::Serialize>(value: &T, what: &str) -> Result<Value, DomainError> {
    serde_json::to_value(value)
        .map_err(|e| DomainError::new(INTERNAL_ERROR, format!("No se pudo serializar {what}: {e}")))
}

/// Vista de un fotograma del montaje replicando `Film::view_of` con la API
/// pública (el mismo truco que `guide::film_view`), con los instantes
/// exactos de `time_at_frame`/`time_at_world_frame`.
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

/// Codifica un JPEG como contenido de imagen MCP con su procedencia.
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
    /// Descubrimiento: proyecto fijado, revisiones y esquemas, sin rutas
    /// del anfitrión más allá de los nombres relativos que él mismo fijó.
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

    /// `diagnose` de la CLI sobre la escena fijada: veredicto, primer fallo
    /// y, si se pide, el fotograma consultado. La propuesta viaja como
    /// datos (`end_cm` + `base_revision`), nunca como una ruta.
    fn diagnose(&self, arguments: &Value) -> Result<Value, DomainError> {
        let brief = self.load_scene()?;
        let args: DiagnoseArgs = args_of(arguments)?;
        let patch = match args.end_cm {
            Some(end_cm) => {
                let base_revision = args.base_revision.clone().ok_or_else(|| {
                    DomainError::invalid_arguments(
                        "diagnose con end_cm exige base_revision: el anfitrión fija la revisión",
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

    /// `film` de la CLI sobre el montaje efectivamente seleccionado.
    fn film_report(&self) -> Result<Value, DomainError> {
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        let report = effective.report()?;
        value_of(&report, "el informe")
    }

    /// `repair` de la CLI: propuesta calculada, nunca escrita.
    fn repair(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: RepairArgs = args_of(arguments)?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        if let Some(revision) = &args.base_revision
            && *revision != effective.revision()
        {
            return Err(DomainError::stale(
                "La revisión indicada no es la del montaje seleccionado; pide saiakera_discover",
            ));
        }
        let report = effective.repair(&args.shot, &args.candidate_ends_cm)?;
        value_of(&report, "el informe")
    }

    /// `check-film` de la CLI: verificación independiente, sin escribir nada.
    fn check_film(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: CheckFilmArgs = args_of(arguments)?;
        let patch: FilmPatch = serde_json::from_value(args.patch.clone()).map_err(|e| {
            DomainError::new(
                film::INVALID_PATCH,
                format!("El parche no es un parche de reparación: {e}"),
            )
        })?;
        let film = self.load_film()?;
        let (effective, _) = self.effective_film(&film)?;
        let report = effective.check_film_patch(&patch, &args.shot, &args.candidate_ends_cm)?;
        value_of(&report, "el informe")
    }

    /// `takes` de la CLI en modo lectura; la ruta del almacén se sustituye
    /// por su nombre visible, sin la ruta del anfitrión.
    fn list_takes(&self) -> Result<Value, DomainError> {
        let film = self.load_film()?;
        let mut value = serde_json::to_value(takes::list(&film, &self.store)?).map_err(|e| {
            DomainError::new(
                INTERNAL_ERROR,
                format!("No se pudo serializar el almacén: {e}"),
            )
        })?;
        if let Value::Object(map) = &mut value {
            map.insert("store".into(), json!(self.store_label()));
        }
        Ok(value)
    }

    /// `open-take` de la CLI en modo lectura: reconstruye y recomprueba.
    fn open_take(&self, arguments: &Value) -> Result<Value, DomainError> {
        let args: OpenTakeArgs = args_of(arguments)?;
        let film = self.load_film()?;
        let open = takes::open_take(&film, &args.take_id, &self.store)?;
        value_of(&open, "el informe")
    }

    /// Fotograma autorizado: en escena, el `still` de la CLI (con propuesta
    /// validada como en `still`, aunque no pase); en película, el fotograma
    /// del montaje seleccionado, exigiendo su revisión vigente.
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
                format!("El fotograma {} está fuera del plano", args.frame),
            )
        })?;
        if frame >= brief.frames {
            return Err(DomainError::new(
                diagnose::FRAME_OUT_OF_RANGE,
                format!(
                    "El fotograma {frame} está fuera del plano de {} fotogramas",
                    brief.frames
                ),
            ));
        }
        let revision = brief.revision();
        let end_cm = match (args.end_cm, &args.base_revision) {
            (Some(end_cm), Some(given)) => {
                if *given != revision {
                    return Err(DomainError::stale(
                        "La revisión indicada no es la de la escena fijada",
                    ));
                }
                if !brief.candidate_ends_cm.contains(&end_cm) {
                    return Err(DomainError::new(
                        diagnose::END_NOT_ALLOWED,
                        "El final de cámara no está autorizado para este plano",
                    ));
                }
                end_cm
            }
            (Some(_), None) => {
                return Err(DomainError::invalid_arguments(
                    "read_frame con end_cm exige base_revision: el anfitrión fija la revisión",
                ));
            }
            (None, Some(given)) => {
                if *given != revision {
                    return Err(DomainError::stale(
                        "La revisión indicada no es la de la escena fijada",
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
                "read_frame de película exige base_revision: solo se entrega el fotograma de la revisión inspeccionada",
            )
        })?;
        let film = self.load_film()?;
        let (effective, selected) = self.effective_film(&film)?;
        let revision = effective.revision();
        if *given != revision {
            return Err(DomainError::stale(
                "La revisión indicada no es la del montaje seleccionado; pide saiakera_discover",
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

/// Código estable de error: fallo interno de serialización o renderizado.
const INTERNAL_ERROR: &str = "internal_error";

/// Nombres de herramienta que la superficie reconoce y prohíbe a posta:
/// aceptación persistente, selección, publicación, envío, gasto o shell.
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

/// ¿El nombre pide una operación excluida por los permisos acotados? La
/// lista exacta manda; el corte de palabras verbales cierra variantes
/// razonables (`saiakera_accept_take`, `run_shell`, ...) sin tocar a las
/// herramientas propias, ninguna de las cuales contiene esos verbos.
fn is_forbidden_tool(name: &str) -> bool {
    if FORBIDDEN_TOOLS.contains(&name) {
        return true;
    }
    const VERBS: [&str; 8] = [
        "accept", "select", "publish", "send", "spend", "shell", "exec", "spawn",
    ];
    VERBS.iter().any(|verb| name.contains(verb))
}

/// Nombres de las herramientas servidas, en el orden de `tools/list`.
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

/// La lista que ve el cliente al negociar: solo lectura, propuesta,
/// verificación y el fotograma autorizado; nada que escriba o envíe.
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
            "Descubre el proyecto fijado por el anfitrión: escena y película, sus revisiones, la toma seleccionada y los esquemas de saiakera schema. Solo lectura.",
            object(json!({}), &[])
        ),
        tool_def(
            "saiakera_diagnose",
            "Diagnóstico compacto de la escena fijada (espejo de diagnose): veredicto, primer fallo y fotograma consultado. Con end_cm y base_revision evalúa la propuesta igual que el parche de la CLI.",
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
            "Informe del montaje efectivamente seleccionado (espejo de film): planos, cortes y veredicto con su primer fallo. Solo lectura.",
            object(json!({}), &[])
        ),
        tool_def(
            "saiakera_repair",
            "Propone una reparación de cámara para un plano (espejo de repair): devuelve candidatas y parche propuesto sin escribir la película.",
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
            "Verifica un parche de reparación (espejo de check-film) por la vía independiente, sin escribir nada. El parche viaja como datos.",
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
            "Lista las tomas del almacén fijado y cuál está seleccionada (espejo de takes). Solo lectura.",
            object(json!({}), &[])
        ),
        tool_def(
            "saiakera_open_take",
            "Reabre una toma por su identificador (espejo de open-take): reconstruye el montaje y recomprueba lo guardado al aceptar. Solo lectura.",
            object(json!({"take_id": {"type": "string"}}), &["take_id"])
        ),
        tool_def(
            "saiakera_read_frame",
            "Lee el fotograma autorizado como imagen JPEG: en escena, el still de la CLI; en película, un fotograma del montaje seleccionado (original o toma), exigiendo su revisión vigente. Nunca acepta rutas.",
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

/// Despacha `tools/call`: las herramientas propias, el rechazo explícito
/// de las prohibidas y el error estructurado para cualquier otro nombre.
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
                "La operación {other} está fuera de la superficie MCP local: sin aceptación persistente, publicación, envíos, gasto ni comandos (decision-004)"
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

/// Convierte el resultado de una herramienta al `CallToolResult` de MCP:
/// texto JSON más el mismo objeto como contenido estructurado, o la
/// imagen JPEG con su procedencia cuando la herramienta lee un fotograma.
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

/// Clave canónica de un identificador JSON-RPC para el conjunto de canceladas.
fn id_key(id: &Value) -> String {
    serde_json::to_string(id).unwrap_or_default()
}

/// Extrae la clave cancelada de una línea si es una notificación de
/// cancelación (`$/cancelRequest` de JSON-RPC o `notifications/cancelled`
/// de MCP); cualquier otra línea devuelve `None`.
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

/// Drena sin bloquear las líneas completas que ya están en el búfer de
/// stdin: las cancelaciones se registran al momento (también valen para
/// peticiones aún en cola) y el resto pasa a la cola en orden. Esto hace
/// cooperativa la cancelación entre mensajes: una petición cancelada
/// antes de despacharse no se calcula ni se responde. La cancelación a
/// mitad de un cálculo ya en curso no interrumpe el cómputo en este
/// incremento (queda declarado); el servicio sigue utilizable después.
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

/// Procesa un mensaje JSON-RPC ya leído. Devuelve la respuesta a escribir
/// en stdout, o `None` para notificaciones, cancelaciones y peticiones
/// canceladas antes de despacharse (que no reciben respuesta ni disparan
/// cálculo alguno).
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
        // Notificación: solo importa si cancela algo.
        if let Some(key) = cancel_key(line) {
            eprintln!("saiakera-mcp: petición cancelada {key}");
            cancelled.insert(key);
        }
        return None;
    };
    if cancelled.remove(&id_key(&id)) {
        eprintln!(
            "saiakera-mcp: petición {} cancelada antes de calcularse",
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
                "instructions": "Superficie local de solo lectura, propuesta y verificación sobre el proyecto fijado por el anfitrión. Sin aceptación persistente, publicación, envíos, gasto ni comandos.",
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
            format!("Método {method} no soportado por la superficie MCP local"),
        )),
    };
    Some(match result {
        Ok(result) => ok_response(id, result),
        Err(error) => error_response(id, error),
    })
}

/// Bucle principal sobre in/out dados: lee mensajes por líneas, drena las
/// cancelaciones ya en búfer antes de despachar y escribe solo JSON-RPC
/// en stdout. Al llegar EOF termina sin responder nada más.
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

/// Arranca el servidor sobre los stdio del proceso; un cliente que cierra
/// la salida (tubería rota) es EOF a efectos prácticos, no un error.
pub fn run_stdio(config: &Config) -> Result<(), Box<dyn Error>> {
    eprintln!(
        "saiakera-mcp: proyecto {} fijado (escena: {}, película: {}, almacén: {}); protocolo por defecto {PROTOCOL_VERSION}",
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
        let root = fs::canonicalize(examples_root()).expect("raíz de ejemplos");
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

    /// Corre la sesión completa en memoria y devuelve las respuestas; cada
    /// línea de salida debe ser JSON-RPC válido (stdout sin registros).
    fn run_session(config: &Config, input: &str) -> Vec<Value> {
        let mut out: Vec<u8> = Vec::new();
        serve(config, Cursor::new(input.as_bytes()), &mut out).expect("servir la sesión");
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
                .expect("código")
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
        // Ningún error escribió en el almacén: el directorio ni se creó.
        let _ = revision;
        assert!(!store.exists(), "la superficie no debe crear el almacén");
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
            "la petición cancelada no recibe respuesta: {responses:?}"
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
        .expect("película fijada");
        let repair = film.repair("B", &[400, 500, 550, 900]).expect("repair");
        assert_eq!(repair.status, "proposed");
        let patch = repair.patch.expect("parche propuesto");
        let accept = takes::accept(&film, &patch, "B", &[400, 500, 550, 900], &store)
            .expect("aceptar en el almacén temporal");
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
        // Con la revisión del original ya caducó: mandaba otra toma.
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
            .expect("configuración válida");
        assert_eq!(config.scene_label, "puerto.json");
        assert!(
            Config::parse(&args(&["--scene", "puerto.json"])).is_err(),
            "sin raíz no hay proyecto"
        );
        assert!(
            Config::parse(&args(&["--root", &root, "--scene", "../fuera.json"])).is_err(),
            "escape fuera de la raíz"
        );
        assert!(
            Config::parse(&args(&["--root", &root, "--scene", "/etc/passwd"])).is_err(),
            "ruta absoluta del cliente anfitrión"
        );
        assert!(
            Config::parse(&args(&["--root", &root])).is_err(),
            "hace falta escena o película"
        );
        assert!(
            Config::parse(&args(&["--root", &root, "--shell", "x"])).is_err(),
            "opción ajena"
        );
    }
}
