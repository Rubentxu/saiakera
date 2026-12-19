//! Self-contained report. Frames are computed here; the viewer only reproduces results.
//!
//! Besides the single-shot rehearsal ([`write`]), this module compares two
//! revisions of an assembly (SAI-022): which shots and junctions stay affected
//! by a change, which measures and images are reused as is and which must be
//! recomputed. The comparison reuses the assembly's public API and SAI-019's
//! observation keys; it adds no new rules over the external provider.
use crate::film::{self, ContinuityRule, Film, Shot};
use crate::planner::measure_cache::{self, MEASURE_EVALUATOR_VERSION};
use crate::planner::{
    Brief, BuildProvenance, CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict,
    Evaluation, Measurement, Patch, RENDERER_SEMANTIC_VERSION, assess_cut, build_provenance,
    measure_view, render_fingerprint_for,
};
use crate::render;
use crate::scene::{Layout, View};

use base64::{Engine, engine::general_purpose::STANDARD};

use serde::Serialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io::Write;

fn still(brief: &Brief, f: u16, end: u16) -> Result<String, Box<dyn Error>> {
    Ok(STANDARD.encode(render::jpeg(&brief.view(f, end))?))
}

/// Frame explaining a take: its first real failure or, if none fails, the reveal start.
fn diagnostic_frame(brief: &Brief, e: &Evaluation) -> u16 {
    e.first_failure.map_or(brief.show_from, |(f, _)| f)
}

pub fn write(b: &Brief, path: &str) -> Result<(), Box<dyn Error>> {
    // An existing destination is not touched: the report is written only once.
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    // A single measurement pass (SAI-042): the plan already evaluated each distinct end,
    // including the initial camera. The viewer reuses those evaluations for «before», «after»
    // and each option, instead of measuring them again; the plan declares totals in `cache`.
    let (plan, evaluations) = b.plan_with_evaluations();
    let by_end: HashMap<u16, &Evaluation> = evaluations.iter().map(|e| (e.end_cm, e)).collect();
    let before = by_end
        .get(&b.camera_end_cm)
        .copied()
        .expect("the initial camera is always in the plan");
    // There are only two takes to compare when a proposal exists passing the second check.
    // An already-passing take or an exhausted search is reviewed with the original camera, inventing none.
    // The proposal is one of the candidates already evaluated: its kept evaluation is the second check,
    // with no new pass.
    let after: Option<&Evaluation> = match &plan.patch {
        Some(Patch::SetCameraEnd { end_cm, .. }) => {
            let e = by_end
                .get(end_cm)
                .copied()
                .expect("la propuesta procede de las candidatas evaluadas");
            if !e.passed {
                return Err("The proposal has not passed the second check".into());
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
    // Each alternative is diagnosed at its first real failure, not at the reveal start.
    // Options are the kept evaluations, in the same order as candidates.
    let mut options = Vec::new();
    for e in &evaluations {
        let frame = diagnostic_frame(b, e);
        options.push(json!({"frame": frame, "image": still(b, frame, e.end_cm)?}));
    }
    // Build provenance travels separately from the plan's document
    // revision (SAI-047): it records which binary produced this
    // report without ever invalidating the revision or a patch.
    let data = json!({"b":b,"plan":plan,"before":before,"after":after,"images":images,"options":options,"build":build_provenance()});
    let (a, z) = include_str!("lab.html")
        .split_once("/*PAYLOAD*/")
        .expect("Plantilla de informe");
    // Published through the common mechanism (SAI-049): a failure midway
    // leaves no partial report occupying the destination name. The
    // pre-check above keeps the existing-destination rejection cheap
    // (before the measurement pass); a destination appearing meanwhile
    // maps to the same refusal.
    crate::publish::publish_new(std::path::Path::new(path), |out| {
        out.write_all(a.as_bytes())?;
        // The shot identifier only admits ASCII alphanumeric characters, '_' and '-'.
        serde_json::to_writer(&mut *out, &data).map_err(std::io::Error::from)?;
        out.write_all(z.as_bytes())
    })
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Box::<dyn Error>::from("The destination already exists")
        } else {
            Box::<dyn Error>::from(e)
        }
    })
}

/// View of an assembly frame, built as in `film` (the camera advances with the local frame
/// and the subject follows the world clock). Replicated here with the public API because the
/// comparison sheet needs views without touching `film.rs`.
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

/// Observation keys (SAI-019) of each frame of a shot, by assembly frame. Two frames with the
/// same key observe the same: their measure and image are reused without recomputing.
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

/// Geometry fingerprint of a shot in a revision (SAI-047): its
/// declaration (interval, world origin and camera), the assembly rate
/// and the succession of geometry fingerprints of its frames (the
/// SAI-019 observation keys, measurer semantic version included).
/// Visibility rules, appearance and source bytes do not enter:
/// changing only a threshold creates a new judgment over the same
/// measures, invalidating no image, and a source-only refactor
/// preserves the fingerprint.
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
        h.update(keys.get(&frame).expect("key of the shot frame"));
    }
    h.finalize().to_hex().to_string()
}

/// Queries and measures already made in one comparison (SAI-042): an assembly frame of a revision is
/// measured only once even if the cut's continuity, a sheet sample and the valid-neighbor search ask for it.
/// The key distinguishes the owning revision of the frame.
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

/// Continuity of the cut after shot `from_idx`, with the same effective rule as the assembly report
/// (the declared one or, failing that, keeping direction with the default threshold).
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

/// Comparison of a shot between the two revisions.
#[derive(Clone, Debug, Serialize)]
pub struct ShotCompare {
    pub id: String,
    pub frames: u32,
    /// Camera end in the previous revision, if the shot existed.
    pub camera_before: Option<u16>,
    /// Camera end in the following revision, if the shot exists.
    pub camera_after: Option<u16>,
    pub fingerprint_before: Option<String>,
    pub fingerprint_after: Option<String>,
    /// `unchanged`, `changed`, `added` or `removed`.
    pub status: &'static str,
    /// Identical hash: measures and images are reused as is.
    pub reusable: bool,
    /// Frames of the following shot whose key already existed before.
    pub reused_frames: u32,
    /// Frames of the following shot to measure again.
    pub computed_frames: u32,
}

/// Reference to a junction (cut) between two shots.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CutRef {
    pub from: String,
    pub to: String,
}

/// Comparison of a junction between the two revisions.
#[derive(Clone, Debug, Serialize)]
pub struct CutCompare {
    pub from: String,
    pub to: String,
    /// Affected if a neighboring shot changed, if the verdict changed or if the junction only exists in
    /// one of the two revisions.
    pub affected: bool,
    pub verdict_before: Option<CutVerdict>,
    pub reason_before: Option<&'static str>,
    pub certified_before: Option<bool>,
    pub verdict_after: Option<CutVerdict>,
    pub reason_after: Option<&'static str>,
    pub certified_after: Option<bool>,
}

/// Summary of the geometric verdict of a revision.
#[derive(Clone, Debug, Serialize)]
pub struct VerdictSummary {
    pub passed: bool,
    pub failed_frames: u32,
    pub first_failure: Option<film::FailurePoint>,
}

/// Sample of the comparison sheet: an image with its revision, shot, instant and measure difference
/// against the other revision at the same assembly instant.
#[derive(Clone, Debug, Serialize)]
pub struct SampleCompare {
    /// `before` or `after`.
    pub revision: &'static str,
    /// Authorship revision of the film owning the sample.
    pub revision_hash: String,
    pub shot: String,
    pub montage_frame: u32,
    pub local_frame: u32,
    pub world_frame: u32,
    /// Assembly instant in seconds, from the exact fraction.
    pub montage_seconds: f64,
    /// `first_failure`, `valid_neighbor` or `cut`.
    pub kind: &'static str,
    /// Failure reason in its own revision, if it breaches.
    pub reason: Option<&'static str>,
    pub measurement: film::ShotMeasurement,
    /// Percentage of visible silhouette of the sample.
    pub visible_pct: f64,
    /// Difference after − before at the same instant, in visible-silhouette percentage points.
    pub delta_visible_pct: f64,
    /// Difference after − before in visible pixels.
    pub delta_visible_px: i64,
    /// Frame in JPEG, in base64.
    pub image: String,
    /// Render fingerprint of the sample image (SAI-047): geometry,
    /// neutral appearance and renderer semantic version. Equal
    /// fingerprints mean the same image inputs; a visual-only change
    /// rotates it without rotating any geometry fingerprint.
    pub render_fingerprint: String,
}

/// Report comparing two revisions of an assembly.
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
    /// Reusable frames without recomputing, over the following revision's total.
    pub reused_frames: u32,
    pub computed_frames: u32,
    /// Build provenance of the comparing binary (SAI-047): recorded
    /// separately from both document revisions; traceability only,
    /// it invalidates no revision, patch or cached measure.
    pub build: BuildProvenance,
}

fn visible_pct(m: &film::ShotMeasurement) -> f64 {
    if m.isolated_px == 0 {
        0.0
    } else {
        100.0 * f64::from(m.visible_px) / f64::from(m.isolated_px)
    }
}

/// Nearest valid neighbor to `from` in direction `step` (−1 or +1): the first frame, coming out from `from`,
/// not breaching its own revision's rules.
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

/// Sample of a frame in the owning revision, with the measure difference against the other revision at the
/// same assembly instant.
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
    let view = view_of(owner, frame)?;
    let appearance = render::Appearance::no_effects();
    let geometry_key =
        measure_cache::key_for_view(&view, Layout::puerto(), MEASURE_EVALUATOR_VERSION);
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
        image: STANDARD.encode(render::jpeg(&view)?),
        render_fingerprint: render_fingerprint_for(
            &geometry_key,
            appearance.view.name(),
            appearance.seed,
            appearance.instant,
            appearance.fog,
            appearance.amber,
            appearance.simple_water,
            RENDERER_SEMANTIC_VERSION,
        ),
        measurement: q.measurement,
    })
}

/// Pairs of neighboring shots of an assembly, in output order.
fn cut_pairs(f: &Film) -> Vec<(usize, String, String)> {
    f.shots
        .windows(2)
        .enumerate()
        .map(|(i, pair)| (i, pair[0].id.to_string(), pair[1].id.to_string()))
        .collect()
}

/// Compares two revisions of the same assembly: which shots change hash, which junctions stay affected and which frames
/// are reused without recomputing. Sheet samples are each revision's first failure with its valid neighbors and both
/// sides of each affected junction.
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
        // A removed shot is not computed in the following revision.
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
        build: build_provenance(),
    })
}

/// Writes the comparison sheet to a new destination, with the same protection as the single-shot rehearsal: an existing
/// destination is not touched.
fn write_report_html(report: &CompareReport, path: &str) -> Result<(), Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let data = json!({"compare": report});
    let (a, z) = include_str!("lab.html")
        .split_once("/*PAYLOAD*/")
        .expect("Plantilla de informe");
    // Same common publication as `write` (SAI-049): no partial sheet
    // ever occupies the destination name.
    crate::publish::publish_new(std::path::Path::new(path), |out| {
        out.write_all(a.as_bytes())?;
        serde_json::to_writer(&mut *out, &data).map_err(std::io::Error::from)?;
        out.write_all(z.as_bytes())
    })
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Box::<dyn Error>::from("The destination already exists")
        } else {
            Box::<dyn Error>::from(e)
        }
    })
}

/// Compares two revisions of an assembly and writes its sheet to a new destination. Returns the computed report.
pub fn write_compare(
    before: &Film,
    after: &Film,
    path: &str,
) -> Result<CompareReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let report = compare_films(before, after)?;
    write_report_html(&report, path)?;
    Ok(report)
}

/// Arguments of the comparison: two films and the output report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareOptions {
    pub before: String,
    pub after: String,
    pub out: String,
}

/// Reads the arguments: `[--compare] BEFORE.json AFTER.json REPORT.html` (published flags).
pub fn parse_compare(args: &[String]) -> Result<CompareOptions, Box<dyn Error>> {
    let mut positional: Vec<String> = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i == 0 && arg == "--compare" {
            continue;
        }
        if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}").into());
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

/// Loads both films from disk, compares them and writes the sheet.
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

    /// Assembly A/B/C built in code: the same `film-repara` world extended with a third shot C. Only
    /// shot B's camera changes between revisions.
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
                    subjects: Vec::new(),
                    time_mapping: None,
                },
                Shot {
                    id: "B".into(),
                    start: 60,
                    end: 120,
                    world_origin: 30,
                    camera_end_cm: b_end_cm,
                    subjects: Vec::new(),
                    time_mapping: None,
                },
                Shot {
                    id: "C".into(),
                    start: 120,
                    end: 180,
                    world_origin: 60,
                    camera_end_cm: 200,
                    subjects: Vec::new(),
                    time_mapping: None,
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
    fn ac1_changing_camera_b_only_affects_b_and_its_junctions() {
        let before = abc_film(400);
        let after = abc_film(500);
        // The view rebuilt in this module is the assembly's.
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
        // A and C keep their images byte by byte; B only keeps local frame 0,
        // whose view does not depend on the camera end.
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
        // 60 of A + 60 of C + frame 60 (local 0 of B) are reused; the rest of B is recomputed.
        assert_eq!(report.reused_frames, 121);
        assert_eq!(report.computed_frames, 59);
    }

    #[test]
    fn ac2_sheet_contains_first_failure_neighbors_junctions_and_per_sample_data() {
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
        // Before: first failure at F102 (B, local 42, world 72, covered).
        let ff = get("before", 102).expect("first-failure sample");
        assert_eq!(ff.kind, "first_failure");
        assert_eq!(ff.shot, "B");
        assert_eq!(ff.local_frame, 42);
        assert_eq!(ff.world_frame, 72);
        assert_eq!(ff.reason, Some("occluded"));
        assert_eq!(ff.revision_hash, report.before_revision);
        assert!(!ff.image.is_empty());
        // Valid neighbors: F101 before and F104 after the failure (F103 also breaches in the previous revision).
        for frame in [101u32, 104] {
            let n = get("before", frame).expect("valid neighbor");
            assert_eq!(n.kind, "valid_neighbor", "F{frame}");
            assert_eq!(n.reason, None, "F{frame}");
            assert_eq!(n.shot, "B", "F{frame}");
        }
        // The sample's measure difference is after − before at the same instant, contrasted with direct queries.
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
        // After: the first failure moves to C at F132.
        let ffa = get("after", 132).expect("primer fallo posterior");
        assert_eq!(ffa.kind, "first_failure");
        assert_eq!(ffa.shot, "C");
        assert_eq!(ffa.revision_hash, report.after_revision);
        // Junctions: A-B and B-C affected, with their state in both revisions.
        assert_eq!(report.cuts.len(), 2);
        for cut in &report.cuts {
            assert!(cut.affected, "{}-{}", cut.from, cut.to);
            assert_eq!(cut.verdict_before, Some(CutVerdict::Indeterminate));
            assert_eq!(cut.verdict_after, Some(CutVerdict::Indeterminate));
            assert_eq!(cut.reason_before, Some("subject_covered"));
            assert_eq!(cut.certified_before, Some(false));
            assert_eq!(cut.certified_after, Some(false));
        }
        // Each sample carries revision, shot, instant and difference in the sheet's embedded data.
        for s in &report.samples {
            assert!(!s.revision_hash.is_empty(), "F{}", s.montage_frame);
            assert!(!s.shot.is_empty(), "F{}", s.montage_frame);
            assert!(!s.image.is_empty(), "F{}", s.montage_frame);
            // SAI-047: each sample also carries its render fingerprint,
            // and the report records build provenance separately.
            assert_eq!(s.render_fingerprint.len(), 64, "F{}", s.montage_frame);
        }
        assert_eq!(
            report.build.measurer_semantic_version,
            MEASURE_EVALUATOR_VERSION
        );
        assert_eq!(report.build.source_fingerprint.len(), 64);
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
        // The occupied destination is not touched.
        let err = run_compare(&opts).unwrap_err().to_string();
        assert!(err.contains("already exists"), "{err}");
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
    fn ac3_threshold_trajectory_and_from_zero_in_the_shot() {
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
        // From scratch (no cache) it returns the same verdict.
        let fresh = brief.evaluate(200);
        assert_eq!(fresh.passed, warm.passed);
        assert_eq!(fresh.first_failure, warm.first_failure);
        assert_eq!(fresh.failed_frames, warm.failed_frames);
        assert_eq!(fresh.reveal_min_pct, warm.reveal_min_pct);
        assert_eq!(fresh.hidden_max_pct, warm.hidden_max_pct);
        assert_eq!(measure_hash(&fresh), measure_hash(&warm));
        // Changing only the threshold keeps measures and images: the rule hash changes, the observation one does not.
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
        // Changing the camera trajectory invalidates views: everything is recomputed except frame 0, whose view (u=0) does not
        // depend on the camera end and is reused.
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
    fn ac3_shared_trajectory_assembly_and_threshold_only() {
        let before = abc_film(400);
        // Shared trajectory: the world shifts one frame in all three shots; no shot hash survives.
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
        // Threshold only: all hashes and images are kept.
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

    /// Same verdict and same samples as the full cold sweep.
    fn assert_same_verdict_film(a: &Evaluation, b: &Evaluation) {
        assert_eq!(a.end_cm, b.end_cm);
        assert_eq!(a.passed, b.passed, "passed en {}", a.end_cm);
        assert_eq!(
            a.first_failure, b.first_failure,
            "primer fallo en {}",
            a.end_cm
        );
        assert_eq!(a.failed_frames, b.failed_frames, "fallos en {}", a.end_cm);
        assert_eq!(a.hidden_max_pct, b.hidden_max_pct, "oculto en {}", a.end_cm);
        assert_eq!(a.reveal_min_pct, b.reveal_min_pct, "reveal at {}", a.end_cm);
        assert_eq!(
            a.reveal_min_screen_pct, b.reveal_min_screen_pct,
            "occupation at {}",
            a.end_cm
        );
        assert_eq!(a.margin_frames, b.margin_frames, "margen en {}", a.end_cm);
        assert_eq!(a.viable_from, b.viable_from, "viable en {}", a.end_cm);
        assert_eq!(a.occluder, b.occluder, "obstacle at {}", a.end_cm);
        assert_eq!(
            a.occluder_px, b.occluder_px,
            "covered pixels at {}",
            a.end_cm
        );
        assert_eq!(a.samples.len(), b.samples.len());
        assert_eq!(measure_hash(a), measure_hash(b), "muestras en {}", a.end_cm);
    }

    #[test]
    fn sai042_plan_with_evaluations_keeps_sweep_verdicts() {
        let brief = puerto_brief();
        brief.validate().unwrap();
        let (plan, evaluations) = brief.plan_with_evaluations();
        // One evaluation per distinct end, aligned with candidates.
        assert_eq!(evaluations.len(), 3);
        assert_eq!(plan.candidates.len(), 3);
        for (summary, evaluation) in plan.candidates.iter().zip(&evaluations) {
            assert_eq!(summary.end_cm, evaluation.end_cm);
        }
        assert_eq!(
            evaluations.iter().map(|e| e.end_cm).collect::<Vec<_>>(),
            [200, 500, 600]
        );
        // Without the declared `cache` field, the plan is the usual one.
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
        // Each kept evaluation coincides with measuring it from scratch.
        for evaluation in &evaluations {
            assert_eq!(
                (
                    evaluation.cache.reused_frames,
                    evaluation.cache.computed_frames
                ),
                (0, 120)
            );
            let fresh = brief.evaluate(evaluation.end_cm);
            assert_same_verdict_film(evaluation, &fresh);
        }
    }

    #[test]
    fn sai042_puerto_keeps_counts_and_proposal() {
        let brief: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
        let (plan, evaluations) = brief.plan_with_evaluations();
        assert_eq!(evaluations.len(), 12);
        let cache = plan.cache.expect("plan totals");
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
        // Spot contrast with the full sweep keeping nothing.
        for end in [200, 500, 550] {
            assert_same_verdict_film(by_end(end), &brief.evaluate(end));
        }
    }

    fn payload_from_html(html: &str) -> serde_json::Value {
        let start = html.find("{\"after\"").expect("report payload");
        serde_json::Deserializer::from_str(&html[start..])
            .into_iter::<serde_json::Value>()
            .next()
            .expect("full payload")
            .unwrap()
    }

    #[test]
    fn sai042_write_reuses_plan_and_keeps_verdicts() {
        // Short shot so the report does not render 240 frames: the reuse being checked is evaluations'.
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
        // The plan declares the single pass: 3 ends × 12 frames.
        assert_eq!(
            payload["plan"]["cache"],
            json!({"reused_frames": 0, "computed_frames": 36, "rejected_entries": 0})
        );
        let fresh_before = brief.evaluate(200);
        assert_eq!(
            payload["before"],
            serde_json::to_value(&fresh_before).unwrap(),
            "before is the plan evaluation, identical to the full sweep"
        );
        assert_eq!(payload["before"]["samples"].as_array().unwrap().len(), 12);
        if !payload["after"].is_null() {
            let end_cm = payload["after"]["end_cm"].as_u64().unwrap() as u16;
            assert_eq!(
                payload["after"],
                serde_json::to_value(brief.evaluate(end_cm)).unwrap(),
                "after is the plan evaluation, identical to the full sweep"
            );
        }
        // Each option is diagnosed from its end's kept evaluation, as if measured again.
        let options = payload["options"].as_array().unwrap();
        assert_eq!(options.len(), 3);
        for (option, end_cm) in options.iter().zip([200, 500, 600]) {
            let fresh = brief.evaluate(end_cm);
            let expected = diagnostic_frame(&brief, &fresh);
            assert_eq!(
                option["frame"].as_u64().unwrap() as u16,
                expected,
                "option {end_cm}"
            );
            assert!(!option["image"].as_str().unwrap().is_empty());
        }
        for toma in payload["images"].as_array().unwrap() {
            assert_eq!(toma.as_array().unwrap().len(), 12);
        }
        // The writing path does not change: occupied destination, intact.
        let err = write(&brief, &path.to_string_lossy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-049: both lab writers publish through the common mechanism —
    /// an occupied destination is rejected with the previous content
    /// intact and no temporary left next to it.
    #[test]
    fn sai049_occupied_destination_stays_intact_without_temps() {
        let dir = temp_dir("sai049-occupied");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("informe.html");
        std::fs::write(&path, b"previous report").unwrap();
        let report = compare_films(&abc_film(400), &abc_film(500)).unwrap();
        let err = write_report_html(&report, &path.to_string_lossy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), b"previous report");
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["informe.html"], "no temporaries: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai042_compare_samples_match_direct_query() {
        // The comparison memo does not mix revisions: each sample coincides with the direct query (full sweep) to its own
        // revision, although B changes camera between both.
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
        // Repeating the comparison returns the same report.
        let again = compare_films(&before, &after).unwrap();
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            serde_json::to_value(&again).unwrap()
        );
    }
}
