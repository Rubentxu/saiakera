//! Color de previsualización. El cielo, la costa y el agua son fondo escénico.
//! Las reglas miden la geometría opaca antes de la iluminación y la compresión.
use crate::scene::{H, Surface, View, W, hit_box};
use glam::{Vec3, vec3};
use jpeg_encoder::{ColorType, Encoder, EncodingError};
type C = Vec3;
fn sat(x: f32) -> f32 {
    x.clamp(0., 1.)
}
fn noise(x: f32) -> f32 {
    (x.sin() * 1345.535).rem_euclid(1.)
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
fn ocean(o: C, d: C, t: f32) -> C {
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
    // El reflejo bajo el pilar se ve oscuro.
    if p.x.abs() < 1.05 + 0.18 * ripple && p.z > 2.45 && p.z < 6.7 {
        c *= 0.58;
    }
    c
}
fn background(v: &View, d: C) -> C {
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
    hit.unwrap_or_else(|| {
        if d.y < 0. {
            ocean(v.eye, d, v.seconds)
        } else {
            sky(d)
        }
    })
}
fn pier(p: C) -> C {
    let front = p.z > 3.349;
    let u = if front { p.x } else { p.z - 3.35 };
    let mut c = if front {
        vec3(33., 53., 66.)
    } else {
        vec3(50., 79., 92.)
    };
    let rib = (u * 12.).cos();
    c += Vec3::splat(1.2 * rib + 1.7 * (p.y * 0.9).sin());
    let edge = (p.x.abs() - 0.99).abs();
    if front && edge < 0.025 {
        c = vec3(119., 148., 149.);
    }
    if front && u.abs() > 0.72 && u.abs() < 0.86 {
        c *= 0.64;
    }
    if front && (u.abs() - 0.80).abs() < 0.024 && (p.y * 0.68).fract() < 0.77 {
        c = vec3(132., 231., 213.);
    }
    if !front && (p.z - 2.59).abs() < 0.02 {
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
    let facing = vec3(0.24 + 0.08 * (t * 1.2).sin(), 0.02, 1.).normalize();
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
    let mut out = Vec::with_capacity(W * H * 3);
    for y in 0..H {
        for x in 0..W {
            let ray = v.sample(x, y);
            let d = ray.dir;
            // El color sale del mismo objeto más cercano que usa la medición.
            let c = match ray.nearest() {
                Some((Surface::Pier, t)) => pier(v.eye + d * t),
                Some((Surface::Drone, t)) => {
                    drone((v.eye + d * t - v.drone).normalize(), d, v.seconds)
                }
                None => background(v, d),
            };
            let vx = x as f32 / W as f32 - 0.5;
            let vy = y as f32 / H as f32 - 0.5;
            let col = c * (1. - 0.30 * (vx * vx + vy * vy))
                + Vec3::splat((noise((x + y * W) as f32) - 0.5) * 3.);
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
