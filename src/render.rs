//! Preview color. Sky, shore and water are scenic background. Rules measure opaque
//! geometry before lighting and compression.
use crate::scene::{H, Layout, Surface, View, W, hit_box};
use glam::{Vec3, vec3};
use jpeg_encoder::{ColorType, Encoder, EncodingError};
type C = Vec3;
fn sat(x: f32) -> f32 {
    x.clamp(0., 1.)
}
fn noise(x: f32) -> f32 {
    (x.sin() * 1345.535).rem_euclid(1.)
}

/// Appearance view: same world and same camera, different light (SAI-016).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceView {
    /// Neutral mockup: `rgb`'s current look, with no effects.
    Neutral,
    /// Blue night with amber beacons over fog and simplified water.
    BlueNight,
    /// Wet night (SAI-170): the named `wet-night` look of
    /// [`crate::look`] through the portable consumer — darker
    /// blue grade, reinforced amber lamps, seeded grain, fog
    /// and the simplified water sheet. It is a wet *surface
    /// style*: it simulates neither rain nor measured
    /// reflections.
    WetNight,
}

impl AppearanceView {
    /// Stable name of the view in reports and arguments (published v1 values).
    pub fn name(self) -> &'static str {
        match self {
            AppearanceView::Neutral => "neutra",
            AppearanceView::BlueNight => "noche-azul",
            AppearanceView::WetNight => "wet-night",
        }
    }
}

/// Default beacon amber, in RGB 0..=255.
pub const DEFAULT_AMBER: [f32; 3] = [252.0, 176.0, 58.0];

/// Controllable appearance (SAI-016): light and atmosphere grade applied after measuring
/// geometry. It never alters impacts, coverage or trajectory; it only recolors already
/// classified pixels. Every effect derives from explicit fields (seed and instant included):
/// with no system clock nor randomness, the same appearance reproduces the same image.
/// sistema, la misma apariencia reproduce la misma imagen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    /// Neutral view or blue night.
    pub view: AppearanceView,
    /// Seed of the grain and simplified water.
    pub seed: u64,
    /// Instant of the effect, in seconds; only enters water and grain.
    pub instant: f32,
    /// Fog density in 0..=1; 0 is no fog.
    pub fog: f32,
    /// Beacon amber color, RGB 0..=255 per channel.
    pub amber: [f32; 3],
    /// Whether water is drawn with the simplified deterministic sheet.
    pub simple_water: bool,
}

impl Appearance {
    /// No-effects mode: neutral view reproducing `rgb` pixel by pixel.
    pub fn no_effects() -> Self {
        Self {
            view: AppearanceView::Neutral,
            seed: 0,
            instant: 0.0,
            fog: 0.0,
            amber: DEFAULT_AMBER,
            simple_water: false,
        }
    }

    /// Blue night with the given density, seed and instant; water goes simplified by default in this view.
    /// Surface for the operator via `modules::parse` and for tests.
    #[allow(dead_code)]
    pub fn night(seed: u64, instant: f32, fog: f32) -> Self {
        Self {
            view: AppearanceView::BlueNight,
            seed,
            instant,
            fog,
            amber: DEFAULT_AMBER,
            simple_water: true,
        }
    }

    /// Wet night (SAI-170): the portable form of the `wet-night`
    /// look descriptor ([`crate::look`]). The default fog below
    /// is the descriptor's portable default (`0.55`, dimensionless
    /// 0..=1 of this module); callers resolving a bounded request
    /// pass the effective fog the resolution reported. Water goes
    /// simplified, as in the blue-night view.
    #[allow(dead_code)]
    pub fn wet_night(seed: u64, instant: f32, fog: f32) -> Self {
        Self {
            view: AppearanceView::WetNight,
            seed,
            instant,
            fog,
            amber: DEFAULT_AMBER,
            simple_water: true,
        }
    }

    /// Whether this view carries the seeded grain (blue night
    /// and wet night share the seeded grain path).
    pub fn seeded_grain(&self) -> bool {
        matches!(
            self.view,
            AppearanceView::BlueNight | AppearanceView::WetNight
        )
    }

    /// Rejects out-of-domain values, with the cause in the message.
    pub fn validate(&self) -> Result<(), String> {
        if !self.fog.is_finite() || !(0.0..=1.0).contains(&self.fog) {
            return Err(format!("Fog density {} must be between 0 and 1", self.fog));
        }
        if !self.instant.is_finite() || self.instant < 0.0 {
            return Err(format!(
                "Instant {} must be a finite number greater than or equal to 0",
                self.instant
            ));
        }
        for canal in self.amber {
            if !canal.is_finite() || !(0.0..=255.0).contains(&canal) {
                return Err(format!(
                    "Amber color {} leaves the RGB domain 0..=255",
                    canal
                ));
            }
        }
        Ok(())
    }

    /// Amber as a 0..=255 color vector.
    pub fn amber_vec(&self) -> C {
        vec3(self.amber[0], self.amber[1], self.amber[2])
    }
}

/// Deterministic hash in 0..1 (splitmix64): same input, same value.
fn hashf(seed: u64, a: i64, b: i64) -> f32 {
    let mut z = seed
        ^ (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 40) as f32) / (1u64 << 24) as f32
}

/// Fog fraction at depth `t`: grows with density and distance.
pub fn fog_factor(density: f32, t: f32) -> f32 {
    let d = sat(density);
    1.0 - (-d * 0.08 * t.min(120.0)).exp()
}

/// Fog color per view.
fn fog_color(ap: &Appearance) -> C {
    match ap.view {
        AppearanceView::Neutral => vec3(168., 178., 188.),
        AppearanceView::BlueNight => vec3(18., 28., 52.),
        // Wet night fog is darker and greyer than blue night's:
        // the descriptor's fog colour (sRGB 0.04, 0.055, 0.09)
        // scaled to this module's RGB 0..=255 domain.
        AppearanceView::WetNight => vec3(10., 14., 23.),
    }
}

/// Simplified water sheet: flat gradient with a ripple whose phase is fixed by the seed and
/// whose advance is fixed by the instant. No `View::seconds`.
pub fn simplified_water(p: C, ap: &Appearance) -> C {
    let fase = hashf(ap.seed, 7919, 104729) * std::f32::consts::TAU;
    let ripple = (p.z * 4.0 + p.x * 1.3 + ap.instant * 2.0 + fase).sin();
    let dist = sat(p.length() * 0.012);
    vec3(10., 22., 44.).lerp(vec3(26., 46., 78.), dist) + vec3(14., 18., 26.) * ripple * 0.5
}

/// Light and atmosphere grade over an already measured color. In the neutral view with no fog it
/// returns the color intact, so `no_effects` is the identity.
pub fn grade(c: C, t: f32, ap: &Appearance) -> C {
    if ap.view == AppearanceView::Neutral && ap.fog <= 0.0 {
        return c;
    }
    let mut out = c;
    if ap.view == AppearanceView::BlueNight {
        // Blue night: darkens toward blue and reinforces warm accents with the chosen amber;
        // the bright lens keeps its place.
        let calido = sat((c.x - c.z - 24.0) / 128.0) * sat(c.x / 180.0);
        out = out * vec3(0.30, 0.40, 0.72) + vec3(3., 5., 12.);
        out = out.lerp(ap.amber_vec() * sat(c.x / 255.0), 0.35 * calido);
    }
    if ap.view == AppearanceView::WetNight {
        // Wet night (SAI-170): darker and more desaturated than
        // blue night — wet surfaces at night read near-black
        // with the lamp row (warm accents) reinforced. This is
        // a colour grade over already measured pixels: no rain
        // is simulated and no reflection is measured.
        let calido = sat((c.x - c.z - 24.0) / 128.0) * sat(c.x / 180.0);
        out = out * vec3(0.16, 0.22, 0.42) + vec3(2., 3., 7.);
        out = out.lerp(ap.amber_vec() * sat(c.x / 255.0), 0.55 * calido);
    }
    if ap.fog > 0.0 {
        out = out.lerp(fog_color(ap), fog_factor(ap.fog, t));
    }
    out
}

/// Contrast of the drone lens image against the pillar (SAI-016 AC2). Measured by tests and
// available to whoever integrates the viewer.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensContrast {
    /// Lens pixels (central zone looking at camera).
    pub lens_px: u32,
    /// Mean luminance of the lens, 0..255.
    pub lens_luminance: f32,
    /// Mean luminance of the visible pillar, 0..255.
    pub environment_luminance: f32,
    /// Absolute difference between both luminances.
    pub contrast: f32,
}

#[allow(dead_code)]
fn luminance(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// Direction the drone lens looks at at instant `t`: a single definition for drone shading and
/// for measuring its contrast.
fn lens_facing(t: f32) -> C {
    vec3(0.24 + 0.08 * (t * 1.2).sin(), 0.02, 1.).normalize()
}

/// The same measurement impacts serve to measure contrast: the lens is the drone's central zone and
/// the environment is the visible pillar.
#[allow(dead_code)]
pub fn measure_lens_contrast(v: &View, imagen: &[u8]) -> LensContrast {
    let facing = lens_facing(v.seconds);
    let (mut lens_px, mut lente_suma) = (0u32, 0f32);
    let (mut entorno_px, mut entorno_suma) = (0u32, 0f32);
    for y in 0..H {
        for x in 0..W {
            let ray = v.sample(x, y);
            let i = (y * W + x) * 3;
            if i + 2 >= imagen.len() {
                continue;
            }
            let lum = luminance(imagen[i], imagen[i + 1], imagen[i + 2]);
            match ray.nearest() {
                Some((Surface::Pier, _)) => {
                    entorno_px += 1;
                    entorno_suma += lum;
                }
                Some((Surface::Drone, t)) => {
                    let n = (v.eye + ray.dir * t - v.drone).normalize();
                    if (n - facing).length() < 0.30 {
                        lens_px += 1;
                        lente_suma += lum;
                    }
                }
                None => {}
            }
        }
    }
    let lente = if lens_px > 0 {
        lente_suma / lens_px as f32
    } else {
        0.0
    };
    let entorno = if entorno_px > 0 {
        entorno_suma / entorno_px as f32
    } else {
        0.0
    };
    LensContrast {
        lens_px,
        lens_luminance: lente,
        environment_luminance: entorno,
        contrast: (lente - entorno).abs(),
    }
}
fn sky(d: C) -> C {
    let h = d.y.max(0.);
    let az = d.x.atan2(-d.z);
    let s = vec3(-0.74, 0.135, -1.).normalize();
    let delta = (d - s).length();
    let mut c = vec3(251., 190., 136.).lerp(vec3(58., 122., 163.), sat(h * 2.7).sqrt());
    let cirrus = (h * 88.0 + 4.0 * (az * 3.).sin() + (h * 250. + az * 20.).sin() * 0.5).sin();
    c += vec3(24., 17., 12.) * sat(cirrus * 0.65 + 0.12) * sat(h * 5.);
    c += vec3(38., 40., 38.) * (-delta * 3.1).exp();
    if delta < 0.042 {
        c = vec3(255., 247., 209.);
    }
    for i in 0..3 {
        let z = i as f32;
        let a = az * 5.2 + 26.1 * z;
        let crest = (0.10 - 0.032 * z)
            + (a.sin() * 0.030
                + (a * 3.45).cos() * 0.015
                + (a * 6.3).sin() * 0.008
                + (a * 15.3).sin() * 0.003
                + (a * 93.).cos() * 0.0014)
                * (1.0 - z * 0.21);
        if d.y < crest {
            c = vec3(180., 155., 139.).lerp(vec3(54., 88., 106.), z * 0.43)
                + vec3(100., 73., 48.) * (-delta * 6.).exp();
        }
    }
    c
}
fn ocean(o: C, d: C, t: f32, layout: Layout) -> C {
    let p = o - d * (o.y / d.y);
    let a = d.x.atan2(-d.z);
    let ripple = (p.z * 6.2 + t * 1.6 + (p.x * 1.1 + p.z - t).sin() * 1.4).sin() * 0.52
        + (p.z * 17. + p.x * 1.8 - 2.2 * t + 3.1 * (p.x * 0.4 + t).cos()).cos() * 0.24
        + (p.z * 36. + p.x * 3.5 + t * 4.3).sin() * 0.19;
    let dist = sat(-d.y * 3.5);
    let mut c = vec3(149., 166., 167.).lerp(vec3(16., 62., 76.), dist.sqrt());
    c += vec3(32., 29., 22.) * ripple;
    let gloss = (-((a + 0.637).abs()) * 9.).exp();
    c += vec3(149., 103., 49.) * gloss * sat(0.35 + ripple * 1.6);
    let current = (p.x * 0.36 + t * 0.6).sin();
    let reflected = p.x - o.x * 0.24 + ripple * 0.35;
    if reflected.abs() < 1.0 && (p.z - 0.58).abs() < 2.4 + ripple * 1.9 + 0.1 * current {
        c = c.lerp(vec3(216., 92., 42.), 0.36 * sat(0.8 + ripple));
    }
    // The reflection under the pillar looks dark: the footprint is the measured pillar's,
    // widened by the shading margin; 6.7 is the shadow's reach toward the camera, not a pillar bound.
    if p.x > layout.pier_lo.x - 0.06 - 0.18 * ripple
        && p.x < layout.pier_hi.x + 0.06 + 0.18 * ripple
        && p.z > layout.pier_lo.z - 0.05
        && p.z < 6.7
    {
        c *= 0.58;
    }
    c
}
fn background(v: &View, d: C, ap: &Appearance) -> (C, f32) {
    let mut best = if d.y < 0. { -v.eye.y / d.y } else { 1.0e6 };
    let mut hit = None;
    // Far structures, always behind the subject.
    for &(x, z, w, h) in &[
        (-13., -11., 1.5, 6.6),
        (-16., -11., 0.4, 8.0),
        (-8., -23., 1.25, 4.8),
        (-5.9, -17., 0.32, 2.4),
        (6., -8., 1., 6.0),
        (7.7, -8., 0.28, 7.5),
        (13., -17., 2., 4.0),
        (-25., -14., 2., 4.5),
        (-40., -17., 1.7, 9.5),
    ] {
        if let Some(t) = hit_box(v.eye, d, vec3(x - w, 0., z - 1.), vec3(x + w, h, z + 1.))
            && t < best
        {
            best = t;
            let p = v.eye + d * t;
            let face = p.z > z + 0.999;
            let mut c = if face {
                vec3(39., 63., 76.)
            } else {
                vec3(72., 99., 108.)
            };
            if (h - p.y) < 0.09 {
                c = vec3(248., 186., 117.)
            }
            if ((p.y + 0.25) * 2.1).fract() < 0.18 && ((p.x + p.z) * 2.2).rem_euclid(1.0) < 0.36 {
                c += vec3(90., 74., 44.);
            }
            hit = Some(c.lerp(vec3(236., 185., 143.), sat((t - 11.) * 0.013 + 0.13)));
        }
    }
    match hit {
        Some(c) => (c, best.min(120.0)),
        None => {
            if d.y < 0. {
                let t = -v.eye.y / d.y;
                let c = if ap.simple_water {
                    simplified_water(v.eye + d * t, ap)
                } else {
                    ocean(v.eye, d, v.seconds, v.layout())
                };
                (c, t)
            } else {
                (sky(d), 120.0)
            }
        }
    }
}
/// Shading of the pillar at impact point `p`. The front faces, edges and side strip bounds come from the same
/// `Layout` that measured the impact (SAI-041); the rest are material motifs anchored to those faces, not pillar dimensions.
fn pier(p: C, layout: Layout) -> C {
    let front = p.z > layout.pier_hi.z - 0.001;
    let u = if front { p.x } else { p.z - layout.pier_hi.z };
    let mut c = if front {
        vec3(33., 53., 66.)
    } else {
        vec3(50., 79., 92.)
    };
    let rib = (u * 12.).cos();
    c += Vec3::splat(1.2 * rib + 1.7 * (p.y * 0.9).sin());
    let edge = (p.x - layout.pier_lo.x)
        .abs()
        .min((p.x - layout.pier_hi.x).abs());
    if front && edge < 0.025 {
        c = vec3(119., 148., 149.);
    }
    if front && u.abs() > 0.72 && u.abs() < 0.86 {
        c *= 0.64;
    }
    if front && (u.abs() - 0.80).abs() < 0.024 && (p.y * 0.68).fract() < 0.77 {
        c = vec3(132., 231., 213.);
    }
    if !front && (p.z - (layout.pier_lo.z + 0.09)).abs() < 0.02 {
        c = vec3(182., 232., 220.);
    }
    let panel = (p.y + 0.63).rem_euclid(1.29);
    if panel < 0.022 || (front && (p.x.abs() - 0.59).abs() < 0.009) {
        c *= 0.51;
    }
    if panel > 0.023 && panel < 0.032 {
        c *= 1.33;
    }
    if front && (p.y - 2.05).abs() < 0.34 && u.abs() < 0.34 {
        let diamond = u.abs() + (p.y - 2.05).abs();
        if (diamond - 0.273).abs() < 0.022 || diamond < 0.086 {
            c = vec3(234., 157., 79.)
        }
    }
    if (p.y - 1.11).abs() < 0.046 || (p.y - 1.24).abs() < 0.014 {
        c = vec3(222., 129., 62.);
    }
    c * (1.0 - 0.32 * sat(1.5 - p.y))
}
fn drone(n: C, d: C, t: f32) -> C {
    let lamp = vec3(-0.71, 0.68, 0.28).normalize();
    let facing = lens_facing(t);
    let radius = (n - facing).length();
    let mut c = vec3(252., 97., 35.);
    let dark = vec3(24., 37., 49.);
    let ivory = vec3(239., 215., 158.);
    if n.y.abs() < 0.12 || (n.y.abs() - 0.66).abs() < 0.014 {
        c = dark;
    }
    if (n.y - 0.48).abs() < 0.041 {
        c = ivory;
    }
    if n.x.abs() > 0.86 {
        c = if n.x.abs() > 0.91 { ivory } else { dark };
    }
    if n.y.abs() < 0.022 && n.x.abs() > 0.53 {
        return vec3(137., 245., 245.);
    }
    if radius < 0.47 {
        c = ivory;
    }
    if radius < 0.43 {
        c = dark;
    }
    if radius < 0.35 {
        c = vec3(77., 115., 125.);
    }
    if radius < 0.305 {
        c = vec3(17., 34., 50.);
    }
    let half = (lamp - d).normalize();
    let fresnel = (1. + n.dot(d)).clamp(0., 1.).powi(3);
    let light = 0.56 + 0.53 * n.dot(lamp).max(0.) + 0.19 * n.y;
    let glint = sat(n.dot(half)).powi(48);
    c = c * light + vec3(251., 226., 179.) * glint * 0.62 + vec3(106., 151., 163.) * fresnel;
    if radius < 0.30 {
        c += vec3(43., 127., 145.) * sat(1. - radius * 3.0);
        if radius < 0.125 || (radius - 0.25).abs() < 0.015 {
            c = vec3(149., 249., 250.);
        }
        if radius < 0.072 {
            c = vec3(241., 254., 255.);
        }
    }
    c
}
pub fn rgb(v: &View) -> Vec<u8> {
    rgb_with(v, &Appearance::no_effects())
}

/// Like `rgb`, with the chosen appearance. Impacts are the same as measurement's; appearance only recolors (SAI-016).
/// `no_effects` reproduces `rgb` pixel by pixel. Validate first with `Appearance::validate` at the boundary.
pub fn rgb_with(v: &View, ap: &Appearance) -> Vec<u8> {
    let mut out = Vec::with_capacity(W * H * 3);
    for y in 0..H {
        for x in 0..W {
            let ray = v.sample(x, y);
            let d = ray.dir;
            // Color comes from the same closest object measurement uses.
            let (c0, t) = match ray.nearest() {
                Some((Surface::Pier, t)) => (pier(v.eye + d * t, v.layout()), t),
                Some((Surface::Drone, t)) => (
                    drone((v.eye + d * t - v.drone).normalize(), d, v.seconds),
                    t,
                ),
                None => background(v, d, ap),
            };
            let c = grade(c0, t, ap);
            let vx = x as f32 / W as f32 - 0.5;
            let vy = y as f32 / H as f32 - 0.5;
            let grano = if ap.seeded_grain() {
                let seed = ap.seed ^ ap.instant.to_bits() as u64;
                (hashf(seed, x as i64, y as i64) - 0.5) * 6.
            } else {
                (noise((x + y * W) as f32) - 0.5) * 3.
            };
            let col = c * (1. - 0.30 * (vx * vx + vy * vy)) + Vec3::splat(grano);
            out.extend_from_slice(&col.to_array().map(|s| s.round() as u8));
        }
    }
    out
}

pub fn jpeg(view: &View) -> Result<Vec<u8>, EncodingError> {
    let mut image = Vec::new();
    Encoder::new(&mut image, 88).encode(&rgb(view), W as u16, H as u16, ColorType::Rgb)?;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Layout, Sample, View};

    fn view() -> View {
        View::new(120, 960, 24, 500)
    }

    /// SAI-016 AC3: no-effects mode reproduces `rgb` and the same seed and instant reproduce the image; another seed changes it.
    #[test]
    fn no_effects_is_identity_and_the_night_is_deterministic() {
        let v = view();
        assert_eq!(rgb(&v), rgb_with(&v, &Appearance::no_effects()));
        let night = Appearance::night(42, 12.5, 0.35);
        let a = rgb_with(&v, &night);
        let b = rgb_with(&v, &night);
        assert_eq!(a, b);
        let otra = rgb_with(&v, &Appearance::night(43, 12.5, 0.35));
        assert_ne!(a, otra);
        assert_ne!(a, rgb(&v));
    }

    /// SAI-016 AC1/AC2: appearance does not touch impacts and fog reduces lens contrast against its environment.
    #[test]
    fn appearance_keeps_impacts_and_fog_reduces_contrast() {
        // The frame is chosen where the lens is seen in neutral: there fog must lower its contrast without changing which pixels are lens.
        let mut elegida = None;
        for frame in [0u16, 240, 480, 720, 900, 959] {
            let v = View::new(frame, 960, 24, 500);
            let img = rgb_with(&v, &Appearance::night(7, 3.0, 0.0));
            let c = measure_lens_contrast(&v, &img);
            if c.lens_px > 0 && c.environment_luminance > 0.0 {
                elegida = Some((v, c));
                break;
            }
        }
        let (v, _) = elegida.expect("some frame shows the lens");
        let clara = Appearance::night(7, 3.0, 0.0);
        let img_clara = rgb_with(&v, &clara);
        let c_clara = measure_lens_contrast(&v, &img_clara);
        assert!(c_clara.lens_px > 0);
        assert!(c_clara.environment_luminance > 0.0);
        let espesa = Appearance::night(7, 3.0, 0.85);
        let img_espesa = rgb_with(&v, &espesa);
        let c_espesa = measure_lens_contrast(&v, &img_espesa);
        assert_eq!(c_espesa.lens_px, c_clara.lens_px);
        assert!(
            c_espesa.contrast < c_clara.contrast,
            "fog 0.85 must contrast less than no fog: {} vs {}",
            c_espesa.contrast,
            c_clara.contrast
        );
        // Impacts are sampled before grading: the same view gives them for any appearance, with drone and pillar present.
        let (mut dron, mut pilar) = (0u32, 0u32);
        for y in (0..H).step_by(17) {
            for x in (0..W).step_by(13) {
                match v.sample(x, y).nearest() {
                    Some((Surface::Drone, _)) => dron += 1,
                    Some((Surface::Pier, _)) => pilar += 1,
                    None => {}
                }
            }
        }
        assert!(dron > 0 && pilar > 0);
    }

    /// SAI-016 AC3: out of domain is rejected with cause.
    #[test]
    fn out_of_domain_values_are_rejected() {
        assert!(Appearance::no_effects().validate().is_ok());
        assert!(Appearance::night(1, 0.0, 1.0).validate().is_ok());
        for mala in [
            Appearance {
                fog: 1.5,
                ..Appearance::no_effects()
            },
            Appearance {
                fog: -0.1,
                ..Appearance::no_effects()
            },
            Appearance {
                fog: f32::NAN,
                ..Appearance::no_effects()
            },
            Appearance {
                instant: -1.0,
                ..Appearance::no_effects()
            },
            Appearance {
                amber: [300.0, 0.0, 0.0],
                ..Appearance::no_effects()
            },
        ] {
            let err = mala.validate().unwrap_err();
            assert!(!err.is_empty());
        }
    }

    /// SAI-041 AC1: bounds pillar shading used as literals (front plane, x edges and side strip) now come from the received
    /// `Layout`. Changing the arrangement via the public API moves the motif with the pillar; with literals, the `custom`/`puerto` pairs
    /// below would diverge.
    #[test]
    fn the_pillar_shading_follows_the_layout_bounds() {
        let puerto = Layout::puerto();
        let custom = Layout {
            pier_lo: vec3(-0.45, -0.1, 1.9),
            pier_hi: vec3(0.45, 6.4, 2.8),
            ..Layout::puerto()
        };
        // Front edge: each arrangement highlights its own edge.
        let borde_puerto = pier(vec3(puerto.pier_hi.x, 3.0, puerto.pier_hi.z), puerto);
        let borde_custom = pier(vec3(custom.pier_hi.x, 3.0, custom.pier_hi.z), custom);
        assert_eq!(borde_puerto, borde_custom);
        assert_eq!(borde_puerto, vec3(119., 148., 149.));
        // The same point stops being an edge under the other arrangement.
        assert_ne!(
            pier(vec3(puerto.pier_hi.x, 3.0, puerto.pier_hi.z), custom),
            borde_puerto
        );
        assert_ne!(
            pier(vec3(custom.pier_hi.x, 3.0, custom.pier_hi.z), puerto),
            borde_custom
        );
        // Front plane: the point of each front is shaded as front in its arrangement and as side in the other.
        let frente_custom = pier(vec3(0., 3.0, custom.pier_hi.z), custom);
        assert_eq!(frente_custom, pier(vec3(0., 3.0, puerto.pier_hi.z), puerto));
        assert_ne!(pier(vec3(0., 3.0, custom.pier_hi.z), puerto), frente_custom);
        // Side: the origin at `pier_hi.z` gives the same motif at equal front displacement, although the absolute bound changes.
        assert_eq!(
            pier(vec3(0., 3.0, custom.pier_hi.z - 0.5), custom),
            pier(vec3(0., 3.0, puerto.pier_hi.z - 0.5), puerto)
        );
        // Side strip: at 0.09 from `pier_lo.z` in each arrangement.
        let franja_puerto = pier(vec3(0., 3.0, puerto.pier_lo.z + 0.09), puerto);
        assert_eq!(
            pier(vec3(0., 3.0, custom.pier_lo.z + 0.09), custom),
            franja_puerto
        );
        assert_ne!(
            pier(vec3(0., 3.0, puerto.pier_hi.z - 0.5), puerto),
            franja_puerto
        );
    }

    /// SAI-041 AC2: a single depth resolution for measuring and for coloring. `Sample::nearest` is the function shared by
    /// `visible`/`occluder` (measurement) and the `rgb_with` match (color); its edge cases are pinned here.
    #[test]
    fn the_tie_and_the_pillar_behind_are_resolved_once() {
        let muestra = |drone_t, pier_t| Sample {
            dir: Vec3::NEG_Z,
            drone_t,
            pier_t,
        };
        // Tie at equal depth: the pillar wins and covers the probe.
        let empate = muestra(Some(4.), Some(4.));
        assert_eq!(empate.nearest(), Some((Surface::Pier, 4.)));
        assert!(!empate.visible());
        assert_eq!(empate.occluder(), Some((Surface::Pier, 4.)));
        // Object behind the probe: the probe rules, with no occluder.
        let detras = muestra(Some(4.), Some(6.));
        assert_eq!(detras.nearest(), Some((Surface::Drone, 4.)));
        assert!(detras.visible());
        assert_eq!(detras.occluder(), None);
        // Pillar in front and single-primitive or none cases.
        assert_eq!(
            muestra(Some(6.), Some(4.)).nearest(),
            Some((Surface::Pier, 4.))
        );
        assert_eq!(muestra(None, Some(4.)).nearest(), Some((Surface::Pier, 4.)));
        assert_eq!(
            muestra(Some(4.), None).nearest(),
            Some((Surface::Drone, 4.))
        );
        assert_eq!(muestra(None, None).nearest(), None);
    }

    /// SAI-041 AC2 (integration): with the pillar behind, color shows the whole probe; with the pillar in front, the pixel only
    /// coincides with the behind one where measurement deems it visible.
    #[test]
    fn the_color_follows_the_measure_with_the_pillar_on_both_sides() {
        let detras = Layout {
            pier_lo: vec3(-0.45, -0.1, -5.0),
            pier_hi: vec3(0.45, 6.4, -3.9),
            ..Layout::puerto()
        };
        let delante = Layout {
            pier_lo: vec3(-0.45, -0.1, 2.5),
            pier_hi: vec3(0.45, 6.4, 3.6),
            ..detras
        };
        let v_d = View::with_layout(0u16, 120u16, 24, 0, detras);
        let v_p = View::with_layout(0u16, 120u16, 24, 0, delante);
        let img_d = rgb(&v_d);
        let img_p = rgb(&v_p);
        let (mut iguales, mut distintos, mut visibles_p) = (0u32, 0u32, 0u32);
        for y in 0..H {
            for x in 0..W {
                let s_p = v_p.sample(x, y);
                if s_p.drone_t.is_none() {
                    continue;
                }
                if s_p.visible() {
                    visibles_p += 1;
                }
                let i = (y * W + x) * 3;
                if img_d[i..i + 3] == img_p[i..i + 3] {
                    iguales += 1;
                } else {
                    distintos += 1;
                }
            }
        }
        assert_eq!(iguales, visibles_p);
        assert!(distintos > 0, "delante debe tapar parte de la sonda");
        assert!(
            visibles_p > 0,
            "in front still lets part of the probe be seen"
        );
        // And behind, nothing is covered: visible = isolated across the whole frame.
        let (mut aislados_d, mut visibles_d) = (0u32, 0u32);
        for y in 0..H {
            for x in 0..W {
                let s_d = v_d.sample(x, y);
                if s_d.drone_t.is_some() {
                    aislados_d += 1;
                    if s_d.visible() {
                        visibles_d += 1;
                    }
                }
            }
        }
        assert_eq!(visibles_d, aislados_d);
    }

    /// SAI-041 AC3: Puerto reference counts at F72 (with `near.json`'s 500 cm end) do not change. The planner's measurement
    /// counts `drone_t.is_some()` as isolated and `visible()` as visible; this count uses the same sample.
    #[test]
    fn puerto_f72_counts_unchanged() {
        let v = View::new(72, 120, 24, 500);
        assert_eq!(v.layout().pier_lo, Layout::puerto().pier_lo);
        assert_eq!(v.layout().pier_hi, Layout::puerto().pier_hi);
        let (mut aislados, mut visibles) = (0u32, 0u32);
        for y in 0..H {
            for x in 0..W {
                let s = v.sample(x, y);
                if s.drone_t.is_some() {
                    aislados += 1;
                    if s.visible() {
                        visibles += 1;
                    }
                }
            }
        }
        assert_eq!((aislados, visibles), (9312, 8268));
    }
}
