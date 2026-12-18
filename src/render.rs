//! Color de previsualización. El cielo, la costa y el agua son fondo escénico.
//! Las reglas miden la geometría opaca antes de la iluminación y la compresión.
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

/// Vista de apariencia: el mismo mundo y la misma cámara, otra luz (SAI-016).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vista {
    /// Maqueta neutra: el aspecto actual de `rgb`, sin efectos.
    Neutra,
    /// Noche azul con balizas ámbar sobre niebla y agua simplificada.
    NocheAzul,
}

impl Vista {
    /// Nombre estable de la vista en informes y argumentos.
    pub fn nombre(self) -> &'static str {
        match self {
            Vista::Neutra => "neutra",
            Vista::NocheAzul => "noche-azul",
        }
    }
}

/// Ámbar de las balizas por defecto, en RGB 0..=255.
pub const AMBAR_DEFECTO: [f32; 3] = [252.0, 176.0, 58.0];

/// Apariencia controlable (SAI-016): grado lumínico y atmosférico aplicado
/// tras medir la geometría. Nunca altera impactos, cobertura ni trayectoria;
/// solo recolorea píxeles ya clasificados. Todo efecto deriva de campos
/// explícitos (semilla e instante incluidos): sin reloj ni aleatoriedad del
/// sistema, la misma apariencia reproduce la misma imagen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Apariencia {
    /// Vista neutra o noche azul.
    pub vista: Vista,
    /// Semilla del grano y del agua simplificada.
    pub semilla: u64,
    /// Instante del efecto, en segundos; solo entra en el agua y el grano.
    pub instante: f32,
    /// Densidad de niebla en 0..=1; 0 es sin niebla.
    pub niebla: f32,
    /// Color ámbar de las balizas, RGB 0..=255 por canal.
    pub ambar: [f32; 3],
    /// Si el agua se dibuja con la lámina simplificada y determinista.
    pub agua_simple: bool,
}

impl Apariencia {
    /// Mode sin efectos: vista neutra que reproduce `rgb` píxel a píxel.
    pub fn sin_efectos() -> Self {
        Self {
            vista: Vista::Neutra,
            semilla: 0,
            instante: 0.0,
            niebla: 0.0,
            ambar: AMBAR_DEFECTO,
            agua_simple: false,
        }
    }

    /// Noche azul con la densidad, semilla e instante dados; el agua va
    /// simplificada por defecto en esta vista.
    // Superficie para el operador vía `modules::parse` y para las pruebas.
    #[allow(dead_code)]
    pub fn noche(semilla: u64, instante: f32, niebla: f32) -> Self {
        Self {
            vista: Vista::NocheAzul,
            semilla,
            instante,
            niebla,
            ambar: AMBAR_DEFECTO,
            agua_simple: true,
        }
    }

    /// Rechaza los valores fuera de dominio, con la causa en el mensaje.
    pub fn validar(&self) -> Result<(), String> {
        if !self.niebla.is_finite() || !(0.0..=1.0).contains(&self.niebla) {
            return Err(format!(
                "La densidad de niebla {} debe estar entre 0 y 1",
                self.niebla
            ));
        }
        if !self.instante.is_finite() || self.instante < 0.0 {
            return Err(format!(
                "El instante {} debe ser un número finito mayor o igual que 0",
                self.instante
            ));
        }
        for canal in self.ambar {
            if !canal.is_finite() || !(0.0..=255.0).contains(&canal) {
                return Err(format!(
                    "El color ámbar {} sale del dominio RGB 0..=255",
                    canal
                ));
            }
        }
        Ok(())
    }

    /// El ámbar como vector de color 0..=255.
    pub fn ambar_vec(&self) -> C {
        vec3(self.ambar[0], self.ambar[1], self.ambar[2])
    }
}

/// Hash determinista en 0..1 (splitmix64): misma entrada, mismo valor.
fn hashf(semilla: u64, a: i64, b: i64) -> f32 {
    let mut z = semilla
        ^ (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 40) as f32) / (1u64 << 24) as f32
}

/// Fracción de niebla a la profundidad `t`: crece con densidad y distancia.
pub fn factor_niebla(densidad: f32, t: f32) -> f32 {
    let d = sat(densidad);
    1.0 - (-d * 0.08 * t.min(120.0)).exp()
}

/// Color de la niebla según la vista.
fn color_niebla(ap: &Apariencia) -> C {
    match ap.vista {
        Vista::Neutra => vec3(168., 178., 188.),
        Vista::NocheAzul => vec3(18., 28., 52.),
    }
}

/// Lámina de agua simplificada: gradiente plano con una ondulación cuya fase
/// fija la semilla y cuyo avance fija el instante. Sin `View::seconds`.
pub fn agua_simplificada(p: C, ap: &Apariencia) -> C {
    let fase = hashf(ap.semilla, 7919, 104729) * std::f32::consts::TAU;
    let ripple = (p.z * 4.0 + p.x * 1.3 + ap.instante * 2.0 + fase).sin();
    let dist = sat(p.length() * 0.012);
    vec3(10., 22., 44.).lerp(vec3(26., 46., 78.), dist) + vec3(14., 18., 26.) * ripple * 0.5
}

/// Grado lumínico y atmosférico sobre un color ya medido. En la vista neutra
/// sin niebla devuelve el color intacto, así que `sin_efectos` es la identidad.
pub fn graduar(c: C, t: f32, ap: &Apariencia) -> C {
    if ap.vista == Vista::Neutra && ap.niebla <= 0.0 {
        return c;
    }
    let mut out = c;
    if ap.vista == Vista::NocheAzul {
        // Noche azul: oscurece hacia el azul y refuerza los acentos cálidos
        // con el ámbar elegido; la lente brillante conserva su sitio.
        let calido = sat((c.x - c.z - 24.0) / 128.0) * sat(c.x / 180.0);
        out = out * vec3(0.30, 0.40, 0.72) + vec3(3., 5., 12.);
        out = out.lerp(ap.ambar_vec() * sat(c.x / 255.0), 0.35 * calido);
    }
    if ap.niebla > 0.0 {
        out = out.lerp(color_niebla(ap), factor_niebla(ap.niebla, t));
    }
    out
}

/// Contraste de la imagen de la lente del dron frente al pilar (SAI-016 AC2).
// Medido por las pruebas y disponible para quien integre el visor.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContrasteLente {
    /// Píxeles de la lente (zona central que mira a cámara).
    pub lente_px: u32,
    /// Luminancia media de la lente, 0..255.
    pub lente_luminancia: f32,
    /// Luminancia media del pilar visible, 0..255.
    pub entorno_luminancia: f32,
    /// Diferencia absoluta entre ambas luminancias.
    pub contraste: f32,
}

#[allow(dead_code)]
fn luminancia(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// Dirección que mira la lente del dron en el instante `t`: una sola
/// definición para el sombreado del dron y para medir su contraste.
fn facing_lente(t: f32) -> C {
    vec3(0.24 + 0.08 * (t * 1.2).sin(), 0.02, 1.).normalize()
}

/// Los mismos impactos de la medición sirven para medir el contraste: la
/// lente es la zona central del dron y el entorno es el pilar visible.
#[allow(dead_code)]
pub fn medir_contraste_lente(v: &View, imagen: &[u8]) -> ContrasteLente {
    let facing = facing_lente(v.seconds);
    let (mut lente_px, mut lente_suma) = (0u32, 0f32);
    let (mut entorno_px, mut entorno_suma) = (0u32, 0f32);
    for y in 0..H {
        for x in 0..W {
            let ray = v.sample(x, y);
            let i = (y * W + x) * 3;
            if i + 2 >= imagen.len() {
                continue;
            }
            let lum = luminancia(imagen[i], imagen[i + 1], imagen[i + 2]);
            match ray.nearest() {
                Some((Surface::Pier, _)) => {
                    entorno_px += 1;
                    entorno_suma += lum;
                }
                Some((Surface::Drone, t)) => {
                    let n = (v.eye + ray.dir * t - v.drone).normalize();
                    if (n - facing).length() < 0.30 {
                        lente_px += 1;
                        lente_suma += lum;
                    }
                }
                None => {}
            }
        }
    }
    let lente = if lente_px > 0 {
        lente_suma / lente_px as f32
    } else {
        0.0
    };
    let entorno = if entorno_px > 0 {
        entorno_suma / entorno_px as f32
    } else {
        0.0
    };
    ContrasteLente {
        lente_px,
        lente_luminancia: lente,
        entorno_luminancia: entorno,
        contraste: (lente - entorno).abs(),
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
    // El reflejo bajo el pilar se ve oscuro: la huella es la del pilar
    // medido, ensanchada por el margen del sombreado; 6.7 es el alcance
    // de la sombra hacia la cámara, no una cota del pilar.
    if p.x > layout.pier_lo.x - 0.06 - 0.18 * ripple
        && p.x < layout.pier_hi.x + 0.06 + 0.18 * ripple
        && p.z > layout.pier_lo.z - 0.05
        && p.z < 6.7
    {
        c *= 0.58;
    }
    c
}
fn background(v: &View, d: C, ap: &Apariencia) -> (C, f32) {
    let mut best = if d.y < 0. { -v.eye.y / d.y } else { 1.0e6 };
    let mut hit = None;
    // Estructuras lejanas, siempre por detrás del sujeto.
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
                let c = if ap.agua_simple {
                    agua_simplificada(v.eye + d * t, ap)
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
/// Sombreado del pilar en el punto de impacto `p`. Las cotas del
/// frente, los bordes y la franja lateral salen de la misma `Layout`
/// que midió el impacto (SAI-041); el resto son motivos del material
/// anclados a esas caras, no dimensiones del pilar.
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
    let facing = facing_lente(t);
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
    rgb_con(v, &Apariencia::sin_efectos())
}

/// Como `rgb`, con la apariencia elegida. Los impactos son los mismos de la
/// medición; la apariencia solo recolorea (SAI-016). `sin_efectos` reproduce
/// `rgb` píxel a píxel. Valide antes con `Apariencia::validar` en la frontera.
pub fn rgb_con(v: &View, ap: &Apariencia) -> Vec<u8> {
    let mut out = Vec::with_capacity(W * H * 3);
    for y in 0..H {
        for x in 0..W {
            let ray = v.sample(x, y);
            let d = ray.dir;
            // El color sale del mismo objeto más cercano que usa la medición.
            let (c0, t) = match ray.nearest() {
                Some((Surface::Pier, t)) => (pier(v.eye + d * t, v.layout()), t),
                Some((Surface::Drone, t)) => (
                    drone((v.eye + d * t - v.drone).normalize(), d, v.seconds),
                    t,
                ),
                None => background(v, d, ap),
            };
            let c = graduar(c0, t, ap);
            let vx = x as f32 / W as f32 - 0.5;
            let vy = y as f32 / H as f32 - 0.5;
            let grano = if ap.vista == Vista::NocheAzul {
                let semilla = ap.semilla ^ ap.instante.to_bits() as u64;
                (hashf(semilla, x as i64, y as i64) - 0.5) * 6.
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

    fn vista() -> View {
        View::new(120, 960, 24, 500)
    }

    /// SAI-016 AC3: el modo sin efectos reproduce `rgb` y la misma semilla e
    /// instante reproducen la imagen; otra semilla la cambia.
    #[test]
    fn sin_efectos_es_identidad_y_la_noche_es_determinista() {
        let v = vista();
        assert_eq!(rgb(&v), rgb_con(&v, &Apariencia::sin_efectos()));
        let noche = Apariencia::noche(42, 12.5, 0.35);
        let a = rgb_con(&v, &noche);
        let b = rgb_con(&v, &noche);
        assert_eq!(a, b);
        let otra = rgb_con(&v, &Apariencia::noche(43, 12.5, 0.35));
        assert_ne!(a, otra);
        assert_ne!(a, rgb(&v));
    }

    /// SAI-016 AC1/AC2: la apariencia no toca los impactos y la niebla reduce
    /// el contraste de la lente frente a su entorno.
    #[test]
    fn la_apariencia_conserva_impactos_y_la_niebla_reduce_el_contraste() {
        // El fotograma se elige donde la lente se ve en neutro: allí la
        // niebla debe bajar su contraste sin cambiar qué píxeles son lente.
        let mut elegida = None;
        for frame in [0u16, 240, 480, 720, 900, 959] {
            let v = View::new(frame, 960, 24, 500);
            let img = rgb_con(&v, &Apariencia::noche(7, 3.0, 0.0));
            let c = medir_contraste_lente(&v, &img);
            if c.lente_px > 0 && c.entorno_luminancia > 0.0 {
                elegida = Some((v, c));
                break;
            }
        }
        let (v, _) = elegida.expect("algún fotograma muestra la lente");
        let clara = Apariencia::noche(7, 3.0, 0.0);
        let img_clara = rgb_con(&v, &clara);
        let c_clara = medir_contraste_lente(&v, &img_clara);
        assert!(c_clara.lente_px > 0);
        assert!(c_clara.entorno_luminancia > 0.0);
        let espesa = Apariencia::noche(7, 3.0, 0.85);
        let img_espesa = rgb_con(&v, &espesa);
        let c_espesa = medir_contraste_lente(&v, &img_espesa);
        assert_eq!(c_espesa.lente_px, c_clara.lente_px);
        assert!(
            c_espesa.contraste < c_clara.contraste,
            "niebla 0.85 debe contrastar menos que sin niebla: {} vs {}",
            c_espesa.contraste,
            c_clara.contraste
        );
        // Los impactos se muestrean antes de graduar: la misma vista los da
        // para cualquier apariencia, con el dron y el pilar presentes.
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

    /// SAI-016 AC3: fuera de dominio se rechaza con causa.
    #[test]
    fn los_valores_fuera_de_dominio_se_rechazan() {
        assert!(Apariencia::sin_efectos().validar().is_ok());
        assert!(Apariencia::noche(1, 0.0, 1.0).validar().is_ok());
        for mala in [
            Apariencia {
                niebla: 1.5,
                ..Apariencia::sin_efectos()
            },
            Apariencia {
                niebla: -0.1,
                ..Apariencia::sin_efectos()
            },
            Apariencia {
                niebla: f32::NAN,
                ..Apariencia::sin_efectos()
            },
            Apariencia {
                instante: -1.0,
                ..Apariencia::sin_efectos()
            },
            Apariencia {
                ambar: [300.0, 0.0, 0.0],
                ..Apariencia::sin_efectos()
            },
        ] {
            let err = mala.validar().unwrap_err();
            assert!(!err.is_empty());
        }
    }

    /// SAI-041 AC1: las cotas que el sombreado del pilar usaba como
    /// literales (plano del frente, bordes en x y franja lateral) salen
    /// ahora de la `Layout` recibida. Cambiar la disposición por la
    /// API pública mueve el motivo con el pilar; con literales, los
    /// pares `custom`/`puerto` de abajo divergirían.
    #[test]
    fn el_sombreado_del_pilar_sigue_las_cotas_de_la_disposicion() {
        let puerto = Layout::puerto();
        let custom = Layout {
            pier_lo: vec3(-0.45, -0.1, 1.9),
            pier_hi: vec3(0.45, 6.4, 2.8),
            ..Layout::puerto()
        };
        // Borde del frente: cada disposición destaca su propio borde.
        let borde_puerto = pier(vec3(puerto.pier_hi.x, 3.0, puerto.pier_hi.z), puerto);
        let borde_custom = pier(vec3(custom.pier_hi.x, 3.0, custom.pier_hi.z), custom);
        assert_eq!(borde_puerto, borde_custom);
        assert_eq!(borde_puerto, vec3(119., 148., 149.));
        // El mismo punto deja de ser borde con la otra disposición.
        assert_ne!(
            pier(vec3(puerto.pier_hi.x, 3.0, puerto.pier_hi.z), custom),
            borde_puerto
        );
        assert_ne!(
            pier(vec3(custom.pier_hi.x, 3.0, custom.pier_hi.z), puerto),
            borde_custom
        );
        // Plano del frente: el punto de cada frente se sombrea como
        // frente en su disposición y como lateral en la otra.
        let frente_custom = pier(vec3(0., 3.0, custom.pier_hi.z), custom);
        assert_eq!(frente_custom, pier(vec3(0., 3.0, puerto.pier_hi.z), puerto));
        assert_ne!(pier(vec3(0., 3.0, custom.pier_hi.z), puerto), frente_custom);
        // Lateral: el origen en `pier_hi.z` da el mismo motivo a igual
        // desplazamiento del frente, aunque la cota absoluta cambie.
        assert_eq!(
            pier(vec3(0., 3.0, custom.pier_hi.z - 0.5), custom),
            pier(vec3(0., 3.0, puerto.pier_hi.z - 0.5), puerto)
        );
        // Franja lateral: a 0,09 de `pier_lo.z` en cada disposición.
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

    /// SAI-041 AC2: una sola resolución de profundidad para medir y
    /// para colorear. `Sample::nearest` es la función que comparten
    /// `visible`/`occluder` (medición) y el `match` de `rgb_con`
    /// (color); aquí se fijan sus casos borde.
    #[test]
    fn el_empate_y_el_pilar_detras_se_resuelven_una_sola_vez() {
        let muestra = |drone_t, pier_t| Sample {
            dir: Vec3::NEG_Z,
            drone_t,
            pier_t,
        };
        // Empate en igual profundidad: gana el pilar y tapa la sonda.
        let empate = muestra(Some(4.), Some(4.));
        assert_eq!(empate.nearest(), Some((Surface::Pier, 4.)));
        assert!(!empate.visible());
        assert_eq!(empate.occluder(), Some((Surface::Pier, 4.)));
        // Objeto detrás de la sonda: manda la sonda, sin oclusor.
        let detras = muestra(Some(4.), Some(6.));
        assert_eq!(detras.nearest(), Some((Surface::Drone, 4.)));
        assert!(detras.visible());
        assert_eq!(detras.occluder(), None);
        // Pilar delante y casos de una sola primitiva o ninguna.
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

    /// SAI-041 AC2 (integración): con el pilar detrás el color muestra
    /// la sonda entera; con el pilar delante, el píxel solo coincide
    /// con el de detrás donde la medición la da por visible.
    #[test]
    fn el_color_sigue_a_la_medida_con_el_pilar_en_ambos_lados() {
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
        assert!(visibles_p > 0, "delante aún deja ver parte de la sonda");
        // Y detrás no se tapa nada: visibles = aislados en todo el frame.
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

    /// SAI-041 AC3: los recuentos de referencia de Puerto en F72 (con
    /// el final de 500 cm de `near.json`) no cambian. La medición del
    /// planificador cuenta `drone_t.is_some()` como aislados y
    /// `visible()` como visibles; este recuento usa la misma muestra.
    #[test]
    fn recuentos_de_puerto_f72_sin_cambios() {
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
