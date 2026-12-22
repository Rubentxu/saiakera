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
use crate::modules::transforms::Affine3;
use crate::motion::bake::{DeterminismClass, MotionTrack, TrackSourceKind};
use crate::motion::contact::{
    Collider, ColliderKind, ContactOptions, PairState, find_contacts_with_context, ground_query,
};
use crate::motion::ik::{IkCause, IkSolution};
use crate::motion::rig::{JointKind, Rig};
use crate::motion::transition::{Ownership, ResidualReport};
use crate::operation::OperationContext;
use crate::planner::evidence::{
    ConstraintKind, EvidenceClock, EvidenceKey, EvidenceOrigin, EvidenceWindows, OccluderShare,
    ShotEvidence, SubjectDeclaration, SubjectFrameObservation, SubjectObservation,
    UNKNOWN_OBSERVATION_SUBJECT, assess_shot_evidence, validate_observation_counts,
};
use crate::planner::measure_cache::{self, MEASURE_EVALUATOR_VERSION};
use crate::planner::{
    Brief, BuildProvenance, CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict,
    Evaluation, Measurement, Patch, RENDERER_SEMANTIC_VERSION, assess_cut, build_provenance,
    measure_view, render_fingerprint_for,
};
use crate::render;
use crate::scene::{H, Layout, Meter, Surface, View, W};

use base64::{Engine, engine::general_purpose::STANDARD};
use glam::Vec3;
use jpeg_encoder::{ColorType, Encoder};

use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
            p.local_frame,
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
/// three synchronized views each — as measured by the caps tests
/// (film-only single-take payload at the caps: 2,513,181 bytes;
/// film-only two-take compare payload: 5,144,957 bytes; with
/// SAI-092 motion diagnostics on both takes at the motion caps:
/// 2,581,340 and 5,277,287 bytes respectively); the bound stays
/// structural (caps × views × takes), never film-length dependent.
pub const MAX_DIRECTOR_REPORT_BYTES: usize = 8 * 1024 * 1024;
/// Maximum retained motion-diagnostic samples in a Director View
/// (SAI-092): contact-aligned samples first, then transition
/// boundary samples, then the track endpoints. Structural, never
/// film- or track-length dependent.
pub const MAX_DIRECTOR_MOTION_SAMPLES: usize = 32;
/// Maximum declared bones (or per-sample bone entries) retained
/// from a supplied rig or track, mirroring the SAI-085 rig cap.
pub const MAX_DIRECTOR_MOTION_BONES: usize = 64;
/// Maximum collider templates retained from a supplied input.
pub const MAX_DIRECTOR_MOTION_COLLIDERS: usize = 32;
/// Maximum measured pair contacts retained per motion sample.
pub const MAX_DIRECTOR_MOTION_PAIR_CONTACTS: usize = 16;
/// Maximum transition residual records retained from a supplied
/// residual report, mirroring the SAI-090 interval cap.
pub const MAX_DIRECTOR_MOTION_RESIDUALS: usize = 64;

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
    top_view_rgb_with_motion(view, bounds, None)
}

/// [`top_view_rgb`] with the SAI-092 motion overlay of one
/// resolved sample drawn in plan: bone segments (pale green)
/// between parent and child body origins, collider proxies
/// (pink: sphere discs, capsule segments, box footprints) and
/// measured contact points (red, white core). Positions outside
/// the window clip at the canvas edge, as every other element;
/// the motion scope declares when that happens.
fn top_view_rgb_with_motion(
    view: &View,
    bounds: [f64; 4],
    motion: Option<&MotionSampleDiagnostics>,
) -> Vec<u8> {
    const BG: [u8; 3] = [18, 26, 32];
    const PIER: [u8; 3] = [96, 120, 136];
    const PIER_EDGE: [u8; 3] = [150, 175, 190];
    const SUBJECT: [u8; 3] = [252, 140, 60];
    const SUBJECT_CORE: [u8; 3] = [255, 240, 220];
    const LOS: [u8; 3] = [255, 214, 120];
    const EYE: [u8; 3] = [245, 245, 245];
    const MOTION_BONE: [u8; 3] = [150, 255, 170];
    const MOTION_COLLIDER: [u8; 3] = [255, 110, 205];
    const MOTION_CONTACT: [u8; 3] = [255, 64, 54];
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
    // SAI-092 motion overlay of the aligned resolved sample, in
    // plan: bones, collider proxies and measured contact points.
    if let Some(sample) = motion {
        let draw_segment = |buf: &mut Vec<u8>, a: [f32; 3], b: [f32; 3], color: [u8; 3]| {
            let (ax, ay) = at(f64::from(a[0]), f64::from(a[2]));
            let (bx, by) = at(f64::from(b[0]), f64::from(b[2]));
            let steps = ((bx - ax).abs()).max((by - ay).abs()).max(1);
            for i in 0..=steps {
                let x = ax + (bx - ax) * i / steps;
                let y = ay + (by - ay) * i / steps;
                put_px(buf, W, H, x, y, color);
                put_px(buf, W, H, x + 1, y, color);
            }
        };
        let by_id: HashMap<&str, [f32; 3]> = sample
            .bones
            .iter()
            .map(|b| (b.id.as_str(), b.translation_m))
            .collect();
        for bone in &sample.bones {
            if let Some(parent) = &bone.parent
                && let Some(parent_pos) = by_id.get(parent.as_str())
            {
                draw_segment(&mut buf, *parent_pos, bone.translation_m, MOTION_BONE);
            }
        }
        // Contact points first, collider outlines after: a
        // contact block centered on a small proxy would
        // otherwise paint over its whole outline.
        let contact_point = |buf: &mut Vec<u8>, x_m: f32, z_m: f32| {
            let (cx, cy) = at(f64::from(x_m), f64::from(z_m));
            for dy in -2..=2 {
                for dx in -2..=2 {
                    put_px(buf, W, H, cx + dx, cy + dy, MOTION_CONTACT);
                }
            }
            put_px(buf, W, H, cx, cy, EYE);
        };
        for ground in &sample.ground_contacts {
            contact_point(&mut buf, ground.point_m[0], ground.point_m[2]);
        }
        for pair in &sample.pair_contacts {
            contact_point(
                &mut buf,
                (pair.point_a_m[0] + pair.point_b_m[0]) * 0.5,
                (pair.point_a_m[2] + pair.point_b_m[2]) * 0.5,
            );
        }
        for collider in &sample.colliders {
            if let Some([a, b]) = collider.segment_m {
                draw_segment(&mut buf, a, b, MOTION_COLLIDER);
            }
            if let Some(corners) = &collider.plan_corners_m {
                for pair in corners.windows(2) {
                    draw_segment(
                        &mut buf,
                        [pair[0][0], 0.0, pair[0][1]],
                        [pair[1][0], 0.0, pair[1][1]],
                        MOTION_COLLIDER,
                    );
                }
                if let (Some(first), Some(last)) = (corners.first(), corners.last())
                    && corners.len() > 2
                {
                    draw_segment(
                        &mut buf,
                        [last[0], 0.0, last[1]],
                        [first[0], 0.0, first[1]],
                        MOTION_COLLIDER,
                    );
                }
            }
            if let Some(radius) = collider.radius_m {
                let (cx, cy) = at(
                    f64::from(collider.center_m[0]),
                    f64::from(collider.center_m[2]),
                );
                let r = f64::from(radius) * scale;
                let ri = r.ceil() as i32;
                for y in cy - ri..=cy + ri {
                    for x in cx - ri..=cx + ri {
                        let d2 =
                            (x - cx) as f64 * (x - cx) as f64 + (y - cy) as f64 * (y - cy) as f64;
                        let edge = (d2 - r * r).abs() <= r.max(1.0) * 1.5;
                        if edge {
                            put_px(&mut buf, W, H, x, y, MOTION_COLLIDER);
                        }
                    }
                }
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
    /// SAI-092: track sample index aligned with this frame's
    /// world frame (`world_frame − track.world_origin`, when
    /// the track holds that world frame and the sample was
    /// retained), whose bones, collider proxies and measured
    /// contact points are drawn in the top view. `null` means
    /// no motion sample covers this frame; nothing is drawn
    /// instead of fabricating one.
    pub motion_sample_index: Option<u64>,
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
    /// Declared subjects measured from caller-supplied
    /// observations at least once, as `shot:subject`, sorted
    /// (SAI-121). Supplied provenance is recorded here and in
    /// each shot evidence key; it is never relabelled as the
    /// built-in renderer.
    pub subjects_measured_supplied: Vec<String>,
    /// Declared subjects this surface measured itself at least
    /// once, as `shot:subject`, sorted (SAI-121). A subject
    /// measured from both origins on different frames appears
    /// in both lists; their union is `subjects_measured`.
    pub subjects_measured_internal: Vec<String>,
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

/// Provenance label of a value measured by a SAI-087/089/090
/// query or read from a sealed track sample. Never used for
/// the center of mass, which is always [`MOTION_ESTIMATED`].
pub const MOTION_MEASURED: &str = "measured";
/// Provenance label of a computed estimate (SAI-092 center of
/// mass). An estimate is never relabelled as a measurement.
pub const MOTION_ESTIMATED: &str = "estimated";
/// Provenance label of caller-declared data (track header,
/// rig bones and joint limits) shown verbatim, not measured.
pub const MOTION_DECLARED: &str = "declared";
/// Method of the estimated center of mass: caller-supplied
/// masses (kg, per body id) weighted over the resolved track
/// body origins of the sample. `MotionTrack` samples carry
/// no mass or density surface, so the masses are the
/// caller's declared input, named here rather than assumed.
pub const MOTION_COM_METHOD: &str = "mass_weighted_track_body_origins_caller_masses";

/// One resolved collider proxy bound rigidly to a track body,
/// consumed by the SAI-092 motion diagnostics. The template
/// collider is placed as the proxy at the body's pose in
/// track sample 0; for every later retained sample the lab
/// applies the body's rigid delta between its sample-0 and
/// sample-n resolved affines (pure reading of stored
/// samples, never a physics or FK step) and measures the
/// placed proxies with SAI-087 queries.
#[derive(Clone, Debug)]
pub struct MotionColliderTemplate {
    /// Track body this proxy follows rigidly.
    pub body: String,
    /// Proxy as placed at that body's sample-0 pose.
    pub collider: Collider,
}

impl MotionColliderTemplate {
    /// Binds `collider` (placed at `body`'s sample-0 pose) to
    /// `body`.
    pub fn new(body: impl Into<String>, collider: Collider) -> Self {
        Self {
            body: body.into(),
            collider,
        }
    }
}

/// Resolved inputs of the SAI-092 motion diagnostics, all
/// borrowed: the lab steps no physics and evaluates no FK
/// beyond reading these resolved values. Every field is
/// optional; an absent producer is declared `not_run` in the
/// sheet semantics, never replaced by fabricated data.
#[derive(Clone, Copy, Debug, Default)]
pub struct MotionDiagnosticsInput<'a> {
    /// Sealed SAI-089 track to read samples from.
    pub track: Option<&'a MotionTrack>,
    /// SAI-085 rig whose declared bones and joint limits are
    /// shown, and against whose rest segment lengths the
    /// resolved joint anchors are measured.
    pub rig: Option<&'a Rig>,
    /// Collider proxies placed at their body's sample-0 pose.
    pub collider_templates: &'a [MotionColliderTemplate],
    /// SAI-090 residual report, shown verbatim.
    pub residuals: Option<&'a ResidualReport>,
    /// One SAI-086 IK solution, shown as its FK-measured
    /// residual summary.
    pub ik: Option<&'a IkSolution>,
    /// Ground plane height in meters for measured ground
    /// contact, when declared.
    pub ground_y_m: Option<f32>,
    /// Caller-supplied body masses in kilograms, by track
    /// body id, for the estimated center of mass.
    pub mass_weights_kg: &'a [(String, f32)],
}

/// The three clocks of the motion diagnostics, kept distinct
/// (SAI-076 discipline): the film's montage clock, the world
/// clock the shots declare, and the track's simulation
/// sample clock when a track was supplied.
#[derive(Clone, Debug, Serialize)]
pub struct MotionClocks {
    /// Montage frames of the film (`film.frames()`), numbered
    /// from 0.
    pub montage_frames: u32,
    /// First world frame declared by any shot.
    pub world_frame_min: u32,
    /// End (exclusive) of the last world interval declared
    /// by any shot.
    pub world_frame_max_exclusive: u32,
    /// Simulation sample clock of the supplied track,
    /// absent when no track was supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simulation: Option<MotionSimulationClock>,
}

/// Simulation clock and publication stamp of a supplied
/// SAI-089 track, read from its sealed header (`declared`).
#[derive(Clone, Debug, Serialize)]
pub struct MotionSimulationClock {
    /// Sample timestep, seconds (sample `i` at `i × dt_secs`).
    pub dt_secs: f32,
    /// World frame of sample 0: stored samples answer world
    /// frames `[world_origin, world_origin + sample_count)`.
    pub world_origin: u32,
    /// Stored samples count.
    pub sample_count: u64,
    /// Steps taken to bake the track (`sample_count − 1`).
    pub steps_taken: u64,
    /// Last stored track time, seconds.
    pub duration_seconds: f64,
    /// How the samples were resolved: `physics` or
    /// `directed`.
    pub source_kind: &'static str,
    /// Solver/evaluator stamp of the track header.
    pub solver_version: String,
    /// Source revision stamp of the track header
    /// (provenance only).
    pub source_revision: String,
    /// Reuse key over the physical bake inputs.
    pub input_digest: String,
    /// Seal over header and samples.
    pub content_digest: String,
    /// Recorded determinism class name.
    pub determinism_class: &'static str,
    /// Cross-platform comparison tolerance, meters.
    pub cross_platform_tolerance_m: f32,
    /// Declared track units.
    pub units: String,
    /// Body identifiers in stored order.
    pub body_ids: Vec<String>,
    /// SAI-075 clip fingerprint, when the source is directed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directed_clip_fingerprint: Option<String>,
    /// Provenance of this block: the sealed header verbatim.
    pub provenance: &'static str,
}

/// One bone declared by the supplied rig (`declared`).
#[derive(Clone, Debug, Serialize)]
pub struct MotionBoneInfo {
    pub id: String,
    pub instance: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Rest origin offset in the parent frame, meters.
    pub rest_translation_m: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

/// One joint limit declared by the supplied rig (`declared`).
/// Pose values are not stored in a `MotionTrack`, so whether
/// a sample respects these limits is declared `not_run` in
/// the scope instead of being re-derived here.
#[derive(Clone, Debug, Serialize)]
pub struct MotionJointLimit {
    pub joint: String,
    pub parent_bone: String,
    pub child_bone: String,
    /// `fixed`, `revolute`, `spherical` or `prismatic`.
    pub kind: &'static str,
    /// Declared axis (revolute/prismatic) or twist axis
    /// (spherical) in the parent frame, when the kind has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<[f32; 3]>,
    /// Revolute angle or prismatic displacement minimum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    /// Revolute angle or prismatic displacement maximum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    /// Spherical maximum swing magnitude, radians.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swing_max: Option<f32>,
    /// Spherical signed twist minimum, radians.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist_min: Option<f32>,
    /// Spherical signed twist maximum, radians.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist_max: Option<f32>,
}

/// One bone in one retained resolved sample (`measured` from
/// the stored sample). The segment error compares the
/// resolved joint-anchor distance with the rig's rest
/// segment length; it is absent for roots and whenever no
/// rig was supplied.
#[derive(Clone, Debug, Serialize)]
pub struct MotionBoneSample {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// World translation of the bone frame, meters.
    pub translation_m: [f32; 3],
    /// World rotation quaternion `[x, y, z, w]`.
    pub rotation_xyzw: [f32; 4],
    /// `|measured anchor distance − rest segment length|`,
    /// meters, measured on the resolved affines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment_error_m: Option<f32>,
    pub provenance: &'static str,
}

/// One collider proxy as placed in one retained sample by
/// the rigid delta of its template body (`declared` shape,
/// placed from resolved affines). Heights included here do
/// not enter the plan overlay beyond the footprint.
#[derive(Clone, Debug, Serialize)]
pub struct MotionColliderSample {
    pub id: String,
    pub body: String,
    /// `sphere`, `capsule` or `box`.
    pub kind: &'static str,
    /// Proxy center (capsule: segment midpoint), meters.
    pub center_m: [f32; 3],
    /// Sphere/capsule radius, meters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_m: Option<f32>,
    /// Capsule segment endpoints, meters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment_m: Option<[[f32; 3]; 2]>,
    /// Box footprint corners in plan `[x, z]`, meters, in
    /// corner order around the center.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_corners_m: Option<Vec<[f32; 2]>>,
}

/// One measured pair contact of a retained sample (SAI-087
/// batch query over the placed proxies, same-actor pairs
/// filtered as in [`ContactOptions::default`]).
#[derive(Clone, Debug, Serialize)]
pub struct MotionPairContact {
    pub a: String,
    pub b: String,
    /// `separated`, `touching` or `penetrating`.
    pub state: &'static str,
    /// Signed distance, meters (negative = penetration).
    pub distance_m: f32,
    /// Unit normal from `a` toward `b`, world space.
    pub normal: [f32; 3],
    pub point_a_m: [f32; 3],
    pub point_b_m: [f32; 3],
    pub provenance: &'static str,
}

/// One measured ground contact of a retained sample (SAI-087
/// ground query of the placed proxy against the declared
/// ground plane).
#[derive(Clone, Debug, Serialize)]
pub struct MotionGroundContact {
    pub collider: String,
    pub body: String,
    /// Lowest point minus ground height, meters (negative =
    /// below ground).
    pub clearance_m: f32,
    /// Lowest point in world space, meters.
    pub point_m: [f32; 3],
    pub penetrating: bool,
    pub provenance: &'static str,
}

/// Estimated center of mass of one retained sample. Always
/// labelled `estimated` with its method named; it is never
/// reported as measured contact or as a track quantity.
#[derive(Clone, Debug, Serialize)]
pub struct MotionCenterOfMass {
    pub position_m: [f32; 3],
    /// Sum of the caller-supplied masses that entered, kg.
    pub total_mass_kg: f32,
    /// Bodies with a supplied mass present in the sample.
    pub bodies_included: Vec<String>,
    pub provenance: &'static str,
    pub method: &'static str,
}

/// Diagnostics of one retained track sample, resolved by
/// pure reading of the stored sample plus SAI-087 queries
/// over the placed proxies.
#[derive(Clone, Debug, Serialize)]
pub struct MotionSampleDiagnostics {
    /// Track sample index.
    pub sample_index: u64,
    /// World frame this sample answers
    /// (`world_origin + sample_index`).
    pub world_frame: u32,
    /// Stored track time of the sample, seconds.
    pub track_seconds: f64,
    pub bones: Vec<MotionBoneSample>,
    pub colliders: Vec<MotionColliderSample>,
    pub pair_contacts: Vec<MotionPairContact>,
    /// Ground measurements, present only when a ground plane
    /// was declared; empty otherwise (see scope notes).
    pub ground_contacts: Vec<MotionGroundContact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_center_of_mass: Option<MotionCenterOfMass>,
}

/// One dropped velocity of a SAI-090 boundary residual,
/// verbatim from the producer report.
#[derive(Clone, Debug, Serialize)]
pub struct MotionDroppedVelocity {
    pub body: String,
    pub linear_velocity_mps: [f32; 3],
    pub angular_velocity_radps: [f32; 3],
}

/// One SAI-090 boundary residual, verbatim from the producer
/// report (`measured` while resolving the transition).
#[derive(Clone, Debug, Serialize)]
pub struct MotionTransitionResidual {
    pub from_interval: usize,
    pub to_interval: usize,
    pub from_ownership: &'static str,
    pub to_ownership: &'static str,
    pub boundary_sample: u64,
    pub pose_error_m: f32,
    pub rotation_error_rad: f32,
    pub velocity_error_mps: f32,
    pub angular_velocity_error_radps: f32,
    pub transferred_max_linear_speed_mps: f32,
    pub transferred_max_angular_speed_radps: f32,
    pub dropped: Vec<MotionDroppedVelocity>,
    pub joint_error_m: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground_clearance_m: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ground_penetration_m: Option<f32>,
}

/// Whole-track SAI-090 residuals of a supplied report,
/// verbatim (`measured`).
#[derive(Clone, Debug, Serialize)]
pub struct MotionResidualSummary {
    pub max_joint_error_m: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_ground_clearance_m: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_ground_clearance_m: Option<f32>,
    pub final_max_linear_speed_mps: f32,
    pub final_max_angular_speed_radps: f32,
    pub replay_max_translation_error_m: f32,
    pub replay_max_rotation_error_rad: f32,
    /// Boundary records retained under the cap, in order.
    pub transitions: Vec<MotionTransitionResidual>,
    /// Boundary records in the producer report.
    pub transitions_total: usize,
    pub transitions_truncated: bool,
    pub provenance: &'static str,
}

/// FK-measured residual summary of one supplied SAI-086 IK
/// solution, verbatim numbers (`measured` by the producer).
#[derive(Clone, Debug, Serialize)]
pub struct MotionIkResidual {
    pub reached: bool,
    pub residual_distance_m: f32,
    pub residual_m: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation_residual_rad: Option<f32>,
    /// Cause names in encounter order (`too_far`,
    /// `joint_limit`, `swing_limit`, …).
    pub causes: Vec<&'static str>,
    pub provenance: &'static str,
}

/// First retained sample exhibiting a measured failure:
/// ground penetration, pair penetration, or a joint segment
/// error beyond the track's declared cross-platform
/// tolerance. Scoped to the retained samples, which the
/// scope enumerates; it is not a whole-track scan claim.
#[derive(Clone, Debug, Serialize)]
pub struct MotionFirstFailure {
    pub sample_index: u64,
    pub world_frame: u32,
    /// `ground_penetration`, `pair_penetration` or
    /// `joint_segment_error`.
    pub kind: &'static str,
    pub detail: String,
}

/// Evidence scope of the motion diagnostics: which frames
/// and bodies they actually cover, and what was truncated
/// by the caps. Absences are declared here and in `notes`,
/// never papered over.
#[derive(Clone, Debug, Serialize)]
pub struct MotionDiagnosticsScope {
    /// Retained track sample indices, in order.
    pub retained_sample_indices: Vec<u64>,
    /// Retained world frames, aligned with the indices.
    pub retained_world_frames: Vec<u32>,
    /// Distinct candidate samples before the cap.
    pub sample_candidates: u32,
    pub samples_truncated: bool,
    /// Bodies declared by the track header (or, without a
    /// track, the rig bones declared).
    pub bodies_covered: Vec<String>,
    /// First retained world frame, when any sample retained.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_world_frame_min: Option<u32>,
    /// Last retained world frame, when any sample retained.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub covered_world_frame_max: Option<u32>,
    /// Declared bones retained from the rig.
    pub bones_declared: usize,
    pub bones_truncated: bool,
    /// Declared joints retained from the rig.
    pub joints_declared: usize,
    /// Collider templates retained.
    pub colliders_declared: usize,
    pub colliders_truncated: bool,
    /// Templates skipped: duplicate collider id, or a body
    /// the track does not hold at sample 0.
    pub collider_templates_skipped: usize,
    /// Whether per-sample joint-limit compliance was
    /// measured: always `not_run` here, because pose values
    /// are not stored in a track; declared limits are shown
    /// verbatim beside this status.
    pub joint_limit_status: &'static str,
}

/// SAI-092 motion diagnostics of one Director View: bones,
/// joint limits, collider proxies, measured contacts,
/// residuals and the estimated center of mass, resolved
/// from the supplied producers. With no producer supplied
/// the block is present and `not_run`, so an absent track
/// reads as absent in the payload itself.
#[derive(Clone, Debug, Serialize)]
pub struct MotionDiagnostics {
    /// `measured` (track read), `partial` (declared inputs
    /// only, no track) or `not_run` (nothing supplied).
    pub status: &'static str,
    /// Machine-readable scope notes, in stable order.
    pub notes: Vec<&'static str>,
    pub clocks: MotionClocks,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bones: Option<Vec<MotionBoneInfo>>,
    /// Present (possibly empty) whenever a rig was supplied;
    /// absent only when no rig was supplied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint_limits: Option<Vec<MotionJointLimit>>,
    /// Retained sample diagnostics, sample order.
    pub samples: Vec<MotionSampleDiagnostics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_motion_failure: Option<MotionFirstFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub residuals: Option<MotionResidualSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ik_residual: Option<MotionIkResidual>,
    pub scope: MotionDiagnosticsScope,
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
    /// SAI-092 motion diagnostics. Always present: with no
    /// producer supplied it declares `not_run` instead of
    /// being absent, so the film-only sheet stays honest
    /// about the coverage it does not have.
    pub motion_diagnostics: MotionDiagnostics,
    /// SAI-192 native-finish visibility summary, present
    /// only when a finish comparison was measured for this
    /// report (see [`director_report_with_finish`]). The
    /// field is additive and optional: reports built
    /// without it serialize exactly as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finish_summary: Option<crate::finish::FinishDirectorSummary>,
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

fn ownership_name(ownership: Ownership) -> &'static str {
    match ownership {
        Ownership::Kinematic => "kinematic",
        Ownership::Dynamic => "dynamic",
    }
}

fn pair_state_name(state: PairState) -> &'static str {
    match state {
        PairState::Separated => "separated",
        PairState::Touching => "touching",
        PairState::Penetrating => "penetrating",
    }
}

fn ik_cause_name(cause: &IkCause) -> &'static str {
    match cause {
        IkCause::TooFar => "too_far",
        IkCause::TooClose => "too_close",
        IkCause::OutOfPlane => "out_of_plane",
        IkCause::SingularTarget => "singular_target",
        IkCause::JointLimit { .. } => "joint_limit",
        IkCause::SwingLimit { .. } => "swing_limit",
        IkCause::TwistLimit { .. } => "twist_limit",
        IkCause::OrientationUnmet => "orientation_unmet",
        IkCause::TargetConflict { .. } => "target_conflict",
        IkCause::ResidualAboveTolerance => "residual_above_tolerance",
    }
}

/// Declared bones and joint limits of a supplied rig,
/// verbatim and capped. Producers stay SAI-085; this only
/// reads their public fields.
fn declared_rig_view(rig: &Rig) -> (Vec<MotionBoneInfo>, Vec<MotionJointLimit>, bool) {
    let bones: Vec<MotionBoneInfo> = rig
        .bones
        .iter()
        .take(MAX_DIRECTOR_MOTION_BONES)
        .map(|b| MotionBoneInfo {
            id: b.id.as_str().to_string(),
            instance: b.instance.clone(),
            parent: b.parent.as_ref().map(|p| p.as_str().to_string()),
            rest_translation_m: [
                b.rest_translation[0].0,
                b.rest_translation[1].0,
                b.rest_translation[2].0,
            ],
            actor: b.actor.clone(),
            part: b.part.clone(),
        })
        .collect();
    let bones_truncated = rig.bones.len() > MAX_DIRECTOR_MOTION_BONES;
    let joint_limits: Vec<MotionJointLimit> = rig
        .joints
        .iter()
        .take(MAX_DIRECTOR_MOTION_BONES)
        .map(|j| {
            let (kind, axis, min, max, swing_max, twist_min, twist_max) = match &j.kind {
                JointKind::Fixed => ("fixed", None, None, None, None, None, None),
                JointKind::Revolute { axis, min, max } => (
                    "revolute",
                    Some(*axis),
                    Some(min.0),
                    Some(max.0),
                    None,
                    None,
                    None,
                ),
                JointKind::Spherical {
                    twist_axis,
                    swing_max,
                    twist_min,
                    twist_max,
                } => (
                    "spherical",
                    Some(*twist_axis),
                    None,
                    None,
                    Some(swing_max.0),
                    Some(twist_min.0),
                    Some(twist_max.0),
                ),
                JointKind::Prismatic { axis, min, max } => (
                    "prismatic",
                    Some(*axis),
                    Some(min.0),
                    Some(max.0),
                    None,
                    None,
                    None,
                ),
            };
            MotionJointLimit {
                joint: j.id.as_str().to_string(),
                parent_bone: j.parent_bone.as_str().to_string(),
                child_bone: j.child_bone.as_str().to_string(),
                kind,
                axis,
                min,
                max,
                swing_max,
                twist_min,
                twist_max,
            }
        })
        .collect();
    (bones, joint_limits, bones_truncated)
}

fn residual_summary(report: &ResidualReport) -> MotionResidualSummary {
    let transitions_total = report.transitions.len();
    MotionResidualSummary {
        max_joint_error_m: report.max_joint_error_m,
        min_ground_clearance_m: report.min_ground_clearance_m,
        final_ground_clearance_m: report.final_ground_clearance_m,
        final_max_linear_speed_mps: report.final_max_linear_speed_mps,
        final_max_angular_speed_radps: report.final_max_angular_speed_radps,
        replay_max_translation_error_m: report.replay_max_translation_error_m,
        replay_max_rotation_error_rad: report.replay_max_rotation_error_rad,
        transitions: report
            .transitions
            .iter()
            .take(MAX_DIRECTOR_MOTION_RESIDUALS)
            .map(|t| MotionTransitionResidual {
                from_interval: t.from_interval,
                to_interval: t.to_interval,
                from_ownership: ownership_name(t.from_ownership),
                to_ownership: ownership_name(t.to_ownership),
                boundary_sample: t.boundary_sample,
                pose_error_m: t.pose_error_m,
                rotation_error_rad: t.rotation_error_rad,
                velocity_error_mps: t.velocity_error_mps,
                angular_velocity_error_radps: t.angular_velocity_error_radps,
                transferred_max_linear_speed_mps: t.transferred_max_linear_speed_mps,
                transferred_max_angular_speed_radps: t.transferred_max_angular_speed_radps,
                dropped: t
                    .dropped
                    .iter()
                    .map(|d| MotionDroppedVelocity {
                        body: d.body.clone(),
                        linear_velocity_mps: d.linear_velocity,
                        angular_velocity_radps: d.angular_velocity,
                    })
                    .collect(),
                joint_error_m: t.joint_error_m,
                ground_clearance_m: t.ground_clearance_m,
                ground_penetration_m: t.ground_penetration_m,
            })
            .collect(),
        transitions_total,
        transitions_truncated: transitions_total > MAX_DIRECTOR_MOTION_RESIDUALS,
        provenance: MOTION_MEASURED,
    }
}

/// Rigid delta carrying a template placed at sample 0 to a
/// later resolved pose: `sample ∘ sample0⁻¹` over rotation
/// affines (track affines are rotation-only by construction).
fn rigid_delta(sample0: &Affine3, sample: &Affine3) -> Affine3 {
    let linear = sample.linear * sample0.linear.transpose();
    Affine3 {
        linear,
        translation: sample.translation - linear * sample0.translation,
    }
}

fn place_collider(template: &Collider, delta: &Affine3) -> Collider {
    let kind = match &template.kind {
        ColliderKind::Sphere { center, radius } => ColliderKind::Sphere {
            center: delta.apply_point(*center),
            radius: *radius,
        },
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => ColliderKind::Capsule {
            seg_a: delta.apply_point(*seg_a),
            seg_b: delta.apply_point(*seg_b),
            radius: *radius,
        },
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => ColliderKind::Box {
            center: delta.apply_point(*center),
            rotation: delta.linear * *rotation,
            half_extents: *half_extents,
        },
    };
    Collider {
        id: template.id.clone(),
        actor: template.actor.clone(),
        part: template.part.clone(),
        kind,
    }
}

fn collider_sample(placed: &Collider, body: &str) -> MotionColliderSample {
    let (kind, center_m, radius_m, segment_m, plan_corners_m) = match &placed.kind {
        ColliderKind::Sphere { center, radius } => {
            ("sphere", center.to_array(), Some(radius.0), None, None)
        }
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => (
            "capsule",
            ((*seg_a + *seg_b) * 0.5).to_array(),
            Some(radius.0),
            Some([seg_a.to_array(), seg_b.to_array()]),
            None,
        ),
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            let col0 = rotation.col(0);
            let col2 = rotation.col(2);
            let corners = [(1.0f32, 1.0f32), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)]
                .iter()
                .map(|(sx, sz)| {
                    let p = *center + col0 * (sx * half_extents.x) + col2 * (sz * half_extents.z);
                    [p.x, p.z]
                })
                .collect();
            ("box", center.to_array(), None, None, Some(corners))
        }
    };
    MotionColliderSample {
        id: placed.id.as_str().to_string(),
        body: body.to_string(),
        kind,
        center_m,
        radius_m,
        segment_m,
        plan_corners_m,
    }
}

/// Internal resolution of the motion diagnostics: the
/// payload block plus the retained samples by index (for
/// the top-view overlay) and the world-frame alignment.
struct MotionResolution {
    diagnostics: MotionDiagnostics,
    retained: BTreeMap<u64, MotionSampleDiagnostics>,
    aligned_by_world: HashMap<u32, u64>,
}

/// Resolves the SAI-092 diagnostics from the supplied
/// producers. Pure reading of the sealed track plus SAI-087
/// queries over rigidly placed template proxies (charged to
/// `ctx`); absent producers become declared absences.
fn resolve_motion_diagnostics(
    film: &Film,
    input: &MotionDiagnosticsInput<'_>,
    contact_world_frames: &[u32],
    top_bounds: [f64; 4],
    ctx: &OperationContext,
) -> Result<MotionResolution, Box<dyn Error>> {
    let track = input.track;
    if let Some(track) = track {
        track.validate()?;
    }
    if let Some(rig) = input.rig {
        rig.validate()?;
    }
    let (bones_declared, joint_limits_opt, bones_truncated) = match input.rig {
        Some(rig) => {
            let (bones, limits, truncated) = declared_rig_view(rig);
            (Some(bones), Some(limits), truncated)
        }
        None => (None, None, false),
    };
    let joints_declared = joint_limits_opt.as_ref().map_or(0, Vec::len);

    // Templates: canonical (body, id) order, deduplicated by
    // collider id, capped, and — with a track — restricted to
    // bodies the track holds at sample 0.
    let mut sorted_templates: Vec<&MotionColliderTemplate> =
        input.collider_templates.iter().collect();
    sorted_templates.sort_by(|a, b| {
        a.body
            .cmp(&b.body)
            .then_with(|| a.collider.id.as_str().cmp(b.collider.id.as_str()))
    });
    let mut templates: Vec<MotionColliderTemplate> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
    let mut templates_skipped = 0usize;
    let mut colliders_truncated = false;
    for template in sorted_templates {
        if !seen_ids.insert(template.collider.id.as_str().to_string()) {
            templates_skipped += 1;
            continue;
        }
        if templates.len() >= MAX_DIRECTOR_MOTION_COLLIDERS {
            colliders_truncated = true;
            templates_skipped += 1;
            continue;
        }
        templates.push(template.clone());
    }
    let mut affine0_by_body: BTreeMap<String, Affine3> = BTreeMap::new();
    if let Some(track) = track {
        let sample0 = track.sample_exact(0)?;
        for body in &sample0.bodies {
            if let Some(affine) = sample0.affine_of(body.body.as_str()) {
                affine0_by_body.insert(body.body.as_str().to_string(), affine);
            }
        }
        let before = templates.len();
        templates.retain(|t| affine0_by_body.contains_key(&t.body));
        templates_skipped += before - templates.len();
    }

    let weights: BTreeMap<String, f32> = input
        .mass_weights_kg
        .iter()
        .map(|(body, mass)| (body.clone(), *mass))
        .collect();
    let ground_y = input.ground_y_m.filter(|y| y.is_finite());
    let ground_invalid = input.ground_y_m.is_some() && ground_y.is_none();

    // Retained sample plan: contact-aligned first, then
    // residual boundaries, then the track endpoints.
    let mut plan: BTreeMap<u64, u8> = BTreeMap::new();
    let mut aligned_by_world: HashMap<u32, u64> = HashMap::new();
    if let Some(track) = track {
        let origin = u64::from(track.header().world_origin);
        let count = track.header().sample_count;
        let offer = |plan: &mut BTreeMap<u64, u8>, index: u64, priority: u8| {
            let entry = plan.entry(index).or_insert(priority);
            if priority < *entry {
                *entry = priority;
            }
        };
        for world in contact_world_frames {
            if let Some(index) = u64::from(*world).checked_sub(origin)
                && index < count
            {
                aligned_by_world.insert(*world, index);
                offer(&mut plan, index, 0);
            }
        }
        if let Some(residuals) = input.residuals {
            for transition in &residuals.transitions {
                if transition.boundary_sample < count {
                    offer(&mut plan, transition.boundary_sample, 1);
                }
            }
        }
        if count > 0 {
            offer(&mut plan, 0, 2);
            offer(&mut plan, count - 1, 2);
        }
    }
    let sample_candidates = plan.len() as u32;
    let mut ranked: Vec<(u8, u64)> = plan
        .iter()
        .map(|(index, priority)| (*priority, *index))
        .collect();
    ranked.sort();
    let samples_truncated = ranked.len() > MAX_DIRECTOR_MOTION_SAMPLES;
    ranked.truncate(MAX_DIRECTOR_MOTION_SAMPLES);
    let retained_indices: Vec<u64> = ranked.iter().map(|(_, index)| *index).collect();

    let rig_bones: BTreeMap<String, &crate::motion::rig::Bone> =
        input.rig.map_or_else(BTreeMap::new, |rig| {
            rig.bones
                .iter()
                .map(|b| (b.id.as_str().to_string(), b))
                .collect()
        });
    let mut retained: BTreeMap<u64, MotionSampleDiagnostics> = BTreeMap::new();
    let mut pairs_truncated_any = false;
    let mut com_seen = false;
    let mut sample_bones_truncated = false;
    if let Some(track) = track {
        for index in &retained_indices {
            let resolved = track.sample_exact(*index)?;
            // Bones: rig bones present in the sample, or every
            // stored body when no rig was supplied.
            let mut bones: Vec<MotionBoneSample> = Vec::new();
            if let Some(rig) = input.rig {
                for bone in rig.bones.iter().take(MAX_DIRECTOR_MOTION_BONES) {
                    let Some(body) = resolved.body(bone.id.as_str()) else {
                        continue;
                    };
                    let segment_error_m = match &bone.parent {
                        None => None,
                        Some(parent_id) => {
                            let parent_bone = rig_bones.get(parent_id.as_str());
                            let child_affine = resolved.affine_of(bone.id.as_str());
                            let parent_affine = resolved.affine_of(parent_id.as_str());
                            match (
                                parent_bone,
                                child_affine,
                                parent_affine,
                                rig.segment_length(bone.id.as_str()),
                            ) {
                                (
                                    Some(parent_bone),
                                    Some(child_affine),
                                    Some(parent_affine),
                                    Some(expected),
                                ) => {
                                    let pivot = |p: &[Meter; 3]| Vec3::new(p[0].0, p[1].0, p[2].0);
                                    let child_anchor = child_affine.apply_point(pivot(&bone.pivot));
                                    let parent_anchor =
                                        parent_affine.apply_point(pivot(&parent_bone.pivot));
                                    let measured = (child_anchor - parent_anchor).length();
                                    Some((measured - expected).abs())
                                }
                                _ => None,
                            }
                        }
                    };
                    bones.push(MotionBoneSample {
                        id: bone.id.as_str().to_string(),
                        parent: bone.parent.as_ref().map(|p| p.as_str().to_string()),
                        translation_m: body.translation,
                        rotation_xyzw: body.rotation,
                        segment_error_m,
                        provenance: MOTION_MEASURED,
                    });
                }
                if rig.bones.len() > bones.len() && bones.len() >= MAX_DIRECTOR_MOTION_BONES {
                    sample_bones_truncated = true;
                }
            } else {
                if resolved.bodies.len() > MAX_DIRECTOR_MOTION_BONES {
                    sample_bones_truncated = true;
                }
                for body in resolved.bodies.iter().take(MAX_DIRECTOR_MOTION_BONES) {
                    bones.push(MotionBoneSample {
                        id: body.body.as_str().to_string(),
                        parent: None,
                        translation_m: body.translation,
                        rotation_xyzw: body.rotation,
                        segment_error_m: None,
                        provenance: MOTION_MEASURED,
                    });
                }
            }
            // Colliders placed by the rigid delta of their body.
            let mut placed: Vec<(String, Collider)> = Vec::new();
            for template in &templates {
                let (Some(a0), Some(ai)) = (
                    affine0_by_body.get(&template.body),
                    resolved.affine_of(&template.body),
                ) else {
                    continue;
                };
                let delta = rigid_delta(a0, &ai);
                placed.push((
                    template.body.clone(),
                    place_collider(&template.collider, &delta),
                ));
            }
            let colliders: Vec<MotionColliderSample> = placed
                .iter()
                .map(|(body, collider)| collider_sample(collider, body))
                .collect();
            let pair_contacts: Vec<MotionPairContact> = if placed.len() >= 2 {
                let placed_colliders: Vec<Collider> =
                    placed.iter().map(|(_, c)| c.clone()).collect();
                let reports =
                    find_contacts_with_context(ctx, &placed_colliders, &ContactOptions::default())?;
                if reports.len() > MAX_DIRECTOR_MOTION_PAIR_CONTACTS {
                    pairs_truncated_any = true;
                }
                reports
                    .iter()
                    .take(MAX_DIRECTOR_MOTION_PAIR_CONTACTS)
                    .map(|r| MotionPairContact {
                        a: r.a.as_str().to_string(),
                        b: r.b.as_str().to_string(),
                        state: pair_state_name(r.state),
                        distance_m: r.distance.0,
                        normal: r.normal,
                        point_a_m: r.point_a,
                        point_b_m: r.point_b,
                        provenance: MOTION_MEASURED,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let ground_contacts: Vec<MotionGroundContact> = match ground_y {
                Some(ground_y) => {
                    let mut entries: Vec<MotionGroundContact> = Vec::new();
                    for (body, collider) in &placed {
                        ctx.charge(1)?;
                        let report = ground_query(collider, Meter(ground_y))?;
                        entries.push(MotionGroundContact {
                            collider: report.collider.as_str().to_string(),
                            body: body.clone(),
                            clearance_m: report.clearance.0,
                            point_m: report.point,
                            penetrating: report.penetrating,
                            provenance: MOTION_MEASURED,
                        });
                    }
                    entries.sort_by(|a, b| a.collider.cmp(&b.collider));
                    entries
                }
                None => Vec::new(),
            };
            // Estimated center of mass from caller masses over
            // resolved body origins; labelled estimated.
            let estimated_center_of_mass = {
                let mut total = 0.0f32;
                let mut acc = [0.0f32; 3];
                let mut included: Vec<String> = Vec::new();
                for body in &resolved.bodies {
                    if let Some(mass) = weights.get(body.body.as_str())
                        && mass.is_finite()
                        && *mass > 0.0
                    {
                        total += mass;
                        for (sum, component) in acc.iter_mut().zip(body.translation.iter()) {
                            *sum += mass * component;
                        }
                        included.push(body.body.as_str().to_string());
                    }
                }
                if total > 0.0 {
                    com_seen = true;
                    Some(MotionCenterOfMass {
                        position_m: [acc[0] / total, acc[1] / total, acc[2] / total],
                        total_mass_kg: total,
                        bodies_included: included,
                        provenance: MOTION_ESTIMATED,
                        method: MOTION_COM_METHOD,
                    })
                } else {
                    None
                }
            };
            retained.insert(
                *index,
                MotionSampleDiagnostics {
                    sample_index: *index,
                    world_frame: track.header().world_origin + *index as u32,
                    track_seconds: resolved.time_seconds,
                    bones,
                    colliders,
                    pair_contacts,
                    ground_contacts,
                    estimated_center_of_mass,
                },
            );
        }
    }

    // First measured failure among the retained samples.
    let tolerance = track.map_or(0.0, |t| t.header().cross_platform_tolerance);
    let mut first_motion_failure: Option<MotionFirstFailure> = None;
    if track.is_some() {
        for sample in retained.values() {
            if let Some(ground) = sample.ground_contacts.iter().find(|g| g.penetrating) {
                first_motion_failure = Some(MotionFirstFailure {
                    sample_index: sample.sample_index,
                    world_frame: sample.world_frame,
                    kind: "ground_penetration",
                    detail: format!("{} clearance {:.6} m", ground.collider, ground.clearance_m),
                });
                break;
            }
            if let Some(pair) = sample
                .pair_contacts
                .iter()
                .find(|p| p.state == "penetrating")
            {
                first_motion_failure = Some(MotionFirstFailure {
                    sample_index: sample.sample_index,
                    world_frame: sample.world_frame,
                    kind: "pair_penetration",
                    detail: format!("{} / {} distance {:.6} m", pair.a, pair.b, pair.distance_m),
                });
                break;
            }
            if let Some(bone) = sample
                .bones
                .iter()
                .find(|b| b.segment_error_m.is_some_and(|e| e > tolerance))
            {
                first_motion_failure = Some(MotionFirstFailure {
                    sample_index: sample.sample_index,
                    world_frame: sample.world_frame,
                    kind: "joint_segment_error",
                    detail: format!(
                        "{} segment error {:.6} m exceeds tolerance {:.6} m",
                        bone.id,
                        bone.segment_error_m.expect("found above"),
                        tolerance
                    ),
                });
                break;
            }
        }
    }

    let outside_top_bounds = retained.values().any(|sample| {
        let outside = |x: f32, z: f32| {
            f64::from(x) < top_bounds[0]
                || f64::from(x) > top_bounds[1]
                || f64::from(z) < top_bounds[2]
                || f64::from(z) > top_bounds[3]
        };
        sample
            .bones
            .iter()
            .any(|b| outside(b.translation_m[0], b.translation_m[2]))
            || sample
                .colliders
                .iter()
                .any(|c| outside(c.center_m[0], c.center_m[2]))
    });

    let any_input = track.is_some()
        || input.rig.is_some()
        || input.residuals.is_some()
        || input.ik.is_some()
        || !input.collider_templates.is_empty()
        || !input.mass_weights_kg.is_empty()
        || input.ground_y_m.is_some();
    let status = if track.is_some() {
        "measured"
    } else if any_input {
        "partial"
    } else {
        "not_run"
    };
    let mut notes: Vec<&'static str> = Vec::new();
    if status == "not_run" {
        notes.push("no_motion_producer_supplied");
    }
    if track.is_some() {
        notes.push("motion_track_read_by_pure_sampling");
        notes.push("sample_addressing_world_frame_minus_world_origin");
    } else if any_input {
        notes.push("no_motion_track_supplied_samples_not_run");
    }
    if ground_invalid {
        notes.push("ground_height_not_finite_ignored");
    }
    if input.rig.is_some() {
        notes.push("rig_bones_and_limits_declared");
        notes.push("joint_pose_values_not_stored_in_track_limits_not_run");
        if track.is_some() {
            notes.push("joint_segment_errors_measured_from_resolved_anchors");
        }
    } else if track.is_some() {
        notes.push("no_rig_supplied_bones_from_track_bodies");
    }
    if bones_truncated || sample_bones_truncated {
        notes.push("bones_truncated_to_cap");
    }
    if !templates.is_empty() && track.is_some() {
        notes.push("collider_proxies_placed_by_rigid_body_delta");
        if ground_y.is_some() {
            notes.push("contacts_measured_with_sai087_queries");
        } else {
            notes.push("pair_contacts_measured_ground_not_declared");
            notes.push("ground_contact_not_declared");
        }
    }
    if templates_skipped > 0 {
        notes.push("collider_templates_skipped_duplicate_or_without_body");
    }
    if colliders_truncated {
        notes.push("collider_templates_truncated_to_cap");
    }
    if pairs_truncated_any {
        notes.push("pair_contacts_truncated_per_sample");
    }
    if com_seen {
        notes.push("estimated_center_of_mass_from_caller_masses");
    } else if track.is_some() {
        notes.push("center_of_mass_not_run_without_mass_weights");
    }
    if let Some(residuals) = input.residuals {
        notes.push("residuals_from_transition_report");
        if residuals.transitions.len() > MAX_DIRECTOR_MOTION_RESIDUALS {
            notes.push("residual_transitions_truncated_to_cap");
        }
    }
    if input.ik.is_some() {
        notes.push("ik_residual_from_supplied_solution");
    }
    if samples_truncated {
        notes.push("motion_samples_truncated_to_cap");
    }
    if outside_top_bounds {
        notes.push("motion_positions_outside_top_view_bounds");
    }

    let world_frame_min = film
        .shots
        .iter()
        .map(|s| s.world_interval().start)
        .min()
        .unwrap_or(0);
    let world_frame_max_exclusive = film
        .shots
        .iter()
        .map(|s| s.world_interval().end)
        .max()
        .unwrap_or(0);
    let simulation = track.map(|track| {
        let header = track.header();
        MotionSimulationClock {
            dt_secs: header.dt_secs,
            world_origin: header.world_origin,
            sample_count: header.sample_count,
            steps_taken: header.steps_taken,
            duration_seconds: track.duration_seconds(),
            source_kind: match header.source_kind {
                TrackSourceKind::Physics => "physics",
                TrackSourceKind::Directed => "directed",
            },
            solver_version: header.solver_version.clone(),
            source_revision: header.source_revision.clone(),
            input_digest: header.input_digest.clone(),
            content_digest: header.content_digest.clone(),
            determinism_class: match header.determinism_class {
                DeterminismClass::SamePlatformBitIdentical => "same_platform_bit_identical",
            },
            cross_platform_tolerance_m: header.cross_platform_tolerance,
            units: header.units.clone(),
            body_ids: header.body_ids.clone(),
            directed_clip_fingerprint: header.directed_clip_fingerprint.clone(),
            provenance: MOTION_DECLARED,
        }
    });
    let bodies_covered: Vec<String> = match track {
        Some(track) => track.header().body_ids.clone(),
        None => bones_declared.as_ref().map_or_else(Vec::new, |bones| {
            bones.iter().map(|b| b.id.clone()).collect()
        }),
    };
    let retained_vec: Vec<MotionSampleDiagnostics> = retained.values().cloned().collect();
    let bones_declared_count = bones_declared.as_ref().map_or(0, Vec::len);
    let diagnostics = MotionDiagnostics {
        status,
        notes,
        clocks: MotionClocks {
            montage_frames: film.frames(),
            world_frame_min,
            world_frame_max_exclusive,
            simulation,
        },
        bones: bones_declared,
        joint_limits: joint_limits_opt,
        samples: retained_vec,
        first_motion_failure,
        residuals: input.residuals.map(residual_summary),
        ik_residual: input.ik.map(|solution| MotionIkResidual {
            reached: solution.reached,
            residual_distance_m: solution.residual_distance,
            residual_m: solution.residual.to_array(),
            orientation_residual_rad: solution.orientation_residual,
            causes: solution.causes.iter().map(ik_cause_name).collect(),
            provenance: MOTION_MEASURED,
        }),
        scope: MotionDiagnosticsScope {
            retained_sample_indices: retained.keys().copied().collect(),
            retained_world_frames: retained.values().map(|s| s.world_frame).collect(),
            sample_candidates,
            samples_truncated,
            bodies_covered,
            covered_world_frame_min: retained.values().next().map(|s| s.world_frame),
            covered_world_frame_max: retained.values().last().map(|s| s.world_frame),
            bones_declared: bones_declared_count,
            bones_truncated,
            joints_declared,
            colliders_declared: templates.len(),
            colliders_truncated,
            collider_templates_skipped: templates_skipped,
            joint_limit_status: "not_run",
        },
    };
    Ok(MotionResolution {
        diagnostics,
        retained,
        aligned_by_world,
    })
}

/// Backend name recorded for evidence this surface measured
/// itself with the built-in Puerto renderer (SAI-121). Reserved
/// for [`EvidenceOrigin::InternalGenerated`] evidence.
pub const DIRECTOR_INTERNAL_BACKEND: &str = "cpu-puerto";
/// Backend name recorded for evidence judged solely from
/// caller-supplied observations: the external measurer is not
/// the built-in Puerto renderer and is never named after it.
pub const DIRECTOR_SUPPLIED_BACKEND: &str = "supplied-external";
/// Backend name recorded when supplied and internally measured
/// observations contributed to the same shot evidence.
pub const DIRECTOR_MIXED_BACKEND: &str = "supplied-external+cpu-puerto";

/// Supplied observations of one validated frame, merged from
/// every supplied entry locating to the same (montage, world)
/// pair (SAI-121).
struct SuppliedFrame<'a> {
    /// Per-subject observations, sorted by subject so merged
    /// entries judge identically regardless of input order.
    observations: Vec<&'a SubjectObservation>,
}

/// Validates supplied observations against the film before any
/// use and indexes them by (montage, world) through the one
/// shot clock (SAI-121): each entry must locate through
/// [`Film::locate_montage`] — which resolves the shot's local
/// frame and, under a declared time mapping, its sampled world
/// frame — to exactly the declared shot, local and world.
/// Contradictory or out-of-range entries are rejected, so a
/// stale observation taken against another clock or revision
/// of the mapping can never reach a verdict. Distinct subjects
/// at the same frame merge; a second observation for the same
/// (montage, world, subject) is a duplicate and rejects the
/// whole report without overwriting the earlier data — the
/// earlier input is never silently replaced by a later one.
/// Each observation must also name a subject declared for
/// that shot and carry counts that can describe one frame
/// (SAI-129; see `validate_observation_counts` in the
/// evidence layer): unknown subjects and impossible counts
/// reject the report before any evaluation, keeping the
/// supplied index, shot, subject, frame and stable code.
fn validated_supplied_observations<'a>(
    film: &Film,
    supplied: &'a [FilmSubjectFrameObservation],
) -> Result<BTreeMap<(u32, u32), SuppliedFrame<'a>>, Box<dyn Error>> {
    let mut by_frame: BTreeMap<(u32, u32), SuppliedFrame<'a>> = BTreeMap::new();
    for (index, frame) in supplied.iter().enumerate() {
        let placement = film.locate_montage(frame.montage).map_err(|e| {
            format!(
                "supplied observation {index} is outside the film: \
                 montage frame {} does not locate ({e})",
                frame.montage.get()
            )
        })?;
        if placement.shot.id != frame.shot
            || placement.local() != frame.local
            || placement.world() != frame.world
        {
            return Err(format!(
                "supplied observation {index} contradicts the film shot clock: \
                 montage {} locates shot {} local {} world {}, supplied shot {} local {} world {}",
                frame.montage.get(),
                placement.shot.id,
                placement.local().get(),
                placement.world().get(),
                frame.shot,
                frame.local.get(),
                frame.world.get()
            )
            .into());
        }
        // SAI-129: the measured part must belong to a subject
        // this shot requested, and its counts must be able to
        // describe the located frame. Both checks run here,
        // before indexing or evaluation, so impossible counts
        // or an unknown subject can never reach a verdict —
        // and are never clamped into one.
        for observation in &frame.observations {
            if !placement
                .shot
                .subjects
                .iter()
                .any(|d| d.id == observation.subject)
            {
                return Err(format!(
                    "{UNKNOWN_OBSERVATION_SUBJECT}: supplied observation {index} \
                     for shot {} subject {} at montage {} world {} \
                     is not declared for that shot",
                    frame.shot,
                    observation.subject,
                    frame.montage.get(),
                    frame.world.get()
                )
                .into());
            }
            validate_observation_counts(observation).map_err(|e| {
                format!(
                    "{}: supplied observation {index} for shot {} subject {} \
                     at montage {} world {}: {}",
                    e.code,
                    frame.shot,
                    observation.subject,
                    frame.montage.get(),
                    frame.world.get(),
                    e.message
                )
            })?;
        }
        let entry = by_frame
            .entry((frame.montage.get(), frame.world.get()))
            .or_insert_with(|| SuppliedFrame {
                observations: Vec::new(),
            });
        for observation in &frame.observations {
            if entry
                .observations
                .iter()
                .any(|seen| seen.subject == observation.subject)
            {
                return Err(format!(
                    "duplicate supplied observation for shot {} subject {} at montage {} world {}: \
                     duplicates are rejected without overwriting earlier data",
                    frame.shot,
                    observation.subject,
                    frame.montage.get(),
                    frame.world.get()
                )
                .into());
            }
            entry.observations.push(observation);
        }
    }
    for entry in by_frame.values_mut() {
        entry.observations.sort_by(|a, b| a.subject.cmp(&b.subject));
    }
    Ok(by_frame)
}

/// Builds the Director View of a film, charging every measured
/// frame to `ctx` (SAI-048). Supplied subject observations (from
/// group measurement over a resolved assembly) merge over the
/// legacy per-frame measures this surface can take itself: a
/// declared subject whose actors are exactly the film's stable
/// subject is measured here per frame (its SAI-077 legacy
/// equivalence); any other declared group without supplied
/// observations stays `Unknown` where it applies.
///
/// Supplied entries are validated against the film's shot
/// clock, indexed by (montage, world) and merged per subject
/// before use (SAI-121; see `validated_supplied_observations`):
/// contradictory, out-of-range or duplicate supplied
/// observations, subjects the shot did not declare, and
/// physically impossible counts (SAI-129) reject the report
/// instead of being judged,
/// and each shot's evidence key records who produced its
/// measures — supplied evidence is never labelled with the
/// built-in Puerto renderer, and missing evidence is recorded
/// as missing.
pub fn director_report_with_ctx(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    ctx: &OperationContext,
) -> Result<DirectorReport, Box<dyn Error>> {
    director_report_impl(
        film,
        supplied,
        &MotionDiagnosticsInput::default(),
        None,
        ctx,
    )
}

/// Builds the Director View with SAI-092 motion diagnostics
/// resolved from `motion` (see [`MotionDiagnosticsInput`]),
/// charging every measured frame and contact query to `ctx`.
pub fn director_report_with_motion_ctx(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    motion: &MotionDiagnosticsInput<'_>,
    ctx: &OperationContext,
) -> Result<DirectorReport, Box<dyn Error>> {
    director_report_impl(film, supplied, motion, None, ctx)
}

/// Builds the Director View embedding a measured finish
/// summary (SAI-192): the additive `finish_summary` field
/// carries the first divergent index and the
/// finish-only-failure flag of a
/// [`crate::finish::compare_finish_series`] comparison,
/// every pre-existing field unchanged. Certification
/// stays the comparison's own rule — eight measured
/// samples never certify an 84-frame interval.
pub fn director_report_with_finish_ctx(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    finish_summary: Option<crate::finish::FinishDirectorSummary>,
    ctx: &OperationContext,
) -> Result<DirectorReport, Box<dyn Error>> {
    director_report_impl(
        film,
        supplied,
        &MotionDiagnosticsInput::default(),
        finish_summary,
        ctx,
    )
}

/// Builds the Director View with an embedded finish
/// summary under an unlimited operation context.
pub fn director_report_with_finish(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    finish_summary: Option<crate::finish::FinishDirectorSummary>,
) -> Result<DirectorReport, Box<dyn Error>> {
    director_report_with_finish_ctx(
        film,
        supplied,
        finish_summary,
        &OperationContext::unlimited(),
    )
}

/// Builds the Director View with motion diagnostics under an
/// unlimited operation context.
pub fn director_report_with_motion(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    motion: &MotionDiagnosticsInput<'_>,
) -> Result<DirectorReport, Box<dyn Error>> {
    director_report_with_motion_ctx(film, supplied, motion, &OperationContext::unlimited())
}

fn director_report_impl(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    motion: &MotionDiagnosticsInput<'_>,
    finish_summary: Option<crate::finish::FinishDirectorSummary>,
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

    // Supplied observations validated against the film shot
    // clock and indexed by (montage, world); distinct subjects
    // at one frame merge, duplicates reject (SAI-121). A
    // supplied entry for a subject replaces the legacy measure
    // at that frame.
    let supplied_by_frame = validated_supplied_observations(film, supplied)?;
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
    // Origin accounting (SAI-121): who measured each subject,
    // kept apart so supplied provenance can never be merged
    // into the internal label (or the reverse) downstream.
    let mut supplied_measured_subjects: std::collections::BTreeSet<String> = Default::default();
    let mut internal_measured_subjects: std::collections::BTreeSet<String> = Default::default();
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
        let supplied_here = supplied_by_frame.get(&(frame, placement.world_frame));
        if let Some(supplied_frame) = supplied_here {
            for observation in &supplied_frame.observations {
                measured_subjects.insert(format!("{}:{}", placement.shot.id, observation.subject));
                supplied_measured_subjects
                    .insert(format!("{}:{}", placement.shot.id, observation.subject));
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
                observations.extend(supplied_frame.observations.iter().copied().cloned());
            }
            if let Some(legacy_ids) = legacy_subjects.get(placement.shot.id.as_str()) {
                for subject_id in legacy_ids {
                    if observations.iter().any(|o| &o.subject == subject_id) {
                        continue;
                    }
                    measured_subjects.insert(format!("{}:{}", placement.shot.id, subject_id));
                    internal_measured_subjects
                        .insert(format!("{}:{}", placement.shot.id, subject_id));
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
                        internal_measured_subjects
                            .insert(format!("{}:{}", placement.shot.id, subject_id));
                    }
                }
            }
        }
    }

    // SAI-077 evidence, consumed verbatim per shot. The evidence
    // key names the measuring backend, the document revision as
    // asset digest (procedural geometry carries no external
    // asset), the shot's declared camera and the ruling clock.
    // SAI-121: the key also records who produced the measures
    // per shot. Only evidence this surface measured itself may
    // claim the built-in Puerto backend, the revision digest or
    // the declared camera; supplied evidence records its
    // external origin with no claimed digest or camera, mixed
    // evidence names both origins, and a shot no origin
    // measured records missing evidence as missing.
    let mut evidence: Vec<ShotEvidence> = Vec::new();
    let mut evidence_by_shot: HashMap<String, String> = HashMap::new();
    let mut any_internal_evidence = false;
    let mut any_supplied_evidence = false;
    let mut any_missing_evidence = false;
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
            let shot_has_supplied = shot
                .subjects
                .iter()
                .any(|d| supplied_measured_subjects.contains(&format!("{}:{}", shot.id, d.id)));
            let shot_has_internal = shot
                .subjects
                .iter()
                .any(|d| internal_measured_subjects.contains(&format!("{}:{}", shot.id, d.id)));
            let origin = match (shot_has_supplied, shot_has_internal) {
                (true, true) => EvidenceOrigin::Mixed,
                (true, false) => EvidenceOrigin::SuppliedExternal,
                (false, true) => EvidenceOrigin::InternalGenerated,
                (false, false) => EvidenceOrigin::Missing,
            };
            match origin {
                EvidenceOrigin::Mixed | EvidenceOrigin::SuppliedExternal => {
                    any_supplied_evidence = true;
                }
                EvidenceOrigin::InternalGenerated => {
                    any_internal_evidence = true;
                }
                EvidenceOrigin::Missing => {
                    any_missing_evidence = true;
                }
                EvidenceOrigin::Unspecified => unreachable!("origin derived above"),
            }
            let key = match origin {
                EvidenceOrigin::InternalGenerated => EvidenceKey {
                    backend: DIRECTOR_INTERNAL_BACKEND.to_string(),
                    asset_digest: revision.clone(),
                    camera: format!("{}:camera_end_cm={}", shot.id, shot.camera_end_cm),
                    clock,
                    origin,
                },
                EvidenceOrigin::SuppliedExternal => EvidenceKey {
                    backend: DIRECTOR_SUPPLIED_BACKEND.to_string(),
                    asset_digest: String::new(),
                    camera: String::new(),
                    clock,
                    origin,
                },
                EvidenceOrigin::Mixed => EvidenceKey {
                    backend: DIRECTOR_MIXED_BACKEND.to_string(),
                    asset_digest: String::new(),
                    camera: String::new(),
                    clock,
                    origin,
                },
                EvidenceOrigin::Missing | EvidenceOrigin::Unspecified => EvidenceKey {
                    backend: String::new(),
                    asset_digest: String::new(),
                    camera: String::new(),
                    clock,
                    origin: EvidenceOrigin::Missing,
                },
            };
            let judged = assess_shot_evidence(
                shot.id.as_str(),
                &shot.subjects,
                &assess_frames,
                &windows,
                &key,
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
    let subjects_measured_supplied: Vec<String> = declared_pairs
        .iter()
        .filter(|pair| supplied_measured_subjects.contains(pair.as_str()))
        .cloned()
        .collect();
    let subjects_measured_internal: Vec<String> = declared_pairs
        .iter()
        .filter(|pair| internal_measured_subjects.contains(pair.as_str()))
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
    // SAI-092: resolve the motion diagnostics for the
    // retained samples (contact-aligned first) before
    // rendering, so the aligned sample can be drawn into
    // the same top view the payload numbers describe.
    let contact_world_frames: Vec<u32> = selected
        .iter()
        .map(|frame| film.locate(*frame).map(|p| p.world_frame))
        .collect::<Result<Vec<u32>, _>>()?;
    let motion_resolution =
        resolve_motion_diagnostics(film, motion, &contact_world_frames, top_bounds, ctx)?;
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
        let motion_sample_index = motion_resolution
            .aligned_by_world
            .get(&q.world_frame)
            .copied()
            .filter(|index| motion_resolution.retained.contains_key(index));
        let motion_sample =
            motion_sample_index.and_then(|index| motion_resolution.retained.get(&index));
        let mut top_buf = match motion_sample {
            Some(sample) => top_view_rgb_with_motion(&view, top_bounds, Some(sample)),
            None => top_view_rgb(&view, top_bounds),
        };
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
            motion_sample_index,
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
        notes.push("supplied_observations_validated_against_film_shot_clock");
        notes.push("supplied_observation_counts_validated");
    }
    if any_supplied_evidence {
        notes.push("supplied_evidence_origin_is_external_not_cpu_puerto");
    }
    if any_internal_evidence {
        notes.push("internal_evidence_origin_is_cpu_puerto");
    }
    if any_missing_evidence {
        notes.push("missing_evidence_origin_is_explicit");
    }
    if !declared_pairs.is_empty() {
        notes.push("declared_subjects_without_observations_are_unknown");
    }
    if rules.is_none() {
        notes.push("no_rules_declared_subjects_not_assessed");
    }
    notes.push("synchronized_rgb_top_view_actor_mask");
    notes.push("frame_time_overlay_burned_into_images");
    if motion_resolution.diagnostics.status == "not_run" {
        notes.push("motion_diagnostics_not_run_no_producer_supplied");
    } else {
        notes.push("motion_diagnostics_included");
    }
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
        motion_diagnostics: motion_resolution.diagnostics,
        finish_summary,
        scope: DirectorScope {
            measured_frames: total_frames,
            charged_frames: ctx.used().saturating_sub(charged_before),
            charge_limit: ctx.limit(),
            subjects_measured,
            subjects_unknown,
            subjects_measured_supplied,
            subjects_measured_internal,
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
    director_compare_report_impl(
        before,
        after,
        supplied_before,
        supplied_after,
        &MotionDiagnosticsInput::default(),
        &MotionDiagnosticsInput::default(),
        ctx,
    )
}

/// Builds a two-take Director View with SAI-092 motion
/// diagnostics resolved per take from the supplied producers.
pub fn director_compare_report_with_motion_ctx(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    motion_before: &MotionDiagnosticsInput<'_>,
    motion_after: &MotionDiagnosticsInput<'_>,
    ctx: &OperationContext,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    director_compare_report_impl(
        before,
        after,
        supplied_before,
        supplied_after,
        motion_before,
        motion_after,
        ctx,
    )
}

/// Builds a two-take Director View with motion diagnostics
/// under an unlimited operation context.
pub fn director_compare_report_with_motion(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    motion_before: &MotionDiagnosticsInput<'_>,
    motion_after: &MotionDiagnosticsInput<'_>,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    director_compare_report_with_motion_ctx(
        before,
        after,
        supplied_before,
        supplied_after,
        motion_before,
        motion_after,
        &OperationContext::unlimited(),
    )
}

fn director_compare_report_impl(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    motion_before: &MotionDiagnosticsInput<'_>,
    motion_after: &MotionDiagnosticsInput<'_>,
    ctx: &OperationContext,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    let before_report = director_report_impl(before, supplied_before, motion_before, None, ctx)?;
    let after_report = director_report_impl(after, supplied_after, motion_after, None, ctx)?;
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

/// Schema identifier of the alternatives index embedded in a
/// two-take Director View (SAI-160).
pub const ALTERNATIVES_INDEX_SCHEMA: &str = "saiakera.director-alternatives.v1";
/// Frame-measure source: the candidate's retained contact sheet.
pub const ALTERNATIVE_SOURCE_CONTACT: &str = "contact_sheet";
/// Frame-measure source: the candidate's comparison sample.
pub const ALTERNATIVE_SOURCE_SAMPLE: &str = "compare_sample";

/// One candidate (before or after take) of the alternatives
/// index: its native verdict and measurement coverage copied
/// verbatim from its [`DirectorReport`], so the offline page
/// and any permitted browser inspection return the same IDs
/// and coverage as the SDK surfaces that minted them.
#[derive(Clone, Debug, Serialize)]
pub struct AlternativeCandidate {
    /// `before` or `after`.
    pub role: &'static str,
    /// Film revision of this candidate.
    pub revision: String,
    /// Legacy verdict over the declared rules; absent when no
    /// rules were declared (nothing passes by default).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_passed: Option<bool>,
    /// Failed frames of the legacy verdict, when assessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_failed_frames: Option<u32>,
    /// First legacy failure, lifted verbatim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure: Option<film::FailurePoint>,
    /// Frames swept for subject observations (`scope`).
    pub measured_frames: u32,
    /// Total montage frames of the candidate film.
    pub total_frames: u32,
    /// Contact-sheet candidates before the cap.
    pub contact_sheet_candidates: u32,
    /// Retained contact frames.
    pub contact_frames_included: u32,
    pub contact_sheet_truncated: bool,
    /// Declared subjects this surface did not measure.
    pub subjects_unknown: Vec<String>,
    /// Declared subjects measured at least once.
    pub subjects_measured: Vec<String>,
}

/// Measured visibility of one candidate at one montage frame,
/// with the revision-bound still reference the SDK mints for
/// the same frame and revision
/// ([`crate::review::still_handle`]). Carries no image bytes:
/// the still itself stays in the candidate's contact sheet or
/// in the `lab --compare` sheet.
#[derive(Clone, Debug, Serialize)]
pub struct AlternativeFrameMeasure {
    pub shot: String,
    pub local_frame: u32,
    pub world_frame: u32,
    /// [`ALTERNATIVE_SOURCE_CONTACT`] or
    /// [`ALTERNATIVE_SOURCE_SAMPLE`].
    pub source: &'static str,
    /// Contact kind (`first_failure`, `reveal_start`,
    /// `shot_start`) or sample kind (`first_failure`,
    /// `valid_neighbor`, `cut`).
    pub kind: String,
    /// Legacy failure reason at this frame, when it breaches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Visible share of the silhouette, in percent.
    pub visible_pct: f64,
    /// Subject pixels seen at this instant.
    pub visible_px: u32,
    /// Subject pixels inside the frame at this instant.
    pub isolated_px: u32,
    /// Revision-bound still reference for this frame.
    pub still_ref: String,
    /// Render fingerprint, present for comparison samples.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_fingerprint: Option<String>,
}

/// One montage instant of the alternatives index: the same
/// selection in both candidates. An absent side means this
/// report retained no measure at that frame for that
/// candidate — its final visibility there has not been
/// measured in this report and is never shown as zero.
#[derive(Clone, Debug, Serialize)]
pub struct AlternativeFrame {
    pub montage_frame: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<AlternativeFrameMeasure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<AlternativeFrameMeasure>,
}

/// One SAI-153 selected event carried into the page verbatim:
/// stable event id, shot, montage/local/world frames, reason,
/// revision-bound evidence reference and matched still
/// reference, copied from the review report, never re-minted.
#[derive(Clone, Debug, Serialize)]
pub struct AlternativeEvent {
    pub event_id: String,
    pub shot: String,
    pub subject: String,
    pub montage: u32,
    pub local: u32,
    pub world: u32,
    pub reason: String,
    pub evidence_ref: String,
    /// Still reference of the same montage in the review
    /// report, when that report returned one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still_ref: Option<String>,
    pub pose_digest: String,
}

/// Bounded index of the two candidates of a Director compare,
/// embedded in the offline HTML so one keyboard (or permitted
/// WebMCP) selection names the same review frame in both
/// takes. Pure derivation over the already computed reports:
/// it measures and draws nothing, carries no image bytes, and
/// adds no rule over the comparison semantics.
#[derive(Clone, Debug, Serialize)]
pub struct AlternativesIndex {
    pub schema: &'static str,
    pub film: String,
    pub before_revision: String,
    pub after_revision: String,
    /// Exactly two candidates: before, then after.
    pub candidates: Vec<AlternativeCandidate>,
    /// Union of retained montage frames, ascending. A frame a
    /// side lacks stays absent on that side (not measured).
    pub frames: Vec<AlternativeFrame>,
    /// SAI-153 events, present only when a review report was
    /// supplied to the builder; empty (and omitted from the
    /// payload) for the plain Director compare.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<AlternativeEvent>,
    /// Candidates the review limit hid, disclosed verbatim.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub omitted_events: Vec<crate::review::OmittedEvent>,
    /// Revision the event references bind to, when events are
    /// present. Film candidate revisions above are a separate
    /// namespace; each reference is judged only against its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_revision: Option<String>,
    /// Exact review coverage claim, copied verbatim (named
    /// frames only; never a full-interval check).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_coverage: Option<crate::review::ReviewCoverage>,
}

fn alternative_candidate(role: &'static str, report: &DirectorReport) -> AlternativeCandidate {
    AlternativeCandidate {
        role,
        revision: report.revision.clone(),
        legacy_passed: report.legacy_verdict.as_ref().map(|v| v.passed),
        legacy_failed_frames: report.legacy_verdict.as_ref().map(|v| v.failed_frames),
        first_failure: report.first_failure.clone(),
        measured_frames: report.scope.measured_frames,
        total_frames: report.frames,
        contact_sheet_candidates: report.scope.contact_sheet_candidates,
        contact_frames_included: report.scope.contact_frames_included,
        contact_sheet_truncated: report.scope.contact_sheet_truncated,
        subjects_unknown: report.scope.subjects_unknown.clone(),
        subjects_measured: report.scope.subjects_measured.clone(),
    }
}

fn alternative_measure_contact(frame: &ContactFrame, revision: &str) -> AlternativeFrameMeasure {
    AlternativeFrameMeasure {
        shot: frame.shot.clone(),
        local_frame: frame.local_frame,
        world_frame: frame.world_frame,
        source: ALTERNATIVE_SOURCE_CONTACT,
        kind: frame.kind.to_string(),
        reason: frame.reason.map(str::to_string),
        visible_pct: frame.visible_pct,
        visible_px: frame.visible_px,
        isolated_px: frame.isolated_px,
        still_ref: crate::review::still_handle(frame.montage_frame, revision),
        render_fingerprint: None,
    }
}

fn alternative_measure_sample(sample: &SampleCompare, revision: &str) -> AlternativeFrameMeasure {
    AlternativeFrameMeasure {
        shot: sample.shot.clone(),
        local_frame: sample.local_frame,
        world_frame: sample.world_frame,
        source: ALTERNATIVE_SOURCE_SAMPLE,
        kind: sample.kind.to_string(),
        reason: sample.reason.map(str::to_string),
        visible_pct: sample.visible_pct,
        visible_px: sample.measurement.visible_px,
        isolated_px: sample.measurement.isolated_px,
        still_ref: crate::review::still_handle(sample.montage_frame, revision),
        render_fingerprint: Some(sample.render_fingerprint.clone()),
    }
}

fn alternatives_index_impl(
    compare: &DirectorCompareReport,
    review: Option<&crate::review::ReviewReport>,
) -> AlternativesIndex {
    let mut frames: std::collections::BTreeMap<u32, AlternativeFrame> =
        std::collections::BTreeMap::new();
    for frame in &compare.before.contact_sheet {
        frames
            .entry(frame.montage_frame)
            .or_insert(AlternativeFrame {
                montage_frame: frame.montage_frame,
                before: None,
                after: None,
            })
            .before = Some(alternative_measure_contact(frame, &compare.before.revision));
    }
    for frame in &compare.after.contact_sheet {
        frames
            .entry(frame.montage_frame)
            .or_insert(AlternativeFrame {
                montage_frame: frame.montage_frame,
                before: None,
                after: None,
            })
            .after = Some(alternative_measure_contact(frame, &compare.after.revision));
    }
    // Samples fill only instants the contact sheet did not
    // retain for that candidate; a retained still wins because
    // the Director page already carries its synchronized views.
    for sample in &compare.compare.samples {
        let entry = frames
            .entry(sample.montage_frame)
            .or_insert(AlternativeFrame {
                montage_frame: sample.montage_frame,
                before: None,
                after: None,
            });
        match sample.revision {
            "before" if entry.before.is_none() => {
                entry.before = Some(alternative_measure_sample(sample, &compare.before.revision));
            }
            "after" if entry.after.is_none() => {
                entry.after = Some(alternative_measure_sample(sample, &compare.after.revision));
            }
            _ => {}
        }
    }
    let (events, omitted_events, review_revision, review_coverage) = match review {
        Some(review) => {
            let events = review
                .events
                .iter()
                .map(|event| AlternativeEvent {
                    event_id: event.event_id.clone(),
                    shot: event.shot.clone(),
                    subject: event.subject.clone(),
                    montage: event.montage,
                    local: event.local,
                    world: event.world,
                    reason: event.reason.clone(),
                    evidence_ref: event.evidence_ref.clone(),
                    still_ref: review
                        .stills
                        .iter()
                        .find(|still| still.montage == event.montage)
                        .map(|still| still.reference.clone()),
                    pose_digest: event.pose_digest.clone(),
                })
                .collect();
            (
                events,
                review.omitted.clone(),
                Some(review.revision.clone()),
                Some(review.coverage.clone()),
            )
        }
        None => (Vec::new(), Vec::new(), None, None),
    };
    AlternativesIndex {
        schema: ALTERNATIVES_INDEX_SCHEMA,
        film: compare.compare.film.clone(),
        before_revision: compare.before.revision.clone(),
        after_revision: compare.after.revision.clone(),
        candidates: vec![
            alternative_candidate("before", &compare.before),
            alternative_candidate("after", &compare.after),
        ],
        frames: frames.into_values().collect(),
        events,
        omitted_events,
        review_revision,
        review_coverage,
    }
}

/// Derives the alternatives index of a two-take Director
/// compare (SAI-160): both candidates with their native
/// verdicts and coverage, and the union of retained review
/// frames with the measured side of each. Pure: it copies
/// already computed measures and mints only the SDK still
/// handles of those frames; it measures and draws nothing.
pub fn alternatives_index(compare: &DirectorCompareReport) -> AlternativesIndex {
    alternatives_index_impl(compare, None)
}

/// Derives the alternatives index plus the SAI-153 event
/// references of a review report, copied verbatim (event ids,
/// evidence references, matched still references and the
/// exact coverage claim). References are never re-minted or
/// repaired here: a reference bound to a moved-on revision
/// travels stale and is denied at inspection time.
pub fn alternatives_index_with_review(
    compare: &DirectorCompareReport,
    review: &crate::review::ReviewReport,
) -> AlternativesIndex {
    alternatives_index_impl(compare, Some(review))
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

/// Writes the Director View with SAI-092 motion diagnostics
/// to a new destination under `ctx` and returns the report.
pub fn write_director_with_motion_ctx(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    motion: &MotionDiagnosticsInput<'_>,
    path: &str,
    ctx: &OperationContext,
) -> Result<DirectorReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let report = director_report_with_motion_ctx(film, supplied, motion, ctx)?;
    let data = json!({"director": report});
    check_director_payload_size(&data)?;
    write_payload_html(&data, path)?;
    Ok(report)
}

/// Writes the Director View with motion diagnostics to a new
/// destination under an unlimited context.
pub fn write_director_with_motion(
    film: &Film,
    supplied: &[FilmSubjectFrameObservation],
    motion: &MotionDiagnosticsInput<'_>,
    path: &str,
) -> Result<DirectorReport, Box<dyn Error>> {
    write_director_with_motion_ctx(film, supplied, motion, path, &OperationContext::unlimited())
}

/// Writes a two-take Director View with per-take motion
/// diagnostics to a new destination under `ctx` and returns
/// the computed report.
#[allow(clippy::too_many_arguments)]
pub fn write_director_compare_with_motion_ctx(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    motion_before: &MotionDiagnosticsInput<'_>,
    motion_after: &MotionDiagnosticsInput<'_>,
    path: &str,
    ctx: &OperationContext,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let report = director_compare_report_with_motion_ctx(
        before,
        after,
        supplied_before,
        supplied_after,
        motion_before,
        motion_after,
        ctx,
    )?;
    let index = alternatives_index(&report);
    let data = json!({"director_compare": report, "alternatives": index});
    check_director_payload_size(&data)?;
    write_payload_html(&data, path)?;
    Ok(report)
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
    write_director_compare_with_review_ctx(
        before,
        after,
        supplied_before,
        supplied_after,
        None,
        path,
        ctx,
    )
}

/// Writes a two-take Director View whose alternatives index
/// also carries the event references of `review`, when one is
/// supplied (SAI-160): the offline page then selects the same
/// events by keyboard and by permitted browser inspection,
/// with the review coverage copied verbatim. References travel
/// exactly as the review minted them; nothing is drawn,
/// measured or published beyond the sheet itself.
#[allow(clippy::too_many_arguments)]
pub fn write_director_compare_with_review_ctx(
    before: &Film,
    after: &Film,
    supplied_before: &[FilmSubjectFrameObservation],
    supplied_after: &[FilmSubjectFrameObservation],
    review: Option<&crate::review::ReviewReport>,
    path: &str,
    ctx: &OperationContext,
) -> Result<DirectorCompareReport, Box<dyn Error>> {
    if std::path::Path::new(path).exists() {
        return Err("The destination already exists".into());
    }
    let report =
        director_compare_report_with_ctx(before, after, supplied_before, supplied_after, ctx)?;
    let index = match review {
        Some(review) => alternatives_index_with_review(&report, review),
        None => alternatives_index(&report),
    };
    let data = json!({"director_compare": report, "alternatives": index});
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

    fn supplied_frame(
        shot: &str,
        montage: u32,
        local: u32,
        world: u32,
        observations: Vec<SubjectObservation>,
    ) -> FilmSubjectFrameObservation {
        FilmSubjectFrameObservation {
            montage: crate::film::MontageFrame(montage),
            shot: shot.into(),
            local: crate::film::LocalFrame(local),
            world: crate::film::WorldFrame(world),
            observations,
        }
    }

    fn supplied_clean(subject: &str) -> SubjectObservation {
        SubjectObservation {
            subject: subject.into(),
            isolated_px: 10_000,
            visible_px: 10_000,
            clipped: false,
            occluders: Vec::new(),
        }
    }

    fn supplied_hidden(subject: &str) -> SubjectObservation {
        SubjectObservation {
            subject: subject.into(),
            isolated_px: 10_000,
            visible_px: 0,
            clipped: false,
            occluders: Vec::new(),
        }
    }

    fn shot_evidence<'a>(report: &'a DirectorReport, shot: &str) -> &'a ShotEvidence {
        report
            .evidence
            .iter()
            .find(|e| e.shot == shot)
            .unwrap_or_else(|| panic!("evidence for shot {shot}"))
    }

    /// SAI-192 AC2: the finish summary embeds additively —
    /// a report without it serializes byte-identically to
    /// before, a report with it differs only by the new
    /// field, and the 84-sample certification rule travels
    /// with the summary instead of being softened by the
    /// embedding.
    #[test]
    fn sai192_director_report_embeds_finish_summary_additively() {
        let film = abc_film(400);
        let plain = director_report(&film, &[]).unwrap();
        assert!(plain.finish_summary.is_none());
        let plain_json = serde_json::to_value(&plain).unwrap();
        assert!(
            plain_json.get("finish_summary").is_none(),
            "absent summary stays absent: {plain_json}"
        );

        let summary = crate::finish::FinishDirectorSummary {
            schema: crate::finish::FINISH_SCHEMA,
            baseline_verdict: "pass",
            finish_verdict: "fail",
            finish_only_failure: true,
            first_divergent_index: Some(2),
            measured_samples: 8,
            required_samples: Some(84),
            covers_all_frames: false,
            certified: false,
            unverified_effects: vec![crate::finish::UNVERIFIED_COVERAGE],
            measured_min_visible_pct: 90,
            notes: vec!["finish_only_failure"],
        };
        let with_finish = director_report_with_finish(&film, &[], Some(summary)).unwrap();
        assert_eq!(
            with_finish
                .finish_summary
                .as_ref()
                .unwrap()
                .first_divergent_index,
            Some(2)
        );
        assert!(
            with_finish
                .finish_summary
                .as_ref()
                .unwrap()
                .finish_only_failure
        );
        assert!(!with_finish.finish_summary.as_ref().unwrap().certified);

        let mut with_json = serde_json::to_value(&with_finish).unwrap();
        let embedded = with_json
            .as_object_mut()
            .unwrap()
            .remove("finish_summary")
            .expect("embedded summary");
        assert_eq!(embedded["first_divergent_index"], 2);
        assert_eq!(embedded["finish_only_failure"], true);
        assert_eq!(embedded["required_samples"], 84);
        assert_eq!(embedded["certified"], false);
        assert_eq!(
            serde_json::Value::Object(with_json.as_object().unwrap().clone()),
            plain_json,
            "every pre-existing field is unchanged by the embedding"
        );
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
    fn sai121_supplied_observations_must_match_the_film_shot_clock() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration(
            "cast",
            &["hero", "partner"],
            &[ConstraintKind::RevealVisibility],
        )];
        // Montage 102 in shot B is local 42 at world 72 (the
        // SAI-079 boundary value): the valid entry reports.
        let valid = supplied_frame("B", 102, 42, 72, vec![supplied_clean("cast")]);
        assert!(director_report(&film, &[valid]).is_ok());
        // Every contradictory coordinate rejects before judging:
        // stale world, wrong shot, wrong local, out of range.
        let rejected = [
            (
                "stale world",
                supplied_frame("B", 102, 42, 73, vec![supplied_clean("cast")]),
                "contradicts the film shot clock",
            ),
            (
                "wrong shot",
                supplied_frame("A", 102, 42, 72, vec![supplied_clean("cast")]),
                "contradicts the film shot clock",
            ),
            (
                "wrong local",
                supplied_frame("B", 102, 41, 72, vec![supplied_clean("cast")]),
                "contradicts the film shot clock",
            ),
            (
                "out of range",
                supplied_frame("B", 999, 42, 72, vec![supplied_clean("cast")]),
                "outside the film",
            ),
        ];
        for (name, bad, marker) in rejected {
            let err = director_report(&film, &[bad]).unwrap_err().to_string();
            assert!(err.contains(marker), "{name}: {err}");
        }
    }

    #[test]
    fn sai121_duplicate_supplied_subject_rejected_and_distinct_subjects_merge() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![
            director_declaration(
                "cast",
                &["hero", "partner"],
                &[ConstraintKind::RevealVisibility],
            ),
            director_declaration("crew", &["hero"], &[ConstraintKind::RevealVisibility]),
        ];
        // Same (montage, world, subject) twice — across entries
        // or inside one — rejects instead of letting the later
        // entry silently overwrite the earlier one.
        let duplicate_entries = vec![
            supplied_frame("B", 102, 42, 72, vec![supplied_hidden("cast")]),
            supplied_frame("B", 102, 42, 72, vec![supplied_clean("cast")]),
        ];
        let err = director_report(&film, &duplicate_entries)
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate supplied observation"), "{err}");
        let duplicate_inside = vec![supplied_frame(
            "B",
            102,
            42,
            72,
            vec![supplied_clean("cast"), supplied_clean("cast")],
        )];
        let err = director_report(&film, &duplicate_inside)
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate supplied observation"), "{err}");

        // Distinct subjects at the same frame merge from two
        // entries, one entry, or either order into identical
        // evidence (AC3 order independence).
        let cast_entry = supplied_frame("B", 102, 42, 72, vec![supplied_clean("cast")]);
        let crew_entry = supplied_frame("B", 102, 42, 72, vec![supplied_clean("crew")]);
        let merged = supplied_frame(
            "B",
            102,
            42,
            72,
            vec![supplied_clean("crew"), supplied_clean("cast")],
        );
        let forward = director_report(&film, &[cast_entry.clone(), crew_entry.clone()]).unwrap();
        let reversed = director_report(&film, &[crew_entry, cast_entry]).unwrap();
        let single = director_report(&film, &[merged]).unwrap();
        assert_eq!(forward.evidence, reversed.evidence);
        assert_eq!(forward.evidence, single.evidence);
        for subject in ["B:cast", "B:crew"] {
            assert!(
                forward
                    .scope
                    .subjects_measured_supplied
                    .contains(&subject.to_string()),
                "{subject} supplied-measured: {:?}",
                forward.scope.subjects_measured_supplied
            );
        }
    }

    #[test]
    fn sai129_director_rejects_impossible_supplied_counts_before_evaluation() {
        use crate::planner::evidence::IMPOSSIBLE_OBSERVATION_COUNTS;

        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration(
            "cast",
            &["hero", "partner"],
            &[ConstraintKind::RevealVisibility],
        )];
        let supplied_counts = |subject: &str,
                               isolated_px: u32,
                               visible_px: u32,
                               clipped: bool,
                               occluders: Vec<OccluderShare>| {
            SubjectObservation {
                subject: subject.into(),
                isolated_px,
                visible_px,
                clipped,
                occluders,
            }
        };
        let one = |observation: SubjectObservation| {
            vec![supplied_frame("B", 102, 42, 72, vec![observation])]
        };

        // Valid controls keep verdict, diagnostic and source:
        // 80/100 fails occluded at the probe scale, 100/100
        // passes, both under the supplied-external origin.
        // Shot B sweeps montage 60..120 (world 30..90), so the
        // reveal window (world >= 72) is montage 102..120 and
        // every applicable frame needs its supplied measure.
        let reveal_sweep = |visible_px: u32| {
            (102_u32..120)
                .map(|montage| {
                    supplied_frame(
                        "B",
                        montage,
                        montage - 60,
                        montage - 30,
                        vec![supplied_counts("cast", 100, visible_px, false, vec![])],
                    )
                })
                .collect::<Vec<_>>()
        };
        for (visible, verdict, reason) in
            [(80_u32, "fail", Some("occluded")), (100_u32, "pass", None)]
        {
            let report = director_report(&film, &reveal_sweep(visible)).unwrap();
            let judged = shot_evidence(&report, "B");
            assert_eq!(judged.key.origin, EvidenceOrigin::SuppliedExternal);
            assert_eq!(judged.key.backend, DIRECTOR_SUPPLIED_BACKEND);
            assert_eq!(judged.verdict.name(), verdict, "visible={visible}");
            let cast = subject_evidence(&report, "B", "cast");
            let reveal = cast
                .cells
                .iter()
                .find(|c| c.constraint.name() == "reveal_visibility")
                .unwrap();
            assert_eq!(reveal.reason, reason, "visible={visible}");
            assert!(
                report
                    .scope
                    .subjects_measured_supplied
                    .contains(&"B:cast".to_string()),
                "visible={visible}"
            );
            assert!(
                report
                    .scope
                    .notes
                    .contains(&"supplied_observation_counts_validated"),
                "visible={visible}"
            );
        }

        // Impossible counts reject the whole report before
        // evaluation, keeping index, shot, subject, frame,
        // stable code and the offending numbers.
        let impossible: Vec<SubjectObservation> = vec![
            supplied_counts("cast", 100, 200, false, vec![]),
            supplied_counts("cast", 0, 1, false, vec![]),
            supplied_counts("cast", 0, 0, true, vec![]),
            supplied_counts(
                "cast",
                100,
                100,
                false,
                vec![OccluderShare {
                    by: "pillar-1".into(),
                    px: 0,
                    depth_cm: 100,
                }],
            ),
            supplied_counts(
                "cast",
                100,
                80,
                false,
                vec![OccluderShare {
                    by: "pillar-1".into(),
                    px: 50,
                    depth_cm: 100,
                }],
            ),
        ];
        for bad in &impossible {
            let err = director_report(&film, &one(bad.clone()))
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(IMPOSSIBLE_OBSERVATION_COUNTS),
                "{bad:?}: {err}"
            );
            assert!(err.contains("supplied observation 0"), "{err}");
            assert!(err.contains("shot B subject cast"), "{err}");
            assert!(err.contains("montage 102 world 72"), "{err}");
        }
        let err = director_report(
            &film,
            &one(supplied_counts("cast", 100, 200, false, vec![])),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("visible_px 200 exceeds isolated_px 100"),
            "{err}"
        );

        // A subject this shot did not declare belongs to no
        // requested subject and rejects before evaluation.
        let err = director_report(
            &film,
            &one(supplied_counts("ghost", 100, 100, false, vec![])),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(UNKNOWN_OBSERVATION_SUBJECT), "{err}");
        assert!(err.contains("subject ghost"), "{err}");
        assert!(err.contains("montage 102 world 72"), "{err}");

        // Duplicate supplied frames keep the SAI-121 rejection.
        let duplicate = vec![
            supplied_frame("B", 102, 42, 72, vec![supplied_clean("cast")]),
            supplied_frame("B", 102, 42, 72, vec![supplied_clean("cast")]),
        ];
        let err = director_report(&film, &duplicate).unwrap_err().to_string();
        assert!(err.contains("duplicate supplied observation"), "{err}");

        // Valid occluder accounting still evaluates: shares
        // summing to isolated - visible fail as ordinary
        // occlusion, naming the occluder.
        let accounted = supplied_counts(
            "cast",
            100,
            80,
            false,
            vec![OccluderShare {
                by: "pillar-1".into(),
                px: 20,
                depth_cm: 250,
            }],
        );
        let report = director_report(&film, &one(accounted)).unwrap();
        assert_eq!(shot_evidence(&report, "B").verdict.name(), "fail");
        let cast = subject_evidence(&report, "B", "cast");
        let reveal = cast
            .cells
            .iter()
            .find(|c| c.constraint.name() == "reveal_visibility")
            .unwrap();
        assert_eq!(reveal.reason, Some("occluded"));
        assert!(
            report
                .occlusions
                .iter()
                .any(|o| o.occluder == "pillar-1" && o.occluded_px == 20)
        );

        // Zero and absent evidence stay unknown under a
        // missing origin — never a supplied pass.
        let missing = director_report(&film, &[]).unwrap();
        assert_eq!(
            shot_evidence(&missing, "B").key.origin,
            EvidenceOrigin::Missing
        );
        assert!(!shot_evidence(&missing, "B").passed());
        assert_eq!(
            subject_evidence(&missing, "B", "cast").verdict.name(),
            "unknown"
        );
        let absent_frame = vec![supplied_frame("B", 102, 42, 72, Vec::new())];
        let absent = director_report(&film, &absent_frame).unwrap();
        assert_eq!(
            shot_evidence(&absent, "B").key.origin,
            EvidenceOrigin::Missing
        );
        assert!(!shot_evidence(&absent, "B").passed());
        assert_eq!(
            subject_evidence(&absent, "B", "cast").verdict.name(),
            "unknown"
        );
    }

    #[test]
    fn sai121_time_mapping_collision_keeps_both_frames_and_stale_world_rejects() {
        let mut film = abc_film(400);
        film.shots[1].subjects = vec![director_declaration("cast", &["hero", "partner"], &[])];
        // Shot B at half rate under Hold: local 42 and 43 both
        // sample world 51 (30 + floor(local / 2)), so distinct
        // montage frames share one world frame.
        film.shots[1].time_mapping = Some(crate::film::ShotTimeMapping {
            interpolation: crate::film::Interpolation::Hold,
            segments: vec![crate::film::TimeSegment {
                local_start: 0,
                local_end: 60,
                rate: crate::film::TimeRate {
                    numerator: 1,
                    denominator: 2,
                },
                world_at_start: 30,
            }],
        });
        assert_eq!(
            film.shots[1].world_of_local(crate::film::LocalFrame(42)),
            Some(crate::film::WorldFrame(51))
        );
        assert_eq!(
            film.shots[1].world_of_local(crate::film::LocalFrame(43)),
            Some(crate::film::WorldFrame(51))
        );
        // Stale: world 72 is where the legacy identity clock
        // put montage 102 before the mapping; under the mapping
        // that claim contradicts the shot clock and cannot
        // reach a verdict.
        let stale = supplied_frame("B", 102, 42, 72, vec![supplied_clean("cast")]);
        let err = director_report(&film, &[stale]).unwrap_err().to_string();
        assert!(err.contains("contradicts the film shot clock"), "{err}");
        // Both colliding frames are distinct (montage, world)
        // keys: neither overwrites the other, in either order.
        let first = supplied_frame("B", 102, 42, 51, vec![supplied_clean("cast")]);
        let second = supplied_frame("B", 103, 43, 51, vec![supplied_hidden("cast")]);
        let forward = director_report(&film, &[first.clone(), second.clone()]).unwrap();
        let reversed = director_report(&film, &[second, first]).unwrap();
        assert_eq!(forward.evidence, reversed.evidence);
        assert!(
            forward
                .scope
                .subjects_measured_supplied
                .contains(&"B:cast".to_string())
        );
        assert_eq!(
            shot_evidence(&forward, "B").key.origin,
            EvidenceOrigin::SuppliedExternal
        );
    }

    #[test]
    fn sai121_evidence_origin_distinguishes_supplied_internal_mixed_and_missing() {
        // Internal only: the legacy probe subject is measured
        // by this surface and keeps the cpu-puerto identity.
        let mut internal_film = abc_film(400);
        internal_film.shots[1].subjects = vec![director_declaration("probe", &["probe"], &[])];
        let internal = director_report(&internal_film, &[]).unwrap();
        let key = &shot_evidence(&internal, "B").key;
        assert_eq!(key.origin, EvidenceOrigin::InternalGenerated);
        assert_eq!(key.backend, DIRECTOR_INTERNAL_BACKEND);
        assert_eq!(key.asset_digest, internal.revision);
        assert!(key.camera.contains("camera_end_cm=400"), "{}", key.camera);
        assert!(key.is_complete());
        assert!(
            internal
                .scope
                .subjects_measured_internal
                .contains(&"B:probe".to_string())
        );
        assert!(internal.scope.subjects_measured_supplied.is_empty());
        assert!(
            internal
                .scope
                .notes
                .contains(&"internal_evidence_origin_is_cpu_puerto")
        );

        // Supplied only: external measures never claim the
        // built-in backend, revision digest or camera.
        let mut supplied_film = abc_film(400);
        supplied_film.shots[1].subjects = vec![director_declaration(
            "cast",
            &["hero", "partner"],
            &[ConstraintKind::RevealVisibility],
        )];
        let supplied = vec![supplied_frame(
            "B",
            102,
            42,
            72,
            vec![supplied_clean("cast")],
        )];
        let external = director_report(&supplied_film, &supplied).unwrap();
        let key = &shot_evidence(&external, "B").key;
        assert_eq!(key.origin, EvidenceOrigin::SuppliedExternal);
        assert_eq!(key.backend, DIRECTOR_SUPPLIED_BACKEND);
        assert_ne!(key.backend, "cpu-puerto");
        assert!(key.asset_digest.is_empty());
        assert!(key.camera.is_empty());
        assert!(!key.is_complete(), "no claimed camera/digest: {key:?}");
        assert!(
            external
                .scope
                .subjects_measured_supplied
                .contains(&"B:cast".to_string())
        );
        assert!(
            !external
                .scope
                .subjects_measured_internal
                .contains(&"B:cast".to_string())
        );
        assert!(
            external
                .scope
                .notes
                .contains(&"supplied_evidence_origin_is_external_not_cpu_puerto")
        );

        // Mixed: legacy probe measured internally plus a
        // supplied cast observation in the same shot.
        let mut mixed_film = supplied_film.clone();
        mixed_film.shots[1]
            .subjects
            .push(director_declaration("probe", &["probe"], &[]));
        let mixed = director_report(&mixed_film, &supplied).unwrap();
        let key = &shot_evidence(&mixed, "B").key;
        assert_eq!(key.origin, EvidenceOrigin::Mixed);
        assert_eq!(key.backend, DIRECTOR_MIXED_BACKEND);
        assert_ne!(key.backend, "cpu-puerto");
        assert!(!key.is_complete());
        assert!(
            mixed
                .scope
                .subjects_measured_internal
                .contains(&"B:probe".to_string())
        );
        assert!(
            mixed
                .scope
                .subjects_measured_supplied
                .contains(&"B:cast".to_string())
        );

        // Missing: a declared subject nobody measured records
        // missing evidence as itself, never as internal.
        let mut missing_film = abc_film(400);
        missing_film.shots[1].subjects = vec![director_declaration("ghost", &["hero"], &[])];
        let missing = director_report(&missing_film, &[]).unwrap();
        let judged = shot_evidence(&missing, "B");
        assert_eq!(judged.key.origin, EvidenceOrigin::Missing);
        assert!(judged.key.backend.is_empty());
        assert!(!judged.passed());
        assert!(
            missing
                .scope
                .subjects_unknown
                .contains(&"B:ghost".to_string())
        );
        assert!(
            missing
                .scope
                .notes
                .contains(&"missing_evidence_origin_is_explicit")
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
            rgb_buf
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|p| **p == bar)
                .count()
                > 1_000,
            "overlay bar present"
        );
        // Burning is deterministic.
        let mut again = plain.clone();
        burn_overlay(&mut again, W, H, "F102 L42 W72 4.25S RGB");
        assert_eq!(again, rgb_buf);
        // The top view draws the subject disc and the pier footprint.
        let top_plain = top_view_rgb(&view, b);
        let orange = top_plain
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| p[0] > 200 && (80..=180).contains(&p[1]) && p[2] < 120)
            .count();
        assert!(orange > 100, "subject disc drawn: {orange}");
        let pier = top_plain
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == MASK_PIER)
            .count()
            + top_plain
                .as_chunks::<3>()
                .0
                .iter()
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

    // -----------------------------------------------------------------
    // SAI-092 motion diagnostics in Director View. Fixtures reuse
    // the SAI-089/090 chain shape (b0 -> b1 revolute-Z, 1 m link)
    // produced by the real directed-bake and transition seams;
    // expected values below are hand arithmetic over those
    // resolved samples, never lab-internal recomputation.
    // -----------------------------------------------------------------
    use crate::geometry::Radian;
    use crate::motion::bake::{BakeLimits, DirectedBakeRequest, MotionTrack, bake_directed};
    use crate::motion::clip::{ClipDef, ClipId, Keyframe, LoopMode, RootMotionPolicy};
    use crate::motion::ik::IkCause;
    use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig};
    use crate::motion::transition::{IntervalSpec, TransitionSpec, resolve_transition};

    const SAI092_DT: f32 = 1.0 / 60.0;

    fn sai092_chain_rig() -> Rig {
        Rig {
            bones: vec![
                Bone::new("b0", "i-b0", None, [Meter(0.0), Meter(0.0), Meter(0.0)]),
                Bone::new(
                    "b1",
                    "i-b1",
                    Some(BoneId::new("b0")),
                    [Meter(1.0), Meter(0.0), Meter(0.0)],
                ),
            ],
            joints: vec![Joint {
                id: JointId::new("j1"),
                parent_bone: BoneId::new("b0"),
                child_bone: BoneId::new("b1"),
                kind: JointKind::Revolute {
                    axis: [0.0, 0.0, 1.0],
                    min: Radian(-std::f32::consts::PI),
                    max: Radian(std::f32::consts::PI),
                },
            }],
            attachments: Vec::new(),
        }
    }

    fn sai092_root(x: f32, y: f32, z: f32) -> Affine3 {
        Affine3 {
            linear: glam::Mat3::IDENTITY,
            translation: Vec3::new(x, y, z),
        }
    }

    /// Directed sweep track (0 -> 40 degrees on j1) plus the
    /// rig, three collider templates placed at sample 0
    /// (a penetrating cross-actor pair on b1) and caller
    /// masses b0=2 kg, b1=1 kg.
    fn sai092_scene(
        root: Affine3,
        world_origin: u32,
        steps: u64,
        sweep_seconds: f32,
    ) -> (
        MotionTrack,
        Rig,
        Vec<MotionColliderTemplate>,
        Vec<(String, f32)>,
    ) {
        let rig = sai092_chain_rig();
        let clip = ClipDef::new(
            ClipId::new("sai092-sweep"),
            sweep_seconds,
            LoopMode::Once,
            RootMotionPolicy::External,
            vec![
                Keyframe::new(0.0, Pose::rest()),
                Keyframe::new(
                    sweep_seconds,
                    Pose::rest().with_angle("j1", Radian::from_degrees(40.0)),
                ),
            ],
        );
        let request = DirectedBakeRequest::new("rev-sai092", rig.clone(), clip, SAI092_DT, steps)
            .with_placement(root, world_origin);
        let track = bake_directed(&request, &BakeLimits::default()).unwrap();
        let sample0 = track.sample_exact(0).unwrap();
        let b0 = Vec3::from_array(sample0.body("b0").unwrap().translation);
        let b1 = Vec3::from_array(sample0.body("b1").unwrap().translation);
        let templates = vec![
            MotionColliderTemplate::new(
                "b0",
                Collider::sphere("c-b0", "rig", None, b0, Meter(0.08)).unwrap(),
            ),
            MotionColliderTemplate::new(
                "b1",
                Collider::sphere("c-b1a", "rig", None, b1, Meter(0.08)).unwrap(),
            ),
            MotionColliderTemplate::new(
                "b1",
                Collider::sphere(
                    "c-b1b",
                    "other",
                    None,
                    b1 + Vec3::new(0.1, 0.0, 0.0),
                    Meter(0.08),
                )
                .unwrap(),
            ),
        ];
        let weights = vec![("b0".to_string(), 2.0f32), ("b1".to_string(), 1.0f32)];
        (track, rig, templates, weights)
    }

    /// Kinematic-only two-interval transition (resolves in
    /// every build): boundary at sample 60, no ground declared.
    fn sai092_transition_report() -> crate::motion::transition::ResidualReport {
        let root = sai092_root(0.0, 2.0, 0.0);
        let directed = |clip: ClipDef, steps: u64| {
            DirectedBakeRequest::new("rev-sai092", sai092_chain_rig(), clip, SAI092_DT, steps)
                .with_placement(root, 0)
        };
        let sweep_hold = ClipDef::new(
            ClipId::new("sai092-hold"),
            1.0,
            LoopMode::Once,
            RootMotionPolicy::External,
            vec![
                Keyframe::new(0.0, Pose::rest()),
                Keyframe::new(
                    0.5,
                    Pose::rest().with_angle("j1", Radian::from_degrees(40.0)),
                ),
                Keyframe::new(
                    1.0,
                    Pose::rest().with_angle("j1", Radian::from_degrees(40.0)),
                ),
            ],
        );
        let hold40 = ClipDef::new(
            ClipId::new("sai092-constant"),
            0.5,
            LoopMode::Once,
            RootMotionPolicy::External,
            vec![
                Keyframe::new(
                    0.0,
                    Pose::rest().with_angle("j1", Radian::from_degrees(40.0)),
                ),
                Keyframe::new(
                    0.5,
                    Pose::rest().with_angle("j1", Radian::from_degrees(40.0)),
                ),
            ],
        );
        let spec = TransitionSpec::new(
            "rev-sai092",
            vec![
                IntervalSpec::kinematic(directed(sweep_hold, 60)),
                IntervalSpec::kinematic(directed(hold40, 30)),
            ],
            SAI092_DT,
        );
        resolve_transition(&spec, &BakeLimits::default())
            .unwrap()
            .report
    }

    #[test]
    fn sai092_motion_payload_contains_bones_limits_contacts_residuals_and_clocks() {
        let film = abc_film(400);
        let (track, rig, templates, weights) = sai092_scene(sai092_root(0.0, 1.0, 0.0), 0, 60, 1.0);
        let residuals = sai092_transition_report();
        let ik = IkSolution {
            pose: Pose::rest(),
            achieved_position: Vec3::new(0.9, 1.0, 0.0),
            residual: Vec3::new(0.1, 0.0, 0.0),
            residual_distance: 0.1,
            orientation_residual: None,
            causes: vec![IkCause::TooFar],
            reached: false,
        };
        let input = MotionDiagnosticsInput {
            track: Some(&track),
            rig: Some(&rig),
            collider_templates: &templates,
            residuals: Some(&residuals),
            ik: Some(&ik),
            ground_y_m: Some(0.0),
            mass_weights_kg: &weights,
        };
        let report = director_report_with_motion(&film, &[], &input).unwrap();
        let md = &report.motion_diagnostics;
        assert_eq!(md.status, "measured");
        // Clocks: film montage/world plus the track simulation clock.
        assert_eq!(md.clocks.montage_frames, 180);
        assert_eq!(md.clocks.world_frame_min, 0);
        assert_eq!(md.clocks.world_frame_max_exclusive, 120);
        let sim = md.clocks.simulation.as_ref().expect("simulation clock");
        assert!((sim.dt_secs - SAI092_DT).abs() < 1e-9);
        assert_eq!(sim.world_origin, 0);
        assert_eq!(sim.sample_count, 61);
        assert_eq!(sim.source_kind, "directed");
        assert_eq!(sim.body_ids, ["b0", "b1"]);
        assert_eq!(sim.provenance, MOTION_DECLARED);
        // Declared bones and joint limits, verbatim.
        let bones = md.bones.as_ref().expect("declared bones");
        assert_eq!(bones.len(), 2);
        assert_eq!(bones[1].id, "b1");
        assert_eq!(bones[1].parent.as_deref(), Some("b0"));
        let limits = md.joint_limits.as_ref().expect("declared limits");
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].joint, "j1");
        assert_eq!(limits[0].kind, "revolute");
        assert!((limits[0].min.unwrap() + std::f32::consts::PI).abs() < 1e-6);
        assert!((limits[0].max.unwrap() - std::f32::consts::PI).abs() < 1e-6);
        assert_eq!(md.scope.joint_limit_status, "not_run");
        assert!(
            md.notes
                .contains(&"joint_pose_values_not_stored_in_track_limits_not_run")
        );
        assert!(
            md.notes
                .contains(&"sample_addressing_world_frame_minus_world_origin")
        );
        // Sample 0: hand values over the resolved rest pose.
        let sample0 = md
            .samples
            .iter()
            .find(|s| s.sample_index == 0)
            .expect("sample 0 retained");
        assert_eq!(sample0.world_frame, 0);
        let b1 = sample0.bones.iter().find(|b| b.id == "b1").unwrap();
        assert!((b1.translation_m[0] - 1.0).abs() < 1e-6);
        assert!((b1.translation_m[1] - 1.0).abs() < 1e-6);
        assert_eq!(b1.provenance, MOTION_MEASURED);
        assert!(b1.segment_error_m.unwrap() < 1e-4, "segment error measured");
        let ground_b0 = sample0
            .ground_contacts
            .iter()
            .find(|g| g.collider == "c-b0")
            .expect("ground contact c-b0");
        // Center y=1, radius 0.08, ground y=0 -> clearance 0.92.
        assert!((ground_b0.clearance_m - 0.92).abs() < 1e-5, "{ground_b0:?}");
        assert!(!ground_b0.penetrating);
        assert_eq!(ground_b0.provenance, MOTION_MEASURED);
        let pair = sample0
            .pair_contacts
            .iter()
            .find(|p| p.a == "c-b1a" && p.b == "c-b1b")
            .expect("penetrating pair retained");
        // Centers 0.1 m apart, radii sum 0.16 -> distance -0.06.
        assert_eq!(pair.state, "penetrating");
        assert!((pair.distance_m + 0.06).abs() < 1e-5, "{pair:?}");
        assert_eq!(pair.provenance, MOTION_MEASURED);
        // Estimated center of mass: (2*(0,1,0) + 1*(1,1,0)) / 3.
        let com = sample0
            .estimated_center_of_mass
            .as_ref()
            .expect("estimated center of mass");
        assert_eq!(com.provenance, MOTION_ESTIMATED);
        assert_eq!(com.method, MOTION_COM_METHOD);
        assert!((com.position_m[0] - 1.0 / 3.0).abs() < 1e-6, "{com:?}");
        assert!((com.position_m[1] - 1.0).abs() < 1e-6);
        assert!((com.total_mass_kg - 3.0).abs() < 1e-6);
        // Last sample: bone origins are joint anchors (fixed by
        // the rest translation in the parent frame, SAI-085);
        // the 40-degree sweep lives in b1's orientation
        // quaternion (sin/cos of 20 degrees about Z).
        let last = md.samples.last().unwrap();
        assert_eq!(last.sample_index, 60);
        let b1_last = last.bones.iter().find(|b| b.id == "b1").unwrap();
        assert!((b1_last.translation_m[0] - 1.0).abs() < 1e-6);
        assert!((b1_last.translation_m[1] - 1.0).abs() < 1e-6);
        let half = 20.0f64.to_radians();
        assert!((f64::from(b1_last.rotation_xyzw[2]) - half.sin()).abs() < 1e-4);
        assert!((f64::from(b1_last.rotation_xyzw[3]) - half.cos()).abs() < 1e-4);
        let com_last = last.estimated_center_of_mass.as_ref().unwrap();
        assert!((com_last.position_m[0] - 1.0 / 3.0).abs() < 1e-6);
        assert!((com_last.position_m[1] - 1.0).abs() < 1e-6);
        // Residuals verbatim from the producer report.
        let summary = md.residuals.as_ref().expect("residual summary");
        assert_eq!(summary.provenance, MOTION_MEASURED);
        assert_eq!(summary.max_joint_error_m, residuals.max_joint_error_m);
        assert_eq!(summary.transitions.len(), 1);
        assert_eq!(summary.transitions[0].boundary_sample, 60);
        assert_eq!(
            summary.transitions[0].joint_error_m,
            residuals.transitions[0].joint_error_m
        );
        assert!(summary.transitions[0].ground_clearance_m.is_none());
        let ik_sum = md.ik_residual.as_ref().expect("ik residual");
        assert!(!ik_sum.reached);
        assert!((ik_sum.residual_distance_m - 0.1).abs() < 1e-6);
        assert_eq!(ik_sum.causes, ["too_far"]);
        // First retained failure is the measured pair penetration.
        let failure = md.first_motion_failure.as_ref().expect("first failure");
        assert_eq!(failure.sample_index, 0);
        assert_eq!(failure.kind, "pair_penetration");
        // Contact alignment: world 0 and 30 are covered, 72 is not.
        let frame60 = report
            .contact_sheet
            .iter()
            .find(|c| c.montage_frame == 60)
            .unwrap();
        assert_eq!(frame60.motion_sample_index, Some(30));
        let frame102 = report
            .contact_sheet
            .iter()
            .find(|c| c.montage_frame == 102)
            .unwrap();
        assert_eq!(frame102.motion_sample_index, None);
        // The aligned top view actually draws bones, proxies and
        // contact points (extracted pixel byte checks), unlike
        // the plain film-only top view of the same frame.
        let plain = director_report(&film, &[]).unwrap();
        let plain60 = plain
            .contact_sheet
            .iter()
            .find(|c| c.montage_frame == 60)
            .unwrap();
        let top60 = report
            .contact_sheet
            .iter()
            .find(|c| c.montage_frame == 60)
            .unwrap();
        assert_ne!(top60.top_view, plain60.top_view);
        let view = view_of(&film, 60).unwrap();
        let sample30 = md.samples.iter().find(|s| s.sample_index == 30).unwrap();
        let buf = top_view_rgb_with_motion(&view, report.scope.top_view_bounds, Some(sample30));
        let count_color = |c: [u8; 3]| buf.as_chunks::<3>().0.iter().filter(|p| **p == c).count();
        assert!(count_color([150, 255, 170]) > 10, "bone segments drawn");
        assert!(count_color([255, 110, 205]) > 0, "collider proxies drawn");
        assert!(count_color([255, 64, 54]) > 0, "contact points drawn");
        let plain_buf = top_view_rgb(&view, report.scope.top_view_bounds);
        assert_eq!(
            plain_buf
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|p| **p == [150, 255, 170])
                .count(),
            0,
            "no bone color without motion"
        );
        // The written sheet carries the diagnostics payload.
        let dir = temp_dir("sai092-motion");
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("director.html");
        write_director_with_motion(&film, &[], &input, &out.to_string_lossy()).unwrap();
        let html = std::fs::read_to_string(&out).unwrap();
        for needle in [
            "Motion diagnostics",
            "\"status\":\"measured\"",
            "estimated",
            MOTION_COM_METHOD,
            "\"joint_limit_status\":\"not_run\"",
            "\"motion_sample_index\":30",
            "sample_addressing_world_frame_minus_world_origin",
        ] {
            assert!(html.contains(needle), "sheet contains {needle}");
        }
        assert!(html.len() < MAX_DIRECTOR_REPORT_BYTES);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sai092_motion_absent_producers_are_declared_not_run_never_fabricated() {
        let film = abc_film(400);
        // Nothing supplied: present but not_run.
        let report = director_report(&film, &[]).unwrap();
        let md = &report.motion_diagnostics;
        assert_eq!(md.status, "not_run");
        assert!(md.notes.contains(&"no_motion_producer_supplied"));
        assert!(md.samples.is_empty());
        assert!(md.bones.is_none());
        assert!(md.joint_limits.is_none());
        assert!(md.residuals.is_none());
        assert!(md.ik_residual.is_none());
        assert!(md.first_motion_failure.is_none());
        assert!(md.clocks.simulation.is_none());
        assert_eq!(md.clocks.montage_frames, 180);
        assert_eq!(md.scope.sample_candidates, 0);
        assert!(md.scope.bodies_covered.is_empty());
        assert!(
            report
                .scope
                .notes
                .contains(&"motion_diagnostics_not_run_no_producer_supplied")
        );
        assert!(
            report
                .contact_sheet
                .iter()
                .all(|c| c.motion_sample_index.is_none())
        );

        let (track, rig, templates, _weights) =
            sai092_scene(sai092_root(0.0, 1.0, 0.0), 0, 60, 1.0);
        // Track only: bones from bodies, no limits, no CoM.
        let track_only = MotionDiagnosticsInput {
            track: Some(&track),
            ..Default::default()
        };
        let md = director_report_with_motion(&film, &[], &track_only)
            .unwrap()
            .motion_diagnostics;
        assert_eq!(md.status, "measured");
        assert!(md.bones.is_none() && md.joint_limits.is_none());
        assert!(!md.samples.is_empty());
        assert!(
            md.samples
                .iter()
                .all(|s| s.estimated_center_of_mass.is_none())
        );
        assert!(
            md.samples
                .iter()
                .all(|s| s.bones.iter().all(|b| b.segment_error_m.is_none()))
        );
        assert!(
            md.notes
                .contains(&"no_rig_supplied_bones_from_track_bodies")
        );
        assert!(
            md.notes
                .contains(&"center_of_mass_not_run_without_mass_weights")
        );

        // Rig only: declared view, no samples.
        let rig_only = MotionDiagnosticsInput {
            rig: Some(&rig),
            ..Default::default()
        };
        let md = director_report_with_motion(&film, &[], &rig_only)
            .unwrap()
            .motion_diagnostics;
        assert_eq!(md.status, "partial");
        assert_eq!(md.bones.as_ref().unwrap().len(), 2);
        assert_eq!(md.joint_limits.as_ref().unwrap().len(), 1);
        assert!(md.samples.is_empty());
        assert!(
            md.notes
                .contains(&"no_motion_track_supplied_samples_not_run")
        );
        assert_eq!(md.scope.bodies_covered, ["b0", "b1"]);

        // Templates without ground or weights: pairs measured,
        // ground and center of mass declared not run.
        let partial = MotionDiagnosticsInput {
            track: Some(&track),
            rig: Some(&rig),
            collider_templates: &templates,
            ..Default::default()
        };
        let md = director_report_with_motion(&film, &[], &partial)
            .unwrap()
            .motion_diagnostics;
        let sample0 = md.samples.iter().find(|s| s.sample_index == 0).unwrap();
        assert!(sample0.ground_contacts.is_empty());
        assert!(!sample0.pair_contacts.is_empty(), "pairs still measured");
        assert!(md.notes.contains(&"ground_contact_not_declared"));
        assert!(
            md.notes
                .contains(&"center_of_mass_not_run_without_mass_weights")
        );

        // A template bound to a body the track does not hold is
        // skipped and declared, never placed by invention.
        let ghost = MotionColliderTemplate::new(
            "ghost",
            Collider::sphere(
                "c-ghost",
                "rig",
                None,
                Vec3::new(0.0, 1.0, 0.0),
                Meter(0.08),
            )
            .unwrap(),
        );
        let mut with_ghost = templates.clone();
        with_ghost.push(ghost);
        let ghost_input = MotionDiagnosticsInput {
            track: Some(&track),
            rig: Some(&rig),
            collider_templates: &with_ghost,
            ground_y_m: Some(0.0),
            ..Default::default()
        };
        let md = director_report_with_motion(&film, &[], &ghost_input)
            .unwrap()
            .motion_diagnostics;
        assert!(md.scope.collider_templates_skipped >= 1);
        assert!(
            md.notes
                .contains(&"collider_templates_skipped_duplicate_or_without_body")
        );
        assert!(
            md.samples
                .iter()
                .all(|s| s.colliders.iter().all(|c| c.id != "c-ghost"))
        );
    }

    #[test]
    fn sai092_motion_clocks_first_failure_and_scope_match_film_and_track() {
        let film = abc_film(400);
        // Root sunk 3 cm into the c-b0 sphere radius: ground
        // penetration is measured at every retained sample.
        let (track, rig, templates, weights) =
            sai092_scene(sai092_root(0.0, 0.05, 0.0), 30, 60, 1.0);
        let input = MotionDiagnosticsInput {
            track: Some(&track),
            rig: Some(&rig),
            collider_templates: &templates,
            ground_y_m: Some(0.0),
            mass_weights_kg: &weights,
            ..Default::default()
        };
        let report = director_report_with_motion(&film, &[], &input).unwrap();
        let md = &report.motion_diagnostics;
        let sim = md.clocks.simulation.as_ref().unwrap();
        assert_eq!(sim.world_origin, 30);
        assert_eq!(sim.sample_count, 61);
        // Film first failure (montage 102, world 72) aligns with
        // track sample 42 under world_origin 30 addressing.
        assert_eq!(report.first_failure.as_ref().unwrap().world_frame, 72);
        let frame102 = report
            .contact_sheet
            .iter()
            .find(|c| c.montage_frame == 102)
            .unwrap();
        assert_eq!(frame102.motion_sample_index, Some(42));
        let sample42 = md.samples.iter().find(|s| s.sample_index == 42).unwrap();
        assert_eq!(sample42.world_frame, 72);
        assert!((sample42.track_seconds - 42.0 * f64::from(SAI092_DT)).abs() < 1e-6);
        // Scope enumerates exactly the retained coverage.
        assert!(md.scope.retained_world_frames.contains(&72));
        assert_eq!(
            md.scope.covered_world_frame_min,
            md.samples.first().map(|s| s.world_frame)
        );
        assert_eq!(
            md.scope.covered_world_frame_max,
            md.samples.last().map(|s| s.world_frame)
        );
        assert_eq!(md.scope.bodies_covered, ["b0", "b1"]);
        for sample in &md.samples {
            assert_eq!(sample.world_frame, 30 + sample.sample_index as u32);
        }
        // First motion failure: sample 0, ground clearance
        // 0.05 - 0.08 - 0 = -0.03 m (hand value).
        let failure = md.first_motion_failure.as_ref().unwrap();
        assert_eq!(failure.sample_index, 0);
        assert_eq!(failure.world_frame, 30);
        assert_eq!(failure.kind, "ground_penetration");
        let ground0 = md
            .samples
            .iter()
            .find(|s| s.sample_index == 0)
            .unwrap()
            .ground_contacts
            .iter()
            .find(|g| g.collider == "c-b0")
            .unwrap();
        assert!((ground0.clearance_m + 0.03).abs() < 1e-5, "{ground0:?}");
        assert!(ground0.penetrating);
        let ground42 = sample42
            .ground_contacts
            .iter()
            .find(|g| g.collider == "c-b0")
            .unwrap();
        assert!(ground42.penetrating);
    }

    #[test]
    fn sai092_motion_caps_bounded_worst_cases_measured() {
        // Forty shots: contact starts alone exceed every cap.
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
        film.film = "many-shots-motion".into();
        film.shots = shots;
        let steps = 400u64;
        let (track, rig, templates, weights) = sai092_scene(
            sai092_root(0.0, 1.0, 0.0),
            0,
            steps,
            steps as f32 * SAI092_DT,
        );
        let input = MotionDiagnosticsInput {
            track: Some(&track),
            rig: Some(&rig),
            collider_templates: &templates,
            ground_y_m: Some(0.0),
            mass_weights_kg: &weights,
            ..Default::default()
        };
        let report = director_report_with_motion(&film, &[], &input).unwrap();
        let md = &report.motion_diagnostics;
        assert_eq!(report.contact_sheet.len(), MAX_DIRECTOR_CONTACT_FRAMES);
        assert_eq!(md.samples.len(), MAX_DIRECTOR_MOTION_SAMPLES);
        assert!(md.scope.samples_truncated);
        assert!(md.scope.sample_candidates > MAX_DIRECTOR_MOTION_SAMPLES as u32);
        assert_eq!(md.scope.retained_sample_indices.len(), md.samples.len());
        assert!(md.notes.contains(&"motion_samples_truncated_to_cap"));
        let payload = serde_json::to_vec(&json!({"director": report})).unwrap();
        println!(
            "SAI-092 caps payload={} bytes (cap {})",
            payload.len(),
            MAX_DIRECTOR_REPORT_BYTES
        );
        assert!(payload.len() < MAX_DIRECTOR_REPORT_BYTES);
        // Two-take worst case at the same caps sizes the bound.
        let mut other = film.clone();
        other.film = "many-shots-motion-b".into();
        for shot in &mut other.shots {
            shot.camera_end_cm = 300;
        }
        let compare =
            director_compare_report_with_motion(&film, &other, &[], &[], &input, &input).unwrap();
        let compare_payload = serde_json::to_vec(&json!({"director_compare": compare})).unwrap();
        println!(
            "SAI-092 caps compare payload={} bytes (cap {})",
            compare_payload.len(),
            MAX_DIRECTOR_REPORT_BYTES
        );
        assert!(compare_payload.len() < MAX_DIRECTOR_REPORT_BYTES);
    }

    #[test]
    fn sai092_motion_sheet_determinism_byte_identical() {
        let film = abc_film(400);
        let (track, rig, templates, weights) = sai092_scene(sai092_root(0.0, 1.0, 0.0), 0, 60, 1.0);
        let input = MotionDiagnosticsInput {
            track: Some(&track),
            rig: Some(&rig),
            collider_templates: &templates,
            ground_y_m: Some(0.0),
            mass_weights_kg: &weights,
            ..Default::default()
        };
        let dir = temp_dir("sai092-determinism");
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("one.html");
        let second = dir.join("two.html");
        write_director_with_motion(&film, &[], &input, &first.to_string_lossy()).unwrap();
        write_director_with_motion(&film, &[], &input, &second.to_string_lossy()).unwrap();
        let bytes_one = std::fs::read(&first).unwrap();
        let bytes_two = std::fs::read(&second).unwrap();
        assert_eq!(bytes_one, bytes_two, "same inputs, byte-identical sheet");
        // Occupied destination stays intact, motion or not.
        let err = write_director_with_motion(&film, &[], &input, &first.to_string_lossy())
            .unwrap_err()
            .to_string();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(std::fs::read(&first).unwrap().len(), bytes_one.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
