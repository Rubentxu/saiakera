//! Guía MP4 con manifiesto de correspondencia fotograma a plano.
//!
//! La secuencia solicitada se codifica con FFmpeg (libx264) escribiendo en
//! un fichero temporal del mismo directorio; solo al cerrar el codificador
//! sin error se renombra al destino, sin sobrescribir nunca un destino ni
//! un manifiesto existentes. Las medidas del manifiesto (cortes) proceden
//! de la geometría previa al códec (`film::query`); nunca del vídeo
//! decodificado, que solo sirve para comparar píxeles con tolerancia.
use crate::film::{Film, Placement};
use crate::planner::{Brief, Patch};
use crate::render;
use crate::scene::{H, Layout, View, W};
use serde::Serialize;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identificador del esquema de la guía y su manifiesto.
pub const SCHEMA: &str = "saiakera.guide.v1";
/// El destino o el manifiesto ya existen y no se tocan.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// No se puede lanzar el codificador (herramienta ausente o sin permiso).
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// El codificador cerró su entrada antes de recibir toda la secuencia.
pub const ENCODER_CLOSED_EARLY: &str = "encoder_closed_early";
/// El codificador terminó con error.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// Los argumentos del comando no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// La escena o película no cumple el contrato.
pub const INVALID_SCENE: &str = "invalid_scene";
/// El fotograma pedido está fuera de la secuencia.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// El parche no supera las comprobaciones de la escena v1.
pub const PATCH_REJECTED: &str = "patch_rejected";
/// Fallo de entrada/salida al publicar la guía o el manifiesto.
pub const IO_ERROR: &str = "io_error";

/// Error de la guía con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct GuideError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl GuideError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for GuideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for GuideError {}
impl Serialize for GuideError {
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

/// Tolerancia declarada para comparar el vídeo decodificado con los píxeles
/// RGB previos al códec: error medio absoluto por canal, sobre `rgb24`.
pub const TOLERANCE_MAX_MEAN_ABS_ERROR: f64 = 8.0;
/// Mínimo de PSNR (dB) declarado para esa misma comparación.
pub const TOLERANCE_MIN_PSNR_DB: f64 = 30.0;

/// Origen, identificador y destino de una guía terminada.
#[derive(Clone, Debug, Serialize)]
pub struct GuideReport {
    /// Identificador del esquema de la guía.
    pub schema: &'static str,
    /// Ruta de la guía MP4 publicada.
    pub guide: String,
    /// Ruta del manifiesto publicado.
    pub manifest: String,
    /// Clase del documento de origen: `film` o `brief`.
    pub source_kind: &'static str,
    /// Identificador de la película o del plano de origen.
    pub source_id: String,
    /// Fotogramas por segundo de la guía.
    pub fps: u16,
    /// Fotogramas de la guía.
    pub frames: u32,
    /// Ancho en píxeles.
    pub width: usize,
    /// Alto en píxeles.
    pub height: usize,
    /// Duración en segundos (`frames / fps`).
    pub duration_seconds: f64,
    /// Planos de la secuencia, en orden de salida.
    pub shots: Vec<ManifestShot>,
}

/// Un plano de la secuencia en el manifiesto.
#[derive(Clone, Debug, Serialize)]
pub struct ManifestShot {
    /// Identificador del plano.
    pub id: String,
    /// Primer fotograma del plano en la salida.
    pub start: u32,
    /// Último fotograma del plano en la salida, exclusivo.
    pub end: u32,
    /// Fotogramas del plano.
    pub frames: u32,
    /// Fotograma del mundo en el que arranca el plano.
    pub world_origin: u32,
    /// Fotograma del mundo en el que termina el plano, exclusivo.
    pub world_end: u32,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
}

/// Correspondencia de un fotograma de salida con su plano y relojes.
#[derive(Clone, Debug, Serialize)]
pub struct FrameAttribution {
    /// Fotograma de salida (empezando en 0; F59 es el índice 59).
    pub frame: u32,
    /// Plano al que pertenece.
    pub shot: String,
    /// Fotograma dentro del plano.
    pub local_frame: u32,
    /// Fotograma del mundo.
    pub world_frame: u32,
    /// Tiempo de salida, en segundos.
    pub output_time: f64,
    /// Tiempo del mundo, en segundos.
    pub world_time: f64,
}

/// Lado de un corte en el manifiesto, con su medida previa al códec.
#[derive(Clone, Debug, Serialize)]
pub struct CutSide {
    /// Fotograma de salida.
    pub frame: u32,
    /// Plano al que pertenece.
    pub shot: String,
    /// Medida geométrica del sujeto, calculada antes del códec.
    pub measurement: crate::film::ShotMeasurement,
}

/// Corte entre dos planos en el manifiesto.
#[derive(Clone, Debug, Serialize)]
pub struct ManifestCut {
    /// Identificador del plano anterior.
    pub from: String,
    /// Identificador del plano siguiente.
    pub to: String,
    /// Último fotograma del plano anterior, con su medida.
    pub before: CutSide,
    /// Primer fotograma del plano siguiente, con su medida.
    pub after: CutSide,
}

/// Manifiesto de correspondencia publicado junto a la guía.
#[derive(Clone, Debug, Serialize)]
struct Manifest {
    schema: &'static str,
    source_kind: &'static str,
    source_id: String,
    fps: u16,
    width: usize,
    height: usize,
    frames: u32,
    duration_seconds: f64,
    codec: CodecInfo,
    shots: Vec<ManifestShot>,
    frame_attribution: Vec<FrameAttribution>,
    cuts: Vec<ManifestCut>,
    measurement_note: &'static str,
}

#[derive(Clone, Debug, Serialize)]
struct CodecInfo {
    name: &'static str,
    preset: &'static str,
    crf: u8,
    pixel_format: &'static str,
    tolerance: Tolerance,
}

#[derive(Clone, Debug, Serialize)]
struct Tolerance {
    metric: &'static str,
    max_mean_abs_error: f64,
    min_psnr_db: f64,
    note: &'static str,
}

/// Documento de origen: película de dos o más planos, o escena v1 de un plano.
enum Source {
    Film(Film),
    Brief { brief: Brief, end_cm: u16 },
}

impl Source {
    fn kind(&self) -> &'static str {
        match self {
            Source::Film(_) => "film",
            Source::Brief { .. } => "brief",
        }
    }
    fn id(&self) -> String {
        match self {
            Source::Film(f) => f.film.clone(),
            Source::Brief { brief, .. } => brief.shot.clone(),
        }
    }
    fn fps(&self) -> u16 {
        match self {
            Source::Film(f) => f.fps,
            Source::Brief { brief, .. } => brief.fps,
        }
    }
    fn frames(&self) -> u32 {
        match self {
            Source::Film(f) => f.frames(),
            Source::Brief { brief, .. } => u32::from(brief.frames),
        }
    }
    fn shots(&self) -> Vec<ManifestShot> {
        match self {
            Source::Film(f) => f
                .shots
                .iter()
                .map(|s| ManifestShot {
                    id: s.id.clone(),
                    start: u32::from(s.start),
                    end: u32::from(s.end),
                    frames: u32::from(s.end - s.start),
                    world_origin: s.world_origin,
                    world_end: s.world_origin + u32::from(s.end - s.start),
                    camera_end_cm: s.camera_end_cm,
                })
                .collect(),
            Source::Brief { brief, end_cm } => vec![ManifestShot {
                id: brief.shot.clone(),
                start: 0,
                end: u32::from(brief.frames),
                frames: u32::from(brief.frames),
                world_origin: 0,
                world_end: u32::from(brief.frames),
                camera_end_cm: *end_cm,
            }],
        }
    }
    fn cuts(&self) -> Result<Vec<ManifestCut>, GuideError> {
        let Source::Film(f) = self else {
            return Ok(Vec::new());
        };
        let mut cuts = Vec::new();
        for pair in f.shots.windows(2) {
            let before_frame = u32::from(pair[0].end - 1);
            let after_frame = u32::from(pair[1].start);
            let before = f.query(before_frame).map_err(film_err)?;
            let after = f.query(after_frame).map_err(film_err)?;
            cuts.push(ManifestCut {
                from: pair[0].id.clone(),
                to: pair[1].id.clone(),
                before: CutSide {
                    frame: before_frame,
                    shot: before.shot,
                    measurement: before.measurement,
                },
                after: CutSide {
                    frame: after_frame,
                    shot: after.shot,
                    measurement: after.measurement,
                },
            });
        }
        Ok(cuts)
    }
}

fn film_err(e: crate::film::FilmError) -> GuideError {
    GuideError::new(e.code, e.message)
}

/// Vista de un fotograma del montaje. Replica `Film::view_of` con la API
/// pública: la cámara avanza con el fotograma local y el sujeto con el
/// reloj del mundo, para que el corte no reinicie el mundo.
fn film_view(film: &Film, p: &Placement) -> View {
    let frames = p.shot.end - p.shot.start;
    let layout = Layout::puerto();
    let mut view = View::with_layout(
        p.local_frame,
        frames,
        film.fps,
        p.shot.camera_end_cm,
        layout,
    );
    let world = View::with_layout(
        p.world_frame as u16,
        frames,
        film.fps,
        p.shot.camera_end_cm,
        layout,
    );
    view.drone = world.drone;
    view.seconds = world.seconds;
    view
}

/// Fotograma planificado: vista y correspondencia ya resueltas.
struct Planned {
    attribution: FrameAttribution,
    view: View,
}

fn planned_at(source: &Source, frame: u32) -> Result<Planned, GuideError> {
    let fps = f64::from(source.fps());
    match source {
        Source::Film(f) => {
            let p = f.locate(frame).map_err(film_err)?;
            let view = film_view(f, &p);
            Ok(Planned {
                attribution: FrameAttribution {
                    frame,
                    shot: p.shot.id.clone(),
                    local_frame: u32::from(p.local_frame),
                    world_frame: p.world_frame,
                    output_time: f64::from(frame) / fps,
                    world_time: f64::from(p.world_frame) / fps,
                },
                view,
            })
        }
        Source::Brief { brief, end_cm } => {
            if frame >= u32::from(brief.frames) {
                return Err(GuideError::new(
                    FRAME_OUT_OF_RANGE,
                    format!(
                        "El fotograma {frame} está fuera de la secuencia de {} fotogramas",
                        brief.frames
                    ),
                ));
            }
            let view = brief.view(frame as u16, *end_cm);
            Ok(Planned {
                attribution: FrameAttribution {
                    frame,
                    shot: brief.shot.clone(),
                    local_frame: frame,
                    world_frame: frame,
                    output_time: f64::from(frame) / fps,
                    world_time: f64::from(frame) / fps,
                },
                view,
            })
        }
    }
}

/// Lee el documento de origen. Una película se reconoce por su clave
/// `shots`; cualquier otro documento se lee como escena v1 de un plano,
/// con la misma semántica de parche que `rgb` (debe superar las reglas).
fn load_source(path: &str, patch: Option<&str>) -> Result<Source, GuideError> {
    let raw = fs::read(path)
        .map_err(|e| GuideError::new(INVALID_SCENE, format!("No se puede leer {path}: {e}")))?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        GuideError::new(
            INVALID_SCENE,
            format!("El documento no cumple el contrato: {e}"),
        )
    })?;
    if value.get("shots").is_some() {
        if patch.is_some() {
            return Err(GuideError::new(
                INVALID_ARGUMENT,
                "El parche solo aplica a una escena v1; una película ya declara la cámara de cada plano",
            ));
        }
        let film: Film = serde_json::from_value(value).map_err(|e| {
            GuideError::new(
                INVALID_SCENE,
                format!("La película no cumple el contrato: {e}"),
            )
        })?;
        film.validate().map_err(film_err)?;
        return Ok(Source::Film(film));
    }
    let brief: Brief = serde_json::from_value(value).map_err(|e| {
        GuideError::new(
            INVALID_SCENE,
            format!("La escena no cumple el contrato: {e}"),
        )
    })?;
    brief
        .validate()
        .map_err(|e| GuideError::new(INVALID_SCENE, e))?;
    let end_cm = match patch {
        None => brief.camera_end_cm,
        Some(patch_path) => {
            let raw = fs::read(patch_path).map_err(|e| {
                GuideError::new(
                    INVALID_SCENE,
                    format!("No se puede leer el parche {patch_path}: {e}"),
                )
            })?;
            let patch: Patch = serde_json::from_slice(&raw).map_err(|e| {
                GuideError::new(
                    INVALID_SCENE,
                    format!("El parche no cumple el contrato: {e}"),
                )
            })?;
            let evaluation = brief
                .check(&patch)
                .map_err(|e| GuideError::new(INVALID_SCENE, e))?;
            if !evaluation.passed {
                return Err(GuideError::new(
                    PATCH_REJECTED,
                    "El parche incumple las reglas",
                ));
            }
            evaluation.end_cm
        }
    };
    Ok(Source::Brief { brief, end_cm })
}

/// Manifiesto junto a la guía: `guia.mp4` publica `guia.manifest.json`.
fn manifest_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.manifest.json")),
        None => dest.with_extension("manifest.json"),
    }
}

/// Reserva un nombre temporal junto al destino, sin pisar nada existente.
fn reserve_temp(dest: &Path, suffix: &str) -> Result<PathBuf, GuideError> {
    let dir = dest.parent().map_or_else(|| Path::new("."), Path::new);
    for i in 0..1000u32 {
        let candidate = dir.join(format!(".guide.tmp-{}-{i}{suffix}", std::process::id()));
        match fs::File::create_new(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(GuideError::new(
                    IO_ERROR,
                    format!(
                        "No se puede crear el temporal junto a {}: {e}",
                        dest.display()
                    ),
                ));
            }
        }
    }
    Err(GuideError::new(
        IO_ERROR,
        format!(
            "No queda un nombre temporal libre junto a {}",
            dest.display()
        ),
    ))
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Codifica la secuencia en el temporal. Devuelve la correspondencia solo
/// si el codificador cierra sin error tras recibir todos los fotogramas.
fn encode(
    source: &Source,
    temp: &Path,
    program: &Path,
) -> Result<Vec<FrameAttribution>, GuideError> {
    let fps = source.fps();
    let mut child = Command::new(program)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgb24",
            "-video_size",
            &format!("{W}x{H}"),
            "-framerate",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(temp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| {
            GuideError::new(
                ENCODER_UNAVAILABLE,
                format!(
                    "No se puede lanzar el codificador {}: {e}. Instala FFmpeg \
                     (libx264) o ajusta PATH; la salida RGB sigue disponible con `rgb`",
                    program.display()
                ),
            )
        })?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let mut attribution = Vec::with_capacity(source.frames() as usize);
    for frame in 0..source.frames() {
        let planned = planned_at(source, frame)?;
        if let Err(e) = stdin.write_all(&render::rgb(&planned.view)) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            let code = if e.kind() == std::io::ErrorKind::BrokenPipe {
                ENCODER_CLOSED_EARLY
            } else {
                ENCODER_FAILED
            };
            return Err(GuideError::new(
                code,
                format!(
                    "El codificador se cerró al escribir el fotograma {frame}: {e}. \
                     No se publica ninguna guía parcial"
                ),
            ));
        }
        attribution.push(planned.attribution);
    }
    drop(stdin);
    let status = child.wait().map_err(|e| {
        GuideError::new(
            ENCODER_FAILED,
            format!("No se pudo esperar al codificador: {e}"),
        )
    })?;
    if !status.success() {
        return Err(GuideError::new(
            ENCODER_FAILED,
            format!(
                "El codificador terminó con {} tras {} fotogramas. \
                 No se publica ninguna guía parcial",
                status,
                attribution.len()
            ),
        ));
    }
    Ok(attribution)
}

/// Publica un temporal en su destino sin sobrescribir: el enlace duro
/// falla si el destino apareció entretanto. Mismo directorio, mismo volumen.
fn publish(temp: &Path, dest: &Path) -> Result<(), GuideError> {
    match fs::hard_link(temp, dest) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(GuideError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", dest.display()),
        )),
        Err(e) => Err(GuideError::new(
            IO_ERROR,
            format!("No se puede publicar {}: {e}", dest.display()),
        )),
    }
}

fn codec_info() -> CodecInfo {
    CodecInfo {
        name: "libx264",
        preset: "fast",
        crf: 17,
        pixel_format: "yuv420p",
        tolerance: Tolerance {
            metric: "mean_absolute_error_rgb24",
            max_mean_abs_error: TOLERANCE_MAX_MEAN_ABS_ERROR,
            min_psnr_db: TOLERANCE_MIN_PSNR_DB,
            note: "Comparar cada fotograma decodificado (rgb24) con el RGB \
                   previo al códec (`render::rgb` / salida `rgb`); las \
                   medidas geométricas se conservan antes del códec y \
                   nunca se toman del vídeo",
        },
    }
}

/// Genera la guía MP4 de `source` en `dest` y su manifiesto
/// (`<dest sin .mp4>.manifest.json`). Nunca sobrescribe destinos ni
/// manifiestos existentes; ante cualquier fallo no publica nada.
pub fn run(source_path: &str, dest: &str, patch: Option<&str>) -> Result<GuideReport, GuideError> {
    run_with_program(source_path, dest, patch, Path::new("ffmpeg"))
}

fn run_with_program(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    program: &Path,
) -> Result<GuideReport, GuideError> {
    let dest_path = Path::new(dest);
    let manifest_path = manifest_path_for(dest_path);
    // Un destino ocupado no se toca, como en el informe `lab`.
    if dest_path.exists() {
        return Err(GuideError::new(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {dest}"),
        ));
    }
    if manifest_path.exists() {
        return Err(GuideError::new(
            DESTINATION_EXISTS,
            format!("El manifiesto ya existe: {}", manifest_path.display()),
        ));
    }
    let source = load_source(source_path, patch)?;
    let temp_video = reserve_temp(dest_path, ".mp4.part")?;
    let attribution = match encode(&source, &temp_video, program) {
        Ok(a) => a,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let frames = source.frames();
    let fps = source.fps();
    let manifest = Manifest {
        schema: SCHEMA,
        source_kind: source.kind(),
        source_id: source.id(),
        fps,
        width: W,
        height: H,
        frames,
        duration_seconds: f64::from(frames) / f64::from(fps),
        codec: codec_info(),
        shots: source.shots(),
        frame_attribution: attribution,
        cuts: Vec::new(),
        measurement_note: "Las medidas de los cortes proceden de la geometría \
            previa al códec; el vídeo decodificado no se usa para medir",
    };
    let manifest = match source.cuts() {
        Ok(cuts) => Manifest { cuts, ..manifest },
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let temp_manifest = match reserve_temp(dest_path, ".manifest.json.part") {
        Ok(p) => p,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let written = (|| -> Result<(), GuideError> {
        // El temporal ya quedó reservado por `reserve_temp`; truncar es seguro.
        let mut file = fs::File::create(&temp_manifest).map_err(|e| {
            GuideError::new(
                IO_ERROR,
                format!("No se puede crear el manifiesto temporal: {e}"),
            )
        })?;
        serde_json::to_writer_pretty(&mut file, &manifest).map_err(|e| {
            GuideError::new(IO_ERROR, format!("No se puede escribir el manifiesto: {e}"))
        })?;
        file.write_all(b"\n").map_err(|e| {
            GuideError::new(IO_ERROR, format!("No se puede escribir el manifiesto: {e}"))
        })?;
        file.sync_all().map_err(|e| {
            GuideError::new(IO_ERROR, format!("No se puede cerrar el manifiesto: {e}"))
        })
    })();
    if let Err(e) = written {
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    if let Err(e) = publish(&temp_video, dest_path) {
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    if let Err(e) = publish(&temp_manifest, &manifest_path) {
        // La guía ya está publicada pero el manifiesto no: retirar la guía
        // para no anunciar un resultado a medias.
        remove_quiet(dest_path);
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    Ok(GuideReport {
        schema: SCHEMA,
        guide: dest.to_string(),
        manifest: manifest_path.display().to_string(),
        source_kind: source.kind(),
        source_id: source.id(),
        fps,
        frames,
        width: W,
        height: H,
        duration_seconds: f64::from(frames) / f64::from(fps),
        shots: source.shots(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai009-guide-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect()
    }

    fn two_views() -> Source {
        load_source("examples/two-views.json", None).unwrap()
    }

    #[test]
    fn el_manifiesto_atribuye_f59_a_y_f60_a_b() {
        let source = two_views();
        assert_eq!(source.frames(), 120);
        let f59 = planned_at(&source, 59).unwrap().attribution;
        assert_eq!(f59.shot, "A");
        assert_eq!(f59.local_frame, 59);
        assert_eq!(f59.world_frame, 59);
        let f60 = planned_at(&source, 60).unwrap().attribution;
        assert_eq!(f60.shot, "B");
        assert_eq!(f60.local_frame, 0);
        assert_eq!(f60.world_frame, 60);
        let shots = source.shots();
        assert_eq!(shots[0].id, "A");
        assert_eq!(shots[1].id, "B");
        let cuts = source.cuts().unwrap();
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0].before.frame, 59);
        assert_eq!(cuts[0].after.frame, 60);
    }

    #[test]
    fn destino_ocupado_queda_intacto() {
        let dir = tmpdir("ocupado");
        let dest = dir.join("guia.mp4");
        fs::write(&dest, b"original").unwrap();
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("ffmpeg"),
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        assert_eq!(leftovers(&dir), ["guia.mp4"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn codificador_ausente_no_publica_nada() {
        let dir = tmpdir("ausente");
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("/nonexistent/ffmpeg-sai009-xyz"),
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE);
        assert!(!dest.exists());
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cierre_prematuro_del_codificador_no_publica_parcial() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("cierre");
        let stub = dir.join("ffmpeg-stub");
        fs::write(&stub, "#!/bin/sh\nexit 3\n").unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            &stub,
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_CLOSED_EARLY, "{err}");
        assert!(!dest.exists());
        let rest: Vec<String> = leftovers(&dir)
            .into_iter()
            .filter(|n| n != "ffmpeg-stub")
            .collect();
        assert!(rest.is_empty(), "{rest:?}");
        let _ = fs::remove_dir_all(&dir);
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

    /// Decodifica un fotograma de la guía a rgb24 con FFmpeg.
    fn decode_frame(guide: &Path, frame: u32) -> Vec<u8> {
        let out = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                guide.to_str().unwrap(),
                "-vf",
                &format!("select=eq(n\\,{frame})"),
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "ffmpeg decode F{frame}");
        assert_eq!(out.stdout.len(), W * H * 3, "F{frame} rgb24 size");
        out.stdout
    }

    fn compare(name: &str, expected: &[u8], actual: &[u8]) -> (f64, u8, f64) {
        assert_eq!(expected.len(), actual.len());
        let mut abs_sum = 0u64;
        let mut sq_sum = 0u64;
        let mut max = 0u8;
        for (&e, &a) in expected.iter().zip(actual) {
            let d = i32::from(e) - i32::from(a);
            abs_sum += d.unsigned_abs() as u64;
            sq_sum += (d * d) as u64;
            max = max.max(d.unsigned_abs() as u8);
        }
        let n = expected.len() as f64;
        let mae = abs_sum as f64 / n;
        let mse = sq_sum as f64 / n;
        let psnr = if mse == 0.0 {
            f64::INFINITY
        } else {
            10.0 * (255.0 * 255.0 / mse).log10()
        };
        eprintln!("F{name}: MAE={mae:.3} max={max} PSNR={psnr:.2} dB");
        (mae, max, psnr)
    }

    #[test]
    fn guia_decodificada_respeta_la_tolerancia_declarada() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: comparativa omitida");
            return;
        }
        let dir = tmpdir("roundtrip");
        let dest = dir.join("guia.mp4");
        let report = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report.frames, 120);
        assert_eq!(report.duration_seconds, 5.0);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        let attribution = manifest["frame_attribution"].as_array().unwrap();
        assert_eq!(attribution.len(), 120);
        assert_eq!(attribution[59]["frame"], 59);
        assert_eq!(attribution[59]["shot"], "A");
        assert_eq!(attribution[60]["frame"], 60);
        assert_eq!(attribution[60]["shot"], "B");
        let source = two_views();
        for frame in [59u32, 60, 72] {
            let planned = planned_at(&source, frame).unwrap();
            let expected = render::rgb(&planned.view);
            let actual = decode_frame(&dest, frame);
            let (mae, _max, psnr) = compare(&frame.to_string(), &expected, &actual);
            assert!(
                mae <= TOLERANCE_MAX_MEAN_ABS_ERROR,
                "F{frame} MAE {mae} > {TOLERANCE_MAX_MEAN_ABS_ERROR}"
            );
            assert!(
                psnr >= TOLERANCE_MIN_PSNR_DB,
                "F{frame} PSNR {psnr} < {TOLERANCE_MIN_PSNR_DB}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// Volcado opcional (SAI009_DUMP_DIR) de los RGB previos al códec de
    /// F59/F60/F72 para verificación externa con FFmpeg/python.
    #[test]
    fn volcar_rgb_previos_al_codec() {
        let Ok(dir) = std::env::var("SAI009_DUMP_DIR") else {
            return;
        };
        let source = two_views();
        for frame in [59u32, 60, 72] {
            let planned = planned_at(&source, frame).unwrap();
            fs::write(
                Path::new(&dir).join(format!("F{frame}.rgb")),
                render::rgb(&planned.view),
            )
            .unwrap();
        }
    }
}
