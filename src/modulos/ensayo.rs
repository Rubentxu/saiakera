//! Ensayo completo en 3D: la película editable como MP4 (SAI-014).
//!
//! Un documento de ensayo junta tres piezas ya existentes: la escena
//! editable con trayectorias (`Ensamblaje`, muestreada en el reloj del
//! mundo), el montaje de intervalos (`film::Film`, localizado con
//! `locate`) y una cámara SAI-013 por plano. Al generar, cada fotograma de
//! salida se resuelve en su fotograma de mundo, se muestrea con
//! `resolver_en` + `camara_en` y se dibuja con `dibujar_con`: el mundo no
//! se reinicia en los cortes, solo cambia la cámara.
//!
//! `guide` no sirve para esto: su fuente es Puerto (`Film`/`Brief`
//! renderizados con `render::View`) y no ofrece API para inyectar
//! fotogramas de `modulos`. Este módulo codifica con los mismos criterios
//! de publicación que `guide` (temporal junto al destino, destino y
//! manifiesto ocupados protegidos, publicación por enlace duro sin pisar
//! nada, tolerancia de códec declarada con las mismas constantes), sin
//! editarlo. Las medidas de cortes y muestras salen de la geometría previa
//! al códec; el vídeo decodificado nunca se usa para medir.
use super::{
    CAMERA_INSIDE_SOLID, Camera, DUPLICATE_ID, Ensamblaje, INVALID_ARGUMENT, INVALID_DIMENSION,
    INVALID_SCENE, ModoCamara, MontajeError, Resuelta, UNKNOWN_INSTANCE, camara_en,
    camara_en_solido, dibujar_con, impacto, resolver_en, valid_id,
};
use crate::film::Film;
use crate::guide::{TOLERANCE_MAX_MEAN_ABS_ERROR, TOLERANCE_MIN_PSNR_DB};
use crate::planner::{
    CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict, ScreenPosition, assess_cut,
};
use crate::render::Apariencia;
use crate::scene::{H, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identificador del esquema del documento de ensayo.
pub const SCHEMA: &str = "saiakera.ensayo.v1";
/// Identificador del esquema del manifiesto publicado junto al MP4.
pub const MANIFEST_SCHEMA: &str = "saiakera.ensayo-manifest.v1";
/// El destino o el manifiesto ya existen y no se tocan.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// No se puede lanzar el codificador (herramienta ausente o sin permiso).
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// El codificador cerró su entrada antes de recibir toda la secuencia.
pub const ENCODER_CLOSED_EARLY: &str = "encoder_closed_early";
/// El codificador terminó con error.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// Fallo de entrada/salida al publicar el MP4 o el manifiesto.
pub const IO_ERROR: &str = "io_error";

/// Cámara de un plano del ensayo, con la traducción del guion que la justifica.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanoEnsayo {
    /// Identificador del plano; debe existir en `pelicula.shots`.
    pub id: String,
    /// Traducción guion → parámetros, declarada por plano. No altera el
    /// veredicto: es la documentación reversible de la elección.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nota: Option<String>,
    /// Cámara SAI-013 del plano.
    pub camera: Camera,
}

/// Documento de ensayo: escena editable + montaje + cámara por plano.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ensayo {
    /// Versión del esquema del documento.
    pub version: u8,
    /// Identificador del ensayo.
    pub name: String,
    /// Escena editable con trayectorias; su `subject` es el sujeto de
    /// continuidad y el de las muestras.
    pub escena: Ensamblaje,
    /// Montaje de intervalos. Su `subject` conserva «probe», el sujeto
    /// estable que exige `film::validate`; su `continuity` declara la regla
    /// de dirección si se pide. `camera_end_cm` es superficie v1 de Puerto
    /// y no se usa en el ensayo.
    pub pelicula: Film,
    /// Una cámara por plano del montaje, sin duplicados ni sobrantes.
    pub camaras: Vec<PlanoEnsayo>,
    /// Fotogramas de salida cuyas poses se guardan en el manifiesto como
    /// evidencia previa al códec; los fuera de rango se rechazan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub muestras: Vec<u32>,
}

/// Plano del ensayo en el informe y el manifiesto, con su cámara resumida.
#[derive(Clone, Debug, Serialize)]
pub struct EnsayoShot {
    /// Identificador del plano.
    pub id: String,
    /// Primer fotograma de salida.
    pub start: u32,
    /// Último fotograma de salida, exclusivo.
    pub end: u32,
    /// Fotogramas del plano.
    pub frames: u32,
    /// Fotograma del mundo en que arranca.
    pub world_origin: u32,
    /// Fotograma del mundo en que termina, exclusivo.
    pub world_end: u32,
    /// Modo de cámara declarado: fija, travelling o seguimiento.
    pub modo: String,
    /// Traducción del guion declarada en el documento, si la hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nota: Option<String>,
}

/// Informe de un ensayo generado: destino, manifiesto y veredictos de corte.
///
/// `passed` juzga solo la continuidad exigida: es falso si algún corte con
/// dirección requerida se invierte; indeterminado no bloquea el ensayo
/// (queda juzgado en `cortes`, con su motivo).
#[derive(Clone, Debug, Serialize)]
pub struct EnsayoReport {
    /// Identificador del esquema del documento de ensayo generado desde;
    /// el manifiesto publicado lleva su propio esquema.
    pub schema: &'static str,
    /// Identificador del ensayo.
    pub ensayo: String,
    /// Ruta del MP4 publicado.
    pub pelicula: String,
    /// Ruta del manifiesto publicado.
    pub manifest: String,
    /// Fotogramas por segundo de la codificación (tasa entera del montaje).
    pub fps: u16,
    /// Fotogramas de salida.
    pub frames: u32,
    /// Ancho en píxeles.
    pub width: usize,
    /// Alto en píxeles.
    pub height: usize,
    /// Duración en segundos (`frames / fps`).
    pub duration_seconds: f64,
    /// Si ningún corte con dirección exigida se invierte.
    pub passed: bool,
    /// Sujeto de continuidad: el `subject` de la escena editable.
    pub sujeto: String,
    /// Planos del ensayo, en orden de salida.
    pub shots: Vec<EnsayoShot>,
    /// Continuidad de cada corte vecino, medida antes del códec.
    pub cortes: Vec<CutContinuity>,
    /// Avisos legibles de los cortes invertidos, con plano y fotogramas.
    pub avisos: Vec<String>,
}

/// Correspondencia de un fotograma de salida con su plano y relojes.
#[derive(Clone, Debug, Serialize)]
struct FrameAttribution {
    frame: u32,
    shot: String,
    local_frame: u32,
    world_frame: u32,
    output_time: f64,
    world_time: f64,
}

/// Plano en el manifiesto, con la cámara declarada tal cual.
#[derive(Clone, Debug, Serialize)]
struct ManifestShot {
    id: String,
    start: u32,
    end: u32,
    frames: u32,
    world_origin: u32,
    world_end: u32,
    modo: String,
    target_actor: Option<String>,
    eye: [f32; 3],
    eye_end: Option<[f32; 3]>,
    target: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    up: Option<[f32; 3]>,
    fov_deg: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    nota: Option<String>,
}

/// Posición en el mundo de una instancia en una muestra clave.
#[derive(Clone, Debug, Serialize)]
struct PosicionMuestra {
    id: String,
    mundo: [f32; 3],
}

/// Muestra clave previa al códec: poses del mundo y pantalla del sujeto.
#[derive(Clone, Debug, Serialize)]
struct MuestraClave {
    frame: u32,
    shot: String,
    world_frame: u32,
    posiciones: Vec<PosicionMuestra>,
    sujeto_pantalla_px: Option<[f32; 2]>,
}

/// Manifiesto publicado junto al MP4 del ensayo.
#[derive(Clone, Debug, Serialize)]
struct Manifest {
    schema: &'static str,
    ensayo: String,
    escena: String,
    pelicula: String,
    fps: u16,
    width: usize,
    height: usize,
    frames: u32,
    duration_seconds: f64,
    codec: CodecInfo,
    shots: Vec<ManifestShot>,
    frame_attribution: Vec<FrameAttribution>,
    cortes: Vec<CutContinuity>,
    muestras_clave: Vec<MuestraClave>,
    avisos: Vec<String>,
    notas: Vec<String>,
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

fn film_a_montaje(e: crate::film::FilmError, ruta: &str) -> MontajeError {
    MontajeError::con_ruta(e.code, e.message, ruta.to_string())
}

impl Ensayo {
    /// Valida el documento completo antes de codificar fotograma alguno:
    /// escena, montaje, una cámara por plano y cámaras sanas en ambos
    /// extremos de su plano (fuera de sólidos y sin degenerar el objetivo).
    pub fn validar(&self) -> Result<(), MontajeError> {
        if self.version != 1 {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                "Solo se admite la versión 1 del ensayo",
                "version",
            ));
        }
        if !valid_id(&self.name) {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                "Identificador de ensayo incorrecto",
                "name",
            ));
        }
        self.escena.validate()?;
        self.pelicula
            .validate()
            .map_err(|e| film_a_montaje(e, "pelicula"))?;
        if self.pelicula.frame_rate.is_some() {
            return Err(MontajeError::con_ruta(
                INVALID_SCENE,
                "El ensayo codifica a tasa entera: declara `pelicula.fps` sin `frame_rate`",
                "pelicula.frame_rate",
            ));
        }
        let mut declaradas: BTreeSet<&str> = BTreeSet::new();
        for (i, plano) in self.camaras.iter().enumerate() {
            if !declaradas.insert(plano.id.as_str()) {
                return Err(MontajeError::con_ruta(
                    DUPLICATE_ID,
                    format!("La cámara del plano {} está repetida", plano.id),
                    format!("camaras[{i}].id"),
                ));
            }
        }
        for shot in &self.pelicula.shots {
            if !declaradas.contains(shot.id.as_str()) {
                return Err(MontajeError::con_ruta(
                    INVALID_SCENE,
                    format!("El plano {} no declara cámara en el ensayo", shot.id),
                    "camaras",
                ));
            }
        }
        for plano in &self.camaras {
            if !self.pelicula.shots.iter().any(|s| s.id == plano.id) {
                let i = self
                    .camaras
                    .iter()
                    .position(|p| p.id == plano.id)
                    .expect("plano declarado");
                return Err(MontajeError::con_ruta(
                    INVALID_SCENE,
                    format!(
                        "La cámara {} no corresponde a ningún plano del montaje",
                        plano.id
                    ),
                    format!("camaras[{i}].id"),
                ));
            }
        }
        let ids_escena: BTreeSet<&str> = self
            .escena
            .instances
            .iter()
            .map(|inst| inst.id.as_str())
            .collect();
        for (i, plano) in self.camaras.iter().enumerate() {
            let shot = self
                .pelicula
                .shots
                .iter()
                .find(|s| s.id == plano.id)
                .expect("cobertura comprobada arriba");
            self.validar_camara(
                i,
                plano,
                shot.world_origin,
                shot.end - shot.start,
                &ids_escena,
            )?;
        }
        for (i, frame) in self.muestras.iter().enumerate() {
            if *frame >= self.pelicula.frames() {
                return Err(MontajeError::con_ruta(
                    INVALID_ARGUMENT,
                    format!(
                        "La muestra {frame} está fuera del montaje de {} fotogramas",
                        self.pelicula.frames()
                    ),
                    format!("muestras[{i}]"),
                ));
            }
        }
        Ok(())
    }

    /// Valida una cámara de plano: dominio, coherencia del modo, actor
    /// objetivo conocido y ojo fuera de sólidos en los extremos del plano.
    fn validar_camara(
        &self,
        i: usize,
        plano: &PlanoEnsayo,
        world_origin: u32,
        frames: u32,
        ids_escena: &BTreeSet<&str>,
    ) -> Result<(), MontajeError> {
        let base = format!("camaras[{i}].camera");
        let cam = &plano.camera;
        if !(1.0..=120.0).contains(&cam.fov_deg) {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "El campo de visión no es válido",
                format!("{base}.fov_deg"),
            ));
        }
        let finitas = cam
            .eye
            .iter()
            .chain(cam.target.iter())
            .all(|v| v.is_finite())
            && cam
                .eye_end
                .is_none_or(|fin| fin.iter().all(|v| v.is_finite()))
            && cam.up.is_none_or(|up| up.iter().all(|v| v.is_finite()));
        if !finitas {
            return Err(MontajeError::con_ruta(
                INVALID_DIMENSION,
                "La cámara no tiene una posición válida",
                base.clone(),
            ));
        }
        match cam.modo {
            ModoCamara::Fija if cam.eye_end.is_some() => {
                return Err(MontajeError::con_ruta(
                    INVALID_DIMENSION,
                    "Una cámara fija no declara extremo final",
                    format!("{base}.eye_end"),
                ));
            }
            ModoCamara::Travelling if cam.eye_end.is_none() => {
                return Err(MontajeError::con_ruta(
                    INVALID_DIMENSION,
                    "El travelling necesita un extremo final en eye_end",
                    format!("{base}.eye_end"),
                ));
            }
            ModoCamara::Seguimiento => {
                if cam.eye_end.is_none() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "El seguimiento necesita un extremo final en eye_end",
                        format!("{base}.eye_end"),
                    ));
                }
                if cam.target_actor.is_none() {
                    return Err(MontajeError::con_ruta(
                        INVALID_DIMENSION,
                        "El seguimiento necesita un actor objetivo en target_actor",
                        format!("{base}.target_actor"),
                    ));
                }
            }
            _ => {}
        }
        if let Some(actor) = &cam.target_actor
            && (!valid_id(actor) || !ids_escena.contains(actor.as_str()))
        {
            return Err(MontajeError::con_ruta(
                UNKNOWN_INSTANCE,
                format!("La escena no declara el actor objetivo {actor}"),
                format!("{base}.target_actor"),
            ));
        }
        let ultimo = world_origin + frames - 1;
        for (fotograma, u) in [(world_origin, 0.0f32), (ultimo, 1.0f32)] {
            let resueltas = resolver_en(&self.escena, fotograma);
            let mut ojos: Vec<([f32; 3], &str)> = vec![(cam.eye, "eye")];
            if let Some(fin) = cam.eye_end {
                ojos.push((fin, "eye_end"));
            }
            for (ojo, campo) in &ojos {
                if let Some(id) = camara_en_solido(glam::Vec3::from_array(*ojo), &resueltas) {
                    return Err(MontajeError::con_ruta(
                        CAMERA_INSIDE_SOLID,
                        format!("La cámara está dentro de {id} en el fotograma {fotograma}"),
                        format!("{base}.{campo}"),
                    ));
                }
            }
            camara_en(cam, &resueltas, u)
                .map_err(|e| MontajeError::con_ruta(e.code, e.message, base.clone()))?;
        }
        Ok(())
    }

    /// Cámara declarada para un plano del montaje.
    fn camara_de(&self, id: &str) -> &Camera {
        self.camaras
            .iter()
            .find(|p| p.id == id)
            .map(|p| &p.camera)
            .expect("validar garantiza una cámara por plano")
    }

    /// Regla de continuidad efectiva: la del montaje, o dirección libre con
    /// el umbral por defecto si el montaje no declara ninguna.
    fn regla_continuidad(&self) -> (bool, f32) {
        match &self.pelicula.continuity {
            Some(rule) => (rule.preserve_direction, rule.min_displacement_px),
            None => (false, CUT_DISPLACEMENT_THRESHOLD_PX),
        }
    }
}

/// Manifiesto junto al MP4: `el-paso.mp4` publica `el-paso.manifest.json`.
fn manifest_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.manifest.json")),
        None => dest.with_extension("manifest.json"),
    }
}

/// Reserva un nombre temporal junto al destino, sin pisar nada existente.
/// Mismo criterio que `guide::reserve_temp`, replicado porque allí es privado.
fn reserve_temp(dest: &Path, suffix: &str) -> Result<PathBuf, MontajeError> {
    let dir = dest.parent().map_or_else(|| Path::new("."), Path::new);
    for i in 0..1000u32 {
        let candidate = dir.join(format!(".ensayo.tmp-{}-{i}{suffix}", std::process::id()));
        match fs::File::create_new(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(MontajeError::sin_ruta(
                    IO_ERROR,
                    format!(
                        "No se puede crear el temporal junto a {}: {e}",
                        dest.display()
                    ),
                ));
            }
        }
    }
    Err(MontajeError::sin_ruta(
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

/// Publica un temporal en su destino sin sobrescribir: el enlace duro
/// falla si el destino apareció entretanto. Mismo directorio, mismo volumen.
fn publish(temp: &Path, dest: &Path) -> Result<(), MontajeError> {
    match fs::hard_link(temp, dest) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(MontajeError::sin_ruta(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {}", dest.display()),
        )),
        Err(e) => Err(MontajeError::sin_ruta(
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
                   previo al códec (`dibujar_con`); las medidas geométricas \
                   se conservan antes del códec y nunca se toman del vídeo",
        },
    }
}

/// Muestra de corte del sujeto en un fotograma ya dibujado: proyección del
/// centro, visibilidad del centro por el rayo y píxeles medidos al dibujar.
fn muestra_corte(
    frame: u32,
    p: &crate::film::Placement,
    resueltas: &[Resuelta],
    camara: &super::Camara,
    sujeto: &str,
    medida: &super::Measurement,
) -> CutSample {
    let mundo = resueltas.iter().find(|r| r.id == sujeto).map(|r| r.world);
    let projected = mundo
        .and_then(|p| camara.proyectar(p))
        .map(|(x_px, y_px)| ScreenPosition { x_px, y_px });
    let center_visible = projected.is_some_and(|p| {
        if !(p.x_px >= 0.0 && p.x_px < W as f32 && p.y_px >= 0.0 && p.y_px < H as f32) {
            return false;
        }
        let px = (p.x_px.floor() as usize).min(W - 1);
        let py = (p.y_px.floor() as usize).min(H - 1);
        let rayo = camara.rayo(px, py);
        let mut primero: Option<(f32, &str)> = None;
        for r in resueltas {
            if let Some((t, _)) = impacto(r, camara.eye, rayo)
                && primero.is_none_or(|(mejor, _)| t < mejor)
            {
                primero = Some((t, r.id.as_str()));
            }
        }
        primero.map(|(_, id)| id == sujeto).unwrap_or(false)
    });
    CutSample {
        montage_frame: frame,
        shot: p.shot.id.to_string(),
        local_frame: u16::try_from(p.local_frame).unwrap_or(u16::MAX),
        world_frame: p.world_frame,
        camera_end_cm: p.shot.camera_end_cm,
        projected,
        center_visible,
        isolated_px: medida.isolated_px,
        visible_px: medida.visible_px,
    }
}

/// Datos de la codificación ya cerrada, antes de juzgar cortes ni publicar.
struct Codificado {
    attribution: Vec<FrameAttribution>,
    cortes_muestra: BTreeMap<u32, CutSample>,
    muestras_clave: Vec<MuestraClave>,
}

/// Codifica el ensayo en el temporal y devuelve atribución, muestras de
/// corte y muestras clave. Solo publica si el codificador cierra sin error
/// tras recibir todos los fotogramas; el llamante retira el temporal si falla.
#[allow(clippy::too_many_arguments)]
fn encode(
    doc: &Ensayo,
    temp: &Path,
    program: &Path,
    apariencia: &Apariencia,
    boundary: &BTreeSet<u32>,
    muestras: &BTreeSet<u32>,
) -> Result<Codificado, MontajeError> {
    let fps = doc.pelicula.fps;
    let frames = doc.pelicula.frames();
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
            MontajeError::sin_ruta(
                ENCODER_UNAVAILABLE,
                format!(
                    "No se puede lanzar el codificador {}: {e}. Instala FFmpeg \
                     (libx264) o ajusta PATH; no se publica ningún MP4 parcial",
                    program.display()
                ),
            )
        })?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let mut attribution = Vec::with_capacity(frames as usize);
    let mut cortes_muestra: BTreeMap<u32, CutSample> = BTreeMap::new();
    let mut muestras_clave: Vec<MuestraClave> = Vec::new();
    let sujeto = doc.escena.subject.as_str();
    for frame in 0..frames {
        let p = doc
            .pelicula
            .locate(frame)
            .map_err(|e| film_a_montaje(e, "pelicula"))?;
        let len = p.shot.end - p.shot.start;
        let u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        let resueltas = resolver_en(&doc.escena, p.world_frame);
        let camara = camara_en(doc.camara_de(&p.shot.id), &resueltas, u)?;
        let mut ap = *apariencia;
        ap.instante = apariencia.instante + p.world_frame as f32 / fps as f32;
        let (imagen, medida, _) =
            dibujar_con(&resueltas, &camara, &doc.escena.road, sujeto, &ap, false);
        if let Err(e) = stdin.write_all(&imagen) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            let code = if e.kind() == std::io::ErrorKind::BrokenPipe {
                ENCODER_CLOSED_EARLY
            } else {
                ENCODER_FAILED
            };
            return Err(MontajeError::sin_ruta(
                code,
                format!(
                    "El codificador se cerró al escribir el fotograma {frame}: {e}. \
                     No se publica ningún MP4 parcial"
                ),
            ));
        }
        let fps_f64 = f64::from(fps);
        attribution.push(FrameAttribution {
            frame,
            shot: p.shot.id.to_string(),
            local_frame: p.local_frame,
            world_frame: p.world_frame,
            output_time: f64::from(frame) / fps_f64,
            world_time: f64::from(p.world_frame) / fps_f64,
        });
        if boundary.contains(&frame) {
            cortes_muestra.insert(
                frame,
                muestra_corte(frame, &p, &resueltas, &camara, sujeto, &medida),
            );
        }
        if muestras.contains(&frame) {
            let sujeto_px = resueltas
                .iter()
                .find(|r| r.id == sujeto)
                .and_then(|r| camara.proyectar(r.world))
                .map(|(x, y)| [x, y]);
            muestras_clave.push(MuestraClave {
                frame,
                shot: p.shot.id.to_string(),
                world_frame: p.world_frame,
                posiciones: resueltas
                    .iter()
                    .map(|r| PosicionMuestra {
                        id: r.id.clone(),
                        mundo: r.world.to_array(),
                    })
                    .collect(),
                sujeto_pantalla_px: sujeto_px,
            });
        }
    }
    drop(stdin);
    let status = child.wait().map_err(|e| {
        MontajeError::sin_ruta(
            ENCODER_FAILED,
            format!("No se pudo esperar al codificador: {e}"),
        )
    })?;
    if !status.success() {
        return Err(MontajeError::sin_ruta(
            ENCODER_FAILED,
            format!(
                "El codificador terminó con {} tras {} fotogramas. \
                 No se publica ningún MP4 parcial",
                status,
                attribution.len()
            ),
        ));
    }
    Ok(Codificado {
        attribution,
        cortes_muestra,
        muestras_clave,
    })
}

/// Genera el MP4 del ensayo en `destino` y su manifiesto
/// (`<destino sin .mp4>.manifest.json`). Nunca sobrescribe destinos ni
/// manifiestos existentes; ante cualquier fallo de codificación no publica
/// nada. Un corte invertido no bloquea el ensayo: se publica y se avisa en
/// `EnsayoReport::avisos`, en el manifiesto y en el veredicto `passed`.
pub fn generar(
    doc: &Ensayo,
    destino: &str,
    apariencia: &Apariencia,
) -> Result<EnsayoReport, MontajeError> {
    generar_con_programa(doc, destino, apariencia, Path::new("ffmpeg"))
}

fn generar_con_programa(
    doc: &Ensayo,
    destino: &str,
    apariencia: &Apariencia,
    program: &Path,
) -> Result<EnsayoReport, MontajeError> {
    doc.validar()?;
    let dest_path = Path::new(destino);
    let manifest_path = manifest_path_for(dest_path);
    if dest_path.exists() {
        return Err(MontajeError::sin_ruta(
            DESTINATION_EXISTS,
            format!("El destino ya existe: {destino}"),
        ));
    }
    if manifest_path.exists() {
        return Err(MontajeError::sin_ruta(
            DESTINATION_EXISTS,
            format!("El manifiesto ya existe: {}", manifest_path.display()),
        ));
    }
    let frames = doc.pelicula.frames();
    let fps = doc.pelicula.fps;
    let mut boundary: BTreeSet<u32> = BTreeSet::new();
    for pair in doc.pelicula.shots.windows(2) {
        if pair[0].end - pair[0].start >= 2 {
            boundary.insert(pair[0].end - 2);
        }
        boundary.insert(pair[0].end - 1);
        boundary.insert(pair[1].start);
        if pair[1].end - pair[1].start >= 2 {
            boundary.insert(pair[1].start + 1);
        }
    }
    let muestras: BTreeSet<u32> = doc.muestras.iter().copied().collect();
    let temp_video = reserve_temp(dest_path, ".mp4.part")?;
    let codificado = match encode(doc, &temp_video, program, apariencia, &boundary, &muestras) {
        Ok(datos) => datos,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let Codificado {
        attribution,
        cortes_muestra,
        muestras_clave,
    } = codificado;
    let (required, threshold) = doc.regla_continuidad();
    let toma = |frame: u32| cortes_muestra.get(&frame).cloned();
    let mut cortes: Vec<CutContinuity> = Vec::new();
    for pair in doc.pelicula.shots.windows(2) {
        let before_prev = (pair[0].end - pair[0].start >= 2)
            .then(|| toma(pair[0].end - 2))
            .flatten();
        let before_last = toma(pair[0].end - 1);
        let after_first = toma(pair[1].start);
        let after_next = (pair[1].end - pair[1].start >= 2)
            .then(|| toma(pair[1].start + 1))
            .flatten();
        cortes.push(assess_cut(
            before_prev,
            before_last,
            after_first,
            after_next,
            threshold,
            required,
        ));
    }
    let avisos: Vec<String> = cortes
        .iter()
        .filter(|c| required && c.verdict == CutVerdict::Inverted)
        .map(|c| {
            format!(
                "Dirección invertida en el corte {}→{} (F{}→F{}): el sujeto {} \
                 se mueve en sentido contrario dentro de {} respecto a {}.",
                c.from_shot,
                c.to_shot,
                c.frame_before_cut.unwrap_or(u32::MAX),
                c.frame_after_cut.unwrap_or(u32::MAX),
                doc.escena.subject,
                c.to_shot,
                c.from_shot,
            )
        })
        .collect();
    let passed = !required || avisos.is_empty();
    let shots_report: Vec<EnsayoShot> = doc
        .pelicula
        .shots
        .iter()
        .map(|s| {
            let plano = doc
                .camaras
                .iter()
                .find(|p| p.id == s.id)
                .expect("validar garantiza la cámara");
            EnsayoShot {
                id: s.id.to_string(),
                start: s.start,
                end: s.end,
                frames: s.end - s.start,
                world_origin: s.world_origin,
                world_end: s.world_origin + (s.end - s.start),
                modo: plano.camera.modo.nombre().to_string(),
                nota: plano.nota.clone(),
            }
        })
        .collect();
    let manifest = Manifest {
        schema: MANIFEST_SCHEMA,
        ensayo: doc.name.clone(),
        escena: doc.escena.name.clone(),
        pelicula: doc.pelicula.film.to_string(),
        fps,
        width: W,
        height: H,
        frames,
        duration_seconds: f64::from(frames) / f64::from(fps),
        codec: codec_info(),
        shots: doc
            .pelicula
            .shots
            .iter()
            .map(|s| {
                let cam = doc.camara_de(&s.id);
                let plano = doc
                    .camaras
                    .iter()
                    .find(|p| p.id == s.id)
                    .expect("validar garantiza la cámara");
                ManifestShot {
                    id: s.id.to_string(),
                    start: s.start,
                    end: s.end,
                    frames: s.end - s.start,
                    world_origin: s.world_origin,
                    world_end: s.world_origin + (s.end - s.start),
                    modo: cam.modo.nombre().to_string(),
                    target_actor: cam.target_actor.clone(),
                    eye: cam.eye,
                    eye_end: cam.eye_end,
                    target: cam.target,
                    up: cam.up,
                    fov_deg: cam.fov_deg,
                    nota: plano.nota.clone(),
                }
            })
            .collect(),
        frame_attribution: attribution,
        cortes: cortes.clone(),
        muestras_clave,
        avisos: avisos.clone(),
        notas: vec![
            "pelicula.camera_end_cm es la superficie v1 de Puerto y no se usa \
             en el ensayo; la cámara de cada plano es camaras[].camera."
                .to_string(),
            "pelicula.subject conserva «probe», el sujeto estable que exige \
             film::validate; el sujeto de continuidad del ensayo es \
             escena.subject."
                .to_string(),
            "Las medidas de los cortes y las muestras proceden de la \
             geometría previa al códec; el vídeo decodificado no se usa \
             para medir."
                .to_string(),
        ],
    };
    let temp_manifest = match reserve_temp(dest_path, ".manifest.json.part") {
        Ok(p) => p,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let written = (|| -> Result<(), MontajeError> {
        let mut file = fs::File::create(&temp_manifest).map_err(|e| {
            MontajeError::sin_ruta(
                IO_ERROR,
                format!("No se puede crear el manifiesto temporal: {e}"),
            )
        })?;
        serde_json::to_writer_pretty(&mut file, &manifest).map_err(|e| {
            MontajeError::sin_ruta(IO_ERROR, format!("No se puede escribir el manifiesto: {e}"))
        })?;
        file.write_all(b"\n").map_err(|e| {
            MontajeError::sin_ruta(IO_ERROR, format!("No se puede escribir el manifiesto: {e}"))
        })?;
        file.sync_all().map_err(|e| {
            MontajeError::sin_ruta(IO_ERROR, format!("No se puede cerrar el manifiesto: {e}"))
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
        remove_quiet(dest_path);
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    Ok(EnsayoReport {
        schema: SCHEMA,
        ensayo: doc.name.clone(),
        pelicula: destino.to_string(),
        manifest: manifest_path.display().to_string(),
        fps,
        frames,
        width: W,
        height: H,
        duration_seconds: f64::from(frames) / f64::from(fps),
        passed,
        sujeto: doc.escena.subject.clone(),
        shots: shots_report,
        cortes,
        avisos,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{parse, resolver_en};
    use super::*;
    use crate::planner::CutVerdict;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai014-ensayo-{name}-{}-{n}", std::process::id()));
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

    fn ffmpeg_present() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Ensayo mínimo: dos planos de 4 fotogramas y un sujeto que cruza en +X
    /// a 1 m por fotograma en el reloj del mundo.
    fn mini() -> Ensayo {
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

    /// Centro del sujeto proyectado en un fotograma de salida del documento.
    fn pantalla(doc: &Ensayo, frame: u32) -> Option<(f32, f32)> {
        let p = doc.pelicula.locate(frame).unwrap();
        let len = p.shot.end - p.shot.start;
        let u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        let resueltas = resolver_en(&doc.escena, p.world_frame);
        let camara = camara_en(doc.camara_de(&p.shot.id), &resueltas, u).unwrap();
        let sujeto = resueltas
            .iter()
            .find(|r| r.id == doc.escena.subject)
            .expect("sujeto resuelto");
        camara.proyectar(sujeto.world)
    }

    #[test]
    fn el_mini_ensayo_publica_mp4_y_manifiesto_y_conserva_la_direccion() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            return;
        }
        let dir = tmpdir("mini");
        let dest = dir.join("mini.mp4");
        let report = generar_con_programa(
            &mini(),
            dest.to_str().unwrap(),
            &Apariencia::sin_efectos(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report.frames, 8);
        assert_eq!(report.duration_seconds, 8.0 / 24.0);
        assert!(report.passed, "avisos: {:?}", report.avisos);
        assert_eq!(report.cortes.len(), 1);
        assert_eq!(report.cortes[0].verdict, CutVerdict::Preserved);
        assert_eq!(report.cortes[0].from_shot, "A");
        assert_eq!(report.cortes[0].to_shot, "B");
        assert_eq!(report.cortes[0].frame_before_cut, Some(3));
        assert_eq!(report.cortes[0].frame_after_cut, Some(4));
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        assert_eq!(manifest["schema"], MANIFEST_SCHEMA);
        assert_eq!(manifest["frames"], 8);
        assert_eq!(manifest["frame_attribution"].as_array().unwrap().len(), 8);
        assert_eq!(manifest["frame_attribution"][3]["shot"], "A");
        assert_eq!(manifest["frame_attribution"][4]["shot"], "B");
        assert_eq!(manifest["frame_attribution"][4]["world_frame"], 4);
        assert_eq!(manifest["cortes"][0]["verdict"], "preserved");
        assert_eq!(manifest["muestras_clave"].as_array().unwrap().len(), 2);
        assert!(dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invertir_solo_el_segundo_plano_invierte_el_corte_y_avisa() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificación omitida");
            // La dirección en pantalla se comprueba igual sin codificar.
            let mut doc = mini();
            doc.camaras[1].camera.eye = [0.0, 1.0, -8.0];
            let en_a = pantalla(&doc, 2).unwrap().0 < pantalla(&doc, 3).unwrap().0;
            let en_b = pantalla(&doc, 4).unwrap().0 > pantalla(&doc, 5).unwrap().0;
            assert!(
                en_a && en_b,
                "A debe ir a la derecha y B invertido a la izquierda"
            );
            return;
        }
        let mut doc = mini();
        doc.camaras[1].camera.eye = [0.0, 1.0, -8.0];
        let dir = tmpdir("invertido");
        let dest = dir.join("invertido.mp4");
        let report = generar_con_programa(
            &doc,
            dest.to_str().unwrap(),
            &Apariencia::sin_efectos(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert!(!report.passed);
        assert_eq!(report.cortes[0].verdict, CutVerdict::Inverted);
        assert_eq!(report.avisos.len(), 1);
        assert!(report.avisos[0].contains("A→B"), "{}", report.avisos[0]);
        assert!(report.avisos[0].contains("F3→F4"), "{}", report.avisos[0]);
        // El ensayo invertido también se publica: es un ensayo, no un examen.
        assert!(dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn destino_ocupado_queda_intacto_y_sin_codificador_no_hay_parciales() {
        let dir = tmpdir("ocupado");
        let dest = dir.join("mini.mp4");
        fs::write(&dest, b"original").unwrap();
        let err = generar_con_programa(
            &mini(),
            dest.to_str().unwrap(),
            &Apariencia::sin_efectos(),
            Path::new("ffmpeg"),
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        assert_eq!(leftovers(&dir), ["mini.mp4"]);
        let _ = fs::remove_dir_all(&dir);

        let dir = tmpdir("ausente");
        let dest = dir.join("mini.mp4");
        let err = generar_con_programa(
            &mini(),
            dest.to_str().unwrap(),
            &Apariencia::sin_efectos(),
            Path::new("/nonexistent/ffmpeg-sai014-xyz"),
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE);
        assert!(!dest.exists());
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn la_opcion_ensayo_se_interpreta_y_no_se_combina_con_la_vista_previa() {
        let o = parse(&[
            "examples/el-paso-ensayo.json".into(),
            "--ensayo".into(),
            "/tmp/el-paso.mp4".into(),
        ])
        .unwrap();
        assert_eq!(o.ensayo.as_deref(), Some("/tmp/el-paso.mp4"));
        assert!(
            parse(&[
                "examples/el-paso-ensayo.json".into(),
                "--ensayo=/tmp/el-paso.mp4".into(),
                "--preview=/tmp/extra.jpg".into(),
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "examples/el-paso-ensayo.json".into(),
                "--ensayo=/tmp/el-paso.mp4".into(),
                "--fotograma=576".into(),
            ])
            .is_err()
        );
        assert!(parse(&["examples/el-paso-ensayo.json".into(), "--ensayo".into()]).is_err());
    }

    fn el_paso() -> Ensayo {
        serde_json::from_str(include_str!("../../examples/el-paso-ensayo.json")).unwrap()
    }

    fn mundo_en(doc: &Ensayo, fotograma: u32, id: &str) -> glam::Vec3 {
        resolver_en(&doc.escena, fotograma)
            .iter()
            .find(|r| r.id == id)
            .expect("instancia resuelta")
            .world
    }

    /// SAI-014 AC1/AC2/AC3 en la geometría previa al códec: intervalos y
    /// cámaras del documento real, poses separadas antes de F576 y unidas
    /// en F576, parada del carro hasta F720 y dirección en F815–F817.
    #[test]
    fn el_paso_cumple_los_hechos_medibles_de_los_ac() {
        let doc = el_paso();
        doc.validar().unwrap();
        assert_eq!(doc.pelicula.fps, 24);
        assert_eq!(doc.pelicula.frames(), 960);
        let ids: Vec<&str> = doc.pelicula.shots.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "S01", "S02", "S03", "S04", "S05", "S06", "S07", "S08", "S09", "S10", "S11", "S12",
                "S13"
            ]
        );
        assert_eq!(doc.camaras.len(), 13);
        // S09 es el cenital literal del guion ya ejercido en modulos.json.
        let s09 = doc.camaras.iter().find(|p| p.id == "S09").unwrap();
        assert_eq!(s09.camera.eye, [0.0, 24.0, 0.0]);
        assert_eq!(s09.camera.target, [0.0, 0.0, 0.0]);
        assert_eq!(s09.camera.up, Some([0.0, 0.0, -1.0]));
        assert_eq!(s09.camera.modo, ModoCamara::Fija);
        // AC2 (mundo): en F480 los tres centros están separados en Z; en
        // F575 la frenada suave ya los deja a menos de un milímetro de la
        // junta, todavía sin tocarla; en F576 los tres están en z = 0.
        for id in ["M1", "M2", "M3"] {
            assert!(
                mundo_en(&doc, 480, id).z.abs() >= 1.0,
                "{id} separado en F480: {}",
                mundo_en(&doc, 480, id).z
            );
            let z575 = mundo_en(&doc, 575, id).z;
            assert!(z575 != 0.0 && z575.abs() < 0.001, "{id} en F575: {z575}");
            assert_eq!(mundo_en(&doc, 576, id).z, 0.0, "{id} unido en F576");
        }
        // En F576 los tres módulos y el carro caen dentro del cenital.
        for id in ["M1", "M2", "M3", "carro"] {
            let p = doc.pelicula.locate(576).unwrap();
            let resueltas = resolver_en(&doc.escena, p.world_frame);
            let camara = camara_en(doc.camara_de("S09"), &resueltas, 0.0).unwrap();
            let centro = resueltas.iter().find(|r| r.id == id).unwrap().world;
            let (px, py) = camara.proyectar(centro).expect("centro ante la cámara");
            assert!(
                (0.0..W as f32).contains(&px) && (0.0..H as f32).contains(&py),
                "{id} dentro del cenital en F576: ({px}, {py})"
            );
        }
        // AC3 (mundo): el carro no se mueve hasta el cierre en F720.
        assert_eq!(mundo_en(&doc, 719, "carro").x, -11.0);
        assert_eq!(mundo_en(&doc, 720, "carro").x, -11.0);
        for (frame, esperado) in [(815u32, -0.625f32), (816, -0.5), (817, -0.375)] {
            let x = mundo_en(&doc, frame, "carro").x;
            assert!(
                (x - esperado).abs() < 1e-4,
                "carro en F{frame}: {x} (esperado {esperado})"
            );
        }
        // AC3 (pantalla): el centro avanza a la derecha dentro de S11 y
        // dentro de S12; invertir solo S12 lo manda a la izquierda.
        let dx_s11 = pantalla(&doc, 815).unwrap().0 - pantalla(&doc, 814).unwrap().0;
        let dx_s12 = pantalla(&doc, 817).unwrap().0 - pantalla(&doc, 816).unwrap().0;
        assert!(dx_s11 > 0.25, "S11 derecha en F815: {dx_s11}");
        assert!(dx_s12 > 0.25, "S12 derecha en F816: {dx_s12}");
        let mut invertido = doc.clone();
        for plano in invertido.camaras.iter_mut().filter(|p| p.id == "S12") {
            plano.camera.eye[2] = -11.0;
            if let Some(fin) = plano.camera.eye_end.as_mut() {
                fin[2] = -11.0;
            }
        }
        let dx_inv = pantalla(&invertido, 817).unwrap().0 - pantalla(&invertido, 816).unwrap().0;
        assert!(dx_inv < -0.25, "S12 invertida a la izquierda: {dx_inv}");
        // El carro también se ve (no recortado) en ambos lados del corte.
        for frame in [815u32, 816] {
            let (px, py) = pantalla(&doc, frame).expect("carro ante la cámara");
            assert!(
                (0.0..W as f32).contains(&px) && (0.0..H as f32).contains(&py),
                "carro en pantalla en F{frame}: ({px}, {py})"
            );
        }
    }

    /// Volcado opcional (SAI014_DUMP_DIR) de RGB previos al códec de
    /// F575/F576/F815/F816 de El paso, para revisión externa de stills.
    #[test]
    fn volcar_rgb_previos_al_codec() {
        let Ok(dir) = std::env::var("SAI014_DUMP_DIR") else {
            return;
        };
        let doc = el_paso();
        doc.validar().unwrap();
        for frame in [575u32, 576, 720, 815, 816] {
            let p = doc.pelicula.locate(frame).unwrap();
            let len = p.shot.end - p.shot.start;
            let u = p.local_frame as f32 / (len - 1) as f32;
            let resueltas = resolver_en(&doc.escena, p.world_frame);
            let camara = camara_en(doc.camara_de(&p.shot.id), &resueltas, u).unwrap();
            let (imagen, _, _) = dibujar_con(
                &resueltas,
                &camara,
                &doc.escena.road,
                &doc.escena.subject,
                &Apariencia::sin_efectos(),
                false,
            );
            fs::write(Path::new(&dir).join(format!("F{frame}.rgb")), imagen).unwrap();
        }
    }
}
