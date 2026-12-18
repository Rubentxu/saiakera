//! Informe autónomo. Los fotogramas se calculan aquí, el visor solo reproduce resultados.
use crate::planner::{Brief, Evaluation};
use crate::render;

use base64::{Engine, engine::general_purpose::STANDARD};

use serde_json::json;
use std::{error::Error, fs::File, io::Write};

fn still(brief: &Brief, f: u16, end: u16) -> Result<String, Box<dyn Error>> {
    Ok(STANDARD.encode(render::jpeg(&brief.view(f, end))?))
}

/// Fotograma que explica una toma: su primer fallo real o, si no falla, el inicio de la revelación.
fn diagnostic_frame(brief: &Brief, e: &Evaluation) -> u16 {
    e.first_failure.map_or(brief.show_from, |(f, _)| f)
}

pub fn write(b: &Brief, path: &str) -> Result<(), Box<dyn Error>> {
    // Un destino existente no se toca: el informe se escribe una sola vez.
    if std::path::Path::new(path).exists() {
        return Err("El destino ya existe".into());
    }
    let plan = b.plan();
    let before = b.evaluate(b.camera_end_cm);
    // Solo hay dos tomas que comparar cuando existe una propuesta que supera la segunda comprobación.
    // Una toma que ya cumple o una búsqueda agotada se revisan con la cámara original, sin inventar otra.
    let after: Option<Evaluation> = match &plan.patch {
        Some(patch) => {
            let e = b.check(patch)?;
            if !e.passed {
                return Err("La propuesta no ha superado la segunda comprobación".into());
            }
            Some(e)
        }
        None => None,
    };
    let mut images = Vec::new();
    for e in [Some(&before), after.as_ref()].into_iter().flatten() {
        let mut frames = Vec::new();
        for f in 0..b.frames {
            frames.push(still(b, f, e.end_cm)?);
        }
        images.push(frames);
    }
    // Cada alternativa se diagnostica en su primer fallo real, no en el inicio de la revelación.
    let mut options = Vec::new();
    for c in &plan.candidates {
        let e = b.evaluate(c.end_cm);
        let frame = diagnostic_frame(b, &e);
        options.push(json!({"frame": frame, "image": still(b, frame, c.end_cm)?}));
    }
    let data =
        json!({"b":b,"plan":plan,"before":before,"after":after,"images":images,"options":options});
    let (a, z) = include_str!("lab.html")
        .split_once("/*PAYLOAD*/")
        .expect("Plantilla de informe");
    let mut out = File::create_new(path)?;
    out.write_all(a.as_bytes())?;
    // El identificador del plano solo admite caracteres ASCII alfanuméricos, '_' y '-'.
    serde_json::to_writer(&mut out, &data)?;
    out.write_all(z.as_bytes())?;
    Ok(())
}
