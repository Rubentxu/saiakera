//! Geometría de puerto v1. El mismo rayo determina el color y la evidencia.
use glam::{Vec3, vec3};
pub const W: usize = 576;
pub const H: usize = 324;
const R: f32 = 1.21;
const LO: Vec3 = vec3(-0.99, -0.1, 2.50);
const HI: Vec3 = vec3(0.99, 6.4, 3.35);

/// Primitivas opacas del plano. Ninguna lleva cableado su lugar en el
/// espacio: lo decide la distancia de cada impacto a lo largo del rayo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Pier,
    Drone,
}

impl Surface {
    /// Identificador estable en el informe.
    pub fn id(self) -> &'static str {
        match self {
            Surface::Pier => "pier",
            Surface::Drone => "drone",
        }
    }
    /// Posición estable para acumular recuentos por primitiva.
    pub fn index(self) -> usize {
        match self {
            Surface::Pier => 0,
            Surface::Drone => 1,
        }
    }
}

/// Disposición de las dos primitivas opacas del plano, en metros.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Esquina inferior del pilar.
    pub pier_lo: Vec3,
    /// Esquina superior del pilar.
    pub pier_hi: Vec3,
    /// Centro de la esfera en reposo.
    pub drone: Vec3,
    /// Radio de la esfera.
    pub radius: f32,
}

impl Layout {
    /// Disposición del plano Puerto: el pilar corta la línea de visión.
    pub fn puerto() -> Self {
        Self {
            pier_lo: LO,
            pier_hi: HI,
            drone: vec3(0., 2.34, -2.),
            radius: R,
        }
    }
}

pub struct View {
    pub eye: Vec3,
    pub drone: Vec3,
    pub seconds: f32,
    layout: Layout,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
}
pub struct Sample {
    pub dir: Vec3,
    pub drone_t: Option<f32>,
    pub pier_t: Option<f32>,
}
impl Sample {
    /// Primitiva opaca más cercana a lo largo del rayo.
    /// Empate: el pilar gana siempre, de forma explícita y sin excepción.
    pub fn nearest(&self) -> Option<(Surface, f32)> {
        match (self.drone_t, self.pier_t) {
            (None, None) => None,
            (Some(d), None) => Some((Surface::Drone, d)),
            (None, Some(p)) => Some((Surface::Pier, p)),
            (Some(d), Some(p)) => Some(if p <= d {
                (Surface::Pier, p)
            } else {
                (Surface::Drone, d)
            }),
        }
    }
    /// Primitiva que tapa al sujeto en este rayo, si alguna lo tapa.
    pub fn occluder(&self) -> Option<(Surface, f32)> {
        match (self.nearest(), self.drone_t) {
            (Some((Surface::Drone, _)), _) => None,
            (Some((surface, t)), Some(_)) => Some((surface, t)),
            _ => None,
        }
    }
    /// El sujeto es el objeto más cercano del rayo.
    pub fn visible(&self) -> bool {
        matches!(self.nearest(), Some((Surface::Drone, _)))
    }
}
/// Índice de fotograma aceptado por la vista. La superficie v1 de la
/// escena (`Brief`) sigue en `u16`; el montaje y el reloj trabajan en
/// `u32` y comparten este constructor sin cambiar sus llamadas.
pub trait FrameIndex {
    fn frame_index(self) -> u32;
}
impl FrameIndex for u16 {
    fn frame_index(self) -> u32 {
        u32::from(self)
    }
}
impl FrameIndex for u32 {
    fn frame_index(self) -> u32 {
        self
    }
}
impl FrameIndex for usize {
    fn frame_index(self) -> u32 {
        u32::try_from(self).unwrap_or(u32::MAX)
    }
}
impl View {
    pub fn new(frame: u16, count: u16, fps: u16, end_cm: u16) -> Self {
        Self::with_layout(frame, count, fps, end_cm, Layout::puerto())
    }
    pub fn with_layout(
        frame: impl FrameIndex,
        count: impl FrameIndex,
        fps: u16,
        end_cm: u16,
        layout: Layout,
    ) -> Self {
        let frame = frame.frame_index();
        Self::build(
            frame,
            count.frame_index(),
            frame as f32 / fps as f32,
            end_cm,
            layout,
        )
    }
    /// Vista con el instante ya resuelto al reloj exacto declarado por
    /// el montaje: los segundos llegan reducidos de la fracción de
    /// fotograma, sin pasar por la tasa entera de la superficie v1.
    pub fn with_layout_clock(
        frame: u32,
        count: u32,
        seconds: f32,
        end_cm: u16,
        layout: Layout,
    ) -> Self {
        Self::build(frame, count, seconds, end_cm, layout)
    }
    fn build(frame: u32, count: u32, seconds: f32, end_cm: u16, layout: Layout) -> Self {
        let u = frame as f32 / count.saturating_sub(1) as f32;
        let x = end_cm as f32 * 0.01 * u * u * (3.0 - 2.0 * u);
        let eye = vec3(x, 2.0 + 0.55 * u, 8.0);
        let drone = layout.drone + vec3(0., 0.12 * (seconds * 2.7).sin(), 0.);
        let forward = (vec3(0., 2.32, -2.) - eye).normalize();
        let k = (19.0_f32.to_radians()).tan();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward) * k;
        Self {
            eye,
            drone,
            seconds,
            layout,
            forward,
            right: right * k * W as f32 / H as f32,
            up,
        }
    }
    /// Proyección de un punto del mundo a píxeles del fotograma, con el
    /// mismo origen que [`View::sample`]: (0, 0) es la esquina superior
    /// izquierda y el centro cae en (W/2, H/2). Devuelve `None` si el punto
    /// está tras la cámara; fuera del encuadre devuelve coordenadas fuera
    /// de [0, W) × [0, H), para que quien llama decida si hay muestra.
    pub fn project(&self, point: Vec3) -> Option<(f32, f32)> {
        let v = point - self.eye;
        let depth = v.dot(self.forward);
        if depth <= 0.0 {
            return None;
        }
        let k = (19.0_f32.to_radians()).tan();
        let sx = v.dot(self.right.normalize()) / depth / (k * W as f32 / H as f32);
        let sy = v.dot(self.up.normalize()) / depth / k;
        Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
    }
    #[inline]
    pub fn sample(&self, x: usize, y: usize) -> Sample {
        let sx = (2 * x + 1) as f32 / W as f32 - 1.0;
        let sy = 1.0 - (2 * y + 1) as f32 / H as f32;
        let dir = (self.forward + sx * self.right + sy * self.up).normalize();
        let oc = self.drone - self.eye;
        let b = dir.dot(oc);
        let r = self.layout.radius;
        let disc = b * b - (oc.length_squared() - r * r);
        let drone_t = (disc >= 0.0 && b > 0.0).then(|| b - disc.sqrt());
        let pier_t = hit_box(self.eye, dir, self.layout.pier_lo, self.layout.pier_hi);
        Sample {
            dir,
            drone_t,
            pier_t,
        }
    }
}
#[inline]
pub fn hit_box(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    // Los rayos paralelos a un eje se desplazan una cantidad subpíxel
    // para evitar 0/0 si el origen cae justo en una cara.
    let inv = d.signum() / d.abs().max(Vec3::splat(1e-12));
    let a = (lo - o) * inv;
    let b = (hi - o) * inv;
    let near = a.min(b).max_element();
    let far = a.max(b).min_element();
    (far >= near && near > 0.).then_some(near)
}
