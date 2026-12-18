//! El contrato no acepta cambios de umbrales a través de un parche.
use crate::scene::{H, Layout, Surface, View, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Reutilización local de medidas opacas por escena, vista y fotograma
/// (SAI-019): clave geométrica separada de la revisión de autoría y de la
/// huella de la regla.
pub mod measure_cache;
pub use measure_cache::{MeasureCache, MeasureStats};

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
    /// Reutilización de medidas en esta evaluación. Sin caché, todo el
    /// plano cuenta como recalculado y nada como reutilizado.
    pub cache: MeasureStats,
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
    /// Totales de reutilización de medidas sumados sobre todas las
    /// candidatas. Solo aparece si el plan se pidió con caché; sin
    /// ella el informe es el de siempre, sin este campo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<MeasureStats>,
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
/// Observación de una candidata a efectos de la decisión de selección
/// (SAI-037): lo que la política necesita saber de una alternativa sin
/// mirar píxeles. La medición geométrica produce [`Measurement`] por
/// fotograma y el juicio agrega [`Evaluation`]; esta proyección es la
/// única entrada de la decisión, así que en pruebas puede construirse
/// sintéticamente, sin invocar el barrido de `measure_counts` ni
/// renderizar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateObservation {
    pub end_cm: u16,
    pub passed: bool,
    pub failed_frames: u16,
    pub first_failure: Option<(u16, &'static str)>,
    pub margin_frames: u16,
    pub viable_from: Option<u16>,
}
impl From<&Evaluation> for CandidateObservation {
    fn from(e: &Evaluation) -> Self {
        Self {
            end_cm: e.end_cm,
            passed: e.passed,
            failed_frames: e.failed_frames,
            first_failure: e.first_failure,
            margin_frames: e.margin_frames,
            viable_from: e.viable_from,
        }
    }
}
impl From<&Summary> for CandidateObservation {
    fn from(s: &Summary) -> Self {
        Self {
            end_cm: s.end_cm,
            passed: s.passed,
            failed_frames: s.failed_frames,
            first_failure: s.first_failure,
            margin_frames: s.margin_frames,
            viable_from: s.viable_from,
        }
    }
}

/// Índice de la candidata válida que prefiere la política, o `None` si
/// ninguna cumple. Decisión pura sobre observaciones: no mide nada.
///
/// Sin preferencia declarada (y con [`Preference::MinimalTravel`]) gana
/// la válida más cercana al final original y, en caso de empate, la
/// menor. Con [`Preference::OneFrameMargin`] solo entran las válidas que
/// conservan la revelación aunque se adelante un fotograma; si ninguna
/// conserva ese margen, se vuelve al desempate anterior.
pub fn select_candidate(
    preference: Option<Preference>,
    camera_end_cm: u16,
    candidates: &[CandidateObservation],
) -> Option<usize> {
    let valid: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.passed)
        .map(|(i, _)| i)
        .collect();
    if valid.is_empty() {
        return None;
    }
    let pool: Vec<usize> = match preference {
        Some(Preference::OneFrameMargin) => {
            let con_margen: Vec<usize> = valid
                .iter()
                .copied()
                .filter(|&i| candidates[i].margin_frames >= 1)
                .collect();
            if con_margen.is_empty() {
                valid
            } else {
                con_margen
            }
        }
        _ => valid,
    };
    pool.into_iter().min_by_key(|&i| {
        (
            candidates[i].end_cm.abs_diff(camera_end_cm),
            candidates[i].end_cm,
        )
    })
}

/// Mejor explicación de fallo entre observaciones que incumplen: la que
/// menos incumple y, en empate, la que aguanta más fotogramas antes del
/// primer fallo. Decisión pura, como [`select_candidate`].
pub fn best_failure_candidate(
    camera_end_cm: u16,
    candidates: &[CandidateObservation],
) -> Option<Failure> {
    candidates
        .iter()
        .filter(|c| !c.passed)
        .min_by_key(|c| {
            (
                c.failed_frames,
                c.first_failure.map_or(u16::MAX, |(f, _)| u16::MAX - f),
                c.end_cm.abs_diff(camera_end_cm),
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

/// Decisión del plan sobre las observaciones de las candidatas: conservar
/// el final original si es la elegida, proponer otra cámara o declarar
/// que ninguna candidata cumple. Pura: el parche y el estado del informe
/// se derivan de ella en `plan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanDecision {
    AlreadyValid { end_cm: u16 },
    Proposed { end_cm: u16 },
    Unsatisfied,
}
pub fn decide_plan(
    preference: Option<Preference>,
    camera_end_cm: u16,
    candidates: &[CandidateObservation],
) -> PlanDecision {
    match select_candidate(preference, camera_end_cm, candidates) {
        None => PlanDecision::Unsatisfied,
        Some(i) if candidates[i].end_cm == camera_end_cm => PlanDecision::AlreadyValid {
            end_cm: candidates[i].end_cm,
        },
        Some(i) => PlanDecision::Proposed {
            end_cm: candidates[i].end_cm,
        },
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
    /// Huella de la regla de visibilidad: ventanas, porcentajes y
    /// preferencia de selección. Cambiarla produce un juicio nuevo (y una
    /// revisión nueva, que rechaza el parche anterior), pero no invalida
    /// ninguna medida geométrica: la clave de observación de
    /// [`measure_cache`] no la incluye.
    #[allow(dead_code)]
    pub fn rule_fingerprint(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(b"saiakera:rule:v1");
        for v in [self.keep_hidden_until, self.show_from] {
            h.update(&v.to_le_bytes());
        }
        for v in [
            self.max_visible_before_pct,
            self.min_visible_pct,
            self.min_screen_pct,
        ] {
            h.update(&[v]);
        }
        h.update(&[match self.preference {
            None => 0,
            Some(Preference::MinimalTravel) => 1,
            Some(Preference::OneFrameMargin) => 2,
        }]);
        h.finalize().to_hex().to_string()
    }
    pub fn check(&self, p: &Patch) -> Result<Evaluation, String> {
        self.check_with_cache(p, None)
    }
    /// Como [`Brief::check`], reutilizando las medidas ya publicadas en la
    /// caché. La revisión se comprueba igual: un parche de la revisión
    /// anterior se rechaza antes de medir nada.
    pub fn check_cached(&self, p: &Patch, cache: &MeasureCache) -> Result<Evaluation, String> {
        self.check_with_cache(p, Some(cache))
    }
    fn check_with_cache(
        &self,
        p: &Patch,
        cache: Option<&MeasureCache>,
    ) -> Result<Evaluation, String> {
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
        Ok(self.evaluate_with_cache(*end_cm, Layout::puerto(), cache))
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
    /// Como [`Brief::evaluate`], reutilizando las medidas geométricas ya
    /// publicadas en la caché. El juicio se deriva de las medidas con la
    /// regla vigente, igual que en frío.
    pub fn evaluate_cached(&self, end: u16, cache: &MeasureCache) -> Evaluation {
        self.evaluate_with_cache(end, Layout::puerto(), Some(cache))
    }
    /// Evalúa el plano con una disposición alternativa de las primitivas opacas.
    pub fn evaluate_with_layout(&self, end: u16, layout: Layout) -> Evaluation {
        self.evaluate_with_cache(end, layout, None)
    }
    /// Como [`Brief::evaluate_with_layout`], con reutilización de medidas.
    #[allow(dead_code)]
    pub fn evaluate_with_layout_cached(
        &self,
        end: u16,
        layout: Layout,
        cache: &MeasureCache,
    ) -> Evaluation {
        self.evaluate_with_cache(end, layout, Some(cache))
    }
    fn evaluate_with_cache(
        &self,
        end: u16,
        layout: Layout,
        cache: Option<&MeasureCache>,
    ) -> Evaluation {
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
            cache: MeasureStats::default(),
            samples: Vec::new(),
        };
        // Píxeles tapados por cada primitiva en todo el plano.
        let mut total_px = [0u32; 2];
        let mut total_depth = [f32::INFINITY; 2];
        for f in 0..self.frames {
            let view = self.view_with_layout(f, end, layout);
            // La medida de un fotograma se reutiliza solo si la clave
            // geométrica coincide; la regla se aplica después, sobre la
            // medida, igual que en frío. Una entrada rechazada se mide de
            // nuevo en esta misma evaluación y se vuelve a publicar.
            let measured = cache.map(|c| {
                let key = measure_cache::key_for_view(&view, layout, c.evaluator_version());
                (key, c.lookup(&key))
            });
            let (m, blocked_px, blocked_depth) = match measured {
                Some((_, measure_cache::Lookup::Hit(cm))) => {
                    e.cache.reused_frames += 1;
                    let mut m = cm.measurement;
                    m.frame = f;
                    (m, cm.blocked_px, cm.blocked_depth)
                }
                Some((key, measure_cache::Lookup::Miss)) => {
                    e.cache.computed_frames += 1;
                    let r = measure_counts(&view, f);
                    cache.expect("hay caché si hay clave").store(
                        &key,
                        &measure_cache::CachedMeasure {
                            measurement: r.0,
                            blocked_px: r.1,
                            blocked_depth: r.2,
                        },
                    );
                    r
                }
                Some((key, measure_cache::Lookup::Rejected)) => {
                    e.cache.rejected_entries += 1;
                    e.cache.computed_frames += 1;
                    let r = measure_counts(&view, f);
                    cache.expect("hay caché si hay clave").store(
                        &key,
                        &measure_cache::CachedMeasure {
                            measurement: r.0,
                            blocked_px: r.1,
                            blocked_depth: r.2,
                        },
                    );
                    r
                }
                None => {
                    e.cache.computed_frames += 1;
                    measure_counts(&view, f)
                }
            };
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
    pub fn plan(&self) -> Plan {
        self.plan_with_cache(None)
    }
    /// Como [`Brief::plan`], reutilizando las medidas ya publicadas en la
    /// caché al evaluar cada candidata.
    pub fn plan_cached(&self, cache: &MeasureCache) -> Plan {
        self.plan_with_cache(Some(cache))
    }
    /// Como [`Brief::plan`], pero conserva las evaluaciones de la única
    /// pasada de medición, alineadas con `Plan::candidates` (mismo orden:
    /// cada final distinto una sola vez). El visor (`lab`) reutiliza estas
    /// evaluaciones para la cámara inicial, la propuesta y las opciones
    /// en la misma ejecución, en lugar de volver a medirlas (SAI-042).
    /// El plan declara en `cache` los totales de esa pasada, con el mismo
    /// formato que `plan_cached`.
    pub fn plan_with_evaluations(&self) -> (Plan, Vec<Evaluation>) {
        let (mut plan, evaluations) = self.plan_inner(None);
        let mut total = MeasureStats::default();
        for e in &evaluations {
            total.reused_frames += e.cache.reused_frames;
            total.computed_frames += e.cache.computed_frames;
            total.rejected_entries += e.cache.rejected_entries;
        }
        plan.cache = Some(total);
        (plan, evaluations)
    }
    fn plan_with_cache(&self, cache: Option<&MeasureCache>) -> Plan {
        self.plan_inner(cache).0
    }
    fn plan_inner(&self, cache: Option<&MeasureCache>) -> (Plan, Vec<Evaluation>) {
        let base_revision = self.revision();
        let ends: BTreeSet<_> = self
            .candidate_ends_cm
            .iter()
            .copied()
            .chain([self.camera_end_cm])
            .collect();
        let evaluations: Vec<_> = ends
            .into_iter()
            .map(|end| self.evaluate_with_cache(end, Layout::puerto(), cache))
            .collect();
        // Con caché, el plan declara el total reutilizado y recalculado
        // sumando las candidatas; sin ella no hay campo nuevo en la salida.
        let cache_totals = cache.map(|_| {
            let mut total = MeasureStats::default();
            for e in &evaluations {
                total.reused_frames += e.cache.reused_frames;
                total.computed_frames += e.cache.computed_frames;
                total.rejected_entries += e.cache.rejected_entries;
            }
            total
        });
        let candidates: Vec<_> = evaluations.iter().map(Summary::from).collect();
        // La decisión consume solo observaciones: medir y juzgar arriba ya
        // produjo las evaluaciones; elegir entre ellas no vuelve a mirar
        // píxeles (SAI-037).
        let observations: Vec<CandidateObservation> =
            evaluations.iter().map(CandidateObservation::from).collect();
        let decision = decide_plan(self.preference, self.camera_end_cm, &observations);
        let (status, patch) = match decision {
            PlanDecision::Unsatisfied => ("unsatisfied", None),
            PlanDecision::AlreadyValid { .. } => ("already_valid", None),
            PlanDecision::Proposed { end_cm } => (
                "proposed",
                Some(Patch::SetCameraEnd {
                    shot: self.shot.clone(),
                    base_revision: base_revision.clone(),
                    end_cm,
                }),
            ),
        };
        let failure = match decision {
            PlanDecision::Unsatisfied => best_failure_candidate(self.camera_end_cm, &observations),
            _ => None,
        };
        (
            Plan {
                base_revision,
                status,
                preference: self.preference,
                candidates,
                patch,
                failure,
                cache: cache_totals,
            },
            evaluations,
        )
    }
}

/// Desplazamiento mínimo, en píxeles, para dar por comprobable el sentido
/// del movimiento del centro proyectado entre dos fotogramas internos.
pub const CUT_DISPLACEMENT_THRESHOLD_PX: f32 = 0.25;

/// Posición proyectada de un punto, en píxeles del fotograma.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct ScreenPosition {
    pub x_px: f32,
    pub y_px: f32,
}

/// Muestra del sujeto en un fotograma cercano al corte, con la evidencia
/// necesaria para reproducir la comparación de desplazamientos.
#[derive(Clone, Debug, Serialize)]
pub struct CutSample {
    pub montage_frame: u32,
    pub shot: String,
    pub local_frame: u16,
    pub world_frame: u32,
    pub camera_end_cm: u16,
    /// Posición proyectada del centro del sujeto, si está ante la cámara.
    pub projected: Option<ScreenPosition>,
    /// El rayo del píxel del centro proyectado encuentra primero al sujeto.
    pub center_visible: bool,
    pub isolated_px: u32,
    pub visible_px: u32,
}
impl CutSample {
    /// Muestra tomada de una vista ya medida con [`measure_view`].
    pub fn from_view(
        montage_frame: u32,
        shot: &str,
        local_frame: u16,
        world_frame: u32,
        camera_end_cm: u16,
        view: &View,
        measurement: &Measurement,
    ) -> Self {
        let projected = view
            .project(view.drone)
            .map(|(x_px, y_px)| ScreenPosition { x_px, y_px });
        let center_visible = projected.is_some_and(|p| {
            p.x_px >= 0.0
                && p.x_px < W as f32
                && p.y_px >= 0.0
                && p.y_px < H as f32
                && view
                    .sample(
                        (p.x_px.floor() as usize).min(W - 1),
                        (p.y_px.floor() as usize).min(H - 1),
                    )
                    .visible()
        });
        Self {
            montage_frame,
            shot: shot.to_string(),
            local_frame,
            world_frame,
            camera_end_cm,
            projected,
            center_visible,
            isolated_px: measurement.isolated_px,
            visible_px: measurement.visible_px,
        }
    }
    /// Motivo por el que esta muestra no permite fijar la trayectoria.
    fn unusable_reason(&self) -> Option<&'static str> {
        let inside = self.projected.is_some_and(|p| {
            p.x_px >= 0.0 && p.x_px < W as f32 && p.y_px >= 0.0 && p.y_px < H as f32
        });
        if !inside || self.isolated_px == 0 {
            Some("missing_sample")
        } else if self.visible_px == 0 {
            Some("subject_covered")
        } else if !self.center_visible {
            Some("center_occluded")
        } else {
            None
        }
    }
}

/// Desplazamiento interno del centro proyectado entre dos fotogramas.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Displacement {
    pub from_frame: u32,
    pub to_frame: u32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub magnitude_px: f32,
}
fn displacement(a: &CutSample, b: &CutSample) -> Option<Displacement> {
    let (pa, pb) = (a.projected?, b.projected?);
    let dx_px = pb.x_px - pa.x_px;
    let dy_px = pb.y_px - pa.y_px;
    Some(Displacement {
        from_frame: a.montage_frame,
        to_frame: b.montage_frame,
        dx_px,
        dy_px,
        magnitude_px: (dx_px * dx_px + dy_px * dy_px).sqrt(),
    })
}

/// Sentido del movimiento del sujeto a través de un corte, medido sobre
/// los desplazamientos internos de ambos planos.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CutVerdict {
    /// Ambos desplazamientos internos conservan el sentido.
    Preserved,
    /// El desplazamiento interno posterior invierte el anterior.
    Inverted,
    /// Sin evidencia suficiente: el motivo va en `reason`.
    Indeterminate,
}

/// Informe de continuidad de un corte entre dos planos.
///
/// Compara el desplazamiento interno del plano anterior (penúltimo →
/// último fotograma) con el del posterior (primero → segundo). El salto
/// de encuadre entre el último fotograma de un plano y el primero del
/// otro no cuenta: solo manda el sentido dentro de cada plano. La
/// dirección solo se exige si se pidió conservarla; con dirección libre
/// el corte se permite tal cual, sin juzgar si el salto es intencional.
#[derive(Clone, Debug, Serialize)]
pub struct CutContinuity {
    pub from_shot: String,
    pub to_shot: String,
    /// Último fotograma del plano anterior, en el montaje.
    pub frame_before_cut: Option<u32>,
    /// Primer fotograma del plano posterior, en el montaje.
    pub frame_after_cut: Option<u32>,
    /// Posición proyectada del centro a la salida del plano anterior.
    pub position_before_cut: Option<ScreenPosition>,
    /// Posición proyectada del centro a la entrada del plano posterior.
    pub position_after_cut: Option<ScreenPosition>,
    /// Desplazamiento interno del plano anterior.
    pub displacement_before: Option<Displacement>,
    /// Desplazamiento interno del plano posterior.
    pub displacement_after: Option<Displacement>,
    /// Umbral de desplazamiento, en píxeles, aplicado a ambos lados.
    pub threshold_px: f32,
    /// Si se pidió conservar la dirección del movimiento.
    pub direction_required: bool,
    pub verdict: CutVerdict,
    /// Motivo del resultado indeterminado, si lo hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    /// Si el corte se certifica: con dirección exigida solo lo certifica
    /// un veredicto conservado; invertido o indeterminado no certifican.
    /// Con dirección libre se permite el mismo corte.
    pub certified: bool,
    /// Muestras de los cuatro fotogramas internos, para reproducirla.
    pub samples: Vec<CutSample>,
}

/// Compara los desplazamientos internos a ambos lados de un corte.
///
/// Recibe, en orden de montaje, el penúltimo y el último fotograma del
/// plano anterior y el primero y el segundo del posterior; cada uno
/// puede faltar si el plano no llega. Falta de muestras, sujeto tapado
/// en su totalidad, centro tapado o movimiento bajo el umbral dan un
/// resultado indeterminado, que no certifica el corte si la dirección
/// se exigió conservarla.
pub fn assess_cut(
    before_prev: Option<CutSample>,
    before_last: Option<CutSample>,
    after_first: Option<CutSample>,
    after_next: Option<CutSample>,
    threshold_px: f32,
    direction_required: bool,
) -> CutContinuity {
    let displacement_before = match (&before_prev, &before_last) {
        (Some(a), Some(b)) => displacement(a, b),
        _ => None,
    };
    let displacement_after = match (&after_first, &after_next) {
        (Some(a), Some(b)) => displacement(a, b),
        _ => None,
    };
    let position_before_cut = before_last.as_ref().and_then(|s| s.projected);
    let position_after_cut = after_first.as_ref().and_then(|s| s.projected);
    let frame_before_cut = before_last.as_ref().map(|s| s.montage_frame);
    let frame_after_cut = after_first.as_ref().map(|s| s.montage_frame);

    let present: Vec<&CutSample> = before_prev
        .iter()
        .chain(before_last.iter())
        .chain(after_first.iter())
        .chain(after_next.iter())
        .collect();
    let missing_argument = before_prev.is_none()
        || before_last.is_none()
        || after_first.is_none()
        || after_next.is_none();
    // Prioridad del motivo: primero la falta de evidencia, después la
    // ocultación total, después el centro tapado.
    let blocked = ["missing_sample", "subject_covered", "center_occluded"]
        .into_iter()
        .find(|reason| present.iter().any(|s| s.unusable_reason() == Some(*reason)));
    let (verdict, reason) = if missing_argument {
        (CutVerdict::Indeterminate, Some("missing_sample"))
    } else if let Some(reason) = blocked {
        (CutVerdict::Indeterminate, Some(reason))
    } else {
        let (before, after) = (displacement_before.unwrap(), displacement_after.unwrap());
        if before.magnitude_px < threshold_px || after.magnitude_px < threshold_px {
            (CutVerdict::Indeterminate, Some("below_threshold"))
        } else {
            let dot = before.dx_px * after.dx_px + before.dy_px * after.dy_px;
            if dot > 0.0 {
                (CutVerdict::Preserved, None)
            } else if dot < 0.0 {
                (CutVerdict::Inverted, None)
            } else {
                (CutVerdict::Indeterminate, Some("direction_ambiguous"))
            }
        }
    };
    let shot_of = |a: &Option<CutSample>, b: &Option<CutSample>| {
        a.as_ref()
            .or(b.as_ref())
            .map_or_else(String::new, |s| s.shot.clone())
    };
    let from_shot = shot_of(&before_last, &before_prev);
    let to_shot = shot_of(&after_first, &after_next);
    let samples: Vec<CutSample> = [before_prev, before_last, after_first, after_next]
        .into_iter()
        .flatten()
        .collect();
    CutContinuity {
        from_shot,
        to_shot,
        frame_before_cut,
        frame_after_cut,
        position_before_cut,
        position_after_cut,
        displacement_before,
        displacement_after,
        threshold_px,
        direction_required,
        verdict,
        reason,
        certified: !direction_required || verdict == CutVerdict::Preserved,
        samples,
    }
}

#[cfg(test)]
mod continuity_tests {
    use super::*;
    use glam::vec3;

    /// Vista como la construye el montaje: cámara del fotograma local del
    /// plano y sujeto del reloj del mundo.
    fn cut_view(local: u16, world: u32, shot_len: u16, end_cm: u16, layout: Layout) -> View {
        let mut view = View::with_layout(local, shot_len, 24, end_cm, layout);
        let world_view = View::with_layout(world as u16, shot_len, 24, end_cm, layout);
        view.drone = world_view.drone;
        view.seconds = world_view.seconds;
        view
    }
    fn muestra(
        montage: u32,
        shot: &str,
        local: u16,
        world: u32,
        end_cm: u16,
        layout: Layout,
    ) -> CutSample {
        let view = cut_view(local, world, 60, end_cm, layout);
        let m = measure_view(&view, world as u16);
        CutSample::from_view(montage, shot, local, world, end_cm, &view, &m)
    }
    /// Pilar detrás de la sonda: el centro queda visible en los fotogramas.
    fn pilar_detras() -> Layout {
        Layout {
            pier_lo: vec3(-0.45, -0.1, -5.0),
            pier_hi: vec3(0.45, 6.4, -3.9),
            drone: vec3(0., 2.34, -2.),
            radius: 1.21,
        }
    }
    fn assert_visibles(muestras: &[CutSample]) {
        for m in muestras {
            assert!(
                m.center_visible && m.visible_px > 0,
                "muestra no visible: {m:?}"
            );
        }
    }
    /// `true`: B entra en el mundo desfasado (80) y su tramo interno
    /// invierte al de A; `false`: B entra en continuo (60) y solo salta
    /// la cámara, de 200 a 400 cm.
    fn muestras_clasicas(invertido: bool) -> [CutSample; 4] {
        let layout = pilar_detras();
        let (b60, b61) = if invertido { (80, 81) } else { (60, 61) };
        [
            muestra(58, "A", 58, 58, 200, layout),
            muestra(59, "A", 59, 59, 200, layout),
            muestra(60, "B", 0, b60, 400, layout),
            muestra(61, "B", 1, b61, 400, layout),
        ]
    }

    /// SAI-006 AC1: F58→59 frente a F60→61 detecta la inversión de B en
    /// el corte F59/F60 cuando B entra desfasada del mundo.
    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn ac1_detecta_la_inversion_en_el_corte_f59_f60() {
        let muestras = muestras_clasicas(true);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        let antes = informe.displacement_before.unwrap();
        let despues = informe.displacement_after.unwrap();
        assert!(antes.magnitude_px >= CUT_DISPLACEMENT_THRESHOLD_PX);
        assert!(despues.magnitude_px >= CUT_DISPLACEMENT_THRESHOLD_PX);
        assert!(antes.dx_px * despues.dx_px + antes.dy_px * despues.dy_px < 0.0);
        assert_eq!(informe.verdict, CutVerdict::Inverted);
        assert!(!informe.certified);
        eprintln!("{}", serde_json::to_string_pretty(&informe).unwrap());
    }

    /// SAI-006 AC1: un salto de encuadre que conserva el sentido en ambos
    /// tramos no activa la incidencia.
    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn ac1_salto_de_encuadre_sin_inversion_no_activa_la_incidencia() {
        let muestras = muestras_clasicas(false);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        assert_eq!(informe.verdict, CutVerdict::Preserved);
        assert!(informe.certified);
    }

    /// SAI-006 AC2: la salida nombra ambos planos, las posiciones
    /// proyectadas a ambos lados del corte, el umbral y las muestras;
    /// con dirección libre el mismo corte invertido se permite.
    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn ac2_salida_completa_y_direccion_libre_permite_el_mismo_corte() {
        let muestras = muestras_clasicas(true);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            false,
        );
        assert_eq!(informe.verdict, CutVerdict::Inverted);
        assert!(informe.certified);
        let v = serde_json::to_value(&informe).unwrap();
        assert_eq!(v["from_shot"], "A");
        assert_eq!(v["to_shot"], "B");
        assert_eq!(v["frame_before_cut"], 59);
        assert_eq!(v["frame_after_cut"], 60);
        assert!(v["position_before_cut"]["x_px"].is_number());
        assert!(v["position_after_cut"]["x_px"].is_number());
        assert_eq!(
            v["threshold_px"].as_f64(),
            Some(f64::from(CUT_DISPLACEMENT_THRESHOLD_PX))
        );
        assert_eq!(v["direction_required"], false);
        assert_eq!(v["samples"].as_array().unwrap().len(), 4);
        assert_eq!(v["samples"][2]["shot"], "B");
        assert_eq!(v["samples"][2]["camera_end_cm"], 400);
        assert_eq!(v["samples"][2]["world_frame"], 80);
    }

    /// SAI-006 AC3: movimiento bajo el umbral, falta de muestras y
    /// ocultación total dan indeterminado, que no certifica el corte
    /// cuando la regla se exige.
    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn ac3_bajo_el_umbral_es_indeterminado_y_no_certifica() {
        let muestras = muestras_clasicas(false);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras.clone().map(Some);
        let informe = assess_cut(a58, a59, b60, b61, 5.0, true);
        assert_eq!(informe.verdict, CutVerdict::Indeterminate);
        assert_eq!(informe.reason, Some("below_threshold"));
        assert!(!informe.certified);
        assert!(
            informe.displacement_before.unwrap().magnitude_px < 5.0
                && informe.displacement_after.unwrap().magnitude_px < 5.0
        );
        // Sin exigir la dirección, el mismo umbral no bloquea el corte.
        let [a58, a59, b60, b61] = muestras.map(Some);
        let libre = assess_cut(a58, a59, b60, b61, 5.0, false);
        assert_eq!(libre.verdict, CutVerdict::Indeterminate);
        assert!(libre.certified);
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn ac3_falta_de_muestras_es_indeterminado_y_no_certifica() {
        let muestras = muestras_clasicas(false);
        assert_visibles(&muestras);
        let [a58, a59, b60, _] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            None,
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        assert_eq!(informe.verdict, CutVerdict::Indeterminate);
        assert_eq!(informe.reason, Some("missing_sample"));
        assert!(!informe.certified);
        assert!(informe.displacement_after.is_none());
        assert_eq!(informe.samples.len(), 3);
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn ac3_ocultacion_total_en_puerto_es_indeterminado_y_no_certifica() {
        // Los dos planos de examples/two-views.json sobre la disposición
        // de Puerto: al entrar en B el sujeto queda tapado entero.
        let layout = Layout::puerto();
        let muestras = [
            muestra(58, "A", 58, 58, 200, layout),
            muestra(59, "A", 59, 59, 200, layout),
            muestra(60, "B", 0, 60, 400, layout),
            muestra(61, "B", 1, 61, 400, layout),
        ];
        assert_eq!(muestras[2].visible_px, 0);
        assert!(muestras[2].isolated_px > 0);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        assert_eq!(informe.verdict, CutVerdict::Indeterminate);
        assert_eq!(informe.reason, Some("subject_covered"));
        assert!(!informe.certified);
    }
}
