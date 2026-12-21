//! Single-shot planning: declared brief, measurement, assessment,
//! decision and repair proposal as distinct responsibilities (SAI-046).
//!
//! - Document: [`Brief`] and [`Patch`] are the declared v1 JSON surface;
//!   neither measures nor judges anything.
//! - Observation: [`Measurement`] (per frame) and [`CandidateObservation`]
//!   (the decision's only input, buildable synthetically) say what was seen.
//! - Assessment: [`failure_at`] and [`assess_samples`] judge measurements
//!   against declared windows; they render nothing.
//! - Evidence semantics (SAI-077, [`evidence`]): per-shot subject
//!   declarations, per-subject observations and applicability-aware
//!   verdicts (`Pass`/`Fail`/`Unknown`/`Inapplicable`, never coerced)
//!   over the same declared windows.
//! - Decision: [`select_candidate`], [`decide_plan`] and
//!   [`best_failure_candidate`] are pure over observations (SAI-037).
//! - Repair: [`Brief::plan`] turns a decision into the proposed [`Patch`];
//!   a proposal is not an approval (see [`Provenance`]).
//! - Resources (SAI-048): the `*_with_ctx` variants charge one unit
//!   per frame to the shared [`OperationContext`] before measuring
//!   it and abort with [`OperationError`] at any boundary, so a
//!   cancelled or over-budget sweep certifies nothing; the plain
//!   entry points delegate with an unlimited context.
//! - Search (SAI-080, [`search`]): optional bounded local
//!   refinement over declared bounds by dense grid — every grid
//!   point is evaluated, so no monotonic-visibility assumption can
//!   prune a recovering region — with the discrete plan result
//!   kept untouched, the director [`Preference`] applied to the
//!   evaluated set only, and a per-candidate explanation (SAI-077
//!   verdict, margin, first failure) plus measured cost.
//! - Identity (SAI-047): document revision, geometry, evaluation and
//!   render fingerprints are separate semantic hashes; see the
//!   fingerprint constants below. None of them mixes source bytes, so
//!   a comment-only or rename-only refactor rotates none of them.
//!
//! The contract does not accept threshold changes through a patch.
use crate::operation::{OperationContext, OperationError};
use crate::scene::{H, Layout, Surface, View, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Local reuse of opaque measures per scene, view and frame
/// (SAI-019): geometric key separate from the authorship revision and
/// the rule hash.
pub mod evidence;
pub mod measure_cache;
pub mod search;
pub use evidence::{
    ConstraintKind, ConstraintVerdict, EvidenceClock, EvidenceKey, EvidenceWindows, OccluderShare,
    RepresentationComparison, ShotEvidence, SubjectDeclaration, SubjectDeclarationError,
    SubjectFrameObservation, SubjectObservation, SubjectRepresentationComparison, SubjectVerdict,
    Verdict, aggregate_verdicts, assess_shot_evidence, compare_representations, legacy_declaration,
    observation_from_group, validate_subject_actors, validate_subjects,
};
pub use measure_cache::{MEASURER_SEMANTIC_VERSION, MeasureCache, MeasureStats};
pub use search::{
    CandidateExplanation, EvaluatedCandidate, INVALID_REFINEMENT_BOUNDS, REASON_EVIDENCE_NOT_PASS,
    REASON_FAILING, REASON_ORIGINAL_KEPT, REASON_PASSING_NOT_PREFERRED,
    REASON_SELECTED_MINIMAL_TRAVEL, REASON_SELECTED_MINIMAL_TRAVEL_FALLBACK,
    REASON_SELECTED_ONE_FRAME_MARGIN, REFINEMENT_CANDIDATE_BUDGET_EXCEEDED, REFINEMENT_CLAIM,
    REFINEMENT_STRATEGY, RefinementError, RefinementReport, RefinementSpec, RobustnessSummary,
    explain_candidates, refinement_grid, run_refinement,
};

/// Epistemic provenance of a value in the shot/assembly pipeline (SAI-046).
///
/// The five kinds answer to different authorities and must not be confused:
///
/// - `Declared`: written in a document (`Brief`, `Film`, rules, a patch
///   document). Declaring something does not make it true.
/// - `Measured`: produced by measuring a built view ([`Measurement`],
///   `CutSample`). No rule was applied yet.
/// - `Evaluated`: a rule judged measurements (`Evaluation`, `FilmVerdict`,
///   `CutContinuity`, `CandidateObservation`, `Plan`). Only evaluated
///   evidence can pass or certify an objective constraint.
/// - `Inferred`: derived from evaluated values without new measurement
///   (reveal margin, viable-from alternative; see [`Inferred`]). An
///   inference may order or explain, but never certifies a constraint.
/// - `Approved`: issued by the authorization surface
///   (`crate::authorization`), never derived inside `planner`/`film`.
///   Search proposals (`Patch`, `FilmPatch`) are declared proposals over
///   evaluated evidence, not approvals; `Film::apply_film_patch` is the
///   gate that consumes an approval supplied by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Declared,
    Measured,
    Evaluated,
    Inferred,
    Approved,
}
impl Provenance {
    /// Stable lowercase name of the provenance kind.
    pub fn name(self) -> &'static str {
        match self {
            Provenance::Declared => "declared",
            Provenance::Measured => "measured",
            Provenance::Evaluated => "evaluated",
            Provenance::Inferred => "inferred",
            Provenance::Approved => "approved",
        }
    }
}

/// A value inferred from evaluated evidence, without new measurement
/// (SAI-046): the reveal margin and the viable-from alternative.
///
/// The wrapper is the guard: it exposes only the raw value for reporting
/// or for ordering among already-evaluated candidates. There is
/// deliberately no conversion to a pass/certification verdict, so no
/// inference can certify an objective constraint by construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inferred<T>(pub T);
impl<T> Inferred<T> {
    /// The inferred value, for reporting as an alternative.
    pub fn value(self) -> T {
        self.0
    }
    /// Provenance of every `Inferred` value.
    pub fn provenance(self) -> Provenance {
        Provenance::Inferred
    }
}

/// Semantic version of the declared documents (SAI-047): bump it ONLY
/// when the meaning of a declared field changes (reinterpretation or
/// removal), not when a document's values change — values already
/// rotate the document revision by content. A source-only refactor
/// never bumps it.
pub const DOCUMENT_REVISION_VERSION: u32 = 1;

/// Semantic version of the evaluator (SAI-047): bump it ONLY when the
/// judgment semantics change — `failure_at`, `assess_samples`, margin /
/// viable computation or candidate selection. Equivalent refactors
/// (comments, renames, internal restructuring) must not bump it: they
/// preserve every evaluation fingerprint.
pub const EVALUATOR_SEMANTIC_VERSION: u32 = 1;

/// Semantic version of the renderer (SAI-047): bump it ONLY when the
/// image pipeline semantics change — shading, grading, grain or JPEG
/// encoding choices. Appearance values are fingerprint inputs, not
/// version bumps; a comment-only edit never bumps it.
pub const RENDERER_SEMANTIC_VERSION: u32 = 1;

fn hex32(key: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in key {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Document revision recipe (SAI-047): Blake3 of the domain separator,
/// [`DOCUMENT_REVISION_VERSION`] and the canonical document bytes.
/// Shared by `Brief` and `Film` so both documents follow one policy.
pub(crate) fn hash_document_revision(domain: &[u8], document_json: &[u8]) -> String {
    let mut h = blake3::Hasher::new();
    h.update(domain);
    h.update(&DOCUMENT_REVISION_VERSION.to_le_bytes());
    h.update(document_json);
    h.finalize().to_hex().to_string()
}

/// Evaluation fingerprint (SAI-047) over already taken measurements:
/// the samples, the declared constraints (windows, percentages and
/// selection preference), the raster size and the evaluator semantic
/// version. A semantic evaluator change (version bump) or a threshold
/// change (constraints) rotates the fingerprint; a measurer or
/// appearance change alone does not — those rotate, respectively, the
/// geometry and render fingerprints instead. The explicit
/// `evaluator_version` parameter is the seam tests use to simulate a
/// bump without mutating the constant.
#[allow(clippy::too_many_arguments)]
pub fn evaluation_fingerprint_for(
    samples: &[Measurement],
    keep_hidden_until: u32,
    max_visible_before_pct: u8,
    show_from: u32,
    min_visible_pct: u8,
    min_screen_pct: u8,
    preference: Option<Preference>,
    evaluator_version: u32,
) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:evaluation:v1");
    h.update(&evaluator_version.to_le_bytes());
    h.update(&(W as u32).to_le_bytes());
    h.update(&(H as u32).to_le_bytes());
    h.update(&keep_hidden_until.to_le_bytes());
    h.update(&[max_visible_before_pct]);
    h.update(&show_from.to_le_bytes());
    h.update(&[min_visible_pct, min_screen_pct]);
    h.update(&[match preference {
        None => 0,
        Some(Preference::MinimalTravel) => 1,
        Some(Preference::OneFrameMargin) => 2,
    }]);
    for m in samples {
        h.update(&m.frame.to_le_bytes());
        h.update(&m.isolated_px.to_le_bytes());
        h.update(&m.visible_px.to_le_bytes());
        h.update(&[u8::from(m.clipped)]);
        h.update(&[match m.diagnostic {
            Diagnostic::NoSubject => 0,
            Diagnostic::Covered => 1,
            Diagnostic::Clipped => 2,
            Diagnostic::Partial => 3,
            Diagnostic::Clear => 4,
        }]);
        match &m.occlusion {
            None => {
                h.update(&[0]);
            }
            Some(o) => {
                h.update(&[1]);
                h.update(o.by.as_bytes());
                h.update(&[0]);
                h.update(&o.depth_cm.to_le_bytes());
                h.update(&o.px.to_le_bytes());
            }
        }
    }
    h.finalize().to_hex().to_string()
}

/// Render fingerprint (SAI-047): the geometry being imaged, the
/// appearance grade (view, seed, instant, fog, amber, simplified
/// water) and the renderer semantic version. A visual-only change
/// rotates this fingerprint and never the geometry fingerprint: the
/// same measured frame can be regraded without remeasuring. The
/// explicit `renderer_version` parameter is the bump seam for tests.
#[allow(clippy::too_many_arguments)]
pub fn render_fingerprint_for(
    geometry_key: &[u8; 32],
    appearance_view: &str,
    seed: u64,
    instant: f32,
    fog: f32,
    amber: [f32; 3],
    simple_water: bool,
    renderer_version: u32,
) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:render:v1");
    h.update(&renderer_version.to_le_bytes());
    h.update(geometry_key);
    h.update(appearance_view.as_bytes());
    h.update(&[0]);
    h.update(&seed.to_le_bytes());
    h.update(&instant.to_bits().to_le_bytes());
    h.update(&fog.to_bits().to_le_bytes());
    for c in amber {
        h.update(&c.to_bits().to_le_bytes());
    }
    h.update(&[u8::from(simple_water)]);
    h.finalize().to_hex().to_string()
}

/// Build provenance (SAI-047), recorded separately where evidence is
/// produced (lab reports): the semantic version constants plus a hash
/// of the `planner`/`scene`/`film` source bytes at compile time, for
/// traceability of which binary produced an artifact. It never
/// invalidates anything: any source edit rotates
/// `source_fingerprint` and no document revision, cache key,
/// evaluation or render fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BuildProvenance {
    pub document_revision_version: u32,
    pub measurer_semantic_version: u32,
    pub evaluator_semantic_version: u32,
    pub renderer_semantic_version: u32,
    /// Blake3 of the participating source bytes. Traceability only.
    pub source_fingerprint: String,
}

/// Provenance of the running binary, without shelling out to git.
pub fn build_provenance() -> BuildProvenance {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:build-provenance:v1");
    h.update(include_bytes!("scene.rs"));
    h.update(include_bytes!("planner.rs"));
    h.update(include_bytes!("film.rs"));
    BuildProvenance {
        document_revision_version: DOCUMENT_REVISION_VERSION,
        measurer_semantic_version: MEASURER_SEMANTIC_VERSION,
        evaluator_semantic_version: EVALUATOR_SEMANTIC_VERSION,
        renderer_semantic_version: RENDERER_SEMANTIC_VERSION,
        source_fingerprint: h.finalize().to_hex().to_string(),
    }
}

/// Preference the direction declares when choosing among valid candidates.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preference {
    /// Minimum travel: the valid candidate closest to the original end.
    MinimalTravel,
    /// One-frame margin: the valid candidate keeping the reveal even if the
    /// reveal moves one frame earlier.
    OneFrameMargin,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub version: u8,
    pub shot: String,
    pub fps: u16,
    pub frames: u16,
    pub camera_end_cm: u16,
    pub candidate_ends_cm: Vec<u16>,
    /// Hidden interval [0, keep_hidden_until).
    pub keep_hidden_until: u16,
    pub max_visible_before_pct: u8,
    /// Reveal interval [show_from, frames).
    pub show_from: u16,
    pub min_visible_pct: u8,
    pub min_screen_pct: u8,
    /// Selection preference among valid candidates. If none is declared,
    /// the v1 tie-break applies: the valid one closest to the original end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preference: Option<Preference>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Patch {
    SetCameraEnd {
        shot: String,
        base_revision: String,
        end_cm: u16,
    },
}
impl Patch {
    /// A patch document declares a repair proposal over evaluated
    /// evidence; it is not an approval (see [`Provenance::Approved`]).
    pub fn provenance(&self) -> Provenance {
        Provenance::Declared
    }
}
/// Geometric state of the subject in a frame. The order reflects the
/// gravity of the fact: no subject, covered, clipped, partly covered, free.
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Diagnostic {
    /// The subject is not projected in the frame.
    NoSubject,
    /// The subject is fully covered.
    Covered,
    /// The subject touches the frame edge.
    Clipped,
    /// Part of the subject stays covered.
    Partial,
    /// The subject is seen whole and unclipped.
    Clear,
}
/// Identification of the opaque primitive covering the subject.
#[derive(Debug, Serialize, Clone, Copy)]
pub struct Occlusion {
    /// Identifier of the covering primitive.
    pub by: &'static str,
    /// Depth of the covered point closest to the camera, in centimeters.
    pub depth_cm: u32,
    /// Subject pixels covered by that primitive.
    pub px: u32,
}
#[derive(Debug, Serialize, Clone, Copy)]
pub struct Measurement {
    pub frame: u16,
    pub isolated_px: u32,
    pub visible_px: u32,
    pub clipped: bool,
    /// Geometric state of the subject in the frame.
    pub diagnostic: Diagnostic,
    /// What covers the subject in the frame, if anything covers it.
    pub occlusion: Option<Occlusion>,
}
impl Measurement {
    /// A measurement is observed evidence: no rule has judged it yet.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
    pub fn pct(&self) -> Option<f64> {
        (self.isolated_px > 0).then(|| 100.0 * self.visible_px as f64 / self.isolated_px as f64)
    }
    fn failure(&self, b: &Brief) -> Option<&'static str> {
        failure_at(
            self,
            u32::from(self.frame),
            u32::from(b.keep_hidden_until),
            b.max_visible_before_pct,
            u32::from(b.show_from),
            b.min_visible_pct,
            b.min_screen_pct,
        )
    }
}
/// Failure reason of a frame under a hidden window and a reveal window
/// expressed on the clock ruling in `at`.
///
/// In v1 the clock is the shot frame. The assembly passes the world or
/// output frame, per the clock declared in its rules, without changing
/// the geometric rule.
pub fn failure_at(
    m: &Measurement,
    at: u32,
    keep_hidden_until: u32,
    max_visible_before_pct: u8,
    show_from: u32,
    min_visible_pct: u8,
    min_screen_pct: u8,
) -> Option<&'static str> {
    let v = 100 * m.visible_px;
    let area = m.isolated_px;
    if area == 0 {
        Some("out_of_view")
    } else if m.clipped {
        Some("clipped")
    } else if at < keep_hidden_until && v > u32::from(max_visible_before_pct) * area {
        Some("early_reveal")
    } else if at >= show_from && v < u32::from(min_visible_pct) * area {
        Some("occluded")
    } else if at >= show_from && v < u32::from(min_screen_pct) * (W * H) as u32 {
        Some("too_small")
    } else {
        None
    }
}

/// Aggregate judgment of a sequence of measurements under declared
/// windows (SAI-046): the assessment seam between observation and
/// decision. Pure over the measurements it receives — in tests they can
/// be built synthetically, without measuring any view — and the exact
/// aggregation `Brief::evaluate` applies to a measured sweep, so a
/// synthetic sequence and a rendered one are judged identically.
///
/// `samples` are expected in frame order on the shot-local clock (the
/// v1 surface: `Measurement::frame`); the window bounds are positions
/// on that same clock. This is the one place where the primitive frame
/// numbers of the v1 document are consumed as assessment input.
#[derive(Clone, Debug, PartialEq)]
pub struct SampleAssessment {
    pub passed: bool,
    pub first_failure: Option<(u16, &'static str)>,
    pub failed_frames: u16,
    pub hidden_max_pct: f64,
    pub reveal_min_pct: f64,
    /// Frame where the reveal visibility minimum is reached.
    pub reveal_min_pct_frame: u16,
    pub reveal_min_screen_pct: f64,
    /// Frame where the reveal occupation minimum is reached.
    pub reveal_min_screen_pct_frame: u16,
}
impl SampleAssessment {
    /// An assessment is evaluated evidence over measurements.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}

/// Judges `samples` under the declared windows: see [`SampleAssessment`].
pub fn assess_samples(
    samples: &[Measurement],
    keep_hidden_until: u32,
    max_visible_before_pct: u8,
    show_from: u32,
    min_visible_pct: u8,
    min_screen_pct: u8,
) -> SampleAssessment {
    let reveal_frame = u16::try_from(show_from).unwrap_or(u16::MAX);
    let mut a = SampleAssessment {
        passed: true,
        first_failure: None,
        failed_frames: 0,
        hidden_max_pct: 0.,
        reveal_min_pct: 100.,
        reveal_min_pct_frame: reveal_frame,
        reveal_min_screen_pct: 100.,
        reveal_min_screen_pct_frame: reveal_frame,
    };
    for m in samples {
        let at = u32::from(m.frame);
        if let Some(reason) = failure_at(
            m,
            at,
            keep_hidden_until,
            max_visible_before_pct,
            show_from,
            min_visible_pct,
            min_screen_pct,
        ) {
            a.passed = false;
            if a.first_failure.is_none() {
                a.first_failure = Some((m.frame, reason));
            }
            a.failed_frames += 1;
        }
        if at < keep_hidden_until {
            a.hidden_max_pct = a.hidden_max_pct.max(m.pct().unwrap_or(0.));
        }
        if at >= show_from {
            // The worst value and its instant: on tie the first frame wins.
            let pct = m.pct().unwrap_or(0.);
            if pct < a.reveal_min_pct {
                a.reveal_min_pct = pct;
                a.reveal_min_pct_frame = m.frame;
            }
            let screen = 100.0 * m.visible_px as f64 / (W * H) as f64;
            if screen < a.reveal_min_screen_pct {
                a.reveal_min_screen_pct = screen;
                a.reveal_min_screen_pct_frame = m.frame;
            }
        }
    }
    a
}
#[derive(Debug, Serialize)]
pub struct Evaluation {
    pub end_cm: u16,
    pub passed: bool,
    pub first_failure: Option<(u16, &'static str)>,
    pub failed_frames: u16,
    pub hidden_max_pct: f64,
    pub reveal_min_pct: f64,
    /// Frame where the reveal visibility minimum is reached.
    pub reveal_min_pct_frame: u16,
    pub reveal_min_screen_pct: f64,
    /// Frame where the reveal occupation minimum is reached.
    pub reveal_min_screen_pct_frame: u16,
    /// Frames the reveal may move earlier without breaking the contract.
    pub margin_frames: u16,
    /// Frame from which the reveal would be viable if the deadline moved.
    /// Temporal alternative: it does not enter the camera patch.
    pub viable_from: Option<u16>,
    /// What covers the subject in the first failed frame.
    pub first_failure_occlusion: Option<Occlusion>,
    /// Primitive covering most pixels in the whole shot.
    pub occluder: Option<&'static str>,
    /// Pixels covered by that primitive in the whole shot.
    pub occluder_px: u32,
    /// Measure reuse in this evaluation. With no cache, the whole shot counts
    /// as recomputed and nothing as reused.
    pub cache: MeasureStats,
    pub samples: Vec<Measurement>,
}
impl Evaluation {
    /// An evaluation is declared rules applied to measurements.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
    /// Reveal margin as inference: it orders already-valid candidates
    /// (see [`select_candidate`]) but never makes a failing one pass.
    pub fn inferred_margin(&self) -> Inferred<u16> {
        Inferred(self.margin_frames)
    }
    /// Viable-from alternative as inference: a temporal explanation of a
    /// failure, never a certification of the declared reveal.
    pub fn inferred_viable_from(&self) -> Option<Inferred<u16>> {
        self.viable_from.map(Inferred)
    }
}
#[derive(Serialize)]
pub struct Plan {
    pub base_revision: String,
    pub status: &'static str,
    /// Applied preference, if the scene declares one.
    pub preference: Option<Preference>,
    pub candidates: Vec<Summary>,
    pub patch: Option<Patch>,
    /// Best failure explanation when no candidate passes.
    pub failure: Option<Failure>,
    /// Measure reuse totals summed over all candidates. Only appears if the
    /// plan was requested with cache; without it the report is the usual one,
    /// without this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<MeasureStats>,
}
impl Plan {
    /// A plan reports evaluated candidates and the decision over them;
    /// its patch, if any, is a declared proposal, not an approval.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}
/// Best failure explanation of a set of candidates with no solution.
#[derive(Serialize)]
pub struct Failure {
    /// Candidate closest to passing.
    pub end_cm: u16,
    /// First frame failing.
    pub frame: u16,
    /// Reason of the failure.
    pub reason: &'static str,
    /// Frame from which the reveal would be viable if the deadline moved.
    /// Temporal alternative: it does not enter the camera patch.
    pub viable_from: Option<u16>,
}
#[derive(Serialize)]
pub struct Summary {
    pub end_cm: u16,
    passed: bool,
    /// SAI-077 verdict of this candidate's evidence (SAI-080):
    /// judged by `plan` through the evidence layer over the same
    /// samples, so `pass` here and `passed` above are read
    /// together, never one in place of the other.
    verdict: Verdict,
    /// Absolute displacement from the original camera end (SAI-080).
    displacement_cm: u16,
    /// Whether the declared preference selected this candidate
    /// among the evaluated discrete candidates (SAI-080).
    selected: bool,
    /// Why the policy did or did not pick it (SAI-080 vocabulary;
    /// see [`search`]).
    selection_reason: &'static str,
    failed_frames: u16,
    first_failure: Option<(u16, &'static str)>,
    hidden_max_pct: f64,
    reveal_min_pct: f64,
    /// Frame where the reveal visibility minimum is reached.
    reveal_min_pct_frame: u16,
    reveal_min_screen_pct: f64,
    /// Frame where the reveal occupation minimum is reached.
    reveal_min_screen_pct_frame: u16,
    /// Frames the reveal may move earlier without breaking the contract.
    margin_frames: u16,
    /// Frame from which the reveal would be viable if the deadline moved.
    /// Temporal alternative: it does not enter the camera patch.
    viable_from: Option<u16>,
    /// What covers the subject in the candidate's first failed frame.
    first_failure_occlusion: Option<Occlusion>,
}
impl Summary {
    /// A summary is the evaluated projection of an [`Evaluation`].
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
    /// Viable-from alternative as inference (see
    /// [`Evaluation::inferred_viable_from`]).
    pub fn inferred_viable_from(&self) -> Option<Inferred<u16>> {
        self.viable_from.map(Inferred)
    }
}
impl From<&Evaluation> for Summary {
    fn from(e: &Evaluation) -> Self {
        Self {
            end_cm: e.end_cm,
            passed: e.passed,
            // Provisional until `plan` judges the evidence and
            // applies the preference over all candidates: the
            // legacy mapping, no selection yet.
            verdict: if e.passed {
                Verdict::Pass
            } else {
                Verdict::Fail
            },
            displacement_cm: 0,
            selected: false,
            selection_reason: if e.passed {
                search::REASON_PASSING_NOT_PREFERRED
            } else {
                search::REASON_FAILING
            },
            failed_frames: e.failed_frames,
            first_failure: e.first_failure,
            hidden_max_pct: e.hidden_max_pct,
            reveal_min_pct: e.reveal_min_pct,
            reveal_min_pct_frame: e.reveal_min_pct_frame,
            reveal_min_screen_pct: e.reveal_min_screen_pct,
            reveal_min_screen_pct_frame: e.reveal_min_screen_pct_frame,
            margin_frames: e.margin_frames,
            viable_from: e.viable_from,
            first_failure_occlusion: e.first_failure_occlusion,
        }
    }
}
/// Observation of a candidate for selection-decision purposes (SAI-037):
/// what the policy needs to know about an alternative without looking at
/// pixels. Geometric measurement produces [`Measurement`] per frame and
/// judgment aggregates [`Evaluation`]; this projection is the decision's
/// only input, so in tests it can be built synthetically, without invoking
/// the `measure_counts` sweep nor rendering.
/// renderizar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateObservation {
    pub end_cm: u16,
    pub passed: bool,
    pub failed_frames: u16,
    pub first_failure: Option<(u16, &'static str)>,
    /// Inferred margin, projected as observed data: it may only order
    /// candidates that already passed (see [`select_candidate`]).
    pub margin_frames: u16,
    /// Inferred temporal alternative; never a certification.
    pub viable_from: Option<u16>,
}
impl CandidateObservation {
    /// An observation is the evaluated projection the decision consumes.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}
impl From<&Evaluation> for CandidateObservation {
    fn from(e: &Evaluation) -> Self {
        Self {
            end_cm: e.end_cm,
            passed: e.passed,
            failed_frames: e.failed_frames,
            first_failure: e.first_failure,
            margin_frames: e.margin_frames,
            viable_from: e.viable_from,
        }
    }
}
impl From<&Summary> for CandidateObservation {
    fn from(s: &Summary) -> Self {
        Self {
            end_cm: s.end_cm,
            passed: s.passed,
            failed_frames: s.failed_frames,
            first_failure: s.first_failure,
            margin_frames: s.margin_frames,
            viable_from: s.viable_from,
        }
    }
}

/// Index of the valid candidate the policy prefers, or `None` if none passes.
/// Pure decision over observations: it measures nothing.
///
/// With no declared preference (and with [`Preference::MinimalTravel`]) the
/// valid one closest to the original end wins and, on tie, the smallest.
/// With [`Preference::OneFrameMargin`] only valid candidates keeping the
/// reveal even if it moves one frame earlier enter; if none keeps that
/// margin, it falls back to the previous tie-break.
pub fn select_candidate(
    preference: Option<Preference>,
    camera_end_cm: u16,
    candidates: &[CandidateObservation],
) -> Option<usize> {
    let valid: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.passed)
        .map(|(i, _)| i)
        .collect();
    if valid.is_empty() {
        return None;
    }
    let pool: Vec<usize> = match preference {
        Some(Preference::OneFrameMargin) => {
            let con_margen: Vec<usize> = valid
                .iter()
                .copied()
                .filter(|&i| candidates[i].margin_frames >= 1)
                .collect();
            if con_margen.is_empty() {
                valid
            } else {
                con_margen
            }
        }
        _ => valid,
    };
    pool.into_iter().min_by_key(|&i| {
        (
            candidates[i].end_cm.abs_diff(camera_end_cm),
            candidates[i].end_cm,
        )
    })
}

/// Best failure explanation among failing observations: the one failing least
/// and, on tie, the one enduring most frames before the first failure. Pure
/// decision, like [`select_candidate`].
pub fn best_failure_candidate(
    camera_end_cm: u16,
    candidates: &[CandidateObservation],
) -> Option<Failure> {
    candidates
        .iter()
        .filter(|c| !c.passed)
        .min_by_key(|c| {
            (
                c.failed_frames,
                c.first_failure.map_or(u16::MAX, |(f, _)| u16::MAX - f),
                c.end_cm.abs_diff(camera_end_cm),
                c.end_cm,
            )
        })
        .and_then(|c| {
            let (frame, reason) = c.first_failure?;
            Some(Failure {
                end_cm: c.end_cm,
                frame,
                reason,
                viable_from: c.viable_from,
            })
        })
}

/// Plan decision over candidate observations: keep the original end if it is
/// chosen, propose another camera or declare that no candidate passes. Pure:
/// the patch and the report status derive from it in `plan`.
/// se derivan de ella en `plan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanDecision {
    AlreadyValid { end_cm: u16 },
    Proposed { end_cm: u16 },
    Unsatisfied,
}
pub fn decide_plan(
    preference: Option<Preference>,
    camera_end_cm: u16,
    candidates: &[CandidateObservation],
) -> PlanDecision {
    match select_candidate(preference, camera_end_cm, candidates) {
        None => PlanDecision::Unsatisfied,
        Some(i) if candidates[i].end_cm == camera_end_cm => PlanDecision::AlreadyValid {
            end_cm: candidates[i].end_cm,
        },
        Some(i) => PlanDecision::Proposed {
            end_cm: candidates[i].end_cm,
        },
    }
}

/// Primitive covering most pixels. Tie: the closest and, if also tied, the
/// catalogue's first.
fn dominant(px: &[u32; 2], depth: &[f32; 2]) -> Option<(Surface, u32, f32)> {
    let mut best = None;
    for surface in [Surface::Pier, Surface::Drone] {
        let i = surface.index();
        if px[i] == 0 {
            continue;
        }
        let candidate = (surface, px[i], depth[i]);
        let better = match best {
            None => true,
            Some((_, best_px, best_depth)) => {
                candidate.1 > best_px || (candidate.1 == best_px && candidate.2 < best_depth)
            }
        };
        if better {
            best = Some(candidate);
        }
    }
    best
}
/// Dominant occlusion of a frame or of the shot.
fn occlusion_of(px: &[u32; 2], depth: &[f32; 2]) -> Option<Occlusion> {
    dominant(px, depth).map(|(surface, px, depth)| Occlusion {
        by: surface.id(),
        depth_cm: (100.0 * depth).round() as u32,
        px,
    })
}
/// Measure of a frame and covered pixels per primitive, with its depth.
///
/// Single measurement loop: shared by the v1 shot and the assembly.
fn measure_counts(view: &View, frame: u16) -> (Measurement, [u32; 2], [f32; 2]) {
    let mut m = Measurement {
        frame,
        isolated_px: 0,
        visible_px: 0,
        clipped: false,
        diagnostic: Diagnostic::Clear,
        occlusion: None,
    };
    let mut blocked_px = [0u32; 2];
    let mut blocked_depth = [f32::INFINITY; 2];
    for y in 0..H {
        for x in 0..W {
            let s = view.sample(x, y);
            if s.drone_t.is_some() {
                m.isolated_px += 1;
                if s.visible() {
                    m.visible_px += 1;
                } else if let Some((surface, t)) = s.occluder() {
                    let i = surface.index();
                    blocked_px[i] += 1;
                    blocked_depth[i] = blocked_depth[i].min(t);
                }
                m.clipped |= x == 0 || y == 0 || x == W - 1 || y == H - 1;
            }
        }
    }
    m.diagnostic = if m.isolated_px == 0 {
        Diagnostic::NoSubject
    } else if m.visible_px == 0 {
        Diagnostic::Covered
    } else if m.clipped {
        Diagnostic::Clipped
    } else if m.visible_px < m.isolated_px {
        Diagnostic::Partial
    } else {
        Diagnostic::Clear
    };
    m.occlusion = occlusion_of(&blocked_px, &blocked_depth);
    (m, blocked_px, blocked_depth)
}

/// Geometric measure of the subject in an already built frame.
pub fn measure_view(view: &View, frame: u16) -> Measurement {
    measure_counts(view, frame).0
}
/// The subject is revealed enough in this frame: it fits in the shot and reaches
/// both reveal minimums.
fn revealable(b: &Brief, m: &Measurement) -> bool {
    let v = 100 * m.visible_px;
    m.isolated_px > 0
        && !m.clipped
        && v >= u32::from(b.min_visible_pct) * m.isolated_px
        && v >= u32::from(b.min_screen_pct) * (W * H) as u32
}
/// Consecutive frames before the deadline that would also reveal: the margin
/// allowing the reveal to move earlier without breaking the contract.
fn margin_of(b: &Brief, e: &Evaluation) -> u16 {
    let mut margin = 0;
    let mut f = b.show_from;
    // The margin cannot enter the hidden window: there the subject must
    // stay hidden.
    while f > b.keep_hidden_until {
        if !revealable(b, &e.samples[f as usize - 1]) {
            break;
        }
        margin += 1;
        f -= 1;
    }
    margin
}
/// From which frame the reveal would hold until the shot's end.
///
/// A temporal alternative only exists when the first failure is visibility
/// inside the reveal window: moving the deadline takes that frame out of the
/// window, but fixes neither a clip nor an early failure.
fn viable_of(b: &Brief, e: &Evaluation) -> Option<u16> {
    let (frame, reason) = e.first_failure?;
    if frame < b.show_from || !matches!(reason, "occluded" | "too_small") {
        return None;
    }
    (b.show_from + 1..b.frames).find(|&f| {
        // The tail must hold until the shot's end.
        let cola = e.samples.iter().filter(|m| m.frame >= f);
        if !cola.clone().all(|m| revealable(b, m)) {
            return false;
        }
        // What stays outside the window can only fail by visibility.
        e.samples
            .iter()
            .filter(|m| m.frame < f)
            .all(|m| matches!(m.failure(b), None | Some("occluded") | Some("too_small")))
    })
}
impl Brief {
    /// The brief is the declared document of the single shot.
    pub fn provenance(&self) -> Provenance {
        Provenance::Declared
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1
            || self.shot.is_empty()
            || self.shot.len() > 48
            || !self
                .shot
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err("Incorrect version or identifier".into());
        }
        let ordered = 0 < self.keep_hidden_until
            && self.keep_hidden_until < self.show_from
            && self.show_from < self.frames;
        if !(1..=60).contains(&self.fps) || !(3..=240).contains(&self.frames) || !ordered {
            return Err("Invalid rate or intervals".into());
        }
        if self.max_visible_before_pct >= self.min_visible_pct
            || self.min_visible_pct > 100
            || !(1..=100).contains(&self.min_screen_pct)
        {
            return Err("Incompatible percentages".into());
        }
        if self.candidate_ends_cm.len() > 24
            || self.camera_end_cm > 900
            || self.candidate_ends_cm.iter().any(|&v| v > 900)
        {
            return Err("Up to 24 alternatives allowed in a 0 to 900 cm lane".into());
        }
        Ok(())
    }
    /// Document revision (SAI-047): Blake3 of the declared brief alone
    /// (`domain + DOCUMENT_REVISION_VERSION + canonical JSON`).
    ///
    /// Content edits rotate it (including thresholds: a threshold is
    /// declared content, so the previous patch goes stale), but
    /// source-text edits, input formatting (key order, whitespace),
    /// cache state and appearance never do. It is the value published
    /// as `base_revision` in plan/check/diagnose outputs — the field
    /// name is kept with the new semantics: revisions minted before
    /// SAI-047 mixed the `scene.rs`/`planner.rs` source bytes in, so
    /// they never match a new revision and old patches are rejected
    /// as `stale_revision`. Old evidence JSON remains readable as a
    /// historical record: its revision fields are opaque strings on
    /// read and nothing regenerates them to hide a regression.
    pub fn revision(&self) -> String {
        hash_document_revision(
            b"saiakera:brief-document:v1",
            &serde_json::to_vec(self).expect("Brief serialization"),
        )
    }
    /// Geometry fingerprint of one frame of this brief (SAI-047):
    /// the measure-cache key as hex. Thresholds, appearance and
    /// source bytes are not inputs; camera, subject, layout,
    /// resolution and the measurer semantic version are.
    pub fn geometry_fingerprint(&self, view: &View, layout: Layout) -> String {
        hex32(&measure_cache::key_for_view(
            view,
            layout,
            MEASURER_SEMANTIC_VERSION,
        ))
    }
    /// Evaluation fingerprint of measurements under this brief's
    /// declared constraints (SAI-047, see [`evaluation_fingerprint_for`]
    /// with [`EVALUATOR_SEMANTIC_VERSION`]).
    pub fn evaluation_fingerprint(&self, samples: &[Measurement]) -> String {
        evaluation_fingerprint_for(
            samples,
            u32::from(self.keep_hidden_until),
            self.max_visible_before_pct,
            u32::from(self.show_from),
            self.min_visible_pct,
            self.min_screen_pct,
            self.preference,
            EVALUATOR_SEMANTIC_VERSION,
        )
    }
    /// Render fingerprint of imaging `view` under an appearance grade
    /// given by its fields (SAI-047, see [`render_fingerprint_for`]
    /// with [`RENDERER_SEMANTIC_VERSION`]). The caller supplies the
    /// `render::Appearance` fields so `planner` does not depend on
    /// the renderer module.
    #[allow(clippy::too_many_arguments)]
    pub fn render_fingerprint(
        &self,
        view: &View,
        layout: Layout,
        appearance_view: &str,
        seed: u64,
        instant: f32,
        fog: f32,
        amber: [f32; 3],
        simple_water: bool,
    ) -> String {
        render_fingerprint_for(
            &measure_cache::key_for_view(view, layout, MEASURER_SEMANTIC_VERSION),
            appearance_view,
            seed,
            instant,
            fog,
            amber,
            simple_water,
            RENDERER_SEMANTIC_VERSION,
        )
    }
    /// Visibility rule hash: windows, percentages and selection preference.
    /// Changing it produces a new judgment (and a new document revision,
    /// rejecting the previous patch), but invalidates no geometric
    /// measure: the geometry fingerprint does not include it. It is
    /// the constraints part of [`Brief::evaluation_fingerprint`].
    #[allow(dead_code)]
    pub fn rule_fingerprint(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(b"saiakera:rule:v1");
        for v in [self.keep_hidden_until, self.show_from] {
            h.update(&v.to_le_bytes());
        }
        for v in [
            self.max_visible_before_pct,
            self.min_visible_pct,
            self.min_screen_pct,
        ] {
            h.update(&[v]);
        }
        h.update(&[match self.preference {
            None => 0,
            Some(Preference::MinimalTravel) => 1,
            Some(Preference::OneFrameMargin) => 2,
        }]);
        h.finalize().to_hex().to_string()
    }
    pub fn check(&self, p: &Patch) -> Result<Evaluation, String> {
        self.check_with_cache(p, None)
    }
    /// Like [`Brief::check`], reusing measures already published in the cache.
    /// The revision is checked equally: a patch from the previous revision is
    /// rejected before measuring anything.
    pub fn check_cached(&self, p: &Patch, cache: &MeasureCache) -> Result<Evaluation, String> {
        self.check_with_cache(p, Some(cache))
    }
    fn check_with_cache(
        &self,
        p: &Patch,
        cache: Option<&MeasureCache>,
    ) -> Result<Evaluation, String> {
        match self.check_with_ctx(p, cache, &OperationContext::unlimited()) {
            Ok(result) => result,
            Err(OperationError {
                code,
                message,
                resource: _,
            }) => {
                unreachable!("unlimited context never aborts: {code}: {message}")
            }
        }
    }

    /// Like [`Brief::check`], consulting the shared operation context
    /// at every frame boundary (SAI-048). The outer `Err` is an
    /// operation abort ([`OperationError`]: cancelled or over the
    /// shared budget) and certifies nothing; the inner `Err` is the
    /// usual domain rejection (`stale_revision` / `end_not_allowed`
    /// as text), decided before measuring anything.
    pub fn check_with_ctx(
        &self,
        p: &Patch,
        cache: Option<&MeasureCache>,
        ctx: &OperationContext,
    ) -> Result<Result<Evaluation, String>, OperationError> {
        let Patch::SetCameraEnd {
            shot,
            base_revision,
            end_cm,
        } = p;
        if shot != &self.shot || *base_revision != self.revision() {
            return Ok(Err("stale_revision".into()));
        }
        if !self.candidate_ends_cm.contains(end_cm) {
            return Ok(Err("end_not_allowed".into()));
        }
        self.evaluate_inner(*end_cm, Layout::puerto(), cache, ctx)
            .map(Ok)
    }
    pub fn view(&self, f: u16, end: u16) -> View {
        View::new(f, self.frames, self.fps, end)
    }
    /// View with an alternative arrangement of the opaque primitives.
    pub fn view_with_layout(&self, f: u16, end: u16, layout: Layout) -> View {
        View::with_layout(f, self.frames, self.fps, end, layout)
    }
    pub fn evaluate(&self, end: u16) -> Evaluation {
        self.evaluate_with_layout(end, Layout::puerto())
    }
    /// Like [`Brief::evaluate`], consulting the shared operation
    /// context at every frame boundary (SAI-048): an abort returns
    /// no evaluation, so nothing is certified from a partial sweep.
    pub fn evaluate_with_ctx(
        &self,
        end: u16,
        ctx: &OperationContext,
    ) -> Result<Evaluation, OperationError> {
        self.evaluate_inner(end, Layout::puerto(), None, ctx)
    }
    /// Like [`Brief::evaluate`], reusing geometric measures already published in
    /// the cache. Judgment derives from measures under the current rule, as cold.
    pub fn evaluate_cached(&self, end: u16, cache: &MeasureCache) -> Evaluation {
        self.evaluate_cached_with_ctx(end, cache, &OperationContext::unlimited())
            .expect("unlimited context never aborts")
    }
    /// Like [`Brief::evaluate_cached`], consulting the shared
    /// operation context (SAI-048). Cache hits charge like computed
    /// frames, so the charge of an operation does not depend on the
    /// cache state.
    pub fn evaluate_cached_with_ctx(
        &self,
        end: u16,
        cache: &MeasureCache,
        ctx: &OperationContext,
    ) -> Result<Evaluation, OperationError> {
        self.evaluate_inner(end, Layout::puerto(), Some(cache), ctx)
    }
    /// Evaluates the shot with an alternative arrangement of the opaque primitives.
    pub fn evaluate_with_layout(&self, end: u16, layout: Layout) -> Evaluation {
        self.evaluate_with_layout_ctx(end, layout, &OperationContext::unlimited())
            .expect("unlimited context never aborts")
    }
    /// Like [`Brief::evaluate_with_layout`], consulting the shared
    /// operation context (SAI-048).
    pub fn evaluate_with_layout_ctx(
        &self,
        end: u16,
        layout: Layout,
        ctx: &OperationContext,
    ) -> Result<Evaluation, OperationError> {
        self.evaluate_inner(end, layout, None, ctx)
    }
    /// Like [`Brief::evaluate_with_layout`], with measure reuse.
    #[allow(dead_code)]
    pub fn evaluate_with_layout_cached(
        &self,
        end: u16,
        layout: Layout,
        cache: &MeasureCache,
    ) -> Evaluation {
        self.evaluate_inner(end, layout, Some(cache), &OperationContext::unlimited())
            .expect("unlimited context never aborts")
    }
    fn evaluate_inner(
        &self,
        end: u16,
        layout: Layout,
        cache: Option<&MeasureCache>,
        ctx: &OperationContext,
    ) -> Result<Evaluation, OperationError> {
        let mut e = Evaluation {
            end_cm: end,
            passed: true,
            first_failure: None,
            failed_frames: 0,
            hidden_max_pct: 0.,
            reveal_min_pct: 100.,
            reveal_min_pct_frame: self.show_from,
            reveal_min_screen_pct: 100.,
            reveal_min_screen_pct_frame: self.show_from,
            margin_frames: 0,
            viable_from: None,
            first_failure_occlusion: None,
            occluder: None,
            occluder_px: 0,
            cache: MeasureStats::default(),
            samples: Vec::new(),
        };
        // Pixels covered by each primitive in the whole shot.
        let mut total_px = [0u32; 2];
        let mut total_depth = [f32::INFINITY; 2];
        for f in 0..self.frames {
            // SAI-048: charge before measuring this frame (cache hit
            // or computed alike); an abort here returns no evaluation
            // and stores no measure for this frame.
            ctx.charge(1)?;
            let view = self.view_with_layout(f, end, layout);
            // A frame's measure is reused only if the geometric key
            // matches; the rule is applied afterwards, over the
            // measure, as cold. A rejected entry is measured again
            // in this same evaluation and published again.
            let measured = cache.map(|c| {
                let key = measure_cache::key_for_view(&view, layout, c.evaluator_version());
                (key, c.lookup(&key))
            });
            let (m, blocked_px, blocked_depth) = match measured {
                Some((_, measure_cache::Lookup::Hit(cm))) => {
                    e.cache.reused_frames += 1;
                    let mut m = cm.measurement;
                    m.frame = f;
                    (m, cm.blocked_px, cm.blocked_depth)
                }
                Some((key, measure_cache::Lookup::Miss)) => {
                    e.cache.computed_frames += 1;
                    let r = measure_counts(&view, f);
                    cache.expect("there is cache if there is key").store(
                        &key,
                        &measure_cache::CachedMeasure {
                            measurement: r.0,
                            blocked_px: r.1,
                            blocked_depth: r.2,
                        },
                    );
                    r
                }
                Some((key, measure_cache::Lookup::Rejected)) => {
                    e.cache.rejected_entries += 1;
                    e.cache.computed_frames += 1;
                    let r = measure_counts(&view, f);
                    cache.expect("there is cache if there is key").store(
                        &key,
                        &measure_cache::CachedMeasure {
                            measurement: r.0,
                            blocked_px: r.1,
                            blocked_depth: r.2,
                        },
                    );
                    r
                }
                None => {
                    e.cache.computed_frames += 1;
                    measure_counts(&view, f)
                }
            };
            for i in 0..2 {
                total_px[i] += blocked_px[i];
                total_depth[i] = total_depth[i].min(blocked_depth[i]);
            }
            e.samples.push(m);
        }
        // Assessment over the measured samples (SAI-046): measuring above
        // only observed; judging is the pure seam shared with synthetic
        // measurements in tests.
        let judged = assess_samples(
            &e.samples,
            u32::from(self.keep_hidden_until),
            self.max_visible_before_pct,
            u32::from(self.show_from),
            self.min_visible_pct,
            self.min_screen_pct,
        );
        e.passed = judged.passed;
        e.first_failure = judged.first_failure;
        if let Some((f, _)) = judged.first_failure {
            e.first_failure_occlusion = e.samples[f as usize].occlusion;
        }
        e.failed_frames = judged.failed_frames;
        e.hidden_max_pct = judged.hidden_max_pct;
        e.reveal_min_pct = judged.reveal_min_pct;
        e.reveal_min_pct_frame = judged.reveal_min_pct_frame;
        e.reveal_min_screen_pct = judged.reveal_min_screen_pct;
        e.reveal_min_screen_pct_frame = judged.reveal_min_screen_pct_frame;
        if let Some((surface, px, _)) = dominant(&total_px, &total_depth) {
            e.occluder = Some(surface.id());
            e.occluder_px = px;
        }
        // The margin only exists if the candidate passes: the deadline may move
        // earlier without breaking the contract. If it does not pass, the alternative is
        // temporal and reported separately.
        if e.passed {
            let margin = margin_of(self, &e);
            e.margin_frames = margin;
        } else {
            let viable = viable_of(self, &e);
            e.viable_from = viable;
        }
        Ok(e)
    }
    pub fn plan(&self) -> Plan {
        self.plan_with_cache(None)
    }
    /// Like [`Brief::plan`], reusing measures already published in the cache when
    /// evaluating each candidate.
    pub fn plan_cached(&self, cache: &MeasureCache) -> Plan {
        self.plan_with_cache(Some(cache))
    }
    /// Like [`Brief::plan`], but keeps the evaluations of the single measurement
    /// pass, aligned with `Plan::candidates` (same order: each distinct end once).
    /// The viewer (`lab`) reuses these evaluations for the initial camera, the
    /// proposed one and the options in the same run, instead of measuring them again
    /// (SAI-042). The plan declares in `cache` the totals of that pass, in the same
    /// format as `plan_cached`.
    /// format as `plan_cached`.
    pub fn plan_with_evaluations(&self) -> (Plan, Vec<Evaluation>) {
        self.plan_with_evaluations_with_ctx(&OperationContext::unlimited())
            .expect("unlimited context never aborts")
    }
    /// Like [`Brief::plan_with_evaluations`], consulting the shared
    /// operation context at every frame of every candidate
    /// (SAI-048): an abort returns neither plan nor evaluations.
    pub fn plan_with_evaluations_with_ctx(
        &self,
        ctx: &OperationContext,
    ) -> Result<(Plan, Vec<Evaluation>), OperationError> {
        let (mut plan, evaluations) = self.plan_inner(None, ctx)?;
        let mut total = MeasureStats::default();
        for e in &evaluations {
            total.reused_frames += e.cache.reused_frames;
            total.computed_frames += e.cache.computed_frames;
            total.rejected_entries += e.cache.rejected_entries;
        }
        plan.cache = Some(total);
        Ok((plan, evaluations))
    }
    /// Like [`Brief::plan_cached`], consulting the shared operation
    /// context (SAI-048): an abort returns no plan.
    pub fn plan_with_ctx(
        &self,
        cache: Option<&MeasureCache>,
        ctx: &OperationContext,
    ) -> Result<Plan, OperationError> {
        Ok(self.plan_inner(cache, ctx)?.0)
    }
    fn plan_with_cache(&self, cache: Option<&MeasureCache>) -> Plan {
        self.plan_with_ctx(cache, &OperationContext::unlimited())
            .expect("unlimited context never aborts")
    }
    fn plan_inner(
        &self,
        cache: Option<&MeasureCache>,
        ctx: &OperationContext,
    ) -> Result<(Plan, Vec<Evaluation>), OperationError> {
        let base_revision = self.revision();
        let ends: BTreeSet<_> = self
            .candidate_ends_cm
            .iter()
            .copied()
            .chain([self.camera_end_cm])
            .collect();
        let evaluations: Vec<_> = ends
            .into_iter()
            .map(|end| self.evaluate_inner(end, Layout::puerto(), cache, ctx))
            .collect::<Result<Vec<_>, _>>()?;
        // With cache, the plan declares the reused and recomputed total summing the
        // candidates; without it there is no new field in the output.
        let cache_totals = cache.map(|_| {
            let mut total = MeasureStats::default();
            for e in &evaluations {
                total.reused_frames += e.cache.reused_frames;
                total.computed_frames += e.cache.computed_frames;
                total.rejected_entries += e.cache.rejected_entries;
            }
            total
        });
        // The decision consumes only observations: measuring and judging above already
        // produced the evaluations; choosing among them does not look at pixels again
        // (SAI-037).
        let observations: Vec<CandidateObservation> =
            evaluations.iter().map(CandidateObservation::from).collect();
        // Per-candidate explanations (SAI-080): the SAI-077 verdict
        // judged over the same samples, the displacement from the
        // original end and whether the preference selected the
        // candidate. Pure functions of the evaluations above, so
        // cold, warm and uncached plans explain identically; the
        // decision itself is unchanged (`decide_plan` below).
        let selected_index = select_candidate(self.preference, self.camera_end_cm, &observations);
        let candidates: Vec<Summary> = evaluations
            .iter()
            .zip(&observations)
            .enumerate()
            .map(|(i, (evaluation, observation))| {
                let mut summary = Summary::from(evaluation);
                summary.verdict = search::evidence_verdict_for_evaluation(self, evaluation);
                summary.displacement_cm = evaluation.end_cm.abs_diff(self.camera_end_cm);
                summary.selected = selected_index == Some(i);
                summary.selection_reason = search::selection_reason(
                    self.preference,
                    self.camera_end_cm,
                    observation,
                    observation.passed,
                    summary.selected,
                );
                summary
            })
            .collect();
        let decision = decide_plan(self.preference, self.camera_end_cm, &observations);
        let (status, patch) = match decision {
            PlanDecision::Unsatisfied => ("unsatisfied", None),
            PlanDecision::AlreadyValid { .. } => ("already_valid", None),
            PlanDecision::Proposed { end_cm } => (
                "proposed",
                Some(Patch::SetCameraEnd {
                    shot: self.shot.clone(),
                    base_revision: base_revision.clone(),
                    end_cm,
                }),
            ),
        };
        let failure = match decision {
            PlanDecision::Unsatisfied => best_failure_candidate(self.camera_end_cm, &observations),
            _ => None,
        };
        Ok((
            Plan {
                base_revision,
                status,
                preference: self.preference,
                candidates,
                patch,
                failure,
                cache: cache_totals,
            },
            evaluations,
        ))
    }
}

/// Minimum displacement, in pixels, to deem the direction of movement of the
/// projected center between two internal frames checkable.
pub const CUT_DISPLACEMENT_THRESHOLD_PX: f32 = 0.25;

/// Projected position of a point, in frame pixels.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct ScreenPosition {
    pub x_px: f32,
    pub y_px: f32,
}

/// Sample of the subject in a frame near the cut, with the evidence needed to
/// reproduce the displacement comparison.
#[derive(Clone, Debug, Serialize)]
pub struct CutSample {
    pub montage_frame: u32,
    pub shot: String,
    /// Frame inside the shot, at full width: a long cut's local
    /// index (65536 and beyond) is preserved, never wrapped or
    /// clamped (SAI-138).
    pub local_frame: u32,
    pub world_frame: u32,
    pub camera_end_cm: u16,
    /// Projected position of the subject's center, if before the camera.
    pub projected: Option<ScreenPosition>,
    /// The projected center pixel's ray hits the subject first.
    pub center_visible: bool,
    pub isolated_px: u32,
    pub visible_px: u32,
}
impl CutSample {
    /// A cut sample is measured observation: the verdict over it is
    /// [`CutContinuity`]'s, not the sample's.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
    /// Sample taken from a view already measured with [`measure_view`].
    pub fn from_view(
        montage_frame: u32,
        shot: &str,
        local_frame: u32,
        world_frame: u32,
        camera_end_cm: u16,
        view: &View,
        measurement: &Measurement,
    ) -> Self {
        let projected = view
            .project(view.drone)
            .map(|(x_px, y_px)| ScreenPosition { x_px, y_px });
        let center_visible = projected.is_some_and(|p| {
            p.x_px >= 0.0
                && p.x_px < W as f32
                && p.y_px >= 0.0
                && p.y_px < H as f32
                && view
                    .sample(
                        (p.x_px.floor() as usize).min(W - 1),
                        (p.y_px.floor() as usize).min(H - 1),
                    )
                    .visible()
        });
        Self {
            montage_frame,
            shot: shot.to_string(),
            local_frame,
            world_frame,
            camera_end_cm,
            projected,
            center_visible,
            isolated_px: measurement.isolated_px,
            visible_px: measurement.visible_px,
        }
    }
    /// Reason why this sample does not let the trajectory be fixed.
    fn unusable_reason(&self) -> Option<&'static str> {
        let inside = self.projected.is_some_and(|p| {
            p.x_px >= 0.0 && p.x_px < W as f32 && p.y_px >= 0.0 && p.y_px < H as f32
        });
        if !inside || self.isolated_px == 0 {
            Some("missing_sample")
        } else if self.visible_px == 0 {
            Some("subject_covered")
        } else if !self.center_visible {
            Some("center_occluded")
        } else {
            None
        }
    }
}

/// Internal displacement of the projected center between two frames.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Displacement {
    pub from_frame: u32,
    pub to_frame: u32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub magnitude_px: f32,
}
fn displacement(a: &CutSample, b: &CutSample) -> Option<Displacement> {
    let (pa, pb) = (a.projected?, b.projected?);
    let dx_px = pb.x_px - pa.x_px;
    let dy_px = pb.y_px - pa.y_px;
    Some(Displacement {
        from_frame: a.montage_frame,
        to_frame: b.montage_frame,
        dx_px,
        dy_px,
        magnitude_px: (dx_px * dx_px + dy_px * dy_px).sqrt(),
    })
}

/// Sense of the subject's movement across a cut, measured over both shots'
/// internal displacements.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CutVerdict {
    /// Both internal displacements keep the sense.
    Preserved,
    /// The later internal displacement reverses the earlier one.
    Inverted,
    /// Without enough evidence: the reason goes in `reason`.
    Indeterminate,
}

/// Continuity report of a cut between two shots.
///
/// Compares the previous shot's internal displacement (penultimate → last
/// frame) with the following one's (first → second). The framing jump between
/// the last frame of one shot and the first of the next does not count: only the
/// sense inside each shot rules. Direction is only required if keeping it was
/// requested; with free direction the cut is allowed as is, without judging
/// whether the jump is intentional.
#[derive(Clone, Debug, Serialize)]
pub struct CutContinuity {
    pub from_shot: String,
    pub to_shot: String,
    /// Last frame of the previous shot, in the assembly.
    pub frame_before_cut: Option<u32>,
    /// First frame of the following shot, in the assembly.
    pub frame_after_cut: Option<u32>,
    /// Projected center position exiting the previous shot.
    pub position_before_cut: Option<ScreenPosition>,
    /// Projected center position entering the following shot.
    pub position_after_cut: Option<ScreenPosition>,
    /// Internal displacement of the previous shot.
    pub displacement_before: Option<Displacement>,
    /// Internal displacement of the following shot.
    pub displacement_after: Option<Displacement>,
    /// Displacement threshold, in pixels, applied on both sides.
    pub threshold_px: f32,
    /// Whether keeping the movement direction was requested.
    pub direction_required: bool,
    pub verdict: CutVerdict,
    /// Reason of the indeterminate result, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    /// Whether the cut certifies: with required direction only a preserved verdict
    /// certifies; reversed or indeterminate do not. With free direction the same
    /// cut is allowed.
    pub certified: bool,
    /// Samples of the four internal frames, to reproduce it.
    pub samples: Vec<CutSample>,
}
impl CutContinuity {
    /// Continuity is evaluated evidence over measured samples. Note
    /// `certified` also holds when direction was not required: in that
    /// case it records "nothing was demanded", not a proof of sense —
    /// the proof is `verdict == CutVerdict::Preserved`. Only an
    /// evaluated preserved verdict certifies a required direction.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}

/// Compares internal displacements on both sides of a cut.
///
/// Receives, in assembly order, the penultimate and last frames of the previous
/// shot and the first and second of the following; each may be missing if the
/// shot does not reach. Missing samples, fully covered subject, covered center
/// or movement under threshold give an indeterminate result, which does not
/// certify the cut if direction was required to be kept.
pub fn assess_cut(
    before_prev: Option<CutSample>,
    before_last: Option<CutSample>,
    after_first: Option<CutSample>,
    after_next: Option<CutSample>,
    threshold_px: f32,
    direction_required: bool,
) -> CutContinuity {
    let displacement_before = match (&before_prev, &before_last) {
        (Some(a), Some(b)) => displacement(a, b),
        _ => None,
    };
    let displacement_after = match (&after_first, &after_next) {
        (Some(a), Some(b)) => displacement(a, b),
        _ => None,
    };
    let position_before_cut = before_last.as_ref().and_then(|s| s.projected);
    let position_after_cut = after_first.as_ref().and_then(|s| s.projected);
    let frame_before_cut = before_last.as_ref().map(|s| s.montage_frame);
    let frame_after_cut = after_first.as_ref().map(|s| s.montage_frame);

    let present: Vec<&CutSample> = before_prev
        .iter()
        .chain(before_last.iter())
        .chain(after_first.iter())
        .chain(after_next.iter())
        .collect();
    let missing_argument = before_prev.is_none()
        || before_last.is_none()
        || after_first.is_none()
        || after_next.is_none();
    // Priority of the reason: first missing evidence, then total occlusion, then the
    // covered center.
    let blocked = ["missing_sample", "subject_covered", "center_occluded"]
        .into_iter()
        .find(|reason| present.iter().any(|s| s.unusable_reason() == Some(*reason)));
    let (verdict, reason) = if missing_argument {
        (CutVerdict::Indeterminate, Some("missing_sample"))
    } else if let Some(reason) = blocked {
        (CutVerdict::Indeterminate, Some(reason))
    } else {
        let (before, after) = (displacement_before.unwrap(), displacement_after.unwrap());
        if before.magnitude_px < threshold_px || after.magnitude_px < threshold_px {
            (CutVerdict::Indeterminate, Some("below_threshold"))
        } else {
            let dot = before.dx_px * after.dx_px + before.dy_px * after.dy_px;
            if dot > 0.0 {
                (CutVerdict::Preserved, None)
            } else if dot < 0.0 {
                (CutVerdict::Inverted, None)
            } else {
                (CutVerdict::Indeterminate, Some("direction_ambiguous"))
            }
        }
    };
    let shot_of = |a: &Option<CutSample>, b: &Option<CutSample>| {
        a.as_ref()
            .or(b.as_ref())
            .map_or_else(String::new, |s| s.shot.clone())
    };
    let from_shot = shot_of(&before_last, &before_prev);
    let to_shot = shot_of(&after_first, &after_next);
    let samples: Vec<CutSample> = [before_prev, before_last, after_first, after_next]
        .into_iter()
        .flatten()
        .collect();
    CutContinuity {
        from_shot,
        to_shot,
        frame_before_cut,
        frame_after_cut,
        position_before_cut,
        position_after_cut,
        displacement_before,
        displacement_after,
        threshold_px,
        direction_required,
        verdict,
        reason,
        certified: !direction_required || verdict == CutVerdict::Preserved,
        samples,
    }
}

#[cfg(test)]
mod continuity_tests {
    use super::*;
    use glam::vec3;

    /// View as the assembly builds it: shot-local frame camera and world-clock subject.
    /// plano y sujeto del reloj del mundo.
    fn cut_view(local: u16, world: u32, shot_len: u16, end_cm: u16, layout: Layout) -> View {
        let mut view = View::with_layout(local, shot_len, 24, end_cm, layout);
        let world_view = View::with_layout(world as u16, shot_len, 24, end_cm, layout);
        view.drone = world_view.drone;
        view.seconds = world_view.seconds;
        view
    }
    fn sample(
        montage: u32,
        shot: &str,
        local: u16,
        world: u32,
        end_cm: u16,
        layout: Layout,
    ) -> CutSample {
        let view = cut_view(local, world, 60, end_cm, layout);
        let m = measure_view(&view, world as u16);
        CutSample::from_view(montage, shot, u32::from(local), world, end_cm, &view, &m)
    }
    /// Pillar behind the probe: the center stays visible in the frames.
    fn pilar_detras() -> Layout {
        Layout {
            pier_lo: vec3(-0.45, -0.1, -5.0),
            pier_hi: vec3(0.45, 6.4, -3.9),
            drone: vec3(0., 2.34, -2.),
            radius: 1.21,
        }
    }
    fn assert_visibles(muestras: &[CutSample]) {
        for m in muestras {
            assert!(
                m.center_visible && m.visible_px > 0,
                "invisible sample: {m:?}"
            );
        }
    }
    /// `true`: B enters the world offset (80) and its internal stretch reverses A's;
    /// `false`: B enters in continuo (60) and only the camera jumps, from 200 to 400 cm.
    fn classic_samples(inverted: bool) -> [CutSample; 4] {
        let layout = pilar_detras();
        let (b60, b61) = if inverted { (80, 81) } else { (60, 61) };
        [
            sample(58, "A", 58, 58, 200, layout),
            sample(59, "A", 59, 59, 200, layout),
            sample(60, "B", 0, b60, 400, layout),
            sample(61, "B", 1, b61, 400, layout),
        ]
    }

    /// SAI-006 AC1: F58→59 against F60→61 detects B's inversion at the F59/F60 cut
    /// when B enters offset from the world.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures full frames; runs in release")]
    fn ac1_detecta_la_inversion_en_el_corte_f59_f60() {
        let muestras = classic_samples(true);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        let antes = informe.displacement_before.unwrap();
        let despues = informe.displacement_after.unwrap();
        assert!(antes.magnitude_px >= CUT_DISPLACEMENT_THRESHOLD_PX);
        assert!(despues.magnitude_px >= CUT_DISPLACEMENT_THRESHOLD_PX);
        assert!(antes.dx_px * despues.dx_px + antes.dy_px * despues.dy_px < 0.0);
        assert_eq!(informe.verdict, CutVerdict::Inverted);
        assert!(!informe.certified);
        eprintln!("{}", serde_json::to_string_pretty(&informe).unwrap());
    }

    /// SAI-006 AC1: a framing jump preserving the sense on both stretches does not
    /// trigger the incident.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures full frames; runs in release")]
    fn ac1_salto_de_encuadre_sin_inversion_no_activa_la_incidencia() {
        let muestras = classic_samples(false);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        assert_eq!(informe.verdict, CutVerdict::Preserved);
        assert!(informe.certified);
    }

    /// SAI-006 AC2: the output names both shots, the projected positions on both
    /// sides of the cut, the threshold and the samples; with free direction the same
    /// reversed cut is allowed.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures full frames; runs in release")]
    fn ac2_salida_completa_y_direccion_libre_permite_el_mismo_corte() {
        let muestras = classic_samples(true);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            false,
        );
        assert_eq!(informe.verdict, CutVerdict::Inverted);
        assert!(informe.certified);
        let v = serde_json::to_value(&informe).unwrap();
        assert_eq!(v["from_shot"], "A");
        assert_eq!(v["to_shot"], "B");
        assert_eq!(v["frame_before_cut"], 59);
        assert_eq!(v["frame_after_cut"], 60);
        assert!(v["position_before_cut"]["x_px"].is_number());
        assert!(v["position_after_cut"]["x_px"].is_number());
        assert_eq!(
            v["threshold_px"].as_f64(),
            Some(f64::from(CUT_DISPLACEMENT_THRESHOLD_PX))
        );
        assert_eq!(v["direction_required"], false);
        assert_eq!(v["samples"].as_array().unwrap().len(), 4);
        assert_eq!(v["samples"][2]["shot"], "B");
        assert_eq!(v["samples"][2]["camera_end_cm"], 400);
        assert_eq!(v["samples"][2]["world_frame"], 80);
    }

    /// SAI-006 AC3: movement under threshold, missing samples and total occlusion give
    /// indeterminate, which does not certify the cut when the rule is required.
    /// cuando la regla se exige.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures full frames; runs in release")]
    fn ac3_bajo_el_umbral_es_indeterminado_y_no_certifica() {
        let muestras = classic_samples(false);
        assert_visibles(&muestras);
        let [a58, a59, b60, b61] = muestras.clone().map(Some);
        let informe = assess_cut(a58, a59, b60, b61, 5.0, true);
        assert_eq!(informe.verdict, CutVerdict::Indeterminate);
        assert_eq!(informe.reason, Some("below_threshold"));
        assert!(!informe.certified);
        assert!(
            informe.displacement_before.unwrap().magnitude_px < 5.0
                && informe.displacement_after.unwrap().magnitude_px < 5.0
        );
        // Without requiring direction, the same threshold does not block the cut.
        let [a58, a59, b60, b61] = muestras.map(Some);
        let libre = assess_cut(a58, a59, b60, b61, 5.0, false);
        assert_eq!(libre.verdict, CutVerdict::Indeterminate);
        assert!(libre.certified);
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures full frames; runs in release")]
    fn ac3_falta_de_muestras_es_indeterminado_y_no_certifica() {
        let muestras = classic_samples(false);
        assert_visibles(&muestras);
        let [a58, a59, b60, _] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            None,
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        assert_eq!(informe.verdict, CutVerdict::Indeterminate);
        assert_eq!(informe.reason, Some("missing_sample"));
        assert!(!informe.certified);
        assert!(informe.displacement_after.is_none());
        assert_eq!(informe.samples.len(), 3);
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures full frames; runs in release")]
    fn ac3_ocultacion_total_en_puerto_es_indeterminado_y_no_certifica() {
        // The two shots of examples/two-views.json over Puerto's arrangement: on entering
        // B the subject ends up fully covered.
        let layout = Layout::puerto();
        let muestras = [
            sample(58, "A", 58, 58, 200, layout),
            sample(59, "A", 59, 59, 200, layout),
            sample(60, "B", 0, 60, 400, layout),
            sample(61, "B", 1, 61, 400, layout),
        ];
        assert_eq!(muestras[2].visible_px, 0);
        assert!(muestras[2].isolated_px > 0);
        let [a58, a59, b60, b61] = muestras;
        let informe = assess_cut(
            Some(a58),
            Some(a59),
            Some(b60),
            Some(b61),
            CUT_DISPLACEMENT_THRESHOLD_PX,
            true,
        );
        assert_eq!(informe.verdict, CutVerdict::Indeterminate);
        assert_eq!(informe.reason, Some("subject_covered"));
        assert!(!informe.certified);
    }
}

/// SAI-046 seams: assessment and inference over synthetic measurements,
/// without building any view (no rendering, no measure sweep).
#[cfg(test)]
mod seam_tests {
    use super::*;

    fn synthetic(frame: u16, isolated_px: u32, visible_px: u32) -> Measurement {
        Measurement {
            frame,
            isolated_px,
            visible_px,
            clipped: false,
            diagnostic: Diagnostic::Clear,
            occlusion: None,
        }
    }

    /// Windows of a small synthetic shot: hidden [0, 2), reveal from 3.
    fn judge(samples: &[Measurement]) -> SampleAssessment {
        assess_samples(samples, 2, 0, 3, 90, 1)
    }

    #[test]
    fn synthetic_assessment_passes_a_clean_sequence() {
        // Hidden frames stay hidden (0%), reveal frames fully visible.
        // Counts are at frame scale so the screen-occupation minimum (1%
        // of 576x324) is met by the reveal frames.
        let samples = vec![
            synthetic(0, 200_000, 0),
            synthetic(1, 200_000, 0),
            synthetic(2, 200_000, 0),
            synthetic(3, 200_000, 200_000),
            synthetic(4, 200_000, 190_000),
        ];
        let a = judge(&samples);
        assert!(a.passed);
        assert_eq!(a.failed_frames, 0);
        assert_eq!(a.first_failure, None);
        assert_eq!(a.hidden_max_pct, 0.0);
        assert_eq!(a.reveal_min_pct, 95.0);
        assert_eq!(a.reveal_min_pct_frame, 4);
        assert_eq!(a.provenance(), Provenance::Evaluated);
        assert_eq!(samples[3].provenance(), Provenance::Measured);
    }

    #[test]
    fn synthetic_assessment_locates_early_reveal_and_occlusion() {
        let early = judge(&[
            synthetic(0, 200_000, 0),
            synthetic(1, 200_000, 100_000),
            synthetic(3, 200_000, 200_000),
        ]);
        assert!(!early.passed);
        assert_eq!(early.first_failure, Some((1, "early_reveal")));
        assert_eq!(early.hidden_max_pct, 50.0);

        let occluded = judge(&[
            synthetic(0, 200_000, 0),
            synthetic(3, 200_000, 20_000),
            synthetic(4, 200_000, 200_000),
        ]);
        assert!(!occluded.passed);
        assert_eq!(occluded.first_failure, Some((3, "occluded")));
        assert_eq!(occluded.reveal_min_pct, 10.0);
        assert_eq!(occluded.reveal_min_pct_frame, 3);
    }

    #[test]
    fn inferred_margin_never_certifies_a_failing_candidate() {
        // A failing candidate carrying the largest possible inferred
        // margin (and a viable-from alternative) is still not selected:
        // selection filters on the evaluated `passed` first.
        let failing = CandidateObservation {
            end_cm: 500,
            passed: false,
            failed_frames: 3,
            first_failure: Some((72, "occluded")),
            margin_frames: u16::MAX,
            viable_from: Some(80),
        };
        let passing = CandidateObservation {
            end_cm: 550,
            passed: true,
            failed_frames: 0,
            first_failure: None,
            margin_frames: 0,
            viable_from: None,
        };
        let candidates = [failing, passing];
        let chosen = select_candidate(Some(Preference::OneFrameMargin), 500, &candidates)
            .expect("the passing candidate");
        assert_eq!(candidates[chosen].end_cm, 550);
        assert_eq!(
            decide_plan(Some(Preference::OneFrameMargin), 500, &candidates),
            PlanDecision::Proposed { end_cm: 550 }
        );
        // With only the failing candidate (huge inferred margin), no selection.
        assert_eq!(
            select_candidate(Some(Preference::OneFrameMargin), 500, &[failing]),
            None
        );
        assert_eq!(failing.provenance(), Provenance::Evaluated);
    }

    #[test]
    fn provenance_distinguishes_declared_measured_evaluated_inferred() {
        let brief = Brief {
            version: 1,
            shot: "sintetica".into(),
            fps: 24,
            frames: 5,
            camera_end_cm: 200,
            candidate_ends_cm: vec![550],
            keep_hidden_until: 2,
            max_visible_before_pct: 0,
            show_from: 3,
            min_visible_pct: 90,
            min_screen_pct: 1,
            preference: None,
        };
        assert_eq!(brief.provenance(), Provenance::Declared);
        let patch = Patch::SetCameraEnd {
            shot: "sintetica".into(),
            base_revision: "rev".into(),
            end_cm: 550,
        };
        assert_eq!(patch.provenance(), Provenance::Declared);
        assert_ne!(patch.provenance(), Provenance::Approved);

        let mut evaluation = Evaluation {
            end_cm: 200,
            passed: false,
            first_failure: Some((3, "occluded")),
            failed_frames: 1,
            hidden_max_pct: 0.,
            reveal_min_pct: 10.,
            reveal_min_pct_frame: 3,
            reveal_min_screen_pct: 10.,
            reveal_min_screen_pct_frame: 3,
            margin_frames: 0,
            viable_from: Some(4),
            first_failure_occlusion: None,
            occluder: None,
            occluder_px: 0,
            cache: MeasureStats::default(),
            samples: vec![],
        };
        assert_eq!(evaluation.provenance(), Provenance::Evaluated);
        // The viable-from alternative is inference over the evaluation:
        // exposed only as a raw value, with inferred provenance.
        let viable = evaluation.inferred_viable_from().expect("alternative");
        assert_eq!(viable.value(), 4);
        assert_eq!(viable.provenance(), Provenance::Inferred);
        assert_eq!(evaluation.inferred_margin().value(), 0);
        evaluation.margin_frames = 7;
        assert_eq!(
            evaluation.inferred_margin().provenance(),
            Provenance::Inferred
        );
        assert_eq!(Provenance::Approved.name(), "approved");
    }
}
