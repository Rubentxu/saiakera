//! Reemplazo del entorno conservando el interior (SAI-030).
//!
//! El nombre sigue el vocabulario del proyecto: en `render` y en
//! `modulos` el *entorno* es lo que rodea al sujeto/lente, así que
//! reemplazar el entorno es quedarse con el interior de la fuente y
//! poner otro fondo fuera de una selección declarada. Este módulo se
//! declara desde `modulos.rs`, como `montaje` y `ciego`, porque
//! `main.rs` está reservado a la ola paralela de SAI-023: no se crea
//! un `lib.rs` provisional (sería una segunda raíz de crate que luego
//! habría que retirar al integrar) y el cableado CLI queda como paso
//! siguiente tras integrar esa ola (criterio SAI-019). Superficie
//! API + pruebas ahora.
//!
//! Modelo: el material fuente se registra con procedencia declarada
//! y licencia/permiso de uso como dato explícito del material (el
//! permiso pertenece al material, no a la operación). La máscara es
//! proporcionada por quien opera —un vídeo en gris del mismo tamaño
//! que la fuente: píxel >= [`MASK_INTERIOR_THRESHOLD`] es interior
//! opaco que se conserva, por debajo es exterior que se sustituye
//! por el fondo nuevo—; no hay segmentación automática ni
//! identificación alguna. La composición decodifica fuente, máscara
//! y fondo con FFmpeg a fotogramas crudos, compone en memoria
//! píxel a píxel (interior de la fuente, exterior del fondo) y solo
//! codifica al terminar: la región interior es exacta antes de
//! compresión por construcción, y la salida se codifica sin pérdida
//! (`libx264rgb`, qp 0) y se reverifica decodificándola antes de
//! publicarla, así que la deriva tras decodificar también se mide
//! (y se exige cero en este incremento). Ninguna fuente se abre en
//! escritura: se lee, se sella con Blake3 antes y después, y todo
//! destino (clip, informe, exportación) se crea nuevo.
//!
//! Sincronía (AC1/AC2): la correspondencia fotograma a fotograma de
//! salida es una tabla explícita. Si fuente, máscara y fondo ya
//! vienen a la tasa de salida, la tabla es la identidad y su
//! conteo/geometría se valida (máscara de otra duración o de otra
//! geometría se rechaza nombrando ambos valores). Si cualquier
//! entrada viene a otra tasa, componer sin una
//! [`TemporalCorrespondence`] registrada —declarante, motivo y
//! tabla completa de índices, validada en rango, monotonía y error
//! temporal máximo de medio intervalo— se rechaza: nada se
//! remuestrea en silencio. La alineación de contenido se comprueba
//! además (centros de la caja del interior de la máscara frente a
//! los del sujeto detectable en la fuente, con búsqueda de desfase
//! temporal acotada): una máscara desplazada N fotogramas se
//! rechaza nombrando el desfase medido; cuando el contenido no es
//! medible así, el informe lo declara `no_medible` en vez de
//! callarlo y mandan geometría+conteo.
//!
//! Exportación externa (AC3): componer en local siempre produce un
//! artefacto interno marcado (`composicion_local_interna`); que
//! pueda salir del entorno local lo decide la licencia del
//! material. [`export_for_external_use`] se niega por construcción
//! sin licencia o con licencia que no permite uso externo (sin
//! fichero de salida, con motivo), y con autorización copia el
//! compuesto a un destino nuevo verificando su huella y publica su
//! informe citando procedencia y licencia. Alcance solo-vídeo en
//! este incremento: ninguna pista de audio se lee ni se conserva
//! (NOT_RUN audio; la sincronía ejercitada es la temporal
//! fotograma a fotograma de la tabla). Todo es local con
//! FFmpeg/ffprobe externos: sin red, sin subida y sin biometría.
use crate::recibida;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identificador del esquema de registro de material/entorno.
pub const SCHEMA: &str = "saiakera.entorno.v1";
/// Identificador del informe de composición local.
pub const COMPOSITION_SCHEMA: &str = "saiakera.entorno-composition.v1";
/// Identificador del informe de exportación para uso externo.
pub const EXPORT_SCHEMA: &str = "saiakera.entorno-export.v1";
/// Clasificación del artefacto compuesto en local: no sale del
/// entorno local hasta que la exportación externa lo crea.
pub const LOCAL_CLASSIFICATION: &str = "composicion_local_interna";
/// Clasificación de la copia creada por la exportación externa.
pub const EXTERNAL_CLASSIFICATION: &str = "exportacion_externa";
/// El destino (clip o informe) ya existe y no se toca.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// Los argumentos o la declaración del material no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// Falta la correspondencia temporal explícita para una tasa distinta.
pub const TEMPORAL_CORRESPONDENCE_REQUIRED: &str = "temporal_correspondence_required";
/// La correspondencia temporal declarada no cumple su contrato.
pub const INVALID_CORRESPONDENCE: &str = "invalid_correspondence";
/// La máscara no tiene la misma duración (fotogramas) que la fuente.
pub const MASK_DURATION_MISMATCH: &str = "mask_duration_mismatch";
/// La máscara no tiene la geometría de la fuente.
pub const MASK_GEOMETRY_MISMATCH: &str = "mask_geometry_mismatch";
/// La máscara está desalineada en el tiempo respecto a la fuente.
pub const MASK_MISALIGNED: &str = "mask_misaligned";
/// El fondo no tiene la misma duración que la fuente (sin correspondencia).
pub const BACKGROUND_DURATION_MISMATCH: &str = "background_duration_mismatch";
/// El fondo no tiene la geometría de la fuente.
pub const BACKGROUND_GEOMETRY_MISMATCH: &str = "background_geometry_mismatch";
/// El interior conservado no coincide con la fuente al reverificar.
pub const INTERIOR_NOT_PRESERVED: &str = "interior_not_preserved";
/// La exportación para uso externo no está autorizada por el material.
pub const EXTERNAL_EXPORT_NOT_AUTHORIZED: &str = "external_export_not_authorized";
/// Una huella no coincide con la registrada: la pieza cambió.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// No se puede lanzar el decodificador/codificador externo.
pub const DECODER_UNAVAILABLE: &str = "decoder_unavailable";
/// No se puede medir el clip con la sonda externa.
pub const PROBE_UNAVAILABLE: &str = "probe_unavailable";
/// El codificador falló o el resultado no cuadra con lo compuesto.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// Fallo de entrada/salida al publicar clip o informe.
pub const IO_ERROR: &str = "io_error";

/// Umbral de gris de la máscara: >= es interior opaco (se conserva
/// el píxel de la fuente), < es exterior (manda el fondo nuevo).
pub const MASK_INTERIOR_THRESHOLD: u8 = 128;
/// Tolerancia declarada, en píxeles, del error medio de centro
/// entre la caja interior de la máscara y la del sujeto detectable.
pub const ALIGNMENT_CENTER_TOLERANCE_PX: f64 = 2.0;
/// Desplazamientos temporales que se prueban al buscar un desfase
/// de la máscara (mismo acotado que el resync de `recibida`).
pub const ALIGNMENT_SHIFT_MAX: i64 = 12;
/// Distancia mínima (suma de diferencias absolutas por canal RGB,
/// 0..765) de un píxel de la fuente a la referencia de esquinas
/// para contar como sujeto detectable en la alineación de contenido.
pub const SUBJECT_COLOR_DISTANCE_MIN: u32 = 90;

/// Error del entorno con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct EntornoError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl EntornoError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for EntornoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for EntornoError {}
impl Serialize for EntornoError {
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

fn io_err(message: impl Into<String>) -> EntornoError {
    EntornoError::new(IO_ERROR, message)
}
fn invalid(message: impl Into<String>) -> EntornoError {
    EntornoError::new(INVALID_ARGUMENT, message)
}
fn from_recibida(e: recibida::RecibidaError) -> EntornoError {
    EntornoError::new(e.code, e.message)
}

/// Huella Blake3 del contenido completo de un fichero, con su tamaño.
/// La fuente solo se lee; nunca se abre en escritura.
fn hash_file(path: &Path) -> Result<(String, u64), EntornoError> {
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

/// `num/den` legible de una tasa racional.
fn rate_text(num: u32, den: u32) -> String {
    format!("{num}/{} fps", den.max(1))
}

/// Igualdad de tasas racionales por multiplicación cruzada
/// (`24/1` y `48/2` son la misma tasa).
fn same_rate(a_num: u32, a_den: u32, b_num: u32, b_den: u32) -> bool {
    u64::from(a_num) * u64::from(b_den.max(1)) == u64::from(b_num) * u64::from(a_den.max(1))
}

/// Procedencia declarada del material, sin rutas de máquina
/// (mismo contrato que el registro de `recibida`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    /// Origen declarado por quien registra el material
    /// (por ejemplo `sintetico-propio`); nadie lo inventa en silencio.
    pub origin: String,
    /// Quién lo declara.
    pub declared_by: String,
}

/// Licencia y permiso de uso del material: dato del material, no de
/// la operación. Sin este registro (o con `permite_uso_externo` en
/// falso) la exportación para uso externo queda deshabilitada.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct License {
    /// Texto de la licencia/permiso declarado (por ejemplo
    /// `sintetico-propio; uso externo permitido`).
    pub license: String,
    /// Si el permiso registrado autoriza el uso externo del material
    /// (salir del entorno local). En falso: solo uso local.
    pub permite_uso_externo: bool,
    /// Quién declara la licencia.
    pub declared_by: String,
}

/// Material fuente registrado para componer: ruta local,
/// procedencia declarada y licencia opcional explícita. Sin
/// licencia la composición local puede existir (marcada interna),
/// pero la exportación externa se niega por construcción.
#[derive(Clone, Debug)]
pub struct Material {
    /// Ruta local del clip fuente (solo se lee).
    pub path: PathBuf,
    /// Procedencia declarada del material.
    pub provenance: Provenance,
    /// Licencia/permiso registrado, si lo hay.
    pub license: Option<License>,
}
impl Material {
    /// Registra un material con su procedencia y su licencia.
    pub fn new(
        path: impl Into<PathBuf>,
        provenance: Provenance,
        license: Option<License>,
    ) -> Result<Self, EntornoError> {
        let material = Self {
            path: path.into(),
            provenance,
            license,
        };
        material.validate()?;
        Ok(material)
    }

    /// Valida que ningún dato declarado quede vacío en silencio.
    pub fn validate(&self) -> Result<(), EntornoError> {
        if self.provenance.origin.trim().is_empty() {
            return Err(invalid(
                "El material exige una procedencia declarada (origin no vacío)",
            ));
        }
        if self.provenance.declared_by.trim().is_empty() {
            return Err(invalid(
                "La procedencia del material exige quién la declara (declared_by no vacío)",
            ));
        }
        if let Some(license) = &self.license {
            if license.license.trim().is_empty() {
                return Err(invalid(
                    "La licencia registrada del material no puede estar vacía",
                ));
            }
            if license.declared_by.trim().is_empty() {
                return Err(invalid(
                    "La licencia del material exige quién la declara (declared_by no vacío)",
                ));
            }
        }
        Ok(())
    }

    /// Si la licencia registrada autoriza el uso externo.
    pub fn external_use_authorized(&self) -> bool {
        self.license.as_ref().is_some_and(|l| l.permite_uso_externo)
    }
}

/// Material ya medido: huella, sonda y conteo decodificando con el
/// método de `recibida`, más la declaración tal cual se registró.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredMaterial {
    /// Solo el nombre del fichero fuente.
    pub file_name: String,
    /// Huella Blake3 del contenido del fichero fuente.
    pub blake3: String,
    /// Tamaño en bytes del fichero fuente.
    pub bytes: u64,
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
    /// Procedencia declarada registrada.
    pub provenance: Provenance,
    /// Licencia registrada, si la hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<License>,
}

/// Pieza auxiliar medida (máscara o fondo) para el informe.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredClip {
    /// Solo el nombre del fichero.
    pub file_name: String,
    /// Huella Blake3 del contenido.
    pub blake3: String,
    /// Tamaño en bytes.
    pub bytes: u64,
    /// Ancho en píxeles medido.
    pub width: u32,
    /// Alto en píxeles medido.
    pub height: u32,
    /// Numerador de los fps medidos.
    pub fps_num: u32,
    /// Denominador de los fps medidos.
    pub fps_den: u32,
    /// Fotogramas contados decodificando la pieza.
    pub frames_counted: u32,
}

/// Racional de fps de la sonda: `24/1`, `30000/1001` y similares.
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

fn probe_clip(path: &Path) -> Result<Probed, EntornoError> {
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
            EntornoError::new(
                PROBE_UNAVAILABLE,
                format!("No se puede lanzar la sonda externa: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(EntornoError::new(
            PROBE_UNAVAILABLE,
            format!("La sonda no pudo medir {}", path.display()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        EntornoError::new(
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
            EntornoError::new(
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

/// Decodifica un clip a fotogramas crudos (`rgb24` o `gray`) con
/// FFmpeg: cada fotograma leído es un fotograma contado, nunca el
/// `nb_frames` declarado por el contenedor.
fn decode_frames(
    path: &Path,
    width: u32,
    height: u32,
    pixel_format: &str,
    label: &str,
) -> Result<Vec<Vec<u8>>, EntornoError> {
    if width == 0 || height == 0 {
        return Err(EntornoError::new(
            PROBE_UNAVAILABLE,
            format!(
                "{label} {} no declara una geometría utilizable",
                path.display()
            ),
        ));
    }
    let channels = if pixel_format == "gray" { 1 } else { 3 };
    let frame_bytes = width as usize * height as usize * channels;
    let filter = format!("format={pixel_format}");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-vf",
            &filter,
            "-f",
            "rawvideo",
            "-pix_fmt",
            pixel_format,
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            EntornoError::new(
                DECODER_UNAVAILABLE,
                format!("No se puede lanzar el decodificador externo: {e}"),
            )
        })?;
    let mut stdout = child.stdout.take().expect("stdout del decodificador");
    let mut frames = Vec::new();
    let mut buf = vec![0u8; frame_bytes];
    loop {
        match stdout.read_exact(&mut buf) {
            Ok(()) => frames.push(buf.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                let _ = child.kill();
                return Err(io_err(format!(
                    "Leyendo fotogramas de {label} {}: {e}",
                    path.display()
                )));
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| io_err(format!("Esperando al decodificador: {e}")))?;
    if !status.success() || frames.is_empty() {
        return Err(EntornoError::new(
            DECODER_UNAVAILABLE,
            format!(
                "El decodificador no pudo leer fotogramas de {label} {}",
                path.display()
            ),
        ));
    }
    Ok(frames)
}

/// Mide el material registrado sin tocarlo: huella del contenido,
/// sonda de geometría/tasa y conteo de fotogramas decodificando
/// con el comparador de `recibida` (cada huella es un fotograma).
pub fn measure_material(material: &Material) -> Result<MeasuredMaterial, EntornoError> {
    material.validate()?;
    if !material.path.is_file() {
        return Err(invalid(format!(
            "El material fuente {} no es un fichero",
            material.path.display()
        )));
    }
    let (hash, bytes) = hash_file(&material.path)?;
    let probed = probe_clip(&material.path)?;
    let frames = recibida::frame_fingerprints(&material.path).map_err(from_recibida)?;
    Ok(MeasuredMaterial {
        file_name: file_name(&material.path),
        blake3: hash,
        bytes,
        width: probed.width,
        height: probed.height,
        fps_num: probed.fps_num,
        fps_den: probed.fps_den,
        frames_counted: frames.len() as u32,
        provenance: material.provenance.clone(),
        license: material.license.clone(),
    })
}

/// Medida de una pieza auxiliar durante la composición: sonda,
/// huella y el conteo de los fotogramas ya decodificados.
fn measured_clip(
    path: &Path,
    probed: &Probed,
    frames_counted: u32,
) -> Result<MeasuredClip, EntornoError> {
    let (hash, bytes) = hash_file(path)?;
    Ok(MeasuredClip {
        file_name: file_name(path),
        blake3: hash,
        bytes,
        width: probed.width,
        height: probed.height,
        fps_num: probed.fps_num,
        fps_den: probed.fps_den,
        frames_counted,
    })
}

/// Una fila de la correspondencia temporal declarada por el
/// operador: qué fotograma de cada entrada va con cada fotograma
/// de salida. Sin esta tabla, una tasa distinta no se remuestrea.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrespondenceEntryInput {
    /// Fotograma de salida (empezando en 0).
    pub output_frame: u32,
    /// Fotograma de la fuente que lo compone.
    pub source_frame: u32,
    /// Fotograma de la máscara que lo compone.
    pub mask_frame: u32,
    /// Fotograma del fondo que lo compone.
    pub background_frame: u32,
}

/// Decisión de correspondencia temporal explícita y revisable:
/// quién la declara, por qué, a qué tasa de salida y con qué tabla
/// fotograma a fotograma. Componer sin ella ante tasas distintas
/// se rechaza; con ella, la tabla queda en el informe.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalCorrespondence {
    /// Quién declara la correspondencia; nadie la inventa en silencio.
    pub declared_by: String,
    /// Por qué se acepta esta correspondencia entre tasas.
    pub reason: String,
    /// Numerador de la tasa de salida declarada.
    pub output_fps_num: u32,
    /// Denominador de la tasa de salida declarada.
    pub output_fps_den: u32,
    /// Tabla completa, un índice por fotograma de salida.
    pub entries: Vec<CorrespondenceEntryInput>,
}
impl TemporalCorrespondence {
    fn validate_header(&self) -> Result<(), EntornoError> {
        if self.declared_by.trim().is_empty() {
            return Err(EntornoError::new(
                INVALID_CORRESPONDENCE,
                "La correspondencia temporal exige declared_by",
            ));
        }
        if self.reason.trim().is_empty() {
            return Err(EntornoError::new(
                INVALID_CORRESPONDENCE,
                "La correspondencia temporal exige un motivo (reason)",
            ));
        }
        if self.output_fps_num == 0 || self.output_fps_den == 0 {
            return Err(EntornoError::new(
                INVALID_CORRESPONDENCE,
                "La correspondencia temporal declara una tasa de salida nula",
            ));
        }
        if self.entries.is_empty() {
            return Err(EntornoError::new(
                INVALID_CORRESPONDENCE,
                "La correspondencia temporal no cubre ningún fotograma de salida",
            ));
        }
        Ok(())
    }

    /// Construye la tabla de correspondencia por tiempo más
    /// cercano: el fotograma de salida `i` (en `i`/`output_fps`)
    /// toma de cada entrada el fotograma cuyo instante está más
    /// cerca. La tabla resultante es explícita y revisable: quien
    /// la registra la declara con su nombre y motivo, y componer
    /// sigue exigiendo pasarla —nada se remuestrea sin ella—.
    #[allow(clippy::too_many_arguments)]
    pub fn nearest(
        declared_by: impl Into<String>,
        reason: impl Into<String>,
        output_fps_num: u32,
        output_fps_den: u32,
        output_frames: u32,
        source_num: u32,
        source_den: u32,
        source_frames: u32,
        mask_num: u32,
        mask_den: u32,
        mask_frames: u32,
        background_num: u32,
        background_den: u32,
        background_frames: u32,
    ) -> Result<Self, EntornoError> {
        let rates = [
            ("fuente", source_num, source_den, source_frames),
            ("máscara", mask_num, mask_den, mask_frames),
            ("fondo", background_num, background_den, background_frames),
        ];
        if output_fps_num == 0 || output_fps_den == 0 || output_frames == 0 {
            return Err(EntornoError::new(
                INVALID_CORRESPONDENCE,
                "La correspondencia por tiempo más cercano exige tasa y fotogramas de salida positivos",
            ));
        }
        for (label, num, den, count) in rates {
            if num == 0 || den == 0 || count == 0 {
                return Err(EntornoError::new(
                    INVALID_CORRESPONDENCE,
                    format!(
                        "La correspondencia por tiempo más cercano no puede apuntar a la {label} sin tasa ni fotogramas ({num}/{den} fps, {count} fotogramas)"
                    ),
                ));
            }
        }
        let nearest_index = |output: u32, in_num: u32, in_den: u32, count: u32, label: &str| {
            let time = f64::from(output) * f64::from(output_fps_den) / f64::from(output_fps_num);
            let exact = time * f64::from(in_num) / f64::from(in_den.max(1));
            let index = exact.round();
            if index < 0.0 || index >= f64::from(count) {
                return Err(EntornoError::new(
                    INVALID_CORRESPONDENCE,
                    format!(
                        "La correspondencia por tiempo más cercano desborda la {label}: el fotograma de salida {output} necesitaría su fotograma {} y solo hay {count}",
                        index as i64
                    ),
                ));
            }
            Ok(index as u32)
        };
        let mut entries = Vec::with_capacity(output_frames as usize);
        for output in 0..output_frames {
            entries.push(CorrespondenceEntryInput {
                output_frame: output,
                source_frame: nearest_index(
                    output,
                    source_num,
                    source_den,
                    source_frames,
                    "fuente",
                )?,
                mask_frame: nearest_index(output, mask_num, mask_den, mask_frames, "máscara")?,
                background_frame: nearest_index(
                    output,
                    background_num,
                    background_den,
                    background_frames,
                    "fondo",
                )?,
            });
        }
        let correspondence = Self {
            declared_by: declared_by.into(),
            reason: reason.into(),
            output_fps_num,
            output_fps_den,
            entries,
        };
        correspondence.validate_header()?;
        Ok(correspondence)
    }
}

/// Una fila de la correspondencia aplicada, con los instantes de
/// cada entrada: la sincronía queda con números, no de palabra.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrespondenceEntry {
    /// Fotograma de salida.
    pub output_frame: u32,
    /// Fotograma de la fuente compuesto en esa salida.
    pub source_frame: u32,
    /// Fotograma de la máscara aplicado en esa salida.
    pub mask_frame: u32,
    /// Fotograma del fondo compuesto en esa salida.
    pub background_frame: u32,
    /// Instante de salida, en segundos.
    pub output_time_seconds: f64,
    /// Instante del fotograma de la fuente, en segundos.
    pub source_time_seconds: f64,
    /// Instante del fotograma de la máscara, en segundos.
    pub mask_time_seconds: f64,
    /// Instante del fotograma del fondo, en segundos.
    pub background_time_seconds: f64,
}

/// Correspondencia aplicada en el informe: identidad (sin decisión
/// necesaria) o la tabla declarada por el operador tal cual.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrespondenceRecord {
    /// `identity` si todas las entradas ya venían a la tasa de
    /// salida; `declared` si manda la tabla del operador.
    pub kind: String,
    /// Quién declaró la tabla (`declared`); ausente en identidad.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_by: Option<String>,
    /// Motivo declarado; ausente en identidad.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Tabla fotograma a fotograma aplicada.
    pub entries: Vec<CorrespondenceEntry>,
}

fn seconds(frame: u32, fps_num: u32, fps_den: u32) -> f64 {
    f64::from(frame) * f64::from(fps_den.max(1)) / f64::from(fps_num.max(1))
}

fn invalid_correspondence(message: impl Into<String>) -> EntornoError {
    EntornoError::new(INVALID_CORRESPONDENCE, message)
}

/// Resuelve la correspondencia a aplicar o rechaza nombrando el
/// choque. Sin tabla declarada, cualquier tasa distinta de la de
/// salida se rechaza y los conteos deben cuadrar entre piezas; con
/// tabla, cada índice debe existir, la secuencia no retroceder y
/// ningún instante puede alejarse de su salida más de medio
/// intervalo de su propia tasa (la tabla es «el más cercano» o no
/// es válida).
#[allow(clippy::too_many_arguments)]
fn resolve_correspondence(
    source: &MeasuredMaterial,
    mask: &MeasuredClip,
    background: &MeasuredClip,
    output_fps_num: u32,
    output_fps_den: u32,
    correspondence: Option<&TemporalCorrespondence>,
) -> Result<CorrespondenceRecord, EntornoError> {
    let Some(declared) = correspondence else {
        let mut mismatches: Vec<String> = Vec::new();
        for (label, num, den) in [
            ("la fuente", source.fps_num, source.fps_den),
            ("la máscara", mask.fps_num, mask.fps_den),
            ("el fondo", background.fps_num, background.fps_den),
        ] {
            if !same_rate(num, den, output_fps_num, output_fps_den) {
                mismatches.push(format!(
                    "{label} viene a {} y la salida pedida es {}",
                    rate_text(num, den),
                    rate_text(output_fps_num, output_fps_den)
                ));
            }
        }
        if !mismatches.is_empty() {
            return Err(EntornoError::new(
                TEMPORAL_CORRESPONDENCE_REQUIRED,
                format!(
                    "Sin correspondencia temporal explícita no se remuestrea: {}",
                    mismatches.join("; ")
                ),
            ));
        }
        if mask.frames_counted != source.frames_counted {
            return Err(EntornoError::new(
                MASK_DURATION_MISMATCH,
                format!(
                    "La máscara tiene {} fotogramas y la fuente {}: duraciones distintas",
                    mask.frames_counted, source.frames_counted
                ),
            ));
        }
        if background.frames_counted != source.frames_counted {
            return Err(EntornoError::new(
                BACKGROUND_DURATION_MISMATCH,
                format!(
                    "El fondo tiene {} fotogramas y la fuente {}: duraciones distintas",
                    background.frames_counted, source.frames_counted
                ),
            ));
        }
        let entries = (0..source.frames_counted)
            .map(|i| CorrespondenceEntry {
                output_frame: i,
                source_frame: i,
                mask_frame: i,
                background_frame: i,
                output_time_seconds: seconds(i, output_fps_num, output_fps_den),
                source_time_seconds: seconds(i, source.fps_num, source.fps_den),
                mask_time_seconds: seconds(i, mask.fps_num, mask.fps_den),
                background_time_seconds: seconds(i, background.fps_num, background.fps_den),
            })
            .collect();
        return Ok(CorrespondenceRecord {
            kind: "identity".to_string(),
            declared_by: None,
            reason: None,
            entries,
        });
    };
    declared.validate_header()?;
    if !same_rate(
        declared.output_fps_num,
        declared.output_fps_den,
        output_fps_num,
        output_fps_den,
    ) {
        return Err(invalid_correspondence(format!(
            "La correspondencia declara salida a {} y la pedida es {}",
            rate_text(declared.output_fps_num, declared.output_fps_den),
            rate_text(output_fps_num, output_fps_den)
        )));
    }
    struct CorrespondenceInput {
        label: &'static str,
        fps_num: u32,
        fps_den: u32,
        frames: u32,
        pick: fn(&CorrespondenceEntryInput) -> u32,
    }
    let inputs = [
        CorrespondenceInput {
            label: "fuente",
            fps_num: source.fps_num,
            fps_den: source.fps_den,
            frames: source.frames_counted,
            pick: |e| e.source_frame,
        },
        CorrespondenceInput {
            label: "máscara",
            fps_num: mask.fps_num,
            fps_den: mask.fps_den,
            frames: mask.frames_counted,
            pick: |e| e.mask_frame,
        },
        CorrespondenceInput {
            label: "fondo",
            fps_num: background.fps_num,
            fps_den: background.fps_den,
            frames: background.frames_counted,
            pick: |e| e.background_frame,
        },
    ];
    let mut previous: [Option<u32>; 3] = [None; 3];
    for (position, entry) in declared.entries.iter().enumerate() {
        if entry.output_frame != position as u32 {
            return Err(invalid_correspondence(format!(
                "La correspondencia no es contigua: la fila {position} declara output_frame {}",
                entry.output_frame
            )));
        }
        for (slot, input) in inputs.iter().enumerate() {
            let label = input.label;
            let index = (input.pick)(entry);
            if index >= input.frames {
                return Err(invalid_correspondence(format!(
                    "La correspondencia apunta fuera de la {label}: \
                     output_frame {} pide su fotograma {index} y solo hay {}",
                    entry.output_frame, input.frames
                )));
            }
            if previous[slot].is_some_and(|prev| index < prev) {
                return Err(invalid_correspondence(format!(
                    "La correspondencia retrocede en la {label}: \
                     output_frame {} pide su fotograma {index} tras {}",
                    entry.output_frame,
                    previous[slot].unwrap()
                )));
            }
            previous[slot] = Some(index);
            let error = (seconds(index, input.fps_num, input.fps_den)
                - seconds(entry.output_frame, output_fps_num, output_fps_den))
            .abs();
            let tolerance =
                0.5 * f64::from(input.fps_den.max(1)) / f64::from(input.fps_num.max(1)) + 1e-9;
            if error > tolerance {
                return Err(invalid_correspondence(format!(
                    "La correspondencia aleja la {label} de la salida: \
                     output_frame {} ({} s) toma su fotograma {index} ({} s), \
                     error {error:.6} s sobre la tolerancia de medio intervalo {tolerance:.6} s",
                    entry.output_frame,
                    seconds(entry.output_frame, output_fps_num, output_fps_den),
                    seconds(index, input.fps_num, input.fps_den)
                )));
            }
        }
    }
    let entries = declared
        .entries
        .iter()
        .map(|e| CorrespondenceEntry {
            output_frame: e.output_frame,
            source_frame: e.source_frame,
            mask_frame: e.mask_frame,
            background_frame: e.background_frame,
            output_time_seconds: seconds(e.output_frame, output_fps_num, output_fps_den),
            source_time_seconds: seconds(e.source_frame, source.fps_num, source.fps_den),
            mask_time_seconds: seconds(e.mask_frame, mask.fps_num, mask.fps_den),
            background_time_seconds: seconds(
                e.background_frame,
                background.fps_num,
                background.fps_den,
            ),
        })
        .collect();
    Ok(CorrespondenceRecord {
        kind: "declared".to_string(),
        declared_by: Some(declared.declared_by.clone()),
        reason: Some(declared.reason.clone()),
        entries,
    })
}

/// Comprobación de alineación de contenido aplicada a la máscara.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlignmentCheck {
    /// `alineada` si se midió y cuadró; `no_medible` si el contenido
    /// no se deja medir así (manda geometría+conteo, declarado).
    pub status: String,
    /// Fotogramas con centro medible en fuente y máscara.
    pub frames_measured: u32,
    /// Error medio de centro (px) en el desfase declarado (las
    /// parejas de la correspondencia tal cual).
    pub mean_center_error_px_at_declared_pairing: Option<f64>,
    /// Tolerancia declarada del error medio, en píxeles.
    pub tolerance_px: f64,
    /// Desfase buscado `s` en `mascara[i+s]` que mejor encaja con
    /// `fuente[i]`; 0 cuando la pareja declarada ya es la mejor.
    pub best_shift: i64,
}

fn bbox_of(width: u32, height: u32, inside: impl Fn(usize, usize) -> bool) -> Option<(f64, f64)> {
    let mut min_x = width;
    let mut max_x = 0u32;
    let mut min_y = height;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            if inside(x as usize, y as usize) {
                found = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    found.then(|| {
        (
            (f64::from(min_x) + f64::from(max_x)) / 2.0,
            (f64::from(min_y) + f64::from(max_y)) / 2.0,
        )
    })
}

/// Centro del sujeto detectable: píxeles alejados de la referencia
/// de las cuatro esquinas de la fuente (su fondo en este material).
fn subject_center(frame: &[u8], width: u32, height: u32) -> Option<(f64, f64)> {
    let w = width as usize;
    let h = height as usize;
    let corner = |x: usize, y: usize| -> [u32; 3] {
        let at = (y * w + x) * 3;
        [
            u32::from(frame[at]),
            u32::from(frame[at + 1]),
            u32::from(frame[at + 2]),
        ]
    };
    let corners = [
        corner(0, 0),
        corner(w - 1, 0),
        corner(0, h - 1),
        corner(w - 1, h - 1),
    ];
    let reference: [u32; 3] =
        std::array::from_fn(|c| corners.iter().map(|px| px[c]).sum::<u32>() / 4);
    bbox_of(width, height, |x, y| {
        let at = (y * w + x) * 3;
        let distance: u32 = (0..3)
            .map(|c| u32::from(frame[at + c]).abs_diff(reference[c]))
            .sum();
        distance > SUBJECT_COLOR_DISTANCE_MIN
    })
}

/// Centro de la caja interior (gris >= umbral) de un fotograma de
/// la máscara.
fn mask_center(frame: &[u8], width: u32, height: u32) -> Option<(f64, f64)> {
    let w = width as usize;
    bbox_of(width, height, |x, y| {
        frame[y * w + x] >= MASK_INTERIOR_THRESHOLD
    })
}

/// Error medio de centro para las parejas de la correspondencia
/// desplazando el índice de máscara en `shift`, sobre los
/// fotogramas medibles en ambos lados. `None` si no hay pareja.
fn mean_center_error(
    pairs: &[(u32, u32)],
    source_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    width: u32,
    height: u32,
    shift: i64,
) -> Option<(f64, u32)> {
    let mut total = 0.0f64;
    let mut measured = 0u32;
    for &(source_index, mask_index) in pairs {
        let shifted = i64::from(mask_index) + shift;
        if shifted < 0 || shifted as usize >= mask_frames.len() {
            continue;
        }
        let Some(subject) = subject_center(&source_frames[source_index as usize], width, height)
        else {
            continue;
        };
        let Some(mask) = mask_center(&mask_frames[shifted as usize], width, height) else {
            continue;
        };
        total += ((subject.0 - mask.0).powi(2) + (subject.1 - mask.1).powi(2)).sqrt();
        measured += 1;
    }
    (measured > 0).then(|| (total / f64::from(measured), measured))
}

/// Comprueba la alineación temporal de la máscara por contenido.
/// Si el desfase declarado no cuadra pero otro desplazamiento
/// buscado sí (o ninguno cuadra), rechaza nombrando el desfase
/// medido. Si el contenido no es medible en ningún fotograma, lo
/// declara y no inventa un veredicto.
fn check_mask_alignment(
    record: &CorrespondenceRecord,
    source_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    width: u32,
    height: u32,
) -> Result<AlignmentCheck, EntornoError> {
    let pairs: Vec<(u32, u32)> = record
        .entries
        .iter()
        .map(|e| (e.source_frame, e.mask_frame))
        .collect();
    let Some((error_zero, measured)) =
        mean_center_error(&pairs, source_frames, mask_frames, width, height, 0)
    else {
        return Ok(AlignmentCheck {
            status: "no_medible".to_string(),
            frames_measured: 0,
            mean_center_error_px_at_declared_pairing: None,
            tolerance_px: ALIGNMENT_CENTER_TOLERANCE_PX,
            best_shift: 0,
        });
    };
    if error_zero <= ALIGNMENT_CENTER_TOLERANCE_PX {
        return Ok(AlignmentCheck {
            status: "alineada".to_string(),
            frames_measured: measured,
            mean_center_error_px_at_declared_pairing: Some(error_zero),
            tolerance_px: ALIGNMENT_CENTER_TOLERANCE_PX,
            best_shift: 0,
        });
    }
    let mut best: Option<(f64, i64)> = None;
    for shift in -ALIGNMENT_SHIFT_MAX..=ALIGNMENT_SHIFT_MAX {
        if shift == 0 {
            continue;
        }
        if let Some((error, _)) =
            mean_center_error(&pairs, source_frames, mask_frames, width, height, shift)
            && best.is_none_or(|(best_error, _)| error < best_error)
        {
            best = Some((error, shift));
        }
    }
    let (best_error, best_shift) = best.unwrap_or((f64::INFINITY, 0));
    let pairing = if best_shift < 0 {
        format!(
            "mascara[i{best_shift}] encaja con fuente[i]; es decir, el contenido de mascara[i] corresponde a fuente[i+{}]",
            -best_shift
        )
    } else if best_shift > 0 {
        format!(
            "mascara[i+{best_shift}] encaja con fuente[i]; es decir, el contenido de mascara[i] corresponde a fuente[i-{best_shift}]"
        )
    } else {
        "ningún desplazamiento buscado encaja mejor que el declarado".to_string()
    };
    Err(EntornoError::new(
        MASK_MISALIGNED,
        format!(
            "La máscara está desalineada respecto a la fuente: error medio de centro \
             en la pareja declarada {error_zero:.2} px (tolerancia declarada \
             {ALIGNMENT_CENTER_TOLERANCE_PX:.2} px, {measured} fotogramas medibles); \
             mejor desfase buscado s={best_shift} con error {best_error:.2} px ({pairing})"
        ),
    ))
}

/// Comparación por regiones de unos fotogramas candidatos contra
/// la fuente y el fondo que manda la correspondencia: interior
/// (máscara opaca) frente a la fuente y exterior frente a ambas.
#[derive(Clone, Debug, Default)]
struct RegionStats {
    interior_pixels: u64,
    interior_not_source: u64,
    interior_abs_sum_vs_source: u64,
    interior_max_abs_vs_source: u32,
    exterior_pixels: u64,
    exterior_not_source: u64,
    exterior_abs_sum_vs_source: u64,
    exterior_not_background: u64,
    exterior_abs_sum_vs_background: u64,
}

fn region_stats(
    candidate: &[Vec<u8>],
    source_frames: &[Vec<u8>],
    background_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    record: &CorrespondenceRecord,
) -> RegionStats {
    let mut stats = RegionStats::default();
    for (position, entry) in record.entries.iter().enumerate() {
        let candidate_frame = &candidate[position];
        let source_frame = &source_frames[entry.source_frame as usize];
        let background_frame = &background_frames[entry.background_frame as usize];
        let mask_frame = &mask_frames[entry.mask_frame as usize];
        for (pixel, &mask_value) in mask_frame.iter().enumerate() {
            let at = pixel * 3;
            let cand = [
                candidate_frame[at],
                candidate_frame[at + 1],
                candidate_frame[at + 2],
            ];
            let differs = |other: &[u8]| {
                let mut sum = 0u64;
                let mut max = 0u32;
                let mut any = false;
                for c in 0..3 {
                    let diff = u32::from(cand[c].abs_diff(other[at + c]));
                    sum += u64::from(diff);
                    max = max.max(diff);
                    any |= diff != 0;
                }
                (any, sum, max)
            };
            if mask_value >= MASK_INTERIOR_THRESHOLD {
                stats.interior_pixels += 1;
                let (any, sum, max) = differs(source_frame);
                if any {
                    stats.interior_not_source += 1;
                }
                stats.interior_abs_sum_vs_source += sum;
                stats.interior_max_abs_vs_source = stats.interior_max_abs_vs_source.max(max);
            } else {
                stats.exterior_pixels += 1;
                let (any_source, sum_source, _) = differs(source_frame);
                if any_source {
                    stats.exterior_not_source += 1;
                }
                stats.exterior_abs_sum_vs_source += sum_source;
                let (any_background, sum_background, _) = differs(background_frame);
                if any_background {
                    stats.exterior_not_background += 1;
                }
                stats.exterior_abs_sum_vs_background += sum_background;
            }
        }
    }
    stats
}

fn mae(abs_sum: u64, pixels: u64) -> f64 {
    if pixels == 0 {
        0.0
    } else {
        abs_sum as f64 / (pixels as f64 * 3.0)
    }
}

/// Verificación de la composición con números: interior exacto
/// antes de compresión y tras decodificar la salida; exterior
/// cambiado respecto a la fuente y fiel al fondo nuevo tras
/// decodificar; conteo de salida y alineación de la máscara.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    /// Fotogramas de salida contados decodificando el resultado.
    pub frames_output_counted: u32,
    /// Píxeles interiores comparados (suma de las tres canales
    /// aparte en los MAE: media por canal sobre esos píxeles).
    pub interior_pixels_compared: u64,
    /// Interior exacto antes de compresión (compuesto en memoria
    /// frente a la fuente decodificada).
    pub interior_exact_before_compression: bool,
    /// Píxeles interiores distintos de la fuente antes de comprimir.
    pub interior_pixels_differing_before_compression: u64,
    /// Interior exacto tras decodificar la salida codificada.
    pub interior_exact_after_decode: bool,
    /// Píxeles interiores distintos de la fuente tras decodificar.
    pub interior_pixels_differing_after_decode: u64,
    /// MAE por canal del interior tras decodificar (0..255).
    pub interior_mae_after_decode: f64,
    /// Diferencia máxima por canal del interior tras decodificar.
    pub interior_max_abs_channel_diff_after_decode: u32,
    /// Píxeles exteriores comparados.
    pub exterior_pixels_compared: u64,
    /// Exterior distinto de la fuente tras decodificar: el fondo
    /// cambió de verdad (cuenta completa en el material sintético).
    pub exterior_pixels_differing_from_source_after_decode: u64,
    /// MAE por canal del exterior frente a la fuente tras decodificar.
    pub exterior_mae_vs_source_after_decode: f64,
    /// Exterior fiel al fondo nuevo tras decodificar.
    pub exterior_exact_vs_background_after_decode: bool,
    /// Píxeles exteriores distintos del fondo nuevo tras decodificar.
    pub exterior_pixels_differing_from_background_after_decode: u64,
    /// MAE por canal del exterior frente al fondo tras decodificar.
    pub exterior_mae_vs_background_after_decode: f64,
    /// Hubo cambio de fondo medible (algún píxel exterior difiere).
    pub background_changed: bool,
    /// Comprobación de alineación de contenido de la máscara.
    pub alignment: AlignmentCheck,
}

/// Informe de la composición local: cita siempre procedencia y
/// licencia del material fuente, la correspondencia aplicada con
/// sus números y la verificación por regiones. El artefacto es
/// interno (`composicion_local_interna`): salir al exterior exige
/// la operación de exportación y su permiso.
#[derive(Clone, Debug, Serialize)]
pub struct CompositionReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Clasificación del artefacto: siempre interna en local.
    pub classification: &'static str,
    /// Si la licencia del material autoriza el uso externo (la
    /// composición local existe igual, marcada interna).
    pub external_export_authorized: bool,
    /// Material fuente medido, con procedencia y licencia.
    pub source: MeasuredMaterial,
    /// Huella Blake3 de la fuente antes de componer.
    pub source_blake3_before: String,
    /// Huella Blake3 de la fuente después de componer.
    pub source_blake3_after: String,
    /// El original quedó intacto (huellas idénticas).
    pub original_intact: bool,
    /// Máscara proporcionada medida.
    pub mask: MeasuredClip,
    /// Fondo nuevo medido.
    pub background: MeasuredClip,
    /// Ancho de la composición en píxeles.
    pub width: u32,
    /// Alto de la composición en píxeles.
    pub height: u32,
    /// Numerador de la tasa de salida.
    pub output_fps_num: u32,
    /// Denominador de la tasa de salida.
    pub output_fps_den: u32,
    /// Códec de la salida codificada sin pérdida (`h264` RGB).
    pub output_codec_name: String,
    /// Solo el nombre del clip compuesto publicado.
    pub output_file_name: String,
    /// Huella Blake3 del clip compuesto publicado.
    pub output_blake3: String,
    /// Solo el nombre del informe lateral publicado junto al clip.
    pub sidecar_file_name: String,
    /// Correspondencia fotograma a fotograma aplicada.
    pub correspondence: CorrespondenceRecord,
    /// Verificación por regiones con conteos y MAE.
    pub verification: Verification,
    /// Ruta del clip compuesto para la operación de exportación;
    /// no sale en el JSON (sin rutas de máquina en informes).
    #[serde(skip)]
    pub output_path: PathBuf,
}

/// Informe lateral de la composición: `<destino>.entorno.json`.
fn composition_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.entorno.json")),
        None => dest.with_extension("entorno.json"),
    }
}

/// Informe lateral de la exportación: `<destino>.entorno-export.json`.
fn export_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.entorno-export.json")),
        None => dest.with_extension("entorno-export.json"),
    }
}

/// Copia a un destino nuevo con `create_new`: un destino que
/// aparezca entre la comprobación y la copia tampoco se pisa.
fn copy_create_new(src: &Path, dest: &Path) -> Result<(), EntornoError> {
    let mut input = fs::File::open(src).map_err(|e| {
        io_err(format!(
            "No se puede leer {} para copiarlo: {e}",
            src.display()
        ))
    })?;
    let mut out = fs::File::create_new(dest).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            EntornoError::new(
                DESTINATION_EXISTS,
                format!("El destino {} ya existe y no se toca", dest.display()),
            )
        } else {
            io_err(format!("Creando {}: {e}", dest.display()))
        }
    })?;
    std::io::copy(&mut input, &mut out)
        .map_err(|e| io_err(format!("Escribiendo {}: {e}", dest.display())))?;
    Ok(())
}

/// Publica un informe JSON en destino nuevo (`create_new`); si
/// falla a mitad, retira el fichero parcial para no dejar un
/// informe roto ocupando el nombre.
fn write_json_create_new(path: &Path, value: &impl Serialize) -> Result<(), EntornoError> {
    let mut out = fs::File::create_new(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            EntornoError::new(
                DESTINATION_EXISTS,
                format!("El informe {} ya existe y no se toca", path.display()),
            )
        } else {
            io_err(format!("Creando {}: {e}", path.display()))
        }
    })?;
    let written = serde_json::to_writer_pretty(&mut out, value)
        .and_then(|()| out.write_all(b"\n").map_err(serde_json::Error::io))
        .map_err(|e| io_err(format!("Escribiendo {}: {e}", path.display())));
    if written.is_err() {
        let _ = fs::remove_file(path);
    }
    written
}

/// Codifica fotogramas crudos RGB a un MP4 sin pérdida
/// (`libx264rgb`, qp 0): decodificarlo reproduce los píxeles
/// compuestos tal cual, sin deriva que declarar.
#[allow(clippy::too_many_arguments)]
fn encode_rgb_frames(
    frames: &[Vec<u8>],
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    dest: &Path,
) -> Result<(), EntornoError> {
    let rate = format!("{fps_num}/{}", fps_den.max(1));
    let size = format!("{width}x{height}");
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
            &size,
            "-framerate",
            &rate,
            "-i",
            "-",
            "-c:v",
            "libx264rgb",
            "-qp",
            "0",
            "-pix_fmt",
            "gbrp",
            "-r",
            &rate,
        ])
        .arg(dest)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            EntornoError::new(
                DECODER_UNAVAILABLE,
                format!("No se puede lanzar el codificador externo: {e}"),
            )
        })?;
    {
        let mut stdin = child.stdin.take().expect("stdin del codificador");
        for frame in frames {
            if let Err(e) = stdin.write_all(frame) {
                let _ = child.kill();
                return Err(EntornoError::new(
                    ENCODER_FAILED,
                    format!("El codificador cerró su entrada antes de tiempo: {e}"),
                ));
            }
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| io_err(format!("Esperando al codificador externo: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        return Err(EntornoError::new(
            ENCODER_FAILED,
            format!(
                "El codificador sin pérdida falló: {}",
                tail.iter().rev().cloned().collect::<Vec<_>>().join(" | ")
            ),
        ));
    }
    Ok(())
}

/// Codifica lo compuesto, lo reverifica decodificándolo y solo
/// entonces publica clip e informe en destinos nuevos. El temporal
/// vive junto al destino y lo retira quien llama siempre.
#[allow(clippy::too_many_arguments)]
fn encode_verify_publish(
    composed: &[Vec<u8>],
    before: &RegionStats,
    source_path: &Path,
    source_before: &str,
    source_measured: MeasuredMaterial,
    mask_measured: MeasuredClip,
    background_measured: MeasuredClip,
    source_frames: &[Vec<u8>],
    background_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    record: CorrespondenceRecord,
    alignment: AlignmentCheck,
    dest: &Path,
    sidecar_path: &Path,
    output_fps_num: u32,
    output_fps_den: u32,
    tmp_clip: &Path,
) -> Result<CompositionReport, EntornoError> {
    if before.interior_not_source != 0 {
        return Err(EntornoError::new(
            INTERIOR_NOT_PRESERVED,
            format!(
                "La composición en memoria ya difiere de la fuente en {} píxeles interiores",
                before.interior_not_source
            ),
        ));
    }
    encode_rgb_frames(
        composed,
        source_measured.width,
        source_measured.height,
        output_fps_num,
        output_fps_den.max(1),
        tmp_clip,
    )?;
    let probed = probe_clip(tmp_clip)?;
    if probed.width != source_measured.width
        || probed.height != source_measured.height
        || !same_rate(
            probed.fps_num,
            probed.fps_den,
            output_fps_num,
            output_fps_den,
        )
    {
        return Err(EntornoError::new(
            ENCODER_FAILED,
            format!(
                "La salida codificada no cuadra con lo compuesto: {}x{} a {} frente a {}x{} a {}",
                probed.width,
                probed.height,
                rate_text(probed.fps_num, probed.fps_den),
                source_measured.width,
                source_measured.height,
                rate_text(output_fps_num, output_fps_den)
            ),
        ));
    }
    let decoded = decode_frames(tmp_clip, probed.width, probed.height, "rgb24", "la salida")?;
    if decoded.len() != record.entries.len() {
        return Err(EntornoError::new(
            ENCODER_FAILED,
            format!(
                "La salida codificada tiene {} fotogramas y la correspondencia {}",
                decoded.len(),
                record.entries.len()
            ),
        ));
    }
    let after = region_stats(
        &decoded,
        source_frames,
        background_frames,
        mask_frames,
        &record,
    );
    if after.interior_not_source != 0 {
        return Err(EntornoError::new(
            INTERIOR_NOT_PRESERVED,
            format!(
                "Tras decodificar la salida, {} píxeles interiores difieren de la fuente \
                 (MAE por canal {:.6}, máximo {}): la codificación sin pérdida declarada no se cumplió",
                after.interior_not_source,
                mae(after.interior_abs_sum_vs_source, after.interior_pixels),
                after.interior_max_abs_vs_source
            ),
        ));
    }
    if after.exterior_not_background != 0 {
        return Err(EntornoError::new(
            ENCODER_FAILED,
            format!(
                "Tras decodificar la salida, {} píxeles exteriores difieren del fondo nuevo \
                 (MAE por canal {:.6}): la codificación sin pérdida declarada no se cumplió",
                after.exterior_not_background,
                mae(after.exterior_abs_sum_vs_background, after.exterior_pixels)
            ),
        ));
    }
    let (source_after, _) = hash_file(source_path)?;
    if source_after != source_before {
        return Err(EntornoError::new(
            HASH_MISMATCH,
            "La fuente cambió durante la composición: su huella final no coincide con la inicial",
        ));
    }
    let (output_blake3, _) = hash_file(tmp_clip)?;
    let report = CompositionReport {
        schema: COMPOSITION_SCHEMA,
        classification: LOCAL_CLASSIFICATION,
        external_export_authorized: source_measured.external_authorized(),
        source: source_measured,
        source_blake3_before: source_before.to_string(),
        source_blake3_after: source_after.clone(),
        original_intact: source_after == source_before,
        mask: mask_measured,
        background: background_measured,
        width: probed.width,
        height: probed.height,
        output_fps_num,
        output_fps_den: output_fps_den.max(1),
        output_codec_name: probed.codec_name.clone(),
        output_file_name: file_name(dest),
        output_blake3,
        sidecar_file_name: file_name(sidecar_path),
        correspondence: record,
        verification: Verification {
            frames_output_counted: decoded.len() as u32,
            interior_pixels_compared: after.interior_pixels,
            interior_exact_before_compression: before.interior_not_source == 0,
            interior_pixels_differing_before_compression: before.interior_not_source,
            interior_exact_after_decode: after.interior_not_source == 0,
            interior_pixels_differing_after_decode: after.interior_not_source,
            interior_mae_after_decode: mae(after.interior_abs_sum_vs_source, after.interior_pixels),
            interior_max_abs_channel_diff_after_decode: after.interior_max_abs_vs_source,
            exterior_pixels_compared: after.exterior_pixels,
            exterior_pixels_differing_from_source_after_decode: after.exterior_not_source,
            exterior_mae_vs_source_after_decode: mae(
                after.exterior_abs_sum_vs_source,
                after.exterior_pixels,
            ),
            exterior_exact_vs_background_after_decode: after.exterior_not_background == 0,
            exterior_pixels_differing_from_background_after_decode: after.exterior_not_background,
            exterior_mae_vs_background_after_decode: mae(
                after.exterior_abs_sum_vs_background,
                after.exterior_pixels,
            ),
            background_changed: after.exterior_not_source > 0,
            alignment,
        },
        output_path: dest.to_path_buf(),
    };
    copy_create_new(tmp_clip, dest)?;
    if let Err(e) = write_json_create_new(sidecar_path, &report) {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    Ok(report)
}

impl MeasuredMaterial {
    fn external_authorized(&self) -> bool {
        self.license.as_ref().is_some_and(|l| l.permite_uso_externo)
    }
}

/// Compone en local conservando el interior opaco de la fuente
/// (definido por la máscara proporcionada) sobre un fondo nuevo.
/// Lee fuente, máscara y fondo; nunca los escribe. Publica el clip
/// compuesto y su informe en destinos nuevos, verificados antes de
/// publicar (interior exacto antes de compresión y tras
/// decodificar, exterior fiel al fondo, conteo y sincronía según
/// la correspondencia). Todo rechazo nombra qué choca contra qué y
/// no deja fichero de salida.
pub fn compose(
    source: &Material,
    mask_path: &Path,
    background_path: &Path,
    dest: &Path,
    output_fps_num: u32,
    output_fps_den: u32,
    correspondence: Option<&TemporalCorrespondence>,
) -> Result<CompositionReport, EntornoError> {
    source.validate()?;
    if output_fps_num == 0 || output_fps_den == 0 {
        return Err(invalid("La tasa de salida debe ser positiva"));
    }
    if dest.exists() {
        return Err(EntornoError::new(
            DESTINATION_EXISTS,
            format!("El destino {} ya existe y no se toca", dest.display()),
        ));
    }
    let sidecar_path = composition_path_for(dest);
    if sidecar_path.exists() {
        return Err(EntornoError::new(
            DESTINATION_EXISTS,
            format!(
                "El informe {} ya existe y no se toca",
                sidecar_path.display()
            ),
        ));
    }
    for (label, path) in [
        ("La fuente", source.path.as_path()),
        ("La máscara", mask_path),
        ("El fondo", background_path),
    ] {
        if !path.is_file() {
            return Err(invalid(format!(
                "{label} {} no es un fichero",
                path.display()
            )));
        }
    }
    let (source_before, source_bytes) = hash_file(&source.path)?;
    let source_probed = probe_clip(&source.path)?;
    let (width, height) = (source_probed.width, source_probed.height);
    let source_frames = decode_frames(&source.path, width, height, "rgb24", "la fuente")?;
    let source_measured = MeasuredMaterial {
        file_name: file_name(&source.path),
        blake3: source_before.clone(),
        bytes: source_bytes,
        width,
        height,
        fps_num: source_probed.fps_num,
        fps_den: source_probed.fps_den,
        frames_counted: source_frames.len() as u32,
        provenance: source.provenance.clone(),
        license: source.license.clone(),
    };
    let mask_probed = probe_clip(mask_path)?;
    if mask_probed.width != width || mask_probed.height != height {
        return Err(EntornoError::new(
            MASK_GEOMETRY_MISMATCH,
            format!(
                "La máscara mide {}x{} y la fuente {}x{}: geometrías distintas",
                mask_probed.width, mask_probed.height, width, height
            ),
        ));
    }
    let mask_frames = decode_frames(mask_path, width, height, "gray", "la máscara")?;
    let mask_measured = measured_clip(mask_path, &mask_probed, mask_frames.len() as u32)?;
    let background_probed = probe_clip(background_path)?;
    if background_probed.width != width || background_probed.height != height {
        return Err(EntornoError::new(
            BACKGROUND_GEOMETRY_MISMATCH,
            format!(
                "El fondo mide {}x{} y la fuente {}x{}: geometrías distintas",
                background_probed.width, background_probed.height, width, height
            ),
        ));
    }
    let background_frames = decode_frames(background_path, width, height, "rgb24", "el fondo")?;
    let background_measured = measured_clip(
        background_path,
        &background_probed,
        background_frames.len() as u32,
    )?;
    let record = resolve_correspondence(
        &source_measured,
        &mask_measured,
        &background_measured,
        output_fps_num,
        output_fps_den,
        correspondence,
    )?;
    let alignment = check_mask_alignment(&record, &source_frames, &mask_frames, width, height)?;
    // Composición en memoria, píxel a píxel: interior opaco de la
    // fuente, exterior del fondo. Exacta antes de compresión por
    // construcción; la verificación de abajo la mide igual.
    let mut composed: Vec<Vec<u8>> = Vec::with_capacity(record.entries.len());
    for entry in &record.entries {
        let source_frame = &source_frames[entry.source_frame as usize];
        let background_frame = &background_frames[entry.background_frame as usize];
        let mask_frame = &mask_frames[entry.mask_frame as usize];
        let mut out = vec![0u8; source_frame.len()];
        for (pixel, &mask_value) in mask_frame.iter().enumerate() {
            let chosen = if mask_value >= MASK_INTERIOR_THRESHOLD {
                source_frame
            } else {
                background_frame
            };
            let at = pixel * 3;
            out[at..at + 3].copy_from_slice(&chosen[at..at + 3]);
        }
        composed.push(out);
    }
    let before = region_stats(
        &composed,
        &source_frames,
        &background_frames,
        &mask_frames,
        &record,
    );
    let dest_dir = dest
        .parent()
        .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    let mut tmp_dir: Option<PathBuf> = None;
    for i in 0..1000u32 {
        let candidate = dest_dir.join(format!(".entorno-tmp-{}-{i}", std::process::id()));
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
    let tmp_clip = tmp_dir.join("compuesto.mp4");
    let outcome = encode_verify_publish(
        &composed,
        &before,
        &source.path,
        &source_before,
        source_measured,
        mask_measured,
        background_measured,
        &source_frames,
        &background_frames,
        &mask_frames,
        record,
        alignment,
        dest,
        &sidecar_path,
        output_fps_num,
        output_fps_den,
        &tmp_clip,
    );
    let _ = fs::remove_dir_all(&tmp_dir);
    outcome
}

/// Informe de la exportación para uso externo: cita procedencia y
/// licencia del material fuente tal cual quedaron registradas en
/// la composición, con las huellas del compuesto y de la copia.
#[derive(Clone, Debug, Serialize)]
pub struct ExternalExportReport {
    /// Identificador del esquema del informe.
    pub schema: &'static str,
    /// Clasificación del artefacto: exportación externa.
    pub classification: &'static str,
    /// Solo el nombre del fichero fuente del material.
    pub source_file_name: String,
    /// Procedencia declarada del material.
    pub provenance: Provenance,
    /// Licencia registrada que autoriza esta exportación.
    pub license: License,
    /// Solo el nombre del clip compuesto en local.
    pub composition_file_name: String,
    /// Huella Blake3 del clip compuesto exportado.
    pub composition_blake3: String,
    /// Solo el nombre del fichero exportado.
    pub exported_file_name: String,
    /// Huella Blake3 del fichero exportado (la misma copia).
    pub exported_blake3: String,
    /// Fotogramas contados decodificando la copia exportada.
    pub frames_counted: u32,
    /// Ancho del material exportado en píxeles.
    pub width: u32,
    /// Alto del material exportado en píxeles.
    pub height: u32,
    /// Numerador de la tasa del material exportado.
    pub fps_num: u32,
    /// Denominador de la tasa del material exportado.
    pub fps_den: u32,
    /// Solo el nombre del informe lateral publicado.
    pub sidecar_file_name: String,
}

/// Exporta el compuesto para uso externo si la licencia registrada
/// del material lo autoriza. Sin licencia, o con permiso solo
/// local, se niega con motivo y sin crear ningún fichero. Con
/// autorización, verifica la huella del compuesto, copia a un
/// destino nuevo (`create_new`), cuenta los fotogramas de la copia
/// con el método de `recibida` y publica el informe citando
/// procedencia y licencia.
pub fn export_for_external_use(
    report: &CompositionReport,
    dest: &Path,
) -> Result<ExternalExportReport, EntornoError> {
    let Some(license) = &report.source.license else {
        return Err(EntornoError::new(
            EXTERNAL_EXPORT_NOT_AUTHORIZED,
            format!(
                "La fuente {} no tiene licencia/autorización registrada: \
                 la exportación para uso externo está deshabilitada; \
                 la composición queda solo para uso local interno",
                report.source.file_name
            ),
        ));
    };
    if !license.permite_uso_externo {
        return Err(EntornoError::new(
            EXTERNAL_EXPORT_NOT_AUTHORIZED,
            format!(
                "La licencia registrada de la fuente {} («{}», declarada por {}) \
                 no autoriza el uso externo: la exportación está deshabilitada; \
                 la composición queda solo para uso local interno",
                report.source.file_name, license.license, license.declared_by
            ),
        ));
    }
    if dest.exists() {
        return Err(EntornoError::new(
            DESTINATION_EXISTS,
            format!("El destino {} ya existe y no se toca", dest.display()),
        ));
    }
    let sidecar_path = export_path_for(dest);
    if sidecar_path.exists() {
        return Err(EntornoError::new(
            DESTINATION_EXISTS,
            format!(
                "El informe {} ya existe y no se toca",
                sidecar_path.display()
            ),
        ));
    }
    if !report.output_path.is_file() {
        return Err(invalid(format!(
            "El compuesto {} no es un fichero: no hay nada que exportar",
            report.output_path.display()
        )));
    }
    let (composition_hash, _) = hash_file(&report.output_path)?;
    if composition_hash != report.output_blake3 {
        return Err(EntornoError::new(
            HASH_MISMATCH,
            format!(
                "El compuesto {} ya no coincide con la huella de su informe ({})",
                report.output_file_name, report.output_blake3
            ),
        ));
    }
    copy_create_new(&report.output_path, dest)?;
    let rollback = |e: EntornoError| {
        let _ = fs::remove_file(dest);
        e
    };
    let (exported_blake3, _) = hash_file(dest).map_err(rollback)?;
    if exported_blake3 != report.output_blake3 {
        return Err(rollback(EntornoError::new(
            HASH_MISMATCH,
            "La copia exportada no coincide con la huella del compuesto",
        )));
    }
    let counted = recibida::frame_fingerprints(dest)
        .map_err(|e| rollback(from_recibida(e)))?
        .len() as u32;
    if counted != report.verification.frames_output_counted {
        return Err(rollback(EntornoError::new(
            ENCODER_FAILED,
            format!(
                "La copia exportada tiene {counted} fotogramas y el compuesto {}",
                report.verification.frames_output_counted
            ),
        )));
    }
    let exported = ExternalExportReport {
        schema: EXPORT_SCHEMA,
        classification: EXTERNAL_CLASSIFICATION,
        source_file_name: report.source.file_name.clone(),
        provenance: report.source.provenance.clone(),
        license: license.clone(),
        composition_file_name: report.output_file_name.clone(),
        composition_blake3: report.output_blake3.clone(),
        exported_file_name: file_name(dest),
        exported_blake3,
        frames_counted: counted,
        width: report.width,
        height: report.height,
        fps_num: report.output_fps_num,
        fps_den: report.output_fps_den,
        sidecar_file_name: file_name(&sidecar_path),
    };
    if let Err(e) = write_json_create_new(&sidecar_path, &exported) {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    Ok(exported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// Temporal de pruebas dentro del worktree (bajo `target/`,
    /// ignorado por git): `/tmp` no se toca y al cerrar el ámbito
    /// la carpeta se borra siempre, también si una aserción falla.
    struct TestDir {
        path: PathBuf,
    }
    impl TestDir {
        fn new(name: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("sai030-{name}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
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

    const W: u32 = 192;
    const H: u32 = 96;
    const SUBJ_W: u32 = 48;
    const SUBJ_H: u32 = 36;
    const SUBJ_Y: u32 = 30;

    /// X del rectángulo sujeto en su propio fotograma `index`:
    /// se desplaza 1 px por fotograma, así un desfase de máscara se
    /// lee como píxeles de centro.
    fn subj_x(index: usize) -> u32 {
        8 + index as u32
    }

    /// Fuente sintética: fondo gris uniforme y un rectángulo sujeto
    /// con patrón propio en movimiento sobre él.
    fn source_frame(index: usize) -> Vec<u8> {
        let mut frame = vec![0u8; (W * H * 3) as usize];
        for y in 0..H {
            for x in 0..W {
                let at = ((y * W + x) * 3) as usize;
                if (subj_x(index)..subj_x(index) + SUBJ_W).contains(&x)
                    && (SUBJ_Y..SUBJ_Y + SUBJ_H).contains(&y)
                {
                    frame[at] = (200 + (x + index as u32) % 30) as u8;
                    frame[at + 1] = (70 + (2 * y + index as u32) % 40) as u8;
                    frame[at + 2] = (50 + (x + y) % 30) as u8;
                } else {
                    frame[at] = 32;
                    frame[at + 1] = 32;
                    frame[at + 2] = 32;
                }
            }
        }
        frame
    }

    fn source_frames(count: usize) -> Vec<Vec<u8>> {
        (0..count).map(source_frame).collect()
    }

    /// Máscara proporcionada: blanco exacto sobre el sujeto (con
    /// el desplazamiento `shift` si se pide), negro fuera.
    fn mask_frame(index: usize, shift: i64, count: usize) -> Vec<u8> {
        let effective = (index as i64 + shift).clamp(0, count.saturating_sub(1) as i64) as usize;
        let mut frame = vec![0u8; (W * H * 3) as usize];
        for y in SUBJ_Y..SUBJ_Y + SUBJ_H {
            for x in subj_x(effective)..subj_x(effective) + SUBJ_W {
                let at = ((y * W + x) * 3) as usize;
                frame[at] = 255;
                frame[at + 1] = 255;
                frame[at + 2] = 255;
            }
        }
        frame
    }

    fn mask_frames(count: usize, shift: i64) -> Vec<Vec<u8>> {
        (0..count).map(|i| mask_frame(i, shift, count)).collect()
    }

    /// Fondo nuevo: azul verdoso con variación por píxel y tiempo,
    /// distinto de la fuente en todos los píxeles exteriores.
    fn background_frame(index: usize) -> Vec<u8> {
        let mut frame = vec![0u8; (W * H * 3) as usize];
        for y in 0..H {
            for x in 0..W {
                let at = ((y * W + x) * 3) as usize;
                frame[at] = (30 + x % 20) as u8;
                frame[at + 1] = (140 + (x + index as u32) % 30) as u8;
                frame[at + 2] = (200 + y % 20) as u8;
            }
        }
        frame
    }

    fn background_frames(count: usize) -> Vec<Vec<u8>> {
        (0..count).map(background_frame).collect()
    }

    /// Escribe fotogramas RGB como MP4 sin pérdida con FFmpeg real.
    fn write_video(path: &Path, frames: &[Vec<u8>], width: u32, height: u32, fps: u32) {
        let rate = fps.to_string();
        let size = format!("{width}x{height}");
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
                &size,
                "-r",
                &rate,
                "-i",
                "-",
                "-c:v",
                "libx264rgb",
                "-qp",
                "0",
                "-pix_fmt",
                "gbrp",
                "-r",
                &rate,
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            for frame in frames {
                stdin.write_all(frame).unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "ffmpeg escribiendo {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn hash_of(path: &Path) -> String {
        hash_file(path).unwrap().0
    }

    fn read_json(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn license_local() -> License {
        License {
            license: "sintetico-propio; solo uso local".to_string(),
            permite_uso_externo: false,
            declared_by: "prueba-sai030".to_string(),
        }
    }

    fn license_external() -> License {
        License {
            license: "sintetico-propio; uso externo permitido".to_string(),
            permite_uso_externo: true,
            declared_by: "prueba-sai030".to_string(),
        }
    }

    fn material(path: &Path, license: Option<License>) -> Material {
        Material::new(
            path,
            Provenance {
                origin: "sintetico-propio-sai030".to_string(),
                declared_by: "prueba-sai030".to_string(),
            },
            license,
        )
        .unwrap()
    }

    /// Oráculo independiente del informe: decodifica la salida y
    /// la compara píxel a píxel contra los arrays generados por la
    /// prueba (interior contra la fuente generada, exterior contra
    /// el fondo generado), con el índice que manda la tabla.
    fn assert_output_pixels(
        dest: &Path,
        source: &[Vec<u8>],
        background: &[Vec<u8>],
        mapping: &[usize],
    ) {
        let decoded = decode_frames(dest, W, H, "rgb24", "la salida (prueba)").unwrap();
        assert_eq!(
            decoded.len(),
            mapping.len(),
            "conteo de salida decodificado"
        );
        for (position, &source_index) in mapping.iter().enumerate() {
            for y in 0..H {
                for x in 0..W {
                    let at = ((y * W + x) * 3) as usize;
                    let interior = (subj_x(source_index)..subj_x(source_index) + SUBJ_W)
                        .contains(&x)
                        && (SUBJ_Y..SUBJ_Y + SUBJ_H).contains(&y);
                    let expected = if interior {
                        &source[source_index][at..at + 3]
                    } else {
                        &background[source_index][at..at + 3]
                    };
                    assert_eq!(
                        &decoded[position][at..at + 3],
                        expected,
                        "salida F{position} píxel ({x},{y}) interior={interior}"
                    );
                }
            }
        }
    }

    /// AC1+AC3 felices: 72 fotogramas a 24 fps con sincronía
    /// identidad, interior opaco exacto antes de compresión y tras
    /// decodificar la salida sin pérdida, fondo cambiado en todos
    /// los píxeles exteriores y fiel al fondo nuevo, procedencia y
    /// licencia citadas, y las tres entradas intactas.
    #[test]
    fn ac1_interior_exacto_fondo_cambiado_72_a_24fps() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac1");
        let fuente = dir.path.join("fuente.mp4");
        let mascara = dir.path.join("mascara.mp4");
        let fondo = dir.path.join("fondo.mp4");
        let source = source_frames(72);
        let background = background_frames(72);
        write_video(&fuente, &source, W, H, 24);
        write_video(&mascara, &mask_frames(72, 0), W, H, 24);
        write_video(&fondo, &background, W, H, 24);
        let hashes_before = (hash_of(&fuente), hash_of(&mascara), hash_of(&fondo));
        let mat = material(&fuente, Some(license_local()));
        let measured = measure_material(&mat).unwrap();
        assert_eq!(measured.frames_counted, 72);
        assert_eq!((measured.width, measured.height), (W, H));
        assert_eq!((measured.fps_num, measured.fps_den), (24, 1));
        assert_eq!(measured.provenance.origin, "sintetico-propio-sai030");
        assert_eq!(
            measured.license.as_ref().unwrap().license,
            "sintetico-propio; solo uso local"
        );

        let dest = dir.path.join("compuesto.mp4");
        let report = compose(&mat, &mascara, &fondo, &dest, 24, 1, None).unwrap();
        assert_eq!(report.schema, COMPOSITION_SCHEMA);
        assert_eq!(report.classification, LOCAL_CLASSIFICATION);
        assert!(!report.external_export_authorized);
        assert!(report.original_intact);
        assert_eq!(report.source_blake3_before, hashes_before.0);
        assert_eq!(report.source_blake3_after, hashes_before.0);
        assert_eq!(report.output_codec_name, "h264");
        assert_eq!(report.correspondence.kind, "identity");
        assert_eq!(report.correspondence.entries.len(), 72);
        for (i, entry) in report.correspondence.entries.iter().enumerate() {
            let i = i as u32;
            assert_eq!(entry.output_frame, i);
            assert_eq!(entry.source_frame, i);
            assert_eq!(entry.mask_frame, i);
            assert_eq!(entry.background_frame, i);
            assert_eq!(entry.output_time_seconds, f64::from(i) / 24.0);
            assert_eq!(entry.source_time_seconds, f64::from(i) / 24.0);
        }
        let v = &report.verification;
        assert_eq!(v.frames_output_counted, 72);
        assert_eq!(v.interior_pixels_compared, 72 * u64::from(SUBJ_W * SUBJ_H));
        assert!(v.interior_exact_before_compression);
        assert_eq!(v.interior_pixels_differing_before_compression, 0);
        assert!(v.interior_exact_after_decode);
        assert_eq!(v.interior_pixels_differing_after_decode, 0);
        assert_eq!(v.interior_mae_after_decode, 0.0);
        assert_eq!(v.interior_max_abs_channel_diff_after_decode, 0);
        let exterior = 72 * (u64::from(W * H) - u64::from(SUBJ_W * SUBJ_H));
        assert_eq!(v.exterior_pixels_compared, exterior);
        assert_eq!(
            v.exterior_pixels_differing_from_source_after_decode,
            exterior
        );
        assert!(v.exterior_mae_vs_source_after_decode > 50.0);
        assert!(v.exterior_exact_vs_background_after_decode);
        assert_eq!(v.exterior_pixels_differing_from_background_after_decode, 0);
        assert_eq!(v.exterior_mae_vs_background_after_decode, 0.0);
        assert!(v.background_changed);
        assert_eq!(v.alignment.status, "alineada");
        assert_eq!(v.alignment.frames_measured, 72);
        assert_eq!(
            v.alignment.mean_center_error_px_at_declared_pairing,
            Some(0.0)
        );
        assert_eq!(v.alignment.best_shift, 0);

        // Oráculo independiente: píxeles contra los arrays generados.
        let identity: Vec<usize> = (0..72).collect();
        assert_output_pixels(&dest, &source, &background, &identity);
        assert_eq!(recibida::frame_fingerprints(&dest).unwrap().len(), 72);

        // El informe lateral cita procedencia y licencia.
        let sidecar = composition_path_for(&dest);
        let informe = read_json(&sidecar);
        assert_eq!(informe["schema"], COMPOSITION_SCHEMA);
        assert_eq!(informe["classification"], LOCAL_CLASSIFICATION);
        assert_eq!(informe["external_export_authorized"], false);
        assert_eq!(
            informe["source"]["provenance"]["origin"],
            "sintetico-propio-sai030"
        );
        assert_eq!(
            informe["source"]["license"]["license"],
            "sintetico-propio; solo uso local"
        );
        assert_eq!(informe["verification"]["frames_output_counted"], 72);
        assert_eq!(informe["correspondence"]["kind"], "identity");

        // Nada de lo leído cambió, y un segundo intento al mismo
        // destino se niega sin tocar el compuesto ya publicado.
        assert_eq!(hash_of(&fuente), hashes_before.0);
        assert_eq!(hash_of(&mascara), hashes_before.1);
        assert_eq!(hash_of(&fondo), hashes_before.2);
        let dest_hash = hash_of(&dest);
        let err = compose(&mat, &mascara, &fondo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&dest), dest_hash);
        assert_eq!(hash_of(&fuente), hashes_before.0);
    }

    /// AC2: máscara de otra duración, de otra geometría y
    /// desplazada en el tiempo se rechazan cada una con su código
    /// y su medida, sin salida ni informe, y con el original intacto.
    #[test]
    fn ac2_mascara_duracion_geometria_y_desfase_rechazadas() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac2");
        let fuente = dir.path.join("fuente.mp4");
        let fondo = dir.path.join("fondo.mp4");
        write_video(&fuente, &source_frames(72), W, H, 24);
        write_video(&fondo, &background_frames(72), W, H, 24);
        let fuente_hash = hash_of(&fuente);
        let mat = material(&fuente, Some(license_local()));

        // (a) Otra duración: 60 fotogramas de máscara contra 72.
        let mascara60 = dir.path.join("mascara60.mp4");
        write_video(&mascara60, &mask_frames(60, 0), W, H, 24);
        let dest = dir.path.join("salida-duracion.mp4");
        let err = compose(&mat, &mascara60, &fondo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, MASK_DURATION_MISMATCH, "{err}");
        assert!(err.message.contains("60 fotogramas"), "{}", err.message);
        assert!(err.message.contains("72"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&fuente), fuente_hash);

        // (b) Otra geometría: máscara de 96x48 contra fuente 192x96.
        let mascara_geo = dir.path.join("mascara-geo.mp4");
        let frames_geo: Vec<Vec<u8>> = (0..72).map(|_| vec![0u8; 96 * 48 * 3]).collect();
        write_video(&mascara_geo, &frames_geo, 96, 48, 24);
        let dest = dir.path.join("salida-geometria.mp4");
        let err = compose(&mat, &mascara_geo, &fondo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, MASK_GEOMETRY_MISMATCH, "{err}");
        assert!(err.message.contains("96x48"), "{}", err.message);
        assert!(err.message.contains("192x96"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&fuente), fuente_hash);

        // (c) Desplazada en el tiempo: mascara[i] es la de fuente[i+5]
        // con el mismo conteo y la misma geometría; solo el contenido
        // la delata, con el desfase medido (s=-5).
        let mascara_desplazada = dir.path.join("mascara-desplazada.mp4");
        write_video(&mascara_desplazada, &mask_frames(72, 5), W, H, 24);
        let dest = dir.path.join("salida-desfase.mp4");
        let err = compose(&mat, &mascara_desplazada, &fondo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, MASK_MISALIGNED, "{err}");
        assert!(err.message.contains("s=-5"), "{}", err.message);
        assert!(err.message.contains("[i+5]"), "{}", err.message);
        assert!(err.message.contains("4.79 px"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&fuente), fuente_hash);

        // (d) El fondo también se valida: otra geometría y otra
        // duración se rechazan nombrando ambos valores.
        let mascara = dir.path.join("mascara.mp4");
        write_video(&mascara, &mask_frames(72, 0), W, H, 24);
        let fondo_geo = dir.path.join("fondo-geo.mp4");
        write_video(&fondo_geo, &frames_geo, 96, 48, 24);
        let dest = dir.path.join("salida-fondo-geo.mp4");
        let err = compose(&mat, &mascara, &fondo_geo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, BACKGROUND_GEOMETRY_MISMATCH, "{err}");
        assert!(err.message.contains("96x48"), "{}", err.message);
        assert!(err.message.contains("192x96"), "{}", err.message);
        assert!(!dest.exists());
        let fondo60 = dir.path.join("fondo60.mp4");
        write_video(&fondo60, &background_frames(60), W, H, 24);
        let dest = dir.path.join("salida-fondo60.mp4");
        let err = compose(&mat, &mascara, &fondo60, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, BACKGROUND_DURATION_MISMATCH, "{err}");
        assert!(err.message.contains("60 fotogramas"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&fuente), fuente_hash);
    }

    /// AC2 declarada: cuando el contenido no se deja medir (fuente
    /// uniforme, sin sujeto detectable contra las esquinas), la
    /// alineación queda `no_medible` en el informe —geometría y
    /// conteo ya validados— en vez de inventar un veredicto, y la
    /// composición se verifica igual píxel a píxel.
    #[test]
    fn ac2_alineacion_no_medible_se_declara() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac2-nomedible");
        let fuente = dir.path.join("fuente-plana.mp4");
        let mascara = dir.path.join("mascara.mp4");
        let fondo = dir.path.join("fondo.mp4");
        let plana: Vec<Vec<u8>> = (0..72).map(|_| vec![32u8; (W * H * 3) as usize]).collect();
        write_video(&fuente, &plana, W, H, 24);
        write_video(&mascara, &mask_frames(72, 0), W, H, 24);
        write_video(&fondo, &background_frames(72), W, H, 24);
        let fuente_hash = hash_of(&fuente);
        let mat = material(&fuente, Some(license_local()));
        let dest = dir.path.join("compuesto-plano.mp4");
        let report = compose(&mat, &mascara, &fondo, &dest, 24, 1, None).unwrap();
        assert_eq!(report.verification.alignment.status, "no_medible");
        assert_eq!(report.verification.alignment.frames_measured, 0);
        assert_eq!(
            report
                .verification
                .alignment
                .mean_center_error_px_at_declared_pairing,
            None
        );
        assert!(report.verification.interior_exact_before_compression);
        assert!(report.verification.interior_exact_after_decode);
        assert!(
            report
                .verification
                .exterior_exact_vs_background_after_decode
        );
        assert_eq!(report.verification.frames_output_counted, 72);
        assert_eq!(hash_of(&fuente), fuente_hash);
    }

    /// AC2 de tasa: entradas a 30 fps sin correspondencia se
    /// rechazan nombrando cada tasa; una tabla falsa se rechaza por
    /// su error temporal; con la correspondencia explícita
    /// registrada salen 72 fotogramas a 24 fps con la tabla en el
    /// informe y el interior exacto por fotograma mapeado.
    #[test]
    fn ac2_tasa_distinta_exige_correspondencia_explicita() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac2-tasa");
        let fuente = dir.path.join("fuente30.mp4");
        let mascara = dir.path.join("mascara30.mp4");
        let fondo = dir.path.join("fondo30.mp4");
        let source = source_frames(90);
        let background = background_frames(90);
        write_video(&fuente, &source, W, H, 30);
        write_video(&mascara, &mask_frames(90, 0), W, H, 30);
        write_video(&fondo, &background, W, H, 30);
        let hashes_before = (hash_of(&fuente), hash_of(&mascara), hash_of(&fondo));
        let mat = material(&fuente, Some(license_local()));

        // (a) Sin correspondencia: rechazo nombrando las tres tasas.
        let dest = dir.path.join("salida-sin-correspondencia.mp4");
        let err = compose(&mat, &mascara, &fondo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, TEMPORAL_CORRESPONDENCE_REQUIRED, "{err}");
        assert!(err.message.contains("30/1 fps"), "{}", err.message);
        assert!(err.message.contains("24/1 fps"), "{}", err.message);
        assert!(err.message.contains("fuente"), "{}", err.message);
        assert!(err.message.contains("máscara"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&fuente), hashes_before.0);

        // (b) Tabla falsa: todo al fotograma 0; el error temporal
        // contra la salida la invalida en el segundo fotograma.
        let bogus = TemporalCorrespondence {
            declared_by: "operador-prueba-sai030".to_string(),
            reason: "tabla falsa de prueba".to_string(),
            output_fps_num: 24,
            output_fps_den: 1,
            entries: (0..72)
                .map(|i| CorrespondenceEntryInput {
                    output_frame: i,
                    source_frame: 0,
                    mask_frame: 0,
                    background_frame: 0,
                })
                .collect(),
        };
        let dest = dir.path.join("salida-tabla-falsa.mp4");
        let err = compose(&mat, &mascara, &fondo, &dest, 24, 1, Some(&bogus)).unwrap_err();
        assert_eq!(err.code, INVALID_CORRESPONDENCE, "{err}");
        assert!(err.message.contains("aleja"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());

        // (c) Correspondencia explícita por tiempo más cercano.
        let correspondence = TemporalCorrespondence::nearest(
            "operador-prueba-sai030",
            "entradas a 30 fps para salida a 24 fps: tiempo mas cercano",
            24,
            1,
            72,
            30,
            1,
            90,
            30,
            1,
            90,
            30,
            1,
            90,
        )
        .unwrap();
        let dest = dir.path.join("compuesto30.mp4");
        let report = compose(&mat, &mascara, &fondo, &dest, 24, 1, Some(&correspondence)).unwrap();
        assert_eq!(report.correspondence.kind, "declared");
        assert_eq!(
            report.correspondence.declared_by.as_deref(),
            Some("operador-prueba-sai030")
        );
        assert_eq!(report.correspondence.entries.len(), 72);
        let at = |i: usize| &report.correspondence.entries[i];
        assert_eq!(
            (at(0).source_frame, at(0).mask_frame, at(0).background_frame),
            (0, 0, 0)
        );
        assert_eq!(at(1).source_frame, 1);
        assert_eq!(at(2).source_frame, 3);
        assert_eq!(at(3).source_frame, 4);
        assert_eq!(at(71).source_frame, 89);
        assert_eq!(at(71).mask_frame, 89);
        assert_eq!(at(71).background_frame, 89);
        assert_eq!(at(2).output_time_seconds, 2.0 / 24.0);
        assert_eq!(at(2).source_time_seconds, 3.0 / 30.0);
        let v = &report.verification;
        assert_eq!(v.frames_output_counted, 72);
        assert!(v.interior_exact_before_compression);
        assert!(v.interior_exact_after_decode);
        assert_eq!(v.interior_pixels_differing_after_decode, 0);
        assert_eq!(v.interior_mae_after_decode, 0.0);
        assert!(v.exterior_exact_vs_background_after_decode);
        assert_eq!(
            v.exterior_pixels_differing_from_source_after_decode,
            v.exterior_pixels_compared
        );
        assert_eq!(v.alignment.status, "alineada");
        assert_eq!(v.alignment.frames_measured, 72);
        assert_eq!(v.alignment.best_shift, 0);
        assert!(report.original_intact);

        // Oráculo independiente con el mapeo de la tabla.
        let mapping: Vec<usize> = report
            .correspondence
            .entries
            .iter()
            .map(|e| e.source_frame as usize)
            .collect();
        assert_output_pixels(&dest, &source, &background, &mapping);
        assert_eq!(recibida::frame_fingerprints(&dest).unwrap().len(), 72);

        let informe = read_json(&composition_path_for(&dest));
        assert_eq!(informe["correspondence"]["kind"], "declared");
        assert_eq!(
            informe["correspondence"]["declared_by"],
            "operador-prueba-sai030"
        );
        assert_eq!(informe["correspondence"]["entries"][2]["source_frame"], 3);
        assert_eq!(informe["correspondence"]["entries"][71]["source_frame"], 89);
        assert_eq!(hash_of(&fuente), hashes_before.0);
        assert_eq!(hash_of(&mascara), hashes_before.1);
        assert_eq!(hash_of(&fondo), hashes_before.2);
    }

    /// AC3: sin licencia registrada y con licencia solo-local la
    /// exportación externa se niega sin fichero ni informe; con
    /// licencia que permite uso externo se publica la copia
    /// verificada y su informe cita procedencia y licencia. El
    /// original queda intacto en los tres casos.
    #[test]
    fn ac3_exportacion_externa_exige_autorizacion_del_material() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac3");
        // Nadie registra material sin procedencia declarada.
        let sin_origen = Material::new(
            dir.path.join("fuente.mp4"),
            Provenance {
                origin: "  ".to_string(),
                declared_by: "prueba-sai030".to_string(),
            },
            None,
        )
        .unwrap_err();
        assert_eq!(sin_origen.code, INVALID_ARGUMENT, "{sin_origen}");
        let fuente = dir.path.join("fuente.mp4");
        let mascara = dir.path.join("mascara.mp4");
        let fondo = dir.path.join("fondo.mp4");
        write_video(&fuente, &source_frames(72), W, H, 24);
        write_video(&mascara, &mask_frames(72, 0), W, H, 24);
        write_video(&fondo, &background_frames(72), W, H, 24);
        let fuente_hash = hash_of(&fuente);

        // (a) Sin licencia: la composición local existe (interna),
        // la exportación externa no.
        let mat_sin = material(&fuente, None);
        let dest_sin = dir.path.join("compuesto-sin-licencia.mp4");
        let report_sin = compose(&mat_sin, &mascara, &fondo, &dest_sin, 24, 1, None).unwrap();
        assert!(report_sin.source.license.is_none());
        assert!(!report_sin.external_export_authorized);
        assert_eq!(report_sin.classification, LOCAL_CLASSIFICATION);
        let informe_sin = read_json(&composition_path_for(&dest_sin));
        assert!(
            informe_sin["source"].get("license").is_none(),
            "sin licencia registrada el informe no inventa ninguna: {informe_sin}"
        );
        assert_eq!(
            informe_sin["source"]["provenance"]["origin"],
            "sintetico-propio-sai030"
        );
        let externa = dir.path.join("externa-sin.mp4");
        let err = export_for_external_use(&report_sin, &externa).unwrap_err();
        assert_eq!(err.code, EXTERNAL_EXPORT_NOT_AUTHORIZED, "{err}");
        assert!(err.message.contains("no tiene licencia"), "{}", err.message);
        assert!(!externa.exists());
        assert!(!export_path_for(&externa).exists());
        assert_eq!(hash_of(&fuente), fuente_hash);

        // (b) Licencia solo-local: mismo destino denegado, con el
        // texto de la licencia en el motivo.
        let mat_local = material(&fuente, Some(license_local()));
        let dest_local = dir.path.join("compuesto-local.mp4");
        let report_local = compose(&mat_local, &mascara, &fondo, &dest_local, 24, 1, None).unwrap();
        assert!(!report_local.external_export_authorized);
        let externa = dir.path.join("externa-local.mp4");
        let err = export_for_external_use(&report_local, &externa).unwrap_err();
        assert_eq!(err.code, EXTERNAL_EXPORT_NOT_AUTHORIZED, "{err}");
        assert!(err.message.contains("solo uso local"), "{}", err.message);
        assert!(!externa.exists());
        assert!(!export_path_for(&externa).exists());
        assert_eq!(hash_of(&fuente), fuente_hash);

        // (c) Licencia con uso externo: copia verificada e informe
        // que cita procedencia y licencia del material.
        let mat_ext = material(&fuente, Some(license_external()));
        let dest_ext = dir.path.join("compuesto-externo.mp4");
        let report_ext = compose(&mat_ext, &mascara, &fondo, &dest_ext, 24, 1, None).unwrap();
        assert!(report_ext.external_export_authorized);
        let externa = dir.path.join("externa.mp4");
        let exported = export_for_external_use(&report_ext, &externa).unwrap();
        assert_eq!(exported.schema, EXPORT_SCHEMA);
        assert_eq!(exported.classification, EXTERNAL_CLASSIFICATION);
        assert_eq!(exported.frames_counted, 72);
        assert_eq!(exported.provenance.origin, "sintetico-propio-sai030");
        assert_eq!(
            exported.license.license,
            "sintetico-propio; uso externo permitido"
        );
        assert!(exported.license.permite_uso_externo);
        assert_eq!(exported.exported_blake3, exported.composition_blake3);
        assert_eq!(hash_of(&externa), exported.exported_blake3);
        assert_eq!(hash_of(&externa), hash_of(&dest_ext));
        let informe_ext = read_json(&export_path_for(&externa));
        assert_eq!(informe_ext["classification"], EXTERNAL_CLASSIFICATION);
        assert_eq!(
            informe_ext["provenance"]["origin"],
            "sintetico-propio-sai030"
        );
        assert_eq!(
            informe_ext["license"]["license"],
            "sintetico-propio; uso externo permitido"
        );
        assert_eq!(informe_ext["license"]["declared_by"], "prueba-sai030");
        assert_eq!(informe_ext["frames_counted"], 72);
        assert_eq!(hash_of(&fuente), fuente_hash);

        // (d) Reexportar al mismo destino se niega sin tocarlo.
        let externa_hash = hash_of(&externa);
        let err = export_for_external_use(&report_ext, &externa).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS, "{err}");
        assert_eq!(hash_of(&externa), externa_hash);
    }
}
