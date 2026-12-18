//! Informe autónomo. Los fotogramas se calculan aquí, el visor solo reproduce resultados.
//!
//! Además del ensayo de un plano ([`write`]), este módulo compara dos
//! revisiones de un montaje (SAI-022): qué planos y qué uniones quedan
//! afectados por un cambio, qué medidas e imágenes se reutilizan tal
//! cual y cuáles hay que recalcular. La comparación reutiliza la API
//! pública del montaje y las claves de observación de SAI-019; no
//! añade reglas nuevas sobre el proveedor externo.
use crate::film::{self, ContinuityRule, Film, Shot};
use crate::planner::measure_cache::{self, MEASURE_EVALUATOR_VERSION};
use crate::planner::{
    Brief, CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict, Evaluation,
    Measurement, Patch, assess_cut, measure_view,
};
use crate::render;
use crate::scene::{Layout, View};

use base64::{Engine, engine::general_purpose::STANDARD};

use serde::Serialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs::File;
use std::io::Write;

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
    // Una sola pasada de medición (SAI-042): el plan ya evaluó cada
    // final distinto, incluida la cámara inicial. El visor reutiliza
    // esas evaluaciones para «before», «after» y cada opción, en vez de
    // volver a medirlas; el plan declara los totales en `cache`.
    let (plan, evaluations) = b.plan_with_evaluations();
    let by_end: HashMap<u16, &Evaluation> = evaluations.iter().map(|e| (e.end_cm, e)).collect();
    let before = by_end
        .get(&b.camera_end_cm)
        .copied()
        .expect("la cámara inicial siempre está en el plan");
    // Solo hay dos tomas que comparar cuando existe una propuesta que supera la segunda comprobación.
    // Una toma que ya cumple o una búsqueda agotada se revisan con la cámara original, sin inventar otra.
    // La propuesta es una de las candidatas ya evaluadas: su evaluación
    // conservada es la segunda comprobación, sin una nueva pasada.
    let after: Option<&Evaluation> = match &plan.patch {
        Some(Patch::SetCameraEnd { end_cm, .. }) => {
            let e = by_end
                .get(end_cm)
                .copied()
                .expect("la propuesta procede de las candidatas evaluadas");
            if !e.passed {
                return Err("La propuesta no ha superado la segunda comprobación".into());
            }
            Some(e)
        }
        None => None,
    };
    let mut images = Vec::new();
    for e in [Some(before), after].into_iter().flatten() {
        let mut frames = Vec::new();
        for f in 0..b.frames {
            frames.push(still(b, f, e.end_cm)?);
        }
        images.push(frames);
    }
    // Cada alternativa se diagnostica en su primer fallo real, no en el inicio de la revelación.
    // Las opciones son las evaluaciones conservadas, en el mismo orden que las candidatas.
    let mut options = Vec::new();
    for e in &evaluations {
        let frame = diagnostic_frame(b, e);
        options.push(json!({"frame": frame, "image": still(b, frame, e.end_cm)?}));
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

/// Vista de un fotograma del montaje, construida como en `film` (la
/// cámara avanza con el fotograma local y el sujeto sigue el reloj del
/// mundo). Se replica aquí con la API pública porque la hoja de
/// comparación necesita las vistas sin tocar `film.rs`.
fn view_of(f: &Film, frame: u32) -> Result<View, Box<dyn Error>> {
    let p = f.locate(frame)?;
    let frames = p.shot.end - p.shot.start;
    let layout = Layout::puerto();
    let montage_seconds = f
        .time_at_frame(u64::from(p.shot.start + p.local_frame))
        .to_f64() as f32;
    let mut view = View::with_layout_clock(
        p.local_frame,
        frames,
        montage_seconds,
        p.shot.camera_end_cm,
        layout,
    );
    let world_seconds = f.time_at_world_frame(u64::from(p.world_frame)).to_f64() as f32;
    let world = View::with_layout_clock(
        p.world_frame,
        frames,
        world_seconds,
        p.shot.camera_end_cm,
        layout,
    );
    view.drone = world.drone;
    view.seconds = world.seconds;
    Ok(view)
}

/// Claves de observación (SAI-019) de cada fotograma de un plano, por
/// fotograma de montaje. Dos fotogramas con la misma clave observan lo
/// mismo: su medida y su imagen se reutilizan sin recalcular.
fn frame_keys(f: &Film, shot: &Shot) -> Result<HashMap<u32, [u8; 32]>, Box<dyn Error>> {
    let layout = Layout::puerto();
    let mut keys = HashMap::with_capacity((shot.end - shot.start) as usize);
    for frame in shot.start..shot.end {
        let view = view_of(f, frame)?;
        keys.insert(
            frame,
            measure_cache::key_for_view(&view, layout, MEASURE_EVALUATOR_VERSION),
        );
    }
    Ok(keys)
}

/// Huella de un plano en una revisión: su declaración (intervalo,
/// origen en el mundo y cámara), la tasa del montaje y la sucesión de
/// claves de observación de sus fotogramas. Las reglas de visibilidad
/// no entran: cambiar solo un umbral crea un juicio nuevo sobre las
/// mismas medidas, no invalida ninguna imagen.
fn shot_fingerprint(f: &Film, shot: &Shot, keys: &HashMap<u32, [u8; 32]>) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:shot-compare:v1");
    h.update(&MEASURE_EVALUATOR_VERSION.to_le_bytes());
    let rate = f.rate();
    h.update(&f.fps.to_le_bytes());
    h.update(&rate.numerator.to_le_bytes());
    h.update(&rate.denominator.to_le_bytes());
    h.update(shot.id.as_bytes());
    h.update(&shot.start.to_le_bytes());
    h.update(&shot.end.to_le_bytes());
    h.update(&shot.world_origin.to_le_bytes());
    h.update(&shot.camera_end_cm.to_le_bytes());
    for frame in shot.start..shot.end {
        h.update(keys.get(&frame).expect("clave del fotograma del plano"));
    }
    h.finalize().to_hex().to_string()
}

/// Consultas y medidas ya hechas en una misma comparación (SAI-042):
/// un fotograma de una revisión se mide una sola vez aunque lo pidan la
/// continuidad de un corte, una muestra de la hoja y la búsqueda del
/// vecino válido. La clave distingue la revisión dueña del fotograma.
#[derive(Default)]
struct CompareMemo {
    queries: HashMap<(bool, u32), film::FrameQuery>,
    measures: HashMap<(bool, u32), Measurement>,
}

impl CompareMemo {
    fn query(
        &mut self,
        before: bool,
        f: &Film,
        frame: u32,
    ) -> Result<film::FrameQuery, Box<dyn Error>> {
        if let Some(q) = self.queries.get(&(before, frame)) {
            return Ok(q.clone());
        }
        let q = f.query(frame)?;
        self.queries.insert((before, frame), q.clone());
        Ok(q)
    }

    fn measure(
        &mut self,
        before: bool,
        f: &Film,
        frame: u32,
    ) -> Result<(View, Measurement), Box<dyn Error>> {
        let p = f.locate(frame)?;
        let view = view_of(f, frame)?;
        let m = match self.measures.get(&(before, frame)) {
            Some(m) => *m,
            None => {
                let m = measure_view(&view, p.world_frame as u16);
                self.measures.insert((before, frame), m);
                m
            }
        };
        Ok((view, m))
    }
}

/// Continuidad del corte tras el plano `from_idx`, con la misma regla
/// efectiva que el informe del montaje (la declarada o, en su defecto,
/// conservar la dirección con el umbral por defecto).
fn continuity_lab(
    f: &Film,
    from_idx: usize,
    before: bool,
    memo: &mut CompareMemo,
) -> Result<CutContinuity, Box<dyn Error>> {
    let rule = f.continuity.unwrap_or(ContinuityRule {
        preserve_direction: true,
        min_displacement_px: CUT_DISPLACEMENT_THRESHOLD_PX,
    });
    let from = &f.shots[from_idx];
    let to = &f.shots[from_idx + 1];
    let mut sample = |frame: u32| -> Result<CutSample, Box<dyn Error>> {
        let p = f.locate(frame)?;
        let (view, m) = memo.measure(before, f, frame)?;
        Ok(CutSample::from_view(
            frame,
            &p.shot.id,
            p.local_frame as u16,
            p.world_frame,
            p.shot.camera_end_cm,
            &view,
            &m,
        ))
    };
    let before_prev = (from.end - from.start >= 2)
        .then(|| sample(from.end - 2))
        .transpose()?;
    let before_last = sample(from.end - 1)?;
    let after_first = sample(to.start)?;
    let after_next = (to.end - to.start >= 2)
        .then(|| sample(to.start + 1))
        .transpose()?;
    Ok(assess_cut(
        before_prev,
        Some(before_last),
        Some(after_first),
        after_next,
        rule.min_displacement_px,
        rule.preserve_direction,
    ))
}

/// Comparación de un plano entre las dos revisiones.
#[derive(Clone, Debug, Serialize)]
pub struct ShotCompare {
    pub id: String,
    pub frames: u32,
    /// Final de cámara en la revisión anterior, si el plano existía.
    pub camera_before: Option<u16>,
    /// Final de cámara en la revisión posterior, si el plano existe.
    pub camera_after: Option<u16>,
    pub fingerprint_before: Option<String>,
    pub fingerprint_after: Option<String>,
    /// `unchanged`, `changed`, `added` o `removed`.
    pub status: &'static str,
    /// Huella idéntica: medidas e imágenes se reutilizan tal cual.
    pub reusable: bool,
    /// Fotogramas del plano posterior cuya clave ya existía antes.
    pub reused_frames: u32,
    /// Fotogramas del plano posterior que hay que medir de nuevo.
    pub computed_frames: u32,
}

/// Referencia a una unión (corte) entre dos planos.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CutRef {
    pub from: String,
    pub to: String,
}

/// Comparación de una unión entre las dos revisiones.
#[derive(Clone, Debug, Serialize)]
pub struct CutCompare {
    pub from: String,
    pub to: String,
    /// Afectada si cambió un plano vecino, si el veredicto cambió o si
    /// la unión solo existe en una de las dos revisiones.
    pub affected: bool,
    pub verdict_before: Option<CutVerdict>,
    pub reason_before: Option<&'static str>,
    pub certified_before: Option<bool>,
    pub verdict_after: Option<CutVerdict>,
    pub reason_after: Option<&'static str>,
    pub certified_after: Option<bool>,
}

/// Resumen del veredicto geométrico de una revisión.
#[derive(Clone, Debug, Serialize)]
pub struct VerdictSummary {
    pub passed: bool,
    pub failed_frames: u32,
    pub first_failure: Option<film::FailurePoint>,
}

/// Muestra de la hoja de comparación: una imagen con su revisión, su
/// plano, su instante y la diferencia de medida frente a la otra
/// revisión en el mismo instante de montaje.
#[derive(Clone, Debug, Serialize)]
pub struct SampleCompare {
    /// `before` o `after`.
    pub revision: &'static str,
    /// Revisión de autoría de la película dueña de la muestra.
    pub revision_hash: String,
    pub shot: String,
    pub montage_frame: u32,
    pub local_frame: u32,
    pub world_frame: u32,
    /// Instante de montaje en segundos, desde la fracción exacta.
    pub montage_seconds: f64,
    /// `first_failure`, `valid_neighbor` o `cut`.
    pub kind: &'static str,
    /// Motivo de fallo en su propia revisión, si incumple.
    pub reason: Option<&'static str>,
    pub measurement: film::ShotMeasurement,
    /// Porcentaje de silueta visible de la muestra.
    pub visible_pct: f64,
    /// Diferencia después − antes en el mismo instante, en puntos de
    /// porcentaje de silueta visible.
    pub delta_visible_pct: f64,
    /// Diferencia después − antes en píxeles visibles.
    pub delta_visible_px: i64,
    /// Fotograma en JPEG, en base64.
    pub image: String,
}

/// Informe de comparar dos revisiones de un montaje.
#[derive(Clone, Debug, Serialize)]
pub struct CompareReport {
    pub schema: &'static str,
    pub film: String,
    pub before_revision: String,
    pub after_revision: String,
    pub shots: Vec<ShotCompare>,
    pub affected_shots: Vec<String>,
    pub cuts: Vec<CutCompare>,
    pub affected_cuts: Vec<CutRef>,
    pub verdict_before: Option<VerdictSummary>,
    pub verdict_after: Option<VerdictSummary>,
    pub samples: Vec<SampleCompare>,
    /// Fotogramas reutilizables sin recalcular, sobre el total de la
    /// revisión posterior.
    pub reused_frames: u32,
    pub computed_frames: u32,
}

fn visible_pct(m: &film::ShotMeasurement) -> f64 {
    if m.isolated_px == 0 {
        0.0
    } else {
        100.0 * f64::from(m.visible_px) / f64::from(m.isolated_px)
    }
}

/// Vecino válido más cercano a `from` en la dirección `step` (−1 o +1):
/// el primer fotograma, saliendo desde `from`, que no incumple las
/// reglas de su propia revisión.
fn nearest_valid(
    f: &Film,
    from: u32,
    step: i64,
    before: bool,
    memo: &mut CompareMemo,
) -> Option<u32> {
    let total = i64::from(f.frames());
    let mut cur = i64::from(from) + step;
    while (0..total).contains(&cur) {
        let Ok(q) = memo.query(before, f, cur as u32) else {
            return None;
        };
        if q.failure.is_none() {
            return Some(cur as u32);
        }
        cur += step;
    }
    None
}

/// Muestra de un fotograma en la revisión dueña, con la diferencia de
/// medida frente a la otra revisión en el mismo instante de montaje.
fn make_sample(
    owner: &Film,
    other: &Film,
    hash: &str,
    frame: u32,
    kind: &'static str,
    owner_before: bool,
    memo: &mut CompareMemo,
) -> Result<SampleCompare, Box<dyn Error>> {
    let label = if owner_before { "before" } else { "after" };
    let q = memo.query(owner_before, owner, frame)?;
    let qo = memo.query(!owner_before, other, frame)?;
    let (after_pct, before_pct, after_px, before_px) = if label == "before" {
        (
            visible_pct(&qo.measurement),
            visible_pct(&q.measurement),
            i64::from(qo.measurement.visible_px),
            i64::from(q.measurement.visible_px),
        )
    } else {
        (
            visible_pct(&q.measurement),
            visible_pct(&qo.measurement),
            i64::from(q.measurement.visible_px),
            i64::from(qo.measurement.visible_px),
        )
    };
    Ok(SampleCompare {
        revision: label,
        revision_hash: hash.to_string(),
        shot: q.shot.to_string(),
        montage_frame: frame,
        local_frame: q.local_frame,
        world_frame: q.world_frame,
        montage_seconds: owner.time_at_frame(u64::from(frame)).to_f64(),
        kind,
        reason: q.failure,
        visible_pct: visible_pct(&q.measurement),
        delta_visible_pct: after_pct - before_pct,
        delta_visible_px: after_px - before_px,
        image: STANDARD.encode(render::jpeg(&view_of(owner, frame)?)?),
        measurement: q.measurement,
    })
}

/// Pares de planos vecinos de un montaje, en orden de salida.
fn cut_pairs(f: &Film) -> Vec<(usize, String, String)> {
    f.shots
        .windows(2)
        .enumerate()
        .map(|(i, pair)| (i, pair[0].id.to_string(), pair[1].id.to_string()))
        .collect()
}

/// Compara dos revisiones del mismo montaje: qué planos cambian de
/// huella, qué uniones quedan afectadas y qué fotogramas se reutilizan
/// sin recalcular. Las muestras de la hoja son el primer fallo de cada
/// revisión con sus vecinos válidos y los dos lados de cada unión
/// afectada.
pub fn compare_films(before: &Film, after: &Film) -> Result<CompareReport, Box<dyn Error>> {
    before.validate()?;
    after.validate()?;
    let before_hash = before.revision();
    let after_hash = after.revision();
    let verdict_before = before.report()?.verdict.map(|v| VerdictSummary {
        passed: v.passed,
        failed_frames: v.failed_frames,
        first_failure: v.first_failure,
    });
    let verdict_after = after.report()?.verdict.map(|v| VerdictSummary {
        passed: v.passed,
        failed_frames: v.failed_frames,
        first_failure: v.first_failure,
    });

    let before_by_id: HashMap<&str, &Shot> =
        before.shots.iter().map(|s| (s.id.as_str(), s)).collect();
    let after_by_id: HashMap<&str, &Shot> =
        after.shots.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut ordered_ids: Vec<String> = before.shots.iter().map(|s| s.id.to_string()).collect();
    for s in &after.shots {
        if !before_by_id.contains_key(s.id.as_str()) {
            ordered_ids.push(s.id.to_string());
        }
    }

    let mut shots = Vec::new();
    let mut affected_shots = Vec::new();
    let mut affected_ids: HashSet<String> = HashSet::new();
    let mut reused_frames = 0u32;
    let mut computed_frames = 0u32;
    for id in &ordered_ids {
        let b = before_by_id.get(id.as_str()).copied();
        let a = after_by_id.get(id.as_str()).copied();
        let frames = a.map_or_else(|| b.map_or(0, |s| s.end - s.start), |s| s.end - s.start);
        let (fp_before, fp_after, reused) = match (b, a) {
            (Some(bs), Some(as_)) => {
                let kb = frame_keys(before, bs)?;
                let ka = frame_keys(after, as_)?;
                let reused = ka
                    .iter()
                    .filter(|(frame, key)| kb.get(frame) == Some(*key))
                    .count() as u32;
                (
                    Some(shot_fingerprint(before, bs, &kb)),
                    Some(shot_fingerprint(after, as_, &ka)),
                    reused,
                )
            }
            (Some(bs), None) => {
                let kb = frame_keys(before, bs)?;
                (Some(shot_fingerprint(before, bs, &kb)), None, 0)
            }
            (None, Some(as_)) => {
                let ka = frame_keys(after, as_)?;
                (None, Some(shot_fingerprint(after, as_, &ka)), 0)
            }
            (None, None) => (None, None, 0),
        };
        let reusable = fp_before.is_some() && fp_before == fp_after;
        let status = match (b, a) {
            (Some(_), Some(_)) if reusable => "unchanged",
            (Some(_), Some(_)) => "changed",
            (None, Some(_)) => "added",
            (Some(_), None) => "removed",
            (None, None) => "unchanged",
        };
        // Un plano retirado no se calcula en la revisión posterior.
        let computed = if a.is_none() {
            0
        } else {
            frames.saturating_sub(reused)
        };
        if status != "unchanged" {
            affected_shots.push(id.clone());
            affected_ids.insert(id.clone());
        }
        reused_frames += reused;
        computed_frames += computed;
        shots.push(ShotCompare {
            id: id.clone(),
            frames,
            camera_before: b.map(|s| s.camera_end_cm),
            camera_after: a.map(|s| s.camera_end_cm),
            fingerprint_before: fp_before,
            fingerprint_after: fp_after,
            status,
            reusable,
            reused_frames: reused,
            computed_frames: computed,
        });
    }

    let before_pairs = cut_pairs(before);
    let after_pairs = cut_pairs(after);
    let mut pair_keys: Vec<(String, String)> = before_pairs
        .iter()
        .map(|(_, from, to)| (from.clone(), to.clone()))
        .collect();
    for (_, from, to) in &after_pairs {
        if !pair_keys.iter().any(|(f, t)| f == from && t == to) {
            pair_keys.push((from.clone(), to.clone()));
        }
    }
    let mut memo = CompareMemo::default();
    let mut cuts = Vec::new();
    let mut affected_cuts = Vec::new();
    for (from, to) in &pair_keys {
        let idx_before = before_pairs
            .iter()
            .find(|(_, f, t)| f == from && t == to)
            .map(|(i, _, _)| *i);
        let idx_after = after_pairs
            .iter()
            .find(|(_, f, t)| f == from && t == to)
            .map(|(i, _, _)| *i);
        let cc_before = idx_before
            .map(|i| continuity_lab(before, i, true, &mut memo))
            .transpose()?;
        let cc_after = idx_after
            .map(|i| continuity_lab(after, i, false, &mut memo))
            .transpose()?;
        let verdict_changed = match (&cc_before, &cc_after) {
            (Some(b), Some(a)) => {
                b.verdict != a.verdict || b.reason != a.reason || b.certified != a.certified
            }
            _ => true,
        };
        let affected = affected_ids.contains(from) || affected_ids.contains(to) || verdict_changed;
        if affected {
            affected_cuts.push(CutRef {
                from: from.clone(),
                to: to.clone(),
            });
        }
        cuts.push(CutCompare {
            from: from.clone(),
            to: to.clone(),
            affected,
            verdict_before: cc_before.as_ref().map(|c| c.verdict),
            reason_before: cc_before.as_ref().and_then(|c| c.reason),
            certified_before: cc_before.as_ref().map(|c| c.certified),
            verdict_after: cc_after.as_ref().map(|c| c.verdict),
            reason_after: cc_after.as_ref().and_then(|c| c.reason),
            certified_after: cc_after.as_ref().map(|c| c.certified),
        });
    }

    let mut samples = Vec::new();
    let mut seen: HashSet<(&'static str, u32)> = HashSet::new();
    let mut push = |memo: &mut CompareMemo,
                    label: &'static str,
                    owner: &Film,
                    other: &Film,
                    hash: &str,
                    frame: u32,
                    kind: &'static str,
                    owner_before: bool|
     -> Result<(), Box<dyn Error>> {
        if seen.insert((label, frame)) {
            samples.push(make_sample(
                owner,
                other,
                hash,
                frame,
                kind,
                owner_before,
                memo,
            )?);
        }
        Ok(())
    };
    for (label, owner_before, owner, other, hash, verdict) in [
        ("before", true, before, after, &before_hash, &verdict_before),
        ("after", false, after, before, &after_hash, &verdict_after),
    ] {
        if let Some(failure) = verdict.as_ref().and_then(|v| v.first_failure.as_ref()) {
            let center = failure.montage_frame;
            push(
                &mut memo,
                label,
                owner,
                other,
                hash,
                center,
                "first_failure",
                owner_before,
            )?;
            if let Some(prev) = nearest_valid(owner, center, -1, owner_before, &mut memo) {
                push(
                    &mut memo,
                    label,
                    owner,
                    other,
                    hash,
                    prev,
                    "valid_neighbor",
                    owner_before,
                )?;
            }
            if let Some(next) = nearest_valid(owner, center, 1, owner_before, &mut memo) {
                push(
                    &mut memo,
                    label,
                    owner,
                    other,
                    hash,
                    next,
                    "valid_neighbor",
                    owner_before,
                )?;
            }
        }
    }
    for cut in &affected_cuts {
        let Some(from_shot) = after_by_id.get(cut.from.as_str()).copied() else {
            continue;
        };
        let Some(to_shot) = after_by_id.get(cut.to.as_str()).copied() else {
            continue;
        };
        for frame in [from_shot.end - 1, to_shot.start] {
            push(
                &mut memo,
                "after",
                after,
                before,
                &after_hash,
                frame,
                "cut",
                false,
            )?;
            if before_by_id.contains_key(cut.from.as_str())
                && before_by_id.contains_key(cut.to.as_str())
            {
                push(
                    &mut memo,
                    "before",
                    before,
                    after,
                    &before_hash,
                    frame,
                    "cut",
                    true,
                )?;
            }
        }
    }

    Ok(CompareReport {
        schema: "saiakera.compare.v1",
        film: before.film.to_string(),
        before_revision: before_hash,
        after_revision: after_hash,
        shots,
        affected_shots,
        cuts,
        affected_cuts,
        verdict_before,
        verdict_after,
        samples,
        reused_frames,
        computed_frames,
    })
}

/// Escribe la hoja de comparación en un destino nuevo, con la misma
/// protección que el ensayo de un plano: un destino existente no se toca.
fn write_report_html(report: &CompareReport, path: &str) -> Result<(), Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("El destino ya existe".into());
    }
    let data = json!({"compare": report});
    let (a, z) = include_str!("lab.html")
        .split_once("/*PAYLOAD*/")
        .expect("Plantilla de informe");
    let mut out = File::create_new(path)?;
    out.write_all(a.as_bytes())?;
    serde_json::to_writer(&mut out, &data)?;
    out.write_all(z.as_bytes())?;
    Ok(())
}

/// Compara dos revisiones de un montaje y escribe su hoja en un destino
/// nuevo. Devuelve el informe calculado.
pub fn write_compare(
    before: &Film,
    after: &Film,
    path: &str,
) -> Result<CompareReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("El destino ya existe".into());
    }
    let report = compare_films(before, after)?;
    write_report_html(&report, path)?;
    Ok(report)
}

/// Argumentos de la comparación: dos películas y el informe de salida.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareOptions {
    pub before: String,
    pub after: String,
    pub out: String,
}

/// Lee los argumentos: `[--compare] ANTES.json DESPUES.json INFORME.html`.
pub fn parse_compare(args: &[String]) -> Result<CompareOptions, Box<dyn Error>> {
    let mut positional: Vec<String> = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i == 0 && arg == "--compare" {
            continue;
        }
        if arg.starts_with("--") {
            return Err(format!("Opción no reconocida: {arg}").into());
        }
        positional.push(arg.clone());
    }
    if positional.len() != 3 {
        return Err("Uso: lab --compare ANTES.json DESPUES.json INFORME.html".into());
    }
    Ok(CompareOptions {
        before: positional[0].clone(),
        after: positional[1].clone(),
        out: positional[2].clone(),
    })
}

/// Carga las dos películas del disco, las compara y escribe la hoja.
pub fn run_compare(opts: &CompareOptions) -> Result<CompareReport, Box<dyn Error>> {
    let before = film::load(&opts.before)?;
    let after = film::load(&opts.after)?;
    write_compare(&before, &after, &opts.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::{Clock, ContinuityRule, FilmRules};
    use crate::planner::MeasureCache;

    /// Montaje A/B/C construido en código: el mismo mundo de
    /// `film-repara` extendido con un tercer plano C. Solo cambia la
    /// cámara de B entre revisiones.
    fn abc_film(b_end_cm: u16) -> Film {
        Film {
            version: 1,
            film: "abc-022".into(),
            fps: 24,
            frame_rate: None,
            shots: vec![
                Shot {
                    id: "A".into(),
                    start: 0,
                    end: 60,
                    world_origin: 0,
                    camera_end_cm: 200,
                },
                Shot {
                    id: "B".into(),
                    start: 60,
                    end: 120,
                    world_origin: 30,
                    camera_end_cm: b_end_cm,
                },
                Shot {
                    id: "C".into(),
                    start: 120,
                    end: 180,
                    world_origin: 60,
                    camera_end_cm: 200,
                },
            ],
            subject: "probe".into(),
            rules: Some(FilmRules {
                clock: Clock::World,
                keep_hidden_until: 24,
                max_visible_before_pct: 5,
                show_from: 72,
                min_visible_pct: 90,
                min_screen_pct: 3,
                note: None,
            }),
            events: Vec::new(),
            continuity: Some(ContinuityRule {
                preserve_direction: true,
                min_displacement_px: 0.25,
            }),
        }
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sai022-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn ac1_cambiar_camara_b_solo_afecta_b_y_sus_uniones() {
        let before = abc_film(400);
        let after = abc_film(500);
        // La vista reconstruida en este módulo es la del montaje.
        for frame in [0u32, 59, 60, 102, 179] {
            let q = before.query(frame).unwrap();
            let v = view_of(&before, frame).unwrap();
            assert_eq!(
                (v.eye.x.to_bits(), v.eye.y.to_bits(), v.eye.z.to_bits()),
                (q.eye.x.to_bits(), q.eye.y.to_bits(), q.eye.z.to_bits()),
                "ojo en F{frame}"
            );
            assert_eq!(
                (
                    v.drone.x.to_bits(),
                    v.drone.y.to_bits(),
                    v.drone.z.to_bits()
                ),
                (
                    q.probe.x.to_bits(),
                    q.probe.y.to_bits(),
                    q.probe.z.to_bits()
                ),
                "sonda en F{frame}"
            );
        }
        let report = compare_films(&before, &after).unwrap();
        for s in &report.shots {
            println!(
                "AC1 plano {} {} cam {:?}->{:?} huella {:?} -> {:?} reused {} computed {}",
                s.id,
                s.status,
                s.camera_before,
                s.camera_after,
                s.fingerprint_before.as_ref().map(|f| &f[..12]),
                s.fingerprint_after.as_ref().map(|f| &f[..12]),
                s.reused_frames,
                s.computed_frames
            );
        }
        println!(
            "AC1 afectados={:?} uniones={:?} reused={} computed={}",
            report.affected_shots,
            report
                .affected_cuts
                .iter()
                .map(|c| format!("{}-{}", c.from, c.to))
                .collect::<Vec<_>>(),
            report.reused_frames,
            report.computed_frames
        );
        assert_eq!(report.affected_shots, ["B"]);
        assert_eq!(
            report.affected_cuts,
            [
                CutRef {
                    from: "A".into(),
                    to: "B".into()
                },
                CutRef {
                    from: "B".into(),
                    to: "C".into()
                },
            ]
        );
        let by_id = |id: &str| report.shots.iter().find(|s| s.id == id).unwrap();
        for id in ["A", "C"] {
            let s = by_id(id);
            assert_eq!(s.status, "unchanged", "{id}");
            assert!(s.reusable, "{id}");
            assert_eq!(s.fingerprint_before, s.fingerprint_after, "{id}");
            assert_eq!(s.reused_frames, s.frames, "{id}");
            assert_eq!(s.computed_frames, 0, "{id}");
        }
        let b = by_id("B");
        assert_eq!(b.status, "changed");
        assert!(!b.reusable);
        assert_ne!(b.fingerprint_before, b.fingerprint_after);
        // A y C conservan sus imágenes byte a byte; B solo conserva el
        // fotograma local 0, cuya vista no depende del final de cámara.
        for frame in [10u32, 59, 60, 130, 179] {
            assert_eq!(
                render::jpeg(&view_of(&before, frame).unwrap()).unwrap(),
                render::jpeg(&view_of(&after, frame).unwrap()).unwrap(),
                "imagen en F{frame}"
            );
        }
        assert_ne!(
            render::jpeg(&view_of(&before, 90).unwrap()).unwrap(),
            render::jpeg(&view_of(&after, 90).unwrap()).unwrap()
        );
        // 60 de A + 60 de C + el fotograma 60 (local 0 de B) se
        // reutilizan; el resto de B se recalcula.
        assert_eq!(report.reused_frames, 121);
        assert_eq!(report.computed_frames, 59);
    }

    #[test]
    fn ac2_hoja_contiene_primer_fallo_vecinos_uniones_y_datos_por_muestra() {
        let dir = temp_dir("ac2");
        std::fs::create_dir_all(&dir).unwrap();
        let before = abc_film(400);
        let after = abc_film(500);
        let bp = dir.join("antes.json");
        let ap = dir.join("despues.json");
        let out = dir.join("hoja.html");
        std::fs::write(&bp, serde_json::to_string(&before).unwrap()).unwrap();
        std::fs::write(&ap, serde_json::to_string(&after).unwrap()).unwrap();
        let opts = parse_compare(&[
            "--compare".into(),
            bp.to_string_lossy().into_owned(),
            ap.to_string_lossy().into_owned(),
            out.to_string_lossy().into_owned(),
        ])
        .unwrap();
        let report = run_compare(&opts).unwrap();
        let html = std::fs::read_to_string(&out).unwrap();
        println!(
            "AC2 hoja={} bytes muestras={} primer_fallo_antes={:?} primer_fallo_despues={:?}",
            html.len(),
            report.samples.len(),
            report
                .verdict_before
                .as_ref()
                .and_then(|v| v.first_failure.as_ref())
                .map(|f| (f.montage_frame, f.shot.clone())),
            report
                .verdict_after
                .as_ref()
                .and_then(|v| v.first_failure.as_ref())
                .map(|f| (f.montage_frame, f.shot.clone()))
        );
        let get = |rev: &str, frame: u32| {
            report
                .samples
                .iter()
                .find(|s| s.revision == rev && s.montage_frame == frame)
        };
        // Antes: primer fallo en F102 (B, local 42, mundo 72, tapado).
        let ff = get("before", 102).expect("muestra del primer fallo");
        assert_eq!(ff.kind, "first_failure");
        assert_eq!(ff.shot, "B");
        assert_eq!(ff.local_frame, 42);
        assert_eq!(ff.world_frame, 72);
        assert_eq!(ff.reason, Some("occluded"));
        assert_eq!(ff.revision_hash, report.before_revision);
        assert!(!ff.image.is_empty());
        // Vecinos válidos: F101 antes y F104 después del fallo (F103
        // también incumple en la revisión anterior).
        for frame in [101u32, 104] {
            let n = get("before", frame).expect("vecino válido");
            assert_eq!(n.kind, "valid_neighbor", "F{frame}");
            assert_eq!(n.reason, None, "F{frame}");
            assert_eq!(n.shot, "B", "F{frame}");
        }
        // La diferencia de medida de la muestra es después − antes en
        // el mismo instante, contrastada con las consultas directas.
        let qb = before.query(102).unwrap();
        let qa = after.query(102).unwrap();
        assert_eq!(
            ff.delta_visible_px,
            i64::from(qa.measurement.visible_px) - i64::from(qb.measurement.visible_px)
        );
        assert!(
            (ff.delta_visible_pct - (visible_pct(&qa.measurement) - visible_pct(&qb.measurement)))
                .abs()
                < 1e-9
        );
        // Después: el primer fallo pasa a C en F132.
        let ffa = get("after", 132).expect("primer fallo posterior");
        assert_eq!(ffa.kind, "first_failure");
        assert_eq!(ffa.shot, "C");
        assert_eq!(ffa.revision_hash, report.after_revision);
        // Uniones: A-B y B-C afectadas, con su estado en ambas revisiones.
        assert_eq!(report.cuts.len(), 2);
        for cut in &report.cuts {
            assert!(cut.affected, "{}-{}", cut.from, cut.to);
            assert_eq!(cut.verdict_before, Some(CutVerdict::Indeterminate));
            assert_eq!(cut.verdict_after, Some(CutVerdict::Indeterminate));
            assert_eq!(cut.reason_before, Some("subject_covered"));
            assert_eq!(cut.certified_before, Some(false));
            assert_eq!(cut.certified_after, Some(false));
        }
        // Cada muestra lleva revisión, plano, instante y diferencia en
        // los datos embebidos de la hoja.
        for s in &report.samples {
            assert!(!s.revision_hash.is_empty(), "F{}", s.montage_frame);
            assert!(!s.shot.is_empty(), "F{}", s.montage_frame);
            assert!(!s.image.is_empty(), "F{}", s.montage_frame);
        }
        assert!(html.contains("abc-022"));
        assert!(html.contains(&report.before_revision));
        assert!(html.contains(&report.after_revision));
        assert!(html.contains("\"montage_frame\":102"));
        assert!(html.contains("\"kind\":\"valid_neighbor\""));
        assert!(html.contains("\"kind\":\"first_failure\""));
        assert!(html.contains("\"kind\":\"cut\""));
        assert!(html.contains("\"from\":\"B\",\"to\":\"C\""));
        assert!(html.contains("\"delta_visible_pct\":"));
        assert!(html.contains("dataset.revisionHash"));
        assert!(html.contains("dataset.deltaVisiblePct"));
        // El destino ocupado no se toca.
        let err = run_compare(&opts).unwrap_err().to_string();
        assert!(err.contains("ya existe"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn puerto_brief() -> Brief {
        Brief {
            version: 1,
            shot: "puerto-022".into(),
            fps: 24,
            frames: 120,
            camera_end_cm: 200,
            candidate_ends_cm: vec![500, 600],
            keep_hidden_until: 24,
            max_visible_before_pct: 5,
            show_from: 72,
            min_visible_pct: 90,
            min_screen_pct: 3,
            preference: None,
        }
    }

    fn measure_hash(e: &Evaluation) -> String {
        let mut h = blake3::Hasher::new();
        for m in &e.samples {
            h.update(&m.frame.to_le_bytes());
            h.update(&m.isolated_px.to_le_bytes());
            h.update(&m.visible_px.to_le_bytes());
            h.update(&[u8::from(m.clipped)]);
        }
        h.finalize().to_hex().to_string()
    }

    #[test]
    fn ac3_umbral_trayectoria_y_desde_cero_en_el_plano() {
        let dir = temp_dir("ac3-cache");
        let cache = MeasureCache::open(&dir);
        let brief = puerto_brief();
        brief.validate().unwrap();
        let cold = brief.evaluate_cached(200, &cache);
        assert_eq!(
            (cold.cache.reused_frames, cold.cache.computed_frames),
            (0, 120)
        );
        let warm = brief.evaluate_cached(200, &cache);
        assert_eq!(
            (warm.cache.reused_frames, warm.cache.computed_frames),
            (120, 0)
        );
        // Desde cero (sin caché) devuelve el mismo veredicto.
        let fresh = brief.evaluate(200);
        assert_eq!(fresh.passed, warm.passed);
        assert_eq!(fresh.first_failure, warm.first_failure);
        assert_eq!(fresh.failed_frames, warm.failed_frames);
        assert_eq!(fresh.reveal_min_pct, warm.reveal_min_pct);
        assert_eq!(fresh.hidden_max_pct, warm.hidden_max_pct);
        assert_eq!(measure_hash(&fresh), measure_hash(&warm));
        // Cambiar solo el umbral conserva las medidas y las imágenes:
        // la huella de la regla cambia, la de observación no.
        let mut brief2 = brief.clone();
        brief2.min_visible_pct = 95;
        assert_ne!(brief.rule_fingerprint(), brief2.rule_fingerprint());
        let umbral = brief2.evaluate_cached(200, &cache);
        println!(
            "AC3 umbral reused={} computed={} rechazados={} huella_medidas={}",
            umbral.cache.reused_frames,
            umbral.cache.computed_frames,
            umbral.cache.rejected_entries,
            &measure_hash(&umbral)[..12]
        );
        assert_eq!(
            (umbral.cache.reused_frames, umbral.cache.computed_frames),
            (120, 0)
        );
        assert_eq!(measure_hash(&cold), measure_hash(&umbral));
        assert_eq!(
            render::jpeg(&brief.view(119, 200)).unwrap(),
            render::jpeg(&brief2.view(119, 200)).unwrap()
        );
        // Cambiar la trayectoria de cámara invalida las vistas: todo
        // se recalcula salvo el fotograma 0, cuya vista (u=0) no
        // depende del final de cámara y sí se reutiliza.
        let mut brief3 = brief.clone();
        brief3.camera_end_cm = 500;
        let tray = brief3.evaluate_cached(500, &cache);
        println!(
            "AC3 trayectoria reused={} computed={} huella_medidas={}",
            tray.cache.reused_frames,
            tray.cache.computed_frames,
            &measure_hash(&tray)[..12]
        );
        assert_eq!(
            (tray.cache.reused_frames, tray.cache.computed_frames),
            (1, 119)
        );
        assert_ne!(measure_hash(&cold), measure_hash(&tray));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac3_montaje_trayectoria_compartida_y_solo_umbral() {
        let before = abc_film(400);
        // Trayectoria compartida: el mundo se desplaza un fotograma en
        // los tres planos; ninguna huella de plano sobrevive.
        let mut shifted = before.clone();
        for s in &mut shifted.shots {
            s.world_origin += 1;
        }
        let rep = compare_films(&before, &shifted).unwrap();
        println!(
            "AC3 montaje trayectoria afectados={:?} reused={} computed={}",
            rep.affected_shots, rep.reused_frames, rep.computed_frames
        );
        assert_eq!(rep.affected_shots, ["A", "B", "C"]);
        assert_eq!(rep.reused_frames, 0);
        assert_eq!(rep.computed_frames, 180);
        // Solo el umbral: todas las huellas e imágenes se conservan.
        let mut umbral_film = before.clone();
        umbral_film.rules.as_mut().unwrap().min_visible_pct = 95;
        let rep2 = compare_films(&before, &umbral_film).unwrap();
        println!(
            "AC3 montaje umbral afectados={:?} reused={} computed={}",
            rep2.affected_shots, rep2.reused_frames, rep2.computed_frames
        );
        assert!(rep2.affected_shots.is_empty());
        assert!(rep2.shots.iter().all(|s| s.reusable));
        assert_eq!(rep2.reused_frames, 180);
        assert_eq!(rep2.computed_frames, 0);
    }

    /// Mismo veredicto y mismas muestras que el barrido completo en frío.
    fn assert_mismo_veredicto(a: &Evaluation, b: &Evaluation) {
        assert_eq!(a.end_cm, b.end_cm);
        assert_eq!(a.passed, b.passed, "passed en {}", a.end_cm);
        assert_eq!(
            a.first_failure, b.first_failure,
            "primer fallo en {}",
            a.end_cm
        );
        assert_eq!(a.failed_frames, b.failed_frames, "fallos en {}", a.end_cm);
        assert_eq!(a.hidden_max_pct, b.hidden_max_pct, "oculto en {}", a.end_cm);
        assert_eq!(
            a.reveal_min_pct, b.reveal_min_pct,
            "revelación en {}",
            a.end_cm
        );
        assert_eq!(
            a.reveal_min_screen_pct, b.reveal_min_screen_pct,
            "ocupación en {}",
            a.end_cm
        );
        assert_eq!(a.margin_frames, b.margin_frames, "margen en {}", a.end_cm);
        assert_eq!(a.viable_from, b.viable_from, "viable en {}", a.end_cm);
        assert_eq!(a.occluder, b.occluder, "obstáculo en {}", a.end_cm);
        assert_eq!(
            a.occluder_px, b.occluder_px,
            "píxeles tapados en {}",
            a.end_cm
        );
        assert_eq!(a.samples.len(), b.samples.len());
        assert_eq!(measure_hash(a), measure_hash(b), "muestras en {}", a.end_cm);
    }

    #[test]
    fn sai042_plan_con_evaluaciones_conserva_veredictos_del_barrido() {
        let brief = puerto_brief();
        brief.validate().unwrap();
        let (plan, evaluations) = brief.plan_with_evaluations();
        // Una evaluación por final distinto, alineada con las candidatas.
        assert_eq!(evaluations.len(), 3);
        assert_eq!(plan.candidates.len(), 3);
        for (summary, evaluation) in plan.candidates.iter().zip(&evaluations) {
            assert_eq!(summary.end_cm, evaluation.end_cm);
        }
        assert_eq!(
            evaluations.iter().map(|e| e.end_cm).collect::<Vec<_>>(),
            [200, 500, 600]
        );
        // Sin el campo `cache` declarado, el plan es el de siempre.
        let mut con_cache = serde_json::to_value(&plan).unwrap();
        let totales = con_cache
            .as_object_mut()
            .unwrap()
            .remove("cache")
            .expect("totales declarados");
        assert_eq!(
            totales,
            json!({"reused_frames": 0, "computed_frames": 360, "rejected_entries": 0})
        );
        assert_eq!(con_cache, serde_json::to_value(brief.plan()).unwrap());
        // Cada evaluación conservada coincide con medirla desde cero.
        for evaluation in &evaluations {
            assert_eq!(
                (
                    evaluation.cache.reused_frames,
                    evaluation.cache.computed_frames
                ),
                (0, 120)
            );
            let fresh = brief.evaluate(evaluation.end_cm);
            assert_mismo_veredicto(evaluation, &fresh);
        }
    }

    #[test]
    fn sai042_puerto_conserva_recuentos_y_propuesta() {
        let brief: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
        let (plan, evaluations) = brief.plan_with_evaluations();
        assert_eq!(evaluations.len(), 12);
        let cache = plan.cache.expect("totales del plan");
        assert_eq!(
            (
                cache.reused_frames,
                cache.computed_frames,
                cache.rejected_entries
            ),
            (0, 1440, 0)
        );
        match &plan.patch {
            Some(Patch::SetCameraEnd { end_cm, .. }) => assert_eq!(*end_cm, 550),
            None => panic!("Puerto debe proponer 550"),
        }
        let by_end = |end: u16| evaluations.iter().find(|e| e.end_cm == end).unwrap();
        let inicial = by_end(200);
        assert!(!inicial.passed);
        assert_eq!(inicial.first_failure, Some((72, "occluded")));
        let casi = by_end(500);
        assert!(!casi.passed);
        assert_eq!(casi.failed_frames, 1);
        assert_eq!(casi.first_failure, Some((72, "occluded")));
        assert!(by_end(550).passed);
        // Contraste puntual con el barrido completo sin conservar nada.
        for end in [200, 500, 550] {
            assert_mismo_veredicto(by_end(end), &brief.evaluate(end));
        }
    }

    fn payload_from_html(html: &str) -> serde_json::Value {
        let start = html.find("{\"after\"").expect("carga útil del informe");
        serde_json::Deserializer::from_str(&html[start..])
            .into_iter::<serde_json::Value>()
            .next()
            .expect("carga útil completa")
            .unwrap()
    }

    #[test]
    fn sai042_write_reutiliza_el_plan_y_no_cambia_veredictos() {
        // Plano corto para que el informe no renderice 240 fotogramas:
        // la reutilización que se comprueba es la de las evaluaciones.
        let brief = Brief {
            version: 1,
            shot: "sai042-write".into(),
            fps: 24,
            frames: 12,
            camera_end_cm: 200,
            candidate_ends_cm: vec![500, 600],
            keep_hidden_until: 3,
            max_visible_before_pct: 5,
            show_from: 6,
            min_visible_pct: 90,
            min_screen_pct: 3,
            preference: None,
        };
        brief.validate().unwrap();
        let dir = temp_dir("sai042-write");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("informe.html");
        write(&brief, &path.to_string_lossy()).unwrap();
        let html = std::fs::read_to_string(&path).unwrap();
        let payload = payload_from_html(&html);
        // El plan declara la única pasada: 3 finales × 12 fotogramas.
        assert_eq!(
            payload["plan"]["cache"],
            json!({"reused_frames": 0, "computed_frames": 36, "rejected_entries": 0})
        );
        let fresh_before = brief.evaluate(200);
        assert_eq!(
            payload["before"],
            serde_json::to_value(&fresh_before).unwrap(),
            "before es la evaluación del plan, idéntica al barrido completo"
        );
        assert_eq!(payload["before"]["samples"].as_array().unwrap().len(), 12);
        if !payload["after"].is_null() {
            let end_cm = payload["after"]["end_cm"].as_u64().unwrap() as u16;
            assert_eq!(
                payload["after"],
                serde_json::to_value(brief.evaluate(end_cm)).unwrap(),
                "after es la evaluación del plan, idéntica al barrido completo"
            );
        }
        // Cada opción se diagnostica desde la evaluación conservada de
        // su final, igual que si se midiera otra vez.
        let options = payload["options"].as_array().unwrap();
        assert_eq!(options.len(), 3);
        for (option, end_cm) in options.iter().zip([200, 500, 600]) {
            let fresh = brief.evaluate(end_cm);
            let expected = diagnostic_frame(&brief, &fresh);
            assert_eq!(
                option["frame"].as_u64().unwrap() as u16,
                expected,
                "opción {end_cm}"
            );
            assert!(!option["image"].as_str().unwrap().is_empty());
        }
        for toma in payload["images"].as_array().unwrap() {
            assert_eq!(toma.as_array().unwrap().len(), 12);
        }
        // La ruta de escritura no cambia: destino ocupado, intacto.
        let err = write(&brief, &path.to_string_lossy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("ya existe"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai042_compare_muestras_coinciden_con_consulta_directa() {
        // La memo de la comparación no mezcla revisiones: cada muestra
        // coincide con la consulta directa (barrido completo) a su
        // propia revisión, aunque B cambie de cámara entre ambas.
        let before = abc_film(400);
        let after = abc_film(500);
        let report = compare_films(&before, &after).unwrap();
        assert!(!report.samples.is_empty());
        for sample in &report.samples {
            let owner = if sample.revision == "before" {
                &before
            } else {
                &after
            };
            let q = owner.query(sample.montage_frame).unwrap();
            assert_eq!(
                sample.measurement.visible_px, q.measurement.visible_px,
                "{} F{}",
                sample.revision, sample.montage_frame
            );
            assert_eq!(sample.measurement.isolated_px, q.measurement.isolated_px);
            assert_eq!(sample.reason, q.failure);
            assert_eq!(sample.shot, q.shot);
        }
        // Repetir la comparación devuelve el mismo informe.
        let again = compare_films(&before, &after).unwrap();
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::to_value(&again).unwrap()
        );
    }
}
