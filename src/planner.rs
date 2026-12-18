//! El contrato no acepta cambios de umbrales a través de un parche.
use crate::scene::{H, Layout, Surface, View, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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
        let v = 100 * self.visible_px;
        let area = self.isolated_px;
        if area == 0 {
            Some("out_of_view")
        } else if self.clipped {
            Some("clipped")
        } else if self.frame < b.keep_hidden_until && v > u32::from(b.max_visible_before_pct) * area
        {
            Some("early_reveal")
        } else if self.frame >= b.show_from && v < u32::from(b.min_visible_pct) * area {
            Some("occluded")
        } else if self.frame >= b.show_from && v < u32::from(b.min_screen_pct) * (W * H) as u32 {
            Some("too_small")
        } else {
            None
        }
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
    pub reveal_min_screen_pct: f64,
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
    pub candidates: Vec<Summary>,
    pub patch: Option<Patch>,
}
#[derive(Serialize)]
pub struct Summary {
    pub end_cm: u16,
    passed: bool,
    failed_frames: u16,
    first_failure: Option<(u16, &'static str)>,
    hidden_max_pct: f64,
    reveal_min_pct: f64,
    reveal_min_screen_pct: f64,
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
            reveal_min_screen_pct: e.reveal_min_screen_pct,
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
            reveal_min_screen_pct: 100.,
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
            let mut m = Measurement {
                frame: f,
                isolated_px: 0,
                visible_px: 0,
                clipped: false,
                diagnostic: Diagnostic::Clear,
                occlusion: None,
            };
            // Píxeles tapados por cada primitiva en el fotograma.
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
                            total_px[i] += 1;
                            total_depth[i] = total_depth[i].min(t);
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
                e.reveal_min_pct = e.reveal_min_pct.min(m.pct().unwrap_or(0.));
                e.reveal_min_screen_pct = e
                    .reveal_min_screen_pct
                    .min(100.0 * m.visible_px as f64 / (W * H) as f64);
            }
            e.samples.push(m);
        }
        if let Some((surface, px, _)) = dominant(&total_px, &total_depth) {
            e.occluder = Some(surface.id());
            e.occluder_px = px;
        }
        e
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
        let solution = candidates
            .iter()
            .filter(|v| v.passed)
            .min_by_key(|v| (v.end_cm.abs_diff(self.camera_end_cm), v.end_cm));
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
        Plan {
            base_revision,
            status,
            candidates,
            patch,
        }
    }
}
