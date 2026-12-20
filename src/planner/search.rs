//! Bounded camera refinement and robust alternatives (SAI-080).
//!
//! The discrete plan (`Brief::plan`) is unchanged: it evaluates the
//! declared candidates once and selects among them with the declared
//! [`Preference`]. This module adds an *optional* refinement that a
//! caller asks for explicitly, over declared bounds, without ever
//! rewriting that discrete result.
//!
//! # Strategy: dense grid, no monotonicity assumption
//!
//! Visibility as a function of the camera end is **not** monotonic:
//! the Puerto shot proves the point in miniature — at 500 cm the
//! reveal fails only at F72 (88.79 % visible) while the same shot
//! passes at 550 cm, and nothing in the geometry promises that a
//! frame which clears at one end clears at every farther end. A
//! search that binary-searches or prunes upward from the first pass
//! assumes the passing set is an upward-closed interval
//! (`end >= threshold`). That assumption is false here, so this
//! module never makes it.
//!
//! [`run_refinement`] instead builds the dense grid
//! `lo, lo + step, … ≤ hi` from the declared [`RefinementSpec`] and
//! evaluates **every** grid point, in ascending order, before
//! selecting anything. Proof sketch of non-monotonic safety: the
//! grid is a pure function of the spec; evaluation count is the
//! grid size (bounded above by `max_candidates` and by the shared
//! operation budget, both checked before measuring); selection is
//! the existing pure [`select_candidate`] semantics applied only
//! to the evaluated observations. No evaluated point is pruned
//! because of a neighbour's verdict, so an arbitrary pass/fail
//! pattern over the grid — a dip followed by recovery included —
//! yields the same selection as evaluating the grid exhaustively,
//! which is what the code does. Symmetrically, nothing is claimed
//! about points *between* grid points or outside the bounds:
//! [`RefinementReport::minimal_passing_among_evaluated`] and the
//! serialized `claim` field say "among evaluated candidates" only,
//! never a global minimum (SAI-080 AC2).
//!
//! # Policies stay director-chosen
//!
//! Selection reuses [`Preference`] unchanged:
//! `MinimalTravel` (and no preference) picks the passing candidate
//! closest to the original end — which is the keep-original policy
//! whenever the original itself passes — and `OneFrameMargin`
//! restricts to passing candidates whose reveal survives moving
//! one frame earlier, falling back to minimal travel when none
//! does. Ties break deterministically on the smaller end, exactly
//! as in the discrete plan, so input order never changes the
//! choice.
//!
//! # Explanations, budget and cache
//!
//! Every evaluated candidate is returned with a
//! [`CandidateExplanation`]: its SAI-077 [`Verdict`] (computed by
//! the [`Brief`] adapter through [`assess_shot_evidence`] over the
//! legacy declaration; an `Unknown`/`Fail` evidence verdict never
//! selects, even over a legacy pass), margin, first-failure frame
//! and reason, reveal minimum, displacement from the original and
//! why the policy did or did not pick it. The report also states
//! the evaluation count, the frame-measures charged to the shared
//! [`OperationContext`], the elapsed milliseconds and the
//! measure-cache reuse totals, so cost is measured, not implied
//! (SAI-080 AC3). Evaluation goes through the existing cached
//! per-frame measures: the geometry keys (SAI-042/047) do not
//! include thresholds or appearance, so a pure-visual change
//! reuses observations while a changed camera end misses. A tiny
//! candidate or operation budget, or cancellation, refuses
//! cleanly with a stable code and no partial report.
use super::evidence::{
    EvidenceClock, EvidenceKey, EvidenceOrigin, EvidenceWindows, OccluderShare,
    SubjectFrameObservation, SubjectObservation, Verdict, assess_shot_evidence, legacy_declaration,
};
use super::{Brief, CandidateObservation, Evaluation, MeasureCache, Preference, select_candidate};
use crate::operation::{OperationContext, OperationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Instant;

/// Stable code: the refinement bounds or step are unusable
/// (`step_cm == 0`, `lo_cm > hi_cm`, `max_candidates == 0`, or, for
/// [`Brief::refine_with_ctx`], bounds outside the declared
/// 0..=900 cm lane). Nothing was evaluated.
pub const INVALID_REFINEMENT_BOUNDS: &str = "invalid_refinement_bounds";
/// Stable code: the dense grid holds more points than the declared
/// `max_candidates` allows. Raised before any evaluation, so a
/// tiny candidate budget refuses cleanly instead of truncating.
pub const REFINEMENT_CANDIDATE_BUDGET_EXCEEDED: &str = "refinement_candidate_budget_exceeded";
/// Strategy name published in every [`RefinementReport`].
pub const REFINEMENT_STRATEGY: &str = "dense_grid_all_points_evaluated";
/// The only minimality claim a report makes (SAI-080 AC2).
pub const REFINEMENT_CLAIM: &str = "minimal_among_evaluated_candidates_only";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_ORIGINAL_KEPT: &str = "original_kept";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_SELECTED_MINIMAL_TRAVEL: &str = "selected_minimal_travel";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_SELECTED_MINIMAL_TRAVEL_FALLBACK: &str = "selected_minimal_travel_fallback";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_SELECTED_ONE_FRAME_MARGIN: &str = "selected_one_frame_margin";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_PASSING_NOT_PREFERRED: &str = "passing_not_preferred";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_EVIDENCE_NOT_PASS: &str = "evidence_not_pass";
/// Stable selection-reason vocabulary of [`CandidateExplanation`].
pub const REASON_FAILING: &str = "failing";

/// Declared bounds of one bounded refinement: the dense grid
/// `lo_cm, lo_cm + step_cm, … ≤ hi_cm`, evaluated ascending, plus
/// the candidate budget that refuses the run *before* measuring
/// when the grid would exceed it. The last grid point is the
/// largest `lo + k·step ≤ hi`; `hi` is included exactly when the
/// range divides evenly — choose a step that divides the range
/// when the upper bound itself must be probed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefinementSpec {
    /// First grid point, in centimeters.
    pub lo_cm: u16,
    /// Upper bound of the grid, in centimeters.
    pub hi_cm: u16,
    /// Positive distance between consecutive grid points.
    pub step_cm: u16,
    /// Maximum number of candidates this refinement may evaluate.
    pub max_candidates: u32,
}
impl RefinementSpec {
    /// Declares the bounds of one refinement; call [`Self::validate`]
    /// (or let [`refinement_grid`] do it) before measuring anything.
    pub fn new(lo_cm: u16, hi_cm: u16, step_cm: u16, max_candidates: u32) -> Self {
        Self {
            lo_cm,
            hi_cm,
            step_cm,
            max_candidates,
        }
    }
    /// Provenance of a spec: declared bounds, chosen by the caller.
    pub fn provenance(&self) -> super::Provenance {
        super::Provenance::Declared
    }
    /// Checks the shape of the bounds (not the budget): a positive
    /// step, `lo ≤ hi` and a non-zero candidate budget. The grid
    /// size against `max_candidates` is [`refinement_grid`]'s check.
    pub fn validate(&self) -> Result<(), RefinementError> {
        if self.step_cm == 0 {
            return Err(RefinementError::invalid_bounds(
                "step_cm must be positive; a zero step declares no grid",
            ));
        }
        if self.lo_cm > self.hi_cm {
            return Err(RefinementError::invalid_bounds(format!(
                "lo_cm ({}) exceeds hi_cm ({})",
                self.lo_cm, self.hi_cm
            )));
        }
        if self.max_candidates == 0 {
            return Err(RefinementError::invalid_bounds(
                "max_candidates must be positive; a zero candidate budget evaluates nothing",
            ));
        }
        Ok(())
    }
}

/// Refusal of a refinement run, with a stable [`Self::code`].
/// Every variant certifies nothing: no report, no selection and —
/// for the two declared-budget variants — not one evaluation.
#[derive(Clone, Debug)]
pub enum RefinementError {
    /// [`INVALID_REFINEMENT_BOUNDS`]: unusable declared bounds.
    InvalidBounds {
        /// Human-readable explanation.
        message: String,
    },
    /// [`REFINEMENT_CANDIDATE_BUDGET_EXCEEDED`]: the dense grid
    /// holds more points than `max_candidates` allows.
    CandidateBudgetExceeded {
        /// Points in the declared dense grid.
        grid_candidates: usize,
        /// Caller-declared candidate budget that was exceeded.
        max_candidates: u32,
    },
    /// The shared operation aborted (cancelled or over its frame
    /// budget); the code is the operation's, unchanged.
    Operation(OperationError),
}
impl RefinementError {
    fn invalid_bounds(message: impl Into<String>) -> Self {
        Self::InvalidBounds {
            message: message.into(),
        }
    }
    /// Stable machine-readable code of the refusal.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidBounds { .. } => INVALID_REFINEMENT_BOUNDS,
            Self::CandidateBudgetExceeded { .. } => REFINEMENT_CANDIDATE_BUDGET_EXCEEDED,
            Self::Operation(err) => err.code,
        }
    }
}
impl fmt::Display for RefinementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBounds { message } => write!(f, "{INVALID_REFINEMENT_BOUNDS}: {message}"),
            Self::CandidateBudgetExceeded {
                grid_candidates,
                max_candidates,
            } => write!(
                f,
                "{REFINEMENT_CANDIDATE_BUDGET_EXCEEDED}: the dense grid holds \
                 {grid_candidates} candidates over the declared budget of {max_candidates}"
            ),
            Self::Operation(err) => write!(f, "{err}"),
        }
    }
}
impl std::error::Error for RefinementError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Operation(err) => Some(err),
            _ => None,
        }
    }
}
impl From<OperationError> for RefinementError {
    fn from(err: OperationError) -> Self {
        Self::Operation(err)
    }
}

/// The dense grid declared by `spec`, ascending:
/// `lo, lo + step, … ≤ hi`. Pure arithmetic over the declared
/// bounds — no visibility assumption enters here. Refuses with
/// [`REFINEMENT_CANDIDATE_BUDGET_EXCEEDED`] before allocating the
/// grid when it would outnumber `max_candidates`.
pub fn refinement_grid(spec: &RefinementSpec) -> Result<Vec<u16>, RefinementError> {
    spec.validate()?;
    let lo = u32::from(spec.lo_cm);
    let hi = u32::from(spec.hi_cm);
    let step = u32::from(spec.step_cm);
    let count = ((hi - lo) / step + 1) as usize;
    if count > spec.max_candidates as usize {
        return Err(RefinementError::CandidateBudgetExceeded {
            grid_candidates: count,
            max_candidates: spec.max_candidates,
        });
    }
    Ok((lo..=hi).step_by(step as usize).map(|v| v as u16).collect())
}

/// One evaluated candidate as the search consumes it: the legacy
/// decision observation ([`CandidateObservation::passed`] and
/// friends), the SAI-077 evidence verdict when the caller computed
/// one (`None` in purely synthetic runs, where the verdict derives
/// from the legacy pass), the reveal minimum when samples were
/// judged, and the measure-cache counters of that evaluation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EvaluatedCandidate {
    /// Legacy evaluated observation of the candidate.
    pub observation: CandidateObservation,
    /// SAI-077 verdict over the candidate's evidence, if judged.
    /// `Some` verdicts other than `Pass` block selection even over
    /// a legacy pass: evidence never upgrades, it can only hold.
    pub evidence_verdict: Option<Verdict>,
    /// Reveal visibility minimum of the judged samples, if any.
    pub reveal_min_pct: Option<f64>,
    /// Measure-cache reuse counters of this evaluation.
    pub cache: super::MeasureStats,
}

/// Why the policy did or did not pick one candidate. Vocabulary:
/// [`REASON_ORIGINAL_KEPT`], [`REASON_SELECTED_MINIMAL_TRAVEL`],
/// [`REASON_SELECTED_MINIMAL_TRAVEL_FALLBACK`],
/// [`REASON_SELECTED_ONE_FRAME_MARGIN`],
/// [`REASON_PASSING_NOT_PREFERRED`], [`REASON_EVIDENCE_NOT_PASS`]
/// and [`REASON_FAILING`].
pub(crate) fn selection_reason(
    preference: Option<Preference>,
    original_cm: u16,
    observation: &CandidateObservation,
    selectable: bool,
    selected: bool,
) -> &'static str {
    if selected {
        // `select_candidate` guarantees the OneFrameMargin pool
        // semantics: a selected candidate with margin 0 under that
        // preference means no passing candidate carried a margin.
        if observation.end_cm == original_cm {
            REASON_ORIGINAL_KEPT
        } else if matches!(preference, Some(Preference::OneFrameMargin)) {
            if observation.margin_frames >= 1 {
                REASON_SELECTED_ONE_FRAME_MARGIN
            } else {
                REASON_SELECTED_MINIMAL_TRAVEL_FALLBACK
            }
        } else {
            REASON_SELECTED_MINIMAL_TRAVEL
        }
    } else if !observation.passed {
        REASON_FAILING
    } else if !selectable {
        REASON_EVIDENCE_NOT_PASS
    } else {
        REASON_PASSING_NOT_PREFERRED
    }
}

/// Structured explanation of one evaluated candidate (SAI-080):
/// why it is or is not the alternative the policy returns. The
/// `verdict` is the SAI-077 level when evidence was judged and
/// the legacy pass/fail mapping otherwise; `margin_frames` is
/// inferred (it only ever ordered already-passing candidates,
/// see [`super::Inferred`]) and certifies nothing by itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CandidateExplanation {
    /// Camera end of the candidate.
    pub end_cm: u16,
    /// Evidence verdict of the candidate (`pass`/`fail`/`unknown`/
    /// `inapplicable` in the SAI-077 vocabulary).
    pub verdict: Verdict,
    /// Legacy evaluated pass of the candidate.
    pub passed: bool,
    /// Whether the candidate entered selection: legacy pass and,
    /// when evidence was judged, an evidence `Pass`.
    pub selectable: bool,
    /// Inferred reveal margin in frames (0 unless passing).
    pub margin_frames: u16,
    /// First failing frame and reason, when any.
    pub first_failure: Option<(u16, &'static str)>,
    /// Frames breaching the declared windows.
    pub failed_frames: u16,
    /// Temporal alternative of a failing candidate, if any.
    pub viable_from: Option<u16>,
    /// Reveal visibility minimum over the judged samples.
    pub reveal_min_pct: Option<f64>,
    /// Absolute displacement from the original camera end.
    pub displacement_cm: u16,
    /// Whether the declared policy selected this candidate.
    pub selected: bool,
    /// Why (see [`selection_reason`] vocabulary).
    pub selection_reason: &'static str,
}
impl CandidateExplanation {
    /// An explanation is evaluated evidence over one candidate.
    pub fn provenance(&self) -> super::Provenance {
        super::Provenance::Evaluated
    }
}

/// Explains already-evaluated candidates under the declared
/// policy. Pure decision like [`select_candidate`]: it measures
/// nothing and its selection reuses `select_candidate` semantics
/// over the selectable subset, so the discrete plan and the
/// refinement cannot disagree about what a preference means.
/// Explanations come back in input order; the *selection* does
/// not depend on that order (distance, then smaller end).
pub fn explain_candidates(
    preference: Option<Preference>,
    original_cm: u16,
    candidates: &[EvaluatedCandidate],
) -> Vec<CandidateExplanation> {
    let selectable: Vec<bool> = candidates
        .iter()
        .map(|c| c.observation.passed && c.evidence_verdict.is_none_or(|v| v == Verdict::Pass))
        .collect();
    let allowed: Vec<usize> = selectable
        .iter()
        .enumerate()
        .filter_map(|(i, &ok)| ok.then_some(i))
        .collect();
    let allowed_observations: Vec<CandidateObservation> =
        allowed.iter().map(|&i| candidates[i].observation).collect();
    let selected =
        select_candidate(preference, original_cm, &allowed_observations).map(|sub| allowed[sub]);
    candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let o = &c.observation;
            let chosen = selected == Some(i);
            CandidateExplanation {
                end_cm: o.end_cm,
                verdict: c.evidence_verdict.unwrap_or(if o.passed {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                }),
                passed: o.passed,
                selectable: selectable[i],
                margin_frames: o.margin_frames,
                first_failure: o.first_failure,
                failed_frames: o.failed_frames,
                viable_from: o.viable_from,
                reveal_min_pct: c.reveal_min_pct,
                displacement_cm: o.end_cm.abs_diff(original_cm),
                selected: chosen,
                selection_reason: selection_reason(
                    preference,
                    original_cm,
                    o,
                    selectable[i],
                    chosen,
                ),
            }
        })
        .collect()
}

/// Robustness of the selected alternative, always relative to the
/// evaluated set (see [`REFINEMENT_CLAIM`]): its inferred margin
/// and reveal minimum, plus every passing end that was evaluated.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RobustnessSummary {
    /// Selected camera end.
    pub selected_end_cm: u16,
    /// Inferred margin frames of the selected candidate.
    pub margin_frames: u16,
    /// Reveal visibility minimum of the selected candidate.
    pub reveal_min_pct: Option<f64>,
    /// Every selectable passing end among the evaluated grid,
    /// ascending.
    pub passing_among_evaluated: Vec<u16>,
}

/// Result of one bounded refinement run (SAI-080 AC1–AC3): the
/// per-candidate explanations in grid order, the selected
/// alternative under the declared policy, the minimal passing
/// candidate *among those evaluated* with its robustness margin,
/// and the measured cost — evaluation count, frame-measures
/// charged to the shared operation context, elapsed milliseconds
/// and measure-cache reuse. An aborted or refused run returns no
/// report at all (see [`RefinementError`]), never a partial one.
#[derive(Clone, Debug, Serialize)]
pub struct RefinementReport {
    /// Declared bounds that produced the grid.
    pub spec: RefinementSpec,
    /// Applied director preference, if declared.
    pub preference: Option<Preference>,
    /// Original camera end selections measure displacement from.
    pub original_cm: u16,
    /// Always [`REFINEMENT_STRATEGY`] for this search.
    pub strategy: &'static str,
    /// Always [`REFINEMENT_CLAIM`]: no global minimum is claimed.
    pub claim: &'static str,
    /// One explanation per evaluated grid point, ascending.
    pub candidates: Vec<CandidateExplanation>,
    /// End the policy selected among the evaluated candidates.
    pub selected_end_cm: Option<u16>,
    /// Smallest selectable passing end among those evaluated.
    pub minimal_passing_among_evaluated: Option<u16>,
    /// Robustness of the selection, when one was selected.
    pub robustness: Option<RobustnessSummary>,
    /// Candidates actually evaluated (the full grid, on success).
    pub evaluations: usize,
    /// Frame-measures charged to the operation context by the run.
    pub frames_charged: u64,
    /// Wall-clock milliseconds the run took, measured here. It is
    /// reported as cost evidence and never influences selection.
    pub elapsed_ms: u64,
    /// Frames served from the measure cache across the run.
    pub cache_reused_frames: u32,
    /// Frames measured fresh across the run.
    pub cache_computed_frames: u32,
    /// Cache entries rejected (version/checksum) across the run.
    pub cache_rejected_entries: u32,
}
impl RefinementReport {
    /// A report is evaluated evidence over measured candidates.
    pub fn provenance(&self) -> super::Provenance {
        super::Provenance::Evaluated
    }
}

/// Runs one bounded refinement (SAI-080): validates the declared
/// bounds and candidate budget *before* evaluating anything,
/// then evaluates every grid point ascending through `evaluate`,
/// consulting the shared operation context at each candidate
/// boundary. There is deliberately no early exit on the first
/// pass or failure — that is the non-monotonic safety argument
/// in the module docs. Cancellation or budget exhaustion aborts
/// with the operation error and returns no report, so nothing is
/// ever selected from a partial grid. `evaluate` receives the
/// shared context so measured evaluators charge their frames to
/// the same budget (cache hits charge like computed frames, as
/// in [`Brief::evaluate_cached_with_ctx`]).
pub fn run_refinement<F>(
    spec: &RefinementSpec,
    preference: Option<Preference>,
    original_cm: u16,
    ctx: &OperationContext,
    mut evaluate: F,
) -> Result<RefinementReport, RefinementError>
where
    F: FnMut(u16, &OperationContext) -> Result<EvaluatedCandidate, OperationError>,
{
    let grid = refinement_grid(spec)?;
    let charged_before = ctx.used();
    let started = Instant::now();
    let mut evaluated: Vec<EvaluatedCandidate> = Vec::with_capacity(grid.len());
    for end_cm in grid {
        ctx.check()?;
        evaluated.push(evaluate(end_cm, ctx)?);
    }
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let explanations = explain_candidates(preference, original_cm, &evaluated);
    let selected_end_cm = explanations.iter().find(|e| e.selected).map(|e| e.end_cm);
    let mut passing: Vec<u16> = explanations
        .iter()
        .filter(|e| e.selectable)
        .map(|e| e.end_cm)
        .collect();
    passing.sort_unstable();
    passing.dedup();
    let robustness = selected_end_cm.and_then(|end_cm| {
        explanations
            .iter()
            .find(|e| e.end_cm == end_cm)
            .map(|e| RobustnessSummary {
                selected_end_cm: end_cm,
                margin_frames: e.margin_frames,
                reveal_min_pct: e.reveal_min_pct,
                passing_among_evaluated: passing.clone(),
            })
    });
    let cache_totals = evaluated.iter().fold((0u32, 0u32, 0u32), |acc, c| {
        (
            acc.0 + u32::from(c.cache.reused_frames),
            acc.1 + u32::from(c.cache.computed_frames),
            acc.2 + c.cache.rejected_entries,
        )
    });
    Ok(RefinementReport {
        spec: *spec,
        preference,
        original_cm,
        strategy: REFINEMENT_STRATEGY,
        claim: REFINEMENT_CLAIM,
        evaluations: explanations.len(),
        minimal_passing_among_evaluated: passing.first().copied(),
        robustness,
        selected_end_cm,
        frames_charged: ctx.used().saturating_sub(charged_before),
        elapsed_ms,
        cache_reused_frames: cache_totals.0,
        cache_computed_frames: cache_totals.1,
        cache_rejected_entries: cache_totals.2,
        candidates: explanations,
    })
}

/// SAI-077 verdict of one legacy evaluation, judging its samples
/// through [`assess_shot_evidence`] under the legacy declaration
/// (the stable Puerto subject, every constraint applying) and the
/// brief's declared windows on the shot clock. Pure over the
/// already-taken samples: it measures nothing and reuses the one
/// observation per frame every constraint cell judges.
pub(crate) fn evidence_verdict_for_evaluation(brief: &Brief, evaluation: &Evaluation) -> Verdict {
    let subject = "probe";
    let frames: Vec<SubjectFrameObservation> = evaluation
        .samples
        .iter()
        .map(|m| SubjectFrameObservation {
            shot: brief.shot.clone(),
            at: u32::from(m.frame),
            observations: vec![SubjectObservation {
                subject: subject.to_string(),
                isolated_px: m.isolated_px,
                visible_px: m.visible_px,
                clipped: m.clipped,
                occluders: m
                    .occlusion
                    .map(|o| OccluderShare {
                        by: o.by.to_string(),
                        px: o.px,
                        depth_cm: o.depth_cm,
                    })
                    .into_iter()
                    .collect(),
            }],
        })
        .collect();
    let windows = EvidenceWindows {
        keep_hidden_until: u32::from(brief.keep_hidden_until),
        max_visible_before_pct: brief.max_visible_before_pct,
        show_from: u32::from(brief.show_from),
        min_visible_pct: brief.min_visible_pct,
        min_screen_pct: brief.min_screen_pct,
    };
    // The key names the measuring backend and the declared camera
    // end; it is internal to this derivation (explanations publish
    // the verdict, not a key) and the shot-local positions are the
    // ruling clock the windows are expressed in.
    let key = EvidenceKey {
        backend: "cpu-puerto".to_string(),
        asset_digest: String::new(),
        camera: format!("end_cm:{}", evaluation.end_cm),
        clock: EvidenceClock::World,
        // These samples were measured by this crate's own
        // evaluation sweep above, never supplied by a caller.
        origin: EvidenceOrigin::InternalGenerated,
    };
    let declaration = [legacy_declaration(subject)];
    assess_shot_evidence(&brief.shot, &declaration, &frames, &windows, &key).verdict
}

impl Brief {
    /// Optional bounded local refinement of this shot over the
    /// declared `spec` bounds (SAI-080), with no measure cache and
    /// an unlimited operation context. The discrete
    /// [`Brief::plan`] result is untouched: refinement reports its
    /// own selection among the grid points it evaluated and never
    /// rewrites the plan's patch.
    pub fn refine(&self, spec: &RefinementSpec) -> Result<RefinementReport, RefinementError> {
        self.refine_with_ctx(spec, None, &OperationContext::unlimited())
    }
    /// Like [`Brief::refine`], reusing geometric measures already
    /// published in `cache` when given (SAI-042/047) and consulting
    /// the shared operation context at every frame of every grid
    /// candidate (SAI-048): an abort returns no report and
    /// certifies nothing. Bounds must stay inside the brief's
    /// declared 0..=900 cm lane; off-lane bounds refuse before
    /// measuring anything.
    pub fn refine_with_ctx(
        &self,
        spec: &RefinementSpec,
        cache: Option<&MeasureCache>,
        ctx: &OperationContext,
    ) -> Result<RefinementReport, RefinementError> {
        spec.validate()?;
        if spec.hi_cm > 900 {
            return Err(RefinementError::InvalidBounds {
                message: format!(
                    "refinement bounds {}..={} leave the declared 0..=900 cm lane",
                    spec.lo_cm, spec.hi_cm
                ),
            });
        }
        run_refinement(
            spec,
            self.preference,
            self.camera_end_cm,
            ctx,
            |end_cm, ctx| {
                let evaluation = match cache {
                    Some(cache) => self.evaluate_cached_with_ctx(end_cm, cache, ctx)?,
                    None => self.evaluate_with_ctx(end_cm, ctx)?,
                };
                Ok(EvaluatedCandidate {
                    observation: CandidateObservation::from(&evaluation),
                    evidence_verdict: Some(evidence_verdict_for_evaluation(self, &evaluation)),
                    reveal_min_pct: Some(evaluation.reveal_min_pct),
                    cache: evaluation.cache,
                })
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED};
    use std::cell::RefCell;
    use std::rc::Rc;

    type Calls = Rc<RefCell<Vec<u16>>>;

    fn calls() -> Calls {
        Rc::new(RefCell::new(Vec::new()))
    }

    fn evaluated(end_cm: u16, passed: bool, margin_frames: u16) -> EvaluatedCandidate {
        EvaluatedCandidate {
            observation: CandidateObservation {
                end_cm,
                passed,
                failed_frames: u16::from(!passed),
                first_failure: (!passed).then_some((72, "occluded")),
                margin_frames,
                viable_from: (!passed).then_some(73),
            },
            evidence_verdict: None,
            reveal_min_pct: Some(if passed { 96.0 } else { 88.0 }),
            cache: super::super::MeasureStats {
                reused_frames: 0,
                computed_frames: 120,
                rejected_entries: 0,
            },
        }
    }

    fn selected_reason(report: &RefinementReport) -> (u16, &'static str) {
        let chosen = report
            .candidates
            .iter()
            .find(|c| c.selected)
            .expect("one selected candidate");
        (chosen.end_cm, chosen.selection_reason)
    }

    #[test]
    fn grid_is_dense_ascending_and_step_bounded() {
        let spec = RefinementSpec::new(500, 550, 10, 10);
        assert_eq!(
            refinement_grid(&spec).unwrap(),
            vec![500, 510, 520, 530, 540, 550]
        );
        // The last point is the largest lo + k*step <= hi: hi is
        // probed only when the step divides the range.
        let spec = RefinementSpec::new(500, 550, 7, 10);
        assert_eq!(
            refinement_grid(&spec).unwrap(),
            vec![500, 507, 514, 521, 528, 535, 542, 549]
        );
        let single = RefinementSpec::new(550, 550, 25, 1);
        assert_eq!(refinement_grid(&single).unwrap(), vec![550]);
        assert_eq!(spec.provenance(), super::super::Provenance::Declared);
    }

    #[test]
    fn invalid_bounds_and_tiny_candidate_budget_refuse_before_evaluating() {
        for spec in [
            RefinementSpec::new(500, 550, 0, 10),
            RefinementSpec::new(550, 500, 10, 10),
            RefinementSpec::new(500, 550, 10, 0),
        ] {
            let seen = calls();
            let logged = seen.clone();
            let err = run_refinement(
                &spec,
                None,
                200,
                &OperationContext::unlimited(),
                |end, _| {
                    logged.borrow_mut().push(end);
                    Ok(evaluated(end, true, 0))
                },
            )
            .unwrap_err();
            assert_eq!(err.code(), INVALID_REFINEMENT_BOUNDS, "{err}");
            assert!(seen.borrow().is_empty(), "nothing was evaluated");
        }
        // Six grid points over a budget of two: clean refusal,
        // never a truncated grid silently taken as the search.
        let spec = RefinementSpec::new(500, 550, 10, 2);
        let seen = calls();
        let logged = seen.clone();
        let err = run_refinement(
            &spec,
            None,
            200,
            &OperationContext::unlimited(),
            |end, _| {
                logged.borrow_mut().push(end);
                Ok(evaluated(end, true, 0))
            },
        )
        .unwrap_err();
        assert_eq!(err.code(), REFINEMENT_CANDIDATE_BUDGET_EXCEEDED, "{err}");
        assert!(matches!(
            err,
            RefinementError::CandidateBudgetExceeded {
                grid_candidates: 6,
                max_candidates: 2
            }
        ));
        assert!(seen.borrow().is_empty(), "nothing was evaluated");
    }

    #[test]
    fn non_monotonic_dip_then_recovery_evaluates_every_grid_point() {
        // Visibility passes at 300, dips through 350..=450 and
        // recovers from 500. A monotonic (upward-closed) search
        // probing the middle would retreat upward and never see
        // 300; the dense grid evaluates all seven points and the
        // minimal-travel policy legitimately returns 300.
        let spec = RefinementSpec::new(300, 600, 50, 10);
        let seen = calls();
        let logged = seen.clone();
        let report = run_refinement(
            &spec,
            Some(Preference::MinimalTravel),
            200,
            &OperationContext::unlimited(),
            |end, _| {
                logged.borrow_mut().push(end);
                Ok(evaluated(end, end <= 300 || end >= 500, 0))
            },
        )
        .unwrap();
        assert_eq!(
            *seen.borrow(),
            vec![300, 350, 400, 450, 500, 550, 600],
            "every grid point evaluated, ascending, no pruning"
        );
        assert_eq!(report.selected_end_cm, Some(300));
        assert_eq!(report.minimal_passing_among_evaluated, Some(300));
        let verdicts: Vec<bool> = report.candidates.iter().map(|c| c.passed).collect();
        assert_eq!(verdicts, vec![true, false, false, false, true, true, true]);
        // Recovery-only pattern: first pass is above the dip.
        let report = run_refinement(
            &spec,
            None,
            200,
            &OperationContext::unlimited(),
            |end, _| Ok(evaluated(end, end >= 550, 1)),
        )
        .unwrap();
        assert_eq!(report.selected_end_cm, Some(550));
        assert_eq!(report.minimal_passing_among_evaluated, Some(550));
        assert_eq!(report.evaluations, 7);
    }

    #[test]
    fn director_policies_keep_their_semantics() {
        // Puerto-shaped synthetic outcomes: 500 passes without
        // margin, 525 passes without margin, 550 passes with two
        // margin frames. Grid step 25 walks 500, 525, 550.
        let spec = RefinementSpec::new(500, 550, 25, 24);
        let run = |preference, original_cm| {
            run_refinement(
                &spec,
                preference,
                original_cm,
                &OperationContext::unlimited(),
                |end, _| match end {
                    500 | 525 => Ok(evaluated(end, true, 0)),
                    550 => Ok(evaluated(end, true, 2)),
                    _ => Ok(evaluated(end, false, 0)),
                },
            )
            .unwrap()
        };
        // Minimal travel from far away: the closest passing end.
        let report = run(Some(Preference::MinimalTravel), 200);
        assert_eq!(
            selected_reason(&report),
            (500, REASON_SELECTED_MINIMAL_TRAVEL)
        );
        // No declared preference keeps the v1 tie-break.
        let report = run(None, 200);
        assert_eq!(report.selected_end_cm, Some(500));
        // One-frame margin: only 550 keeps the reveal one frame
        // earlier, so the robust alternative wins over the closer.
        let report = run(Some(Preference::OneFrameMargin), 200);
        assert_eq!(
            selected_reason(&report),
            (550, REASON_SELECTED_ONE_FRAME_MARGIN)
        );
        let robust = report.robustness.expect("robustness of the selection");
        assert_eq!(robust.margin_frames, 2);
        assert_eq!(robust.passing_among_evaluated, vec![500, 525, 550]);
        assert_eq!(report.minimal_passing_among_evaluated, Some(500));
        // Keep-original is minimal travel with distance zero…
        let report = run(None, 500);
        assert_eq!(selected_reason(&report), (500, REASON_ORIGINAL_KEPT));
        // …but the margin policy may still move away from a valid
        // original, exactly as the discrete plan does.
        let report = run(Some(Preference::OneFrameMargin), 500);
        assert_eq!(report.selected_end_cm, Some(550));
    }

    #[test]
    fn margin_policy_falls_back_to_minimal_travel_without_margin() {
        let spec = RefinementSpec::new(500, 510, 5, 5);
        let report = run_refinement(
            &spec,
            Some(Preference::OneFrameMargin),
            200,
            &OperationContext::unlimited(),
            |end, _| Ok(evaluated(end, end == 505, 0)),
        )
        .unwrap();
        assert_eq!(
            selected_reason(&report),
            (505, REASON_SELECTED_MINIMAL_TRAVEL_FALLBACK)
        );
    }

    #[test]
    fn explanations_carry_verdict_margin_first_failure_and_shape() {
        let spec = RefinementSpec::new(500, 550, 50, 5);
        let report = run_refinement(
            &spec,
            Some(Preference::OneFrameMargin),
            200,
            &OperationContext::unlimited(),
            |end, _| match end {
                500 => Ok(evaluated(end, false, 0)),
                550 => Ok(evaluated(end, true, 2)),
                _ => Ok(evaluated(end, false, 0)),
            },
        )
        .unwrap();
        let failing = &report.candidates[0];
        assert_eq!(failing.end_cm, 500);
        assert_eq!(failing.verdict, Verdict::Fail);
        assert_eq!(failing.first_failure, Some((72, "occluded")));
        assert_eq!(failing.failed_frames, 1);
        assert_eq!(failing.viable_from, Some(73));
        assert_eq!(failing.selection_reason, REASON_FAILING);
        assert_eq!(failing.displacement_cm, 300);
        let chosen = &report.candidates[1];
        assert_eq!(chosen.verdict, Verdict::Pass);
        assert_eq!(chosen.margin_frames, 2);
        assert!(chosen.selected);
        assert_eq!(report.provenance(), super::super::Provenance::Evaluated);
        // Structured output: one JSON object per candidate, plus
        // the no-global-minimum claim and the measured cost.
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["claim"], REFINEMENT_CLAIM);
        assert_eq!(value["strategy"], REFINEMENT_STRATEGY);
        assert_eq!(value["evaluations"], 2);
        assert_eq!(value["candidates"][0]["verdict"], "fail");
        assert_eq!(
            value["candidates"][0]["first_failure"],
            serde_json::json!([72, "occluded"])
        );
        assert_eq!(value["candidates"][1]["verdict"], "pass");
        assert_eq!(value["candidates"][1]["margin_frames"], 2);
        assert_eq!(value["candidates"][1]["selected"], true);
        assert_eq!(value["minimal_passing_among_evaluated"], 550);
        assert!(value["elapsed_ms"].is_u64());
    }

    #[test]
    fn evidence_unknown_blocks_selection_over_a_legacy_pass() {
        let mut closest = evaluated(500, true, 5);
        closest.evidence_verdict = Some(Verdict::Unknown);
        let mut farther = evaluated(550, true, 0);
        farther.evidence_verdict = Some(Verdict::Pass);
        let explained = explain_candidates(None, 200, &[closest, farther]);
        assert_eq!(explained[0].verdict, Verdict::Unknown);
        assert!(!explained[0].selectable);
        assert_eq!(explained[0].selection_reason, REASON_EVIDENCE_NOT_PASS);
        assert!(explained[1].selected, "evidence pass is the selectable one");
    }

    #[test]
    fn selection_is_input_order_independent_with_smallest_end_tie_break() {
        let forward = [evaluated(450, true, 0), evaluated(550, true, 0)];
        let reversed = [evaluated(550, true, 0), evaluated(450, true, 0)];
        for candidates in [&forward, &reversed] {
            let explained = explain_candidates(None, 500, candidates);
            let chosen = explained.iter().find(|c| c.selected).unwrap();
            assert_eq!(chosen.end_cm, 450, "equal distance: smallest end wins");
        }
    }

    #[test]
    fn tiny_operation_budget_and_cancellation_refuse_without_a_report() {
        let spec = RefinementSpec::new(500, 550, 10, 10);
        // Two units per candidate over a budget of three: the
        // second candidate cannot be charged, so the run refuses
        // with the stable code instead of returning a partial grid.
        let seen = calls();
        let logged = seen.clone();
        let err = run_refinement(&spec, None, 200, &OperationContext::new(3), |end, ctx| {
            logged.borrow_mut().push(end);
            ctx.charge(2)?;
            Ok(evaluated(end, true, 0))
        })
        .unwrap_err();
        assert_eq!(err.code(), OPERATION_BUDGET_EXCEEDED, "{err}");
        assert_eq!(*seen.borrow(), vec![500, 510]);
        // Pre-cancelled token: not one candidate is evaluated.
        let token = crate::operation::CancellationToken::new();
        token.cancel();
        let ctx = OperationContext::with_token(token, 1_000);
        let seen = calls();
        let logged = seen.clone();
        let err = run_refinement(&spec, None, 200, &ctx, |end, _| {
            logged.borrow_mut().push(end);
            Ok(evaluated(end, true, 0))
        })
        .unwrap_err();
        assert_eq!(err.code(), OPERATION_CANCELLED, "{err}");
        assert!(seen.borrow().is_empty());
        // Cancellation landing mid-run stops the next candidate.
        let seen = calls();
        let logged = seen.clone();
        let err = run_refinement(
            &spec,
            None,
            200,
            &OperationContext::new(1_000),
            |end, ctx| {
                logged.borrow_mut().push(end);
                if logged.borrow().len() == 2 {
                    ctx.token().cancel();
                }
                Ok(evaluated(end, true, 0))
            },
        )
        .unwrap_err();
        assert_eq!(err.code(), OPERATION_CANCELLED, "{err}");
        assert_eq!(*seen.borrow(), vec![500, 510]);
    }

    #[test]
    fn report_measures_evaluations_charges_and_elapsed() {
        let spec = RefinementSpec::new(500, 520, 10, 5);
        let report = run_refinement(
            &spec,
            None,
            200,
            &OperationContext::new(1_000),
            |end, ctx| {
                ctx.charge(1)?;
                Ok(evaluated(end, true, 0))
            },
        )
        .unwrap();
        assert_eq!(report.evaluations, 3);
        assert_eq!(report.frames_charged, 3);
        assert_eq!(report.cache_computed_frames, 360);
        assert_eq!(report.cache_reused_frames, 0);
        assert_eq!(report.spec, spec);
    }
}
