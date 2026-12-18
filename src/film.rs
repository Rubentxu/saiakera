//! Montaje de planos sobre un mundo compartido.
//!
//! Una película declara sus planos en orden de salida. Cada plano lleva su
//! intervalo [inicio, fin), su origen en el reloj del mundo y su cámara. La
//! cámara puede cambiar al cortar; el mundo no se reinicia: el sujeto sigue
//! el reloj del mundo y solo la cámara cambia de plano.
use crate::planner::{Diagnostic, Occlusion};
use crate::scene::{H, Layout, Surface, View, W};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;

/// Identificador del esquema de la película.
pub const SCHEMA: &str = "saiakera.film.v1";

/// La película no se puede leer o no cumple el contrato.
pub const INVALID_SCENE: &str = "invalid_scene";
/// Los argumentos del comando no son utilizables.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// El fotograma pedido está fuera del montaje.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Hay un hueco entre planos del montaje.
pub const GAP_IN_TIMELINE: &str = "gap_in_timeline";
/// Dos planos del montaje se solapan.
pub const OVERLAPPING_SHOTS: &str = "overlapping_shots";
/// Un identificador de plano está repetido.
pub const DUPLICATE_SHOT_ID: &str = "duplicate_shot_id";

/// Error de la película con código estable para el cliente.
#[derive(Debug, Clone)]
pub struct FilmError {
    /// Código estable, legible sin interpretar texto humano.
    pub code: &'static str,
    /// Explicación para la persona que lee el error.
    pub message: String,
}
impl FilmError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for FilmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for FilmError {}
impl Serialize for FilmError {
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

/// Una película: planos en orden sobre un mundo compartido.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Film {
    pub version: u8,
    /// Identificador de la película.
    pub film: String,
    /// Fotogramas por segundo del montaje.
    pub fps: u16,
    /// Planos del montaje, en orden de salida.
    pub shots: Vec<Shot>,
}

/// Un plano del montaje.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    /// Identificador único del plano.
    pub id: String,
    /// Primer fotograma del plano en el montaje.
    pub start: u16,
    /// Último fotograma del plano en el montaje, exclusivo.
    pub end: u16,
    /// Fotograma del mundo en el que arranca el plano.
    pub world_origin: u32,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
}

/// Posición en el espacio.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
impl From<Vec3> for Point {
    fn from(v: Vec3) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

/// Medida geométrica del sujeto en un fotograma del montaje.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ShotMeasurement {
    /// Píxeles del sujeto dentro del fotograma.
    pub isolated_px: u32,
    /// Píxeles del sujeto que se ven.
    pub visible_px: u32,
    /// Si el sujeto toca el borde del encuadre.
    pub clipped: bool,
    /// Estado geométrico del sujeto en el fotograma.
    pub diagnostic: Diagnostic,
    /// Qué tapa al sujeto en el fotograma, si algo lo tapa.
    pub occlusion: Option<Occlusion>,
}

/// Consulta de un fotograma del montage.
#[derive(Clone, Debug, Serialize)]
pub struct FrameQuery {
    /// Identificador del esquema de la consulta.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: String,
    /// Fotogramas por segundo del montaje.
    pub fps: u16,
    /// Plano al que pertenece el fotograma.
    pub shot: String,
    /// Fotograma dentro del plano.
    pub local_frame: u16,
    /// Fotograma del mundo.
    pub world_frame: u32,
    /// Tiempo del mundo, en segundos.
    pub world_time: f64,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
    /// Posición de la cámara.
    pub eye: Point,
    /// Posición del sujeto en el mundo.
    pub probe: Point,
    /// Medida del sujeto en este fotograma.
    pub measurement: ShotMeasurement,
}

/// Plano del montaje, con su intervalo y su origen en el mundo.
#[derive(Clone, Debug, Serialize)]
pub struct ShotInfo {
    pub id: String,
    /// Primer fotograma del plano en el montaje.
    pub start: u16,
    /// Último fotograma del plano en el montaje, exclusivo.
    pub end: u16,
    /// Fotogramas del plano.
    pub frames: u16,
    /// Fotograma del mundo en el que arranca el plano.
    pub world_origin: u32,
    /// Fotograma del mundo en el que termina el plano, exclusivo.
    pub world_end: u32,
    /// Recorrido final de la cámara del plano, en centímetros.
    pub camera_end_cm: u16,
}
impl From<&Shot> for ShotInfo {
    fn from(s: &Shot) -> Self {
        Self {
            id: s.id.clone(),
            start: s.start,
            end: s.end,
            frames: s.end - s.start,
            world_origin: s.world_origin,
            world_end: s.world_origin + u32::from(s.end - s.start),
            camera_end_cm: s.camera_end_cm,
        }
    }
}

/// Corte entre dos planos: el último fotograma del anterior y el primero del
/// siguiente, con el mismo reloj.
#[derive(Clone, Debug, Serialize)]
pub struct Cut {
    /// Identificador del plano anterior.
    pub from: String,
    /// Identificador del plano siguiente.
    pub to: String,
    /// Último fotograma del plano anterior.
    pub before: FrameQuery,
    /// Primer fotograma del plano siguiente.
    pub after: FrameQuery,
}

/// Informe del montaje.
#[derive(Clone, Debug, Serialize)]
pub struct FilmReport {
    /// Identificador del esquema de la película.
    pub schema: &'static str,
    /// Identificador de la película.
    pub film: String,
    /// Fotogramas por segundo del montaje.
    pub fps: u16,
    /// Fotogramas del montaje.
    pub frames: u32,
    /// Planos del montaje, en orden de salida.
    pub shots: Vec<ShotInfo>,
    /// Cortes entre planos, con la consulta de sus dos lados.
    pub cuts: Vec<Cut>,
}

/// Ubicación de un fotograma del montaje.
#[derive(Clone, Debug)]
pub struct Placement {
    /// Plano al que pertenece el fotograma.
    pub shot: Shot,
    /// Fotograma dentro del plano.
    pub local_frame: u16,
    /// Fotograma del mundo.
    pub world_frame: u32,
}

/// Identificadores de plano y de película: los mismos límites que en v1.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

impl Film {
    /// Valida el montaje: orden de salida, huecos, solapes e identificadores.
    pub fn validate(&self) -> Result<(), FilmError> {
        if self.version != 1 {
            return Err(FilmError::new(
                INVALID_SCENE,
                "Solo se admite la versión 1 de la película",
            ));
        }
        if !valid_id(&self.film) {
            return Err(FilmError::new(
                INVALID_SCENE,
                "Identificador de película incorrecto",
            ));
        }
        if !(1..=60).contains(&self.fps) {
            return Err(FilmError::new(INVALID_SCENE, "Frecuencia no válida"));
        }
        if self.shots.is_empty() || self.shots.len() > 64 {
            return Err(FilmError::new(
                INVALID_SCENE,
                "Una película lleva entre 1 y 64 planos",
            ));
        }
        let mut ids: BTreeSet<&str> = BTreeSet::new();
        let mut expected = 0u16;
        for shot in &self.shots {
            if !valid_id(&shot.id) {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!("Identificador de plano incorrecto: {}", shot.id),
                ));
            }
            if !ids.insert(shot.id.as_str()) {
                return Err(FilmError::new(
                    DUPLICATE_SHOT_ID,
                    format!("El plano {} está repetido", shot.id),
                ));
            }
            if shot.end <= shot.start {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!("El plano {} no tiene fotogramas", shot.id),
                ));
            }
            if shot.camera_end_cm > 900 {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!("La cámara del plano {} supera el carril de 900 cm", shot.id),
                ));
            }
            if shot.world_origin + u32::from(shot.end - shot.start) > u32::from(u16::MAX) {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!(
                        "El reloj del mundo del plano {} no cabe en un plano",
                        shot.id
                    ),
                ));
            }
            if shot.start < expected {
                return Err(FilmError::new(
                    OVERLAPPING_SHOTS,
                    format!("El plano {} se solapa con el anterior", shot.id),
                ));
            }
            if shot.start > expected {
                return Err(FilmError::new(
                    GAP_IN_TIMELINE,
                    format!("Faltan fotogramas entre {} y {}", expected, shot.start),
                ));
            }
            expected = shot.end;
        }
        Ok(())
    }

    /// Fotogramas del montaje.
    pub fn frames(&self) -> u32 {
        u32::from(self.shots.last().map_or(0, |s| s.end))
    }

    /// Localiza el fotograma del montaje: plano, fotograma local y mundo.
    pub fn locate(&self, frame: u32) -> Result<Placement, FilmError> {
        for shot in &self.shots {
            if frame >= u32::from(shot.start) && frame < u32::from(shot.end) {
                let local = (frame - u32::from(shot.start)) as u16;
                return Ok(Placement {
                    shot: shot.clone(),
                    local_frame: local,
                    world_frame: shot.world_origin + u32::from(local),
                });
            }
        }
        Err(FilmError::new(
            FRAME_OUT_OF_RANGE,
            format!(
                "El fotograma {frame} está fuera del montaje de {} fotogramas",
                self.frames()
            ),
        ))
    }

    /// Vista del mundo en un fotograma del montaje. La cámara avanza con el
    /// fotograma local del plano; el sujeto y el fondo siguen el reloj del
    /// mundo, para que el corte no reinicie el mundo.
    fn view_of(&self, p: &Placement) -> View {
        let frames = p.shot.end - p.shot.start;
        let layout = Layout::puerto();
        let mut view = View::with_layout(
            p.local_frame,
            frames,
            self.fps,
            p.shot.camera_end_cm,
            layout,
        );
        // El reloj del mundo es de la escena: se le pide la sonda y el fondo
        // de ese instante y el plano se los queda.
        let world = View::with_layout(
            p.world_frame as u16,
            frames,
            self.fps,
            p.shot.camera_end_cm,
            layout,
        );
        view.drone = world.drone;
        view.seconds = world.seconds;
        view
    }

    /// Consulta un fotograma del montaje.
    pub fn query(&self, frame: u32) -> Result<FrameQuery, FilmError> {
        let p = self.locate(frame)?;
        let view = self.view_of(&p);
        Ok(FrameQuery {
            schema: "saiakera.film.frame.v1",
            film: self.film.clone(),
            fps: self.fps,
            shot: p.shot.id.clone(),
            local_frame: p.local_frame,
            world_frame: p.world_frame,
            world_time: p.world_frame as f64 / f64::from(self.fps),
            camera_end_cm: p.shot.camera_end_cm,
            eye: view.eye.into(),
            probe: view.drone.into(),
            measurement: measure(&view),
        })
    }

    /// Informe del montaje con la consulta de los dos lados de cada corte.
    pub fn report(&self) -> Result<FilmReport, FilmError> {
        let mut cuts = Vec::new();
        for pair in self.shots.windows(2) {
            cuts.push(Cut {
                from: pair[0].id.clone(),
                to: pair[1].id.clone(),
                before: self.query(u32::from(pair[0].end - 1))?,
                after: self.query(u32::from(pair[1].start))?,
            });
        }
        Ok(FilmReport {
            schema: SCHEMA,
            film: self.film.clone(),
            fps: self.fps,
            frames: self.frames(),
            shots: self.shots.iter().map(ShotInfo::from).collect(),
            cuts,
        })
    }
}

/// Lee el número de fotograma de un argumento.
pub fn parse_frame(text: &str) -> Result<u32, FilmError> {
    text.parse::<u32>().map_err(|_| {
        FilmError::new(
            INVALID_ARGUMENT,
            format!("El fotograma {text} no es un número"),
        )
    })
}

/// Lee la película de un fichero y la valida.
pub fn load(path: &str) -> Result<Film, FilmError> {
    let raw = fs::read(path)
        .map_err(|e| FilmError::new(INVALID_SCENE, format!("No se puede leer {path}: {e}")))?;
    let film: Film = serde_json::from_slice(&raw).map_err(|e| {
        FilmError::new(
            INVALID_SCENE,
            format!("La película no cumple el contrato: {e}"),
        )
    })?;
    film.validate()?;
    Ok(film)
}

/// Medida geométrica del sujeto en un fotograma. Misma regla que el
/// planificador: manda el objeto más cercano y el pilar gana el empate.
fn measure(view: &View) -> ShotMeasurement {
    let mut isolated_px = 0u32;
    let mut visible_px = 0u32;
    let mut clipped = false;
    let mut blocked_px = [0u32; 2];
    let mut blocked_depth = [f32::INFINITY; 2];
    for y in 0..H {
        for x in 0..W {
            let s = view.sample(x, y);
            if s.drone_t.is_none() {
                continue;
            }
            isolated_px += 1;
            if s.visible() {
                visible_px += 1;
            } else if let Some((surface, t)) = s.occluder() {
                let i = surface.index();
                blocked_px[i] += 1;
                blocked_depth[i] = blocked_depth[i].min(t);
            }
            clipped |= x == 0 || y == 0 || x == W - 1 || y == H - 1;
        }
    }
    let diagnostic = if isolated_px == 0 {
        Diagnostic::NoSubject
    } else if visible_px == 0 {
        Diagnostic::Covered
    } else if clipped {
        Diagnostic::Clipped
    } else if visible_px < isolated_px {
        Diagnostic::Partial
    } else {
        Diagnostic::Clear
    };
    ShotMeasurement {
        isolated_px,
        visible_px,
        clipped,
        diagnostic,
        occlusion: occlusion_of(&blocked_px, &blocked_depth),
    }
}

/// Primitiva que tapa más píxeles. Empate: la más cercana y, si también
/// empata, la primera del catálogo.
fn occlusion_of(px: &[u32; 2], depth: &[f32; 2]) -> Option<Occlusion> {
    let mut best: Option<(Surface, u32, f32)> = None;
    for surface in [Surface::Pier, Surface::Drone] {
        let i = surface.index();
        if px[i] == 0 {
            continue;
        }
        let candidate = (surface, px[i], depth[i]);
        let better = match best {
            None => true,
            Some((_, best_px, best_depth)) => {
                candidate.1 > best_px || (candidate.1 == best_px && candidate.2 < best_depth)
            }
        };
        if better {
            best = Some(candidate);
        }
    }
    best.map(|(surface, px, depth)| Occlusion {
        by: surface.id(),
        depth_cm: (100.0 * depth).round() as u32,
        px,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::Brief;

    /// El ejemplo editable del montaje de dos vistas.
    fn film() -> Film {
        serde_json::from_str(include_str!("../examples/two-views.json")).unwrap()
    }

    /// Dos consultas describen el mismo fotograma si coinciden sus datos.
    fn same(a: &FrameQuery, b: &FrameQuery) -> bool {
        a.shot == b.shot
            && a.local_frame == b.local_frame
            && a.world_frame == b.world_frame
            && a.world_time == b.world_time
            && a.eye == b.eye
            && a.probe == b.probe
            && a.measurement.isolated_px == b.measurement.isolated_px
            && a.measurement.visible_px == b.measurement.visible_px
            && a.measurement.clipped == b.measurement.clipped
            && a.measurement.diagnostic == b.measurement.diagnostic
    }

    #[test]
    fn el_ejemplo_declara_a_y_b_a_24_fps() {
        let f = film();
        f.validate().unwrap();
        assert_eq!(f.fps, 24);
        assert_eq!(f.shots.len(), 2);
        assert_eq!((f.shots[0].start, f.shots[0].end), (0, 60));
        assert_eq!((f.shots[1].start, f.shots[1].end), (60, 120));
        assert_eq!(f.frames(), 120);
        // El informe consulta los dos lados del corte.
        let report = f.report().unwrap();
        assert_eq!(report.cuts.len(), 1);
        assert_eq!(report.cuts[0].from, "A");
        assert_eq!(report.cuts[0].to, "B");
        assert_eq!(report.cuts[0].before.local_frame, 59);
        assert_eq!(report.cuts[0].after.local_frame, 0);
    }

    #[test]
    fn f59_es_a59_y_f60_es_b0_con_mundo_60() {
        let f = film();
        let a59 = f.query(59).unwrap();
        assert_eq!(a59.shot, "A");
        assert_eq!(a59.local_frame, 59);
        assert_eq!(a59.world_frame, 59);
        assert_eq!(a59.world_time, 59.0 / 24.0);
        let b0 = f.query(60).unwrap();
        assert_eq!(b0.shot, "B");
        assert_eq!(b0.local_frame, 0);
        assert_eq!(b0.world_frame, 60);
        assert_eq!(b0.world_time, 60.0 / 24.0);
    }

    #[test]
    fn el_orden_de_consulta_no_altera_las_posiciones() {
        let f = film();
        let primero = f.query(60).unwrap();
        let medio = f.query(59).unwrap();
        let segundo = f.query(60).unwrap();
        assert!(same(&primero, &segundo));
        // El recorrido secuencial da las mismas posiciones.
        let mut seq = Vec::new();
        for frame in 0..f.frames() {
            seq.push(f.query(frame).unwrap());
        }
        assert!(same(&seq[60], &primero));
        assert!(same(&seq[59], &medio));
        assert!(same(&seq[60], &segundo));
    }

    #[test]
    fn f120_un_hueco_un_solape_y_un_id_repetido_dan_errores_identificables() {
        let f = film();
        assert_eq!(f.query(120).unwrap_err().code, FRAME_OUT_OF_RANGE);
        let hueco = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    start: 62,
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(hueco.validate().unwrap_err().code, GAP_IN_TIMELINE);
        let solape = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    start: 58,
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(solape.validate().unwrap_err().code, OVERLAPPING_SHOTS);
        let repetido = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    id: "A".into(),
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(repetido.validate().unwrap_err().code, DUPLICATE_SHOT_ID);
    }

    #[test]
    fn el_mundo_no_se_reinicia_al_cortar() {
        let f = film();
        let b0 = f.query(60).unwrap();
        // El mismo instante del mundo, con una sola cámara de 120 fotogramas.
        let mut continuo = f.clone();
        continuo.shots = vec![Shot {
            id: "X".into(),
            start: 0,
            end: 120,
            world_origin: 0,
            camera_end_cm: 200,
        }];
        continuo.validate().unwrap();
        let x60 = continuo.query(60).unwrap();
        // La sonda está en el mismo punto del mundo: cambia la cámara, no el mundo.
        assert_eq!(b0.probe, x60.probe);
        assert_eq!(b0.world_frame, x60.world_frame);
        // La cámara sí cambia: B0 recorre su propio carril desde el origen.
        assert_ne!(b0.eye, x60.eye);
        // Y el mundo no vuelve a empezar: B0 no está donde estaba A0.
        let a0 = f.query(0).unwrap();
        assert_ne!(b0.probe, a0.probe);
    }

    #[test]
    fn la_medida_del_monte_coincide_con_la_lectura_v1() {
        let f = film();
        // El plano A es una escena v1 de 60 fotogramas con la misma cámara.
        let b = Brief {
            preference: None,
            version: 1,
            shot: "puerto-01".into(),
            fps: 24,
            frames: 60,
            camera_end_cm: 200,
            candidate_ends_cm: vec![],
            keep_hidden_until: 1,
            max_visible_before_pct: 0,
            show_from: 3,
            min_visible_pct: 90,
            min_screen_pct: 3,
        };
        b.validate().unwrap();
        let e = b.evaluate_with_layout(200, Layout::puerto());
        for (local, m) in e.samples.iter().enumerate() {
            let q = f.query(local as u32).unwrap();
            assert_eq!(q.shot, "A");
            assert_eq!(q.local_frame, local as u16);
            assert_eq!(q.measurement.isolated_px, m.isolated_px);
            assert_eq!(q.measurement.visible_px, m.visible_px);
            assert_eq!(q.measurement.clipped, m.clipped);
            assert_eq!(q.measurement.diagnostic, m.diagnostic);
            assert_eq!(
                q.measurement.occlusion.map(|o| (o.by, o.depth_cm, o.px)),
                m.occlusion.map(|o| (o.by, o.depth_cm, o.px))
            );
        }
    }

    #[test]
    fn la_entrada_de_pelicula_se_distingue_de_v1() {
        // El esquema de la película no acepta una escena v1 ni al revés.
        assert!(serde_json::from_str::<Film>(include_str!("../examples/puerto.json")).is_err());
        assert!(serde_json::from_str::<Brief>(include_str!("../examples/two-views.json")).is_err());
    }
}
