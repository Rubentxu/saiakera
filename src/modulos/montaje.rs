//! Montaje local: sustituir un único plano y recuperar el montaje
//! original (SAI-035).
//!
//! El nombre sigue el vocabulario del proyecto: *montaje* es la
//! película ordenada por planos (así hablan el ensayo de
//! `modulos::ensayo` —«montaje de intervalos»— y la guía), no un
//! editor nuevo. Este módulo se declara desde `modulos.rs`, como
//! `ciego`, porque `main.rs` está reservado a la ola paralela de
//! presupuesto (SAI-032): no se crea un `lib.rs` provisional (sería
//! una segunda raíz de crate que luego habría que retirar al
//! integrar) y el cableado CLI queda como paso siguiente tras
//! integrar esa ola. Superficie API + pruebas ahora.
//!
//! Modelo: un manifiesto de montaje versionado referencia cada
//! segmento por identidad y huella Blake3 de su fuente aprobada —
//! una toma de `recibida` reutiliza su registro (identidad, huella y
//! copia registrada se verifican al medir); un plano de la guía o un
//! resultado local se miden igual, contando fotogramas decodificados
//! con el método de `recibida`, nunca con el `nb_frames` declarado.
//! Sustituir escribe una versión nueva del manifiesto que apunta un
//! segmento a otra fuente; revertir escribe otra versión que vuelve
//! a las fuentes del manifiesto anterior. Ningún destino se
//! sobrescribe jamás y ningún fichero fuente se abre en escritura en
//! ningún camino: las fuentes solo se leen (`ffmpeg -i`, copia de
//! lectura) y la reversión recupera las huellas previas porque los
//! originales nunca se tocaron.
//!
//! Compatibilidad y normalización (AC2): si la fuente sustituta trae
//! otra tasa, otra geometría o una duración distinta de los
//! fotogramas del hueco, sustituir sin decisión de normalización
//! declarada se rechaza nombrando cada incompatibilidad contra el
//! valor del montaje. Con decisión —remuestrear la tasa, escalar y
//! recortar a la geometría, ajustar la duración recortando o
//! rellenando con el último fotograma—, las tres banderas deben
//! cubrir cada incompatibilidad calculada y la decisión queda
//! registrada con sus números (fotogramas antes, tras el remuestreo
//! y tras el ajuste; desplazamiento resultante: cero por
//! construcción, verificado contando al exportar).
//!
//! Exportación honesta (AC3): por segmento se declara si su stream
//! se reutilizó (copia sin recodificar, solo cuando tasa, geometría,
//! duración y códec H.264 ya coinciden) o se recodificó (hay
//! normalización registrada o el códec no es copiable a MP4 H.264),
//! con el motivo. El audio, si lo hay, es el WAV lateral de
//! `sonido` (SAI-015): nunca se muxa dentro del MP4; se copia a un
//! hermano nuevo y se verifican los onsets de las marcas en sus
//! muestras exactas, así sustituir vídeo no desplaza el sonido.
//! Alcance limitado a cortes directos: sin fundidos ni transiciones.
//! Todo es local con FFmpeg/ffprobe externos: este módulo no
//! referencia red ni ningún proveedor.

use crate::film::FrameRate;
use crate::recibida;
use crate::sonido;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identificador del manifiesto de montaje.
pub const SCHEMA: &str = "saiakera.montaje.v1";
/// Identificador del informe de exportación.
pub const EXPORT_SCHEMA: &str = "saiakera.montaje-export.v1";
/// Versión inicial del manifiesto; cada sustitución o reversión
/// publica la siguiente (el esquema `SCHEMA` fija el formato).
pub const VERSION: u32 = 1;
/// El destino ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Los argumentos no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El manifiesto no se puede leer o no cumple el contrato.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// El plano pedido no existe en el montaje.
pub const SHOT_NOT_FOUND: &str = "shot_not_found";
/// Falta una decisión de normalización que cubra una incompatibilidad.
pub const NORMALIZATION_REQUIRED: &str = "normalization_required";
/// Una huella no coincide con la registrada: la pieza cambió.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// No se puede lanzar el decodificador externo.
pub const DECODER_UNAVAILABLE: &str = "decoder_unavailable";
/// No se puede medir el clip con la sonda externa.
pub const PROBE_UNAVAILABLE: &str = "probe_unavailable";
/// El codificador falló o el resultado no cuadra con el manifiesto.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// La pista lateral de sonido no cumple el formato o perdió sincronía.
pub const INVALID_SOUND: &str = "invalid_sound";
/// Fallo de entrada/salida al publicar manifiesto o exportación.
pub const IO_ERROR: &str = "io_error";

/// Error del montaje con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct MontajeError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl MontajeError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for MontajeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for MontajeError {}
impl Serialize for MontajeError {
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

fn io_err(message: impl Into<String>) -> MontajeError {
    MontajeError::new(IO_ERROR, message)
}
fn invalid(message: impl Into<String>) -> MontajeError {
    MontajeError::new(INVALID_ARGUMENT, message)
}
fn from_recibida(e: recibida::RecibidaError) -> MontajeError {
    MontajeError::new(e.code, e.message)
}

/// Huella Blake3 del contenido completo de un fichero, con su tamaño.
/// La fuente solo se lee; nunca se abre en escritura.
fn hash_file(path: &Path) -> Result<(String, u64), MontajeError> {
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

/// Solo el nombre del fichero, nunca una ruta de máquina, donde el
/// informe no necesita la ruta completa.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Clase de una fuente aprobada que puede ocupar un segmento.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Segmento procedente del paquete/guía (SAI-009/028): su
    /// identidad la declara quien monta (fuente e identificador de
    /// plano de la guía).
    Guia,
    /// Toma importada por `recibida` (SAI-034): identidad y huella
    /// son las del registro, verificadas sobre la copia registrada.
    Recibida,
    /// Resultado local aprobado suelto (un clip ya aceptado, sin
    /// registro): su identidad se deriva de su huella, con espacio
    /// de nombres propio para no confundirla con una guía.
    Local,
}
impl SourceKind {
    /// Nombre estable de la clase, para informes y motivos.
    pub fn nombre(self) -> &'static str {
        match self {
            SourceKind::Guia => "guia",
            SourceKind::Recibida => "recibida",
            SourceKind::Local => "local",
        }
    }
}

/// Identidad propia de una fuente local: su huella en un espacio de
/// nombres que la distingue de la identidad de una guía.
fn derived_identity(kind: SourceKind, content_hash: &str) -> String {
    let domain: &[u8] = match kind {
        SourceKind::Guia => b"saiakera:montaje-guia-ref:v1\0",
        SourceKind::Recibida => b"saiakera:montaje-recibida-ref:v1\0",
        SourceKind::Local => b"saiakera:montaje-local:v1\0",
    };
    let mut h = blake3::Hasher::new();
    h.update(domain);
    h.update(content_hash.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Referencia persistida a la fuente de un segmento: clase,
/// identidad, huella y ruta tal como la declaró quien montó.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    /// Clase de la fuente aprobada.
    pub kind: SourceKind,
    /// Identidad de la fuente (del registro si es `recibida`).
    pub identity: String,
    /// Huella Blake3 del contenido del fichero fuente.
    pub blake3: String,
    /// Ruta del fichero fuente tal como se declaró al medirlo.
    pub path: String,
    /// Solo el nombre del fichero fuente.
    pub file_name: String,
}

/// Medidas de la fuente guardadas en el manifiesto: contadas
/// decodificando y sondeadas, nunca declaradas por el contenedor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredSourceMeasure {
    /// Ancho en píxeles medido.
    pub width: u32,
    /// Alto en píxeles medido.
    pub height: u32,
    /// Numerador de los fps medidos.
    pub fps_num: u32,
    /// Denominador de los fps medidos.
    pub fps_den: u32,
    /// Fotogramas contados decodificando la fuente.
    pub frames_counted: u32,
    /// Códec de vídeo medido (`h264`, `mpeg4`, …).
    pub codec_name: String,
}

/// Una fuente aprobada candidata a sustituir un segmento. Para una
/// toma recibida se construye desde su registro, no a mano.
#[derive(Clone, Debug)]
pub struct ApprovedSource {
    /// Clase de la fuente.
    pub kind: SourceKind,
    /// Identidad declarada, si la fuente la trae (guía o recibida).
    pub identity: Option<String>,
    /// Ruta local del clip aprobado.
    pub path: PathBuf,
    /// Huella esperada si la fuente viene de un registro: al medir,
    /// el contenido debe seguir siendo el registrado.
    expected_blake3: Option<String>,
}
impl ApprovedSource {
    /// Un resultado local aprobado suelto; su identidad se deriva
    /// de su huella al medirlo.
    pub fn local_clip(path: impl Into<PathBuf>) -> Self {
        Self {
            kind: SourceKind::Local,
            identity: None,
            path: path.into(),
            expected_blake3: None,
        }
    }

    /// Un segmento de la guía/paquete, con la identidad que declara
    /// quien monta (por ejemplo, fuente e identificador de plano).
    pub fn guide_clip(
        path: impl Into<PathBuf>,
        identity: impl Into<String>,
    ) -> Result<Self, MontajeError> {
        let identity = identity.into();
        if identity.trim().is_empty() {
            return Err(invalid(
                "Un segmento de la guía exige la identidad declarada de su fuente",
            ));
        }
        Ok(Self {
            kind: SourceKind::Guia,
            identity: Some(identity),
            path: path.into(),
            expected_blake3: None,
        })
    }

    /// La toma recibida registrada en `record_dir`: identidad,
    /// huella y copia registrada salen de `recibida`, no de quien
    /// llama. El manifiesto del registro no se modifica.
    pub fn from_received_record(record_dir: &Path) -> Result<Self, MontajeError> {
        let manifest = recibida::load_record(record_dir).map_err(from_recibida)?;
        Ok(Self {
            kind: SourceKind::Recibida,
            identity: Some(manifest.identity),
            path: record_dir.join(recibida::CLIP_NAME),
            expected_blake3: Some(manifest.blake3),
        })
    }
}

/// Una fuente aprobada ya medida: referencia persistible y medidas
/// contadas decodificando (huellas de `recibida`) más sondeo.
#[derive(Clone, Debug, Serialize)]
pub struct MeasuredSource {
    /// Referencia a la fuente (clase, identidad, huella, ruta).
    pub source: SourceRef,
    /// Medidas contadas/sondeadas de la fuente.
    pub measured: StoredSourceMeasure,
    /// Tamaño en bytes del fichero fuente.
    pub bytes: u64,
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
    codec_name: String,
}

fn probe_clip(path: &Path) -> Result<Probed, MontajeError> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,avg_frame_rate,r_frame_rate",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            MontajeError::new(
                PROBE_UNAVAILABLE,
                format!("No se puede lanzar la sonda externa: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(MontajeError::new(
            PROBE_UNAVAILABLE,
            format!("La sonda no pudo medir {}", path.display()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        MontajeError::new(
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
            .to_string()
    };
    let rate = parse_rate(&text("avg_frame_rate"))
        .or_else(|| parse_rate(&text("r_frame_rate")))
        .ok_or_else(|| {
            MontajeError::new(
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
        codec_name: text("codec_name"),
    })
}

/// Mide una fuente aprobada sin tocarla: huella del contenido
/// (verificada contra el registro si viene de `recibida`), sonda de
/// geometría/tasa/códec y conteo de fotogramas decodificando con el
/// método de `recibida` (cada huella es un fotograma leído).
pub fn measure_approved_source(candidate: &ApprovedSource) -> Result<MeasuredSource, MontajeError> {
    if !candidate.path.is_file() {
        return Err(invalid(format!(
            "La fuente aprobada {} no es un fichero",
            candidate.path.display()
        )));
    }
    let (hash, bytes) = hash_file(&candidate.path)?;
    if let Some(expected) = &candidate.expected_blake3
        && expected != &hash
    {
        return Err(MontajeError::new(
            HASH_MISMATCH,
            format!(
                "La copia registrada {} ya no coincide con su huella del registro",
                candidate.path.display()
            ),
        ));
    }
    let identity = candidate
        .identity
        .clone()
        .unwrap_or_else(|| derived_identity(candidate.kind, &hash));
    let probed = probe_clip(&candidate.path)?;
    let frames = recibida::frame_fingerprints(&candidate.path).map_err(from_recibida)?;
    Ok(MeasuredSource {
        source: SourceRef {
            kind: candidate.kind,
            identity,
            blake3: hash,
            path: candidate.path.display().to_string(),
            file_name: file_name(&candidate.path),
        },
        measured: StoredSourceMeasure {
            width: probed.width,
            height: probed.height,
            fps_num: probed.fps_num,
            fps_den: probed.fps_den,
            frames_counted: frames.len() as u32,
            codec_name: probed.codec_name,
        },
        bytes,
    })
}

/// Decisión de normalización declarada por quien sustituye. Sin
/// decisión que cubra cada incompatibilidad, no hay sustitución:
/// convertir un flujo incompatible se señala, no se esconde.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizationDecision {
    /// Quién declara la decisión; nadie se auto-declara en silencio.
    pub declared_by: String,
    /// Por qué se normaliza en vez de usar la fuente tal cual.
    pub reason: String,
    /// Remuestrear la tasa de la fuente a la tasa del montaje.
    pub remuestrear_tasa: bool,
    /// Escalar y recortar (centrado) a la geometría del montaje.
    pub escalar_recortar_geometria: bool,
    /// Ajustar la duración al hueco: recortar sobrantes o rellenar
    /// clonando el último fotograma.
    pub ajustar_duracion: bool,
}
impl NormalizationDecision {
    fn validate(&self) -> Result<(), MontajeError> {
        if self.declared_by.trim().is_empty() {
            return Err(invalid("La decisión de normalización exige declared_by"));
        }
        if self.reason.trim().is_empty() {
            return Err(invalid("La decisión de normalización exige un motivo"));
        }
        Ok(())
    }
}

/// La normalización aplicada a un segmento, con sus números. Queda
/// en el manifiesto: la exportación la cita como motivo de
/// recodificado y revertir la vuelve a la versión anterior sin ella.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizationRecord {
    /// Quién declaró la decisión.
    pub declared_by: String,
    /// Motivo declarado.
    pub reason: String,
    /// Tasa de la fuente antes de normalizar (numerador).
    pub fps_before_num: u32,
    /// Denominador de la tasa anterior.
    pub fps_before_den: u32,
    /// Ancho de la fuente antes.
    pub width_before: u32,
    /// Alto de la fuente antes.
    pub height_before: u32,
    /// Fotogramas contados de la fuente antes de normalizar.
    pub frames_before: u32,
    /// Fotogramas que deja el remuestreo de tasa, si lo hubo
    /// (los mismos de antes si no lo hubo).
    pub frames_after_remuestreo: u32,
    /// Fotogramas del hueco tras el ajuste de duración.
    pub frames_after: u32,
    /// Desplazamiento resultante en fotogramas tras normalizar:
    /// cero por construcción (el hueco no se mueve), verificado al
    /// contar el segmento exportado.
    pub desplazamiento_resultante: i64,
    /// Si se remuestreó la tasa.
    pub remuestreo_tasa: bool,
    /// Si se escaló/recortó la geometría.
    pub geometria_normalizada: bool,
    /// Si se ajustó la duración (recorte o relleno).
    pub duracion_ajustada: bool,
}

/// Un segmento del montaje: plano, intervalo en el reloj del
/// montaje, fuente aprobada con su huella y, si la hubo, la
/// normalización aplicada al sustituirla.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    /// Identificador del plano (S01, S09…).
    pub shot: String,
    /// Primer fotograma del segmento en el reloj del montaje.
    pub start: u32,
    /// Último fotograma del segmento, exclusivo.
    pub end: u32,
    /// Fotogramas del segmento (`end - start`).
    pub frames: u32,
    /// Fuente aprobada que ocupa el segmento.
    pub source: SourceRef,
    /// Medidas contadas de la fuente al registrarla.
    pub measured: StoredSourceMeasure,
    /// Normalización registrada al sustituir, si hizo falta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationRecord>,
}

/// Una marca de la pista lateral: fotograma del montaje y su
/// muestra exacta de onset (política de `sonido`, SAI-015).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundMark {
    /// Fotograma del montaje de la marca.
    pub frame: u32,
    /// Muestra por canal del onset.
    pub sample: u64,
}

/// Referencia a la pista WAV lateral del montaje. Nunca se muxa
/// dentro del MP4 (el precedente de `sonido`): se copia como
/// hermano y sus onsets se verifican muestra a muestra.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundRef {
    /// Ruta de la pista tal como se declaró al registrarla.
    pub path: String,
    /// Solo el nombre del fichero de sonido.
    pub file_name: String,
    /// Huella Blake3 del contenido de la pista.
    pub blake3: String,
    /// Muestras por segundo.
    pub sample_rate: u32,
    /// Canales.
    pub channels: u16,
    /// Muestras por canal de la pista completa.
    pub samples_per_channel: u64,
    /// Fotogramas del montaje que cubre la pista.
    pub total_frames: u32,
    /// Marcas con su onset exacto, en orden de fotograma.
    pub marks: Vec<SoundMark>,
}

/// Enlace a la versión anterior del manifiesto: ruta, huella del
/// fichero y versión. Revertir vuelve a ese contenido sin tocarlo.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousManifest {
    /// Ruta del manifiesto anterior tal como se declaró.
    pub path: String,
    /// Huella Blake3 del fichero del manifiesto anterior.
    pub blake3: String,
    /// Versión del manifiesto anterior.
    pub version: u32,
}

/// Manifiesto versionado del montaje. Cada sustitución o reversión
/// escribe una versión nueva; ninguna se reescribe.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MontageManifest {
    /// Identificador del esquema del manifiesto.
    pub schema: String,
    /// Versión del formato (1).
    pub version: u32,
    /// Identificador declarado del montaje (p. ej. `paso-40s`).
    pub id: String,
    /// Revisión de contenido: huella del contenido canónico
    /// (tasa, geometría, segmentos con fuente y sonido). Cambia con
    /// cada sustitución; al cargar se recalcula y debe coincidir.
    pub revision: String,
    /// Numerador de la tasa del montaje.
    pub fps_num: u32,
    /// Denominador de la tasa del montaje.
    pub fps_den: u32,
    /// Ancho del montaje en píxeles.
    pub width: u32,
    /// Alto del montaje en píxeles.
    pub height: u32,
    /// Fotogramas totales del montaje.
    pub total_frames: u32,
    /// Segmentos en orden de salida, contiguos desde 0.
    pub segments: Vec<Segment>,
    /// Pista lateral de sonido, si el montaje la tiene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundRef>,
    /// Versión anterior inmediata, si esta viene de sustituir o
    /// revertir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<PreviousManifest>,
}

/// huella canónica del contenido del montaje (sin versión ni
/// enlace a la anterior: revertir a un contenido ya visto le da la
/// misma revisión que tuvo entonces).
fn content_revision(m: &MontageManifest) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:montaje-revision:v1\0");
    let mut push = |s: &str| {
        h.update(s.as_bytes());
        h.update(b"\0");
    };
    push(&m.id);
    push(&m.fps_num.to_string());
    push(&m.fps_den.to_string());
    push(&m.width.to_string());
    push(&m.height.to_string());
    push(&m.total_frames.to_string());
    for seg in &m.segments {
        push(&seg.shot);
        push(&seg.start.to_string());
        push(&seg.end.to_string());
        push(seg.source.identity.as_str());
        push(seg.source.blake3.as_str());
        push(&seg.measured.frames_counted.to_string());
        push(&seg.measured.codec_name);
        if let Some(n) = &seg.normalization {
            push(&n.declared_by);
            push(&n.reason);
            push(&n.frames_before.to_string());
            push(&n.frames_after.to_string());
        }
    }
    if let Some(sound) = &m.sound {
        push(sound.blake3.as_str());
        for mark in &sound.marks {
            push(&mark.frame.to_string());
            push(&mark.sample.to_string());
        }
    }
    h.finalize().to_hex().to_string()
}

fn valid_montage_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

impl MontageManifest {
    /// Recalcula la revisión de contenido y la guarda; la llaman
    /// quien construye y quien sustituye/revierte antes de escribir.
    fn refresh_revision(&mut self) {
        self.revision = content_revision(self);
    }

    /// Valida el contrato: esquema, tasa y geometría utilizables,
    /// segmentos contiguos desde 0 con intervalos coherentes,
    /// planos únicos, sonido con marcas dentro del montaje y
    /// revisión de contenido íntegra.
    pub fn validate(&self) -> Result<(), MontajeError> {
        let bad = |msg: &str| MontajeError::new(INVALID_MANIFEST, msg.to_string());
        if self.schema != SCHEMA {
            return Err(bad(&format!(
                "El manifiesto declara el esquema {:?}, no {SCHEMA:?}",
                self.schema
            )));
        }
        if self.version == 0 {
            return Err(bad("La versión del manifiesto de montaje empieza en 1"));
        }
        if !valid_montage_id(&self.id) {
            return Err(bad("Identificador de montaje incorrecto"));
        }
        if self.fps_num == 0 || self.fps_den == 0 || self.width == 0 || self.height == 0 {
            return Err(bad("La tasa o la geometría del montaje no son utilizables"));
        }
        if self.segments.is_empty() {
            return Err(bad("El montaje no declara ningún segmento"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = 0u32;
        for seg in &self.segments {
            if seg.shot.trim().is_empty() || !seen.insert(seg.shot.clone()) {
                return Err(bad(&format!(
                    "Plano repetido o sin identificador: {:?}",
                    seg.shot
                )));
            }
            if seg.start != cursor || seg.end <= seg.start || seg.frames != seg.end - seg.start {
                return Err(bad(&format!(
                    "El segmento {} no es contiguo: [{}, {}) con {} fotogramas; se esperaba empezar en {}",
                    seg.shot, seg.start, seg.end, seg.frames, cursor
                )));
            }
            if seg.source.identity.trim().is_empty() || seg.source.blake3.is_empty() {
                return Err(bad(&format!(
                    "La fuente del segmento {} carece de identidad o huella",
                    seg.shot
                )));
            }
            cursor = seg.end;
        }
        if cursor != self.total_frames {
            return Err(bad(&format!(
                "Los segmentos suman {cursor} fotogramas y el manifiesto declara {}",
                self.total_frames
            )));
        }
        if let Some(sound) = &self.sound {
            if sound.total_frames != self.total_frames {
                return Err(bad("La pista de sonido no cubre el total del montaje"));
            }
            for mark in &sound.marks {
                if mark.frame >= self.total_frames {
                    return Err(bad("Una marca de sonido cae fuera del montaje"));
                }
            }
        }
        if content_revision(self) != self.revision {
            return Err(bad(
                "La revisión de contenido no coincide: el manifiesto cambió tras sellarse",
            ));
        }
        Ok(())
    }

    /// El segmento de un plano, si existe.
    pub fn segment(&self, shot: &str) -> Option<&Segment> {
        self.segments.iter().find(|s| s.shot == shot)
    }
}

/// Lee la cabecera de un WAV PCM como el que escribe `sonido`:
/// tasa, canales, bits y tamaño del bloque `data`. Sin ejecutar
/// nada: solo lectura del fichero declarado.
struct WavInfo {
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    data_offset: usize,
    data_bytes: usize,
}

fn read_wav_info(path: &Path) -> Result<WavInfo, MontajeError> {
    let bad = |m: &str| MontajeError::new(INVALID_SOUND, m.to_string());
    let bytes = fs::read(path).map_err(|e| {
        MontajeError::new(
            INVALID_SOUND,
            format!("No se puede leer la pista {}: {e}", path.display()),
        )
    })?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("La pista no es un WAV RIFF legible"));
    }
    let u16le = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32le =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let info = WavInfo {
        sample_rate: u32le(24),
        channels: u16le(22),
        bits_per_sample: u16le(34),
        data_offset: 0,
        data_bytes: 0,
    };
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32le(at + 4) as usize;
        if id == b"data" {
            return Ok(WavInfo {
                sample_rate: info.sample_rate,
                channels: info.channels,
                bits_per_sample: info.bits_per_sample,
                data_offset: at + 8,
                data_bytes: size.min(bytes.len() - (at + 8)),
            });
        }
        at += 8 + size + (size % 2);
    }
    Err(bad("La pista no declara un bloque data"))
}

/// Registra la pista lateral de un montaje: huella, cabecera leída
/// y onsets exactos de las marcas con la política de `sonido`
/// (`round_half_even` a 48 kHz). La pista solo se lee.
pub fn sound_ref(
    path: &Path,
    fps_num: u32,
    fps_den: u32,
    total_frames: u32,
    marks: &[u32],
) -> Result<SoundRef, MontajeError> {
    if !path.is_file() {
        return Err(MontajeError::new(
            INVALID_SOUND,
            format!("La pista {} no es un fichero", path.display()),
        ));
    }
    let info = read_wav_info(path)?;
    if info.sample_rate != sonido::SAMPLE_RATE
        || info.channels != sonido::CHANNELS
        || info.bits_per_sample != sonido::BITS_PER_SAMPLE
    {
        return Err(MontajeError::new(
            INVALID_SOUND,
            format!(
                "La pista es {} Hz/{} canales/{} bits; el montaje usa el formato de sonido ({} Hz, {} canales, {} bits)",
                info.sample_rate,
                info.channels,
                info.bits_per_sample,
                sonido::SAMPLE_RATE,
                sonido::CHANNELS,
                sonido::BITS_PER_SAMPLE
            ),
        ));
    }
    let resolved = sonido::resolve_marks(marks, total_frames)
        .map_err(|e| MontajeError::new(e.code, e.message))?;
    let rate = FrameRate {
        numerator: fps_num.max(1),
        denominator: fps_den.max(1),
    };
    let (blake3, _) = hash_file(path)?;
    Ok(SoundRef {
        path: path.display().to_string(),
        file_name: file_name(path),
        blake3,
        sample_rate: info.sample_rate,
        channels: info.channels,
        samples_per_channel: (info.data_bytes / 2 / usize::from(info.channels.max(1))) as u64,
        total_frames,
        marks: resolved
            .iter()
            .map(|&frame| SoundMark {
                frame,
                sample: sonido::sample_at_frame(rate, u64::from(frame)),
            })
            .collect(),
    })
}

/// Construye el manifiesto inicial: los intervalos salen de los
/// fotogramas contados de cada fuente medida, en el orden dado, y
/// cada fuente debe compartir ya la tasa y la geometría del
/// montaje (la normalización solo entra al sustituir, con decisión
/// registrada; ver `substitute`).
pub fn build_manifest(
    id: impl Into<String>,
    fps_num: u32,
    fps_den: u32,
    width: u32,
    height: u32,
    specs: Vec<(String, MeasuredSource)>,
    sound: Option<SoundRef>,
) -> Result<MontageManifest, MontajeError> {
    let id = id.into();
    if !valid_montage_id(&id) {
        return Err(invalid("Identificador de montaje incorrecto"));
    }
    if fps_num == 0 || fps_den == 0 || width == 0 || height == 0 {
        return Err(invalid(
            "La tasa o la geometría del montaje no son utilizables",
        ));
    }
    if specs.is_empty() {
        return Err(invalid("El montaje inicial exige al menos un segmento"));
    }
    let mut segments = Vec::with_capacity(specs.len());
    let mut cursor = 0u32;
    for (shot, measured) in specs {
        if measured.measured.fps_num != fps_num || measured.measured.fps_den != fps_den {
            return Err(invalid(format!(
                "La fuente de {shot} mide {}/{} fps y el montaje es {fps_num}/{fps_den} fps: para montar una fuente incompatible hace falta sustituir con decisión de normalización",
                measured.measured.fps_num, measured.measured.fps_den
            )));
        }
        if measured.measured.width != width || measured.measured.height != height {
            return Err(invalid(format!(
                "La fuente de {shot} mide {}x{} y el montaje es {width}x{height}",
                measured.measured.width, measured.measured.height
            )));
        }
        if measured.measured.frames_counted == 0 {
            return Err(invalid(format!(
                "La fuente de {shot} no tiene fotogramas contados"
            )));
        }
        let frames = measured.measured.frames_counted;
        segments.push(Segment {
            shot,
            start: cursor,
            end: cursor + frames,
            frames,
            source: measured.source,
            measured: measured.measured,
            normalization: None,
        });
        cursor += frames;
    }
    let mut manifest = MontageManifest {
        schema: SCHEMA.to_string(),
        version: VERSION,
        id,
        revision: String::new(),
        fps_num,
        fps_den,
        width,
        height,
        total_frames: cursor,
        segments,
        sound,
        previous_manifest: None,
    };
    manifest.refresh_revision();
    manifest.validate()?;
    Ok(manifest)
}

/// Publica un manifiesto sin sobrescribir nunca un destino
/// existente. Devuelve la huella Blake3 del fichero publicado.
pub fn write_manifest(manifest: &MontageManifest, path: &Path) -> Result<String, MontajeError> {
    manifest.validate()?;
    let text = serde_json::to_string_pretty(manifest).expect("manifiesto serializable");
    let mut out = fs::File::create_new(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            MontajeError::new(
                DESTINATION_EXISTS,
                format!("El manifiesto {} ya existe y no se toca", path.display()),
            )
        } else {
            io_err(format!("Creando {}: {e}", path.display()))
        }
    })?;
    out.write_all(text.as_bytes())
        .and_then(|_| out.write_all(b"\n"))
        .map_err(|e| io_err(format!("Escribiendo {}: {e}", path.display())))?;
    drop(out);
    Ok(hash_file(path)?.0)
}

/// Lee y valida un manifiesto publicado, incluida su revisión de
/// contenido.
pub fn load_manifest(path: &Path) -> Result<MontageManifest, MontajeError> {
    let raw = fs::read(path).map_err(|e| {
        MontajeError::new(
            INVALID_MANIFEST,
            format!("No se puede leer el manifiesto {}: {e}", path.display()),
        )
    })?;
    let manifest: MontageManifest = serde_json::from_slice(&raw).map_err(|e| {
        MontajeError::new(
            INVALID_MANIFEST,
            format!(
                "El manifiesto {} no cumple el contrato: {e}",
                path.display()
            ),
        )
    })?;
    manifest.validate()?;
    Ok(manifest)
}

/// Una incompatibilidad concreta de una fuente candidata contra el
/// montaje, nombrada con ambos valores.
#[derive(Clone, Debug, Serialize)]
pub struct Incompatibility {
    /// Clase: `fps`, `geometria` o `duracion`.
    pub kind: &'static str,
    /// Detalle legible: qué es incompatible y contra qué choca.
    pub detail: String,
}

/// Compara una fuente medida contra el hueco de un segmento:
/// tasa (racional), geometría y duración en fotogramas. El códec
/// no es incompatibilidad de sustitución (no mueve cortes): a lo
/// sumo decide reutilizar/recodificar al exportar.
fn incompatibilities(
    manifest: &MontageManifest,
    seg: &Segment,
    measured: &StoredSourceMeasure,
) -> Vec<Incompatibility> {
    let mut out = Vec::new();
    let fps_differs = i128::from(measured.fps_num) * i128::from(manifest.fps_den)
        != i128::from(manifest.fps_num) * i128::from(measured.fps_den.max(1));
    if fps_differs {
        out.push(Incompatibility {
            kind: "fps",
            detail: format!(
                "tasa: la fuente mide {}/{} fps y el montaje es {}/{} fps",
                measured.fps_num, measured.fps_den, manifest.fps_num, manifest.fps_den
            ),
        });
    }
    if measured.width != manifest.width || measured.height != manifest.height {
        out.push(Incompatibility {
            kind: "geometria",
            detail: format!(
                "geometría: la fuente mide {}x{} y el montaje es {}x{}",
                measured.width, measured.height, manifest.width, manifest.height
            ),
        });
    }
    if measured.frames_counted != seg.frames {
        out.push(Incompatibility {
            kind: "duracion",
            detail: format!(
                "duración: la fuente tiene {} fotogramas y el hueco de {} tiene {}",
                measured.frames_counted, seg.shot, seg.frames
            ),
        });
    }
    out
}

/// Fotogramas que quedaría tras remuestrear la tasa (redondeo al
/// entero más próximo, aritmética entera exacta).
fn frames_after_resample(
    frames: u32,
    src_num: u32,
    src_den: u32,
    dst_num: u32,
    dst_den: u32,
) -> u32 {
    let num = i128::from(frames) * i128::from(dst_num) * i128::from(src_den.max(1));
    let den = i128::from(dst_den.max(1)) * i128::from(src_num.max(1));
    let rounded = (2 * num + den) / (2 * den);
    u32::try_from(rounded.max(0)).unwrap_or(u32::MAX)
}

/// Banderas de decisión que exigen las incompatibilidades:
/// remuestreo si la tasa difiere; ajuste de duración si, tras el
/// remuestreo, el conteo no es el del hueco (una fuente a 30 fps
/// con 90 fotogramas pasa a 72 exactos solo con remuestreo).
fn required_flags(
    manifest: &MontageManifest,
    seg: &Segment,
    measured: &StoredSourceMeasure,
) -> (bool, bool, bool, u32) {
    let fps_needed = incompatibilities(manifest, seg, measured)
        .iter()
        .any(|i| i.kind == "fps");
    let geo_needed = measured.width != manifest.width || measured.height != manifest.height;
    let after = if fps_needed {
        frames_after_resample(
            measured.frames_counted,
            measured.fps_num,
            measured.fps_den,
            manifest.fps_num,
            manifest.fps_den,
        )
    } else {
        measured.frames_counted
    };
    (fps_needed, geo_needed, after != seg.frames, after)
}

/// Informe de una sustitución: versión anterior y nueva, fuentes
/// saliente y entrante, incompatibilidades encontradas y decisión
/// aplicada si la hubo.
#[derive(Clone, Debug, Serialize)]
pub struct SubstituteReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Plano sustituido.
    pub shot: String,
    /// Versión del manifiesto anterior.
    pub previous_version: u32,
    /// Versión del manifiesto nuevo.
    pub new_version: u32,
    /// Ruta del manifiesto anterior.
    pub previous_manifest: String,
    /// Huella del fichero del manifiesto anterior.
    pub previous_manifest_blake3: String,
    /// Ruta del manifiesto nuevo publicado.
    pub new_manifest: String,
    /// Huella del fichero del manifiesto nuevo.
    pub new_manifest_blake3: String,
    /// Fuente que salió del hueco.
    pub previous_source: SourceRef,
    /// Fuente que entró en el hueco.
    pub new_source: SourceRef,
    /// Incompatibilidades declaradas de la entrante, si las tuvo.
    pub incompatibilities: Vec<Incompatibility>,
    /// Normalización registrada, si hizo falta.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationRecord>,
}

/// Sustituye el plano `shot` por una fuente aprobada y publica una
/// versión nueva del manifiesto (la anterior queda intacta y
/// enlazada). Sin incompatibilidades, la fuente entra tal cual. Con
/// incompatibilidades, exige una decisión de normalización que las
/// cubra todas: sin ella —o incompleta— se rechaza nombrando cada
/// choque y la bandera que falta. Las fuentes nunca se escriben.
pub fn substitute(
    manifest_path: &Path,
    shot: &str,
    candidate: &ApprovedSource,
    decision: Option<&NormalizationDecision>,
    new_manifest_path: &Path,
) -> Result<SubstituteReport, MontajeError> {
    let current = load_manifest(manifest_path)?;
    let Some(seg) = current.segment(shot) else {
        return Err(MontajeError::new(
            SHOT_NOT_FOUND,
            format!("El montaje {} no tiene el plano {shot}", current.id),
        ));
    };
    let seg = seg.clone();
    let measured_full = measure_approved_source(candidate)?;
    let measured = &measured_full.measured;
    let found = incompatibilities(&current, &seg, measured);
    let (need_fps, need_geo, need_dur, after_resample) = required_flags(&current, &seg, measured);
    let mut normalization = None;
    if !found.is_empty() {
        let Some(decision) = decision else {
            let list = found
                .iter()
                .map(|i| i.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(MontajeError::new(
                NORMALIZATION_REQUIRED,
                format!(
                    "La fuente para {shot} es incompatible y no hay decisión de normalización: {list}. Declare remuestrear_tasa, escalar_recortar_geometria y/o ajustar_duracion con sus números antes de montarla"
                ),
            ));
        };
        decision.validate()?;
        let mut missing: Vec<&str> = Vec::new();
        if need_fps && !decision.remuestrear_tasa {
            missing.push("remuestrear_tasa a la tasa del montaje");
        }
        if need_geo && !decision.escalar_recortar_geometria {
            missing.push("escalar_recortar_geometria a la geometría del montaje");
        }
        if need_dur && !decision.ajustar_duracion {
            missing.push("ajustar_duracion al hueco del plano");
        }
        if !missing.is_empty() {
            return Err(MontajeError::new(
                NORMALIZATION_REQUIRED,
                format!(
                    "La decisión declarada por {} no cubre: {} (incompatibilidades: {})",
                    decision.declared_by,
                    missing.join(", "),
                    found
                        .iter()
                        .map(|i| i.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            ));
        }
        normalization = Some(NormalizationRecord {
            declared_by: decision.declared_by.clone(),
            reason: decision.reason.clone(),
            fps_before_num: measured.fps_num,
            fps_before_den: measured.fps_den,
            width_before: measured.width,
            height_before: measured.height,
            frames_before: measured.frames_counted,
            frames_after_remuestreo: after_resample,
            frames_after: seg.frames,
            desplazamiento_resultante: 0,
            remuestreo_tasa: need_fps,
            geometria_normalizada: need_geo,
            duracion_ajustada: need_dur,
        });
    }
    let previous_blake3 = hash_file(manifest_path)?.0;
    let mut next = current.clone();
    next.version += 1;
    for slot in &mut next.segments {
        if slot.shot == shot {
            slot.source = measured_full.source.clone();
            slot.measured = measured_full.measured.clone();
            slot.normalization = normalization.clone();
        }
    }
    next.previous_manifest = Some(PreviousManifest {
        path: manifest_path.display().to_string(),
        blake3: previous_blake3.clone(),
        version: current.version,
    });
    next.refresh_revision();
    let new_blake3 = write_manifest(&next, new_manifest_path)?;
    Ok(SubstituteReport {
        schema: SCHEMA,
        shot: shot.to_string(),
        previous_version: current.version,
        new_version: next.version,
        previous_manifest: manifest_path.display().to_string(),
        previous_manifest_blake3: previous_blake3,
        new_manifest: new_manifest_path.display().to_string(),
        new_manifest_blake3: new_blake3,
        previous_source: seg.source,
        new_source: measured_full.source,
        incompatibilities: found,
        normalization,
    })
}

/// Informe de una reversión: la versión restaurada recupera las
/// fuentes (identidad y huella) del manifiesto anterior.
#[derive(Clone, Debug, Serialize)]
pub struct RevertReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Versión que se abandona.
    pub from_version: u32,
    /// Versión nueva publicada con el contenido anterior.
    pub new_version: u32,
    /// Ruta del manifiesto revertido (sin modificar).
    pub restored_from: String,
    /// Huella del manifiesto del que se restaura.
    pub restored_from_blake3: String,
    /// Ruta del manifiesto nuevo publicado.
    pub new_manifest: String,
    /// Huella del fichero del manifiesto nuevo.
    pub new_manifest_blake3: String,
    /// Revisión de contenido restaurada: la que tuvo esa versión.
    pub restored_revision: String,
}

/// Revierte la última sustitución (o reversión): publica una
/// versión nueva cuyo contenido —segmentos, fuentes y sonido— es
/// el del manifiesto anterior enlazado, verificando su huella. Ni
/// el manifiesto anterior ni ninguna fuente se modifican: al
/// re-exportar desde la versión revertida vuelven las huellas
/// previas de las fuentes porque los originales nunca se tocaron.
pub fn revert(
    manifest_path: &Path,
    new_manifest_path: &Path,
) -> Result<RevertReport, MontajeError> {
    let current = load_manifest(manifest_path)?;
    let Some(prev) = &current.previous_manifest else {
        return Err(invalid(
            "Este manifiesto no enlaza una versión anterior: nada que revertir",
        ));
    };
    let prev_path = PathBuf::from(&prev.path);
    let (prev_hash, _) = hash_file(&prev_path)?;
    if prev_hash != prev.blake3 {
        return Err(MontajeError::new(
            HASH_MISMATCH,
            format!(
                "El manifiesto anterior {} cambió desde que se enlazó; no se revierte sobre una huella distinta",
                prev.path
            ),
        ));
    }
    let previous = load_manifest(&prev_path)?;
    if previous.version != prev.version {
        return Err(MontajeError::new(
            HASH_MISMATCH,
            "El manifiesto anterior declara otra versión que la enlazada",
        ));
    }
    let current_hash = hash_file(manifest_path)?.0;
    let mut next = previous.clone();
    let restored_revision = next.revision.clone();
    next.version = current.version + 1;
    next.previous_manifest = Some(PreviousManifest {
        path: manifest_path.display().to_string(),
        blake3: current_hash,
        version: current.version,
    });
    next.refresh_revision();
    let new_blake3 = write_manifest(&next, new_manifest_path)?;
    Ok(RevertReport {
        schema: SCHEMA,
        from_version: current.version,
        new_version: next.version,
        restored_from: prev.path.clone(),
        restored_from_blake3: prev_hash,
        new_manifest: new_manifest_path.display().to_string(),
        new_manifest_blake3: new_blake3,
        restored_revision,
    })
}

/// Una unión revisada del plano cambiado: fotogramas adyacentes a
/// ambos lados del corte, comparados con el método de `recibida`
/// (huella gris 48x27 y distancia MAE), con su umbral declarado.
#[derive(Clone, Debug, Serialize)]
pub struct JunctionReport {
    /// Plano anterior al corte.
    pub from_shot: String,
    /// Plano posterior al corte.
    pub to_shot: String,
    /// Último fotograma del plano anterior en la exportación.
    pub before_frame: u32,
    /// Primer fotograma del plano posterior en la exportación.
    pub after_frame: u32,
    /// Distancia MAE entre ambas huellas (0..255).
    pub mae_adjacent: f64,
    /// Umbral declarado de `recibida` contra el que se lee la MAE.
    pub divergence_threshold: f64,
    /// Si ambos fotogramas son idénticos (MAE 0): el corte no
    /// introduce fotograma nuevo o hay una duplicación congelada.
    pub identical_both_sides: bool,
    /// Estado de la revisión: siempre `revisada` al estar en el informe.
    pub state: &'static str,
    /// Lectura mecánica del valor, con el umbral a la vista.
    pub note: String,
}

/// Revisa explícitamente las uniones del plano `shot` en un MP4 ya
/// exportado: la de entrada (plano anterior → este) y la de salida
/// (este → plano siguiente). Un plano en un extremo tiene una sola
/// unión. Los fotogramas se comparan con el método de `recibida`
/// (huellas 48x27 y `fingerprint_distance`), sin comparador nuevo;
/// el corte entre planos distintos muestra por definición un salto
/// de contenido, y lo que se afina es si hay fotograma nuevo a
/// ambos lados y cuánto distan del umbral declarado.
pub fn review_junctions(
    exported: &Path,
    manifest: &MontageManifest,
    shot: &str,
) -> Result<Vec<JunctionReport>, MontajeError> {
    let fingerprints = recibida::frame_fingerprints(exported).map_err(from_recibida)?;
    if fingerprints.len() as u32 != manifest.total_frames {
        return Err(invalid(format!(
            "La exportación {} tiene {} fotogramas y el manifiesto declara {}; no se revisan uniones sobre otro conteo",
            exported.display(),
            fingerprints.len(),
            manifest.total_frames
        )));
    }
    let Some(idx) = manifest.segments.iter().position(|s| s.shot == shot) else {
        return Err(MontajeError::new(
            SHOT_NOT_FOUND,
            format!("El montaje {} no tiene el plano {shot}", manifest.id),
        ));
    };
    let mut out = Vec::new();
    let mut review = |from: &Segment, to: &Segment| {
        let before = to.start - 1;
        let mae = recibida::fingerprint_distance(
            &fingerprints[before as usize],
            &fingerprints[to.start as usize],
        );
        let identical = mae == 0.0;
        let note = if identical {
            format!(
                "Fotogramas adyacentes idénticos (MAE {mae:.4}): el corte no introduce fotograma nuevo en {}→{}; revísese una posible duplicación",
                from.shot, to.shot
            )
        } else if mae >= recibida::DIVERGENCE_THRESHOLD {
            format!(
                "Salto de contenido en el corte {}→{} (MAE {mae:.4} ≥ umbral {}): fotograma nuevo a ambos lados, como corresponde a un corte directo",
                from.shot,
                to.shot,
                recibida::DIVERGENCE_THRESHOLD
            )
        } else {
            format!(
                "Continuidad bajo el umbral en {}→{} (MAE {mae:.4} < {}): los fotogramas adyacentes se parecen casi como un avance dentro del plano",
                from.shot,
                to.shot,
                recibida::DIVERGENCE_THRESHOLD
            )
        };
        out.push(JunctionReport {
            from_shot: from.shot.clone(),
            to_shot: to.shot.clone(),
            before_frame: before,
            after_frame: to.start,
            mae_adjacent: mae,
            divergence_threshold: recibida::DIVERGENCE_THRESHOLD,
            identical_both_sides: identical,
            state: "revisada",
            note,
        });
    };
    if idx > 0 {
        review(&manifest.segments[idx - 1], &manifest.segments[idx]);
    }
    if idx + 1 < manifest.segments.len() {
        review(&manifest.segments[idx], &manifest.segments[idx + 1]);
    }
    Ok(out)
}

/// Disposición de exportación de un segmento, con su motivo.
#[derive(Clone, Debug, Serialize)]
pub struct SegmentExport {
    /// Plano del segmento.
    pub shot: String,
    /// Primer fotograma en el reloj del montaje.
    pub start: u32,
    /// Fin exclusivo.
    pub end: u32,
    /// Fotogramas del hueco.
    pub frames: u32,
    /// Identidad de la fuente montada.
    pub source_identity: String,
    /// Huella de la fuente montada.
    pub source_blake3: String,
    /// `reutilizado` (copia de stream) o `recodificado`.
    pub disposition: &'static str,
    /// Por qué: compatibilidad o normalización aplicada.
    pub motive: String,
    /// Normalización registrada, si la hubo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationRecord>,
}

/// Sonido lateral exportado y verificado.
#[derive(Clone, Debug, Serialize)]
pub struct SoundExport {
    /// Pista de origen tal como la declara el manifiesto.
    pub source: String,
    /// Hermano publicado junto a la exportación.
    pub copied_to: String,
    /// Huella de la pista (la de origen y la copia coinciden).
    pub blake3: String,
    /// Muestras por canal de la pista.
    pub samples_per_channel: u64,
    /// Marcas cuyo onset exacto se verificó en la copia.
    pub marks_verified: usize,
    /// Marcas totales del manifiesto.
    pub marks_total: usize,
    /// Si todos los onsets cayeron en su muestra declarada.
    pub synchronized: bool,
}

/// Informe de exportación: destino, conteo real, disposición por
/// segmento, uniones del plano cambiado si el manifiesto enlaza
/// una versión anterior, y sonido verificado si lo hay.
#[derive(Clone, Debug, Serialize)]
pub struct ExportReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Ruta del manifiesto exportado, tal como se declaró.
    pub manifest: String,
    /// Huella del fichero del manifiesto.
    pub manifest_blake3: String,
    /// Destino MP4 publicado.
    pub destination: String,
    /// Huella del MP4 publicado.
    pub destination_blake3: String,
    /// Fotogramas contados decodificando la exportación.
    pub frames_counted: u32,
    /// Fotogramas declarados por el manifiesto.
    pub total_frames: u32,
    /// Disposición por segmento, en orden.
    pub segments: Vec<SegmentExport>,
    /// Uniones revisadas del plano cambiado, si lo hubo.
    pub junctions: Vec<JunctionReport>,
    /// Sonido lateral copiado y verificado, si el montaje lo tiene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundExport>,
    /// Informe lateral `<destino>.montaje-export.json` publicado.
    pub report_file: String,
}

/// Resuelve una ruta declarada en el manifiesto: tal cual si es
/// absoluta; si es relativa, primero junto al manifiesto y luego
/// tal cual (respecto al directorio de trabajo).
fn resolve_declared(manifest_path: &Path, declared: &str) -> PathBuf {
    let path = PathBuf::from(declared);
    if path.is_absolute() {
        return path;
    }
    if let Some(dir) = manifest_path.parent()
        && dir.join(&path).exists()
    {
        return dir.join(path);
    }
    path
}

/// Ejecuta FFmpeg (args sin el programa) y convierte un cierre con
/// error en el código del módulo, con la cola del stderr a la vista.
fn run_ffmpeg(args: &[std::ffi::OsString], context: &str) -> Result<(), MontajeError> {
    let out = Command::new("ffmpeg")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            MontajeError::new(
                DECODER_UNAVAILABLE,
                format!("No se puede lanzar el codificador externo: {e}"),
            )
        })?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = err.lines().rev().take(3).collect();
    Err(MontajeError::new(
        ENCODER_FAILED,
        format!(
            "{context}: {}",
            tail.iter().rev().cloned().collect::<Vec<_>>().join(" | ")
        ),
    ))
}

/// Hermano de sonido de una exportación: `montaje.mp4` →
/// `montaje.sound.wav` (mismo precedente que la guía, SAI-015).
fn sound_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.sound.wav")),
        None => dest.with_extension("sound.wav"),
    }
}

/// Informe lateral de una exportación: `<destino>.montaje-export.json`.
fn report_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.montaje-export.json")),
        None => dest.with_extension("montaje-export.json"),
    }
}

/// Copia la pista lateral a su hermano nuevo (lectura del origen,
/// `create_new` en el destino) y verifica en la COPIA que cada
/// marca empieza exactamente en su muestra: valor no nulo en el
/// onset y nulo justo antes. La pista de origen no se toca.
fn copy_and_verify_sound(
    manifest: &MontageManifest,
    manifest_path: &Path,
    dest: &Path,
) -> Result<Option<SoundExport>, MontajeError> {
    let Some(sound) = &manifest.sound else {
        return Ok(None);
    };
    let source = resolve_declared(manifest_path, &sound.path);
    let copied_to = sound_path_for(dest);
    let cleanup = |e: MontajeError| {
        let _ = fs::remove_file(&copied_to);
        e
    };
    let bytes = fs::read(&source).map_err(|e| {
        cleanup(MontajeError::new(
            INVALID_SOUND,
            format!("No se puede leer la pista {}: {e}", source.display()),
        ))
    })?;
    if blake3::hash(&bytes).to_hex().to_string() != sound.blake3 {
        return Err(cleanup(MontajeError::new(
            HASH_MISMATCH,
            "La pista lateral ya no coincide con su huella del manifiesto",
        )));
    }
    {
        let mut out = fs::File::create_new(&copied_to).map_err(|e| {
            cleanup(if e.kind() == std::io::ErrorKind::AlreadyExists {
                MontajeError::new(
                    DESTINATION_EXISTS,
                    format!("El destino {} ya existe y no se toca", copied_to.display()),
                )
            } else {
                io_err(format!("Creando {}: {e}", copied_to.display()))
            })
        })?;
        out.write_all(&bytes)
            .map_err(|e| cleanup(io_err(format!("Escribiendo {}: {e}", copied_to.display()))))?;
    }
    let info = read_wav_info(&copied_to).map_err(cleanup)?;
    let copied = fs::read(&copied_to).map_err(|e| {
        cleanup(io_err(format!(
            "Releyendo la copia {} para verificarla: {e}",
            copied_to.display()
        )))
    })?;
    let frame_bytes = usize::from(sound.channels.max(1)) * 2;
    let sample_at = |sample: u64| -> Option<i16> {
        let at = info.data_offset + (sample as usize) * frame_bytes;
        copied
            .get(at..at + 2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
    };
    let mut verified = 0usize;
    for mark in &sound.marks {
        let onset_ok = sample_at(mark.sample).is_some_and(|v| v != 0)
            && (mark.sample == 0 || sample_at(mark.sample - 1) == Some(0));
        if onset_ok {
            verified += 1;
        }
    }
    let synchronized = verified == sound.marks.len();
    if !synchronized {
        return Err(cleanup(MontajeError::new(
            INVALID_SOUND,
            format!(
                "La copia de la pista no conserva la sincronía: {verified}/{} onsets en su muestra exacta",
                sound.marks.len()
            ),
        )));
    }
    Ok(Some(SoundExport {
        source: sound.path.clone(),
        copied_to: copied_to.display().to_string(),
        blake3: sound.blake3.clone(),
        samples_per_channel: sound.samples_per_channel,
        marks_verified: verified,
        marks_total: sound.marks.len(),
        synchronized,
    }))
}

/// Exporta el montaje a un MP4 nuevo con FFmpeg, sin sobrescribir
/// nunca el destino. Por segmento: copia de stream si la fuente ya
/// es compatible (tasa, geometría, duración y códec H.264);
/// recodificado si hay normalización registrada o el códec no es
/// copiable — el motivo queda en el informe. El resultado se
/// verifica contando fotogramas decodificados antes de publicar,
/// y el informe lateral se publica sin sobrescribir. Ninguna
/// fuente se abre en escritura: los temporales viven junto al
/// destino y se retiran siempre.
pub fn export_montage(
    manifest: &MontageManifest,
    manifest_path: &Path,
    dest: &Path,
) -> Result<ExportReport, MontajeError> {
    manifest.validate()?;
    if dest.exists() {
        return Err(MontajeError::new(
            DESTINATION_EXISTS,
            format!("El destino {} ya existe y no se toca", dest.display()),
        ));
    }
    let report_path = report_path_for(dest);
    if report_path.exists() {
        return Err(MontajeError::new(
            DESTINATION_EXISTS,
            format!(
                "El informe {} ya existe y no se toca",
                report_path.display()
            ),
        ));
    }
    if manifest.sound.is_some() && sound_path_for(dest).exists() {
        return Err(MontajeError::new(
            DESTINATION_EXISTS,
            format!(
                "El destino de sonido {} ya existe y no se toca",
                sound_path_for(dest).display()
            ),
        ));
    }
    // Verificar cada fuente contra su huella antes de codificar nada.
    let mut resolved: Vec<PathBuf> = Vec::with_capacity(manifest.segments.len());
    for seg in &manifest.segments {
        let path = resolve_declared(manifest_path, &seg.source.path);
        let (hash, _) = hash_file(&path)?;
        if hash != seg.source.blake3 {
            return Err(MontajeError::new(
                HASH_MISMATCH,
                format!(
                    "La fuente de {} ({}) ya no coincide con la huella del manifiesto",
                    seg.shot, seg.source.file_name
                ),
            ));
        }
        resolved.push(path);
    }
    let dest_dir = dest
        .parent()
        .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    let mut tmp_dir: Option<PathBuf> = None;
    for i in 0..1000u32 {
        let candidate = dest_dir.join(format!(".montaje-tmp-{}-{i}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => {
                tmp_dir = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io_err(format!(
                    "Creando el temporal junto a {}: {e}",
                    dest.display()
                )));
            }
        }
    }
    let Some(tmp_dir) = tmp_dir else {
        return Err(io_err("No queda un nombre temporal libre junto al destino"));
    };
    let outcome = export_inner(manifest, manifest_path, dest, &resolved, &tmp_dir);
    let _ = fs::remove_dir_all(&tmp_dir);
    outcome
}

fn rate_arg(num: u32, den: u32) -> String {
    format!("{num}/{}", den.max(1))
}

fn export_inner(
    manifest: &MontageManifest,
    manifest_path: &Path,
    dest: &Path,
    resolved: &[PathBuf],
    tmp_dir: &Path,
) -> Result<ExportReport, MontajeError> {
    let mut seg_exports = Vec::with_capacity(manifest.segments.len());
    let mut list_lines: Vec<String> = Vec::with_capacity(manifest.segments.len());
    for (i, seg) in manifest.segments.iter().enumerate() {
        let found = incompatibilities(manifest, seg, &seg.measured);
        if seg.normalization.is_none() && !found.is_empty() {
            return Err(MontajeError::new(
                NORMALIZATION_REQUIRED,
                format!(
                    "El segmento {} incumple el montaje sin decisión de normalización registrada: {}",
                    seg.shot,
                    found
                        .iter()
                        .map(|x| x.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            ));
        }
        let codec_ok = seg.measured.codec_name == "h264";
        let needs_temp = seg.normalization.is_some() || !codec_ok;
        let (disposition, motive) = if !needs_temp {
            (
                "reutilizado",
                format!(
                    "Stream copiado sin recodificar: {} {}x{} a {}/{} fps con {} fotogramas, compatibles con el hueco",
                    seg.measured.codec_name,
                    seg.measured.width,
                    seg.measured.height,
                    seg.measured.fps_num,
                    seg.measured.fps_den,
                    seg.measured.frames_counted
                ),
            )
        } else if let Some(n) = &seg.normalization {
            let mut parts: Vec<String> = Vec::new();
            if n.remuestreo_tasa {
                parts.push(format!(
                    "remuestreo de tasa {}/{}→{}/{}",
                    n.fps_before_num, n.fps_before_den, manifest.fps_num, manifest.fps_den
                ));
            }
            if n.geometria_normalizada {
                parts.push(format!(
                    "escalado y recorte centrado {}x{}→{}x{}",
                    n.width_before, n.height_before, manifest.width, manifest.height
                ));
            }
            if n.duracion_ajustada {
                parts.push(format!(
                    "ajuste de duración {}→{} fotogramas (recorte o relleno clonando el último)",
                    n.frames_before, n.frames_after
                ));
            }
            (
                "recodificado",
                format!(
                    "Normalización aplicada según la decisión de {} ({}): {}",
                    n.declared_by,
                    n.reason,
                    parts.join(", ")
                ),
            )
        } else {
            (
                "recodificado",
                format!(
                    "Códec {} no copiable al MP4 H.264 del montaje; recodificado sin cambiar tasa, geometría ni duración",
                    seg.measured.codec_name
                ),
            )
        };
        let input_path = if needs_temp {
            let tmp_file = tmp_dir.join(format!("seg{i:02}.mp4"));
            normalize_segment(manifest, seg, &resolved[i], &tmp_file)?;
            let counted = recibida::frame_fingerprints(&tmp_file)
                .map_err(from_recibida)?
                .len() as u32;
            if counted != seg.frames {
                return Err(MontajeError::new(
                    ENCODER_FAILED,
                    format!(
                        "El segmento {} normalizado tiene {counted} fotogramas y el hueco exige {}",
                        seg.shot, seg.frames
                    ),
                ));
            }
            tmp_file
        } else {
            resolved[i].clone()
        };
        let absolute = fs::canonicalize(&input_path).map_err(|e| {
            io_err(format!(
                "Resolviendo {} para el concatenado: {e}",
                input_path.display()
            ))
        })?;
        list_lines.push(format!(
            "file '{}'",
            absolute.display().to_string().replace('\'', "'\\''")
        ));
        seg_exports.push(SegmentExport {
            shot: seg.shot.clone(),
            start: seg.start,
            end: seg.end,
            frames: seg.frames,
            source_identity: seg.source.identity.clone(),
            source_blake3: seg.source.blake3.clone(),
            disposition,
            motive,
            normalization: seg.normalization.clone(),
        });
    }
    let list_path = tmp_dir.join("concat.txt");
    fs::write(&list_path, format!("{}\n", list_lines.join("\n")))
        .map_err(|e| io_err(format!("Escribiendo la lista de concatenado: {e}")))?;
    let tmp_final = tmp_dir.join("final.mp4");
    run_ffmpeg(
        &[
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list_path.as_os_str().into(),
            "-c".into(),
            "copy".into(),
            tmp_final.as_os_str().into(),
        ],
        "Concatenando la exportación por copia de stream",
    )?;
    let counted = recibida::frame_fingerprints(&tmp_final)
        .map_err(from_recibida)?
        .len() as u32;
    if counted != manifest.total_frames {
        return Err(MontajeError::new(
            ENCODER_FAILED,
            format!(
                "La exportación temporal tiene {counted} fotogramas y el manifiesto declara {}",
                manifest.total_frames
            ),
        ));
    }
    // Sonido antes de publicar el vídeo: si la copia pierde la
    // sincronía, no queda ningún destino nuevo a medias.
    let sound_export = copy_and_verify_sound(manifest, manifest_path, dest)?;
    let dest_hash = hash_file(&tmp_final)?.0;
    match fs::hard_link(&tmp_final, dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if let Some(s) = &sound_export {
                let _ = fs::remove_file(&s.copied_to);
            }
            return Err(MontajeError::new(
                DESTINATION_EXISTS,
                format!("El destino {} ya existe y no se toca", dest.display()),
            ));
        }
        Err(e) => {
            if let Some(s) = &sound_export {
                let _ = fs::remove_file(&s.copied_to);
            }
            return Err(io_err(format!("Publicando {}: {e}", dest.display())));
        }
    }
    // Uniones del plano cambiado frente a la versión anterior.
    let mut junctions = Vec::new();
    if let Some(prev) = &manifest.previous_manifest {
        let prev_path = resolve_declared(manifest_path, &prev.path);
        if let Ok(previous) = load_manifest(&prev_path)
            && previous.id == manifest.id
        {
            for seg in &manifest.segments {
                let before = previous.segment(&seg.shot);
                if before.is_some_and(|b| b.source.blake3 != seg.source.blake3) {
                    junctions = review_junctions(dest, manifest, &seg.shot)?;
                    break;
                }
            }
        }
    }
    let manifest_blake3 = hash_file(manifest_path)?.0;
    let report = ExportReport {
        schema: EXPORT_SCHEMA,
        manifest: manifest_path.display().to_string(),
        manifest_blake3,
        destination: dest.display().to_string(),
        destination_blake3: dest_hash,
        frames_counted: counted,
        total_frames: manifest.total_frames,
        segments: seg_exports,
        junctions,
        sound: sound_export,
        report_file: report_path_for(dest).display().to_string(),
    };
    let report_path = report_path_for(dest);
    let text = serde_json::to_string_pretty(&report).expect("informe serializable");
    let mut out = match fs::File::create_new(&report_path) {
        Ok(f) => f,
        Err(e) => {
            let _ = fs::remove_file(dest);
            let _ = fs::remove_file(sound_path_for(dest));
            return Err(if e.kind() == std::io::ErrorKind::AlreadyExists {
                MontajeError::new(
                    DESTINATION_EXISTS,
                    format!(
                        "El informe {} ya existe y no se toca",
                        report_path.display()
                    ),
                )
            } else {
                io_err(format!("Creando {}: {e}", report_path.display()))
            });
        }
    };
    if let Err(e) = out
        .write_all(text.as_bytes())
        .and_then(|_| out.write_all(b"\n"))
    {
        drop(out);
        let _ = fs::remove_file(&report_path);
        let _ = fs::remove_file(dest);
        let _ = fs::remove_file(sound_path_for(dest));
        return Err(io_err(format!(
            "Escribiendo {}: {e}",
            report_path.display()
        )));
    }
    Ok(report)
}

/// Codifica un segmento normalizado a los parámetros del montaje
/// (los mismos con los que se generan las fuentes compatibles, para
/// que el concatenado por copia sea homogéneo).
fn normalize_segment(
    manifest: &MontageManifest,
    seg: &Segment,
    source: &Path,
    out_file: &Path,
) -> Result<(), MontajeError> {
    let mut filters: Vec<String> = Vec::new();
    if let Some(n) = &seg.normalization {
        if n.remuestreo_tasa {
            filters.push(format!(
                "fps={}",
                rate_arg(manifest.fps_num, manifest.fps_den)
            ));
        }
        if n.geometria_normalizada {
            filters.push(format!(
                "scale={}:{}:force_original_aspect_ratio=increase,crop={}:{}",
                manifest.width, manifest.height, manifest.width, manifest.height
            ));
        }
        if n.duracion_ajustada && n.frames_after_remuestreo < seg.frames {
            filters.push("tpad=stop_mode=clone:stop=-1".to_string());
        }
    }
    let mut args: Vec<std::ffi::OsString> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        source.as_os_str().into(),
    ];
    if !filters.is_empty() {
        args.push("-vf".into());
        args.push(filters.join(",").into());
    }
    args.extend([
        "-frames:v".into(),
        seg.frames.to_string().into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "fast".into(),
        "-crf".into(),
        "18".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-r".into(),
        rate_arg(manifest.fps_num, manifest.fps_den).into(),
        out_file.as_os_str().into(),
    ]);
    run_ffmpeg(&args, &format!("Normalizando {}", seg.shot))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::FrameRate;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai035-montaje-{name}-{}-{n}", std::process::id()));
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

    fn hash_of(path: &Path) -> String {
        hash_file(path).unwrap().0
    }

    /// Segmento sintético con patrón en movimiento (`testsrc2` con
    /// rotación de tono): fotogramas adyacentes distintos y
    /// segmentos distinguibles por su huella. Mismos parámetros de
    /// codificación que `normalize_segment`, para que el
    /// concatenado por copia sea homogéneo.
    fn gen_segment(
        dir: &Path,
        name: &str,
        frames: u32,
        fps: u32,
        width: u32,
        height: u32,
        hue: i32,
    ) -> PathBuf {
        let dest = dir.join(name);
        let duration = f64::from(frames) / f64::from(fps.max(1));
        let filter =
            format!("testsrc2=size={width}x{height}:rate={fps}:duration={duration:.3},hue=h={hue}");
        let fps = fps.to_string();
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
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
                &fps,
                dest.to_str().unwrap(),
            ],
            "generar segmento sintético",
        );
        dest
    }

    /// Intervalos de El paso (fixtures/paso/guion.json): 13 planos,
    /// 960 fotogramas a 24 fps; S09 ocupa [576, 648) con 72.
    const PASO: [(&str, u32); 13] = [
        ("S01", 72),
        ("S02", 72),
        ("S03", 48),
        ("S04", 96),
        ("S05", 72),
        ("S06", 72),
        ("S07", 48),
        ("S08", 96),
        ("S09", 72),
        ("S10", 72),
        ("S11", 96),
        ("S12", 72),
        ("S13", 72),
    ];

    struct Fixture {
        manifest_path: PathBuf,
        seg_paths: Vec<PathBuf>,
        sound_path: Option<PathBuf>,
    }

    /// Maqueta sintética del montaje: un MP4 por plano (256x144),
    /// manifiesto v1 y, si se pide, WAV lateral de `sonido` con
    /// marcas en los cortes. Nada de esto toca `evidence/`.
    fn build_fixture(dir: &Path, id: &str, specs: &[(&str, u32)], with_sound: bool) -> Fixture {
        let mut seg_paths = Vec::new();
        let mut measured_specs = Vec::new();
        for (idx, (shot, frames)) in specs.iter().enumerate() {
            let hue = 15 * idx as i32 - 90;
            let path = gen_segment(dir, &format!("{shot}.mp4"), *frames, 24, 256, 144, hue);
            let candidate =
                ApprovedSource::guide_clip(&path, format!("guia-paso-sintetica:{shot}")).unwrap();
            measured_specs.push((
                shot.to_string(),
                measure_approved_source(&candidate).unwrap(),
            ));
            seg_paths.push(path);
        }
        let total: u32 = specs.iter().map(|s| s.1).sum();
        let mut cut_marks = Vec::new();
        let mut cursor = 0u32;
        for (_, frames) in specs.iter().take(specs.len().saturating_sub(1)) {
            cursor += *frames;
            cut_marks.push(cursor);
        }
        let sound_path = if with_sound {
            let path = dir.join("paso.sound.wav");
            let mut file = fs::File::create_new(&path).unwrap();
            sonido::write_wav(
                &mut file,
                FrameRate {
                    numerator: 24,
                    denominator: 1,
                },
                total,
                &cut_marks,
            )
            .unwrap();
            Some(path)
        } else {
            None
        };
        let sound = sound_path
            .as_ref()
            .map(|path| sound_ref(path, 24, 1, total, &cut_marks).unwrap());
        let manifest = build_manifest(id, 24, 1, 256, 144, measured_specs, sound).unwrap();
        assert_eq!(manifest.total_frames, total);
        let manifest_path = dir.join("montaje-v1.json");
        write_manifest(&manifest, &manifest_path).unwrap();
        Fixture {
            manifest_path,
            seg_paths,
            sound_path,
        }
    }

    fn intervals(manifest: &MontageManifest) -> Vec<(String, u32, u32)> {
        manifest
            .segments
            .iter()
            .map(|s| (s.shot.clone(), s.start, s.end))
            .collect()
    }

    fn decision(remuestrear: bool, geometria: bool, duracion: bool) -> NormalizationDecision {
        NormalizationDecision {
            declared_by: "prueba-sai035".to_string(),
            reason: "ejercicio sintético SAI-035".to_string(),
            remuestrear_tasa: remuestrear,
            escalar_recortar_geometria: geometria,
            ajustar_duracion: duracion,
        }
    }

    /// AC1+AC2+AC3 principales: sustituir S09 (72 fotogramas) por un
    /// resultado local importado vía `recibida` conserva 960
    /// fotogramas decodificados, los cortes y las otras doce
    /// fuentes por huella; ambas uniones del plano cambiado se
    /// revisan; el sonido lateral conserva sus onsets; todo stream
    /// compatible se reutiliza por copia y ningún original cambia.
    #[test]
    fn ac1_sustituir_s09_conserva_conteo_cortes_fuentes_y_sincronia() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("ac1");
        let fixture = build_fixture(&dir, "paso-40s", &PASO, true);
        let v1 = load_manifest(&fixture.manifest_path).unwrap();
        assert_eq!(v1.total_frames, 960);
        assert_eq!(v1.segments.len(), 13);
        let s09 = v1.segment("S09").unwrap();
        assert_eq!((s09.start, s09.end, s09.frames), (576, 648, 72));
        let hashes_before: Vec<String> = fixture.seg_paths.iter().map(|p| hash_of(p)).collect();
        let sound_path = fixture.sound_path.clone().unwrap();
        let sound_hash_before = hash_of(&sound_path);

        // El resultado aprobado de entrada es una toma recibida:
        // se importa con `recibida` y su registro manda.
        let candidate_file = gen_segment(&dir, "sustituta-s09.mp4", 72, 24, 256, 144, 170);
        let candidate_hash = hash_of(&candidate_file);
        let record_dir = dir.join("registro-s09");
        let provenance = recibida::DeclaredProvenance {
            origin: "resultado local sintético SAI-035".to_string(),
            declared_by: "prueba-sai035".to_string(),
        };
        let guide = recibida::GuideRef {
            clip: fixture.seg_paths[8].clone(),
            manifest: None,
        };
        let imported =
            recibida::import_received(&candidate_file, &record_dir, &provenance, &guide).unwrap();
        assert_eq!(imported.frames_counted, 72);
        let candidate = ApprovedSource::from_received_record(&record_dir).unwrap();

        let v2_path = dir.join("montaje-v2.json");
        let report = substitute(&fixture.manifest_path, "S09", &candidate, None, &v2_path).unwrap();
        assert_eq!(report.previous_version, 1);
        assert_eq!(report.new_version, 2);
        assert!(report.incompatibilities.is_empty());
        assert!(report.normalization.is_none());
        assert_eq!(report.previous_source.blake3, hashes_before[8]);
        assert_eq!(report.new_source.kind, SourceKind::Recibida);
        assert_eq!(report.new_source.identity, imported.identity);
        assert_eq!(report.new_source.blake3, candidate_hash);

        let v2 = load_manifest(&v2_path).unwrap();
        assert_eq!(intervals(&v2), intervals(&v1));
        assert_eq!(v2.total_frames, 960);
        for (idx, seg) in v2.segments.iter().enumerate() {
            if seg.shot == "S09" {
                assert_eq!(seg.source.blake3, candidate_hash);
            } else {
                assert_eq!(
                    seg.source.blake3, hashes_before[idx],
                    "fuente de {}",
                    seg.shot
                );
            }
        }

        let dest = dir.join("export-v2.mp4");
        let export = export_montage(&v2, &v2_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        assert_eq!(export.total_frames, 960);
        assert_eq!(export.segments.len(), 13);
        assert!(
            export
                .segments
                .iter()
                .all(|s| s.disposition == "reutilizado")
        );
        assert!(
            export.segments[8]
                .motive
                .contains("copiado sin recodificar")
        );
        // Conteo independiente: decodificar la exportación.
        assert_eq!(recibida::frame_fingerprints(&dest).unwrap().len(), 960);

        // AC2: ambas uniones de S09, explícitas en el informe.
        assert_eq!(export.junctions.len(), 2);
        let entry = &export.junctions[0];
        assert_eq!(
            (entry.from_shot.as_str(), entry.to_shot.as_str()),
            ("S08", "S09")
        );
        assert_eq!((entry.before_frame, entry.after_frame), (575, 576));
        assert_eq!(entry.state, "revisada");
        assert!(!entry.identical_both_sides);
        let exit = &export.junctions[1];
        assert_eq!(
            (exit.from_shot.as_str(), exit.to_shot.as_str()),
            ("S09", "S10")
        );
        assert_eq!((exit.before_frame, exit.after_frame), (647, 648));
        assert_eq!(exit.state, "revisada");
        assert!(!exit.identical_both_sides);
        // Y la revisión pública independiente coincide.
        let again = review_junctions(&dest, &v2, "S09").unwrap();
        assert_eq!(again.len(), 2);
        assert_eq!(again[0].before_frame, 575);
        assert_eq!(again[1].after_frame, 648);

        // AC1 (audio): el WAV lateral se copia y cada onset sigue
        // en su muestra; el original no cambia.
        let sound = export.sound.as_ref().unwrap();
        assert!(sound.synchronized);
        assert_eq!(sound.marks_verified, 12);
        assert_eq!(sound.marks_total, 12);
        assert_eq!(sound.samples_per_channel, 1_920_000);
        assert_eq!(hash_of(Path::new(&sound.copied_to)), sound_hash_before);
        assert_eq!(hash_of(&sound_path), sound_hash_before);

        // Ningún original cambió (contenido sellado por huella).
        for (path, before) in fixture.seg_paths.iter().zip(&hashes_before) {
            assert_eq!(&hash_of(path), before, "{}", path.display());
        }
        assert_eq!(hash_of(&candidate_file), candidate_hash);
        let _ = fs::remove_dir_all(&dir);
    }

    /// AC2: una fuente incompatible no se monta en silencio. Sin
    /// decisión —o con decisión que no cubre— hay rechazo nombrando
    /// el choque; con decisión declarada se registra con sus
    /// números y al exportar el segmento consta recodificado con
    /// el motivo, conservando 960 fotogramas.
    #[test]
    fn ac2_incompatible_sin_decision_rechaza_y_con_decision_normaliza() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("ac2");
        let fixture = build_fixture(&dir, "paso-40s", &PASO, false);
        let hashes_before: Vec<String> = fixture.seg_paths.iter().map(|p| hash_of(p)).collect();

        // (c1) Otra tasa: 30 fps, 90 fotogramas (= 3 s).
        let fps_candidate = gen_segment(&dir, "s09-30fps.mp4", 90, 30, 256, 144, 120);
        let fps_hash = hash_of(&fps_candidate);
        let src = ApprovedSource::local_clip(&fps_candidate);
        let err_path = dir.join("montaje-fps-sin-decision.json");
        let err = substitute(&fixture.manifest_path, "S09", &src, None, &err_path).unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(
            err.message.contains("tasa: la fuente mide 30/1 fps"),
            "{err}"
        );
        assert!(err.message.contains("montaje es 24/1 fps"), "{err}");
        assert!(err.message.contains("90 fotogramas"), "{err}");
        assert!(!err_path.exists(), "sin decisión no se publica manifiesto");
        let err = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(false, false, false)),
            &err_path,
        )
        .unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(err.message.contains("remuestrear_tasa"), "{err}");

        let v_fps_path = dir.join("montaje-v2-fps.json");
        let report = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(true, false, false)),
            &v_fps_path,
        )
        .unwrap();
        let n = report.normalization.as_ref().unwrap();
        assert_eq!((n.fps_before_num, n.fps_before_den), (30, 1));
        assert_eq!(n.frames_before, 90);
        assert_eq!(n.frames_after_remuestreo, 72);
        assert_eq!(n.frames_after, 72);
        assert_eq!(n.desplazamiento_resultante, 0);
        assert!(n.remuestreo_tasa && !n.duracion_ajustada && !n.geometria_normalizada);
        assert_eq!(report.incompatibilities.len(), 2);

        let v_fps = load_manifest(&v_fps_path).unwrap();
        let dest = dir.join("export-fps.mp4");
        let export = export_montage(&v_fps, &v_fps_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        let seg = export.segments.iter().find(|s| s.shot == "S09").unwrap();
        assert_eq!(seg.disposition, "recodificado");
        assert!(
            seg.motive.contains("remuestreo de tasa 30/1→24/1"),
            "{}",
            seg.motive
        );
        assert!(
            seg.motive.contains("decisión de prueba-sai035"),
            "{}",
            seg.motive
        );
        assert_eq!(
            export
                .segments
                .iter()
                .filter(|s| s.disposition == "reutilizado")
                .count(),
            12
        );
        assert_eq!(export.junctions.len(), 2);

        // (c2) Otra duración: 60 fotogramas en un hueco de 72.
        let dur_candidate = gen_segment(&dir, "s09-60f.mp4", 60, 24, 256, 144, -120);
        let dur_hash = hash_of(&dur_candidate);
        let src = ApprovedSource::local_clip(&dur_candidate);
        let v_dur_path = dir.join("montaje-v2-dur.json");
        let err = substitute(&fixture.manifest_path, "S09", &src, None, &v_dur_path).unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(err.message.contains("60 fotogramas"), "{err}");
        let report = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(false, false, true)),
            &v_dur_path,
        )
        .unwrap();
        let n = report.normalization.as_ref().unwrap();
        assert_eq!(
            (n.frames_before, n.frames_after_remuestreo, n.frames_after),
            (60, 60, 72)
        );
        assert!(n.duracion_ajustada && !n.remuestreo_tasa);
        let v_dur = load_manifest(&v_dur_path).unwrap();
        let dest = dir.join("export-dur.mp4");
        let export = export_montage(&v_dur, &v_dur_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        let seg = export.segments.iter().find(|s| s.shot == "S09").unwrap();
        assert_eq!(seg.disposition, "recodificado");
        assert!(
            seg.motive.contains("ajuste de duración 60→72"),
            "{}",
            seg.motive
        );

        // (c3) Otra geometría: 128x72.
        let geo_candidate = gen_segment(&dir, "s09-geo.mp4", 72, 24, 128, 72, 60);
        let src = ApprovedSource::local_clip(&geo_candidate);
        let v_geo_path = dir.join("montaje-v2-geo.json");
        let err = substitute(&fixture.manifest_path, "S09", &src, None, &v_geo_path).unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(err.message.contains("128x72"), "{err}");
        assert!(err.message.contains("256x144"), "{err}");
        let report = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(false, true, false)),
            &v_geo_path,
        )
        .unwrap();
        let n = report.normalization.as_ref().unwrap();
        assert_eq!((n.width_before, n.height_before), (128, 72));
        assert!(n.geometria_normalizada);
        let v_geo = load_manifest(&v_geo_path).unwrap();
        let dest = dir.join("export-geo.mp4");
        let export = export_montage(&v_geo, &v_geo_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        let seg = export.segments.iter().find(|s| s.shot == "S09").unwrap();
        assert_eq!(seg.disposition, "recodificado");
        assert!(seg.motive.contains("128x72→256x144"), "{}", seg.motive);

        // Las candidatas incompatibles tampoco se tocaron.
        assert_eq!(hash_of(&fps_candidate), fps_hash);
        assert_eq!(hash_of(&dur_candidate), dur_hash);
        for (path, before) in fixture.seg_paths.iter().zip(&hashes_before) {
            assert_eq!(&hash_of(path), before);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// AC3 (reversión) y (f): revertir recupera la revisión y las
    /// huellas previas de las fuentes sin tocar ningún original
    /// (manifiestos anterior y posterior intactos por huella), y un
    /// destino existente nunca se sobrescribe en ningún camino.
    #[test]
    fn ac3_revertir_recupera_huellas_y_destino_existente_no_se_toca() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("ac3");
        let fixture = build_fixture(&dir, "paso-40s", &PASO, false);
        let v1 = load_manifest(&fixture.manifest_path).unwrap();
        let hashes_before: Vec<String> = fixture.seg_paths.iter().map(|p| hash_of(p)).collect();
        let v1_hash = hash_of(&fixture.manifest_path);

        // Sin versión anterior no hay reversión.
        let err = revert(&fixture.manifest_path, &dir.join("montaje-x.json")).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT);

        let candidate = gen_segment(&dir, "sustituta-local.mp4", 72, 24, 256, 144, -60);
        let candidate_hash = hash_of(&candidate);
        let v2_path = dir.join("montaje-v2.json");
        substitute(
            &fixture.manifest_path,
            "S09",
            &ApprovedSource::local_clip(&candidate),
            None,
            &v2_path,
        )
        .unwrap();
        assert_eq!(
            hash_of(&fixture.manifest_path),
            v1_hash,
            "v1 no se reescribió"
        );
        let v2_hash = hash_of(&v2_path);

        let v3_path = dir.join("montaje-v3.json");
        let report = revert(&v2_path, &v3_path).unwrap();
        assert_eq!(report.from_version, 2);
        assert_eq!(report.new_version, 3);
        assert_eq!(report.restored_revision, v1.revision);
        assert_eq!(
            hash_of(&v2_path),
            v2_hash,
            "v2 no se reescribió al revertir"
        );
        let v3 = load_manifest(&v3_path).unwrap();
        assert_eq!(v3.revision, v1.revision);
        for (idx, seg) in v3.segments.iter().enumerate() {
            assert_eq!(seg.source.blake3, hashes_before[idx], "{}", seg.shot);
            assert_eq!(seg.source.identity, v1.segments[idx].source.identity);
            assert!(seg.normalization.is_none());
        }
        // Re-exportar la versión revertida: otra vez 960, todo
        // reutilizado, y las uniones de S09 revisadas frente a v2.
        let dest = dir.join("export-v3.mp4");
        let export = export_montage(&v3, &v3_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        assert!(
            export
                .segments
                .iter()
                .all(|s| s.disposition == "reutilizado")
        );
        assert_eq!(export.junctions.len(), 2);

        // (f) Destino existente: manifiesto, exportación y
        // sustitución nunca sobrescriben.
        let occupied = dir.join("ocupado.json");
        fs::write(&occupied, b"contenido previo\n").unwrap();
        let occupied_hash = hash_of(&occupied);
        let err = write_manifest(&v1, &occupied).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&occupied), occupied_hash);
        let err = substitute(
            &v3_path,
            "S09",
            &ApprovedSource::local_clip(&candidate),
            None,
            &occupied,
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&occupied), occupied_hash);

        let occupied_mp4 = dir.join("ocupado.mp4");
        fs::write(&occupied_mp4, b"video previo").unwrap();
        let occupied_mp4_hash = hash_of(&occupied_mp4);
        let err = export_montage(&v3, &v3_path, &occupied_mp4).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&occupied_mp4), occupied_mp4_hash);
        assert!(!report_path_for(&occupied_mp4).exists());

        // Y ningún original cambió en todo el ejercicio.
        for (path, before) in fixture.seg_paths.iter().zip(&hashes_before) {
            assert_eq!(&hash_of(path), before);
        }
        assert_eq!(hash_of(&candidate), candidate_hash);
        assert_eq!(hash_of(&fixture.manifest_path), v1_hash);
        let _ = fs::remove_dir_all(&dir);
    }

    /// AC2 en los extremos: un plano primero o último tiene una
    /// sola unión, y queda nombrada como tal en la revisión.
    #[test]
    fn ac2_plano_en_extremo_tiene_una_sola_union() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("extremos");
        let specs = [("P1", 48), ("P2", 48), ("P3", 48)];
        let fixture = build_fixture(&dir, "mini-3", &specs, false);

        let first = gen_segment(&dir, "p1-nuevo.mp4", 48, 24, 256, 144, 170);
        let v2_path = dir.join("montaje-v2.json");
        substitute(
            &fixture.manifest_path,
            "P1",
            &ApprovedSource::local_clip(&first),
            None,
            &v2_path,
        )
        .unwrap();
        let v2 = load_manifest(&v2_path).unwrap();
        let dest = dir.join("export-p1.mp4");
        let export = export_montage(&v2, &v2_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 144);
        assert_eq!(export.junctions.len(), 1);
        assert_eq!(
            (
                export.junctions[0].from_shot.as_str(),
                export.junctions[0].to_shot.as_str()
            ),
            ("P1", "P2")
        );
        assert_eq!(
            (
                export.junctions[0].before_frame,
                export.junctions[0].after_frame
            ),
            (47, 48)
        );

        let last = gen_segment(&dir, "p3-nuevo.mp4", 48, 24, 256, 144, -170);
        let v2b_path = dir.join("montaje-v2b.json");
        substitute(
            &fixture.manifest_path,
            "P3",
            &ApprovedSource::local_clip(&last),
            None,
            &v2b_path,
        )
        .unwrap();
        let v2b = load_manifest(&v2b_path).unwrap();
        let dest = dir.join("export-p3.mp4");
        let junctions = review_junctions(&dest, &v2b, "P3");
        assert!(junctions.is_err(), "sin exportar no se revisan uniones");
        let export = export_montage(&v2b, &v2b_path, &dest).unwrap();
        assert_eq!(export.junctions.len(), 1);
        assert_eq!(
            (
                export.junctions[0].from_shot.as_str(),
                export.junctions[0].to_shot.as_str()
            ),
            ("P2", "P3")
        );
        assert_eq!(
            (
                export.junctions[0].before_frame,
                export.junctions[0].after_frame
            ),
            (95, 96)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
