//! El contrato no acepta cambios de umbrales a través de un parche.
use crate::scene::{H, Layout, Surface, View, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Preferencia que la dirección declara al elegir entre candidatas válidas.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preference {
    /// Recorrido mínimo: la candidata válida más cercana al final original.
    MinimalTravel,
    /// Margen de un fotograma: la candidata válida que conserva la revelación
    /// aunque la revelación se adelante un fotograma.
    OneFrameMargin,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub version: u8,
    pub shot: String,
    pub fps: u16,
    pub frames: u16,
    pub camera_end_cm: u16,
    pub candidate_ends_cm: Vec<u16>,
    /// Intervalo oculto [0, keep_hidden_until).
    pub keep_hidden_until: u16,
    pub max_visible_before_pct: u8,
    /// Intervalo de revelación [show_from, frames).
    pub show_from: u16,
    pub min_visible_pct: u8,
    pub min_screen_pct: u8,
    /// Preferencia de selección entre las candidatas válidas. Si no se declara,
    /// se aplica el desempate v1: la válida más cercana al final original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preference: Option<Preference>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Patch {
    SetCameraEnd {
        shot: String,
        base_revision: String,
        end_cm: u16,
    },
}
/// Estado geométrico del sujeto en un fotograma. El orden refleja la
/// gravedad del hecho: sin sujeto, tapado, recortado, tapado en parte, libre.
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Diagnostic {
    /// El sujeto no se proyecta en el fotograma.
    NoSubject,
    /// El sujeto está completamente tapado.
    Covered,
    /// El sujeto toca el borde del fotograma.
    Clipped,
    /// Una parte del sujeto queda tapada.
    Partial,
    /// El sujeto se ve entero y sin recorte.
    Clear,
}
/// Identificación de la primitiva opaca que tapa al sujeto.
#[derive(Debug, Serialize, Clone, Copy)]
pub struct Occlusion {
    /// Identificador de la primitiva que tapa.
    pub by: &'static str,
    /// Profundidad del punto tapado más cercano a la cámara, en centímetros.
    pub depth_cm: u32,
    /// Píxeles del sujeto tapados por esa primitiva.
    pub px: u32,
}
#[derive(Debug, Serialize, Clone, Copy)]
pub struct Measurement {
    pub frame: u16,
    pub isolated_px: u32,
    pub visible_px: u32,
    pub clipped: bool,
    /// Estado geométrico del sujeto en el fotograma.
    pub diagnostic: Diagnostic,
    /// Qué tapa al sujeto en el fotograma, si algo lo tapa.
    pub occlusion: Option<Occlusion>,
}
impl Measurement {
    pub fn pct(&self) -> Option<f64> {
        (self.isolated_px > 0).then(|| 100.0 * self.visible_px as f64 / self.isolated_px as f64)
    }
    fn failure(&self, b: &Brief) -> Option<&'static str> {
        failure_at(
            self,
            u32::from(self.frame),
            u32::from(b.keep_hidden_until),
            b.max_visible_before_pct,
            u32::from(b.show_from),
            b.min_visible_pct,
            b.min_screen_pct,
        )
    }
}
/// Motivo de fallo de un fotograma bajo una ventana oculta y una de
/// revelación expresadas en el reloj que manda en `at`.
///
/// En v1 el reloj es el fotograma del plano. El montaje pasa el fotograma
/// de mundo o de salida, según el reloj declarado en sus reglas, sin
/// cambiar la regla geométrica.
pub fn failure_at(
    m: &Measurement,
    at: u32,
    keep_hidden_until: u32,
    max_visible_before_pct: u8,
    show_from: u32,
    min_visible_pct: u8,
    min_screen_pct: u8,
) -> Option<&'static str> {
    let v = 100 * m.visible_px;
    let area = m.isolated_px;
    if area == 0 {
        Some("out_of_view")
    } else if m.clipped {
        Some("clipped")
    } else if at < keep_hidden_until && v > u32::from(max_visible_before_pct) * area {
        Some("early_reveal")
    } else if at >= show_from && v < u32::from(min_visible_pct) * area {
        Some("occluded")
    } else if at >= show_from && v < u32::from(min_screen_pct) * (W * H) as u32 {
        Some("too_small")
    } else {
        None
    }
}
#[derive(Debug, Serialize)]
pub struct Evaluation {
    pub end_cm: u16,
    pub passed: bool,
    pub first_failure: Option<(u16, &'static str)>,
    pub failed_frames: u16,
    pub hidden_max_pct: f64,
    pub reveal_min_pct: f64,
    /// Fotograma donde se alcanza el mínimo de visibilidad de la revelación.
    pub reveal_min_pct_frame: u16,
    pub reveal_min_screen_pct: f64,
    /// Fotograma donde se alcanza la ocupación mínima de la revelación.
    pub reveal_min_screen_pct_frame: u16,
    /// Fotogramas que la revelación puede adelantarse sin romper el contrato.
    pub margin_frames: u16,
    /// Fotograma desde el que la revelación sería viable si se desplazara el
    /// plazo. Alternativa temporal: no entra en el parche de cámara.
    pub viable_from: Option<u16>,
    /// Qué tapa al sujeto en el primer fotograma fallido.
    pub first_failure_occlusion: Option<Occlusion>,
    /// Primitiva que tapa más píxeles en todo el plano.
    pub occluder: Option<&'static str>,
    /// Píxeles tapados por esa primitiva en todo el plano.
    pub occluder_px: u32,
    pub samples: Vec<Measurement>,
}
#[derive(Serialize)]
pub struct Plan {
    pub base_revision: String,
    pub status: &'static str,
    /// Preferencia aplicada, si la escena la declara.
    pub preference: Option<Preference>,
    pub candidates: Vec<Summary>,
    pub patch: Option<Patch>,
    /// Mejor explicación de fallo cuando ninguna candidata cumple.
    pub failure: Option<Failure>,
}
/// Mejor explicación de fallo de un conjunto de candidatas sin solución.
#[derive(Serialize)]
pub struct Failure {
    /// Candidata que más se acerca a cumplir.
    pub end_cm: u16,
    /// Primer fotograma que incumple.
    pub frame: u16,
    /// Motivo del incumplimiento.
    pub reason: &'static str,
    /// Fotograma desde el que la revelación sería viable si se desplazara el
    /// plazo. Alternativa temporal: no entra en el parche de cámara.
    pub viable_from: Option<u16>,
}
#[derive(Serialize)]
pub struct Summary {
    pub end_cm: u16,
    passed: bool,
    failed_frames: u16,
    first_failure: Option<(u16, &'static str)>,
    hidden_max_pct: f64,
    reveal_min_pct: f64,
    /// Fotograma donde se alcanza el mínimo de visibilidad de la revelación.
    reveal_min_pct_frame: u16,
    reveal_min_screen_pct: f64,
    /// Fotograma donde se alcanza la ocupación mínima de la revelación.
    reveal_min_screen_pct_frame: u16,
    /// Fotogramas que la revelación puede adelantarse sin romper el contrato.
    margin_frames: u16,
    /// Fotograma desde el que la revelación sería viable si se desplazara el
    /// plazo. Alternativa temporal: no entra en el parche de cámara.
    viable_from: Option<u16>,
    /// Qué tapa al sujeto en el primer fotograma fallido de la candidata.
    first_failure_occlusion: Option<Occlusion>,
}
impl From<&Evaluation> for Summary {
    fn from(e: &Evaluation) -> Self {
        Self {
            end_cm: e.end_cm,
            passed: e.passed,
            failed_frames: e.failed_frames,
            first_failure: e.first_failure,
            hidden_max_pct: e.hidden_max_pct,
            reveal_min_pct: e.reveal_min_pct,
            reveal_min_pct_frame: e.reveal_min_pct_frame,
            reveal_min_screen_pct: e.reveal_min_screen_pct,
            reveal_min_screen_pct_frame: e.reveal_min_screen_pct_frame,
            margin_frames: e.margin_frames,
            viable_from: e.viable_from,
            first_failure_occlusion: e.first_failure_occlusion,
        }
    }
}
/// Primitiva que tapa más píxeles. Empate: la más cercana y, si también empata,
/// la primera del catálogo.
fn dominant(px: &[u32; 2], depth: &[f32; 2]) -> Option<(Surface, u32, f32)> {
    let mut best = None;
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
    best
}
/// Oclusión dominante de un fotograma o del plano.
fn occlusion_of(px: &[u32; 2], depth: &[f32; 2]) -> Option<Occlusion> {
    dominant(px, depth).map(|(surface, px, depth)| Occlusion {
        by: surface.id(),
        depth_cm: (100.0 * depth).round() as u32,
        px,
    })
}
/// Medida de un fotograma y píxeles tapados por primitiva, con su profundidad.
///
/// Único bucle de medición: lo comparten el plano v1 y el montaje.
fn measure_counts(view: &View, frame: u16) -> (Measurement, [u32; 2], [f32; 2]) {
    let mut m = Measurement {
        frame,
        isolated_px: 0,
        visible_px: 0,
        clipped: false,
        diagnostic: Diagnostic::Clear,
        occlusion: None,
    };
    let mut blocked_px = [0u32; 2];
    let mut blocked_depth = [f32::INFINITY; 2];
    for y in 0..H {
        for x in 0..W {
            let s = view.sample(x, y);
            if s.drone_t.is_some() {
                m.isolated_px += 1;
                if s.visible() {
                    m.visible_px += 1;
                } else if let Some((surface, t)) = s.occluder() {
                    let i = surface.index();
                    blocked_px[i] += 1;
                    blocked_depth[i] = blocked_depth[i].min(t);
                }
                m.clipped |= x == 0 || y == 0 || x == W - 1 || y == H - 1;
            }
        }
    }
    m.diagnostic = if m.isolated_px == 0 {
        Diagnostic::NoSubject
    } else if m.visible_px == 0 {
        Diagnostic::Covered
    } else if m.clipped {
        Diagnostic::Clipped
    } else if m.visible_px < m.isolated_px {
        Diagnostic::Partial
    } else {
        Diagnostic::Clear
    };
    m.occlusion = occlusion_of(&blocked_px, &blocked_depth);
    (m, blocked_px, blocked_depth)
}

/// Medida geométrica del sujeto en un fotograma ya construido.
pub fn measure_view(view: &View, frame: u16) -> Measurement {
    measure_counts(view, frame).0
}
/// El sujeto se revela bastante en este fotograma: cabe en el plano y llega
/// a los dos mínimos de la revelación.
fn revealable(b: &Brief, m: &Measurement) -> bool {
    let v = 100 * m.visible_px;
    m.isolated_px > 0
        && !m.clipped
        && v >= u32::from(b.min_visible_pct) * m.isolated_px
        && v >= u32::from(b.min_screen_pct) * (W * H) as u32
}
/// Fotogramas consecutivos antes del plazo que también revelarían: el margen
/// que permite adelantar la revelación sin romper el contrato.
fn margin_of(b: &Brief, e: &Evaluation) -> u16 {
    let mut margin = 0;
    let mut f = b.show_from;
    // El margen no puede entrar en la ventana oculta: allí el sujeto debe
    // seguir escondido.
    while f > b.keep_hidden_until {
        if !revealable(b, &e.samples[f as usize - 1]) {
            break;
        }
        margin += 1;
        f -= 1;
    }
    margin
}
/// Desde qué fotograma se sostendría la revelación hasta el final del plano.
///
/// Solo hay alternativa temporal cuando el primer fallo es de visibilidad
/// dentro de la ventana de revelación: desplazar el plazo saca ese fotograma
/// de la ventana, pero no arregla un recorte ni un fallo temprano.
fn viable_of(b: &Brief, e: &Evaluation) -> Option<u16> {
    let (frame, reason) = e.first_failure?;
    if frame < b.show_from || !matches!(reason, "occluded" | "too_small") {
        return None;
    }
    (b.show_from + 1..b.frames).find(|&f| {
        // La cola tiene que sostenerse hasta el final del plano.
        let cola = e.samples.iter().filter(|m| m.frame >= f);
        if !cola.clone().all(|m| revealable(b, m)) {
            return false;
        }
        // Lo que queda fuera de la ventana solo puede fallar por visibilidad.
        e.samples
            .iter()
            .filter(|m| m.frame < f)
            .all(|m| matches!(m.failure(b), None | Some("occluded") | Some("too_small")))
    })
}
impl Brief {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1
            || self.shot.is_empty()
            || self.shot.len() > 48
            || !self
                .shot
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err("Versión o identificador incorrecto".into());
        }
        let ordered = 0 < self.keep_hidden_until
            && self.keep_hidden_until < self.show_from
            && self.show_from < self.frames;
        if !(1..=60).contains(&self.fps) || !(3..=240).contains(&self.frames) || !ordered {
            return Err("Frecuencia o intervalos no válidos".into());
        }
        if self.max_visible_before_pct >= self.min_visible_pct
            || self.min_visible_pct > 100
            || !(1..=100).contains(&self.min_screen_pct)
        {
            return Err("Porcentajes incompatibles".into());
        }
        if self.candidate_ends_cm.len() > 24
            || self.camera_end_cm > 900
            || self.candidate_ends_cm.iter().any(|&v| v > 900)
        {
            return Err("Se permiten hasta 24 alternativas en un carril de 0 a 900 cm".into());
        }
        Ok(())
    }
    pub fn revision(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(b"saiakera:puerto:v1");
        h.update(include_bytes!("scene.rs"));
        h.update(include_bytes!("planner.rs"));
        h.update(&serde_json::to_vec(self).expect("Serialización de Brief"));
        h.finalize().to_hex().to_string()
    }
    pub fn check(&self, p: &Patch) -> Result<Evaluation, String> {
        let Patch::SetCameraEnd {
            shot,
            base_revision,
            end_cm,
        } = p;
        if shot != &self.shot || *base_revision != self.revision() {
            return Err("stale_revision".into());
        }
        if !self.candidate_ends_cm.contains(end_cm) {
            return Err("end_not_allowed".into());
        }
        Ok(self.evaluate(*end_cm))
    }
    pub fn view(&self, f: u16, end: u16) -> View {
        View::new(f, self.frames, self.fps, end)
    }
    /// Vista con una disposición alternativa de las primitivas opacas.
    pub fn view_with_layout(&self, f: u16, end: u16, layout: Layout) -> View {
        View::with_layout(f, self.frames, self.fps, end, layout)
    }
    pub fn evaluate(&self, end: u16) -> Evaluation {
        self.evaluate_with_layout(end, Layout::puerto())
    }
    /// Evalúa el plano con una disposición alternativa de las primitivas opacas.
    pub fn evaluate_with_layout(&self, end: u16, layout: Layout) -> Evaluation {
        let mut e = Evaluation {
            end_cm: end,
            passed: true,
            first_failure: None,
            failed_frames: 0,
            hidden_max_pct: 0.,
            reveal_min_pct: 100.,
            reveal_min_pct_frame: self.show_from,
            reveal_min_screen_pct: 100.,
            reveal_min_screen_pct_frame: self.show_from,
            margin_frames: 0,
            viable_from: None,
            first_failure_occlusion: None,
            occluder: None,
            occluder_px: 0,
            samples: Vec::new(),
        };
        // Píxeles tapados por cada primitiva en todo el plano.
        let mut total_px = [0u32; 2];
        let mut total_depth = [f32::INFINITY; 2];
        for f in 0..self.frames {
            let view = self.view_with_layout(f, end, layout);
            let (m, blocked_px, blocked_depth) = measure_counts(&view, f);
            for i in 0..2 {
                total_px[i] += blocked_px[i];
                total_depth[i] = total_depth[i].min(blocked_depth[i]);
            }
            if let Some(reason) = m.failure(self) {
                e.passed = false;
                if e.first_failure.is_none() {
                    e.first_failure = Some((f, reason));
                    e.first_failure_occlusion = m.occlusion;
                }
                e.failed_frames += 1;
            }
            if f < self.keep_hidden_until {
                e.hidden_max_pct = e.hidden_max_pct.max(m.pct().unwrap_or(0.));
            }
            if f >= self.show_from {
                // El peor valor y su instante: en empate gana el primer fotograma.
                let pct = m.pct().unwrap_or(0.);
                if pct < e.reveal_min_pct {
                    e.reveal_min_pct = pct;
                    e.reveal_min_pct_frame = f;
                }
                let screen = 100.0 * m.visible_px as f64 / (W * H) as f64;
                if screen < e.reveal_min_screen_pct {
                    e.reveal_min_screen_pct = screen;
                    e.reveal_min_screen_pct_frame = f;
                }
            }
            e.samples.push(m);
        }
        if let Some((surface, px, _)) = dominant(&total_px, &total_depth) {
            e.occluder = Some(surface.id());
            e.occluder_px = px;
        }
        // El margen solo existe si la candidata cumple: el plazo puede
        // adelantarse sin romper el contrato. Si no cumple, la alternativa es
        // temporal y se informa aparte.
        if e.passed {
            let margin = margin_of(self, &e);
            e.margin_frames = margin;
        } else {
            let viable = viable_of(self, &e);
            e.viable_from = viable;
        }
        e
    }
    /// Candidata válida que prefiere el planificador.
    ///
    /// Sin preferencia declarada se aplica el desempate v1: la válida más
    /// cercana al final original y, en caso de empate, la menor. Al preferir
    /// margen de un fotograma solo entran las válidas que conservan la
    /// revelación aunque la revelación se adelante un fotograma; si ninguna
    /// conserva ese margen, se vuelve al desempate v1.
    fn select<'a>(&self, candidates: &'a [Summary]) -> Option<&'a Summary> {
        let valid: Vec<&Summary> = candidates.iter().filter(|c| c.passed).collect();
        if valid.is_empty() {
            return None;
        }
        let pool = match self.preference {
            Some(Preference::OneFrameMargin) => {
                let con_margen: Vec<&Summary> = valid
                    .iter()
                    .copied()
                    .filter(|c| c.margin_frames >= 1)
                    .collect();
                if con_margen.is_empty() {
                    valid
                } else {
                    con_margen
                }
            }
            _ => valid,
        };
        pool.into_iter()
            .min_by_key(|c| (c.end_cm.abs_diff(self.camera_end_cm), c.end_cm))
    }
    /// Mejor explicación de fallo: entre las candidatas que incumplen, la que
    /// más se acerca a cumplir, es decir, la que menos incumple y, en empate,
    /// la que aguanta más fotogramas antes del primer fallo.
    fn best_failure(&self, candidates: &[Summary]) -> Option<Failure> {
        candidates
            .iter()
            .filter(|c| !c.passed)
            .min_by_key(|c| {
                (
                    c.failed_frames,
                    c.first_failure.map_or(u16::MAX, |(f, _)| u16::MAX - f),
                    c.end_cm.abs_diff(self.camera_end_cm),
                    c.end_cm,
                )
            })
            .and_then(|c| {
                let (frame, reason) = c.first_failure?;
                Some(Failure {
                    end_cm: c.end_cm,
                    frame,
                    reason,
                    viable_from: c.viable_from,
                })
            })
    }
    pub fn plan(&self) -> Plan {
        let base_revision = self.revision();
        let ends: BTreeSet<_> = self
            .candidate_ends_cm
            .iter()
            .copied()
            .chain([self.camera_end_cm])
            .collect();
        let candidates: Vec<_> = ends
            .into_iter()
            .map(|end| Summary::from(&self.evaluate(end)))
            .collect();
        let solution = self.select(&candidates);
        let (status, patch) = match solution {
            None => ("unsatisfied", None),
            Some(v) if v.end_cm == self.camera_end_cm => ("already_valid", None),
            Some(v) => (
                "proposed",
                Some(Patch::SetCameraEnd {
                    shot: self.shot.clone(),
                    base_revision: base_revision.clone(),
                    end_cm: v.end_cm,
                }),
            ),
        };
        let failure = match solution {
            Some(_) => None,
            None => self.best_failure(&candidates),
        };
        Plan {
            base_revision,
            status,
            preference: self.preference,
            candidates,
            patch,
            failure,
        }
    }
}
