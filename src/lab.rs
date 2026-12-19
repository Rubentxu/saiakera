//! Self-contained report. Frames are computed here; the viewer only reproduces results.
//!
//! Besides the single-shot rehearsal ([`write`]), this module compares two
//! revisions of an assembly (SAI-022): which shots and junctions stay affected
//! by a change, which measures and images are reused as is and which must be
//! recomputed. The comparison reuses the assembly's public API and SAI-019's
//! observation keys; it adds no new rules over the external provider.
use crate::film::{
    self, Clock, ContinuityRule, Film, FilmRules, FilmSubjectFrameObservation, Shot,
};
use crate::operation::OperationContext;
use crate::planner::evidence::{
    ConstraintKind, EvidenceClock, EvidenceKey, EvidenceWindows, OccluderShare, ShotEvidence,
    SubjectDeclaration, SubjectFrameObservation, SubjectObservation, assess_shot_evidence,
};
use crate::planner::measure_cache::{self, MEASURE_EVALUATOR_VERSION};
use crate::planner::{
    Brief, BuildProvenance, CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict,
    Evaluation, Measurement, Patch, RENDERER_SEMANTIC_VERSION, assess_cut, build_provenance,
    measure_view, render_fingerprint_for,
};
use crate::render;
use crate::scene::{H, Layout, Surface, View, W};

use base64::{Engine, engine::general_purpose::STANDARD};
use jpeg_encoder::{ColorType, Encoder};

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

/// Writes a payload into the shared lab template at a new
/// destination, with the same protection as the single-shot
/// rehearsal: an existing destination is not touched.
fn write_payload_html(data: &serde_json::Value, path: &str) -> Result<(), Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let (a, z) = include_str!("lab.html")
        .split_once("/*PAYLOAD*/")
        .expect("Plantilla de informe");
    // Same common publication as `write` (SAI-049): no partial sheet
    // ever occupies the destination name.
    crate::publish::publish_new(std::path::Path::new(path), |out| {
        out.write_all(a.as_bytes())?;
        serde_json::to_writer(&mut *out, data).map_err(std::io::Error::from)?;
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

/// Writes the comparison sheet to a new destination.
fn write_report_html(report: &CompareReport, path: &str) -> Result<(), Box<dyn Error>> {
    write_payload_html(&json!({"compare": report}), path)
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

// ---------------------------------------------------------------------
// Director View (SAI-079): compact visual evidence over a film.
//
// Progressive disclosure: a compact structured summary first (shots,
// declared subjects, SAI-077 verdicts, first failure), detail on
// demand below it (the synchronized contact sheet — RGB, top view
// and actor mask of each retained frame with the frame/time overlay
// burned into the image bytes —, per-cell evidence, the measured
// occlusion list and the measurement scope). Every claim
// traces to measured evidence: declarations are `declared`,
// per-frame measures are `measured`, verdicts are `evaluated` by
// SAI-077, and a declared subject this surface cannot measure is
// `Unknown` there — never rendered as a pass. Sampling is charged
// to the shared operation budget (SAI-048) and every embedded
// image list is capped, so the report size is bounded by
// construction instead of by the film length.
// ---------------------------------------------------------------------

/// Maximum retained frames in a Director View contact sheet.
/// Each retained frame embeds three images (RGB, top view and
/// actor mask) of the same montage frame, so a report holds at
/// most `3 × MAX_DIRECTOR_CONTACT_FRAMES` contact images per film.
pub const MAX_DIRECTOR_CONTACT_FRAMES: usize = 32;
/// Maximum retained occlusion explanations in a Director View.
pub const MAX_DIRECTOR_OCCLUSIONS: usize = 32;
/// Maximum serialized Director View payload, in bytes. A report
/// over the cap is refused before anything is published. Sized for
/// the bounded worst case — two takes of 32 contact frames with
/// three synchronized views each — as measured by the caps test
/// (single-take payload at the caps: 2,511,778 bytes; two-take
/// compare payload: 5,142,151 bytes); the bound stays structural
/// (caps × views × takes), never film-length dependent.
pub const MAX_DIRECTOR_REPORT_BYTES: usize = 8 * 1024 * 1024;

// ---------------------------------------------------------------------
// Synchronized views (SAI-079 AC1/AC2 remainder): for every retained
// contact frame the Director View embeds three images of the SAME
// montage frame — the camera RGB still (the pre-existing producer,
// `render::rgb`), a plan projection (top view) built from the
// measured layout, and the actor mask classified with the same
// per-pixel samples the measure counts. No legacy producer drew a
// top view or a mask image, so both are built here from the public
// scene data (`View::sample`, `View::layout`, eye/drone positions)
// and declared as their own views in the scope. Every image carries
// the frame/time overlay burned into its bytes before encoding.
// ---------------------------------------------------------------------

/// Frame/time text burned into a contact frame's images: montage
/// frame, local frame, world frame and seconds (`F102 L42 W72 4.25S`).
fn overlay_text(montage: u32, local: u32, world: u32, seconds: f64) -> String {
    format!("F{montage} L{local} W{world} {seconds:.2}S")
}

/// 5x7 bitmap glyphs (rows top to bottom, five bits, MSB leftmost)
/// for the overlay charset: digits and the letters the overlay and
/// its view labels (`RGB`, `TOP`, `MASK`) need.
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        _ => [0; 7],
    }
}

fn put_px(buf: &mut [u8], w: usize, h: usize, x: i32, y: i32, c: [u8; 3]) {
    if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
        return;
    }
    let i = (y as usize * w + x as usize) * 3;
    if i + 2 < buf.len() {
        buf[i..i + 3].copy_from_slice(&c);
    }
}

/// Burns `text` into an RGB buffer: a dark bar along the bottom edge
/// with the text in white, glyphs scaled 2x. Deterministic; pixels
/// outside the bar are untouched and overlong text clips at the edge.
fn burn_overlay(buf: &mut [u8], w: usize, h: usize, text: &str) {
    const SCALE: i32 = 2;
    const BAR: [u8; 3] = [12, 12, 14];
    const INK: [u8; 3] = [245, 245, 245];
    let bar_h = 7 * SCALE + 8;
    let text_w = (text.chars().count() as i32) * 6 * SCALE - SCALE;
    let bar_w = (text_w + 12).min(w as i32);
    for y in (h as i32 - bar_h)..h as i32 {
        for x in 0..bar_w {
            put_px(buf, w, h, x, y, BAR);
        }
    }
    let mut cx = 6;
    let cy = h as i32 - bar_h + 4;
    for c in text.chars() {
        for (row, bits) in glyph(c).iter().enumerate() {
            for col in 0..5 {
                if bits & (0b10000 >> col) != 0 {
                    for dy in 0..SCALE {
                        for dx in 0..SCALE {
                            put_px(
                                buf,
                                w,
                                h,
                                cx + col * SCALE + dx,
                                cy + row as i32 * SCALE + dy,
                                INK,
                            );
                        }
                    }
                }
            }
        }
        cx += 6 * SCALE;
    }
}

fn jpeg_rgb(buf: &[u8], w: usize, h: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut image = Vec::new();
    Encoder::new(&mut image, 88).encode(buf, w as u16, h as u16, ColorType::Rgb)?;
    Ok(image)
}

/// Colors of the actor mask, by sample class.
const MASK_VISIBLE: [u8; 3] = [64, 232, 168];
/// Subject pixels covered by another primitive.
const MASK_COVERED: [u8; 3] = [242, 84, 64];
/// Pier pixels with no subject behind them.
const MASK_PIER: [u8; 3] = [74, 96, 110];
/// No opaque primitive on the ray.
const MASK_BACKGROUND: [u8; 3] = [14, 20, 24];

/// Actor-mask RGB of a view plus its visible/covered subject pixel
/// counts. Classified with the same `View::sample` calls the
/// measure counts (`drone_t` present = isolated subject pixel;
/// visible when the subject is the closest primitive), so the
/// counts equal a measurement of the same view by construction.
fn actor_mask_rgb(view: &View) -> (Vec<u8>, u32, u32) {
    let mut buf = vec![0u8; W * H * 3];
    let (mut visible, mut covered) = (0u32, 0u32);
    for y in 0..H {
        for x in 0..W {
            let s = view.sample(x, y);
            let c = if s.drone_t.is_some() {
                if s.visible() {
                    visible += 1;
                    MASK_VISIBLE
                } else {
                    covered += 1;
                    MASK_COVERED
                }
            } else if matches!(s.nearest(), Some((Surface::Pier, _))) {
                MASK_PIER
            } else {
                MASK_BACKGROUND
            };
            let i = (y * W + x) * 3;
            buf[i..i + 3].copy_from_slice(&c);
        }
    }
    (buf, visible, covered)
}

/// World window `[x_min, x_max, z_min, z_max]` (meters) of the top
/// view: pier and subject extents of the layout, every shot's
/// camera travel (the eye reaches `camera_end_cm` at its last
/// frame, `View::build`) and a 1 m margin. The eye sits at
/// `z = 8.0` in every view (`View::build`), hence `z_max = 9.0`.
fn top_view_bounds(film: &Film, layout: Layout) -> [f64; 4] {
    let eye_max_x = film
        .shots
        .iter()
        .map(|s| f64::from(s.camera_end_cm) * 0.01)
        .fold(0.0, f64::max);
    let x_min = (f64::from(layout.drone.x) - f64::from(layout.radius) - 1.0)
        .min(f64::from(layout.pier_lo.x) - 1.0);
    let x_max = (f64::from(layout.drone.x) + f64::from(layout.radius) + 1.0)
        .max(f64::from(layout.pier_hi.x) + 1.0)
        .max(eye_max_x + 1.0);
    let z_min = f64::from(layout.drone.z) - f64::from(layout.radius) - 1.0;
    [x_min, x_max, z_min, 9.0]
}

/// Plan projection (top view) of a view over `bounds`: pier
/// footprint and subject disc from the measured layout, camera
/// position and line of sight from the view itself. Heights do
/// not enter a plan view; `+x` points right and the camera side
/// (`+z`) is at the bottom. The window keeps its aspect inside
/// the `W × H` canvas (centered letterbox), so one report shows
/// every frame at the same scale.
fn top_view_rgb(view: &View, bounds: [f64; 4]) -> Vec<u8> {
    const BG: [u8; 3] = [18, 26, 32];
    const PIER: [u8; 3] = [96, 120, 136];
    const PIER_EDGE: [u8; 3] = [150, 175, 190];
    const SUBJECT: [u8; 3] = [252, 140, 60];
    const SUBJECT_CORE: [u8; 3] = [255, 240, 220];
    const LOS: [u8; 3] = [255, 214, 120];
    const EYE: [u8; 3] = [245, 245, 245];
    let layout = view.layout();
    let [x_min, x_max, z_min, z_max] = bounds;
    let scale = ((W as f64) / (x_max - x_min)).min((H as f64) / (z_max - z_min));
    let ox = ((W as f64) - (x_max - x_min) * scale) / 2.0;
    let oy = ((H as f64) - (z_max - z_min) * scale) / 2.0;
    let at = |x: f64, z: f64| -> (i32, i32) {
        (
            (ox + (x - x_min) * scale) as i32,
            (oy + (z - z_min) * scale) as i32,
        )
    };
    let mut buf = vec![0u8; W * H * 3];
    for px in buf.as_chunks_mut::<3>().0 {
        px.copy_from_slice(&BG);
    }
    // Pier footprint with a light edge.
    let (px0, pz0) = at(f64::from(layout.pier_lo.x), f64::from(layout.pier_lo.z));
    let (px1, pz1) = at(f64::from(layout.pier_hi.x), f64::from(layout.pier_hi.z));
    for y in pz0..=pz1 {
        for x in px0..=px1 {
            let edge = x == px0 || x == px1 || y == pz0 || y == pz1;
            put_px(&mut buf, W, H, x, y, if edge { PIER_EDGE } else { PIER });
        }
    }
    // Line of sight: camera eye to subject center.
    let (ex, ez) = at(view.eye.x as f64, view.eye.z as f64);
    let (dx, dz) = at(view.drone.x as f64, view.drone.z as f64);
    let steps = ((dx - ex).abs()).max((dz - ez).abs()).max(1);
    for i in 0..=steps {
        let x = ex + (dx - ex) * i / steps;
        let y = ez + (dz - ez) * i / steps;
        put_px(&mut buf, W, H, x, y, LOS);
        put_px(&mut buf, W, H, x + 1, y, LOS);
    }
    // Subject disc with a light core at its center.
    let r = layout.radius * scale as f32;
    let (cx, cy) = (dx, dz);
    let ri = r.ceil() as i32;
    for y in cy - ri..=cy + ri {
        for x in cx - ri..=cx + ri {
            let d2 = (x - cx) as f32 * (x - cx) as f32 + (y - cy) as f32 * (y - cy) as f32;
            if d2 <= r * r {
                let core = d2 <= (r * 0.18) * (r * 0.18);
                put_px(
                    &mut buf,
                    W,
                    H,
                    x,
                    y,
                    if core { SUBJECT_CORE } else { SUBJECT },
                );
            }
        }
    }
    // Camera marker: a cross at the eye position.
    for d in -4..=4 {
        put_px(&mut buf, W, H, ex + d, ez, EYE);
        put_px(&mut buf, W, H, ex, ez + d, EYE);
    }
    buf
}

/// One measured occlusion: `occluder` covers `occluded_px` pixels
/// of `occluded` in one assembly frame. Both names come from
/// measurements (the dominant covering primitive of a frame
/// measure, or the occluder breakdown of a subject observation),
/// never from declaration or decoration.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct OcclusionExplanation {
    pub shot: String,
    pub montage_frame: u32,
    pub local_frame: u32,
    pub world_frame: u32,
    /// Assembly instant in seconds, from the exact fraction.
    pub montage_seconds: f64,
    /// Subject hidden here (a declared subject id, or the film's
    /// stable subject for a legacy frame measure).
    pub occluded: String,
    /// Covering instance/primitive identifier, as measured.
    pub occluder: String,
    /// Subject pixels covered by `occluder` in this frame.
    pub occluded_px: u32,
    /// Depth of the closest covered point, in centimeters.
    pub depth_cm: u32,
    /// `frame_measurement` (legacy dominant occluder) or
    /// `subject_observation` (SAI-077 occluder breakdown).
    pub source: &'static str,
}

/// One contact-sheet frame: a single retained still with the
/// measure taken at that same frame. No other frames are embedded.
#[derive(Clone, Debug, Serialize)]
pub struct ContactFrame {
    pub shot: String,
    pub montage_frame: u32,
    pub local_frame: u32,
    pub world_frame: u32,
    pub montage_seconds: f64,
    /// `first_failure`, `reveal_start` or `shot_start`.
    pub kind: &'static str,
    /// Subject pixels inside the frame at this instant.
    pub isolated_px: u32,
    /// Subject pixels seen at this instant.
    pub visible_px: u32,
    /// Visible share of the silhouette, in percent (0 when the
    /// subject projects no pixel).
    pub visible_pct: f64,
    pub clipped: bool,
    /// Legacy failure reason at this frame, if it breaches.
    pub reason: Option<&'static str>,
    /// Frame in JPEG, in base64, with the frame/time overlay
    /// burned into the image bytes (see [`ContactFrame::overlay`]).
    pub image: String,
    /// Same montage frame in plan projection (top view): pier
    /// footprint, subject disc, camera position and line of sight
    /// over the declared world window (`scope.top_view_bounds`),
    /// JPEG in base64 with the same overlay burned in.
    pub top_view: String,
    /// Same montage frame as an actor mask: subject pixels seen
    /// (green), subject pixels covered (red), pier (slate) and
    /// background (dark), classified with the same per-pixel
    /// samples the measure counts. JPEG in base64 with the same
    /// overlay burned in.
    pub actor_mask: String,
    /// Frame/time text burned into all three images of this
    /// frame: montage frame, local frame, world frame and
    /// seconds, followed by the view label (`RGB`, `TOP` or
    /// `MASK`) in each image.
    pub overlay: String,
}

/// Declared subjects of one shot, as the Director View shows them:
/// the declaration verbatim plus the constraints it resolves to
/// (an empty declared list means every kind, per SAI-077).
#[derive(Clone, Debug, Serialize)]
pub struct DirectorSubject {
    pub id: String,
    pub actors: Vec<String>,
    /// Constraint kinds as declared (empty means all kinds).
    pub constraints_declared: Vec<String>,
    /// Constraint kinds effectively judged for this subject.
    pub constraints_effective: Vec<String>,
}

/// One timeline row of the Director View.
#[derive(Clone, Debug, Serialize)]
pub struct DirectorShot {
    pub id: String,
    pub start: u32,
    pub end: u32,
    pub frames: u32,
    pub world_origin: u32,
    pub world_end: u32,
    pub camera_end_cm: u16,
    /// Time-mapping manifest (SAI-076), when the shot declares one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_mapping: Option<film::ShotMappingInfo>,
    /// Subjects declared by the shot (empty keeps legacy behavior).
    pub subjects: Vec<DirectorSubject>,
    /// SAI-077 aggregated shot verdict (`pass`/`fail`/`unknown`/
    /// `inapplicable`), absent only when no rules were declared
    /// and therefore nothing could be assessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_verdict: Option<String>,
}

/// Explicit measurement scope of a Director View: what was
/// measured, what stayed unknown, what was charged and what was
/// truncated by the caps. Honesty lives here, not in chrome copy.
#[derive(Clone, Debug, Serialize)]
pub struct DirectorScope {
    /// Frames swept for subject observations (`film.frames()`).
    pub measured_frames: u32,
    /// Frame-measures charged to the operation context by this
    /// report (the legacy rules sweep, the observation sweep and
    /// the retained contact frames).
    pub charged_frames: u64,
    /// Charge limit of the operation context.
    pub charge_limit: u64,
    /// Declared subjects that received at least one observation,
    /// as `shot:subject`, sorted.
    pub subjects_measured: Vec<String>,
    /// Declared subjects that received no observation (they judge
    /// `Unknown` wherever their constraints apply), sorted.
    pub subjects_unknown: Vec<String>,
    /// Distinct contact-sheet candidate frames before the cap.
    pub contact_sheet_candidates: u32,
    pub contact_frames_included: u32,
    pub contact_sheet_truncated: bool,
    /// Occlusion candidates observed before retention.
    pub occlusion_candidates: u64,
    pub occlusions_included: u32,
    pub occlusions_truncated: bool,
    /// World window of the synchronized top view, in meters as
    /// `[x_min, x_max, z_min, z_max]`: the layout's pier and
    /// subject extents, every shot's camera travel and a 1 m
    /// margin on each side. One window per report keeps every
    /// frame of the sheet at the same scale.
    pub top_view_bounds: [f64; 4],
    /// Machine-readable scope notes, in stable order.
    pub notes: Vec<&'static str>,
}

/// Compact visual evidence for one film revision (SAI-079).
#[derive(Clone, Debug, Serialize)]
pub struct DirectorReport {
    pub schema: &'static str,
    pub film: String,
    pub revision: String,
    pub fps: u16,
    pub frame_rate: film::FrameRate,
    pub frames: u32,
    pub duration: film::TimeFraction,
    /// Declared rules, if any (`declared` provenance).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<FilmRules>,
    /// Legacy single-subject verdict over the declared rules
    /// (`evaluated`), absent when no rules are declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_verdict: Option<VerdictSummary>,
    /// First legacy failure, lifted for the summary line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure: Option<film::FailurePoint>,
    /// SAI-077 per-shot evidence, consumed verbatim; empty when
    /// no rules were declared (nothing to assess against).
    pub evidence: Vec<ShotEvidence>,
    pub shots: Vec<DirectorShot>,
    /// Retained measured occlusions, frame order.
    pub occlusions: Vec<OcclusionExplanation>,
    /// Bounded contact sheet, frame order.
    pub contact_sheet: Vec<ContactFrame>,
    pub scope: DirectorScope,
    pub build: BuildProvenance,
}

/// Director View over two takes plus their affected-shot impact
/// (the existing comparison semantics, consumed as is). Sample
/// images are stripped from the embedded comparison — the full
/// sheet with images stays available through `lab --compare` —
/// so this payload stays inside the same size cap.
#[derive(Clone, Debug, Serialize)]
pub struct DirectorCompareReport {
    pub schema: &'static str,
    pub before: Box<DirectorReport>,
    pub after: Box<DirectorReport>,
    pub compare: CompareReport,
    /// Always false in this payload: samples carry measures and
    /// deltas, never images.
    pub compare_sample_images_included: bool,
}

fn effective_constraints(declared: &[ConstraintKind]) -> Vec<String> {
    if declared.is_empty() {
        ConstraintKind::ALL
            .iter()
            .map(|k| k.name().to_string())
            .collect()
    } else {
        declared.iter().map(|k| k.name().to_string()).collect()
    }
}

/// Builds the Director View of a film, charging every measured
/// frame to `ctx` (SAI-048). Supplied subject observations (from
/// group measurement over a resolved assembly) merge over the
/// legacy per-frame measures this surface can take itself: a
/// declared subject whose actors are exactly the film's stable
/// subject is measured here per frame (its SAI-077 legacy
/// equivalence); any other declared group without supplied
/// observations stays `Unknown` where it applies.
pub fn director_report_with_ctx(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    ctx: &OperationContext,
) -> Result<DirectorReport, Box<dyn Error>> {
    film.validate()?;
    let charged_before = ctx.used();
    let revision = film.revision();
    let report = film.report_with_ctx(ctx)?;
    let legacy_verdict = report.verdict.as_ref().map(|v| VerdictSummary {
        passed: v.passed,
        failed_frames: v.failed_frames,
        first_failure: v.first_failure.clone(),
    });
    let first_failure_montage = legacy_verdict
        .as_ref()
        .and_then(|v| v.first_failure.as_ref())
        .map(|f| f.montage_frame);

    // Supplied observations by assembly frame; a supplied entry
    // for a subject replaces the legacy measure at that frame.
    let supplied_by_frame: HashMap<u32, &FilmSubjectFrameObservation> =
        supplied.iter().map(|o| (o.montage.get(), o)).collect();
    // Declared subjects this surface measures itself, per shot:
    // actor groups of exactly the film's stable subject.
    let legacy_subjects: HashMap<String, Vec<String>> = film
        .shots
        .iter()
        .map(|s| {
            (
                s.id.to_string(),
                s.subjects
                    .iter()
                    .filter(|d| d.actors.len() == 1 && d.actors[0] == film.subject.as_str())
                    .map(|d| d.id.clone())
                    .collect(),
            )
        })
        .collect();

    let rules = film.rules.as_ref();
    let mut assess_frames: Vec<SubjectFrameObservation> = Vec::new();
    let mut measured_subjects: std::collections::BTreeSet<String> = Default::default();
    let mut occlusion_totals: u64 = 0;
    let mut at_first_failure: Vec<OcclusionExplanation> = Vec::new();
    let mut dominant_by_pair: HashMap<(String, String), OcclusionExplanation> = HashMap::new();
    let retain_occlusion =
        |occ: OcclusionExplanation,
         totals: &mut u64,
         at_first: &mut Vec<OcclusionExplanation>,
         dominant: &mut HashMap<(String, String), OcclusionExplanation>| {
            *totals += 1;
            if Some(occ.montage_frame) == first_failure_montage {
                at_first.push(occ.clone());
            }
            let key = (occ.shot.clone(), occ.occluded.clone());
            let replace = match dominant.get(&key) {
                None => true,
                Some(best) => {
                    occ.occluded_px > best.occluded_px
                        || (occ.occluded_px == best.occluded_px
                            && occ.montage_frame < best.montage_frame)
                }
            };
            if replace {
                dominant.insert(key, occ);
            }
        };

    // Contact candidates known before the sweep: the overall
    // first failure, every shot start and every reveal start.
    // Priority: first failure beats reveal start beats shot start.
    let mut contact_candidates: HashMap<u32, (u8, &'static str)> = HashMap::new();
    let mut offer_contact = |frame: u32, rank: u8, kind: &'static str| {
        let entry = contact_candidates.entry(frame).or_insert((rank, kind));
        if rank < entry.0 {
            *entry = (rank, kind);
        }
    };
    if let Some(frame) = first_failure_montage {
        offer_contact(frame, 0, "first_failure");
    }
    for shot in &film.shots {
        offer_contact(shot.start, 2, "shot_start");
    }
    if let Some(verdict) = &report.verdict {
        for reveal in &verdict.reveal_starts {
            offer_contact(reveal.montage_frame, 1, "reveal_start");
        }
    }

    let total_frames = film.frames();
    let mut shots_with_first_failure: HashSet<String> = HashSet::new();
    for frame in 0..total_frames {
        let placement = film.locate(frame)?;
        let q = film.query_with_ctx(frame, ctx)?;
        if q.failure.is_some() && shots_with_first_failure.insert(q.shot.to_string()) {
            offer_contact(frame, 0, "first_failure");
        }
        let seconds = film.time_at_frame(u64::from(frame)).to_f64();
        if let Some(occ) = q.measurement.occlusion {
            retain_occlusion(
                OcclusionExplanation {
                    shot: q.shot.to_string(),
                    montage_frame: frame,
                    local_frame: q.local_frame,
                    world_frame: q.world_frame,
                    montage_seconds: seconds,
                    occluded: film.subject.to_string(),
                    occluder: occ.by.to_string(),
                    occluded_px: occ.px,
                    depth_cm: occ.depth_cm,
                    source: "frame_measurement",
                },
                &mut occlusion_totals,
                &mut at_first_failure,
                &mut dominant_by_pair,
            );
        }
        let supplied_here = supplied_by_frame.get(&frame).copied();
        if let Some(supplied_frame) = supplied_here {
            for observation in &supplied_frame.observations {
                measured_subjects.insert(format!("{}:{}", placement.shot.id, observation.subject));
                for share in &observation.occluders {
                    retain_occlusion(
                        OcclusionExplanation {
                            shot: placement.shot.id.to_string(),
                            montage_frame: frame,
                            local_frame: placement.local_frame,
                            world_frame: placement.world_frame,
                            montage_seconds: seconds,
                            occluded: observation.subject.clone(),
                            occluder: share.by.clone(),
                            occluded_px: share.px,
                            depth_cm: share.depth_cm,
                            source: "subject_observation",
                        },
                        &mut occlusion_totals,
                        &mut at_first_failure,
                        &mut dominant_by_pair,
                    );
                }
            }
        }
        if let Some(rules) = rules {
            let mut observations: Vec<SubjectObservation> = Vec::new();
            if let Some(supplied_frame) = supplied_here {
                observations.extend(supplied_frame.observations.iter().cloned());
            }
            if let Some(legacy_ids) = legacy_subjects.get(placement.shot.id.as_str()) {
                for subject_id in legacy_ids {
                    if observations.iter().any(|o| &o.subject == subject_id) {
                        continue;
                    }
                    measured_subjects.insert(format!("{}:{}", placement.shot.id, subject_id));
                    observations.push(SubjectObservation {
                        subject: subject_id.clone(),
                        isolated_px: q.measurement.isolated_px,
                        visible_px: q.measurement.visible_px,
                        clipped: q.measurement.clipped,
                        occluders: q.measurement.occlusion.map_or_else(Vec::new, |occ| {
                            vec![OccluderShare {
                                by: occ.by.to_string(),
                                px: occ.px,
                                depth_cm: occ.depth_cm,
                            }]
                        }),
                    });
                }
            }
            let at = match rules.clock {
                Clock::World => placement.world_frame,
                Clock::Montage => frame,
            };
            assess_frames.push(SubjectFrameObservation {
                shot: placement.shot.id.to_string(),
                at,
                observations,
            });
        } else {
            // Without rules there is nothing to assess, but the
            // measured/unknown accounting stays factual: legacy
            // subjects were still measured on every swept frame.
            if let Some(legacy_ids) = legacy_subjects.get(placement.shot.id.as_str()) {
                for subject_id in legacy_ids {
                    let already = supplied_here.is_some_and(|supplied_frame| {
                        supplied_frame
                            .observations
                            .iter()
                            .any(|o| &o.subject == subject_id)
                    });
                    if !already {
                        measured_subjects.insert(format!("{}:{}", placement.shot.id, subject_id));
                    }
                }
            }
        }
    }

    // SAI-077 evidence, consumed verbatim per shot. The evidence
    // key names the measuring backend, the document revision as
    // asset digest (procedural geometry carries no external
    // asset), the shot's declared camera and the ruling clock.
    let mut evidence: Vec<ShotEvidence> = Vec::new();
    let mut evidence_by_shot: HashMap<String, String> = HashMap::new();
    if let Some(rules) = rules {
        let windows = EvidenceWindows {
            keep_hidden_until: rules.keep_hidden_until,
            max_visible_before_pct: rules.max_visible_before_pct,
            show_from: rules.show_from,
            min_visible_pct: rules.min_visible_pct,
            min_screen_pct: rules.min_screen_pct,
        };
        let clock = match rules.clock {
            Clock::World => EvidenceClock::World,
            Clock::Montage => EvidenceClock::Montage,
        };
        for shot in &film.shots {
            let judged = assess_shot_evidence(
                shot.id.as_str(),
                &shot.subjects,
                &assess_frames,
                &windows,
                &EvidenceKey {
                    backend: "cpu-puerto".to_string(),
                    asset_digest: revision.clone(),
                    camera: format!("{}:camera_end_cm={}", shot.id, shot.camera_end_cm),
                    clock,
                },
            );
            evidence_by_shot.insert(shot.id.to_string(), judged.verdict.name().to_string());
            evidence.push(judged);
        }
    }

    let mut declared_pairs: Vec<String> = Vec::new();
    for shot in &film.shots {
        for declaration in &shot.subjects {
            declared_pairs.push(format!("{}:{}", shot.id, declaration.id));
        }
    }
    declared_pairs.sort();
    let subjects_unknown: Vec<String> = declared_pairs
        .iter()
        .filter(|pair| !measured_subjects.contains(pair.as_str()))
        .cloned()
        .collect();
    let subjects_measured: Vec<String> = declared_pairs
        .iter()
        .filter(|pair| measured_subjects.contains(pair.as_str()))
        .cloned()
        .collect();

    // Occlusions: everything measured at the first-failure frame
    // plus each (shot, occluded) dominant, deduplicated, in frame
    // order, under the cap.
    let mut occlusions: Vec<OcclusionExplanation> = at_first_failure;
    for occ in dominant_by_pair.into_values() {
        if !occlusions.iter().any(|seen| {
            seen.montage_frame == occ.montage_frame
                && seen.occluded == occ.occluded
                && seen.occluder == occ.occluder
                && seen.source == occ.source
        }) {
            occlusions.push(occ);
        }
    }
    occlusions.sort_by(|a, b| {
        (a.montage_frame, &a.occluded, &a.occluder, a.source).cmp(&(
            b.montage_frame,
            &b.occluded,
            &b.occluder,
            b.source,
        ))
    });
    let occlusions_truncated = occlusions.len() > MAX_DIRECTOR_OCCLUSIONS;
    occlusions.truncate(MAX_DIRECTOR_OCCLUSIONS);

    // Contact sheet: priority selection under the cap, rendered
    // in frame order. Each retained frame is queried (charged)
    // and rendered here; no other frames are embedded.
    let contact_sheet_candidates = contact_candidates.len() as u32;
    let mut ranked: Vec<(u8, u32)> = contact_candidates
        .iter()
        .map(|(frame, (rank, _))| (*rank, *frame))
        .collect();
    ranked.sort();
    let contact_sheet_truncated = ranked.len() > MAX_DIRECTOR_CONTACT_FRAMES;
    ranked.truncate(MAX_DIRECTOR_CONTACT_FRAMES);
    let mut selected: Vec<u32> = ranked.iter().map(|(_, frame)| *frame).collect();
    selected.sort_unstable();
    // One top-view window for the whole report (same scale on
    // every frame), from the same layout `view_of` builds with.
    let top_bounds = top_view_bounds(film, Layout::puerto());
    let mut contact_sheet: Vec<ContactFrame> = Vec::with_capacity(selected.len());
    for frame in selected {
        let kind = contact_candidates[&frame].1;
        let q = film.query_with_ctx(frame, ctx)?;
        let view = view_of(film, frame)?;
        let seconds = film.time_at_frame(u64::from(frame)).to_f64();
        let overlay = overlay_text(frame, q.local_frame, q.world_frame, seconds);
        // Synchronized triple of the same frame: camera RGB, plan
        // projection and actor mask, each with the frame/time
        // overlay burned into its bytes before JPEG encoding.
        let mut rgb_buf = render::rgb(&view);
        burn_overlay(&mut rgb_buf, W, H, &format!("{overlay} RGB"));
        let image = STANDARD.encode(jpeg_rgb(&rgb_buf, W, H)?);
        let mut top_buf = top_view_rgb(&view, top_bounds);
        burn_overlay(&mut top_buf, W, H, &format!("{overlay} TOP"));
        let top_view = STANDARD.encode(jpeg_rgb(&top_buf, W, H)?);
        let (mut mask_buf, _, _) = actor_mask_rgb(&view);
        burn_overlay(&mut mask_buf, W, H, &format!("{overlay} MASK"));
        let actor_mask = STANDARD.encode(jpeg_rgb(&mask_buf, W, H)?);
        contact_sheet.push(ContactFrame {
            shot: q.shot.to_string(),
            montage_frame: frame,
            local_frame: q.local_frame,
            world_frame: q.world_frame,
            montage_seconds: seconds,
            kind,
            isolated_px: q.measurement.isolated_px,
            visible_px: q.measurement.visible_px,
            visible_pct: q.measurement.pct().unwrap_or(0.0),
            clipped: q.measurement.clipped,
            reason: q.failure,
            image,
            top_view,
            actor_mask,
            overlay,
        });
    }

    let mut notes: Vec<&'static str> = Vec::new();
    let has_legacy_measured = legacy_subjects.iter().any(|(shot, ids)| {
        ids.iter()
            .any(|id| subjects_measured.contains(&format!("{shot}:{id}")))
    });
    if has_legacy_measured {
        notes.push("legacy_subject_measured_per_frame");
    }
    if !supplied.is_empty() {
        notes.push("supplied_subject_observations_merged");
    }
    if !declared_pairs.is_empty() {
        notes.push("declared_subjects_without_observations_are_unknown");
    }
    if rules.is_none() {
        notes.push("no_rules_declared_subjects_not_assessed");
    }
    notes.push("synchronized_rgb_top_view_actor_mask");
    notes.push("frame_time_overlay_burned_into_images");
    if contact_sheet_truncated {
        notes.push("contact_sheet_truncated_to_cap");
    }
    if occlusions_truncated {
        notes.push("occlusions_truncated_to_cap");
    }

    let shots: Vec<DirectorShot> = film
        .shots
        .iter()
        .zip(&report.shots)
        .map(|(shot, info)| DirectorShot {
            id: shot.id.to_string(),
            start: info.start,
            end: info.end,
            frames: info.frames,
            world_origin: info.world_origin,
            world_end: info.world_end,
            camera_end_cm: info.camera_end_cm,
            time_mapping: info.time_mapping.clone(),
            subjects: shot
                .subjects
                .iter()
                .map(|d: &SubjectDeclaration| DirectorSubject {
                    id: d.id.clone(),
                    actors: d.actors.clone(),
                    constraints_declared: d
                        .constraints
                        .iter()
                        .map(|k| k.name().to_string())
                        .collect(),
                    constraints_effective: effective_constraints(&d.constraints),
                })
                .collect(),
            evidence_verdict: evidence_by_shot.get(shot.id.as_str()).cloned(),
        })
        .collect();

    let contact_frames_included = contact_sheet.len() as u32;
    let occlusions_included = occlusions.len() as u32;
    Ok(DirectorReport {
        schema: "saiakera.director.v1",
        film: film.film.to_string(),
        revision,
        fps: report.fps,
        frame_rate: report.frame_rate,
        frames: report.frames,
        duration: report.duration,
        rules: film.rules.clone(),
        first_failure: legacy_verdict
            .as_ref()
            .and_then(|v| v.first_failure.clone()),
        legacy_verdict,
        evidence,
        shots,
        occlusions,
        contact_sheet,
        scope: DirectorScope {
            measured_frames: total_frames,
            charged_frames: ctx.used().saturating_sub(charged_before),
            charge_limit: ctx.limit(),
            subjects_measured,
            subjects_unknown,
            contact_sheet_candidates,
            contact_frames_included,
            contact_sheet_truncated,
            occlusion_candidates: occlusion_totals,
            occlusions_included,
            occlusions_truncated,
            top_view_bounds: top_bounds,
            notes,
        },
        build: build_provenance(),
    })
}

/// Builds the Director View with an unlimited operation context,
/// like the other plain lab entry points.
pub fn director_report(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
) -> Result<DirectorReport, Box<dyn Error>> {
    director_report_with_ctx(film, supplied, &OperationContext::unlimited())
}

/// Builds a Director View over two takes: both films' evidence
/// plus the existing affected-shot comparison (`compare_films`),
/// with comparison sample images stripped for the size cap.
pub fn director_compare_report_with_ctx(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    ctx: &OperationContext,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    let before_report = director_report_with_ctx(before, supplied_before, ctx)?;
    let after_report = director_report_with_ctx(after, supplied_after, ctx)?;
    let mut compare = compare_films(before, after)?;
    for sample in &mut compare.samples {
        sample.image.clear();
    }
    Ok(DirectorCompareReport {
        schema: "saiakera.director-compare.v1",
        before: Box::new(before_report),
        after: Box::new(after_report),
        compare,
        compare_sample_images_included: false,
    })
}

/// Builds a Director View over two takes with an unlimited context.
pub fn director_compare_report(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    director_compare_report_with_ctx(
        before,
        after,
        supplied_before,
        supplied_after,
        &OperationContext::unlimited(),
    )
}

fn check_director_payload_size(data: &serde_json::Value) -> Result<(), Box<dyn Error>> {
    let bytes = serde_json::to_vec(data)?.len();
    if bytes > MAX_DIRECTOR_REPORT_BYTES {
        return Err(format!(
            "Director View payload of {bytes} bytes exceeds the cap of {MAX_DIRECTOR_REPORT_BYTES} bytes"
        )
        .into());
    }
    Ok(())
}

/// Writes the Director View of a film to a new destination and
/// returns the computed report.
pub fn write_director_with_ctx(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    path: &str,
    ctx: &OperationContext,
) -> Result<DirectorReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let report = director_report_with_ctx(film, supplied, ctx)?;
    let data = json!({"director": report});
    check_director_payload_size(&data)?;
    write_payload_html(&data, path)?;
    Ok(report)
}

/// Writes the Director View of a film to a new destination.
pub fn write_director(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    path: &str,
) -> Result<DirectorReport, Box<dyn Error>> {
    write_director_with_ctx(film, supplied, path, &OperationContext::unlimited())
}

/// Writes a two-take Director View to a new destination and
/// returns the computed report.
pub fn write_director_compare_with_ctx(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    path: &str,
    ctx: &OperationContext,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let report =
        director_compare_report_with_ctx(before, after, supplied_before, supplied_after, ctx)?;
    let data = json!({"director_compare": report});
    check_director_payload_size(&data)?;
    write_payload_html(&data, path)?;
    Ok(report)
}

/// Arguments of the Director View: one film, or `--compare` with two.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectorOptions {
    pub compare: bool,
    pub films: Vec<String>,
    pub out: String,
}

/// Reads the arguments: `[--director] FILM REPORT.html` or
/// `[--director] --compare BEFORE.json AFTER.json REPORT.html`.
pub fn parse_director(args: &[String]) -> Result<DirectorOptions, Box<dyn Error>> {
    let mut rest = args.iter();
    if rest.next().is_none_or(|first| first != "--director") {
        // Tolerate being called without the leading flag: re-read.
        rest = args.iter();
    }
    let mut compare = false;
    let mut positional: Vec<String> = Vec::new();
    for arg in rest {
        if arg == "--director" {
            continue;
        }
        if arg == "--compare" && positional.is_empty() && !compare {
            compare = true;
            continue;
        }
        if arg.starts_with("--") {
            return Err(format!("Unrecognized option: {arg}").into());
        }
        positional.push(arg.clone());
    }
    let expected = if compare { 3 } else { 2 };
    if positional.len() != expected {
        return Err(
            "Usage: lab --director FILM REPORT.html | lab --director --compare BEFORE.json AFTER.json REPORT.html"
                .into(),
        );
    }
    let out = positional.pop().expect("checked length");
    Ok(DirectorOptions {
        compare,
        films: positional,
        out,
    })
}

/// Loads the film(s) from disk, writes the Director View sheet
/// under the default operation budget and returns its JSON report.
pub fn run_director(opts: &DirectorOptions) -> Result<serde_json::Value, Box<dyn Error>> {
    let ctx = OperationContext::with_default_budget();
    if opts.compare {
        let before = film::load(&opts.films[0])?;
        let after = film::load(&opts.films[1])?;
        let report = write_director_compare_with_ctx(&before, &after, &[], &[], &opts.out, &ctx)?;
        Ok(json!(report))
    } else {
        let film = film::load(&opts.films[0])?;
        let report = write_director_with_ctx(&film, &[], &opts.out, &ctx)?;
        Ok(json!(report))
    }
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

    // -----------------------------------------------------------------
    // Director View (SAI-079)
    // -----------------------------------------------------------------

    fn director_declaration(
        id: &str,
        actors: &[&str],
        constraints: &[ConstraintKind],
    ) -> SubjectDeclaration {
        SubjectDeclaration {
            id: id.into(),
            actors: actors.iter().map(|a| a.to_string()).collect(),
            constraints: constraints.to_vec(),
        }
    }

    fn subject_evidence<'a>(
        report: &'a DirectorReport,
        shot: &str,
        subject: &str,
    ) -> &'a crate::planner::evidence::SubjectVerdict {
        report
            .evidence
            .iter()
            .find(|e| e.shot == shot)
            .unwrap_or_else(|| panic!("evidence for shot {shot}"))
            .subjects
            .iter()
            .find(|s| s.subject == subject)
            .unwrap_or_else(|| panic!("subject {subject} judged in {shot}"))
    }

    #[test]
    fn sai079_director_shows_subjects_verdicts_first_failure_and_occlusion() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration("probe", &["probe"], &[])];
        let report = director_report(&film, &[]).unwrap();
        assert_eq!(report.schema, "saiakera.director.v1");
        assert_eq!(report.film, "abc-022");
        // First failure localization (legacy evaluated verdict).
        let first = report.first_failure.as_ref().expect("first failure");
        assert_eq!(first.montage_frame, 102);
        assert_eq!(first.shot, "B");
        assert_eq!(first.local_frame, 42);
        assert_eq!(first.world_frame, 72);
        assert_eq!(first.reason, "occluded");
        // SAI-077 verdicts consumed verbatim: B's probe subject
        // fails its reveal-visibility cell at world frame 72
        // (the ruling clock), while hidden framing stays visible.
        let b = subject_evidence(&report, "B", "probe");
        assert_eq!(b.verdict.name(), "fail");
        let reveal = b
            .cells
            .iter()
            .find(|c| c.constraint.name() == "reveal_visibility")
            .unwrap();
        assert!(reveal.applicable);
        assert_eq!(reveal.verdict.name(), "fail");
        assert_eq!(reveal.first_failure_frame, Some(72));
        assert_eq!(reveal.reason, Some("occluded"));
        let shot_b = report.shots.iter().find(|s| s.id == "B").unwrap();
        assert_eq!(shot_b.evidence_verdict.as_deref(), Some("fail"));
        assert_eq!(shot_b.subjects.len(), 1);
        assert_eq!(shot_b.subjects[0].id, "probe");
        assert_eq!(shot_b.subjects[0].constraints_declared.len(), 0);
        assert_eq!(shot_b.subjects[0].constraints_effective.len(), 4);
        // Occlusion explanation names occluder and occluded from
        // the frame measure at the first failure.
        let occ = report
            .occlusions
            .iter()
            .find(|o| o.montage_frame == 102)
            .expect("occlusion at the first failure");
        assert_eq!(occ.occluder, "pier");
        assert_eq!(occ.occluded, "probe");
        assert_eq!(occ.shot, "B");
        assert!(occ.occluded_px > 0);
        assert_eq!(occ.source, "frame_measurement");
        assert!(
            report
                .scope
                .subjects_measured
                .contains(&"B:probe".to_string())
        );
        assert!(report.scope.subjects_unknown.is_empty());
        // Exactly one first-failure still per failing shot.
        let first_failure_frames: Vec<u32> = report
            .contact_sheet
            .iter()
            .filter(|c| c.kind == "first_failure")
            .map(|c| c.montage_frame)
            .collect();
        assert_eq!(first_failure_frames, [102, 132]);
        assert!(
            report
                .scope
                .notes
                .contains(&"legacy_subject_measured_per_frame")
        );

        // The written sheet carries the same claims.
        let dir = temp_dir("sai079-basic");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("director.html");
        write_director(&film, &[], &out.to_string_lossy()).unwrap();
        let html = std::fs::read_to_string(&out).unwrap();
        assert!(html.contains("Director View"), "director chrome");
        assert!(html.contains("renderDirectorInto"), "director renderer");
        assert!(html.contains("\"schema\":\"saiakera.director.v1\""));
        assert!(html.contains("\"occluder\":\"pier\""));
        assert!(html.contains("\"occluded\":\"probe\""));
        assert!(html.contains("\"montage_frame\":102"));
        assert!(html.contains("\"first_failure_frame\":72"));
        assert!(html.contains("\"verdict\":\"fail\""));
        assert!(html.contains(&report.revision));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai079_director_unknown_and_inapplicable_are_never_pass() {
        let mut film = abc_film(400);
        // Shot A (world 0..60, reveal starts at world 72): a
        // reveal-only cast subject never applies; a full-rule
        // ghost subject has applicable frames but no observation.
        film.shots[0].subjects = vec![
            director_declaration(
                "cast",
                &["hero", "partner"],
                &[ConstraintKind::RevealVisibility],
            ),
            director_declaration("ghost", &["hero"], &[]),
        ];
        let report = director_report(&film, &[]).unwrap();
        let cast = subject_evidence(&report, "A", "cast");
        assert_eq!(cast.verdict.name(), "inapplicable");
        let reveal = cast
            .cells
            .iter()
            .find(|c| c.constraint.name() == "reveal_visibility")
            .unwrap();
        assert!(!reveal.applicable);
        assert_eq!(reveal.applicability_reason, "outside_window");
        assert_eq!(reveal.verdict.name(), "inapplicable");
        let hidden_kind = cast
            .cells
            .iter()
            .find(|c| c.constraint.name() == "hidden_visibility")
            .unwrap();
        assert_eq!(hidden_kind.applicability_reason, "not_declared_for_subject");
        let ghost = subject_evidence(&report, "A", "ghost");
        assert_eq!(ghost.verdict.name(), "unknown");
        let shot_a = report.evidence.iter().find(|e| e.shot == "A").unwrap();
        assert_eq!(shot_a.verdict.name(), "unknown");
        assert!(!shot_a.passed());
        assert_eq!(
            report.scope.subjects_unknown,
            ["A:cast".to_string(), "A:ghost".to_string()]
        );
        assert!(report.scope.subjects_measured.is_empty());
    }

    #[test]
    fn sai079_director_supplied_observations_name_their_occluder() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration(
            "cast",
            &["hero", "partner"],
            &[ConstraintKind::RevealVisibility],
        )];
        // Real measured shape over a resolved assembly is the
        // caller's supply; here the SAI-077 boundary value at the
        // reveal frame (montage 102 = world 72 in shot B).
        let supplied = vec![FilmSubjectFrameObservation {
            montage: crate::film::MontageFrame(102),
            shot: "B".into(),
            local: crate::film::LocalFrame(42),
            world: crate::film::WorldFrame(72),
            observations: vec![SubjectObservation {
                subject: "cast".into(),
                isolated_px: 10_000,
                visible_px: 1_000,
                clipped: false,
                occluders: vec![OccluderShare {
                    by: "pillar-1".into(),
                    px: 9_000,
                    depth_cm: 250,
                }],
            }],
        }];
        let report = director_report(&film, &supplied).unwrap();
        let cast = subject_evidence(&report, "B", "cast");
        assert_eq!(cast.verdict.name(), "fail");
        let occ = report
            .occlusions
            .iter()
            .find(|o| o.occluded == "cast")
            .expect("supplied occlusion retained");
        assert_eq!(occ.occluder, "pillar-1");
        assert_eq!(occ.occluded_px, 9_000);
        assert_eq!(occ.depth_cm, 250);
        assert_eq!(occ.montage_frame, 102);
        assert_eq!(occ.source, "subject_observation");
        assert!(
            report
                .scope
                .subjects_measured
                .contains(&"B:cast".to_string())
        );
        assert!(
            report
                .scope
                .notes
                .contains(&"supplied_subject_observations_merged")
        );
    }

    #[test]
    fn sai079_director_compare_reuses_affected_semantics() {
        let before = abc_film(400);
        let after = abc_film(500);
        let report = director_compare_report(&before, &after, &[], &[]).unwrap();
        assert_eq!(report.schema, "saiakera.director-compare.v1");
        assert_eq!(report.compare.affected_shots, ["B"]);
        assert_eq!(
            report.compare.affected_cuts,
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
        // Each take keeps its own first failure.
        assert_eq!(
            report.before.first_failure.as_ref().unwrap().montage_frame,
            102
        );
        assert_eq!(
            report.after.first_failure.as_ref().unwrap().montage_frame,
            132
        );
        // Sample images stay out of this payload (size cap); the
        // measures and deltas remain.
        assert!(!report.compare_sample_images_included);
        assert!(!report.compare.samples.is_empty());
        assert!(report.compare.samples.iter().all(|s| s.image.is_empty()));

        let dir = temp_dir("sai079-compare");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("director-compare.html");
        write_director_compare_with_ctx(
            &before,
            &after,
            &[],
            &[],
            &out.to_string_lossy(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let html = std::fs::read_to_string(&out).unwrap();
        assert!(html.contains("take comparison"));
        assert!(html.contains("\"affected_shots\":[\"B\"]"));
        assert!(html.contains("\"from\":\"B\",\"to\":\"C\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai079_director_legacy_documents_without_subjects_or_rules() {
        // Rules present, no declared subjects: SAI-077 shots are
        // inapplicable, the legacy verdict still evaluates.
        let film = abc_film(400);
        let report = director_report(&film, &[]).unwrap();
        assert!(report.legacy_verdict.is_some());
        assert_eq!(report.first_failure.as_ref().unwrap().montage_frame, 102);
        assert_eq!(report.evidence.len(), 3);
        for shot in &report.evidence {
            assert_eq!(shot.verdict.name(), "inapplicable", "{}", shot.shot);
            assert!(shot.subjects.is_empty());
            assert!(!shot.passed());
        }
        assert!(report.shots.iter().all(|s| s.subjects.is_empty()));

        // No rules at all: nothing is assessed, nothing passes.
        let mut bare = abc_film(400);
        bare.rules = None;
        let bare_report = director_report(&bare, &[]).unwrap();
        assert!(bare_report.legacy_verdict.is_none());
        assert!(bare_report.first_failure.is_none());
        assert!(bare_report.evidence.is_empty());
        assert!(
            bare_report
                .scope
                .notes
                .contains(&"no_rules_declared_subjects_not_assessed")
        );
        let value = serde_json::to_value(&bare_report).unwrap();
        assert!(value["legacy_verdict"].is_null() || value.get("legacy_verdict").is_none());
        assert_eq!(value["evidence"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn sai079_director_determinism_bounds_and_budget() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration("probe", &["probe"], &[])];
        let dir = temp_dir("sai079-bounds");
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("one.html");
        let second = dir.join("two.html");
        write_director(&film, &[], &first.to_string_lossy()).unwrap();
        write_director(&film, &[], &second.to_string_lossy()).unwrap();
        let bytes_one = std::fs::read(&first).unwrap();
        let bytes_two = std::fs::read(&second).unwrap();
        assert_eq!(bytes_one, bytes_two, "same inputs, byte-identical report");
        let html = String::from_utf8(bytes_one).unwrap();
        let report = director_report(&film, &[]).unwrap();
        assert!(report.contact_sheet.len() <= MAX_DIRECTOR_CONTACT_FRAMES);
        assert!(report.occlusions.len() <= MAX_DIRECTOR_OCCLUSIONS);
        assert_eq!(
            report.scope.contact_frames_included as usize,
            report.contact_sheet.len()
        );
        // Embedded images are exactly the synchronized triple of
        // each contact frame: no unbounded per-frame imagery like
        // the rehearsal sheet.
        for key in ["\"image\":\"", "\"top_view\":\"", "\"actor_mask\":\""] {
            let embedded = html.matches(key).count();
            assert_eq!(embedded, report.contact_sheet.len(), "{key}");
            assert!(embedded <= MAX_DIRECTOR_CONTACT_FRAMES, "{key}");
        }
        for frame in &report.contact_sheet {
            assert!(!frame.image.is_empty());
            assert!(!frame.top_view.is_empty());
            assert!(!frame.actor_mask.is_empty());
            assert!(
                frame
                    .overlay
                    .starts_with(&format!("F{} ", frame.montage_frame)),
                "{}",
                frame.overlay
            );
        }
        assert!(html.len() < MAX_DIRECTOR_REPORT_BYTES);
        // Occupied destination stays intact.
        let err = write_director(&film, &[], &first.to_string_lossy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(std::fs::read(&first).unwrap().len(), html.len());

        // Sampling charges the shared budget: a tiny budget
        // aborts mid-report and certifies nothing.
        let ctx = OperationContext::new(10);
        assert!(director_report_with_ctx(&film, &[], &ctx).is_err());
        assert_eq!(ctx.used(), 10);

        // The CLI argument form parses both shapes.
        let opts =
            parse_director(&["--director".into(), "film.json".into(), "out.html".into()]).unwrap();
        assert!(!opts.compare);
        assert_eq!(opts.films, ["film.json"]);
        let opts = parse_director(&[
            "--director".into(),
            "--compare".into(),
            "a.json".into(),
            "b.json".into(),
            "out.html".into(),
        ])
        .unwrap();
        assert!(opts.compare);
        assert_eq!(opts.films, ["a.json", "b.json"]);
        assert!(parse_director(&["--director".into(), "only.json".into()]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai079_director_contact_sheet_caps_and_declares_truncation() {
        // Forty shots: shot starts alone exceed the contact cap.
        let shots: Vec<Shot> = (0..40u32)
            .map(|i| Shot {
                id: format!("S{i:02}").into(),
                start: i * 10,
                end: (i + 1) * 10,
                world_origin: i * 10,
                camera_end_cm: 200,
                subjects: Vec::new(),
                time_mapping: None,
            })
            .collect();
        let mut film = abc_film(400);
        film.film = "many-shots".into();
        film.shots = shots;
        let report = director_report(&film, &[]).unwrap();
        assert_eq!(report.contact_sheet.len(), MAX_DIRECTOR_CONTACT_FRAMES);
        assert!(report.scope.contact_sheet_truncated);
        assert!(report.scope.contact_sheet_candidates > MAX_DIRECTOR_CONTACT_FRAMES as u32);
        assert!(
            report
                .scope
                .notes
                .contains(&"contact_sheet_truncated_to_cap")
        );
        assert!(report.occlusions.len() <= MAX_DIRECTOR_OCCLUSIONS);
        // Size at the caps: the serialized payload of a full sheet
        // (32 frames x 3 synchronized views) stays under the cap.
        let payload = serde_json::to_vec(&json!({"director": report})).unwrap();
        println!(
            "SAI-079 caps payload={} bytes (cap {})",
            payload.len(),
            MAX_DIRECTOR_REPORT_BYTES
        );
        assert!(payload.len() < MAX_DIRECTOR_REPORT_BYTES);
        // Two-take worst case at the same caps: the compare
        // payload (two full triples plus the imageless comparison)
        // is what sizes MAX_DIRECTOR_REPORT_BYTES.
        let mut other = film.clone();
        other.film = "many-shots-b".into();
        for shot in &mut other.shots {
            shot.camera_end_cm = 300;
        }
        let compare = director_compare_report(&film, &other, &[], &[]).unwrap();
        let compare_payload = serde_json::to_vec(&json!({"director_compare": compare})).unwrap();
        println!(
            "SAI-079 caps compare payload={} bytes (cap {})",
            compare_payload.len(),
            MAX_DIRECTOR_REPORT_BYTES
        );
        assert!(compare_payload.len() < MAX_DIRECTOR_REPORT_BYTES);
    }

    #[test]
    fn sai079_synchronized_views_share_one_frame_with_burned_overlay() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration("probe", &["probe"], &[])];
        let report = director_report(&film, &[]).unwrap();
        assert!(
            report
                .scope
                .notes
                .contains(&"synchronized_rgb_top_view_actor_mask")
        );
        assert!(
            report
                .scope
                .notes
                .contains(&"frame_time_overlay_burned_into_images")
        );
        // One declared top-view window contains the layout and the
        // camera travel of every shot.
        let b = report.scope.top_view_bounds;
        let layout = Layout::puerto();
        assert!(b[0] <= layout.pier_lo.x as f64 && b[1] >= layout.pier_hi.x as f64);
        assert!(b[2] <= layout.drone.z as f64 - layout.radius as f64);
        assert!(b[1] >= 4.0_f64 + 1.0, "B camera end 400 cm inside: {b:?}");

        let frame = report
            .contact_sheet
            .iter()
            .find(|c| c.montage_frame == 102)
            .expect("first-failure contact frame");
        assert_eq!(frame.shot, "B");
        assert_eq!(frame.overlay, "F102 L42 W72 4.25S");
        assert!(!frame.image.is_empty());
        assert!(!frame.top_view.is_empty());
        assert!(!frame.actor_mask.is_empty());
        assert_ne!(frame.image, frame.top_view);
        assert_ne!(frame.image, frame.actor_mask);
        assert_ne!(frame.top_view, frame.actor_mask);

        // The same measured view feeds all three payload images,
        // byte for byte: each is its producer buffer with the same
        // overlay prefix burned in before JPEG encoding.
        let view = view_of(&film, 102).unwrap();
        let q = film.query(102).unwrap();
        let mut rgb_buf = render::rgb(&view);
        burn_overlay(&mut rgb_buf, W, H, "F102 L42 W72 4.25S RGB");
        assert_eq!(
            frame.image,
            STANDARD.encode(jpeg_rgb(&rgb_buf, W, H).unwrap()),
            "RGB payload is the burned camera still of F102"
        );
        let mut top_buf = top_view_rgb(&view, b);
        burn_overlay(&mut top_buf, W, H, "F102 L42 W72 4.25S TOP");
        assert_eq!(
            frame.top_view,
            STANDARD.encode(jpeg_rgb(&top_buf, W, H).unwrap()),
            "top-view payload is the burned plan of F102"
        );
        let (mut mask_buf, visible, covered) = actor_mask_rgb(&view);
        burn_overlay(&mut mask_buf, W, H, "F102 L42 W72 4.25S MASK");
        assert_eq!(
            frame.actor_mask,
            STANDARD.encode(jpeg_rgb(&mask_buf, W, H).unwrap()),
            "mask payload is the burned actor mask of F102"
        );
        // The mask counts are the measure's counts (the covering
        // pier hides most of the subject at F102).
        assert_eq!(visible, q.measurement.visible_px);
        assert_eq!(visible + covered, q.measurement.isolated_px);
        assert!(covered > 0, "F102 is occluded by the pier");
        assert!(visible < q.measurement.isolated_px);
        // The burned RGB differs from the plain legacy still and
        // carries the overlay bar with legible white glyphs.
        assert_ne!(
            frame.image,
            STANDARD.encode(render::jpeg(&view).unwrap()),
            "overlay is burned into the RGB bytes, not only captioned"
        );
        let plain = render::rgb(&view);
        assert_ne!(rgb_buf, plain);
        // Overlay ink and bar are exact colors of the burned
        // buffer (the scenic still has neither), and the plain
        // buffer has none of the ink.
        let ink = [245u8, 245, 245];
        let bar = [12u8, 12, 14];
        let ink_count = |buf: &[u8]| buf.as_chunks::<3>().0.iter().filter(|p| **p == ink).count();
        assert!(ink_count(&rgb_buf) > 50, "overlay glyphs present");
        assert!(
            ink_count(&rgb_buf) > ink_count(&plain) + 50,
            "burning adds the overlay glyphs"
        );
        assert!(
            rgb_buf.as_chunks::<3>().0.iter().filter(|p| **p == bar).count() > 1_000,
            "overlay bar present"
        );
        // Burning is deterministic.
        let mut again = plain.clone();
        burn_overlay(&mut again, W, H, "F102 L42 W72 4.25S RGB");
        assert_eq!(again, rgb_buf);
        // The top view draws the subject disc and the pier footprint.
        let top_plain = top_view_rgb(&view, b);
        let orange = top_plain
            .as_chunks::<3>().0.iter()
            .filter(|p| p[0] > 200 && (80..=180).contains(&p[1]) && p[2] < 120)
            .count();
        assert!(orange > 100, "subject disc drawn: {orange}");
        let pier = top_plain
            .as_chunks::<3>().0.iter()
            .filter(|p| **p == MASK_PIER)
            .count()
            + top_plain
                .as_chunks::<3>().0.iter()
                .filter(|p| **p == [96, 120, 136])
                .count();
        assert!(pier > 100, "pier footprint drawn: {pier}");

        // The written sheet shows the synchronized triple and the
        // burned overlay text in its payload.
        let dir = temp_dir("sai079-sync");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("director.html");
        write_director(&film, &[], &out.to_string_lossy()).unwrap();
        let html = std::fs::read_to_string(&out).unwrap();
        assert!(html.contains("Synchronized views of the same montage frame"));
        assert!(html.contains("'TOP VIEW'"));
        assert!(html.contains("'ACTOR MASK'"));
        assert!(html.contains("burned into every image"));
        assert!(html.contains("\"overlay\":\"F102 L42 W72 4.25S\""));
        assert!(html.contains("\"top_view_bounds\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
