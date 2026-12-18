//! Informe autónomo. Los fotogramas se calculan aquí, el visor solo reproduce resultados.
use crate::planner::Brief;
use crate::render;

use base64::{Engine, engine::general_purpose::STANDARD};

use serde_json::json;
use std::{error::Error, fs::File, io::Write};

fn still(brief: &Brief, f: u16, end: u16) -> Result<String, Box<dyn Error>> {
    Ok(STANDARD.encode(render::jpeg(&brief.view(f, end))?))
}
pub fn write(b: &Brief, path: &str) -> Result<(), Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("El destino ya existe".into());
    }
    let plan = b.plan();
    let patch = plan
        .patch
        .as_ref()
        .ok_or("El visor compara dos tomas. Falta una propuesta válida, consulta plan.")?;
    let before = b.evaluate(b.camera_end_cm);
    let after = b.check(patch)?;
    if !after.passed {
        return Err("La propuesta no ha superado la segunda comprobación".into());
    }
    let mut images = Vec::new();
    for end in [before.end_cm, after.end_cm] {
        let mut frames = Vec::new();
        for f in 0..b.frames {
            frames.push(still(b, f, end)?);
        }
        images.push(frames);
    }
    let mut options = Vec::new();
    for c in &plan.candidates {
        options.push(still(b, b.show_from, c.end_cm)?);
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
