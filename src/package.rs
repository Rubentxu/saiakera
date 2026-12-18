//! Paquete local de ensayo: toma aprobada o propuesta, con guía,
//! imágenes clave y mediciones (SAI-028).
//!
//! Un paquete es un directorio nuevo con esta forma:
//!
//! ```text
//! <destino>/
//!   package.json          manifiesto versionado, con huellas
//!   guide.mp4             guía del montaje efectivo (vía `guide`)
//!   guide.manifest.json   manifiesto de la guía
//!   guide.sound.wav       pista lateral, solo con `--sonido`
//!   key-first.jpg         primer fotograma del intervalo del plano
//!   key-critical.jpg      primer fallo en el plano, o punto medio
//!   key-last.jpg          último fotograma del intervalo
//!   mediciones.json       comprobación o informe geométrico
//! ```
//!
//! El manifiesto no guarda rutas de máquina: todas las referencias son
//! relativas al paquete, así que el directorio se puede mover y seguir
//! validando con `package --validate`. Cada fichero del paquete lleva
//! su huella Blake3; una huella que no coincide o una ruta que sale
//! del paquete invalida la integridad. La vigencia es otra cosa: solo
//! se verifica si se aporta `--expected-revision`; sin ella el
//! resultado lo declara sin verificar, nunca en silencio. Una toma
//! aceptada del almacén se declara `aprobada` con su huella; cualquier
//! otra procedencia (original o parche sin aceptar) se declara
//! `ensayo`, nunca como aprobada.

use crate::film::{self, Film, FilmPatch, FrameRate, Placement, TimeFraction};
use crate::guide;
use crate::render;
use crate::scene::{Layout, View};
use crate::takes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// Identificador del esquema del manifiesto del paquete.
pub const SCHEMA: &str = "saiakera.package.v1";
/// Versión del manifiesto que este código escribe y acepta.
pub const VERSION: u32 = 1;
/// El directorio destino ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Los argumentos del comando no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El manifiesto no se puede leer o no cumple el contrato.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// El manifiesto declara una versión no soportada.
pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
/// Una ruta del manifiesto es absoluta o sale del paquete.
pub const PATH_OUTSIDE_PACKAGE: &str = "path_outside_package";
/// La huella de un fichero no coincide con la del manifiesto.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// Un fichero declarado en el manifiesto no está en el paquete.
pub const MISSING_FILE: &str = "missing_file";
/// La revisión esperada no es la del paquete: no se entrega.
pub const REVISION_MISMATCH: &str = "revision_mismatch";
/// Una imagen clave apunta fuera del intervalo del plano.
pub const KEYFRAME_OUT_OF_RANGE: &str = "keyframe_out_of_range";
/// Fallo de entrada/salida al publicar el paquete.
pub const IO_ERROR: &str = "io_error";

/// Temporal con la película efectiva que consume `guide`; se retira
/// antes de sellar el manifiesto y nunca forma parte del paquete.
const TEMP_SOURCE_NAME: &str = ".package-source.json";
/// Nombre del manifiesto del paquete dentro del directorio.
pub const MANIFEST_NAME: &str = "package.json";
/// Nombre de la guía dentro del paquete.
const VIDEO_NAME: &str = "guide.mp4";
/// Nombre del manifiesto de la guía dentro del paquete.
const GUIDE_MANIFEST_NAME: &str = "guide.manifest.json";
/// Nombre de la pista lateral dentro del paquete.
const SOUND_NAME: &str = "guide.sound.wav";
/// Nombre de las mediciones dentro del paquete.
const MEASURES_NAME: &str = "mediciones.json";

/// Error del paquete con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct PackageError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl PackageError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn from_film(e: film::FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn from_guide(e: guide::GuideError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn from_takes(e: takes::TakesError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
}
impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for PackageError {}
impl Serialize for PackageError {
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

/// Duración exacta en segundos, como fracción reducida; la copia
/// serializable del manifiesto, porque `TimeFraction` no se lee.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DurationSeconds {
    /// Numerador de los segundos.
    pub numerator: u128,
    /// Denominador de los segundos.
    pub denominator: u64,
}
impl From<TimeFraction> for DurationSeconds {
    fn from(t: TimeFraction) -> Self {
        Self {
            numerator: t.numerator,
            denominator: t.denominator,
        }
    }
}

/// Intervalo del plano empaquetado, en los tres relojes conocidos.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageInterval {
    /// Primer fotograma del plano en el montaje.
    pub start: u32,
    /// Último fotograma del plano en el montaje, exclusivo.
    pub end: u32,
    /// Fotogramas del plano (`end - start`).
    pub frames: u32,
    /// Fotograma del mundo en el que arranca el plano.
    pub world_origin: u32,
    /// Fotograma del mundo en el que termina el plano, exclusivo.
    pub world_end: u32,
    /// Duración exacta del plano a la tasa declarada.
    pub duration_seconds: DurationSeconds,
}

/// Cámara del plano: la efectiva en el paquete y la de la base.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageCamera {
    /// Recorrido final efectivo, en centímetros.
    pub end_cm: u16,
    /// Recorrido final en la película base, en centímetros.
    pub base_end_cm: u16,
}

/// Permisos de uso declarados del paquete: ensayo local, sin envío
/// externo ni credenciales. Es una declaración del contenido, no un
/// control de acceso: el paquete es un directorio local copiable.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackagePermissions {
    /// Uso permitido al que se destina el paquete.
    pub usage: String,
    /// Si el paquete está pensado para enviarse fuera. Nunca aquí.
    pub external_delivery: bool,
    /// Si el paquete incluye credenciales. Nunca aquí.
    pub contains_credentials: bool,
    /// Nota legible del alcance local del paquete.
    pub note: String,
}

/// Procedencia sin rutas de máquina: solo el nombre del fichero de
/// origen, nunca su ruta absoluta ni relativa completa.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageProvenance {
    /// Herramienta que generó el paquete.
    pub generated_by: String,
    /// Origen del montaje: `take`, `original` o `patch`.
    pub source_kind: String,
    /// Nombre del fichero de película del operador, sin directorios.
    pub source_file_name: String,
}

/// Una imagen clave del paquete, siempre dentro del intervalo.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageKeyframe {
    /// Papel de la imagen: `first`, `critical` o `last`.
    pub role: String,
    /// Fotograma del montaje del que sale la muestra.
    pub frame: u32,
    /// Fotograma dentro del plano.
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
    /// Ruta relativa al paquete.
    pub path: String,
    /// Por qué ese fotograma: primer fallo en el plano o punto medio.
    pub reason: String,
}

/// Un canal opcional: presente con huella, o ausente con motivo.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageChannel {
    /// `present` o `absent`; nunca se omite el canal en silencio.
    pub presence: String,
    /// Ruta relativa al paquete, si está presente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Huella Blake3 del contenido, si está presente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blake3: Option<String>,
    /// Motivo de la ausencia, si no está presente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Canales opcionales del paquete y su declaración explícita.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageChannels {
    /// Pista de sonido lateral de la guía.
    pub audio: PackageChannel,
    /// Mapas: esta versión no genera ninguno y lo dice.
    pub maps: PackageChannel,
}

/// Un fichero del paquete con su huella. El manifiesto no se lista a
/// sí mismo: se sella después de calcular todas las demás huellas.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageFile {
    /// Ruta relativa al paquete.
    pub path: String,
    /// Huella Blake3 del contenido.
    pub blake3: String,
    /// Tamaño en bytes.
    pub bytes: u64,
}

/// Manifiesto versionado del paquete (`package.json`).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageManifest {
    /// Identificador del esquema del manifiesto.
    pub schema: String,
    /// Versión del formato del manifiesto.
    pub version: u32,
    /// `aprobada` solo con toma aceptada del almacén; `ensayo` en
    /// cualquier otro caso. Nunca una propuesta como aprobada.
    pub status: String,
    /// Identificador de la película.
    pub film: String,
    /// Revisión del montaje efectivo empaquetado: la que contrasta
    /// `--expected-revision` al validar.
    pub revision: String,
    /// Revisión de la película base sobre la que valen los parches.
    pub base_revision: String,
    /// Plano empaquetado.
    pub shot: String,
    /// Toma aceptada empaquetada, o `null` en un ensayo.
    pub take_id: Option<String>,
    /// Toma padre de la cadena, si la hay.
    pub parent_take_id: Option<String>,
    /// Huella Blake3 del fichero de la toma en el almacén, si aplica.
    pub take_file_blake3: Option<String>,
    /// Parche efectivo (toma o propuesta), o `null` para el original.
    pub patch: Option<serde_json::Value>,
    /// Fotogramas por segundo de la superficie v1.
    pub fps: u16,
    /// Tasa racional efectiva del montaje.
    pub frame_rate: FrameRate,
    /// Intervalo del plano en montaje y mundo.
    pub interval: PackageInterval,
    /// Cámara del plano en la base y en el montaje efectivo.
    pub camera: PackageCamera,
    /// Permisos de uso declarados del paquete.
    pub permissions: PackagePermissions,
    /// Procedencia sin rutas de máquina.
    pub provenance: PackageProvenance,
    /// Guía del montaje efectivo, relativa al paquete.
    pub video_path: String,
    /// Imágenes clave reales, dentro del intervalo.
    pub keyframes: Vec<PackageKeyframe>,
    /// Canales opcionales con presencia o motivo de ausencia.
    pub channels: PackageChannels,
    /// Mediciones del plano, relativas al paquete.
    pub measurements_path: String,
    /// Huella de cada fichero del paquete salvo el manifiesto.
    pub files: Vec<PackageFile>,
}

/// Informe de creación (`package`).
#[derive(Clone, Debug, Serialize)]
pub struct PackageReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio del paquete creado, tal como lo pidió el operador.
    pub package: String,
    /// Manifiesto publicado, tal como lo pidió el operador.
    pub manifest: String,
    /// `aprobada` o `ensayo`.
    pub status: &'static str,
    /// Identificador de la película.
    pub film: String,
    /// Plano empaquetado.
    pub shot: String,
    /// Revisión del montaje efectivo empaquetado.
    pub revision: String,
    /// Toma aceptada, si el paquete la incluye.
    pub take_id: Option<String>,
    /// Ficheros sellados en el manifiesto, el manifiesto no cuenta.
    pub files: usize,
    /// Audio presente en el paquete.
    pub audio_present: bool,
}

/// Un problema de integridad o de vigencia al validar un paquete.
#[derive(Clone, Debug, Serialize)]
pub struct ValidationIssue {
    /// Código estable del problema.
    pub code: &'static str,
    /// Explicación legible del problema.
    pub message: String,
}

/// Informe de validación (`package --validate`).
#[derive(Clone, Debug, Serialize)]
pub struct ValidateReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio validado, tal como lo pidió el operador.
    pub package: String,
    /// Estado declarado en el manifiesto: `aprobada` o `ensayo`.
    pub status: String,
    /// Identificador de la película del manifiesto.
    pub film: String,
    /// Plano del manifiesto.
    pub shot: String,
    /// Revisión del montaje efectivo según el manifiesto.
    pub revision: String,
    /// Si estructura, rutas, huellas e imágenes clave son íntegras.
    pub integrity_valid: bool,
    /// `current` con revisión esperada que coincide, `mismatch` si
    /// no coincide, `unverified` si no se aportó revisión esperada.
    pub freshness: &'static str,
    /// Revisión esperada aportada por el operador, si la hubo.
    pub expected_revision: Option<String>,
    /// Válido solo con integridad y sin discrepancia de revisión.
    pub valid: bool,
    /// Problemas encontrados; vacío cuando no hay ninguno.
    pub errors: Vec<ValidationIssue>,
}

/// Origen del montaje efectivo que se empaqueta.
#[derive(Clone, Debug)]
pub enum SourceKind {
    /// La toma seleccionada del almacén, o el original si no hay.
    Auto,
    /// La película tal como está, siempre como ensayo.
    Original,
    /// Una toma aceptada concreta del almacén.
    Take(String),
    /// Un parche sin aceptar: se comprueba y se declara ensayo.
    Patch {
        /// Fichero JSON del parche propuesto.
        patch_path: PathBuf,
        /// Finales autorizados para la comprobación, como en `accept`.
        authorized_ends_cm: Vec<u16>,
    },
}

/// Opciones de creación del paquete (`package`).
pub struct CreateOptions {
    /// Ruta de la película que lee el operador.
    pub film_path: String,
    /// Plano que se empaqueta.
    pub shot: String,
    /// Directorio destino nuevo; si ya existe, error sin tocarlo.
    pub dest: PathBuf,
    /// Origen del montaje efectivo.
    pub source: SourceKind,
    /// Almacén local de tomas para `Auto` y `Take`.
    pub store: PathBuf,
    /// Revisión que el operador espera; si no coincide, no se crea.
    pub expected_revision: Option<String>,
    /// Petición de pista lateral para la guía, si se pidió sonido.
    pub sound: Option<guide::SoundRequest>,
}

/// Montaje ya resuelto y todo lo que el manifiesto debe declarar de él.
struct Resolved {
    effective: Film,
    status: &'static str,
    source_kind: &'static str,
    base_revision: String,
    take_id: Option<String>,
    parent_take_id: Option<String>,
    take_file_blake3: Option<String>,
    patch: Option<serde_json::Value>,
    measurements: serde_json::Value,
}

fn io_err(message: impl Into<String>) -> PackageError {
    PackageError::new(IO_ERROR, message)
}

/// Partes útiles de un parche: plano y final de cámara.
fn patch_parts(patch: &FilmPatch) -> (&str, &str, u16) {
    let FilmPatch::SetCameraEnd {
        shot,
        base_revision,
        end_cm,
        ..
    } = patch;
    (shot, base_revision, *end_cm)
}

/// Huella Blake3 de un fichero ya escrito dentro del paquete.
fn hash_file(path: &Path) -> Result<(String, u64), PackageError> {
    let bytes = fs::read(path).map_err(|e| {
        io_err(format!(
            "No se puede leer {} para sellarlo: {e}",
            path.display()
        ))
    })?;
    Ok((
        blake3::hash(&bytes).to_hex().to_string(),
        bytes.len() as u64,
    ))
}

/// Ruta relativa y contenida: sin absolutos, sin `..`, sin anclas.
/// Es la primera barrera; la validación añade la comprobación
/// canónica sobre el directorio ya movido, por si hay enlaces.
fn safe_relative(raw: &str) -> Result<PathBuf, PackageError> {
    let path = Path::new(raw);
    let contained = !raw.is_empty()
        && !path.is_absolute()
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    if contained {
        Ok(path.to_path_buf())
    } else {
        Err(PackageError::new(
            PATH_OUTSIDE_PACKAGE,
            format!("La ruta {raw:?} no es una ruta relativa dentro del paquete"),
        ))
    }
}

/// Vista de un fotograma del montaje, con la misma semántica que
/// `Film::view_of`: la cámara avanza con el fotograma local y el
/// sujeto con el reloj del mundo, a la fracción exacta de la tasa.
fn package_view(film: &Film, p: &Placement) -> View {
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

/// Reconstruye el montaje de una toma recorriendo su cadena con la
/// superficie pública de `tomas` (`open-take` ya recomputa la
/// comprobación guardada sobre la base reconstruida en cada eslabón).
fn resolve_take(film: &Film, store: &Path, take_id: &str) -> Result<Resolved, PackageError> {
    let mut patches: Vec<FilmPatch> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut current = Some(take_id.to_string());
    let mut newest: Option<takes::OpenReport> = None;
    while let Some(id) = current {
        if patches.len() >= 64 || !seen.insert(id.clone()) {
            return Err(PackageError::new(
                takes::TAKE_CORRUPT,
                format!("La cadena de la toma {take_id} es demasiado larga o circular"),
            ));
        }
        let report = takes::open_take(film, &id, store).map_err(PackageError::from_takes)?;
        if newest.is_none() {
            let reproduced = report.check_matches
                && report
                    .check_recomputed
                    .as_ref()
                    .is_some_and(|c| c.get("passed").and_then(|p| p.as_bool()) == Some(true));
            if !reproduced {
                return Err(PackageError::new(
                    takes::CHECK_FAILED,
                    format!(
                        "La toma {id} ya no se reproduce sobre su base; \
                         no se empaqueta como aprobada"
                    ),
                ));
            }
            newest = Some(report.clone());
        }
        patches.push(report.patch.clone());
        current = report.parent_take_id.as_ref().map(|t| t.to_string());
    }
    let newest = newest.expect("cadena no vacía");
    let mut effective = film.clone();
    for patch in patches.iter().rev() {
        let (shot, _, end_cm) = patch_parts(patch);
        effective = effective
            .apply_film_patch(patch, shot, &[end_cm])
            .map_err(PackageError::from_film)?;
    }
    let patch_value = serde_json::to_value(&newest.patch)
        .map_err(|e| io_err(format!("No se puede serializar el parche: {e}")))?;
    let measurements = serde_json::json!({
        "schema": "saiakera.package-measures.v1",
        "kind": "take_check",
        "take_id": newest.take_id,
        "check": newest.check,
        "check_recomputed": newest.check_recomputed,
    });
    let take_path = store.join("takes").join(format!("{take_id}.json"));
    let (take_file_blake3, _) = hash_file(&take_path).map_err(|e| {
        PackageError::new(
            e.code,
            format!(
                "La toma {take_id} no se puede sellar desde {}: {}",
                take_path.display(),
                e.message
            ),
        )
    })?;
    Ok(Resolved {
        effective,
        status: "aprobada",
        source_kind: "take",
        base_revision: newest.base_revision.clone(),
        take_id: Some(take_id.to_string()),
        parent_take_id: newest.parent_take_id.as_ref().map(|t| t.to_string()),
        take_file_blake3: Some(take_file_blake3),
        patch: Some(patch_value),
        measurements,
    })
}

/// El original tal cual: siempre un ensayo, con el informe completo
/// del montaje como mediciones.
fn resolve_original(film: &Film) -> Result<Resolved, PackageError> {
    let report = film.report().map_err(PackageError::from_film)?;
    let measurements = serde_json::json!({
        "schema": "saiakera.package-measures.v1",
        "kind": "film_report",
        "report": report,
    });
    Ok(Resolved {
        effective: film.clone(),
        status: "ensayo",
        source_kind: "original",
        base_revision: film.revision(),
        take_id: None,
        parent_take_id: None,
        take_file_blake3: None,
        patch: None,
        measurements,
    })
}

/// Un parche todavía no aceptado: se comprueba por la misma vía que
/// `check-film` y, aunque pase, solo se presenta como ensayo.
fn resolve_patch(
    film: &Film,
    shot: &str,
    patch_path: &Path,
    authorized_ends_cm: &[u16],
) -> Result<Resolved, PackageError> {
    let patch = film::load_patch(
        patch_path
            .to_str()
            .ok_or_else(|| io_err("La ruta del parche no es UTF-8"))?,
    )
    .map_err(PackageError::from_film)?;
    let check = film
        .check_film_patch(&patch, shot, authorized_ends_cm)
        .map_err(PackageError::from_film)?;
    let effective = film
        .apply_film_patch(&patch, shot, authorized_ends_cm)
        .map_err(PackageError::from_film)?;
    let (_, base_revision, _) = patch_parts(&patch);
    let measurements = serde_json::json!({
        "schema": "saiakera.package-measures.v1",
        "kind": "check_report",
        "check": check,
    });
    Ok(Resolved {
        effective,
        status: "ensayo",
        source_kind: "patch",
        base_revision: base_revision.to_string(),
        take_id: None,
        parent_take_id: None,
        take_file_blake3: None,
        patch: Some(
            serde_json::to_value(&patch)
                .map_err(|e| io_err(format!("No se puede serializar el parche: {e}")))?,
        ),
        measurements,
    })
}

/// Resuelve el origen pedido al montaje efectivo que se empaqueta.
fn resolve_source(
    film: &Film,
    shot: &str,
    source: &SourceKind,
    store: &Path,
) -> Result<Resolved, PackageError> {
    match source {
        SourceKind::Take(id) => resolve_take(film, store, id),
        SourceKind::Original => resolve_original(film),
        SourceKind::Patch {
            patch_path,
            authorized_ends_cm,
        } => resolve_patch(film, shot, patch_path, authorized_ends_cm),
        SourceKind::Auto => {
            let list = takes::list(film, store).map_err(PackageError::from_takes)?;
            match list.selected_take_id {
                Some(id) => resolve_take(film, store, &id),
                None => resolve_original(film),
            }
        }
    }
}

/// Fotogramas clave del plano con su motivo: el primero, el instante
/// crítico y el último, siempre dentro del intervalo. El crítico es
/// el primer fallo del veredicto cuando cae en este plano; sin fallo
/// en el plano, el punto medio del intervalo, y el motivo lo dice.
fn keyframe_plan(
    effective: &Film,
    shot: &film::Shot,
) -> Result<Vec<PackageKeyframe>, PackageError> {
    let report = effective.report().map_err(PackageError::from_film)?;
    let in_shot_failure = report
        .verdict
        .as_ref()
        .and_then(|v| v.first_failure.as_ref())
        .filter(|f| {
            f.shot == shot.id && f.montage_frame >= shot.start && f.montage_frame < shot.end
        });
    let (critical_frame, critical_reason) = match in_shot_failure {
        Some(failure) => (failure.montage_frame, "first_failure".to_string()),
        None => {
            let reason = if report.verdict.is_some() {
                "midpoint_no_failure_in_shot"
            } else {
                "midpoint_no_rules"
            };
            (shot.start + (shot.end - shot.start) / 2, reason.to_string())
        }
    };
    let plan = [
        ("first", shot.start, "interval_start"),
        ("critical", critical_frame, critical_reason.as_str()),
        ("last", shot.end - 1, "interval_end"),
    ];
    let mut keyframes = Vec::with_capacity(plan.len());
    for (role, frame, reason) in plan {
        let placement = effective.locate(frame).map_err(PackageError::from_film)?;
        if placement.shot.id != shot.id {
            return Err(PackageError::new(
                KEYFRAME_OUT_OF_RANGE,
                format!(
                    "El fotograma {frame} de la imagen {role} no cae en el plano {}",
                    shot.id
                ),
            ));
        }
        keyframes.push(PackageKeyframe {
            role: role.to_string(),
            frame,
            local_frame: placement.local_frame,
            world_frame: placement.world_frame,
            path: format!("key-{role}.jpg"),
            reason: reason.to_string(),
        });
    }
    Ok(keyframes)
}

/// Escribe un fichero del paquete dentro del directorio recién creado.
fn write_inside(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), PackageError> {
    let path = dir.join(name);
    let mut file = fs::File::create(&path).map_err(|e| {
        io_err(format!(
            "No se puede escribir {} en el paquete: {e}",
            path.display()
        ))
    })?;
    file.write_all(bytes).map_err(|e| {
        io_err(format!(
            "No se puede escribir {} en el paquete: {e}",
            path.display()
        ))
    })?;
    file.sync_all().map_err(|e| {
        io_err(format!(
            "No se puede cerrar {} en el paquete: {e}",
            path.display()
        ))
    })
}

/// Crea el paquete en un directorio nuevo. Si el destino ya existe se
/// rechaza sin tocarlo; si algo falla a mitad, el directorio creado
/// se retira entero para no dejar un paquete a medias.
pub fn run_create(opts: &CreateOptions) -> Result<PackageReport, PackageError> {
    let film = film::load(&opts.film_path).map_err(PackageError::from_film)?;
    let base_shot = film
        .shots
        .iter()
        .find(|s| s.id == opts.shot)
        .ok_or_else(|| {
            PackageError::new(
                INVALID_ARGUMENT,
                format!(
                    "El plano {} no existe en la película {}",
                    opts.shot, film.film
                ),
            )
        })?
        .clone();
    let resolved = resolve_source(&film, &opts.shot, &opts.source, &opts.store)?;
    let revision = resolved.effective.revision();
    if let Some(expected) = &opts.expected_revision
        && expected != &revision
    {
        return Err(PackageError::new(
            REVISION_MISMATCH,
            format!(
                "La revisión esperada {expected} no es la del montaje a empaquetar \
                 ({revision}); no se crea el paquete"
            ),
        ));
    }
    let effective_shot = resolved
        .effective
        .shots
        .iter()
        .find(|s| s.id == opts.shot)
        .expect("el plano existe en el montaje efectivo")
        .clone();
    let keyframes = keyframe_plan(&resolved.effective, &effective_shot)?;
    let dest = opts.dest.clone();
    match fs::create_dir(&dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(PackageError::new(
                DESTINATION_EXISTS,
                format!("El destino ya existe y no se toca: {}", dest.display()),
            ));
        }
        Err(e) => {
            return Err(io_err(format!(
                "No se puede crear el directorio destino {}: {e} \
                 (el directorio padre debe existir)",
                dest.display()
            )));
        }
    }
    let created = build_package(opts, &base_shot, resolved, revision, keyframes);
    match created {
        Ok(report) => Ok(report),
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            Err(e)
        }
    }
}

/// Escribe el contenido dentro del directorio ya creado y lo sella.
fn build_package(
    opts: &CreateOptions,
    base_shot: &film::Shot,
    resolved: Resolved,
    revision: String,
    keyframes: Vec<PackageKeyframe>,
) -> Result<PackageReport, PackageError> {
    let dest = &opts.dest;
    let status = resolved.status;
    let source_kind = resolved.source_kind;
    // La guía consume un documento de película: el montaje efectivo
    // serializado en un temporal que no entra en el paquete.
    let temp_source = dest.join(TEMP_SOURCE_NAME);
    {
        let mut file = fs::File::create(&temp_source).map_err(|e| {
            io_err(format!(
                "No se puede crear el temporal de la película en {}: {e}",
                dest.display()
            ))
        })?;
        serde_json::to_writer_pretty(&mut file, &resolved.effective)
            .map_err(|e| io_err(format!("No se puede serializar la película efectiva: {e}")))?;
        file.write_all(b"\n")
            .map_err(|e| io_err(format!("No se puede escribir el temporal: {e}")))?;
        file.sync_all()
            .map_err(|e| io_err(format!("No se puede cerrar el temporal: {e}")))?;
    }
    let temp_text = temp_source.to_str().ok_or_else(|| {
        io_err("La ruta temporal del paquete no es UTF-8; la guía la necesita como texto")
    })?;
    let guide_dest = dest.join(VIDEO_NAME);
    let guide_text = guide_dest.to_str().ok_or_else(|| {
        io_err("La ruta de la guía no es UTF-8; el codificador la necesita como texto")
    })?;
    let guide_report = match &opts.sound {
        Some(request) => guide::run_with_sound(temp_text, guide_text, None, Some(request)),
        None => guide::run(temp_text, guide_text, None),
    }
    .map_err(PackageError::from_guide)?;
    let _ = fs::remove_file(&temp_source);
    let audio_present = guide_report.sound.is_some();
    // Imágenes clave: muestras reales del intervalo, con el render de
    // siempre sobre la vista del montaje efectivo.
    for keyframe in &keyframes {
        let placement = resolved
            .effective
            .locate(keyframe.frame)
            .map_err(PackageError::from_film)?;
        let view = package_view(&resolved.effective, &placement);
        let jpeg = render::jpeg(&view).map_err(|e| {
            io_err(format!(
                "No se puede codificar la imagen clave {}: {e}",
                keyframe.role
            ))
        })?;
        write_inside(dest, &keyframe.path, &jpeg)?;
    }
    let measures_text = serde_json::to_string_pretty(&resolved.measurements)
        .map_err(|e| io_err(format!("No se pueden serializar las mediciones: {e}")))?;
    write_inside(dest, MEASURES_NAME, format!("{measures_text}\n").as_bytes())?;
    // Sello: huella de cada fichero salvo el propio manifiesto.
    let mut names: Vec<String> = vec![VIDEO_NAME.to_string(), GUIDE_MANIFEST_NAME.to_string()];
    if audio_present {
        names.push(SOUND_NAME.to_string());
    }
    names.extend(keyframes.iter().map(|k| k.path.clone()));
    names.push(MEASURES_NAME.to_string());
    let mut files: Vec<PackageFile> = Vec::with_capacity(names.len());
    let mut by_path: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for name in &names {
        let (digest, bytes) = hash_file(&dest.join(name))?;
        by_path.insert(name.clone(), digest.clone());
        files.push(PackageFile {
            path: name.clone(),
            blake3: digest,
            bytes,
        });
    }
    let effective_shot = resolved
        .effective
        .shots
        .iter()
        .find(|s| s.id == opts.shot)
        .expect("plano efectivo");
    let rate = resolved.effective.rate();
    let frames = effective_shot.end - effective_shot.start;
    let manifest = PackageManifest {
        schema: SCHEMA.to_string(),
        version: VERSION,
        status: status.to_string(),
        film: resolved.effective.film.to_string(),
        revision: revision.clone(),
        base_revision: resolved.base_revision.clone(),
        shot: opts.shot.clone(),
        take_id: resolved.take_id.clone(),
        parent_take_id: resolved.parent_take_id.clone(),
        take_file_blake3: resolved.take_file_blake3.clone(),
        patch: resolved.patch.clone(),
        fps: resolved.effective.fps,
        frame_rate: rate,
        interval: PackageInterval {
            start: effective_shot.start,
            end: effective_shot.end,
            frames,
            world_origin: effective_shot.world_origin,
            world_end: effective_shot.world_origin + frames,
            duration_seconds: DurationSeconds::from(rate.time_at(u64::from(frames))),
        },
        camera: PackageCamera {
            end_cm: effective_shot.camera_end_cm,
            base_end_cm: base_shot.camera_end_cm,
        },
        permissions: PackagePermissions {
            usage: "ensayo local".to_string(),
            external_delivery: false,
            contains_credentials: false,
            note: "Paquete local de ensayo: ningún fichero incluye credenciales \
                   ni rutas de máquina, y no está pensado para envío externo"
                .to_string(),
        },
        provenance: PackageProvenance {
            generated_by: "saiakera package".to_string(),
            source_kind: source_kind.to_string(),
            source_file_name: Path::new(&opts.film_path)
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        },
        video_path: VIDEO_NAME.to_string(),
        keyframes,
        channels: PackageChannels {
            audio: if audio_present {
                PackageChannel {
                    presence: "present".to_string(),
                    path: Some(SOUND_NAME.to_string()),
                    blake3: by_path.get(SOUND_NAME).cloned(),
                    reason: None,
                }
            } else {
                PackageChannel {
                    presence: "absent".to_string(),
                    path: None,
                    blake3: None,
                    reason: Some(
                        "no solicitado: package sin --sonido no genera pista lateral".to_string(),
                    ),
                }
            },
            maps: PackageChannel {
                presence: "absent".to_string(),
                path: None,
                blake3: None,
                reason: Some(
                    "sin canal de mapas en esta versión: el paquete solo declara \
                     vídeo, imágenes clave y mediciones"
                        .to_string(),
                ),
            },
        },
        measurements_path: MEASURES_NAME.to_string(),
        files: files.clone(),
    };
    let manifest_text = serde_json::to_string_pretty(&manifest)
        .map_err(|e| io_err(format!("No se puede serializar el manifiesto: {e}")))?;
    write_inside(dest, MANIFEST_NAME, format!("{manifest_text}\n").as_bytes())?;
    Ok(PackageReport {
        schema: "saiakera.package-report.v1",
        package: dest.display().to_string(),
        manifest: dest.join(MANIFEST_NAME).display().to_string(),
        status,
        film: manifest.film.clone(),
        shot: opts.shot.clone(),
        revision,
        take_id: resolved.take_id.clone(),
        files: files.len(),
        audio_present,
    })
}

fn issue(code: &'static str, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        code,
        message: message.into(),
    }
}

/// Lee el manifiesto de un paquete ya situado donde sea: sin
/// manifiesto legible no hay informe, solo el error.
fn load_manifest(dir: &Path) -> Result<PackageManifest, PackageError> {
    let path = dir.join(MANIFEST_NAME);
    let raw = fs::read(&path).map_err(|e| {
        PackageError::new(
            INVALID_MANIFEST,
            format!("No se puede leer el manifiesto {}: {e}", path.display()),
        )
    })?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        PackageError::new(
            INVALID_MANIFEST,
            format!("El manifiesto no es JSON legible: {e}"),
        )
    })?;
    let schema = value.get("schema").and_then(|v| v.as_str());
    let version = value.get("version").and_then(|v| v.as_u64());
    if schema != Some(SCHEMA) || version != Some(u64::from(VERSION)) {
        return Err(PackageError::new(
            UNSUPPORTED_VERSION,
            format!(
                "El manifiesto declara schema={schema:?} version={version:?}; \
                 se soporta schema={SCHEMA} version={VERSION}"
            ),
        ));
    }
    serde_json::from_slice(&raw).map_err(|e| {
        PackageError::new(
            INVALID_MANIFEST,
            format!("El manifiesto no cumple el contrato: {e}"),
        )
    })
}

/// Valida un paquete ya movido a otro directorio: manifiesto y
/// versión, rutas relativas y contenidas, huellas de todos los
/// ficheros e imágenes clave dentro del intervalo. La vigencia solo
/// se contrasta si se aporta la revisión esperada.
pub fn run_validate(
    dir: &Path,
    expected_revision: Option<&str>,
) -> Result<ValidateReport, PackageError> {
    let manifest = load_manifest(dir)?;
    let mut errors: Vec<ValidationIssue> = Vec::new();
    if !matches!(manifest.status.as_str(), "aprobada" | "ensayo") {
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "El manifiesto declara el estado {:?}; solo cabe aprobada o ensayo",
                manifest.status
            ),
        ));
    }
    let interval = &manifest.interval;
    if interval.end <= interval.start || interval.frames != interval.end - interval.start {
        errors.push(issue(
            INVALID_MANIFEST,
            "El intervalo del manifiesto no cuadra con sus fotogramas",
        ));
    }
    // Rutas referenciadas que deben estar selladas en `files`.
    let listed: HashSet<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    let mut referenced: Vec<&str> = vec![
        manifest.video_path.as_str(),
        manifest.measurements_path.as_str(),
    ];
    referenced.extend(manifest.keyframes.iter().map(|k| k.path.as_str()));
    for channel in [&manifest.channels.audio, &manifest.channels.maps] {
        if channel.presence == "present"
            && let Some(path) = &channel.path
        {
            referenced.push(path.as_str());
        }
    }
    for path in &referenced {
        if safe_relative(path).is_err() {
            errors.push(issue(
                PATH_OUTSIDE_PACKAGE,
                format!("La ruta {path:?} no es relativa dentro del paquete"),
            ));
        } else if !listed.contains(path) {
            errors.push(issue(
                MISSING_FILE,
                format!("La ruta {path:?} no tiene huella declarada en el manifiesto"),
            ));
        }
    }
    // Huellas, con contención canónica sobre el directorio actual.
    let dir_canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut seen_paths: HashSet<&str> = HashSet::new();
    for entry in &manifest.files {
        if !seen_paths.insert(entry.path.as_str()) {
            errors.push(issue(
                INVALID_MANIFEST,
                format!("La ruta {:?} está sellada dos veces", entry.path),
            ));
            continue;
        }
        let rel = match safe_relative(&entry.path) {
            Ok(rel) => rel,
            Err(e) => {
                errors.push(issue(PATH_OUTSIDE_PACKAGE, e.message));
                continue;
            }
        };
        let joined = dir.join(&rel);
        let canon = match fs::canonicalize(&joined) {
            Ok(canon) => canon,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                errors.push(issue(
                    MISSING_FILE,
                    format!("Falta el fichero {} del paquete", entry.path),
                ));
                continue;
            }
            Err(e) => {
                errors.push(issue(
                    MISSING_FILE,
                    format!("No se puede acceder a {}: {e}", entry.path),
                ));
                continue;
            }
        };
        if !canon.starts_with(&dir_canon) {
            errors.push(issue(
                PATH_OUTSIDE_PACKAGE,
                format!(
                    "La ruta {:?} resuelve fuera del paquete ({})",
                    entry.path,
                    canon.display()
                ),
            ));
            continue;
        }
        match hash_file(&canon) {
            Ok((digest, bytes)) => {
                if digest != entry.blake3 || bytes != entry.bytes {
                    errors.push(issue(
                        HASH_MISMATCH,
                        format!(
                            "La huella de {} no coincide con el manifiesto \
                             (declarada {}, recalculada {})",
                            entry.path, entry.blake3, digest
                        ),
                    ));
                }
            }
            Err(e) => errors.push(issue(
                MISSING_FILE,
                format!("No se puede leer {}: {}", entry.path, e.message),
            )),
        }
    }
    // Imágenes clave dentro del intervalo declarado.
    for keyframe in &manifest.keyframes {
        let local_ok = keyframe.frame >= interval.start
            && keyframe.frame < interval.end
            && keyframe.local_frame == keyframe.frame - interval.start;
        let world_ok = keyframe.world_frame == interval.world_origin + keyframe.local_frame;
        if !local_ok || !world_ok {
            errors.push(issue(
                KEYFRAME_OUT_OF_RANGE,
                format!(
                    "La imagen {} (fotograma {}) no cuadra con el intervalo \
                     [{}, {}) del plano {}",
                    keyframe.role, keyframe.frame, interval.start, interval.end, manifest.shot
                ),
            ));
        }
    }
    // Vigencia: sin revisión esperada queda declarada sin verificar.
    let freshness = match expected_revision {
        None => "unverified",
        Some(expected) if expected == manifest.revision => "current",
        Some(expected) => {
            errors.push(issue(
                REVISION_MISMATCH,
                format!(
                    "La revisión esperada {expected} no es la del paquete ({}); \
                     la entrega se rechaza",
                    manifest.revision
                ),
            ));
            "mismatch"
        }
    };
    let integrity_valid = errors.iter().all(|i| i.code == REVISION_MISMATCH);
    let valid = integrity_valid && freshness != "mismatch";
    Ok(ValidateReport {
        schema: "saiakera.package-validate.v1",
        package: dir.display().to_string(),
        status: manifest.status.clone(),
        film: manifest.film.clone(),
        shot: manifest.shot.clone(),
        revision: manifest.revision.clone(),
        integrity_valid,
        freshness,
        expected_revision: expected_revision.map(str::to_string),
        valid,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::ExpectedMeasures;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai028-package-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn film_path() -> String {
        format!(
            "{}/examples/film-repara-libre.json",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// Parche verificable para B a 500 cm, construido desde `repair`
    /// igual que hace la búsqueda; todavía sin aceptar en el almacén.
    fn parche_500() -> FilmPatch {
        let film = film::load(&film_path()).unwrap();
        let report = film.repair("B", &[400, 500, 550, 900]).unwrap();
        let cand = report
            .candidates
            .iter()
            .find(|c| c.end_cm == 500)
            .expect("candidata evaluada");
        assert!(cand.eligible, "la candidata 500 debe ser elegible");
        FilmPatch::SetCameraEnd {
            shot: "B".into(),
            base_revision: film.revision(),
            end_cm: 500,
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

    fn opciones(dest: PathBuf, source: SourceKind, store: PathBuf) -> CreateOptions {
        CreateOptions {
            film_path: film_path(),
            shot: "B".to_string(),
            dest,
            source,
            store,
            expected_revision: None,
            sound: None,
        }
    }

    fn lee_manifiesto(dir: &Path) -> PackageManifest {
        let raw = fs::read(dir.join(MANIFEST_NAME)).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    #[test]
    fn el_original_es_ensayo_y_valida_tras_moverlo() {
        let dir = tmpdir("original");
        let store = dir.join("store");
        let dest = dir.join("paquete");
        let report = run_create(&opciones(dest.clone(), SourceKind::Original, store)).unwrap();
        assert_eq!(report.status, "ensayo");
        assert_eq!(report.take_id, None);
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.status, "ensayo");
        assert_eq!(manifest.take_id, None);
        assert_eq!(manifest.patch, None);
        assert_eq!(manifest.channels.audio.presence, "absent");
        assert!(manifest.channels.audio.reason.is_some());
        assert_eq!(manifest.channels.maps.presence, "absent");
        assert!(manifest.channels.maps.reason.is_some());
        assert_eq!(manifest.interval.start, 60);
        assert_eq!(manifest.interval.end, 120);
        for keyframe in &manifest.keyframes {
            assert!(
                keyframe.frame >= 60 && keyframe.frame < 120,
                "la clave {} sale del intervalo",
                keyframe.role
            );
        }
        let first = fs::read(dest.join("key-first.jpg")).unwrap();
        let critical = fs::read(dest.join("key-critical.jpg")).unwrap();
        assert_ne!(first, critical, "las muestras son fotogramas distintos");
        // Movido a otro directorio sigue validando, sin verificar vigencia.
        let moved = dir.join("movido").join("paquete");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&dest, &moved).unwrap();
        let validation = run_validate(&moved, None).unwrap();
        assert!(validation.valid, "{validation:?}");
        assert!(validation.integrity_valid);
        assert_eq!(validation.freshness, "unverified");
        let current = run_validate(&moved, Some(&report.revision)).unwrap();
        assert!(
            current.valid && current.freshness == "current",
            "{current:?}"
        );
    }

    #[test]
    fn la_toma_aceptada_se_empaqueta_como_aprobada() {
        let dir = tmpdir("aprobada");
        let store = dir.join("store");
        let film = film::load(&film_path()).unwrap();
        let accept =
            takes::accept(&film, &parche_500(), "B", &[400, 500, 550, 900], &store).unwrap();
        let dest = dir.join("paquete");
        let report = run_create(&opciones(
            dest.clone(),
            SourceKind::Take(accept.take_id.to_string()),
            store.clone(),
        ))
        .unwrap();
        assert_eq!(report.status, "aprobada");
        assert_eq!(report.take_id.as_deref(), Some(accept.take_id.as_str()));
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.status, "aprobada");
        assert_eq!(manifest.take_id.as_deref(), Some(accept.take_id.as_str()));
        assert_eq!(manifest.camera.end_cm, 500);
        assert_eq!(manifest.camera.base_end_cm, 400);
        assert_eq!(
            manifest.take_file_blake3.as_ref().map(|h| h.len()),
            Some(64)
        );
        assert!(manifest.patch.is_some());
        assert!(run_validate(&dest, None).unwrap().valid);
    }

    #[test]
    fn el_parche_sin_aceptar_solo_es_ensayo() {
        let dir = tmpdir("parche");
        let patch_path = dir.join("parche.json");
        fs::write(&patch_path, serde_json::to_string(&parche_500()).unwrap()).unwrap();
        let dest = dir.join("paquete");
        let report = run_create(&opciones(
            dest.clone(),
            SourceKind::Patch {
                patch_path,
                authorized_ends_cm: vec![400, 500, 550, 900],
            },
            dir.join("store"),
        ))
        .unwrap();
        assert_eq!(report.status, "ensayo");
        assert_eq!(report.take_id, None);
        let manifest = lee_manifiesto(&dest);
        assert_eq!(manifest.status, "ensayo");
        assert_eq!(manifest.provenance.source_kind, "patch");
        assert_eq!(manifest.camera.end_cm, 500);
        assert!(manifest.patch.is_some());
        assert!(run_validate(&dest, None).unwrap().valid);
    }

    #[test]
    fn una_huella_alterada_invalida_el_paquete() {
        let dir = tmpdir("huella");
        let dest = dir.join("paquete");
        run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap();
        let measures = dest.join(MEASURES_NAME);
        let mut bytes = fs::read(&measures).unwrap();
        bytes[0] ^= 0xff;
        fs::write(&measures, &bytes).unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(
            !validation.valid && !validation.integrity_valid,
            "{validation:?}"
        );
        assert!(
            validation.errors.iter().any(|e| e.code == HASH_MISMATCH),
            "{validation:?}"
        );
    }

    #[test]
    fn una_ruta_fuera_del_paquete_invalida_el_paquete() {
        let dir = tmpdir("ruta");
        let dest = dir.join("paquete");
        run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap();
        let path = dest.join(MANIFEST_NAME);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["files"][0]["path"] = serde_json::json!("../fuera.mp4");
        fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        let validation = run_validate(&dest, None).unwrap();
        assert!(
            !validation.valid && !validation.integrity_valid,
            "{validation:?}"
        );
        assert!(
            validation
                .errors
                .iter()
                .any(|e| e.code == PATH_OUTSIDE_PACKAGE),
            "{validation:?}"
        );
    }

    #[test]
    fn la_revision_esperada_distinta_rechaza_y_la_ausente_no_verifica() {
        let dir = tmpdir("revision");
        let dest = dir.join("paquete");
        let report = run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap();
        let wrong = "0".repeat(64);
        let validation = run_validate(&dest, Some(&wrong)).unwrap();
        assert!(!validation.valid, "{validation:?}");
        assert!(validation.integrity_valid, "{validation:?}");
        assert_eq!(validation.freshness, "mismatch");
        assert_eq!(
            validation.expected_revision.as_deref(),
            Some(wrong.as_str())
        );
        // Al crear: sin directorio y con error claro.
        let blocked = dir.join("bloqueado");
        let mut opts = opciones(blocked.clone(), SourceKind::Original, dir.join("store"));
        opts.expected_revision = Some(wrong.clone());
        let err = run_create(&opts).unwrap_err();
        assert_eq!(err.code, REVISION_MISMATCH);
        assert!(!blocked.exists());
        let _ = report;
    }

    #[test]
    fn un_destino_ocupado_se_rechaza_sin_tocarlo() {
        let dir = tmpdir("ocupado");
        let dest = dir.join("paquete");
        fs::create_dir_all(&dest).unwrap();
        fs::write(dest.join("previo.txt"), b"no tocar").unwrap();
        let err = run_create(&opciones(
            dest.clone(),
            SourceKind::Original,
            dir.join("store"),
        ))
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(dest.join("previo.txt")).unwrap(), b"no tocar");
    }
}
