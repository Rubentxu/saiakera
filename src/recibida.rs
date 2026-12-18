//! Toma recibida: importar un clip generado o externo y compararlo con
//! la guía (SAI-034).
//!
//! El nombre sigue el vocabulario del proyecto: una *toma* es la pieza
//! de `tomas`, y *recibida* la distingue de la guía y del almacén sin
//! inventar un término nuevo. El cableado CLI vive en `main.rs`
//! (comando `recibida`): importar, comparar, clasificar,
//! rechazar, visor y previo despachan a esta API sin cambiar
//! su superficie.
//!
//! Importar registra el clip con identidad y huella propias (distintas
//! de la guía) y metadatos medidos contando fotogramas decodificados,
//! nunca copiando el `nb_frames` declarado por el contenedor. Nunca
//! muta la guía ni el fichero de origen: se copia a un directorio
//! nuevo y el destino ocupado se rechaza sin tocarlo.
//!
//! La comparación es mecánica y acotada: huella por fotograma en
//! gris 48x27 (media por bloques con `scale=...:flags=area`) y
//! distancia MAE entre huellas. Umbral declarado
//! [`DIVERGENCE_THRESHOLD`] con margen de resincronización
//! [`RESYNC_MARGIN`]. En el material sintético de puerto medido para
//! fijarlo, un re-encode a crf 28 da MAE máximo 0,78 y a crf 18
//! máximo 0,28 sobre esa huella, frente a una mediana de 1,44 entre
//! fotogramas adyacentes de la guía; el orden «el mismo índice está
//! más cerca que el siguiente» se cumple en los 119 pares del control.
//! No hay detector universal: el alcance válido es el que demuestran
//! las pruebas sintéticas. Un re-encode más agresivo, un recorte o un
//! cambio de encuadre pueden parecer contenido distinto, y dos
//! fotogramas adyacentes casi iguales pueden no separarse.
//!
//! El veredicto semántico nunca se hereda del ensayo geométrico: el
//! código de comparación no depende de `diagnose`, `planner`, `scene`
//! ni del render (solo la generación sintética de las pruebas usa el
//! render existente para fabricar fotogramas, y la comparación lee
//! los MP4 resultantes), no tiene campo `passed` y el informe no
//! copia ningún veredicto de la guía. Sin
//! anotación el estado es `pendiente_inspeccion`; la anotación es un
//! registro independiente firmado por quien observa (qué se esperaba
//! ver frente a qué se ve) y se comprueba si su fotograma coincide
//! con el primer desvío mecánico. Rechazar una toma recibida escribe
//! solo un registro local: en este módulo no existe ningún camino
//! que genere una toma nueva al clasificar o rechazar.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identificador del manifiesto de la toma recibida importada.
pub const SCHEMA: &str = "saiakera.recibida.v1";
/// Versión del manifiesto que este código escribe y acepta.
pub const VERSION: u32 = 1;
/// Identificador del informe de comparación guía frente a recibida.
pub const COMPARE_SCHEMA: &str = "saiakera.recibida-compare.v1";
/// Identificador de la anotación independiente de observación.
pub const ANNOTATION_SCHEMA: &str = "saiakera.recibida-annotation.v1";
/// Identificador del registro local de clasificación de un desvío.
pub const CLASSIFICATION_SCHEMA: &str = "saiakera.recibida-classification.v1";
/// Identificador del registro local de rechazo de una toma recibida.
pub const REJECTION_SCHEMA: &str = "saiakera.recibida-rejection.v1";
/// El destino ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Los argumentos no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El manifiesto de la toma recibida no se puede leer o no cumple el contrato.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// La anotación no se puede leer o no cumple el contrato.
pub const INVALID_ANNOTATION: &str = "invalid_annotation";
/// Una huella no coincide con la registrada: la pieza cambió.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// No se puede lanzar el decodificador externo.
pub const DECODER_UNAVAILABLE: &str = "decoder_unavailable";
/// No se puede medir el clip con la sonda externa.
pub const PROBE_UNAVAILABLE: &str = "probe_unavailable";
/// Fallo de entrada/salida al importar o registrar.
pub const IO_ERROR: &str = "io_error";

/// Ancho de la huella por fotograma, en píxeles de gris.
pub const FP_W: usize = 48;
/// Alto de la huella por fotograma, en píxeles de gris.
pub const FP_H: usize = 27;
/// Bytes de una huella (`FP_W * FP_H`, en gris de 8 bits).
pub const FP_BYTES: usize = FP_W * FP_H;
/// Umbral declarado de MAE (0..255) sobre la huella 48x27 a partir del
/// cual un fotograma alineado cuenta como divergente.
pub const DIVERGENCE_THRESHOLD: f64 = 1.0;
/// Margen mínimo con el que el mejor fotograma vecino debe ganar al
/// alineado para contar como resincronización (desfase temporal).
pub const RESYNC_MARGIN: f64 = 0.20;
/// Fotogramas iniciales que se usan para detectar un inicio desplazado.
pub const SHIFT_WINDOW: usize = 20;
/// Desplazamiento inicial máximo, en fotogramas, que se sabe buscar.
pub const SHIFT_MAX: i64 = 12;
/// Vecinos que se prueban al resincronizar tras un primer desvío.
pub const RESYNC_MAX_DELTA: i64 = 3;

/// Nombre del manifiesto dentro del registro importado.
pub const MANIFEST_NAME: &str = "recibida.json";
/// Nombre de la copia del clip dentro del registro importado.
pub const CLIP_NAME: &str = "recibida.mp4";
/// Nombre del registro local de clasificación.
pub const CLASSIFICATION_NAME: &str = "clasificacion.json";
/// Nombre del registro local de rechazo.
pub const REJECTION_NAME: &str = "rechazo.json";

/// Error de la toma recibida con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct RecibidaError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl RecibidaError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for RecibidaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for RecibidaError {}
impl Serialize for RecibidaError {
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

fn io_err(message: impl Into<String>) -> RecibidaError {
    RecibidaError::new(IO_ERROR, message)
}
fn invalid(message: impl Into<String>) -> RecibidaError {
    RecibidaError::new(INVALID_ARGUMENT, message)
}

/// Huella Blake3 del contenido completo de un fichero, con su tamaño.
fn hash_file(path: &Path) -> Result<(String, u64), RecibidaError> {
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

/// Identidad de la guía en este registro: espacio de nombres propio
/// sobre su huella de contenido, para no confundirla con la recibida.
fn guide_identity(content_hash: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:guide-ref:v1\0");
    h.update(content_hash.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Identidad propia de la toma recibida: su contenido, la guía contra
/// la que se registró y su procedencia declarada. Distinta de la
/// identidad de la guía aunque el contenido se pareciera.
fn received_identity(content_hash: &str, guide_hash: &str, origin: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:recibida-identity:v1\0");
    h.update(content_hash.as_bytes());
    h.update(b"\0");
    h.update(guide_hash.as_bytes());
    h.update(b"\0");
    h.update(origin.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Solo el nombre del fichero, nunca una ruta de máquina, en los informes.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Procedencia declarada de la toma recibida, aportada por quien importa.
#[derive(Clone, Debug)]
pub struct DeclaredProvenance {
    /// De dónde dice venir el clip (por ejemplo, un generador externo).
    pub origin: String,
    /// Quién lo declara; nadie se auto-declara en silencio.
    pub declared_by: String,
}
impl DeclaredProvenance {
    fn validate(&self) -> Result<(), RecibidaError> {
        if self.origin.trim().is_empty() {
            return Err(invalid("La procedencia declarada exige un origen no vacío"));
        }
        if self.declared_by.trim().is_empty() {
            return Err(invalid("La procedencia declarada exige quién la declara"));
        }
        Ok(())
    }
}

/// Referencia a la guía de comparación: su clip y, si existe, su
/// manifiesto público (`guide.manifest.json`), del que se leen los
/// tiempos declarados sin depender de la geometría del ensayo.
#[derive(Clone, Debug)]
pub struct GuideRef {
    /// Ruta local del MP4 de la guía.
    pub clip: PathBuf,
    /// Ruta local del manifiesto de la guía, si se publica con ella.
    pub manifest: Option<PathBuf>,
}

/// Metadatos medidos de un clip: contados decodificando, no declarados.
#[derive(Clone, Debug, Serialize)]
pub struct MeasuredClip {
    /// Ancho en píxeles según la sonda.
    pub width: u32,
    /// Alto en píxeles según la sonda.
    pub height: u32,
    /// Numerador de los fotogramas por segundo medidos.
    pub fps_num: u32,
    /// Denominador de los fotogramas por segundo medidos.
    pub fps_den: u32,
    /// Fotogramas por segundo medidos, como número.
    pub fps: f64,
    /// Fotogramas contados decodificando el clip completo.
    pub frames_counted: u32,
    /// Duración en segundos: fotogramas contados entre fps medidos.
    pub duration_seconds: f64,
    /// Huella Blake3 del contenido del fichero.
    pub blake3: String,
    /// Tamaño en bytes del fichero.
    pub bytes: u64,
    /// Solo el nombre del fichero, sin rutas de máquina.
    pub file_name: String,
}

/// Anotación independiente de observación: qué se espera ver frente a
/// qué se ve en un fotograma. La firma y la clase (`manual` o
/// `declarada`) las aporta quien observa; este módulo no la infiere
/// de ningún nombre de fichero ni de ninguna medida geométrica.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    /// Debe ser la constante [`ANNOTATION_SCHEMA`].
    pub schema: String,
    /// Fotograma de la guía al que se refiere la observación.
    pub frame: u32,
    /// Qué se espera ver en ese fotograma.
    pub expected: String,
    /// Qué se ve realmente en la toma recibida en ese fotograma.
    pub observed: String,
    /// Quién firma la observación.
    pub signed_by: String,
    /// Clase de la firma: `manual` o `declarada`.
    pub kind: String,
    /// Nota libre opcional de quien observa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
impl Annotation {
    fn validate(&self) -> Result<(), RecibidaError> {
        let bad = |m: &str| RecibidaError::new(INVALID_ANNOTATION, m.to_string());
        if self.schema != ANNOTATION_SCHEMA {
            return Err(bad(&format!(
                "La anotación declara el esquema {:?}, no {ANNOTATION_SCHEMA:?}",
                self.schema
            )));
        }
        if self.kind != "manual" && self.kind != "declarada" {
            return Err(bad("La anotación debe firmarse como manual o declarada"));
        }
        if self.expected.trim().is_empty() || self.observed.trim().is_empty() {
            return Err(bad("La anotación exige qué se espera y qué se ve"));
        }
        if self.signed_by.trim().is_empty() {
            return Err(bad("La anotación debe llevar la firma de quien observa"));
        }
        Ok(())
    }
}

/// Lee y valida un fichero de anotación independiente.
pub fn load_annotation(path: &Path) -> Result<Annotation, RecibidaError> {
    let raw = fs::read(path).map_err(|e| {
        RecibidaError::new(
            INVALID_ANNOTATION,
            format!("No se puede leer la anotación {}: {e}", path.display()),
        )
    })?;
    let ann: Annotation = serde_json::from_slice(&raw).map_err(|e| {
        RecibidaError::new(
            INVALID_ANNOTATION,
            format!("La anotación no cumple el contrato: {e}"),
        )
    })?;
    ann.validate()?;
    Ok(ann)
}

/// Lo que el manifiesto público de la guía declara, leído como JSON
/// genérico: fps y fotogramas declarados y los intervalos de plano.
/// La verdad de la comparación son los conteos decodificados; lo
/// declarado solo se informa y nombra el plano de un fotograma.
#[derive(Clone, Debug, Default)]
struct GuideManifestInfo {
    fps_declared: Option<f64>,
    frames_declared: Option<u32>,
    shots: Vec<(String, u32, u32)>,
}
impl GuideManifestInfo {
    fn shot_at(&self, frame: u32) -> Option<String> {
        self.shots
            .iter()
            .find(|(_, start, end)| frame >= *start && frame < *end)
            .map(|(id, _, _)| id.clone())
    }
}

fn read_guide_manifest(path: Option<&Path>) -> Result<GuideManifestInfo, RecibidaError> {
    let Some(path) = path else {
        return Ok(GuideManifestInfo::default());
    };
    let raw = fs::read(path).map_err(|e| {
        RecibidaError::new(
            INVALID_MANIFEST,
            format!(
                "No se puede leer el manifiesto de la guía {}: {e}",
                path.display()
            ),
        )
    })?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        RecibidaError::new(
            INVALID_MANIFEST,
            format!("El manifiesto de la guía no cumple el contrato: {e}"),
        )
    })?;
    let fps_declared = value
        .get("fps")
        .and_then(serde_json::Value::as_f64)
        .filter(|f| *f > 0.0);
    let frames_declared = value
        .get("frames")
        .and_then(serde_json::Value::as_u64)
        .map(|n| n as u32);
    let mut shots = Vec::new();
    if let Some(list) = value.get("shots").and_then(serde_json::Value::as_array) {
        for shot in list {
            let id = shot
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let start = shot
                .get("start")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as u32;
            let end = shot
                .get("end")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as u32;
            if !id.is_empty() && end > start {
                shots.push((id, start, end));
            }
        }
    }
    Ok(GuideManifestInfo {
        fps_declared,
        frames_declared,
        shots,
    })
}

/// Racional de fps de la sonda: `24/1`, `24000/1001` y similares.
fn parse_rate(raw: &str) -> Option<(u32, u32)> {
    let (num, den) = raw.split_once('/')?;
    let num: u32 = num.trim().parse().ok()?;
    let den: u32 = den.trim().parse().ok()?;
    (num > 0 && den > 0).then_some((num, den))
}

struct Probed {
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
}

fn probe_with_program(path: &Path, ffprobe: &Path) -> Result<Probed, RecibidaError> {
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,avg_frame_rate,r_frame_rate",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            RecibidaError::new(
                PROBE_UNAVAILABLE,
                format!("No se puede lanzar la sonda externa: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(RecibidaError::new(
            PROBE_UNAVAILABLE,
            format!("La sonda no pudo medir {}", path.display()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        RecibidaError::new(
            PROBE_UNAVAILABLE,
            format!("La sonda devolvió una medida ilegible: {e}"),
        )
    })?;
    let stream = value
        .get("streams")
        .and_then(serde_json::Value::as_array)
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let text = |key: &str| {
        stream
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
    };
    let rate = parse_rate(text("avg_frame_rate"))
        .or_else(|| parse_rate(text("r_frame_rate")))
        .ok_or_else(|| {
            RecibidaError::new(
                PROBE_UNAVAILABLE,
                format!(
                    "{} no declara una tasa de fotogramas utilizable",
                    path.display()
                ),
            )
        })?;
    Ok(Probed {
        width: stream
            .get("width")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32,
        height: stream
            .get("height")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32,
        fps_num: rate.0,
        fps_den: rate.1,
    })
}

/// Huellas por fotograma: gris 48x27 con media por bloques. Decodificar
/// entero es también el conteo: cada huella es un fotograma leído.
fn fingerprints_with_program(path: &Path, ffmpeg: &Path) -> Result<Vec<Vec<u8>>, RecibidaError> {
    let filter = format!("scale={FP_W}:{FP_H}:flags=area,format=gray");
    let mut child = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vf", &filter, "-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            RecibidaError::new(
                DECODER_UNAVAILABLE,
                format!("No se puede lanzar el decodificador externo: {e}"),
            )
        })?;
    let mut stdout = child.stdout.take().expect("stdout del decodificador");
    let mut frames = Vec::new();
    let mut buf = vec![0u8; FP_BYTES];
    loop {
        match stdout.read_exact(&mut buf) {
            Ok(()) => frames.push(buf.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                let _ = child.kill();
                return Err(io_err(format!(
                    "Leyendo fotogramas de {}: {e}",
                    path.display()
                )));
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| io_err(format!("Esperando al decodificador: {e}")))?;
    if !status.success() || frames.is_empty() {
        return Err(RecibidaError::new(
            DECODER_UNAVAILABLE,
            format!(
                "El decodificador no pudo leer fotogramas de {}",
                path.display()
            ),
        ));
    }
    Ok(frames)
}

fn measure_with_programs(
    path: &Path,
    ffprobe: &Path,
    frames: &[Vec<u8>],
) -> Result<MeasuredClip, RecibidaError> {
    let probed = probe_with_program(path, ffprobe)?;
    let (hash, bytes) = hash_file(path)?;
    let fps = f64::from(probed.fps_num) / f64::from(probed.fps_den.max(1));
    let counted = frames.len() as u32;
    Ok(MeasuredClip {
        width: probed.width,
        height: probed.height,
        fps_num: probed.fps_num,
        fps_den: probed.fps_den,
        fps,
        frames_counted: counted,
        duration_seconds: f64::from(counted) / fps,
        blake3: hash,
        bytes,
        file_name: file_name(path),
    })
}

/// Huellas por fotograma de un clip, decodificando con FFmpeg.
/// Superficie para el montaje (SAI-035): reutiliza exactamente este
/// método (gris 48x27, media por bloques) en vez de comparador nuevo.
pub fn frame_fingerprints(path: &Path) -> Result<Vec<Vec<u8>>, RecibidaError> {
    fingerprints_with_program(path, Path::new("ffmpeg"))
}

/// Distancia MAE (0..255) entre dos huellas por fotograma.
pub fn fingerprint_distance(a: &[u8], b: &[u8]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
        .sum();
    sum as f64 / a.len().max(1) as f64
}

fn at(frames: &[Vec<u8>], index: i64) -> Option<&[u8]> {
    usize::try_from(index)
        .ok()
        .and_then(|i| frames.get(i))
        .map(Vec::as_slice)
}

/// Procedencia guardada en el manifiesto, sin rutas de máquina.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordProvenance {
    /// Origen declarado por quien importa.
    pub origin: String,
    /// Quién lo declara.
    pub declared_by: String,
    /// Nombre del fichero de origen, sin directorios.
    pub source_file_name: String,
}

/// Medidas guardadas en el manifiesto de la copia registrada.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredMeasure {
    /// Ancho en píxeles medido en la copia.
    pub width: u32,
    /// Alto en píxeles medido en la copia.
    pub height: u32,
    /// Numerador de los fotogramas por segundo medidos.
    pub fps_num: u32,
    /// Denominador de los fotogramas por segundo medidos.
    pub fps_den: u32,
    /// Fotogramas contados decodificando la copia.
    pub frames_counted: u32,
    /// Duración en segundos de la copia.
    pub duration_seconds: f64,
}
impl From<&MeasuredClip> for StoredMeasure {
    fn from(m: &MeasuredClip) -> Self {
        Self {
            width: m.width,
            height: m.height,
            fps_num: m.fps_num,
            fps_den: m.fps_den,
            frames_counted: m.frames_counted,
            duration_seconds: m.duration_seconds,
        }
    }
}

/// La guía contra la que se registró la toma, enlazada por identidad.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordGuide {
    /// Identidad de la guía en su espacio de nombres propio.
    pub identity: String,
    /// Huella Blake3 del contenido de la guía.
    pub blake3: String,
    /// Nombre del fichero de la guía, sin directorios.
    pub file_name: String,
    /// Nombre del manifiesto público de la guía, si lo hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_file_name: Option<String>,
    /// Fotogramas contados de la guía al registrar.
    pub frames_counted: u32,
    /// Numerador de los fps medidos de la guía.
    pub fps_num: u32,
    /// Denominador de los fps medidos de la guía.
    pub fps_den: u32,
}

/// Manifiesto del registro importado (`recibida.json`). Se escribe una
/// sola vez al importar y no se reescribe: clasificar, rechazar o
/// comparar dejan esta huella intacta.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordManifest {
    /// Identificador del esquema del manifiesto.
    pub schema: String,
    /// Versión del formato del manifiesto.
    pub version: u32,
    /// Estado inicial del registro: siempre `pendiente_inspeccion`
    /// hasta que una anotación independiente lo acompañe en la
    /// comparación; importar no aprueba nada.
    pub status: String,
    /// Identidad propia de la toma recibida.
    pub identity: String,
    /// Huella Blake3 del clip recibido.
    pub blake3: String,
    /// Tamaño en bytes del clip recibido.
    pub bytes: u64,
    /// Nombre del clip dentro del registro.
    pub clip_file_name: String,
    /// Procedencia declarada al importar.
    pub provenance: RecordProvenance,
    /// Medidas contadas sobre la copia registrada.
    pub measured: StoredMeasure,
    /// Guía enlazada por identidad al registrar.
    pub guide: RecordGuide,
}

/// Informe de importación (`import_received`).
#[derive(Clone, Debug, Serialize)]
pub struct ImportReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio del registro creado, tal como lo pidió quien importa.
    pub record: String,
    /// Manifiesto publicado, tal como lo pidió quien importa.
    pub manifest: String,
    /// Identidad propia de la toma recibida.
    pub identity: String,
    /// Huella Blake3 del clip recibido.
    pub blake3: String,
    /// Identidad de la guía enlazada.
    pub guide_identity: String,
    /// Huella Blake3 de la guía enlazada.
    pub guide_blake3: String,
    /// Fotogramas contados de la copia registrada.
    pub frames_counted: u32,
    /// Estado del registro recién creado.
    pub status: &'static str,
}

/// La toma anterior enlazada: la guía registrada al importar, por
/// identidad y huella. Volver a ella no sobrescribe ningún fichero.
#[derive(Clone, Debug, Serialize)]
pub struct PreviousTakeRef {
    /// Identidad de la guía anterior.
    pub guide_identity: String,
    /// Huella Blake3 de la guía anterior.
    pub guide_blake3: String,
    /// Nombre del fichero de la guía anterior.
    pub guide_file_name: String,
    /// Nombre de su manifiesto público, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_file_name: Option<String>,
    /// Identidad de la toma recibida registrada.
    pub received_identity: String,
}

/// Lee el manifiesto de un registro importado.
pub fn load_record(record_dir: &Path) -> Result<RecordManifest, RecibidaError> {
    let path = record_dir.join(MANIFEST_NAME);
    let raw = fs::read(&path).map_err(|e| {
        RecibidaError::new(
            INVALID_MANIFEST,
            format!("No se puede leer {}: {e}", path.display()),
        )
    })?;
    let manifest: RecordManifest = serde_json::from_slice(&raw).map_err(|e| {
        RecibidaError::new(
            INVALID_MANIFEST,
            format!("El manifiesto de la toma recibida no cumple el contrato: {e}"),
        )
    })?;
    if manifest.schema != SCHEMA
        || manifest.version != VERSION
        || manifest.clip_file_name != CLIP_NAME
    {
        return Err(RecibidaError::new(
            INVALID_MANIFEST,
            "El manifiesto no es un registro de toma recibida v1",
        ));
    }
    Ok(manifest)
}

/// La guía enlazada al importar, sin mutar el registro.
pub fn previous_take(record_dir: &Path) -> Result<PreviousTakeRef, RecibidaError> {
    let manifest = load_record(record_dir)?;
    Ok(PreviousTakeRef {
        guide_identity: manifest.guide.identity,
        guide_blake3: manifest.guide.blake3,
        guide_file_name: manifest.guide.file_name,
        manifest_file_name: manifest.guide.manifest_file_name,
        received_identity: manifest.identity,
    })
}

/// Ruta de la copia registrada tras comprobar que su huella sigue
/// siendo la del manifiesto.
fn verified_clip(record_dir: &Path, manifest: &RecordManifest) -> Result<PathBuf, RecibidaError> {
    let clip = record_dir.join(CLIP_NAME);
    let (hash, _) = hash_file(&clip)?;
    if hash != manifest.blake3 {
        return Err(RecibidaError::new(
            HASH_MISMATCH,
            format!(
                "La copia registrada {} ya no coincide con su huella del manifiesto",
                clip.display()
            ),
        ));
    }
    Ok(clip)
}

fn import_with_programs(
    source: &Path,
    dest_dir: &Path,
    provenance: &DeclaredProvenance,
    guide: &GuideRef,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<ImportReport, RecibidaError> {
    provenance.validate()?;
    if dest_dir.exists() {
        return Err(RecibidaError::new(
            DESTINATION_EXISTS,
            format!("El destino {} ya existe y no se toca", dest_dir.display()),
        ));
    }
    if !source.is_file() {
        return Err(invalid(format!(
            "La toma recibida {} no es un fichero",
            source.display()
        )));
    }
    if !guide.clip.is_file() {
        return Err(invalid(format!(
            "La guía {} no es un fichero",
            guide.clip.display()
        )));
    }
    // Medir antes de crear nada: si el clip no decodifica, no queda
    // ningún registro a medias. La guía se cuenta igual, sin tocarla.
    let guide_frames = fingerprints_with_program(&guide.clip, ffmpeg)?;
    let guide_measured = measure_with_programs(&guide.clip, ffprobe, &guide_frames)?;
    let _ = read_guide_manifest(guide.manifest.as_deref())?;
    let source_frames = fingerprints_with_program(source, ffmpeg)?;
    let source_measured = measure_with_programs(source, ffprobe, &source_frames)?;

    fs::create_dir(dest_dir)
        .map_err(|e| io_err(format!("Creando el registro {}: {e}", dest_dir.display())))?;
    let created = (|| -> Result<ImportReport, RecibidaError> {
        let clip_dest = dest_dir.join(CLIP_NAME);
        fs::copy(source, &clip_dest).map_err(|e| {
            io_err(format!(
                "Copiando la toma recibida a {}: {e}",
                clip_dest.display()
            ))
        })?;
        let (copy_hash, copy_bytes) = hash_file(&clip_dest)?;
        if copy_hash != source_measured.blake3 {
            return Err(io_err(
                "La copia registrada no coincide con el fichero de origen",
            ));
        }
        // Las medidas del manifiesto salen de la copia ya registrada,
        // contando sus fotogramas decodificados.
        let copy_frames = fingerprints_with_program(&clip_dest, ffmpeg)?;
        let copy_measured = measure_with_programs(&clip_dest, ffprobe, &copy_frames)?;
        let identity = received_identity(&copy_hash, &guide_measured.blake3, &provenance.origin);
        let manifest = RecordManifest {
            schema: SCHEMA.to_string(),
            version: VERSION,
            status: "pendiente_inspeccion".to_string(),
            identity: identity.clone(),
            blake3: copy_hash.clone(),
            bytes: copy_bytes,
            clip_file_name: CLIP_NAME.to_string(),
            provenance: RecordProvenance {
                origin: provenance.origin.clone(),
                declared_by: provenance.declared_by.clone(),
                source_file_name: file_name(source),
            },
            measured: StoredMeasure::from(&copy_measured),
            guide: RecordGuide {
                identity: guide_identity(&guide_measured.blake3),
                blake3: guide_measured.blake3.clone(),
                file_name: guide_measured.file_name.clone(),
                manifest_file_name: guide.manifest.as_deref().map(file_name),
                frames_counted: guide_measured.frames_counted,
                fps_num: guide_measured.fps_num,
                fps_den: guide_measured.fps_den,
            },
        };
        let manifest_path = dest_dir.join(MANIFEST_NAME);
        let mut out = fs::File::create_new(&manifest_path)
            .map_err(|e| io_err(format!("Creando {}: {e}", manifest_path.display())))?;
        out.write_all(
            serde_json::to_string_pretty(&manifest)
                .expect("manifiesto serializable")
                .as_bytes(),
        )
        .and_then(|_| out.write_all(b"\n"))
        .map_err(|e| io_err(format!("Escribiendo {}: {e}", manifest_path.display())))?;
        Ok(ImportReport {
            schema: SCHEMA,
            record: dest_dir.display().to_string(),
            manifest: manifest_path.display().to_string(),
            identity,
            blake3: copy_hash,
            guide_identity: guide_identity(&guide_measured.blake3),
            guide_blake3: guide_measured.blake3,
            frames_counted: copy_measured.frames_counted,
            status: "pendiente_inspeccion",
        })
    })();
    if created.is_err() {
        let _ = fs::remove_dir_all(dest_dir);
    }
    created
}

/// Importa una toma recibida en un directorio nuevo: copia el clip,
/// lo registra con identidad propia y procedencia declarada, y mide
/// la copia contando fotogramas. La guía y el origen quedan intactos.
pub fn import_received(
    source: &Path,
    dest_dir: &Path,
    provenance: &DeclaredProvenance,
    guide: &GuideRef,
) -> Result<ImportReport, RecibidaError> {
    import_with_programs(
        source,
        dest_dir,
        provenance,
        guide,
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
    )
}

/// La guía en el informe de comparación, con lo medido y lo declarado.
#[derive(Clone, Debug, Serialize)]
pub struct GuideSide {
    /// Identidad de la guía en su espacio de nombres propio.
    pub identity: String,
    /// Huella Blake3 de la guía.
    pub blake3: String,
    /// Nombre del fichero de la guía, sin rutas.
    pub file_name: String,
    /// Nombre de su manifiesto público, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_file_name: Option<String>,
    /// Fps declarado en el manifiesto, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_fps: Option<f64>,
    /// Fotogramas declarados en el manifiesto, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_frames_declared: Option<u32>,
    /// Ancho medido en píxeles.
    pub width: u32,
    /// Alto medido en píxeles.
    pub height: u32,
    /// Numerador de los fps medidos.
    pub fps_num: u32,
    /// Denominador de los fps medidos.
    pub fps_den: u32,
    /// Fps medidos, como número.
    pub fps: f64,
    /// Fotogramas contados decodificando.
    pub frames_counted: u32,
    /// Plano del manifiesto en el primer desvío, si se nombra.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shot_at_first_divergence: Option<String>,
}

/// La toma recibida en el informe, con su identidad propia.
#[derive(Clone, Debug, Serialize)]
pub struct ReceivedSide {
    /// Identidad propia de la toma recibida.
    pub identity: String,
    /// Huella Blake3 del clip recibido.
    pub blake3: String,
    /// Nombre del fichero recibido, sin rutas.
    pub file_name: String,
    /// Origen declarado al registrar, si vino de un registro.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance_origin: Option<String>,
    /// Quién declaró la procedencia, si vino de un registro.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance_declared_by: Option<String>,
    /// Ancho medido en píxeles.
    pub width: u32,
    /// Alto medido en píxeles.
    pub height: u32,
    /// Numerador de los fps medidos.
    pub fps_num: u32,
    /// Denominador de los fps medidos.
    pub fps_den: u32,
    /// Fps medidos, como número.
    pub fps: f64,
    /// Fotogramas contados decodificando.
    pub frames_counted: u32,
    /// Duración en segundos desde el conteo.
    pub duration_seconds: f64,
}

/// Método de comparación acotado, declarado en cada informe.
#[derive(Clone, Debug, Serialize)]
pub struct MethodInfo {
    /// Huella y distancia empleadas.
    pub fingerprint: &'static str,
    /// Umbral declarado de divergencia.
    pub divergence_threshold: f64,
    /// Margen declarado de resincronización.
    pub resync_margin: f64,
    /// Ventana inicial de búsqueda de desplazamiento.
    pub shift_window: usize,
    /// Desplazamiento inicial máximo buscado.
    pub shift_max: i64,
    /// Vecinos probados al resincronizar.
    pub resync_max_delta: i64,
    /// Alcance honesto del método.
    pub note: &'static str,
}

/// Un cambio de deriva detectado durante el barrido.
#[derive(Clone, Debug, Serialize)]
pub struct DriftChange {
    /// Fotograma recibido en el que se resincroniza.
    pub received_frame: u32,
    /// Fotograma de la guía esperado antes del cambio.
    pub guide_frame_from: i64,
    /// Fotograma de la guía que casa en su lugar.
    pub guide_frame_to: i64,
    /// Delta de deriva aplicado (`to - from`).
    pub delta: i64,
}

/// Alineación entre ambas escalas tras el barrido mecánico.
#[derive(Clone, Debug, Serialize)]
pub struct AlignmentInfo {
    /// Deriva inicial detectada en la ventana de arranque.
    pub initial_drift_frames: i64,
    /// Deriva con la que termina el barrido.
    pub final_drift_frames: i64,
    /// Fotogramas recibidos menos fotogramas de la guía, contados.
    pub frame_count_delta_received_minus_guide: i64,
    /// Cambios de deriva durante el barrido, en orden.
    pub drift_changes: Vec<DriftChange>,
    /// Mayor distancia alineada antes del primer desvío, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_aligned_distance_before_first_divergence: Option<f64>,
    /// Distancia alineada media antes del primer desvío, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_aligned_distance_before_first_divergence: Option<f64>,
}

/// El primer instante en que guía y recibida divergen, en ambas
/// escalas. Sin campo de veredicto: es una localización mecánica.
#[derive(Clone, Debug, Serialize)]
pub struct FirstDivergence {
    /// `inicio_desplazado`, `desfase_temporal` o `cambio_de_contenido`.
    pub kind: &'static str,
    /// Fotograma de la guía en el que divergen.
    pub guide_frame: u32,
    /// Segundo de la guía en ese fotograma.
    pub guide_seconds: f64,
    /// Fotograma recibido en el que divergen.
    pub received_frame: u32,
    /// Segundo recibido en ese fotograma, en su propia escala.
    pub received_seconds: f64,
    /// Deriva esperada en ese instante (guía − recibido en contenido).
    pub drift_frames: i64,
    /// Distancia al fotograma alineado esperado, si existe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_aligned: Option<f64>,
    /// Distancia al mismo índice sin alineación, si existe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_same_index: Option<f64>,
    /// Distancia al mejor fotograma vecino, si se probó.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_best_match: Option<f64>,
    /// Fotograma de la guía que mejor casa, si se probó un vecino.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best_match_guide_frame: Option<u32>,
}

/// La anotación independiente tal como entra en el informe, marcada
/// como independiente: no procede de ninguna medida geométrica.
#[derive(Clone, Debug, Serialize)]
pub struct AnnotationRecord {
    /// Esquema de la anotación.
    pub schema: String,
    /// Fotograma de la guía anotado.
    pub frame: u32,
    /// Qué se esperaba ver.
    pub expected: String,
    /// Qué se ve en la recibida.
    pub observed: String,
    /// Quién firma la observación.
    pub signed_by: String,
    /// Clase de la firma: `manual` o `declarada`.
    pub kind: String,
    /// Nota libre, si la hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Siempre verdadero: la anotación no se hereda del ensayo.
    pub independent: bool,
}

/// Contraste entre la anotación y el primer desvío mecánico.
#[derive(Clone, Debug, Serialize)]
pub struct SemanticCheck {
    /// Fotograma anotado en la escala de la guía.
    pub annotation_frame: u32,
    /// Qué se esperaba ver, según la anotación.
    pub expected: String,
    /// Qué se ve, según la anotación.
    pub observed: String,
    /// Fotograma de la guía del primer desvío mecánico, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_divergence_guide_frame: Option<u32>,
    /// Verdadero solo si ambos coinciden en el mismo fotograma.
    pub coincides_with_first_divergence: bool,
    /// De dónde sale esta comprobación.
    pub source: &'static str,
}

/// Informe de comparar una toma recibida con la guía. Este informe no
/// tiene ningún campo de veredicto geométrico ni aprobado: el estado
/// es `pendiente_inspeccion` sin anotación y `con_anotacion` con ella.
#[derive(Clone, Debug, Serialize)]
pub struct CompareReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// `pendiente_inspeccion` o `con_anotacion`.
    pub status: &'static str,
    /// La guía comparada.
    pub guide: GuideSide,
    /// La toma recibida comparada.
    pub received: ReceivedSide,
    /// Método y tolerancia declarados.
    pub method: MethodInfo,
    /// Alineación resultante en ambas escalas.
    pub alignment: AlignmentInfo,
    /// Primer desvío localizado, si lo hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_divergence: Option<FirstDivergence>,
    /// Anotación independiente aportada, si la hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotation: Option<AnnotationRecord>,
    /// Contraste anotación frente a desvío mecánico, si hubo anotación.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic: Option<SemanticCheck>,
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

#[allow(clippy::too_many_arguments)]
fn compare_core(
    guide_measured: &MeasuredClip,
    guide_frames: &[Vec<u8>],
    guide_info: &GuideManifestInfo,
    received_measured: &MeasuredClip,
    received_frames: &[Vec<u8>],
    received_identity_value: String,
    provenance: Option<(&str, &str)>,
    annotation: Option<&Annotation>,
) -> Result<CompareReport, RecibidaError> {
    if let Some(ann) = annotation {
        ann.validate()?;
        if ann.frame >= guide_measured.frames_counted {
            return Err(RecibidaError::new(
                INVALID_ANNOTATION,
                format!(
                    "La anotación apunta al fotograma {} y la guía solo tiene {} contados",
                    ann.frame, guide_measured.frames_counted
                ),
            ));
        }
    }
    let guide_len = guide_frames.len() as i64;
    let received_len = received_frames.len() as i64;

    // Inicio desplazado: en la ventana inicial, el desplazamiento que
    // mejor casa debe ganar al índice directo con el margen declarado.
    let window = (SHIFT_WINDOW as i64).min(received_len).max(0);
    let mean_for_shift = |shift: i64| -> Option<f64> {
        let mut values = Vec::new();
        for i in 0..window {
            if let (Some(rec), Some(gui)) = (at(received_frames, i), at(guide_frames, i + shift)) {
                values.push(fingerprint_distance(rec, gui));
            }
        }
        (values.len() >= 10).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let mean_zero = mean_for_shift(0).unwrap_or(f64::INFINITY);
    let mut best_shift = 0i64;
    let mut best_mean = mean_zero;
    for shift in -SHIFT_MAX..=SHIFT_MAX {
        if shift == 0 {
            continue;
        }
        if let Some(m) = mean_for_shift(shift)
            && m < best_mean
        {
            best_mean = m;
            best_shift = shift;
        }
    }
    let mut drift = 0i64;
    let mut first: Option<FirstDivergence> = None;
    if best_shift != 0
        && best_mean <= DIVERGENCE_THRESHOLD
        && mean_zero - best_mean >= RESYNC_MARGIN
    {
        drift = best_shift;
        let rec0 = &received_frames[0];
        let aligned = at(guide_frames, best_shift).map(|g| fingerprint_distance(rec0, g));
        first = Some(FirstDivergence {
            kind: "inicio_desplazado",
            guide_frame: best_shift.max(0) as u32,
            guide_seconds: best_shift.max(0) as f64 / guide_measured.fps,
            received_frame: 0,
            received_seconds: 0.0,
            drift_frames: best_shift,
            distance_aligned: aligned,
            distance_same_index: at(guide_frames, 0).map(|g| fingerprint_distance(rec0, g)),
            distance_best_match: aligned,
            best_match_guide_frame: (best_shift >= 0).then_some(best_shift as u32),
        });
    }
    let initial_drift = drift;
    let had_initial_divergence = first.is_some();
    let mut before_first: Vec<f64> = Vec::new();
    let mut drift_changes = Vec::new();

    for i in 0..received_len {
        let g = i + drift;
        let Some(aligned_fp) = at(guide_frames, g) else {
            if first.is_none() {
                let clamped = g.clamp(0, (guide_len - 1).max(0));
                first = Some(FirstDivergence {
                    kind: "cambio_de_contenido",
                    guide_frame: clamped as u32,
                    guide_seconds: clamped as f64 / guide_measured.fps,
                    received_frame: i as u32,
                    received_seconds: i as f64 / received_measured.fps,
                    drift_frames: drift,
                    distance_aligned: None,
                    distance_same_index: at(guide_frames, i)
                        .map(|gp| fingerprint_distance(&received_frames[i as usize], gp)),
                    distance_best_match: None,
                    best_match_guide_frame: None,
                });
            }
            continue;
        };
        let rec_fp = &received_frames[i as usize];
        let dist_aligned = fingerprint_distance(rec_fp, aligned_fp);
        let mut best_delta: Option<i64> = None;
        let mut best_dist: Option<f64> = None;
        for delta in -RESYNC_MAX_DELTA..=RESYNC_MAX_DELTA {
            if delta == 0 {
                continue;
            }
            if let Some(candidate) = at(guide_frames, g + delta) {
                let d = fingerprint_distance(rec_fp, candidate);
                if best_dist.is_none_or(|bd| d < bd) {
                    best_dist = Some(d);
                    best_delta = Some(delta);
                }
            }
        }
        let resync = best_dist
            .is_some_and(|bd| bd <= DIVERGENCE_THRESHOLD && bd < dist_aligned - RESYNC_MARGIN);
        let candidate = dist_aligned > DIVERGENCE_THRESHOLD || resync;
        if candidate {
            if first.is_none() {
                first = Some(FirstDivergence {
                    kind: if resync {
                        "desfase_temporal"
                    } else {
                        "cambio_de_contenido"
                    },
                    guide_frame: g as u32,
                    guide_seconds: g as f64 / guide_measured.fps,
                    received_frame: i as u32,
                    received_seconds: i as f64 / received_measured.fps,
                    drift_frames: drift,
                    distance_aligned: Some(dist_aligned),
                    distance_same_index: at(guide_frames, i)
                        .map(|gp| fingerprint_distance(rec_fp, gp)),
                    distance_best_match: best_dist,
                    best_match_guide_frame: best_delta.map(|d| (g + d).max(0) as u32),
                });
            }
            if resync {
                let delta = best_delta.expect("resync exige delta");
                drift_changes.push(DriftChange {
                    received_frame: i as u32,
                    guide_frame_from: g,
                    guide_frame_to: g + delta,
                    delta,
                });
                drift += delta;
            }
        } else if first.is_none() || (had_initial_divergence && i < SHIFT_WINDOW as i64) {
            before_first.push(dist_aligned);
        }
    }

    let shot = first
        .as_ref()
        .and_then(|f| guide_info.shot_at(f.guide_frame));
    let annotation_record = annotation.map(|ann| AnnotationRecord {
        schema: ann.schema.clone(),
        frame: ann.frame,
        expected: ann.expected.clone(),
        observed: ann.observed.clone(),
        signed_by: ann.signed_by.clone(),
        kind: ann.kind.clone(),
        note: ann.note.clone(),
        independent: true,
    });
    let semantic = annotation.map(|ann| SemanticCheck {
        annotation_frame: ann.frame,
        expected: ann.expected.clone(),
        observed: ann.observed.clone(),
        first_divergence_guide_frame: first.as_ref().map(|f| f.guide_frame),
        coincides_with_first_divergence: first.as_ref().is_some_and(|f| f.guide_frame == ann.frame),
        source: "anotacion_independiente_frente_a_desvio_mecanico",
    });
    Ok(CompareReport {
        schema: COMPARE_SCHEMA,
        status: if annotation.is_some() {
            "con_anotacion"
        } else {
            "pendiente_inspeccion"
        },
        guide: GuideSide {
            identity: guide_identity(&guide_measured.blake3),
            blake3: guide_measured.blake3.clone(),
            file_name: guide_measured.file_name.clone(),
            manifest_file_name: None,
            manifest_fps: guide_info.fps_declared,
            manifest_frames_declared: guide_info.frames_declared,
            width: guide_measured.width,
            height: guide_measured.height,
            fps_num: guide_measured.fps_num,
            fps_den: guide_measured.fps_den,
            fps: guide_measured.fps,
            frames_counted: guide_measured.frames_counted,
            shot_at_first_divergence: shot,
        },
        received: ReceivedSide {
            identity: received_identity_value,
            blake3: received_measured.blake3.clone(),
            file_name: received_measured.file_name.clone(),
            provenance_origin: provenance.map(|p| p.0.to_string()),
            provenance_declared_by: provenance.map(|p| p.1.to_string()),
            width: received_measured.width,
            height: received_measured.height,
            fps_num: received_measured.fps_num,
            fps_den: received_measured.fps_den,
            fps: received_measured.fps,
            frames_counted: received_measured.frames_counted,
            duration_seconds: received_measured.duration_seconds,
        },
        method: MethodInfo {
            fingerprint: "gray48x27-area-mae-v1",
            divergence_threshold: DIVERGENCE_THRESHOLD,
            resync_margin: RESYNC_MARGIN,
            shift_window: SHIFT_WINDOW,
            shift_max: SHIFT_MAX,
            resync_max_delta: RESYNC_MAX_DELTA,
            note: "Alcance acotado al material sintético de las pruebas: re-encode fiel sin desvío, falta de un fotograma, inicio desplazado y desaparición de sujeto; sin detector universal.",
        },
        alignment: AlignmentInfo {
            initial_drift_frames: initial_drift,
            final_drift_frames: drift,
            frame_count_delta_received_minus_guide: received_len - guide_len,
            drift_changes,
            max_aligned_distance_before_first_divergence: before_first
                .iter()
                .copied()
                .reduce(f64::max),
            mean_aligned_distance_before_first_divergence: mean(&before_first),
        },
        first_divergence: first,
        annotation: annotation_record,
        semantic,
    })
}

fn compare_clips_with_programs(
    guide: &GuideRef,
    received: &Path,
    annotation: Option<&Annotation>,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<CompareReport, RecibidaError> {
    if !guide.clip.is_file() {
        return Err(invalid(format!(
            "La guía {} no es un fichero",
            guide.clip.display()
        )));
    }
    if !received.is_file() {
        return Err(invalid(format!(
            "La toma recibida {} no es un fichero",
            received.display()
        )));
    }
    let info = read_guide_manifest(guide.manifest.as_deref())?;
    let guide_frames = fingerprints_with_program(&guide.clip, ffmpeg)?;
    let guide_measured = measure_with_programs(&guide.clip, ffprobe, &guide_frames)?;
    let received_frames = fingerprints_with_program(received, ffmpeg)?;
    let received_measured = measure_with_programs(received, ffprobe, &received_frames)?;
    let identity = received_identity(
        &received_measured.blake3,
        &guide_measured.blake3,
        "sin-registro",
    );
    let mut report = compare_core(
        &guide_measured,
        &guide_frames,
        &info,
        &received_measured,
        &received_frames,
        identity,
        None,
        annotation,
    )?;
    report.guide.manifest_file_name = guide.manifest.as_deref().map(file_name);
    Ok(report)
}

/// Compara un clip recibido suelto con la guía. Sin registro previo no
/// hay procedencia declarada: el informe lo dice con campos ausentes.
pub fn compare_clips(
    guide: &GuideRef,
    received: &Path,
    annotation: Option<&Annotation>,
) -> Result<CompareReport, RecibidaError> {
    compare_clips_with_programs(
        guide,
        received,
        annotation,
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
    )
}

fn compare_record_with_programs(
    record_dir: &Path,
    guide: &GuideRef,
    annotation: Option<&Annotation>,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<CompareReport, RecibidaError> {
    let manifest = load_record(record_dir)?;
    let clip = verified_clip(record_dir, &manifest)?;
    let info = read_guide_manifest(guide.manifest.as_deref())?;
    let guide_frames = fingerprints_with_program(&guide.clip, ffmpeg)?;
    let guide_measured = measure_with_programs(&guide.clip, ffprobe, &guide_frames)?;
    if guide_measured.blake3 != manifest.guide.blake3 {
        return Err(RecibidaError::new(
            HASH_MISMATCH,
            "La guía aportada no es la guía enlazada al registrar la toma",
        ));
    }
    let received_frames = fingerprints_with_program(&clip, ffmpeg)?;
    let received_measured = measure_with_programs(&clip, ffprobe, &received_frames)?;
    let mut report = compare_core(
        &guide_measured,
        &guide_frames,
        &info,
        &received_measured,
        &received_frames,
        manifest.identity.clone(),
        Some((
            &manifest.provenance.origin,
            &manifest.provenance.declared_by,
        )),
        annotation,
    )?;
    report.guide.manifest_file_name = guide
        .manifest
        .as_deref()
        .map(file_name)
        .or_else(|| manifest.guide.manifest_file_name.clone());
    Ok(report)
}

/// Compara la copia registrada de una toma importada con la guía
/// enlazada al registrarla, comprobando ambas huellas.
pub fn compare_record(
    record_dir: &Path,
    guide: &GuideRef,
    annotation: Option<&Annotation>,
) -> Result<CompareReport, RecibidaError> {
    compare_record_with_programs(
        record_dir,
        guide,
        annotation,
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
    )
}

/// Clase declarada de un desvío al clasificar una toma recibida.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviationKind {
    /// El contenido casa desplazado en el tiempo.
    DesfaseTemporal,
    /// Falta el sujeto que la guía muestra.
    SujetoAusente,
    /// El sujeto aparece duplicado.
    SujetoDuplicado,
    /// Otra cámara u otro encuadre.
    CamaraDistinta,
    /// Otro desvío descrito en texto libre.
    Otro,
}
impl DeviationKind {
    /// Nombre estable de la clase en los registros.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DesfaseTemporal => "desfase_temporal",
            Self::SujetoAusente => "sujeto_ausente",
            Self::SujetoDuplicado => "sujeto_duplicado",
            Self::CamaraDistinta => "camara_distinta",
            Self::Otro => "otro",
        }
    }
    /// Parsea el nombre estable de una clase.
    pub fn parse(raw: &str) -> Result<Self, RecibidaError> {
        match raw {
            "desfase_temporal" => Ok(Self::DesfaseTemporal),
            "sujeto_ausente" => Ok(Self::SujetoAusente),
            "sujeto_duplicado" => Ok(Self::SujetoDuplicado),
            "camara_distinta" => Ok(Self::CamaraDistinta),
            "otro" => Ok(Self::Otro),
            other => Err(invalid(format!("Clase de desvío desconocida {other:?}"))),
        }
    }
    /// Taxonomía mínima declarada, en orden de presentación.
    pub fn taxonomy() -> [Self; 5] {
        [
            Self::DesfaseTemporal,
            Self::SujetoAusente,
            Self::SujetoDuplicado,
            Self::CamaraDistinta,
            Self::Otro,
        ]
    }
}

/// Registro local de clasificación de un desvío.
#[derive(Clone, Debug, Serialize)]
pub struct ClassificationRecord {
    /// Identificador del esquema del registro.
    pub schema: &'static str,
    /// Identidad de la toma recibida registrada.
    pub received_identity: String,
    /// Huella del clip recibido.
    pub received_blake3: String,
    /// Identidad de la guía enlazada.
    pub guide_identity: String,
    /// Huella de la guía.
    pub guide_blake3: String,
    /// Clase declarada del desvío.
    pub kind: &'static str,
    /// Texto libre de quien clasifica.
    pub free_text: String,
    /// Primer desvío mecánico del informe clasificado, si lo hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_divergence: Option<FirstDivergence>,
    /// Efecto del registro: solo deja constancia local.
    pub effect: &'static str,
}

/// Informe de clasificar (`classify`).
#[derive(Clone, Debug, Serialize)]
pub struct ClassificationReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio del registro, tal como lo pidió quien clasifica.
    pub record: String,
    /// Fichero de clasificación publicado.
    pub classification: String,
    /// Clase declarada.
    pub kind: &'static str,
    /// Identidad de la toma recibida.
    pub received_identity: String,
    /// Huella del clip recibido.
    pub received_blake3: String,
}

/// Informe de rechazar (`reject`).
#[derive(Clone, Debug, Serialize)]
pub struct RejectionReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Directorio del registro, tal como lo pidió quien rechaza.
    pub record: String,
    /// Fichero de rechazo publicado.
    pub rejection: String,
    /// Identidad de la toma recibida rechazada.
    pub received_identity: String,
    /// Huella del clip recibido rechazado.
    pub received_blake3: String,
    /// Efecto declarado: ningún camino genera una toma nueva.
    pub effect: &'static str,
}

fn check_report_matches_record(
    manifest: &RecordManifest,
    report: &CompareReport,
) -> Result<(), RecibidaError> {
    if report.received.blake3 != manifest.blake3 || report.guide.blake3 != manifest.guide.blake3 {
        return Err(RecibidaError::new(
            HASH_MISMATCH,
            "El informe no corresponde a las huellas registradas de guía y recibida",
        ));
    }
    Ok(())
}

fn write_new_json(path: &Path, value: &serde_json::Value) -> Result<(), RecibidaError> {
    if path.exists() {
        return Err(RecibidaError::new(
            DESTINATION_EXISTS,
            format!("El destino {} ya existe y no se toca", path.display()),
        ));
    }
    // Sin parciales (SAI-040): temporal en el mismo directorio +
    // enlace, vía `crate::publicar`; un fallo a mitad no deja un
    // registro ocupando el nombre final.
    let mut contenido = serde_json::to_string_pretty(value)
        .expect("registro serializable")
        .into_bytes();
    contenido.push(b'\n');
    crate::publicar::publicar_bytes(path, &contenido)
        .map_err(|e| io_err(format!("Escribiendo {}: {e}", path.display())))
}

/// Clasifica el primer desvío de una toma registrada guardando un
/// registro local nuevo con la huella de ambas piezas. No genera
/// ninguna toma: solo escribe `clasificacion.json` en el registro.
/// La clase `otro` exige texto libre que describa el desvío.
pub fn classify(
    record_dir: &Path,
    report: &CompareReport,
    kind: DeviationKind,
    free_text: &str,
) -> Result<ClassificationReport, RecibidaError> {
    if kind == DeviationKind::Otro && free_text.trim().is_empty() {
        return Err(invalid(
            "La clase otro exige un texto que describa el desvío",
        ));
    }
    if free_text.chars().count() > 2000 {
        return Err(invalid(
            "El texto libre de la clasificación supera los 2000 caracteres",
        ));
    }
    let manifest = load_record(record_dir)?;
    let _ = verified_clip(record_dir, &manifest)?;
    check_report_matches_record(&manifest, report)?;
    let record = ClassificationRecord {
        schema: CLASSIFICATION_SCHEMA,
        received_identity: manifest.identity.clone(),
        received_blake3: manifest.blake3.clone(),
        guide_identity: manifest.guide.identity.clone(),
        guide_blake3: manifest.guide.blake3.clone(),
        kind: kind.as_str(),
        free_text: free_text.to_string(),
        first_divergence: report.first_divergence.clone(),
        effect: "solo_registro_local",
    };
    let path = record_dir.join(CLASSIFICATION_NAME);
    write_new_json(
        &path,
        &serde_json::to_value(&record).expect("clasificación serializable"),
    )?;
    Ok(ClassificationReport {
        schema: CLASSIFICATION_SCHEMA,
        record: record_dir.display().to_string(),
        classification: path.display().to_string(),
        kind: kind.as_str(),
        received_identity: manifest.identity,
        received_blake3: manifest.blake3,
    })
}

/// Rechaza una toma recibida registrada. El rechazo es solo un
/// estado local (`rechazo.json` con ambas huellas): este camino no
/// invoca generación alguna, ni codificador de tomas ni guía nueva.
pub fn reject(
    record_dir: &Path,
    report: &CompareReport,
    reason: &str,
) -> Result<RejectionReport, RecibidaError> {
    if reason.trim().is_empty() {
        return Err(invalid("El rechazo exige un motivo"));
    }
    let manifest = load_record(record_dir)?;
    let _ = verified_clip(record_dir, &manifest)?;
    check_report_matches_record(&manifest, report)?;
    let path = record_dir.join(REJECTION_NAME);
    let value = serde_json::json!({
        "schema": REJECTION_SCHEMA,
        "received_identity": manifest.identity,
        "received_blake3": manifest.blake3,
        "guide_identity": manifest.guide.identity,
        "guide_blake3": manifest.guide.blake3,
        "reason": reason,
        "effect": "sin_generacion",
        "note": "Rechazo local: no se genera ninguna toma nueva.",
    });
    write_new_json(&path, &value)?;
    Ok(RejectionReport {
        schema: REJECTION_SCHEMA,
        record: record_dir.display().to_string(),
        rejection: path.display().to_string(),
        received_identity: manifest.identity,
        received_blake3: manifest.blake3,
        effect: "sin_generacion",
    })
}

/// Identificador del visor autónomo de la toma recibida.
pub const VIEWER_SCHEMA: &str = "saiakera.recibida-viewer.v1";

/// Un instante adyacente al primer desvío, en ambas escalas, con las
/// imágenes ya extraídas de cada clip.
#[derive(Clone, Debug, Serialize)]
pub struct SampleFrame {
    /// Desplazamiento desde el primer desvío: -1, 0 o 1.
    pub offset: i64,
    /// Fotograma de la guía, si existe en ese instante.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_frame: Option<u32>,
    /// Segundo de la guía en ese fotograma.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_seconds: Option<f64>,
    /// Fotograma recibido, si existe en ese instante.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_frame: Option<u32>,
    /// Segundo recibido en su propia escala.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_seconds: Option<f64>,
    /// Fotograma de la guía en JPEG base64, si se extrajo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_image: Option<String>,
    /// Fotograma recibido en JPEG base64, si se extrajo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_image: Option<String>,
}

/// Datos que el visor autónomo reproduce sin generar nada nuevo.
#[derive(Clone, Debug, Serialize)]
pub struct ViewerPayload {
    /// Informe de comparación completo.
    pub compare: CompareReport,
    /// Toma anterior enlazada por identidad.
    pub previous: PreviousTakeRef,
    /// Taxonomía mínima de clasificación.
    pub taxonomy: Vec<&'static str>,
    /// Instantes adyacentes al primer desvío.
    pub samples: Vec<SampleFrame>,
}

/// Informe de escribir el visor (`write_viewer`).
#[derive(Clone, Debug, Serialize)]
pub struct ViewerReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Destino del visor, tal como lo pidió quien lo escribe.
    pub viewer: String,
    /// Huella del clip recibido en el informe.
    pub received_blake3: String,
    /// Huella de la guía en el informe.
    pub guide_blake3: String,
    /// Instantes mostrados en el visor.
    pub samples: usize,
}

fn extract_jpeg_with_program(
    path: &Path,
    frame: u32,
    ffmpeg: &Path,
) -> Result<Option<String>, RecibidaError> {
    let filter = format!("select='eq(n\\,{frame})',scale=288:162");
    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-vf",
            &filter,
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            RecibidaError::new(
                DECODER_UNAVAILABLE,
                format!("No se puede lanzar el decodificador externo: {e}"),
            )
        })?;
    Ok((out.status.success() && !out.stdout.is_empty()).then(|| STANDARD.encode(&out.stdout)))
}

fn samples_with_programs(
    guide_clip: &Path,
    received_clip: &Path,
    report: &CompareReport,
    ffmpeg: &Path,
) -> Result<Vec<SampleFrame>, RecibidaError> {
    let (guide_center, received_center) =
        report.first_divergence.as_ref().map_or((0i64, 0i64), |f| {
            (i64::from(f.guide_frame), i64::from(f.received_frame))
        });
    let mut samples = Vec::new();
    for offset in [-1i64, 0, 1] {
        let gf = guide_center + offset;
        let rf = received_center + offset;
        let guide_ok = gf >= 0 && gf < i64::from(report.guide.frames_counted);
        let received_ok = rf >= 0 && rf < i64::from(report.received.frames_counted);
        samples.push(SampleFrame {
            offset,
            guide_frame: guide_ok.then_some(gf as u32),
            guide_seconds: guide_ok.then(|| gf as f64 / report.guide.fps),
            received_frame: received_ok.then_some(rf as u32),
            received_seconds: received_ok.then(|| rf as f64 / report.received.fps),
            guide_image: if guide_ok {
                extract_jpeg_with_program(guide_clip, gf as u32, ffmpeg)?
            } else {
                None
            },
            received_image: if received_ok {
                extract_jpeg_with_program(received_clip, rf as u32, ffmpeg)?
            } else {
                None
            },
        });
    }
    Ok(samples)
}

/// Escribe el visor HTML autónomo en un destino nuevo: guía y
/// recibida lado a lado en el primer desvío y los adyacentes, con
/// navegación anterior/siguiente, clasificación declarada y vuelta
/// a la toma anterior enlazada. No sobrescribe un destino existente.
pub fn write_viewer(
    dest: &Path,
    guide_clip: &Path,
    received_clip: &Path,
    report: &CompareReport,
    previous: &PreviousTakeRef,
) -> Result<ViewerReport, RecibidaError> {
    if dest.exists() {
        return Err(RecibidaError::new(
            DESTINATION_EXISTS,
            format!("El destino {} ya existe y no se toca", dest.display()),
        ));
    }
    let samples = samples_with_programs(guide_clip, received_clip, report, Path::new("ffmpeg"))?;
    let payload = ViewerPayload {
        compare: report.clone(),
        previous: previous.clone(),
        taxonomy: DeviationKind::taxonomy()
            .iter()
            .map(DeviationKind::as_str)
            .collect(),
        samples: samples.clone(),
    };
    let (head, tail) = include_str!("recibida.html")
        .split_once("/*PAYLOAD*/")
        .ok_or_else(|| io_err("La plantilla del visor no trae el marcador de datos"))?;
    // Sin parciales (SAI-040): el visor se escribe sobre un
    // temporal del mismo directorio y se publica por enlace
    // (`crate::publicar`); un fallo a mitad no deja un visor roto
    // ocupando el nombre final.
    crate::publicar::publicar_nuevo(dest, |out| {
        out.write_all(head.as_bytes())?;
        serde_json::to_writer(&mut *out, &payload).map_err(std::io::Error::from)?;
        out.write_all(tail.as_bytes())
    })
    .map_err(|e| io_err(format!("Escribiendo {}: {e}", dest.display())))?;
    Ok(ViewerReport {
        schema: VIEWER_SCHEMA,
        viewer: dest.display().to_string(),
        received_blake3: report.received.blake3.clone(),
        guide_blake3: report.guide.blake3.clone(),
        samples: samples.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;
    use crate::scene::{H, Layout, View, W};
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai034-recibida-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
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

    fn run_ok(program: &str, args: &[&str], what: &str) {
        let out = Command::new(program).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn evidence_guide() -> GuideRef {
        GuideRef {
            clip: PathBuf::from("evidence/guide.mp4"),
            manifest: None,
        }
    }

    fn make_reencode(source: &Path, dest: &Path, crf: u8) {
        let crf = crf.to_string();
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-i",
                source.to_str().unwrap(),
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                &crf,
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "re-encode",
        );
    }

    fn make_missing_frame(guide: &Path, dest: &Path, missing: u32) {
        let filter = format!("select='not(eq(n\\,{missing}))',setpts=N/(24*TB)");
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-i",
                guide.to_str().unwrap(),
                "-vf",
                &filter,
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "drop frame",
        );
    }

    fn make_shifted_start(guide: &Path, dest: &Path, skip: u32) {
        let filter = format!("trim=start_frame={skip},setpts=N/(24*TB)");
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-i",
                guide.to_str().unwrap(),
                "-vf",
                &filter,
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "shifted start",
        );
    }

    fn puerto_frame(frame: u32, radius: f32) -> Vec<u8> {
        let layout = Layout {
            radius,
            ..Layout::puerto()
        };
        let view = View::with_layout(frame, 120u32, 24, 550, layout);
        render::rgb(&view)
    }

    fn encode_rgb_frames(frames: &[Vec<u8>], dest: &Path) {
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-s",
                &format!("{W}x{H}"),
                "-r",
                "24",
                "-i",
                "-",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
            ])
            .arg(dest)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            for frame in frames {
                assert_eq!(frame.len(), W * H * 3);
                stdin.write_all(frame).unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "encode: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Par sintético del caso F72: 80 fotogramas de puerto a 550 cm
    /// (la cámara de la propuesta, con la sonda visible desde F72).
    /// La recibida usa los mismos renders hasta F71 y renders con la
    /// sonda retirada (radio 0) desde F72. El recorte a 80 fotogramas
    /// de la línea de 120 se declara: basta para fijar el adyacente
    /// F71/F72/F73. La comparación no usa estos renders: solo lee los
    /// dos MP4 resultantes y el manifiesto público mínimo.
    fn build_probe_pair(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let guide_frames: Vec<Vec<u8>> = (0..80)
            .map(|f| puerto_frame(f, Layout::puerto().radius))
            .collect();
        let mut received_frames: Vec<Vec<u8>> = guide_frames[..72].to_vec();
        for f in 72..80 {
            received_frames.push(puerto_frame(f, 0.0));
        }
        let guide = dir.join("guia-f72.mp4");
        let received = dir.join("recibida-f72.mp4");
        encode_rgb_frames(&guide_frames, &guide);
        encode_rgb_frames(&received_frames, &received);
        let manifest = dir.join("guia-f72.manifest.json");
        fs::write(
            &manifest,
            serde_json::json!({
                "schema": "saiakera.guide.v1", "fps": 24, "frames": 80,
                "shots": [{"id": "puerto-01", "start": 0, "end": 80}]
            })
            .to_string(),
        )
        .unwrap();
        (guide, received, manifest)
    }

    fn probe_annotation() -> Annotation {
        Annotation {
            schema: ANNOTATION_SCHEMA.to_string(),
            frame: 72,
            expected: "La sonda se ve junto al pilar desde F72".to_string(),
            observed: "La sonda no aparece desde F72".to_string(),
            signed_by: "observacion-manual-sintetica-sai034".to_string(),
            kind: "manual".to_string(),
            note: Some("Secuencia sintética generada por código para SAI-034; la anotación la firma quien observa, no el ensayo geométrico.".to_string()),
        }
    }

    #[test]
    fn importacion_registra_identidad_propia_y_no_muta_la_guia_ni_el_origen() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("importa");
        let guide = evidence_guide();
        let guide_path = guide.clip.clone();
        let source = dir.join("fuente-recibida.mp4");
        make_reencode(&guide_path, &source, 18);
        let guide_hash_before = hash_file(&guide_path).unwrap();
        let source_hash_before = hash_file(&source).unwrap();

        let record = dir.join("registro");
        let provenance = DeclaredProvenance {
            origin: "generador externo sintético de prueba".to_string(),
            declared_by: "supervision-sai034".to_string(),
        };
        let report = import_received(&source, &record, &provenance, &guide).unwrap();
        assert_eq!(report.status, "pendiente_inspeccion");
        assert_ne!(report.identity, report.guide_identity);
        assert_eq!(report.frames_counted, 120);
        let manifest = load_record(&record).unwrap();
        assert_ne!(
            manifest.blake3, manifest.guide.blake3,
            "huellas de guía y recibida distintas"
        );
        assert_eq!(manifest.identity, report.identity);
        assert_eq!(
            manifest.measured.frames_counted, 120,
            "conteo decodificado, no declarado"
        );
        assert_eq!(
            (manifest.measured.fps_num, manifest.measured.fps_den),
            (24, 1)
        );
        assert_eq!(
            (manifest.measured.width, manifest.measured.height),
            (W as u32, H as u32)
        );
        assert_eq!(manifest.provenance.source_file_name, "fuente-recibida.mp4");
        assert_eq!(hash_file(&guide_path).unwrap(), guide_hash_before);
        assert_eq!(hash_file(&source).unwrap(), source_hash_before);
        let manifest_hash_before = hash_file(&record.join(MANIFEST_NAME)).unwrap();

        // Destino ocupado: error sin tocar el registro.
        let again = import_received(&source, &record, &provenance, &guide).unwrap_err();
        assert_eq!(again.code, DESTINATION_EXISTS);
        assert_eq!(
            hash_file(&record.join(MANIFEST_NAME)).unwrap(),
            manifest_hash_before
        );

        // Comparar, clasificar y rechazar no mutan guía, origen ni manifiesto.
        let compare = compare_record(&record, &guide, None).unwrap();
        assert!(
            compare.first_divergence.is_none(),
            "el re-encode fiel es el control sin desvío"
        );
        assert_eq!(compare.status, "pendiente_inspeccion");
        let bad = classify(&record, &compare, DeviationKind::Otro, "  ").unwrap_err();
        assert_eq!(bad.code, INVALID_ARGUMENT);
        assert!(!record.join(CLASSIFICATION_NAME).exists());
        let classified = classify(
            &record,
            &compare,
            DeviationKind::Otro,
            "Re-encode fiel de control, sin desvío mecánico.",
        )
        .unwrap();
        assert_eq!(classified.kind, "otro");
        let record_json: serde_json::Value =
            serde_json::from_slice(&fs::read(record.join(CLASSIFICATION_NAME)).unwrap()).unwrap();
        assert_eq!(record_json["received_blake3"], manifest.blake3);
        assert_eq!(record_json["guide_blake3"], manifest.guide.blake3);
        assert_eq!(record_json["received_identity"], report.identity);
        assert_eq!(record_json["effect"], "solo_registro_local");
        let second =
            classify(&record, &compare, DeviationKind::DesfaseTemporal, "tarde").unwrap_err();
        assert_eq!(second.code, DESTINATION_EXISTS);

        let rejected = reject(
            &record,
            &compare,
            "Control sintético sin desvío; se rechaza como ejercicio.",
        )
        .unwrap();
        assert_eq!(rejected.effect, "sin_generacion");
        let rejection_json: serde_json::Value =
            serde_json::from_slice(&fs::read(record.join(REJECTION_NAME)).unwrap()).unwrap();
        assert_eq!(rejection_json["effect"], "sin_generacion");
        assert_eq!(rejection_json["received_blake3"], manifest.blake3);

        let mut names: Vec<String> = fs::read_dir(&record)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "clasificacion.json",
                "rechazo.json",
                "recibida.json",
                "recibida.mp4"
            ],
            "rechazar no crea ninguna toma nueva"
        );

        let previous = previous_take(&record).unwrap();
        assert_eq!(previous.guide_identity, compare.guide.identity);
        assert_eq!(previous.guide_blake3, compare.guide.blake3);
        assert_eq!(previous.received_identity, manifest.identity);
        assert_eq!(hash_file(&guide_path).unwrap(), guide_hash_before);
        assert_eq!(hash_file(&source).unwrap(), source_hash_before);
        assert_eq!(
            hash_file(&record.join(MANIFEST_NAME)).unwrap(),
            manifest_hash_before
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reencode_fiel_no_dispara_primer_desvio() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("fiel");
        let guide = evidence_guide();
        for crf in [18u8, 28] {
            let received = dir.join(format!("fiel-{crf}.mp4"));
            make_reencode(&guide.clip, &received, crf);
            let report = compare_clips(&guide, &received, None).unwrap();
            eprintln!(
                "crf {crf}: max_before={:?} mean_before={:?} frames={}",
                report
                    .alignment
                    .max_aligned_distance_before_first_divergence,
                report
                    .alignment
                    .mean_aligned_distance_before_first_divergence,
                report.received.frames_counted
            );
            assert_eq!(report.received.frames_counted, 120);
            assert!(
                report.first_divergence.is_none(),
                "crf {crf} no debe disparar desvío: {:?}",
                report.first_divergence
            );
            assert_eq!(report.alignment.initial_drift_frames, 0);
            assert!(
                report
                    .alignment
                    .max_aligned_distance_before_first_divergence
                    .unwrap()
                    < DIVERGENCE_THRESHOLD
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn falta_un_fotograma_en_30_se_localiza_en_ambas_escalas() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("falta30");
        let guide = evidence_guide();
        let received = dir.join("sin-f30.mp4");
        make_missing_frame(&guide.clip, &received, 30);
        let report = compare_clips(&guide, &received, None).unwrap();
        let first = report
            .first_divergence
            .clone()
            .expect("debe localizar el primer desvío");
        eprintln!(
            "falta30: {first:?} drift_changes={:?}",
            report.alignment.drift_changes
        );
        assert_eq!(report.received.frames_counted, 119);
        assert_eq!(first.kind, "desfase_temporal");
        assert_eq!(first.guide_frame, 30);
        assert_eq!(first.received_frame, 30);
        assert!((first.guide_seconds - 1.25).abs() < 1e-9);
        assert!((first.received_seconds - 1.25).abs() < 1e-9);
        assert_eq!(first.best_match_guide_frame, Some(31));
        assert_eq!(report.alignment.initial_drift_frames, 0);
        assert!(
            report
                .alignment
                .drift_changes
                .iter()
                .any(|d| d.received_frame == 30 && d.delta == 1 && d.guide_frame_to == 31)
        );
        assert_eq!(report.alignment.final_drift_frames, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inicio_desplazado_mas_cinco_se_localiza_en_ambas_escalas() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("desplaza5");
        let guide = evidence_guide();
        let received = dir.join("desde-f5.mp4");
        make_shifted_start(&guide.clip, &received, 5);
        let report = compare_clips(&guide, &received, None).unwrap();
        let first = report
            .first_divergence
            .clone()
            .expect("debe localizar el desfase inicial");
        eprintln!("desplaza5: {first:?}");
        assert_eq!(report.received.frames_counted, 115);
        assert_eq!(first.kind, "inicio_desplazado");
        assert_eq!(first.received_frame, 0);
        assert_eq!(first.guide_frame, 5);
        assert!(first.received_seconds.abs() < 1e-9);
        assert!((first.guide_seconds - 5.0 / 24.0).abs() < 1e-9);
        assert_eq!(report.alignment.initial_drift_frames, 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sonda_que_desaparece_en_f72_se_detecta_con_anotacion_independiente() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("f72");
        let (guide_clip, received_clip, manifest_path) = build_probe_pair(&dir);
        let guide = GuideRef {
            clip: guide_clip.clone(),
            manifest: Some(manifest_path),
        };
        let annotation = probe_annotation();
        let report = compare_clips(&guide, &received_clip, Some(&annotation)).unwrap();
        let first = report
            .first_divergence
            .clone()
            .expect("la desaparición en F72 debe detectarse");
        eprintln!(
            "f72: {first:?} max_before={:?} mean_before={:?}",
            report
                .alignment
                .max_aligned_distance_before_first_divergence,
            report
                .alignment
                .mean_aligned_distance_before_first_divergence
        );
        assert_eq!(first.kind, "cambio_de_contenido");
        assert_eq!(first.guide_frame, 72);
        assert_eq!(first.received_frame, 72);
        assert!((first.guide_seconds - 3.0).abs() < 1e-9);
        assert!((first.received_seconds - 3.0).abs() < 1e-9);
        assert_eq!(report.status, "con_anotacion");
        let semantic = report
            .semantic
            .clone()
            .expect("con anotación hay contraste semántico");
        assert!(semantic.coincides_with_first_divergence);
        assert_eq!(semantic.annotation_frame, 72);
        assert_eq!(semantic.first_divergence_guide_frame, Some(72));
        let ann = report
            .annotation
            .clone()
            .expect("la anotación entra en el informe");
        assert!(ann.independent);
        assert_eq!(ann.signed_by, "observacion-manual-sintetica-sai034");
        assert_eq!(
            report.guide.shot_at_first_divergence.as_deref(),
            Some("puerto-01")
        );
        assert_eq!(report.guide.manifest_frames_declared, Some(80));
        assert_eq!(report.guide.frames_counted, 80);
        // Sin anotación, el mismo par se detecta igual en lo mecánico
        // pero queda pendiente: la certeza semántica no se hereda.
        let bare = compare_clips(&guide, &received_clip, None).unwrap();
        assert_eq!(bare.status, "pendiente_inspeccion");
        assert!(bare.semantic.is_none() && bare.annotation.is_none());
        assert_eq!(
            bare.first_divergence
                .as_ref()
                .expect("desvío mecánico")
                .guide_frame,
            72
        );
        // Ningún campo del informe copia un veredicto del ensayo.
        for candidate in [&report, &bare] {
            let json = serde_json::to_string(candidate).unwrap();
            assert!(
                !json.contains("\"passed\""),
                "sin campo passed heredado: {json}"
            );
            assert!(
                !json.contains("\"verdict\""),
                "sin campo verdict heredado: {json}"
            );
            assert!(!json.contains("aprobad"), "sin aprobado heredado: {json}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn video_sin_anotaciones_queda_pendiente_sin_veredicto_heredado() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("arbitrario");
        let guide = evidence_guide();
        let arbitrary = dir.join("arbitrario.mp4");
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=576x324:rate=24",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                arbitrary.to_str().unwrap(),
            ],
            "arbitrary clip",
        );
        let record = dir.join("registro-arbitrario");
        let provenance = DeclaredProvenance {
            origin: "material arbitrario de prueba".to_string(),
            declared_by: "supervision-sai034".to_string(),
        };
        import_received(&arbitrary, &record, &provenance, &guide).unwrap();
        let report = compare_record(&record, &guide, None).unwrap();
        eprintln!(
            "arbitrario: status={} first={:?}",
            report.status, report.first_divergence
        );
        assert_eq!(report.status, "pendiente_inspeccion");
        assert!(report.annotation.is_none() && report.semantic.is_none());
        assert!(
            report.first_divergence.is_some(),
            "lo mecánico sí se compara sin anotación"
        );
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains("\"passed\"")
                && !json.contains("\"verdict\"")
                && !json.contains("aprobad")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn visor_muestra_ambas_escalas_y_no_sobrescribe() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("visor");
        let guide = evidence_guide();
        let received = dir.join("sin-f30-visor.mp4");
        make_missing_frame(&guide.clip, &received, 30);
        let report = compare_clips(&guide, &received, None).unwrap();
        let previous = PreviousTakeRef {
            guide_identity: report.guide.identity.clone(),
            guide_blake3: report.guide.blake3.clone(),
            guide_file_name: report.guide.file_name.clone(),
            manifest_file_name: None,
            received_identity: report.received.identity.clone(),
        };
        let dest = dir.join("visor.html");
        let written = write_viewer(&dest, &guide.clip, &received, &report, &previous).unwrap();
        assert_eq!(written.samples, 3);
        let html = fs::read_to_string(&dest).unwrap();
        assert!(
            html.contains(&report.guide.blake3),
            "huella de la guía en el visor"
        );
        assert!(
            html.contains(&report.received.blake3),
            "huella de la recibida en el visor"
        );
        assert!(
            html.contains("\"guide_frame\":30") && html.contains("\"received_frame\":30"),
            "primer desvío en ambas escalas en los datos"
        );
        assert!(
            html.contains("\"offset\":0")
                && html.contains("\"offset\":-1")
                && html.contains("\"offset\":1")
        );
        assert!(
            html.contains(&report.guide.identity),
            "toma anterior enlazada por identidad"
        );
        for needle in [
            "desfase_temporal",
            "sujeto_ausente",
            "sujeto_duplicado",
            "camara_distinta",
            "Volver a la toma anterior",
            "sin_generacion",
            "id=\"prev\"",
            "id=\"next\"",
            "id=\"classify-btn\"",
            "id=\"reject-btn\"",
        ] {
            assert!(html.contains(needle), "el visor debe contener {needle}");
        }
        assert!(
            !html.contains("fetch(") && !html.contains("XMLHttpRequest"),
            "el visor autónomo no llama a ningún servicio"
        );
        let hash_before = hash_file(&dest).unwrap();
        let again = write_viewer(&dest, &guide.clip, &received, &report, &previous).unwrap_err();
        assert_eq!(again.code, DESTINATION_EXISTS);
        assert_eq!(hash_file(&dest).unwrap(), hash_before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn anotacion_invalida_y_decodificador_ausente_se_rechazan() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("invalida");
        let mut ann = probe_annotation();
        ann.kind = "automatica".to_string();
        let path = dir.join("anotacion-mala.json");
        fs::write(&path, serde_json::to_string(&ann).unwrap()).unwrap();
        let err = load_annotation(&path).unwrap_err();
        assert_eq!(err.code, INVALID_ANNOTATION);

        let mut out_of_range = probe_annotation();
        out_of_range.frame = 999;
        let guide = evidence_guide();
        let received = dir.join("fiel-anotacion.mp4");
        make_reencode(&guide.clip, &received, 18);
        let err = compare_clips(&guide, &received, Some(&out_of_range)).unwrap_err();
        assert_eq!(err.code, INVALID_ANNOTATION);

        let err = fingerprints_with_program(&guide.clip, Path::new("/nonexistent/ffmpeg-sai034"))
            .unwrap_err();
        assert_eq!(err.code, DECODER_UNAVAILABLE);
        assert_eq!(
            DeviationKind::parse("sujeto_ausente").unwrap(),
            DeviationKind::SujetoAusente
        );
        assert_eq!(
            DeviationKind::parse("magia").unwrap_err().code,
            INVALID_ARGUMENT
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
