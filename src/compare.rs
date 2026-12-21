//! Intent-aware camera comparison (SAI-152, Orbe v2.1): two
//! director-intent alternatives from one bounded request.
//!
//! An author who wants the best two camera takes for a declared
//! intent should not launch one solver per take. A
//! [`CompareRequest`] carries the editable rehearsal document
//! once, the measured subject, the exact seed, the director
//! goals and the explicit yaw candidates (or a declared yaw
//! axis expanded by [`expand_yaw_axis`]) once, plus the return
//! limit. [`evaluate_compare`] is the one host operation: it
//! preflights the aggregate view-check work against the shared
//! operation allowance, resolves each distinct world instant
//! once through one prepared rehearsal, measures every
//! candidate view over every output sample against the shared
//! resolved worlds, and publishes a bounded, revision-bound
//! summary ([`CompareReport`]). No image is encoded and no
//! per-frame process is started: measurement is native ray
//! casting over the already-resolved scene
//! ([`measure_group`](crate::modules::transforms::measure_group)
//! at the native 576 x 324 surface, never rounded).
//!
//! Semantics:
//!
//! - Candidates are camera deltas, not new scenes: each yaw
//!   rotates the sampled eye about the vertical through the
//!   sampled target by the declared increment; target and
//!   world stay untouched (doc-006). Candidate identity is the
//!   yaw itself (`yaw+135`, `yaw-150`, `yaw+0`), so equal
//!   requests name equal candidates whatever the input order.
//! - World reuse is counted separately from view checks: the
//!   orrery sweep resolves 48 distinct world instants once
//!   and reuses them for 17 views x 84 outputs = 1,428 view
//!   checks. Changing only the goal re-judges the stored
//!   observations ([`select_picks`]) with zero new measures.
//! - Direction policy stays director-chosen (SAI-080/077):
//!   `show-transit` accepts one continuous interior occlusion
//!   band of 5..=12 output frames peaking at 10..=18 % of the
//!   subject, endpoints free; `clear-subject` accepts zero
//!   occluded pixels in every frame. Mandatory coverage —
//!   the subject measured and unclipped in every frame — is
//!   never softened by a creative preference: the raw
//!   observation is always retained in the facts.
//! - Ranking is deterministic: by absolute yaw, then signed
//!   yaw, then candidate id, so input permutations and the
//!   seed cannot change the order. The only claim a report
//!   makes is best-among-evaluated; it never implies a global
//!   optimum and never replaces the original take.
//! - Status is honest (SAI-152 AC6): `review` carries one or
//!   two qualified picks over complete coverage, `no_match`
//!   follows only a complete evaluation with zero eligible
//!   picks, and `incomplete` certifies zero picks while
//!   naming every gap with a bounded next step. Missing
//!   coverage can never trigger `no_match`. Invalid inputs,
//!   stale revisions, exhausted budgets and cancellation are
//!   typed errors raised before or without a report.
//! - Each pick carries a revision-bound detail handle
//!   (`sai-compare-detail/v1:<candidate>:<revision>`);
//!   [`CompareReport::detail`] resolves it to the retained
//!   facts, denying stale and foreign handles like the batch
//!   evaluator does (SAI-151).
//!
//! The installed orrery preset is consumed directly:
//! [`evaluate_compare_plan`] reads an [`OrreryPlan`] without a
//! second scene or a manual submission, and
//! [`OrreryPlan::find_best_takes`] is the facade the TypeScript
//! `film.findBestTakes(limit)` delegates to — one call, the
//! same resolved goals, axis, revision and budget.
use crate::geometry::Radian;
use crate::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use crate::modules::transforms::measure_group;
use crate::modules::{Camera, CameraMode, Resolved, ResolvedCamera};
use crate::operation::{OperationContext, OperationError, WorkUnits};
use crate::procedural::orrery::{OrreryParams, OrreryPlan, ResolvedOrrery};
use crate::procedural::schema::{ParamValue, ParameterValues, ProceduralError};
use crate::scene::Meter;
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema identifier of a compare summary.
pub const COMPARE_SCHEMA: &str = "saiakera.camera-compare.v1";
/// Maximum picks one compare may return (the published policy).
pub const MAX_COMPARE_LIMIT: u32 = 2;
/// Maximum explicit yaw candidates one request may name.
pub const MAX_COMPARE_CANDIDATES: usize = 64;
/// Largest absolute yaw delta the policy admits, in degrees.
pub const MAX_YAW_DEG: i32 = 360;
/// Goal: one continuous interior transit under the published profile.
pub const GOAL_SHOW_TRANSIT: &str = "show-transit";
/// Goal: the subject clear of every occlusion.
pub const GOAL_CLEAR_SUBJECT: &str = "clear-subject";
/// Stable code: the return limit is zero or over policy.
pub const INVALID_LIMIT: &str = "invalid_limit";
/// Stable code: image output was requested; compare measures
/// natively and encodes nothing.
pub const IMAGES_NOT_SUPPORTED: &str = "images_not_supported";
/// Stable code: the goal list is empty, duplicated or unknown.
pub const INVALID_GOALS: &str = "invalid_goals";
/// Stable code: the yaw axis cannot be expanded.
pub const INVALID_YAW_AXIS: &str = "invalid_yaw_axis";
/// Stable code: no candidate was named.
pub const EMPTY_CANDIDATES: &str = "empty_candidates";
/// Stable code: the request names a revision the document no
/// longer has; raised before any work.
pub const STALE_REVISION: &str = "stale_revision";
/// Stable code: a candidate yaw lies outside the admitted range.
pub const YAW_OUT_OF_POLICY: &str = "yaw_out_of_policy";
/// Stable code: a candidate id was named twice.
pub const DUPLICATE_CANDIDATE_ID: &str = "duplicate_candidate_id";
/// Stable code: a frame measured no subject pixel; coverage gap.
pub const SUBJECT_NOT_MEASURED: &str = "subject_not_measured";
/// Stable code: a detail handle from a moved-on revision.
pub const STALE_DETAIL_REFERENCE: &str = "stale_detail_reference";
/// Stable code: a detail handle this report never minted.
pub const FOREIGN_DETAIL_REFERENCE: &str = "foreign_detail_reference";
/// The only minimality claim a report makes.
pub const COMPARE_CLAIM: &str = "best_among_evaluated_candidates_only";
/// Detail-handle prefix minted for picks.
pub const DETAIL_PREFIX: &str = "sai-compare-detail/v1";

/// One director goal of a compare request.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Goal {
    /// One continuous interior transit: a single occlusion band
    /// of 5..=12 output frames peaking at 10..=18 % covered,
    /// with the first and last frames free.
    ShowTransit,
    /// Clear subject: zero occluded pixels in every frame.
    ClearSubject,
}
impl Goal {
    /// Parses the stable goal word.
    pub fn parse(word: &str) -> Result<Self, CompareError> {
        match word {
            GOAL_SHOW_TRANSIT => Ok(Self::ShowTransit),
            GOAL_CLEAR_SUBJECT => Ok(Self::ClearSubject),
            other => Err(CompareError::at(
                INVALID_GOALS,
                format!(
                    "unknown goal `{other}`; permitted choices: {GOAL_SHOW_TRANSIT}, {GOAL_CLEAR_SUBJECT}"
                ),
                "goals",
            )),
        }
    }
    /// Stable goal word.
    pub fn word(self) -> &'static str {
        match self {
            Self::ShowTransit => GOAL_SHOW_TRANSIT,
            Self::ClearSubject => GOAL_CLEAR_SUBJECT,
        }
    }
}

/// Refusal of a compare request or evaluation, with a stable
/// [`Self::code`]. Preflight refusals certify nothing and
/// evaluate nothing; per-candidate failures instead become
/// report entries that keep their candidate id.
#[derive(Clone, Debug)]
pub struct CompareError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
}
impl CompareError {
    fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    /// Provenance of a refusal: declared input judged wrong.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}
impl fmt::Display for CompareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for CompareError {}
impl Serialize for CompareError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<OperationError> for CompareError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: None,
        }
    }
}
impl From<crate::modules::SceneError> for CompareError {
    fn from(error: crate::modules::SceneError) -> Self {
        Self {
            code: match error.code {
                c if c == crate::modules::INVALID_SCENE => "invalid_document",
                c if c == crate::modules::INVALID_ARGUMENT => "invalid_argument",
                other => other,
            },
            message: error.message,
            path: error.path,
        }
    }
}
impl From<ProceduralError> for CompareError {
    fn from(error: ProceduralError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
        }
    }
}

/// One explicit camera candidate: a stable id and its yaw
/// delta in degrees against the sampled camera path. Yaw
/// deltas replace the base arc rotation; they never add a
/// second rotation on top of the sampled eyes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct YawCandidate {
    /// Stable candidate identifier (`yaw+135`, `yaw-150`).
    pub id: String,
    /// Yaw increment in degrees; admitted range is
    /// `-360..=360`. Out-of-policy values become a located
    /// per-candidate failure, never a silent clamp.
    pub yaw_deg: i32,
}
impl YawCandidate {
    /// Names the candidate of one yaw delta: the sign is
    /// always written, so `yaw+0` is the original take.
    pub fn named(yaw_deg: i32) -> Self {
        Self {
            id: yaw_candidate_id(yaw_deg),
            yaw_deg,
        }
    }
}

/// Stable identifier of one yaw delta.
pub fn yaw_candidate_id(yaw_deg: i32) -> String {
    if yaw_deg >= 0 {
        format!("yaw+{yaw_deg}")
    } else {
        format!("yaw{yaw_deg}")
    }
}

/// Refinement grid of a yaw axis: `first..=last` by `step`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefineSpec {
    /// First refinement yaw, in degrees.
    pub first_deg: i32,
    /// Last refinement yaw, in degrees.
    pub last_deg: i32,
    /// Positive distance between refinement points.
    pub step_deg: i32,
}

/// Declared yaw axis: the coarse grid `first, first+step, … ≤
/// last`, then the optional refinement grid. Expansion is
/// pure arithmetic checked before any measurement; a yaw
/// named by both grids is evaluated once (coarse wins).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct YawAxisSpec {
    /// First coarse yaw, in degrees.
    pub first_deg: i32,
    /// Last coarse bound, in degrees.
    pub last_deg: i32,
    /// Positive coarse step, in degrees.
    pub step_deg: i32,
    /// Optional refinement grid appended after the coarse one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refine: Option<RefineSpec>,
}

/// The published orrery sweep (doc-006): coarse −150°..180°
/// by 30°, then 125°, 130°, 135°, 140°, 145° — twelve coarse
/// and five refinement views over the same 84 samples.
pub fn orrery_yaw_axis() -> YawAxisSpec {
    YawAxisSpec {
        first_deg: -150,
        last_deg: 180,
        step_deg: 30,
        refine: Some(RefineSpec {
            first_deg: 125,
            last_deg: 145,
            step_deg: 5,
        }),
    }
}

fn yaw_grid(first: i64, last: i64, step: i64, what: &str) -> Result<Vec<i32>, CompareError> {
    if step <= 0 {
        return Err(CompareError::at(
            INVALID_YAW_AXIS,
            format!("the {what} step must be positive, not {step}"),
            "yaw_axis",
        ));
    }
    if first > last {
        return Err(CompareError::at(
            INVALID_YAW_AXIS,
            format!("the {what} first yaw {first} exceeds its last yaw {last}"),
            "yaw_axis",
        ));
    }
    let mut out = Vec::new();
    let mut value = first;
    loop {
        out.push(i32::try_from(value).map_err(|_| {
            CompareError::at(
                INVALID_YAW_AXIS,
                format!("yaw {value} leaves the admitted degree range"),
                "yaw_axis",
            )
        })?);
        value = value.checked_add(step).ok_or_else(|| {
            CompareError::at(
                INVALID_YAW_AXIS,
                "the yaw axis overflows its degree range",
                "yaw_axis",
            )
        })?;
        if value > last {
            break;
        }
    }
    Ok(out)
}

/// Expands a declared yaw axis into explicit candidates:
/// coarse grid first, refinement grid after, duplicate yaws
/// dropped keeping the first naming. Pure: measures nothing.
pub fn expand_yaw_axis(spec: &YawAxisSpec) -> Result<Vec<YawCandidate>, CompareError> {
    let mut degs = yaw_grid(
        i64::from(spec.first_deg),
        i64::from(spec.last_deg),
        i64::from(spec.step_deg),
        "coarse",
    )?;
    if let Some(refine) = &spec.refine {
        let mut extra = yaw_grid(
            i64::from(refine.first_deg),
            i64::from(refine.last_deg),
            i64::from(refine.step_deg),
            "refinement",
        )?;
        degs.append(&mut extra);
    }
    let mut seen: BTreeSet<i32> = BTreeSet::new();
    let mut candidates: Vec<YawCandidate> = Vec::new();
    for deg in degs {
        if seen.insert(deg) {
            candidates.push(YawCandidate::named(deg));
        }
    }
    if candidates.len() > MAX_COMPARE_CANDIDATES {
        return Err(CompareError::at(
            INVALID_YAW_AXIS,
            format!(
                "the yaw axis names {} candidates over the policy cap of {MAX_COMPARE_CANDIDATES}",
                candidates.len()
            ),
            "yaw_axis",
        ));
    }
    Ok(candidates)
}

/// Revision binding one request to one document state: a
/// digest of the serialized document with subject and seed,
/// so a moved-on document (or a foreign subject/seed pair)
/// can never silently reuse retained evidence.
pub fn document_revision(document: &Rehearsal, subject: &str, seed: u64) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera:camera-compare:v1");
    hasher.update(subject.as_bytes());
    hasher.update(&seed.to_le_bytes());
    if let Ok(bytes) = serde_json::to_vec(document) {
        hasher.update(&bytes);
    }
    hasher.finalize().to_hex().to_string()
}

/// One intent-aware compare request: the document once, the
/// measured subject, the exact seed, the director goals, the
/// explicit candidates once, and the return policy.
#[derive(Clone, Debug)]
pub struct CompareRequest {
    /// Editable rehearsal document measured by every view.
    pub document: Rehearsal,
    /// Semantic actor measured as the subject (`sol`).
    pub subject: String,
    /// Exact invocation seed the document was expanded with.
    pub seed: u64,
    /// Director goals, in request order (never empty).
    pub goals: Vec<Goal>,
    /// Explicit yaw candidates to evaluate.
    pub candidates: Vec<YawCandidate>,
    /// Maximum picks to return: 1..=[`MAX_COMPARE_LIMIT`].
    pub limit: u32,
    /// Requested encoded images; policy admits only zero —
    /// compare measures natively and encodes nothing.
    pub images: u32,
    /// Revision the caller expects; a mismatch refuses before
    /// any work with [`STALE_REVISION`].
    pub expected_revision: Option<String>,
}
impl CompareRequest {
    /// Builds a request from a declared yaw axis (see
    /// [`expand_yaw_axis`]); expansion errors refuse here,
    /// before any evaluation exists.
    pub fn from_axis(
        document: Rehearsal,
        subject: String,
        seed: u64,
        goals: Vec<Goal>,
        axis: &YawAxisSpec,
        limit: u32,
        images: u32,
    ) -> Result<Self, CompareError> {
        Ok(Self {
            document,
            subject,
            seed,
            goals,
            candidates: expand_yaw_axis(axis)?,
            limit,
            images,
            expected_revision: None,
        })
    }
    /// Declared input, judged before evaluation.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}

/// Measured fact of one output frame under one candidate view:
/// the subject union mask against the shared resolved world.
/// Stored at full precision; rounding is the consumer's choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameFact {
    /// Output (montage) frame index.
    pub montage: u32,
    /// World frame whose pose was resolved for this output.
    pub world: u32,
    /// Pixels hit by the subject parts (union, counted once).
    pub isolated_px: u32,
    /// Pixels whose nearest hit belongs to the subject.
    pub visible_px: u32,
    /// `isolated_px - visible_px`.
    pub occluded_px: u32,
    /// Whether any subject pixel touches the frame edge.
    pub clipped: bool,
}
impl FrameFact {
    /// Covered fraction of the subject in this frame; `None`
    /// when nothing was measured (a coverage gap, never zero).
    pub fn covered_fraction(&self) -> Option<f64> {
        (self.isolated_px > 0).then(|| f64::from(self.occluded_px) / f64::from(self.isolated_px))
    }
}

/// One contiguous run of occluded output frames.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BandFact {
    /// First occluded output frame of the band.
    pub start: u32,
    /// Frames in the band.
    pub len: u32,
    /// Worst covered fraction inside the band.
    pub peak_fraction: f64,
    /// Output frame reaching the peak (first on tie).
    pub peak_frame: u32,
}

/// Raw retained facts of one evaluated candidate: every frame
/// measure, the occlusion bands over output order, the worst
/// frame, covering instances and which goals the raw facts
/// satisfy. A creative preference judges these facts; it can
/// never rewrite them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateFact {
    /// Candidate identifier (`yaw+135`).
    pub id: String,
    /// Yaw delta in degrees.
    pub yaw_deg: i32,
    /// Frame facts in output order.
    pub frames: Vec<FrameFact>,
    /// Occlusion bands in output order.
    pub bands: Vec<BandFact>,
    /// Output frame with the worst covered fraction.
    pub worst_frame: Option<u32>,
    /// Worst covered fraction (0 when nothing was covered).
    pub worst_fraction: f64,
    /// Frames with any occluded pixel.
    pub occluded_frames: u32,
    /// Frames where the subject was measured at all.
    pub measured_frames: u32,
    /// Output frames where the subject touches the edge.
    pub clipped_frames: Vec<u32>,
    /// Covering instances over the whole candidate, by id.
    pub occluders: BTreeMap<String, u32>,
    /// Goals the raw facts satisfy, in goal order.
    pub satisfied_goals: Vec<Goal>,
    /// Mandatory coverage holds: every frame measured and
    /// unclipped. Only eligible candidates can be picked,
    /// whatever the creative preference.
    pub eligible: bool,
}
impl CandidateFact {
    /// Evaluated evidence over measured frames.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Evaluated
    }
    /// Covered fraction of one output frame, if measured.
    pub fn fraction_at(&self, montage: u32) -> Option<f64> {
        self.frames
            .iter()
            .find(|f| f.montage == montage)
            .and_then(FrameFact::covered_fraction)
    }
}

fn compute_bands(frames: &[FrameFact]) -> Vec<BandFact> {
    let mut bands = Vec::new();
    let mut index = 0;
    while index < frames.len() {
        if frames[index].occluded_px == 0 {
            index += 1;
            continue;
        }
        let start = index;
        let mut peak_fraction = 0.0f64;
        let mut peak_frame = frames[index].montage;
        while index < frames.len() && frames[index].occluded_px > 0 {
            if let Some(fraction) = frames[index].covered_fraction()
                && fraction > peak_fraction
            {
                peak_fraction = fraction;
                peak_frame = frames[index].montage;
            }
            index += 1;
        }
        bands.push(BandFact {
            start: frames[start].montage,
            len: (index - start) as u32,
            peak_fraction,
            peak_frame,
        });
    }
    bands
}

/// Judges raw frame facts under every goal plus the mandatory
/// coverage rule. Pure over the facts: re-judging with another
/// goal costs zero measures.
pub fn judge_facts(frames: &[FrameFact]) -> (Vec<BandFact>, Vec<Goal>, bool) {
    let bands = compute_bands(frames);
    let all_measured = !frames.is_empty() && frames.iter().all(|f| f.isolated_px > 0);
    let unclipped = frames.iter().all(|f| !f.clipped);
    let mut satisfied = Vec::new();
    if all_measured && frames.iter().all(|f| f.occluded_px == 0) {
        satisfied.push(Goal::ClearSubject);
    }
    let endpoints_free = frames.first().is_some_and(|f| f.occluded_px == 0)
        && frames.last().is_some_and(|f| f.occluded_px == 0);
    if all_measured
        && endpoints_free
        && bands.len() == 1
        && (5..=12).contains(&bands[0].len)
        && (0.10..=0.18).contains(&bands[0].peak_fraction)
    {
        satisfied.push(Goal::ShowTransit);
    }
    satisfied.sort();
    (bands, satisfied, all_measured && unclipped)
}

/// One qualified pick of a review: the candidate, every
/// requested goal it satisfies, why it was chosen, and the
/// revision-bound evidence reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    /// Candidate identifier.
    pub id: String,
    /// Yaw delta in degrees.
    pub yaw_deg: i32,
    /// Requested goals this pick satisfies.
    pub goals: Vec<Goal>,
    /// Stable selection reasons.
    pub reasons: Vec<String>,
    /// Worst covered fraction of the pick.
    pub worst_fraction: f64,
    /// Output frame reaching the worst fraction.
    pub worst_frame: Option<u32>,
    /// Evidence reference resolvable via
    /// [`CompareReport::detail`].
    #[serde(rename = "ref")]
    pub reference: String,
}

/// Located per-candidate failure; the candidate keeps its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateFailure {
    /// Candidate identifier, retained.
    pub id: String,
    /// Stable failure code.
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

/// Per-candidate outcome: retained facts or a located failure.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CandidateOutcome {
    /// Evaluated with complete retained facts.
    Evaluated(CandidateFact),
    /// Refused individually; siblings proceed untouched.
    Failed(CandidateFailure),
}

/// One coverage gap of an incomplete comparison, with the
/// bounded next step that could close it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareGap {
    /// Stable gap code.
    pub code: String,
    /// Candidate the gap belongs to, when known.
    pub candidate_id: Option<String>,
    /// Output frames without a measure, when known.
    pub frames: Vec<u32>,
    /// Human-readable explanation.
    pub message: String,
    /// Bounded next step.
    pub next_step: String,
}

/// Aggregate accounting of one compare evaluation. View
/// checks and world resolutions are counted separately:
/// reuse is the point of the batch operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareTotals {
    /// Candidates named by the request.
    pub candidates_requested: usize,
    /// Candidates evaluated to retained facts.
    pub candidates_evaluated: usize,
    /// Candidates refused individually.
    pub candidates_failed: usize,
    /// Output samples per candidate.
    pub frames_per_candidate: usize,
    /// Candidate x frame measures actually taken.
    pub view_checks: usize,
    /// Distinct world instants resolved once and reused.
    pub world_instants_resolved: usize,
    /// Scene preparations (always one per evaluation).
    pub preparations: u64,
}

/// Honest status of a compare (SAI-152 AC6). `Review` and
/// `NoMatch` both require complete evaluation of the
/// requested set; `Incomplete` certifies zero picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareStatus {
    /// One or two qualified picks over complete coverage.
    Review,
    /// Complete evaluation, zero eligible picks.
    NoMatch,
    /// Coverage gaps; zero certified picks.
    Incomplete,
}

/// Bounded summary of one compare evaluation, bound to the
/// request revision. Carries no patch and replaces nothing:
/// the original take is one candidate among the evaluated.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompareReport {
    /// Schema identifier ([`COMPARE_SCHEMA`]).
    pub schema: &'static str,
    /// Honest status.
    pub status: CompareStatus,
    /// Document revision the evidence binds to.
    pub revision: String,
    /// Measured subject actor.
    pub subject: String,
    /// Exact invocation seed.
    pub seed: u64,
    /// Requested goals, in request order.
    pub goals: Vec<Goal>,
    /// Return limit applied.
    pub limit: u32,
    /// Always [`COMPARE_CLAIM`]: no global optimum is claimed.
    pub claim: &'static str,
    /// Qualified picks (empty unless status is review).
    pub picks: Vec<Pick>,
    /// Requested goals no returned pick satisfies.
    pub deferred_goals: Vec<Goal>,
    /// Every named candidate by id, in id order.
    pub candidates: BTreeMap<String, CandidateOutcome>,
    /// Duplicate namings refused after the first, ids kept.
    pub rejected: Vec<CandidateFailure>,
    /// Coverage gaps when incomplete.
    pub gaps: Vec<CompareGap>,
    /// Aggregate accounting.
    pub totals: CompareTotals,
}
impl CompareReport {
    /// A report is evaluated evidence over measured views.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Evaluated
    }
    /// Resolves one pick's detail handle to its retained
    /// facts. Stale handles (same candidate, moved-on
    /// revision) and foreign handles are denied distinctly.
    pub fn detail(&self, reference: &str) -> Result<&CandidateFact, CompareError> {
        let Some(rest) = reference.strip_prefix(DETAIL_PREFIX) else {
            return Err(CompareError {
                code: FOREIGN_DETAIL_REFERENCE,
                message: format!("detail handle `{reference}` was not minted by a compare"),
                path: None,
            });
        };
        let Some((id, revision)) = rest.strip_prefix(':').and_then(|r| r.rsplit_once(':')) else {
            return Err(CompareError {
                code: FOREIGN_DETAIL_REFERENCE,
                message: format!("detail handle `{reference}` is malformed"),
                path: None,
            });
        };
        if revision != self.revision {
            return Err(CompareError::at(
                STALE_DETAIL_REFERENCE,
                format!(
                    "detail handle for `{id}` binds revision {revision}, not {}",
                    self.revision
                ),
                "ref",
            ));
        }
        match self.candidates.get(id) {
            Some(CandidateOutcome::Evaluated(fact)) => Ok(fact),
            _ => Err(CompareError {
                code: FOREIGN_DETAIL_REFERENCE,
                message: format!("detail handle names unknown candidate `{id}`"),
                path: None,
            }),
        }
    }
}

/// Mints the detail handle of one candidate under a revision.
pub fn detail_handle(candidate_id: &str, revision: &str) -> String {
    format!("{DETAIL_PREFIX}:{candidate_id}:{revision}")
}

/// Pure selection over already-judged facts: goals in request
/// order, best eligible candidate per uncovered goal, ranked
/// by absolute yaw, signed yaw, then id. Changing only the
/// goal reuses these facts with zero new measures. Returns
/// the picks and the requested goals no pick satisfies.
pub fn select_picks(
    facts: &[CandidateFact],
    goals: &[Goal],
    limit: u32,
    revision: &str,
) -> (Vec<Pick>, Vec<Goal>) {
    let mut picks: Vec<Pick> = Vec::new();
    let mut covered: BTreeSet<Goal> = BTreeSet::new();
    for goal in goals {
        if (picks.len() as u32) >= limit {
            break;
        }
        if covered.contains(goal) {
            continue;
        }
        let mut ranked: Vec<&CandidateFact> = facts
            .iter()
            .filter(|fact| {
                fact.eligible
                    && fact.satisfied_goals.contains(goal)
                    && !picks.iter().any(|pick| pick.id == fact.id)
            })
            .collect();
        ranked.sort_by(|a, b| {
            (a.yaw_deg.abs(), a.yaw_deg, &a.id).cmp(&(b.yaw_deg.abs(), b.yaw_deg, &b.id))
        });
        let Some(best) = ranked.first() else {
            continue;
        };
        let satisfied: Vec<Goal> = goals
            .iter()
            .copied()
            .filter(|g| best.satisfied_goals.contains(g))
            .collect();
        for g in &satisfied {
            covered.insert(*g);
        }
        let mut reasons: Vec<String> = satisfied
            .iter()
            .map(|g| format!("satisfies:{}", g.word()))
            .collect();
        reasons.push("rank:absolute_yaw_then_signed_yaw_then_id".to_string());
        if best.yaw_deg == 0 {
            reasons.push("original_take".to_string());
        }
        picks.push(Pick {
            id: best.id.clone(),
            yaw_deg: best.yaw_deg,
            goals: satisfied,
            reasons,
            worst_fraction: best.worst_fraction,
            worst_frame: best.worst_frame,
            reference: detail_handle(&best.id, revision),
        });
    }
    let deferred: Vec<Goal> = goals
        .iter()
        .copied()
        .filter(|g| !covered.contains(g))
        .collect();
    (picks, deferred)
}

fn preflight(request: &CompareRequest, frames: usize) -> Result<(), CompareError> {
    if request.limit == 0 || request.limit > MAX_COMPARE_LIMIT {
        return Err(CompareError::at(
            INVALID_LIMIT,
            format!(
                "limit {} is outside the admitted 1..={MAX_COMPARE_LIMIT} policy",
                request.limit
            ),
            "limit",
        ));
    }
    if request.images != 0 {
        return Err(CompareError::at(
            IMAGES_NOT_SUPPORTED,
            format!(
                "compare encodes no images; images must be 0, not {}",
                request.images
            ),
            "images",
        ));
    }
    if request.goals.is_empty() {
        return Err(CompareError::at(
            INVALID_GOALS,
            "a compare request names no goals",
            "goals",
        ));
    }
    let mut seen_goals: BTreeSet<Goal> = BTreeSet::new();
    for goal in &request.goals {
        if !seen_goals.insert(*goal) {
            return Err(CompareError::at(
                INVALID_GOALS,
                format!("goal `{}` is named twice", goal.word()),
                "goals",
            ));
        }
    }
    if request.candidates.is_empty() {
        return Err(CompareError::at(
            EMPTY_CANDIDATES,
            "a compare request names no yaw candidates",
            "candidates",
        ));
    }
    if request.candidates.len() > MAX_COMPARE_CANDIDATES {
        return Err(CompareError::at(
            EMPTY_CANDIDATES,
            format!(
                "the request names {} candidates over the policy cap of {MAX_COMPARE_CANDIDATES}",
                request.candidates.len()
            ),
            "candidates",
        ));
    }
    let _ = frames;
    Ok(())
}

struct BaseView {
    eye: Vec3,
    target: Vec3,
    fov_deg: f32,
    world: u32,
}

fn rotated_camera(base: &BaseView, yaw_deg: i32) -> Result<ResolvedCamera, CompareError> {
    let radians = f64::from(yaw_deg).to_radians();
    let (sin, cos) = (radians.sin() as f32, radians.cos() as f32);
    let rel = base.eye - base.target;
    let eye = base.target + Vec3::new(rel.x * cos + rel.z * sin, rel.y, -rel.x * sin + rel.z * cos);
    let camera = Camera {
        eye: eye.to_array(),
        eye_end: None,
        target: base.target.to_array(),
        target_actor: None,
        fov_deg: base.fov_deg,
        up: None,
        mode: CameraMode::Fixed,
    };
    ResolvedCamera::new(&camera).map_err(CompareError::from)
}

/// Evaluates one intent-aware compare (SAI-152): preflights
/// the request and the aggregate view-check charge before
/// measuring anything, samples the document once (each
/// distinct world instant resolved once, reused by every
/// view), then measures every candidate over every output
/// sample. Per-candidate refusals keep their id and never
/// abort siblings; cancellation or budget exhaustion aborts
/// with the operation error and mints no report.
pub fn evaluate_compare(
    request: &CompareRequest,
    ctx: &OperationContext,
) -> Result<CompareReport, CompareError> {
    request.document.validate().map_err(CompareError::from)?;
    let frames_total = request.document.film.frames() as usize;
    preflight(request, frames_total)?;
    let revision = document_revision(&request.document, &request.subject, request.seed);
    if let Some(expected) = &request.expected_revision
        && expected != &revision
    {
        return Err(CompareError::at(
            STALE_REVISION,
            format!("the request binds revision {expected}, but the document is at {revision}"),
            "expected_revision",
        ));
    }
    let checks = (request.candidates.len() as u64) * (frames_total as u64);
    ctx.charge_work(WorkUnits {
        calls: 1,
        samples: checks,
        ..WorkUnits::default()
    })?;

    // Sample the montage once: base views per output frame and
    // one resolved world per distinct world instant.
    let sampler = PreparedRehearsal::new(&request.document);
    let mut bases: Vec<BaseView> = Vec::with_capacity(frames_total);
    let mut worlds: BTreeMap<u32, Vec<Resolved>> = BTreeMap::new();
    for montage in 0..frames_total as u32 {
        ctx.check()?;
        let sample = sampler.sample(montage).map_err(CompareError::from)?;
        worlds
            .entry(sample.world_frame)
            .or_insert_with(|| sample.resolved.clone());
        bases.push(BaseView {
            eye: sample.camera.eye,
            target: sample.camera.target,
            fov_deg: sample.camera.fov_deg,
            world: sample.world_frame,
        });
    }
    let world_count = worlds.len();
    let preparations = sampler.preparation_count();

    let subject = vec![request.subject.clone()];
    let mut outcomes: BTreeMap<String, CandidateOutcome> = BTreeMap::new();
    let mut rejected: Vec<CandidateFailure> = Vec::new();
    let mut gaps: Vec<CompareGap> = Vec::new();
    let mut view_checks: usize = 0;
    let mut facts_only: Vec<CandidateFact> = Vec::new();

    for candidate in &request.candidates {
        if outcomes.contains_key(&candidate.id) {
            rejected.push(CandidateFailure {
                id: candidate.id.clone(),
                code: DUPLICATE_CANDIDATE_ID.to_string(),
                message: format!(
                    "candidate `{}` is named twice; the first naming is evaluated",
                    candidate.id
                ),
            });
            continue;
        }
        if !(-MAX_YAW_DEG..=MAX_YAW_DEG).contains(&candidate.yaw_deg) {
            outcomes.insert(
                candidate.id.clone(),
                CandidateOutcome::Failed(CandidateFailure {
                    id: candidate.id.clone(),
                    code: YAW_OUT_OF_POLICY.to_string(),
                    message: format!(
                        "yaw {} leaves the admitted -{MAX_YAW_DEG}..={MAX_YAW_DEG} policy",
                        candidate.yaw_deg
                    ),
                }),
            );
            continue;
        }
        ctx.check()?;
        let mut frame_facts: Vec<FrameFact> = Vec::with_capacity(frames_total);
        let mut occluders: BTreeMap<String, u32> = BTreeMap::new();
        let mut measure_error: Option<CandidateFailure> = None;
        for (index, base) in bases.iter().enumerate() {
            let camera = match rotated_camera(base, candidate.yaw_deg) {
                Ok(camera) => camera,
                Err(error) => {
                    measure_error = Some(CandidateFailure {
                        id: candidate.id.clone(),
                        code: error.code.to_string(),
                        message: error.message.clone(),
                    });
                    break;
                }
            };
            let measured = measure_group(&worlds[&base.world], &camera, &subject);
            view_checks += 1;
            for occluder in &measured.occluders {
                *occluders.entry(occluder.by.clone()).or_insert(0) += occluder.px;
            }
            frame_facts.push(FrameFact {
                montage: index as u32,
                world: base.world,
                isolated_px: measured.isolated_px,
                visible_px: measured.visible_px,
                occluded_px: measured.occluded_px,
                clipped: measured.clipped,
            });
        }
        if let Some(failure) = measure_error {
            outcomes.insert(candidate.id.clone(), CandidateOutcome::Failed(failure));
            continue;
        }
        let (bands, satisfied_goals, eligible) = judge_facts(&frame_facts);
        let mut worst_frame: Option<u32> = None;
        let mut worst_fraction = 0.0f64;
        let mut occluded_frames = 0u32;
        let mut measured_frames = 0u32;
        let mut clipped_frames: Vec<u32> = Vec::new();
        let mut unmeasured: Vec<u32> = Vec::new();
        for frame in &frame_facts {
            if frame.occluded_px > 0 {
                occluded_frames += 1;
            }
            if frame.isolated_px > 0 {
                measured_frames += 1;
                let fraction = frame.covered_fraction().unwrap_or(0.0);
                if worst_frame.is_none() || fraction > worst_fraction {
                    worst_fraction = fraction;
                    worst_frame = Some(frame.montage);
                }
            } else {
                unmeasured.push(frame.montage);
            }
            if frame.clipped {
                clipped_frames.push(frame.montage);
            }
        }
        if !unmeasured.is_empty() {
            gaps.push(CompareGap {
                code: SUBJECT_NOT_MEASURED.to_string(),
                candidate_id: Some(candidate.id.clone()),
                frames: unmeasured,
                message: format!(
                    "candidate `{}` measures no subject pixel in some frames; coverage is incomplete",
                    candidate.id
                ),
                next_step: "re-run over a document whose subject is framed in every output sample; missing coverage never certifies a pick".to_string(),
            });
        }
        let fact = CandidateFact {
            id: candidate.id.clone(),
            yaw_deg: candidate.yaw_deg,
            frames: frame_facts,
            bands,
            worst_frame,
            worst_fraction,
            occluded_frames,
            measured_frames,
            clipped_frames,
            occluders,
            satisfied_goals,
            eligible,
        };
        facts_only.push(fact.clone());
        outcomes.insert(candidate.id.clone(), CandidateOutcome::Evaluated(fact));
    }

    let candidates_failed = outcomes
        .values()
        .filter(|o| matches!(o, CandidateOutcome::Failed(_)))
        .count()
        + rejected.len();
    let incomplete = candidates_failed > 0 || !gaps.is_empty();
    let (picks, deferred_goals) = if incomplete {
        (Vec::new(), request.goals.clone())
    } else {
        select_picks(&facts_only, &request.goals, request.limit, &revision)
    };
    let status = if incomplete {
        CompareStatus::Incomplete
    } else if picks.is_empty() {
        CompareStatus::NoMatch
    } else {
        CompareStatus::Review
    };
    Ok(CompareReport {
        schema: COMPARE_SCHEMA,
        status,
        revision,
        subject: request.subject.clone(),
        seed: request.seed,
        goals: request.goals.clone(),
        limit: request.limit,
        claim: COMPARE_CLAIM,
        picks,
        deferred_goals,
        candidates: outcomes,
        rejected,
        gaps,
        totals: CompareTotals {
            candidates_requested: request.candidates.len(),
            candidates_evaluated: facts_only.len(),
            candidates_failed,
            frames_per_candidate: frames_total,
            view_checks,
            world_instants_resolved: world_count,
            preparations,
        },
    })
}

/// Options of one plan compare: the declared goals (or the
/// plan's own when omitted), the yaw axis, the return limit
/// and the image policy (zero only).
#[derive(Clone, Debug)]
pub struct CompareOptions {
    /// Director goals; `None` reads the plan's declared goals.
    pub goals: Option<Vec<Goal>>,
    /// Declared yaw axis expanded per [`expand_yaw_axis`].
    pub yaw_axis: YawAxisSpec,
    /// Maximum picks to return: 1..=[`MAX_COMPARE_LIMIT`].
    pub limit: u32,
    /// Requested encoded images; only zero is admitted.
    pub images: u32,
}
impl CompareOptions {
    /// The installed-plan profile: plan goals, the published
    /// orrery axis, two picks, no images. This is the exact
    /// profile `film.findBestTakes(limit)` delegates with.
    pub fn for_plan(plan: &OrreryPlan, limit: u32) -> Result<Self, CompareError> {
        let mut goals = Vec::with_capacity(plan.goals.len());
        for word in &plan.goals {
            goals.push(Goal::parse(word)?);
        }
        Ok(Self {
            goals: Some(goals),
            yaw_axis: orrery_yaw_axis(),
            limit,
            images: 0,
        })
    }
}

/// Consumes an installed [`OrreryPlan`] directly (SAI-152
/// AC7): no second scene and no prior manual submission —
/// the document, subject and seed come from the plan itself.
pub fn evaluate_compare_plan(
    plan: &OrreryPlan,
    options: &CompareOptions,
    ctx: &OperationContext,
) -> Result<CompareReport, CompareError> {
    let goals = match &options.goals {
        Some(goals) => goals.clone(),
        None => {
            let mut parsed = Vec::with_capacity(plan.goals.len());
            for word in &plan.goals {
                parsed.push(Goal::parse(word)?);
            }
            parsed
        }
    };
    let request = CompareRequest::from_axis(
        plan.document.clone(),
        plan.subject.clone(),
        plan.seed,
        goals,
        &options.yaw_axis,
        options.limit,
        options.images,
    )?;
    evaluate_compare(&request, ctx)
}

impl OrreryPlan {
    /// The `findBestTakes` facade (SAI-152 AC5): delegates
    /// once to the same compare operation the explicit
    /// invocation uses, with the plan's declared goals, the
    /// published orrery axis, the plan revision and grant,
    /// and no images. The limit is judged by the one
    /// preflight, before any work.
    pub fn find_best_takes(&self, limit: u32) -> Result<CompareReport, CompareError> {
        let options = CompareOptions::for_plan(self, limit)?;
        evaluate_compare_plan(self, &options, &OperationContext::unlimited())
    }
}

/// Wire form of the TypeScript orrery plan (SAI-150): what
/// `sai.direct`/`sai.recipe().plan()` produce and what one
/// transport run carries to the native evaluator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrreryPlanWire {
    /// Descriptor version.
    pub version: u32,
    /// Recipe identity.
    pub recipe: String,
    /// The one explicit root.
    pub root: String,
    /// Semantic subject.
    pub subject: String,
    /// Exact seed as decimal wire text.
    pub seed: String,
    /// Effective style/material term.
    pub style: String,
    /// Explicit pivot anchor.
    pub anchor: String,
    /// Shot camera term.
    pub camera: String,
    /// Declared goals.
    pub goals: Vec<String>,
    /// Freeze segment in shot-local frames.
    pub freeze: OrreryFreezeWire,
    /// Shot length in frames.
    pub frames: u32,
    /// Frames per second.
    pub fps: u32,
    /// Effective parameters in descriptor order.
    pub parameters: Vec<OrreryParamWire>,
}

/// Freeze segment on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrreryFreezeWire {
    /// First frozen local frame.
    pub from: u32,
    /// First resumed local frame.
    pub until: u32,
}

/// One effective parameter on the wire.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrreryParamWire {
    /// Parameter name.
    pub name: String,
    /// Effective value (number, or option name for choices).
    pub value: serde_json::Value,
    /// Unit word of the descriptor declaration.
    pub unit: String,
}

/// Rebuilds the installed Rust [`OrreryPlan`] from its
/// TypeScript wire form: parameters resolve through the one
/// descriptor validator, the declared freeze is applied, and
/// expansion produces the native document inside Rust. The
/// wire shape is checked, never trusted.
pub fn orrery_plan_from_wire(wire: &OrreryPlanWire) -> Result<OrreryPlan, CompareError> {
    let bad = |message: String| CompareError::at("invalid_plan_wire", message, "orrery_plan");
    if wire.recipe != crate::procedural::orrery::ORRERY_ID {
        return Err(bad(format!(
            "unknown recipe `{}`; permitted choices: orrery",
            wire.recipe
        )));
    }
    let seed: u64 = wire
        .seed
        .parse()
        .map_err(|_| bad(format!("seed `{}` is not decimal u64 wire text", wire.seed)))?;
    let mut values = ParameterValues::new();
    for param in &wire.parameters {
        let value = match (param.unit.as_str(), &param.value) {
            ("meter", serde_json::Value::Number(n)) => {
                let v = n.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    bad(format!(
                        "parameter `{}` is not a finite meter value",
                        param.name
                    ))
                })?;
                ParamValue::Length(Meter(v as f32))
            }
            ("radian", serde_json::Value::Number(n)) => {
                let v = n.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    bad(format!(
                        "parameter `{}` is not a finite radian value",
                        param.name
                    ))
                })?;
                ParamValue::Angle(Radian(v as f32))
            }
            ("rad/s" | "dimensionless", serde_json::Value::Number(n)) => {
                let v = n.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    bad(format!(
                        "parameter `{}` is not a finite scalar value",
                        param.name
                    ))
                })?;
                ParamValue::Scalar(v as f32)
            }
            ("choice", serde_json::Value::String(choice)) => ParamValue::Choice(choice.clone()),
            _ => {
                return Err(bad(format!(
                    "parameter `{}` carries a {} value for unit `{}`",
                    param.name,
                    if matches!(param.value, serde_json::Value::String(_)) {
                        "string"
                    } else {
                        "numeric"
                    },
                    param.unit
                )));
            }
        };
        if values.insert(param.name.clone(), value).is_some() {
            return Err(bad(format!(
                "parameter `{}` is named twice on the wire",
                param.name
            )));
        }
    }
    let mut resolved: ResolvedOrrery = OrreryParams::resolve(&values)?;
    resolved.params.freeze = crate::procedural::orrery::FreezeSegment {
        from: wire.freeze.from,
        until: wire.freeze.until,
    };
    resolved.expand(seed).map_err(CompareError::from)
}

/// One `compare` wire request: either an editable rehearsal
/// document or an installed orrery plan wire, plus the
/// declared goals, yaw axis and return policy. Read from
/// stdin (`compare -`) or a request file by the CLI.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareWireRequest {
    /// Editable rehearsal document to measure, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Rehearsal>,
    /// Installed orrery plan wire, when named instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orrery_plan: Option<OrreryPlanWire>,
    /// Measured subject actor (document form; the plan wire
    /// carries its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Exact seed (document form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Director goals; empty reads the plan's declared goals.
    #[serde(default)]
    pub goals: Vec<String>,
    /// Declared yaw axis.
    pub yaw_axis: YawAxisSpec,
    /// Maximum picks to return.
    pub limit: u32,
    /// Requested encoded images; only zero is admitted.
    #[serde(default)]
    pub images: u32,
}
impl CompareWireRequest {
    /// Resolves the wire request into the one native request.
    pub fn into_request(self) -> Result<CompareRequest, CompareError> {
        let (document, subject, seed, plan_goals) = match (self.document, self.orrery_plan) {
            (Some(document), None) => {
                let subject = self.subject.ok_or_else(|| {
                    CompareError::at(
                        "invalid_plan_wire",
                        "a document compare names its measured subject",
                        "subject",
                    )
                })?;
                (document, subject, self.seed.unwrap_or(0), Vec::new())
            }
            (None, Some(wire)) => {
                let plan = orrery_plan_from_wire(&wire)?;
                let goals = plan.goals.clone();
                (
                    plan.document.clone(),
                    plan.subject.clone(),
                    plan.seed,
                    goals,
                )
            }
            (Some(_), Some(_)) => {
                return Err(CompareError::at(
                    "invalid_plan_wire",
                    "a compare names a document or an orrery plan, not both",
                    "orrery_plan",
                ));
            }
            (None, None) => {
                return Err(CompareError::at(
                    "invalid_plan_wire",
                    "a compare names neither a document nor an orrery plan",
                    "document",
                ));
            }
        };
        let goal_words = if self.goals.is_empty() {
            plan_goals
        } else {
            self.goals
        };
        let mut goals = Vec::with_capacity(goal_words.len());
        for word in &goal_words {
            goals.push(Goal::parse(word)?);
        }
        CompareRequest::from_axis(
            document,
            subject,
            seed,
            goals,
            &self.yaw_axis,
            self.limit,
            self.images,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(id: &str, yaw_deg: i32, satisfied: &[Goal]) -> CandidateFact {
        CandidateFact {
            id: id.to_string(),
            yaw_deg,
            frames: Vec::new(),
            bands: Vec::new(),
            worst_frame: None,
            worst_fraction: 0.0,
            occluded_frames: 0,
            measured_frames: 0,
            clipped_frames: Vec::new(),
            occluders: BTreeMap::new(),
            satisfied_goals: satisfied.to_vec(),
            eligible: true,
        }
    }

    #[test]
    fn axis_expands_the_published_seventeen_views() {
        let candidates = expand_yaw_axis(&orrery_yaw_axis()).unwrap();
        assert_eq!(candidates.len(), 17, "12 coarse + 5 refinement");
        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "yaw-150", "yaw-120", "yaw-90", "yaw-60", "yaw-30", "yaw+0", "yaw+30", "yaw+60",
                "yaw+90", "yaw+120", "yaw+150", "yaw+180", "yaw+125", "yaw+130", "yaw+135",
                "yaw+140", "yaw+145"
            ]
        );
        assert_eq!(candidates[5].yaw_deg, 0);
        assert_eq!(candidates[14].yaw_deg, 135);
        // An overlapping refinement yaw is named once.
        let axis = YawAxisSpec {
            first_deg: 0,
            last_deg: 60,
            step_deg: 30,
            refine: Some(RefineSpec {
                first_deg: 30,
                last_deg: 30,
                step_deg: 5,
            }),
        };
        let deduped = expand_yaw_axis(&axis).unwrap();
        assert_eq!(deduped.len(), 3);
        // Unusable axes refuse before expansion completes.
        for axis in [
            YawAxisSpec {
                first_deg: 0,
                last_deg: 60,
                step_deg: 0,
                refine: None,
            },
            YawAxisSpec {
                first_deg: 60,
                last_deg: 0,
                step_deg: 30,
                refine: None,
            },
        ] {
            assert_eq!(expand_yaw_axis(&axis).unwrap_err().code, INVALID_YAW_AXIS);
        }
    }

    fn frames_with_band(band_len: usize, peak_occluded: u32, isolated: u32) -> Vec<FrameFact> {
        let total = band_len + 4;
        let start = 2usize;
        (0..total)
            .map(|montage| {
                let in_band = montage >= start && montage < start + band_len;
                let occluded = if in_band { peak_occluded } else { 0 };
                FrameFact {
                    montage: montage as u32,
                    world: montage as u32,
                    isolated_px: isolated,
                    visible_px: isolated - occluded,
                    occluded_px: occluded,
                    clipped: false,
                }
            })
            .collect()
    }

    #[test]
    fn transit_profile_accepts_only_the_published_band() {
        // 11 frames peaking at 16 % (176/1100): the orrery shape.
        let (_, satisfied, eligible) = judge_facts(&frames_with_band(11, 176, 1100));
        assert!(eligible);
        assert_eq!(satisfied, vec![Goal::ShowTransit]);
        // Peak over the profile refuses; raw facts still judged.
        let (_, satisfied, _) = judge_facts(&frames_with_band(11, 220, 1100));
        assert!(satisfied.is_empty(), "20 % peak leaves the profile");
        // Too short a band refuses even at the right peak.
        let (_, satisfied, _) = judge_facts(&frames_with_band(4, 176, 1100));
        assert!(satisfied.is_empty());
        // Zero occlusion is the clear goal, never a transit.
        let clear: Vec<FrameFact> = (0..9)
            .map(|montage| FrameFact {
                montage,
                world: montage,
                isolated_px: 100,
                visible_px: 100,
                occluded_px: 0,
                clipped: false,
            })
            .collect();
        let (_, satisfied, eligible) = judge_facts(&clear);
        assert!(eligible);
        assert_eq!(satisfied, vec![Goal::ClearSubject]);
        // A clipped frame breaks mandatory coverage.
        let mut clipped = frames_with_band(11, 176, 1100);
        clipped[0].clipped = true;
        let (_, _, eligible) = judge_facts(&clipped);
        assert!(!eligible, "mandatory framing is never softened");
    }

    #[test]
    fn ranking_is_deterministic_under_permutation() {
        let goals = [Goal::ShowTransit, Goal::ClearSubject];
        let forward = vec![
            fact("yaw-30", -30, &[Goal::ShowTransit]),
            fact("yaw+30", 30, &[Goal::ShowTransit]),
            fact("yaw+135", 135, &[Goal::ClearSubject]),
        ];
        let mut reversed = forward.clone();
        reversed.reverse();
        let (picks_a, deferred_a) = select_picks(&forward, &goals, 2, "rev");
        let (picks_b, deferred_b) = select_picks(&reversed, &goals, 2, "rev");
        assert_eq!(picks_a, picks_b, "input order cannot change the picks");
        assert_eq!(deferred_a, deferred_b);
        // Equal distance: signed yaw decides (-30 before +30).
        assert_eq!(picks_a[0].id, "yaw-30");
        assert_eq!(picks_a[1].id, "yaw+135");
        assert!(deferred_a.is_empty());
        // Limit one discloses the deferred goal.
        let (one, deferred) = select_picks(&forward, &goals, 1, "rev");
        assert_eq!(one.len(), 1);
        assert_eq!(deferred, vec![Goal::ClearSubject]);
    }

    #[test]
    fn detail_handles_deny_stale_and_foreign_references() {
        let mut report_fact = fact("yaw+135", 135, &[Goal::ClearSubject]);
        report_fact.frames = vec![FrameFact {
            montage: 0,
            world: 0,
            isolated_px: 10,
            visible_px: 10,
            occluded_px: 0,
            clipped: false,
        }];
        let mut candidates = BTreeMap::new();
        candidates.insert(
            "yaw+135".to_string(),
            CandidateOutcome::Evaluated(report_fact),
        );
        let report = CompareReport {
            schema: COMPARE_SCHEMA,
            status: CompareStatus::Review,
            revision: "rev-a".to_string(),
            subject: "sol".to_string(),
            seed: 7,
            goals: vec![Goal::ClearSubject],
            limit: 2,
            claim: COMPARE_CLAIM,
            picks: Vec::new(),
            deferred_goals: Vec::new(),
            candidates,
            rejected: Vec::new(),
            gaps: Vec::new(),
            totals: CompareTotals {
                candidates_requested: 1,
                candidates_evaluated: 1,
                candidates_failed: 0,
                frames_per_candidate: 1,
                view_checks: 1,
                world_instants_resolved: 1,
                preparations: 1,
            },
        };
        let minted = detail_handle("yaw+135", "rev-a");
        assert!(report.detail(&minted).is_ok());
        let stale = detail_handle("yaw+135", "rev-b");
        assert_eq!(
            report.detail(&stale).unwrap_err().code,
            STALE_DETAIL_REFERENCE
        );
        let foreign = detail_handle("yaw+0", "rev-a");
        assert_eq!(
            report.detail(&foreign).unwrap_err().code,
            FOREIGN_DETAIL_REFERENCE
        );
        assert_eq!(
            report.detail("not-a-handle").unwrap_err().code,
            FOREIGN_DETAIL_REFERENCE
        );
    }
}
