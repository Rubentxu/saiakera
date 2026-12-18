//! Rehearsal of the surprise with a viewer who does not know the ending
//! (SAI-017): blind package, response capture and delivery of the rest.
//!
//! This module does NOT act as viewer: whoever operates it knows the
//! rehearsal's internals. Its delivery is the blind package and the capture
//! protocol; the real blind session is later run by a person without
//! context (human or synthetic) over the verified package.
//!
//! Package shape (new directory, never overwritten):
//!
//! ```text
//! <destino>/
//!   proyeccion.json       neutral manifest, with hashes
//!   proyeccion01.mp4      first projection: frames [0, cut)
//!   preguntas.txt         neutral questions, no expected answers
//!   respuesta.json        free response, created after the first
//!                         projection and BEFORE delivering the rest
//!   proyeccion02.mp4      rest from `cut`; only appears with
//!                         `deliver_revelation`, after the response
//!   entrega.json          seal of the rest delivery
//!   comparacion.json      before/after hypothesis, after seeing the rest
//! ```
//!
//! Rules the code enforces:
//!
//! - The cut must fall on a shot boundary of the montage clock
//!   (`valid_cut`): the first projection includes up to
//!   `cut - 1` and no frame `>= cut` enters its content.
//!   In El paso, `cut = 576`: last included frame, F575, and the
//!   shot starting at F576 stays out of the initial package.
//! - The initial package does not contain the rest: `generate_revelation`
//!   writes the rest MP4 in the operator's custody, outside the
//!   package, and `deliver_revelation` copies it inside only if a
//!   valid saved response already exists (injectable clock:
//!   `saved_at <= delivered_at`). No response, error and no copy.
//! - The response is immutable: a second write is rejected, and
//!   saving a response "before" after delivering the rest is too.
//!   Each record's instant comes from the caller's injected clock;
//!   this module never reads the system clock.
//! - Geometric separation (AC3): no viewer record has
//!   verdict fields nor feeds `check-film`. The function
//!   `geometric_evaluation_state` declares `not_evaluated` when no
//!   associated geometric review is provided, whatever the saved
//!   opinion says. An opinion never approves a shot.
//!
//! Cleanup (AC1): the manifest carries no shot or film identifiers
//!   nor titles (only frames, fps, duration and hashes),
//!   names are neutral and the MP4 is remuxed without input metadata
//!   (`-map_metadata -1`, stream copy without re-encoding). The only TAG
//!   that may remain in the container is ffmpeg's `encoder=Lavf<version>`,
//!   which names neither the rehearsal nor any sequence. The rehearsal
//!   document's camera notes only exist in the intermediate rehearsal
//!   manifest, which lives in a temporary work directory
//!   and is removed: it never enters the package.
//!
//! Surface deliberately without CLI in this increment: this module
//!   is declared from `modules` —not from `main.rs`, reserved to
//!   SAI-026's parallel wave— and command wiring remains as next step
//!   after integrating it (SAI-019 criterion). The API is
//!   what that wiring will consume as is.
use super::SceneError;
use super::rehearsal::{self, Rehearsal};
use crate::film::FilmError;
use crate::package::DurationSeconds;
use crate::render::Apariencia;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Identifier of the blind package manifest schema.
pub const SCHEMA: &str = "saiakera.ciego.v1";
/// Manifest version this code writes and accepts.
pub const VERSION: u32 = 1;
/// Identifier of the viewer response schema.
pub const RESPONSE_SCHEMA: &str = "saiakera.ciego-respuesta.v1";
/// Identifier of the rest delivery seal schema.
pub const DELIVERY_SCHEMA: &str = "saiakera.ciego-entrega.v1";
/// Identifier of the before/after comparison schema.
pub const COMPARISON_SCHEMA: &str = "saiakera.ciego-comparacion.v1";

/// The destination already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The directory is not a blind package (manifest missing or surplus).
pub const INVALID_PACKAGE: &str = "invalid_package";
/// The manifest does not meet the contract or declares another version.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// The response record does not meet its contract.
pub const INVALID_RESPONSE: &str = "invalid_response";
/// The declared provenance does not meet its contract.
pub const INVALID_PROVENANCE: &str = "invalid_provenance";
/// The cut does not coincide with a montage shot boundary.
pub const CUT_NOT_ALIGNED: &str = "cut_not_aligned";
/// Delivery of the rest requested with no previously saved response.
pub const RESPONSE_REQUIRED: &str = "response_required";
/// A saved response already exists: it is immutable.
pub const RESPONSE_EXISTS: &str = "response_exists";
/// The rest was already delivered: no a-posteriori "before" response fits.
pub const REVELATION_ALREADY_DELIVERED: &str = "revelation_already_delivered";
/// Comparison requested before delivering the rest.
pub const REVELATION_NOT_DELIVERED: &str = "revelation_not_delivered";
/// A saved comparison already exists: it is immutable.
pub const COMPARISON_EXISTS: &str = "comparison_exists";
/// The injected clock contradicts the save → deliver order.
pub const CLOCK_INCONSISTENT: &str = "clock_inconsistent";
/// A file's hash does not match the manifest's.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// A declared file is not in the package.
pub const MISSING_FILE: &str = "missing_file";
/// A file foreign to the package shapes appears.
pub const UNEXPECTED_FILE: &str = "unexpected_file";
/// A path leaves the package or has a suspicious shape.
pub const PATH_OUTSIDE_PACKAGE: &str = "path_outside_package";
/// The encoder or metadata cleaner cannot be launched.
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// The encoder or cleaner finished with error.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// The published MP4 does not carry the expected frames.
pub const FRAME_COUNT_MISMATCH: &str = "frame_count_mismatch";
/// Input/output failure publishing the package or a record.
pub const IO_ERROR: &str = "io_error";

/// Name of the neutral manifest inside the package.
pub const MANIFEST_NAME: &str = "proyeccion.json";
/// Name of the first projection inside the package.
pub const FIRST_VIDEO_NAME: &str = "proyeccion01.mp4";
/// Name of the rest inside the package, only after delivery.
pub const REST_VIDEO_NAME: &str = "proyeccion02.mp4";
/// Name of the neutral questions inside the package.
pub const QUESTIONS_NAME: &str = "preguntas.txt";
/// Name of the response record inside the package.
pub const RESPONSE_NAME: &str = "respuesta.json";
/// Name of the delivery seal inside the package.
pub const DELIVERY_NAME: &str = "entrega.json";
/// Name of the comparison inside the package.
pub const COMPARISON_NAME: &str = "comparacion.json";

/// Files that may exist in a blind package. Any other
/// name when validating is a detectable anomaly, not a detail.
const KNOWN_NAMES: [&str; 7] = [
    MANIFEST_NAME,
    FIRST_VIDEO_NAME,
    REST_VIDEO_NAME,
    QUESTIONS_NAME,
    RESPONSE_NAME,
    DELIVERY_NAME,
    COMPARISON_NAME,
];

/// Tokens no visible text of the initial package may contain:
/// they would name the rehearsal, its script or the reserved moment.
/// Validation searches them in the manifest and the questions.
const FORBIDDEN_TOKENS: [&str; 7] = [
    "el-paso", "el_paso", "sorpresa", "revelac", "s09", "guion", "puente",
];

/// Geometric evaluation state when no review is provided:
/// the viewer's opinion never changes it.
pub const NOT_EVALUATED: &str = "sin_evaluar";
/// State when the caller provides the associated geometric review.
/// This module neither computes nor modifies it: it only declares it present.
pub const WITH_REVIEW: &str = "con_revision";

/// Neutral questions for the viewer, as published in
/// `preguntas.txt`. No leading options nor expected answers and
/// no naming the rest by its content: only "the rest".
pub const QUESTIONS_TEXT: &str = "\
Preguntas para responder después de la proyección

Vea la proyección completa sin pausas. Cuando termine, escriba su
respuesta donde se le indique. Más tarde se le mostrará el resto y
podrá anotar si su interpretación cambió.

1. ¿Qué cree que ha estado viendo?
2. ¿Qué espera que ocurra a continuación?
3. ¿En qué instante de la proyección se formó su interpretación
   principal? Si lo recuerda, incluya también el instante en que
   cambió, si es que cambió.
";

/// Blind package error with stable client code.
#[derive(Debug, Clone)]
pub struct BlindError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl BlindError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    fn from_montaje(e: SceneError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
    fn from_film(e: FilmError) -> Self {
        Self {
            code: e.code,
            message: e.message,
        }
    }
}
impl fmt::Display for BlindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for BlindError {}
impl Serialize for BlindError {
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

/// A package file with its hash. The manifest does not list
/// itself: it is sealed after computing all other hashes.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SealedFile {
    /// Path relative to the package.
    pub path: String,
    /// Blake3 hash of the content.
    pub blake3: String,
    /// Size in bytes.
    pub bytes: u64,
}

/// Neutral package manifest (`proyeccion.json`). It carries no
/// film identifier, nor shot identifiers, nor titles: only what
/// the observable projection confirms (frames, rate, duration,
/// hashes). Later records are not listed here; each one
/// seals in the next one it references.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlindManifest {
    /// Identifier of the manifest schema.
    pub schema: String,
    /// Version of the manifest format.
    pub version: u32,
    /// Neutral name of this projection.
    #[serde(rename = "proyeccion", alias = "projection")]
    pub projection: String,
    /// Video of the first projection, relative to the package.
    pub video: String,
    /// Frames of the first projection (`last_frame + 1`).
    #[serde(rename = "fotogramas", alias = "frames")]
    pub frames: u32,
    /// Last montage frame included in the projection.
    #[serde(rename = "ultimo_fotograma", alias = "last_frame")]
    pub last_frame: u32,
    /// Frames per second of the encoding.
    pub fps: u16,
    /// Exact duration at the montage rate, as a reduced fraction.
    #[serde(rename = "duracion_segundos", alias = "duration_seconds")]
    pub duration_seconds: DurationSeconds,
    /// Neutral questions, relative to the package.
    #[serde(rename = "preguntas", alias = "questions")]
    pub questions: String,
    /// Hash of each initial file except the manifest.
    #[serde(rename = "archivos", alias = "files")]
    pub files: Vec<SealedFile>,
}

/// Declared provenance of a viewer record. `kind` distinguishes
/// the external person from the synthetic agent; `description` is a
/// free brief label, with no enforceable real identity.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    /// `humano` (external viewer) or `sintetico` (agent or system); published v1 values.
    pub kind: String,
    /// Free label of who responds, no real identity required.
    #[serde(rename = "descripcion", alias = "description")]
    pub description: String,
}

/// Free viewer response (`respuesta.json`), saved before
/// delivering the rest. No verdict fields: this document
/// never approves or fails any shot.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewerResponse {
    /// Identifier of the response schema.
    pub schema: String,
    /// Version of the response format.
    pub version: u32,
    /// Free text of the response.
    #[serde(rename = "texto", alias = "text")]
    pub text: String,
    /// Instant of the projection the viewer notes, free
    /// (e.g. "minuto 0:12" or a frame), if noted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "instante_en_proyeccion", alias = "instant_in_projection")]
    pub instant_in_projection: Option<String>,
    /// Instant of saving, from the caller's injected clock.
    #[serde(rename = "guardada_en", alias = "saved_at")]
    pub saved_at: String,
    /// Marker computed when saving: the rest had not yet been
    /// delivered. It is not data the viewer declares.
    #[serde(rename = "antes_de_revelacion", alias = "before_revelation")]
    pub before_revelation: bool,
    /// Who responds, as declared when saving.
    #[serde(rename = "procedencia", alias = "provenance")]
    pub provenance: Provenance,
}

/// Seal of the rest delivery (`entrega.json`): proof that the
/// response preceded delivery, with both hashes.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    /// Identifier of the seal schema.
    pub schema: String,
    /// Version of the seal format.
    pub version: u32,
    /// Instant of delivery, from the caller's injected clock.
    #[serde(rename = "entregada_en", alias = "delivered_at")]
    pub delivered_at: String,
    /// Instant when the previous response was saved.
    #[serde(rename = "respuesta_guardada_en", alias = "response_saved_at")]
    pub response_saved_at: String,
    /// Blake3 hash of `respuesta.json` at delivery.
    #[serde(rename = "respuesta_blake3", alias = "response_blake3")]
    pub response_blake3: String,
    /// Video of the delivered rest, relative to the package.
    pub video: String,
    /// Blake3 hash of the delivered video.
    pub video_blake3: String,
}

/// Sealed reference to the previous response, for the comparison.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResponseReference {
    /// File of the response, relative to the package.
    #[serde(rename = "archivo", alias = "file")]
    pub file: String,
    /// Instant of saving of the referenced response.
    #[serde(rename = "guardada_en", alias = "saved_at")]
    pub saved_at: String,
    /// Blake3 hash of the referenced response.
    pub blake3: String,
}

/// Before/after comparison (`comparacion.json`), in a document
/// separate from the geometric result and with no verdicts.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    /// Identifier of the comparison schema.
    pub schema: String,
    /// Version of the comparison format.
    pub version: u32,
    /// Previous hypothesis: copy of the previous response text.
    #[serde(rename = "hipotesis_antes", alias = "hypothesis_before")]
    pub hypothesis_before: String,
    /// Later hypothesis, written after seeing the rest.
    #[serde(rename = "hipotesis_despues", alias = "hypothesis_after")]
    pub hypothesis_after: String,
    /// Instant of the change the viewer notes, if noted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "instante_del_cambio", alias = "instant_of_change")]
    pub instant_of_change: Option<String>,
    /// Sealed reference to the previous response.
    #[serde(rename = "respuesta", alias = "response")]
    pub response: ResponseReference,
    /// Instant of saving this comparison, from the injected clock.
    #[serde(rename = "guardada_en", alias = "saved_at")]
    pub saved_at: String,
    /// Who compares, as declared when saving.
    #[serde(rename = "procedencia", alias = "provenance")]
    pub provenance: Provenance,
}

/// Package construction report (`build`).
#[derive(Clone, Debug, Serialize)]
pub struct BuildReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Created package directory, as requested by the operator.
    #[serde(rename = "paquete", alias = "package")]
    pub package: String,
    /// Published neutral manifest, relative to the package.
    #[serde(rename = "manifiesto", alias = "manifest")]
    pub manifest: &'static str,
    /// Video of the first projection, relative to the package.
    pub video: &'static str,
    /// Frames included in the first projection.
    #[serde(rename = "fotogramas", alias = "frames")]
    pub frames: u32,
    /// Last montage frame included.
    #[serde(rename = "ultimo_fotograma", alias = "last_frame")]
    pub last_frame: u32,
    /// Frames per second.
    pub fps: u16,
    /// Files sealed in the manifest, the manifest does not count.
    #[serde(rename = "archivos", alias = "files")]
    pub files: usize,
}

/// Rest generation in custody report (`generate_revelation`).
#[derive(Clone, Debug, Serialize)]
pub struct GenerateRestReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Generated rest video, as requested by the operator.
    pub video: String,
    /// Frames of the rest, from the cut to the end.
    #[serde(rename = "fotogramas", alias = "frames")]
    pub frames: u32,
    /// First montage frame included in the rest.
    #[serde(rename = "primer_fotograma", alias = "first_frame")]
    pub first_frame: u32,
}

/// Saved response report (`save_response`).
#[derive(Clone, Debug, Serialize)]
pub struct SaveResponseReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Published record, relative to the package.
    #[serde(rename = "respuesta", alias = "response")]
    pub response: &'static str,
    /// Instant of saving, from the injected clock.
    #[serde(rename = "guardada_en", alias = "saved_at")]
    pub saved_at: String,
    /// Blake3 hash of the published record.
    pub blake3: String,
}

/// Rest delivery report (`deliver_revelation`).
#[derive(Clone, Debug, Serialize)]
pub struct DeliverReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Video of the delivered rest, relative to the package.
    pub video: &'static str,
    /// Delivery seal, relative to the package.
    #[serde(rename = "entrega", alias = "delivery")]
    pub delivery: &'static str,
    /// Instant of delivery, from the injected clock.
    #[serde(rename = "entregada_en", alias = "delivered_at")]
    pub delivered_at: String,
    /// Instant of saving of the previous response.
    #[serde(rename = "respuesta_guardada_en", alias = "response_saved_at")]
    pub response_saved_at: String,
}

/// Saved comparison report (`save_comparison`).
#[derive(Clone, Debug, Serialize)]
pub struct SaveComparisonReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Published comparison, relative to the package.
    #[serde(rename = "comparacion", alias = "comparison")]
    pub comparison: &'static str,
    /// Instant of saving, from the injected clock.
    #[serde(rename = "guardada_en", alias = "saved_at")]
    pub saved_at: String,
    /// Blake3 hash of the published comparison.
    pub blake3: String,
}

/// A problem when validating a package.
#[derive(Clone, Debug, Serialize)]
pub struct ValidationIssue {
    /// Stable code of the problem.
    pub code: &'static str,
    /// Readable explanation of the problem.
    pub message: String,
}

/// Validation report (`validate_package`): integrity of the package
/// as it is now, moved or not. It never mixes geometric verdicts:
/// this package contains none.
#[derive(Clone, Debug, Serialize)]
pub struct ValidateReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Validated directory, as requested by the operator.
    #[serde(rename = "paquete", alias = "package")]
    pub package: String,
    /// Declared frames of the first projection.
    #[serde(rename = "fotogramas", alias = "frames")]
    pub frames: u32,
    /// Last montage frame included in it.
    #[serde(rename = "ultimo_fotograma", alias = "last_frame")]
    pub last_frame: u32,
    /// Whether the previous response exists in the package.
    #[serde(rename = "hay_respuesta", alias = "has_response")]
    pub has_response: bool,
    /// Whether the rest was already delivered in the package.
    #[serde(rename = "resto_entregado", alias = "rest_delivered")]
    pub rest_delivered: bool,
    /// Whether structure, paths and hashes are intact.
    pub valid: bool,
    /// Problems found; empty when there are none.
    pub errors: Vec<ValidationIssue>,
}

fn io_err(message: impl Into<String>) -> BlindError {
    BlindError::new(IO_ERROR, message)
}

/// Blake3 hash and size of an already written file.
fn hash_file(path: &Path) -> Result<(String, u64), BlindError> {
    let bytes = fs::read(path)
        .map_err(|e| io_err(format!("Cannot read {} to seal it: {e}", path.display())))?;
    Ok((
        blake3::hash(&bytes).to_hex().to_string(),
        bytes.len() as u64,
    ))
}

/// Relative contained path: no absolutes, no `..`, no anchors.
fn safe_relative(raw: &str) -> Result<PathBuf, BlindError> {
    let path = Path::new(raw);
    let contained = !raw.is_empty()
        && !path.is_absolute()
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    if contained {
        Ok(path.to_path_buf())
    } else {
        Err(BlindError::new(
            PATH_OUTSIDE_PACKAGE,
            format!("The path {raw:?} is not a relative path inside the package"),
        ))
    }
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Publishes a temporary next to its destination without overwriting: the
/// hard link fails if the destination appeared meanwhile.
fn publish_new(temp: &Path, dest: &Path, exists_code: &'static str) -> Result<(), BlindError> {
    match fs::hard_link(temp, dest) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(BlindError::new(
            exists_code,
            format!("The destination already exists: {}", dest.display()),
        )),
        Err(e) => Err(io_err(format!("Cannot publish {}: {e}", dest.display()))),
    }
}

/// Writes a JSON document to a new destination in the given directory,
/// never overwriting what already existed (temporary + hard link).
fn write_new_json(
    directory: &Path,
    name: &str,
    value: &impl Serialize,
    exists_code: &'static str,
) -> Result<(String, u64), BlindError> {
    let dest = directory.join(name);
    if dest.exists() {
        return Err(BlindError::new(
            exists_code,
            format!("The destination already exists: {}", dest.display()),
        ));
    }
    let temp = directory.join(format!(".blind-tmp-{}-{name}.part", std::process::id()));
    let written = (|| -> Result<(), BlindError> {
        let mut file = fs::File::create(&temp)
            .map_err(|e| io_err(format!("Cannot create the temporary of {name}: {e}")))?;
        serde_json::to_writer_pretty(&mut file, value)
            .map_err(|e| io_err(format!("Cannot write {name}: {e}")))?;
        file.write_all(b"\n")
            .map_err(|e| io_err(format!("Cannot write {name}: {e}")))?;
        file.sync_all()
            .map_err(|e| io_err(format!("Cannot close {name}: {e}")))
    })();
    if let Err(e) = written {
        remove_quiet(&temp);
        return Err(e);
    }
    if let Err(e) = publish_new(&temp, &dest, exists_code) {
        remove_quiet(&temp);
        return Err(e);
    }
    hash_file(&dest)
}

/// Reserves a temporary work directory next to the destination, without
/// stepping on anything existing; the caller removes it when done.
fn reserve_workdir(parent: &Path) -> Result<PathBuf, BlindError> {
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent).map_err(|e| {
            io_err(format!(
                "Cannot create the directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    for i in 0..1000u32 {
        let candidate = parent.join(format!(".blind-work-{}-{i}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io_err(format!(
                    "Cannot create the temporary directory next to {}: {e}",
                    parent.display()
                )));
            }
        }
    }
    Err(io_err(format!(
        "No free temporary name remains next to {}",
        parent.display()
    )))
}

/// Checks the cut on the montage clock: `cut` is the boundary
/// between the first projection and the rest, and must coincide with the
/// end of one shot and the start of the next. Returns the last
/// frame of the first projection (`cut - 1`).
fn check_cut(doc: &Rehearsal, cut: u32) -> Result<u32, BlindError> {
    let film = &doc.film;
    let frames = film.frames();
    if cut == 0 || cut >= frames {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            format!(
                "The cut {cut} does not split the montage of {frames} frames: \
                 the first projection and the rest need frames"
            ),
        ));
    }
    let before = film.locate(cut - 1).map_err(BlindError::from_film)?;
    let after = film.locate(cut).map_err(BlindError::from_film)?;
    if before.shot.end != cut || after.shot.start != cut {
        return Err(BlindError::new(
            CUT_NOT_ALIGNED,
            format!(
                "The cut F{cut} falls inside a shot: the previous shot \
                 continues until F{} and the next starts at F{}; the first \
                 projection must end exactly on a boundary",
                before.shot.end, after.shot.start
            ),
        ));
    }
    Ok(cut - 1)
}

/// Rehearsal document trimmed to shots `[0, cut)`, to
/// encode only the first projection reusing `rehearsal`.
/// It is an internal work document: its rehearsal manifest lives
/// in the temporary directory and never enters the package. Camera
/// notes and rules/events are removed, describing the full montage
/// and not needed to encode the stretch.
fn subdoc_until(doc: &Rehearsal, cut: u32) -> Rehearsal {
    let mut sub = doc.clone();
    sub.name = "projection-a".to_string();
    sub.film.film = "projection-a".into();
    sub.film.shots.retain(|s| s.end <= cut);
    let ids: BTreeSet<&str> = sub.film.shots.iter().map(|s| s.id.as_str()).collect();
    sub.cameras.retain(|c| ids.contains(c.id.as_str()));
    for plano in &mut sub.cameras {
        plano.note = None;
    }
    sub.samples.retain(|m| *m < cut);
    sub.film.rules = None;
    sub.film.events.clear();
    sub
}

/// Rehearsal document trimmed to shots `[cut, total)`, with
/// the montage rebased to 0 and the world clock intact in each
/// shot, to encode only the rest reusing `rehearsal`.
fn subdoc_from(doc: &Rehearsal, cut: u32) -> Rehearsal {
    let mut sub = doc.clone();
    sub.name = "projection-b".to_string();
    sub.film.film = "projection-b".into();
    sub.film.shots.retain(|s| s.start >= cut);
    for shot in &mut sub.film.shots {
        shot.start -= cut;
        shot.end -= cut;
    }
    let ids: BTreeSet<&str> = sub.film.shots.iter().map(|s| s.id.as_str()).collect();
    sub.cameras.retain(|c| ids.contains(c.id.as_str()));
    for plano in &mut sub.cameras {
        plano.note = None;
    }
    sub.samples = sub
        .samples
        .iter()
        .filter(|m| **m >= cut)
        .map(|m| m - cut)
        .collect();
    sub.film.rules = None;
    sub.film.events.clear();
    sub
}

/// Remuxes an already encoded MP4 without input metadata (stream
/// copy, no re-encoding): the destination keeps the exact frames
/// and no inherited title or comment. The `encoder` TAG the muxer
/// writes only carries the ffmpeg version.
fn strip_metadata(origen: &Path, destination: &Path) -> Result<(), BlindError> {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(origen)
        .args([
            "-map",
            "0:v:0",
            "-c:v",
            "copy",
            "-an",
            "-map_metadata",
            "-1",
            "-f",
            "mp4",
        ])
        .arg(destination)
        .status()
        .map_err(|e| {
            BlindError::new(
                ENCODER_UNAVAILABLE,
                format!("Cannot launch the ffmpeg metadata cleaner: {e}"),
            )
        })?;
    if !status.success() {
        return Err(BlindError::new(
            ENCODER_FAILED,
            format!(
                "The metadata cleaner finished with {status} on {}",
                origen.display()
            ),
        ));
    }
    Ok(())
}

/// Counts MP4 frames with ffprobe when available
/// (`None` otherwise: the prior codec attribution already fixed the count
/// and the caller always checks it).
fn count_frames(path: &Path) -> Option<u32> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse::<u32>().ok()
}

/// Encodes a trimmed document reusing `rehearsal::generate`
/// towards the work directory, cleans the result's metadata and
/// checks the frame count three ways: the rehearsal report,
/// ffprobe when available, and the expected count. Returns the
/// clean MP4 path inside the work directory; the intermediate
/// rehearsal manifest stays there and is removed outside.
fn encode_span(
    subdoc: &Rehearsal,
    trabajo: &Path,
    name: &str,
    expected: u32,
    apariencia: &Apariencia,
) -> Result<PathBuf, BlindError> {
    let origen = trabajo.join(format!("{name}.source.mp4"));
    let limpio = trabajo.join(format!("{name}.mp4"));
    let report = rehearsal::generate(
        subdoc,
        origen
            .to_str()
            .ok_or_else(|| io_err("The encoding temporary path is not UTF-8"))?,
        apariencia,
    )
    .map_err(BlindError::from_montaje)?;
    if report.frames != expected {
        return Err(BlindError::new(
            FRAME_COUNT_MISMATCH,
            format!(
                "The trimmed rehearsal encoded {} frames and {expected} were expected",
                report.frames
            ),
        ));
    }
    strip_metadata(&origen, &limpio)?;
    if let Some(n) = count_frames(&limpio)
        && n != expected
    {
        return Err(BlindError::new(
            FRAME_COUNT_MISMATCH,
            format!("The clean MP4 carries {n} decoded frames and {expected} were expected"),
        ));
    }
    remove_quiet(&origen);
    remove_quiet(Path::new(&report.manifest));
    Ok(limpio)
}

/// Builds the blind package in `destination` (new directory, never
/// overwritten): first projection with frames `[0, cut)` of the
/// montage, neutral questions and neutral manifest with hashes.
/// The rest is not generated here: it stays in the operator's custody
/// with [`generate_revelation`] and only enters with [`deliver_revelation`]
/// after the response. On any failure no partial package remains.
pub fn build(
    doc: &Rehearsal,
    destination: &Path,
    cut: u32,
    apariencia: &Apariencia,
) -> Result<BuildReport, BlindError> {
    doc.validate().map_err(BlindError::from_montaje)?;
    if destination.exists() {
        return Err(BlindError::new(
            DESTINATION_EXISTS,
            format!("The destination already exists: {}", destination.display()),
        ));
    }
    let ultimo = check_cut(doc, cut)?;
    let parent = destination.parent().unwrap_or_else(|| Path::new(""));
    let trabajo = reserve_workdir(parent)?;
    let resultado = (|| -> Result<BuildReport, BlindError> {
        let subdoc = subdoc_until(doc, cut);
        let limpio = encode_span(&subdoc, &trabajo, "first", cut, apariencia)?;
        fs::create_dir(destination).map_err(|e| {
            io_err(format!(
                "Cannot create the package at {}: {e}",
                destination.display()
            ))
        })?;
        let dentro = (|| -> Result<BuildReport, BlindError> {
            fs::copy(&limpio, destination.join(FIRST_VIDEO_NAME)).map_err(|e| {
                io_err(format!(
                    "Cannot copy the first projection to the package: {e}"
                ))
            })?;
            fs::write(destination.join(QUESTIONS_NAME), QUESTIONS_TEXT)
                .map_err(|e| io_err(format!("Cannot write {QUESTIONS_NAME}: {e}")))?;
            let mut files = Vec::new();
            for name in [FIRST_VIDEO_NAME, QUESTIONS_NAME] {
                let (blake3, bytes) = hash_file(&destination.join(name))?;
                files.push(SealedFile {
                    path: name.to_string(),
                    blake3,
                    bytes,
                });
            }
            let manifest = BlindManifest {
                schema: SCHEMA.to_string(),
                version: VERSION,
                projection: "projection01".to_string(),
                video: FIRST_VIDEO_NAME.to_string(),
                frames: cut,
                last_frame: ultimo,
                fps: doc.film.fps,
                duration_seconds: DurationSeconds::from(doc.film.time_at_frame(u64::from(cut))),
                questions: QUESTIONS_NAME.to_string(),
                files,
            };
            let total = manifest.files.len();
            write_new_json(destination, MANIFEST_NAME, &manifest, DESTINATION_EXISTS)?;
            Ok(BuildReport {
                schema: SCHEMA,
                package: destination.display().to_string(),
                manifest: MANIFEST_NAME,
                video: FIRST_VIDEO_NAME,
                frames: cut,
                last_frame: ultimo,
                fps: doc.film.fps,
                files: total,
            })
        })();
        if dentro.is_err() {
            let _ = fs::remove_dir_all(destination);
        }
        dentro
    })();
    let _ = fs::remove_dir_all(&trabajo);
    resultado
}

/// Generates the rest of the montage from `cut` at `video_destination`
/// (new file, outside the package, in the operator's custody),
/// with metadata cleaned like the first projection.
/// It delivers nothing to the viewer: that is [`deliver_revelation`].
pub fn generate_revelation(
    doc: &Rehearsal,
    video_destination: &Path,
    cut: u32,
    apariencia: &Apariencia,
) -> Result<GenerateRestReport, BlindError> {
    doc.validate().map_err(BlindError::from_montaje)?;
    if video_destination.exists() {
        return Err(BlindError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination already exists: {}",
                video_destination.display()
            ),
        ));
    }
    check_cut(doc, cut)?;
    let total = doc.film.frames();
    let expected = total - cut;
    let parent = video_destination.parent().unwrap_or_else(|| Path::new(""));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent).map_err(|e| {
            io_err(format!(
                "Cannot create the directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    let trabajo = reserve_workdir(parent)?;
    let resultado = (|| -> Result<GenerateRestReport, BlindError> {
        let subdoc = subdoc_from(doc, cut);
        let limpio = encode_span(&subdoc, &trabajo, "rest", expected, apariencia)?;
        // No partials or overwriting under race (SAI-040): the copy
        // goes to a temporary next to the destination and is published by
        // link (`crate::publish`); a destination appearing meanwhile is
        // respected instead of being truncated with `fs::copy`.
        crate::publish::publish_copy(&limpio, video_destination).map_err(|e| {
            io_err(format!(
                "Cannot copy the rest to {}: {e}",
                video_destination.display()
            ))
        })?;
        Ok(GenerateRestReport {
            schema: SCHEMA,
            video: video_destination.display().to_string(),
            frames: expected,
            first_frame: cut,
        })
    })();
    let _ = fs::remove_dir_all(&trabajo);
    resultado
}

/// Reads a package's neutral manifest, with its strict contract.
fn read_manifest(package: &Path) -> Result<BlindManifest, BlindError> {
    let ruta = package.join(MANIFEST_NAME);
    let directory = package.display();
    let raw = fs::read(&ruta).map_err(|e| {
        BlindError::new(
            INVALID_PACKAGE,
            format!(
                "Cannot read the manifest {}: {e}; \
                 is {directory} a blind package?",
                ruta.display()
            ),
        )
    })?;
    let manifest: BlindManifest = serde_json::from_slice(&raw).map_err(|e| {
        BlindError::new(
            INVALID_MANIFEST,
            format!("The manifest does not meet the contract: {e}"),
        )
    })?;
    if manifest.schema != SCHEMA || manifest.version != VERSION {
        return Err(BlindError::new(
            INVALID_MANIFEST,
            format!(
                "The manifest declares {}/{} and {SCHEMA}/{VERSION} were expected",
                manifest.schema, manifest.version
            ),
        ));
    }
    Ok(manifest)
}

/// Validates the declared provenance: known kind and non-empty label.
fn validate_provenance(p: &Provenance) -> Result<(), BlindError> {
    if !matches!(
        p.kind.as_str(),
        "humano" | "human" | "sintetico" | "synthetic"
    ) {
        return Err(BlindError::new(
            INVALID_PROVENANCE,
            format!(
                "The provenance declares kind={:?} and humano or sintetico were expected",
                p.kind
            ),
        ));
    }
    if p.description.trim().is_empty() {
        return Err(BlindError::new(
            INVALID_PROVENANCE,
            "The provenance needs a non-empty description",
        ));
    }
    Ok(())
}

/// Reads the response saved in a package, with its strict contract.
pub fn read_response(package: &Path) -> Result<ViewerResponse, BlindError> {
    let ruta = package.join(RESPONSE_NAME);
    let raw = fs::read(&ruta).map_err(|e| {
        BlindError::new(
            INVALID_RESPONSE,
            format!("Cannot read the response {}: {e}", ruta.display()),
        )
    })?;
    let response: ViewerResponse = serde_json::from_slice(&raw).map_err(|e| {
        BlindError::new(
            INVALID_RESPONSE,
            format!("The response does not meet the contract: {e}"),
        )
    })?;
    if response.schema != RESPONSE_SCHEMA || response.version != VERSION {
        return Err(BlindError::new(
            INVALID_RESPONSE,
            format!(
                "The response declares {}/{} and {RESPONSE_SCHEMA}/{VERSION} were expected",
                response.schema, response.version
            ),
        ));
    }
    validate_provenance(&response.provenance)?;
    Ok(response)
}

/// Saves the viewer's free response BEFORE delivering the
/// rest. The instant comes from `clock` (injectable; fixed in tests).
/// It is immutable: if a response already exists the second is rejected,
/// and if the rest was already delivered it is rejected too,
/// because it would no longer be a previous response.
pub fn save_response(
    package: &Path,
    text: &str,
    instant_in_projection: Option<&str>,
    provenance: &Provenance,
    clock: &dyn Fn() -> String,
) -> Result<SaveResponseReport, BlindError> {
    read_manifest(package)?;
    if package.join(DELIVERY_NAME).exists() || package.join(REST_VIDEO_NAME).exists() {
        return Err(BlindError::new(
            REVELATION_ALREADY_DELIVERED,
            "The rest was already delivered in this package: a response saved \
             now is no longer previous and is not accepted as such",
        ));
    }
    if text.trim().is_empty() {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            "The free response cannot be empty",
        ));
    }
    validate_provenance(provenance)?;
    let saved_at = clock();
    if saved_at.trim().is_empty() {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            "The injected clock returned an empty instant",
        ));
    }
    let response = ViewerResponse {
        schema: RESPONSE_SCHEMA.to_string(),
        version: VERSION,
        text: text.to_string(),
        instant_in_projection: instant_in_projection.map(str::to_string),
        saved_at: saved_at.clone(),
        before_revelation: true,
        provenance: provenance.clone(),
    };
    let (blake3, _) = write_new_json(package, RESPONSE_NAME, &response, RESPONSE_EXISTS)?;
    Ok(SaveResponseReport {
        schema: RESPONSE_SCHEMA,
        response: RESPONSE_NAME,
        saved_at,
        blake3,
    })
}

/// Delivers the rest to the package: copies the custody video as
/// `proyeccion02.mp4` and seals the delivery. Requires a valid
/// previous response and a delivery instant not before its saving,
/// both from the injected clock. With no response nothing is copied.
pub fn deliver_revelation(
    package: &Path,
    origen: &Path,
    clock: &dyn Fn() -> String,
) -> Result<DeliverReport, BlindError> {
    read_manifest(package)?;
    if package.join(DELIVERY_NAME).exists() || package.join(REST_VIDEO_NAME).exists() {
        return Err(BlindError::new(
            REVELATION_ALREADY_DELIVERED,
            "The rest was already delivered in this package",
        ));
    }
    if !package.join(RESPONSE_NAME).exists() {
        return Err(BlindError::new(
            RESPONSE_REQUIRED,
            "No saved response: the rest is not delivered before \
             saving the viewer's free response",
        ));
    }
    let response = read_response(package)?;
    if !response.before_revelation {
        return Err(BlindError::new(
            INVALID_RESPONSE,
            "The saved response is not marked as previous to delivery",
        ));
    }
    if !origen.exists() {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            format!(
                "The custody rest video does not exist: {}",
                origen.display()
            ),
        ));
    }
    let delivered_at = clock();
    if delivered_at.trim().is_empty() {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            "The injected clock returned an empty instant",
        ));
    }
    if response.saved_at > delivered_at {
        return Err(BlindError::new(
            CLOCK_INCONSISTENT,
            format!(
                "The response was saved at {} and delivery would be at {delivered_at}: \
                 the save → deliver order does not hold with this clock",
                response.saved_at
            ),
        ));
    }
    let (response_blake3, _) = hash_file(&package.join(RESPONSE_NAME))?;
    let temp = package.join(format!(
        ".blind-tmp-{}-{REST_VIDEO_NAME}.part",
        std::process::id()
    ));
    let copiado = fs::copy(origen, &temp).map_err(|e| {
        io_err(format!(
            "Cannot copy the rest {} to the package: {e}",
            origen.display()
        ))
    });
    if let Err(e) = copiado {
        remove_quiet(&temp);
        return Err(e);
    }
    if let Err(e) = publish_new(
        &temp,
        &package.join(REST_VIDEO_NAME),
        REVELATION_ALREADY_DELIVERED,
    ) {
        remove_quiet(&temp);
        return Err(e);
    }
    let (video_blake3, _) = hash_file(&package.join(REST_VIDEO_NAME))?;
    let delivery = Delivery {
        schema: DELIVERY_SCHEMA.to_string(),
        version: VERSION,
        delivered_at: delivered_at.clone(),
        response_saved_at: response.saved_at.clone(),
        response_blake3,
        video: REST_VIDEO_NAME.to_string(),
        video_blake3,
    };
    write_new_json(
        package,
        DELIVERY_NAME,
        &delivery,
        REVELATION_ALREADY_DELIVERED,
    )?;
    Ok(DeliverReport {
        schema: DELIVERY_SCHEMA,
        video: REST_VIDEO_NAME,
        delivery: DELIVERY_NAME,
        delivered_at,
        response_saved_at: response.saved_at,
    })
}

/// Saves the before/after comparison in a separate document, after
/// delivering the rest. The previous hypothesis is copied from the
/// previous response and it stays referenced with its hash; no
/// geometric verdict fields. Immutable, like the response.
pub fn save_comparison(
    package: &Path,
    texto_despues: &str,
    instant_of_change: Option<&str>,
    provenance: &Provenance,
    clock: &dyn Fn() -> String,
) -> Result<SaveComparisonReport, BlindError> {
    read_manifest(package)?;
    if !package.join(DELIVERY_NAME).exists() {
        return Err(BlindError::new(
            REVELATION_NOT_DELIVERED,
            "The rest was not yet delivered in this package: the before/after \
             comparison is only saved after seeing it",
        ));
    }
    if texto_despues.trim().is_empty() {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            "The later hypothesis cannot be empty",
        ));
    }
    validate_provenance(provenance)?;
    let response = read_response(package)?;
    let (blake3_respuesta, _) = hash_file(&package.join(RESPONSE_NAME))?;
    let saved_at = clock();
    if saved_at.trim().is_empty() {
        return Err(BlindError::new(
            INVALID_ARGUMENT,
            "The injected clock returned an empty instant",
        ));
    }
    let comparison = Comparison {
        schema: COMPARISON_SCHEMA.to_string(),
        version: VERSION,
        hypothesis_before: response.text.clone(),
        hypothesis_after: texto_despues.to_string(),
        instant_of_change: instant_of_change.map(str::to_string),
        response: ResponseReference {
            file: RESPONSE_NAME.to_string(),
            saved_at: response.saved_at.clone(),
            blake3: blake3_respuesta,
        },
        saved_at: saved_at.clone(),
        provenance: provenance.clone(),
    };
    let (blake3, _) = write_new_json(package, COMPARISON_NAME, &comparison, COMPARISON_EXISTS)?;
    Ok(SaveComparisonReport {
        schema: COMPARISON_SCHEMA,
        comparison: COMPARISON_NAME,
        saved_at,
        blake3,
    })
}

/// Geometric evaluation state associated with a viewer record.
/// With no review provided it is always `not evaluated`, whatever
/// the saved opinion: this module computes no geometry and lets
/// no text replace it. With review present it declares it,
/// without touching it.
pub fn geometric_evaluation_state(review: Option<&serde_json::Value>) -> &'static str {
    match review {
        None => NOT_EVALUATED,
        Some(_) => WITH_REVIEW,
    }
}

fn issue(code: &'static str, message: impl Into<String>) -> ValidationIssue {
    ValidationIssue {
        code,
        message: message.into(),
    }
}

/// Searches forbidden tokens in a visible package text.
fn contains_forbidden_token(text: &str) -> Option<&'static str> {
    let bajo = text.to_lowercase();
    FORBIDDEN_TOKENS
        .iter()
        .find(|t| bajo.contains(**t))
        .copied()
}

/// Validates a blind package as it is now (moved or not): the
/// neutral manifest and its contract, each sealed hash, no foreign
/// files nor revealing tokens in visible texts, and the
/// response → delivery → comparison order holding in the seals
/// present. It checks no geometry: none lives here.
pub fn validate_package(package: &Path) -> Result<ValidateReport, BlindError> {
    let manifest = read_manifest(package)?;
    let mut errors: Vec<ValidationIssue> = Vec::new();
    if manifest.frames.checked_sub(1) != Some(manifest.last_frame) {
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "The manifest declares {} frames until F{}",
                manifest.frames, manifest.last_frame
            ),
        ));
    }
    if manifest.video != FIRST_VIDEO_NAME {
        errors.push(issue(
            INVALID_MANIFEST,
            format!(
                "The manifest names the video {:?} and not with the expected neutral name",
                manifest.video
            ),
        ));
    }
    for sealed in &manifest.files {
        let rel = match safe_relative(&sealed.path) {
            Ok(r) => r,
            Err(e) => {
                errors.push(issue(e.code, e.message));
                continue;
            }
        };
        let ruta = package.join(&rel);
        if !ruta.exists() {
            errors.push(issue(
                MISSING_FILE,
                format!("The declared file {} is missing", sealed.path),
            ));
            continue;
        }
        match hash_file(&ruta) {
            Ok((blake3, bytes)) => {
                if blake3 != sealed.blake3 || bytes != sealed.bytes {
                    errors.push(issue(
                        HASH_MISMATCH,
                        format!("The hash of {} does not match the manifest", sealed.path),
                    ));
                }
            }
            Err(e) => errors.push(issue(e.code, e.message)),
        }
    }
    let entries = fs::read_dir(package).map_err(|e| {
        io_err(format!(
            "Cannot list the package {}: {e}",
            package.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| {
            io_err(format!(
                "Cannot read a package entry {}: {e}",
                package.display()
            ))
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !KNOWN_NAMES.contains(&name.as_str()) {
            errors.push(issue(
                UNEXPECTED_FILE,
                format!("File foreign to the package shapes: {name}"),
            ));
        }
        if let Some(token) = contains_forbidden_token(&name) {
            errors.push(issue(
                INVALID_PACKAGE,
                format!("The name {name} contains the token {token:?}"),
            ));
        }
    }
    for name in [MANIFEST_NAME, QUESTIONS_NAME] {
        let ruta = package.join(name);
        if let Ok(text) = fs::read_to_string(&ruta)
            && let Some(token) = contains_forbidden_token(&text)
        {
            errors.push(issue(
                INVALID_PACKAGE,
                format!("{name} contains the token {token:?}"),
            ));
        }
    }
    let has_response = package.join(RESPONSE_NAME).exists();
    let rest_delivered =
        package.join(REST_VIDEO_NAME).exists() || package.join(DELIVERY_NAME).exists();
    if package.join(REST_VIDEO_NAME).exists() && !package.join(DELIVERY_NAME).exists() {
        errors.push(issue(
            INVALID_PACKAGE,
            "The rest is in the package with no delivery seal",
        ));
    }
    if rest_delivered {
        if !has_response {
            errors.push(issue(
                RESPONSE_REQUIRED,
                "The rest was delivered with no previous response in the package",
            ));
        } else {
            match (
                read_response(package),
                fs::read(package.join(DELIVERY_NAME)),
            ) {
                (Ok(response), Ok(raw)) => match serde_json::from_slice::<Delivery>(&raw) {
                    Ok(delivery)
                        if delivery.response_saved_at == response.saved_at
                            && response.saved_at <= delivery.delivered_at => {}
                    Ok(_) => errors.push(issue(
                        CLOCK_INCONSISTENT,
                        "The response and delivery seals do not agree in order or instant",
                    )),
                    Err(e) => errors.push(issue(
                        INVALID_RESPONSE,
                        format!("The delivery seal does not meet its contract: {e}"),
                    )),
                },
                (Err(e), _) => errors.push(issue(e.code, e.message)),
                (_, Err(e)) => errors.push(issue(
                    IO_ERROR,
                    format!("Cannot read the delivery seal: {e}"),
                )),
            }
        }
    }
    if package.join(COMPARISON_NAME).exists() && !rest_delivered {
        errors.push(issue(
            REVELATION_NOT_DELIVERED,
            "There is a comparison with no previous delivery of the rest",
        ));
    }
    Ok(ValidateReport {
        schema: SCHEMA,
        package: package.display().to_string(),
        frames: manifest.frames,
        last_frame: manifest.last_frame,
        has_response,
        rest_delivered,
        valid: errors.is_empty(),
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::Film;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// Temporary directory inside the worktree itself (`target/`):
    /// /tmp is tight and test packages must not populate it.
    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        let directory = base.join(format!("sai017-blind-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn ffmpeg_present() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Minimal rehearsal: two shots of 4 frames; the natural cut
    /// separates A from B at F4.
    fn mini() -> Rehearsal {
        serde_json::from_value(serde_json::json!({
            "version": 1,
            "name": "mini",
            "escena": {
                "version": 1,
                "name": "mini-escena",
                "road": { "x_limits": [-9, 9], "z_limits": [-1.5, 1.5] },
                "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
                "subject": "carro",
                "instances": [
                    { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                    { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                      "trayectoria": { "claves": [
                        { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                        { "fotograma": 7, "posicion": [3.5, 0, 0] }
                      ] } }
                ]
            },
            "pelicula": {
                "version": 1, "film": "mini", "fps": 24, "subject": "probe",
                "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
                "shots": [
                    { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "A", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "B", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ],
            "muestras": [3, 4]
        }))
        .unwrap()
    }

    fn nombres(directory: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        v.sort();
        v
    }

    fn synthetic() -> Provenance {
        Provenance {
            kind: "sintetico".to_string(),
            description: "synthetic demonstration".to_string(),
        }
    }

    /// No viewer document carries verdict fields.
    fn sin_campos_de_veredicto(text_json: &str) {
        for token in [
            "\"passed\"",
            "\"approved\"",
            "\"verdict\"",
            "\"selectable\"",
        ] {
            assert!(
                !text_json.contains(token),
                "the record must not contain {token}: {text_json}"
            );
        }
    }

    #[test]
    fn el_paquete_termina_en_la_frontera_y_es_neutro() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let directory = tmpdir("frontera");
        let package = directory.join("paquete");
        let report = build(&mini(), &package, 4, &Apariencia::sin_efectos()).unwrap();
        assert_eq!(report.frames, 4);
        assert_eq!(report.last_frame, 3);
        // No rest, no script, no rehearsal manifest: only the
        // three neutral pieces of the first projection.
        assert_eq!(
            nombres(&package),
            ["preguntas.txt", "proyeccion.json", "proyeccion01.mp4"]
        );
        let manifest_text = fs::read_to_string(package.join(MANIFEST_NAME)).unwrap();
        let questions = fs::read_to_string(package.join(QUESTIONS_NAME)).unwrap();
        assert_eq!(contains_forbidden_token(&manifest_text), None);
        assert_eq!(contains_forbidden_token(&questions), None);
        let manifest: serde_json::Value = serde_json::from_str(&manifest_text).unwrap();
        assert_eq!(manifest["fotogramas"], 4);
        assert_eq!(manifest["ultimo_fotograma"], 3);
        assert!(manifest.get("shots").is_none(), "{manifest_text}");
        assert!(manifest.get("film").is_none(), "{manifest_text}");
        if let Some(n) = count_frames(&package.join(FIRST_VIDEO_NAME)) {
            assert_eq!(n, 4, "ffprobe must count only until the boundary");
        }
        let validacion = validate_package(&package).unwrap();
        assert!(validacion.valid, "{:?}", validacion.errors);
        assert!(!validacion.has_response && !validacion.rest_delivered);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn corte_desalineado_y_destino_ocupado_no_crean_nada() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let directory = tmpdir("corte");
        let package = directory.join("paquete");
        let err = build(&mini(), &package, 3, &Apariencia::sin_efectos()).unwrap_err();
        assert_eq!(err.code, CUT_NOT_ALIGNED, "{err}");
        assert!(!package.exists(), "a bad cut leaves no partial package");
        build(&mini(), &package, 4, &Apariencia::sin_efectos()).unwrap();
        let (huella, _) = hash_file(&package.join(FIRST_VIDEO_NAME)).unwrap();
        let err = build(&mini(), &package, 4, &Apariencia::sin_efectos()).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS, "{err}");
        let (after, _) = hash_file(&package.join(FIRST_VIDEO_NAME)).unwrap();
        assert_eq!(huella, after, "the occupied destination stays intact");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn flujo_guardar_antes_de_entregar_y_comparar() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let directory = tmpdir("flujo");
        let package = directory.join("paquete");
        let custodia = directory.join("custodia").join("resto.mp4");
        build(&mini(), &package, 4, &Apariencia::sin_efectos()).unwrap();
        let t1 = || "2026-12-18T10:00:00Z".to_string();
        let t_temprano = || "2026-12-18T09:00:00Z".to_string();
        let t2 = || "2026-12-18T10:05:00Z".to_string();
        let t3 = || "2026-12-18T10:10:00Z".to_string();

        // With no response there is no delivery, and nothing is copied to the package.
        let err = deliver_revelation(&package, &custodia, &t2).unwrap_err();
        assert_eq!(err.code, RESPONSE_REQUIRED, "{err}");
        assert!(!package.join(REST_VIDEO_NAME).exists());

        // Neither empty text nor unknown provenance smuggles a record.
        let err = save_response(&package, "  ", None, &synthetic(), &t1).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT, "{err}");
        let mala = Provenance {
            kind: "robot".to_string(),
            description: "x".to_string(),
        };
        let err = save_response(&package, "algo", None, &mala, &t1).unwrap_err();
        assert_eq!(err.code, INVALID_PROVENANCE, "{err}");
        assert!(!package.join(RESPONSE_NAME).exists());

        // Favourable response, saved with the injected clock.
        let favorable = "It looks perfect and nothing makes me doubt what I think I see.";
        let report =
            save_response(&package, favorable, Some("minute 0:02"), &synthetic(), &t1).unwrap();
        assert_eq!(report.saved_at, "2026-12-18T10:00:00Z");
        let leida = read_response(&package).unwrap();
        assert!(leida.before_revelation);
        assert_eq!(leida.provenance.kind, "sintetico");
        let text_json = fs::read_to_string(package.join(RESPONSE_NAME)).unwrap();
        sin_campos_de_veredicto(&text_json);
        // A favourable opinion with no review stays not evaluated.
        assert_eq!(geometric_evaluation_state(None), NOT_EVALUATED);
        assert_eq!(
            geometric_evaluation_state(Some(&serde_json::json!({"passed": true}))),
            WITH_REVIEW
        );

        // Immutable: the second response does not overwrite the first.
        let err = save_response(&package, "something else", None, &synthetic(), &t2).unwrap_err();
        assert_eq!(err.code, RESPONSE_EXISTS, "{err}");
        assert_eq!(read_response(&package).unwrap().text, favorable);

        // Comparing before delivering the rest is rejected.
        let err = save_comparison(&package, "after", None, &synthetic(), &t2).unwrap_err();
        assert_eq!(err.code, REVELATION_NOT_DELIVERED, "{err}");

        // The rest is generated outside the package, in custody.
        let rest = generate_revelation(&mini(), &custodia, 4, &Apariencia::sin_efectos()).unwrap();
        assert_eq!(rest.frames, 4);
        assert_eq!(rest.first_frame, 4);
        assert!(!package.join(REST_VIDEO_NAME).exists());

        // Delivering with a clock before saving is not accepted.
        let err = deliver_revelation(&package, &custodia, &t_temprano).unwrap_err();
        assert_eq!(err.code, CLOCK_INCONSISTENT, "{err}");
        assert!(!package.join(REST_VIDEO_NAME).exists());

        // Delivering in order: the rest enters and stays sealed.
        let delivery = deliver_revelation(&package, &custodia, &t2).unwrap();
        assert_eq!(delivery.response_saved_at, "2026-12-18T10:00:00Z");
        assert_eq!(delivery.delivered_at, "2026-12-18T10:05:00Z");
        assert!(package.join(REST_VIDEO_NAME).exists());
        let sello: Delivery =
            serde_json::from_slice(&fs::read(package.join(DELIVERY_NAME)).unwrap()).unwrap();
        assert_eq!(sello.response_saved_at, leida.saved_at);

        // After delivering, a "before" response no longer fits.
        let err = save_response(&package, "late", None, &synthetic(), &t3).unwrap_err();
        assert_eq!(err.code, REVELATION_ALREADY_DELIVERED, "{err}");

        // Comparison in a separate document, with the previous hypothesis
        // copied and the response referenced by its hash.
        save_comparison(
            &package,
            "now I interpret it another way",
            Some("minute 0:03"),
            &synthetic(),
            &t3,
        )
        .unwrap();
        let comp_texto = fs::read_to_string(package.join(COMPARISON_NAME)).unwrap();
        sin_campos_de_veredicto(&comp_texto);
        let comparison: Comparison = serde_json::from_str(&comp_texto).unwrap();
        assert_eq!(comparison.hypothesis_before, favorable);
        assert_eq!(
            comparison.hypothesis_after,
            "now I interpret it another way"
        );
        assert_eq!(comparison.response.saved_at, leida.saved_at);
        let (huella_respuesta, _) = hash_file(&package.join(RESPONSE_NAME)).unwrap();
        assert_eq!(comparison.response.blake3, huella_respuesta);
        let err = save_comparison(&package, "again", None, &synthetic(), &t3).unwrap_err();
        assert_eq!(err.code, COMPARISON_EXISTS, "{err}");

        let validacion = validate_package(&package).unwrap();
        assert!(validacion.valid, "{:?}", validacion.errors);
        assert!(validacion.has_response && validacion.rest_delivered);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn guardar_no_cambia_ninguna_revision_geometrica() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let film: Film =
            serde_json::from_str(include_str!("../../examples/film-repara.json")).unwrap();
        let before = film.revision();
        let directory = tmpdir("separacion");
        let package = directory.join("paquete");
        let custodia = directory.join("resto.mp4");
        build(&mini(), &package, 4, &Apariencia::sin_efectos()).unwrap();
        assert_eq!(film.revision(), before);
        let t1 = || "2026-12-18T10:00:00Z".to_string();
        let t2 = || "2026-12-18T10:05:00Z".to_string();
        save_response(
            &package,
            "All correct, there is nothing to review.",
            None,
            &synthetic(),
            &t1,
        )
        .unwrap();
        assert_eq!(film.revision(), before);
        generate_revelation(&mini(), &custodia, 4, &Apariencia::sin_efectos()).unwrap();
        deliver_revelation(&package, &custodia, &t2).unwrap();
        save_comparison(&package, "afterwards also correct", None, &synthetic(), &t2).unwrap();
        // The film review (check-film base) does not move:
        // records live in separate package documents.
        assert_eq!(film.revision(), before);
        assert_eq!(geometric_evaluation_state(None), NOT_EVALUATED);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn validar_detecta_manipulacion_y_acepta_mover_el_paquete() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let directory = tmpdir("validar");
        let package = directory.join("paquete");
        build(&mini(), &package, 4, &Apariencia::sin_efectos()).unwrap();
        let movido = directory.join("movido");
        fs::rename(&package, &movido).unwrap();
        let validacion = validate_package(&movido).unwrap();
        assert!(validacion.valid, "{:?}", validacion.errors);
        // Touching a sealed file breaks its hash.
        let mut text = fs::read(movido.join(QUESTIONS_NAME)).unwrap();
        text.push(b'!');
        fs::write(movido.join(QUESTIONS_NAME), &text).unwrap();
        let validacion = validate_package(&movido).unwrap();
        assert!(!validacion.valid);
        assert!(
            validacion.errors.iter().any(|e| e.code == HASH_MISMATCH),
            "{:?}",
            validacion.errors
        );
        let _ = fs::remove_dir_all(&directory);
    }

    /// Manual exercise over the real El paso (SAI-017): builds the
    /// blind package with cut F576 at `SAI017_DEMO_DIR` (or at
    /// `target/blind-exercise/package` of the worktree), validates it
    /// and exercises the flow with a synthetic demonstration response.
    /// Encodes 960 frames, so it is ignored in the normal battery:
    /// run with `--ignored --nocapture`.
    /// It is NOT a real blind session: whoever runs it knows the rehearsal.
    #[test]
    #[ignore = "manual SAI-017 exercise over El paso (960 frames): cargo test --release --ignored -- --nocapture el_paso_blind_package_exercise"]
    fn el_paso_blind_package_exercise() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: exercise skipped");
            return;
        }
        let doc: Rehearsal =
            serde_json::from_str(include_str!("../../examples/el-paso-ensayo.json")).unwrap();
        doc.validate().unwrap();
        let base = std::env::var_os("SAI017_DEMO_DIR").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/blind-exercise"),
            PathBuf::from,
        );
        let package = base.join("paquete");
        let custodia = base.join("custodia-resto.mp4");
        let _ = fs::remove_dir_all(&package);
        remove_quiet(&custodia);
        fs::create_dir_all(&base).unwrap();
        let ap = Apariencia::sin_efectos();

        let film: Film =
            serde_json::from_str(include_str!("../../examples/film-repara.json")).unwrap();
        let review_before = film.revision();

        let report = build(&doc, &package, 576, &ap).unwrap();
        println!("build: {report:?}");
        assert_eq!(report.frames, 576);
        assert_eq!(report.last_frame, 575);
        println!("package listing: {:?}", nombres(&package));
        println!(
            "manifest:\n{}",
            fs::read_to_string(package.join(MANIFEST_NAME)).unwrap()
        );
        assert_eq!(
            count_frames(&package.join(FIRST_VIDEO_NAME)),
            Some(576),
            "the first projection must count 576 frames (F0..F575)"
        );
        let probe = Command::new("ffprobe")
            .args(["-v", "quiet", "-show_format", "-show_streams"])
            .arg(package.join(FIRST_VIDEO_NAME))
            .output()
            .unwrap();
        let probe_text = String::from_utf8_lossy(&probe.stdout).into_owned();
        for line in probe_text.lines() {
            if line.contains("duration=") || line.contains("nb_frames=") || line.starts_with("TAG:")
            {
                println!("ffprobe: {line}");
            }
        }
        assert!(
            !probe_text.contains("TAG:title"),
            "no title in the container:\n{probe_text}"
        );

        let t1 = || "2026-12-18T10:00:00Z".to_string();
        let t2 = || "2026-12-18T10:05:00Z".to_string();
        let t3 = || "2026-12-18T10:10:00Z".to_string();

        let err = deliver_revelation(&package, &custodia, &t2).unwrap_err();
        println!("deliver with no response (expected): {err}");
        assert_eq!(err.code, RESPONSE_REQUIRED);

        let demo = Provenance {
            kind: "sintetico".to_string(),
            description: "synthetic demonstration of the protocol (not a blind session)"
                .to_string(),
        };
        let saved = save_response(
            &package,
            "I think I see three lights over the water slowly approaching.",
            Some("minute 0:02"),
            &demo,
            &t1,
        )
        .unwrap();
        println!("save_response (synthetic demonstration): {saved:?}");
        assert_eq!(film.revision(), review_before);

        let rest = generate_revelation(&doc, &custodia, 576, &ap).unwrap();
        println!("generate_revelation in custody: {rest:?}");
        assert_eq!(rest.frames, 384);
        assert_eq!(rest.first_frame, 576);
        assert_eq!(count_frames(&custodia), Some(384));

        let delivery = deliver_revelation(&package, &custodia, &t2).unwrap();
        println!("deliver_revelation: {delivery:?}");
        assert_eq!(count_frames(&package.join(REST_VIDEO_NAME)), Some(384));

        let compared = save_comparison(
            &package,
            "With the rest, the lights end up over one continuous surface.",
            Some("minute 0:24"),
            &demo,
            &t3,
        )
        .unwrap();
        println!("save_comparison: {compared:?}");
        assert_eq!(film.revision(), review_before);
        assert_eq!(geometric_evaluation_state(None), NOT_EVALUATED);

        let validacion = validate_package(&package).unwrap();
        println!(
            "validate_package: valid={} errors={:?}",
            validacion.valid, validacion.errors
        );
        assert!(validacion.valid);
        println!("final listing: {:?}", nombres(&package));
        println!("SAI-017 exercise complete at {}", package.display());
    }
}
