//! Geometría de puerto v1. El mismo rayo determina el color y la evidencia.
use glam::{Vec3, vec3};
pub const W: usize = 576;
pub const H: usize = 324;
const R: f32 = 1.21;
const LO: Vec3 = vec3(-0.99, -0.1, 2.50);
const HI: Vec3 = vec3(0.99, 6.4, 3.35);

pub struct View {
    pub eye: Vec3,
    pub drone: Vec3,
    pub seconds: f32,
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
    pub fn visible(&self) -> bool {
        // El pilar está siempre delante de la esfera en el eje Z.
        self.drone_t.is_some() && self.pier_t.is_none()
    }
}
impl View {
    pub fn new(frame: u16, count: u16, fps: u16, end_cm: u16) -> Self {
        let u = frame as f32 / (count - 1) as f32;
        let seconds = frame as f32 / fps as f32;
        let x = end_cm as f32 * 0.01 * u * u * (3.0 - 2.0 * u);
        let eye = vec3(x, 2.0 + 0.55 * u, 8.0);
        let drone = vec3(0., 2.34 + 0.12 * (seconds * 2.7).sin(), -2.);
        let forward = (vec3(0., 2.32, -2.) - eye).normalize();
        let k = (19.0_f32.to_radians()).tan();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward) * k;
        Self {
            eye,
            drone,
            seconds,
            forward,
            right: right * k * W as f32 / H as f32,
            up,
        }
    }
    #[inline]
    pub fn sample(&self, x: usize, y: usize) -> Sample {
        let sx = (2 * x + 1) as f32 / W as f32 - 1.0;
        let sy = 1.0 - (2 * y + 1) as f32 / H as f32;
        let dir = (self.forward + sx * self.right + sy * self.up).normalize();
        let oc = self.drone - self.eye;
        let b = dir.dot(oc);
        let disc = b * b - (oc.length_squared() - R * R);
        let drone_t = (disc >= 0.0 && b > 0.0).then(|| b - disc.sqrt());
        let pier_t = hit_box(self.eye, dir, LO, HI);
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
