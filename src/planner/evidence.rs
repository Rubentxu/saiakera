//! Shot subjects and evidence semantics (SAI-077).
//!
//! Three layers stay separate so later diagnostics (SAI-079,
//! SAI-092) and camera search (SAI-080) can consume one stable
//! contract:
//!
//! - Declared: [`SubjectDeclaration`] says which actors a shot's
//!   subject groups over (SAI-070 actor identity) and which
//!   [`ConstraintKind`]s apply to the group. Declaring never
//!   proves a render (the SAI-062 declared-vs-verified line).
//! - Measured: [`SubjectObservation`] is the per-frame union
//!   measure of one group (see
//!   [`crate::modules::transforms::measure_group`]): visibility,
//!   screen occupancy inputs, clipping and the occluder
//!   breakdown. An observation judges nothing.
//! - Evaluated: [`assess_shot_evidence`] applies applicability
//!   (declared for the subject *and* inside the constraint's
//!   window) and aggregates [`Verdict`]s honestly: `Fail`
//!   dominates, then `Unknown` (a declared, in-window frame
//!   without an observation), then `Pass`; cells that do not
//!   apply are `Inapplicable`, are reported, and never count as
//!   pass. A shot whose subjects all come out `Inapplicable`
//!   is itself `Inapplicable`, not certified.
//!
//! Cost is bounded by construction: one observation per
//! (frame, subject) is taken once and every constraint cell
//! judges that same observation — geometry is never
//! re-measured per constraint, and callers may reuse cached
//! observations (SAI-048/measure-cache keys) across judgments.
//! Reports are deterministic: subjects are sorted by id, cells
//! follow [`ConstraintKind::ALL`] order, frames are judged in
//! ruling-clock order and occluder breakdowns arrive sorted.
use super::Provenance;
use crate::scene::{H, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Budget of subjects declared for one shot.
pub const MAX_SUBJECTS_PER_SHOT: usize = 16;
/// Budget of actors in one subject group.
pub const MAX_ACTORS_PER_GROUP: usize = 32;
/// A subject identifier is empty, over-long or off-alphabet.
pub const INVALID_SUBJECT_ID: &str = "invalid_subject_id";
/// An actor identifier inside a group is off-alphabet.
pub const INVALID_ACTOR_ID: &str = "invalid_actor_id";
/// A subject group declares no actor.
pub const EMPTY_SUBJECT_GROUP: &str = "empty_subject_group";
/// Two declarations share a subject identifier.
pub const DUPLICATE_SUBJECT_ID: &str = "duplicate_subject_id";
/// An actor appears twice inside one group.
pub const DUPLICATE_ACTOR_IN_GROUP: &str = "duplicate_actor_in_group";
/// A constraint kind appears twice in one declaration.
pub const DUPLICATE_CONSTRAINT: &str = "duplicate_constraint";
/// More than [`MAX_SUBJECTS_PER_SHOT`] subjects are declared.
pub const TOO_MANY_SUBJECTS: &str = "too_many_subjects";
/// More than [`MAX_ACTORS_PER_GROUP`] actors share a group.
pub const TOO_MANY_ACTORS: &str = "too_many_actors";
/// A declared actor does not exist in the known actor set.
pub const UNKNOWN_SUBJECT_ACTOR: &str = "unknown_subject_actor";

/// A constraint cell applied: declared for the subject and the
/// frame falls inside the constraint's window.
pub const APPLICABLE: &str = "declared_and_in_window";
/// A constraint cell did not apply: the subject never declared it.
pub const NOT_DECLARED_FOR_SUBJECT: &str = "not_declared_for_subject";
/// A constraint cell did not apply: no judged frame fell inside
/// the constraint's window on the ruling clock.
pub const OUTSIDE_WINDOW: &str = "outside_window";
/// An applicable cell could not be judged: the frame carried no
/// observation for the declared subject.
pub const MISSING_OBSERVATION: &str = "missing_observation";
/// Observation counts that cannot describe one frame: visible
/// pixels exceed the isolated union, occluder shares exceed
/// `isolated_px - visible_px`, an occluder covers zero pixels,
/// or a zero projection claims to be clipped. Such counts are
/// rejected or qualified as a failure with this reason, never
/// clamped into a pass (SAI-129).
pub const IMPOSSIBLE_OBSERVATION_COUNTS: &str = "impossible_observation_counts";
/// One frame carries two observations for the same subject, so
/// which measure would judge the frame is ambiguous (SAI-129).
pub const DUPLICATE_OBSERVATION: &str = "duplicate_observation";
/// An observation names a subject that no declaration for the
/// shot requested (SAI-129).
pub const UNKNOWN_OBSERVATION_SUBJECT: &str = "unknown_observation_subject";

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// One direction constraint a subject can be judged against.
/// The four kinds partition every reason the legacy leaf rule
/// (`failure_at`) can report: `early_reveal` judges
/// [`ConstraintKind::HiddenVisibility`], `occluded` judges
/// [`ConstraintKind::RevealVisibility`], `too_small` judges
/// [`ConstraintKind::RevealScreen`], and `clipped` /
/// `out_of_view` judge [`ConstraintKind::Framing`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintKind {
    /// Visibility ceiling inside the hidden window.
    HiddenVisibility,
    /// Visibility floor inside the reveal window.
    RevealVisibility,
    /// Screen-occupancy floor inside the reveal window.
    RevealScreen,
    /// Framing in every window: projected and unclipped.
    Framing,
}
impl ConstraintKind {
    /// Every constraint kind, in report order.
    pub const ALL: [ConstraintKind; 4] = [
        ConstraintKind::HiddenVisibility,
        ConstraintKind::RevealVisibility,
        ConstraintKind::RevealScreen,
        ConstraintKind::Framing,
    ];
    /// Stable lowercase name of the constraint kind.
    pub fn name(self) -> &'static str {
        match self {
            ConstraintKind::HiddenVisibility => "hidden_visibility",
            ConstraintKind::RevealVisibility => "reveal_visibility",
            ConstraintKind::RevealScreen => "reveal_screen",
            ConstraintKind::Framing => "framing",
        }
    }
    /// Whether a frame position falls inside this constraint's
    /// window: hidden kinds judge `[0, keep_hidden_until)`,
    /// reveal kinds judge `[show_from, ...)`, framing judges
    /// every position (including the gap between windows).
    pub fn in_window(self, at: u32, windows: &EvidenceWindows) -> bool {
        match self {
            ConstraintKind::HiddenVisibility => at < windows.keep_hidden_until,
            ConstraintKind::RevealVisibility | ConstraintKind::RevealScreen => {
                at >= windows.show_from
            }
            ConstraintKind::Framing => true,
        }
    }
}

/// Declared subjects of one shot (SAI-077): a named group of
/// SAI-070 actor identities measured as one union mask, plus
/// the constraints that apply to the group. An empty
/// `constraints` list declares every kind (the legacy full
/// rule set); a non-empty list is exhaustive — undeclared
/// kinds are `Inapplicable` for this subject, never implicit
/// passes. The same actor may appear in several groups
/// (overlapping casts are explicit); no pixel is double
/// counted *within* a group because measurement unions over
/// parts (see `measure_group`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubjectDeclaration {
    /// Unique subject identifier inside the shot.
    pub id: String,
    /// Actor identities (SAI-070) whose parts union into the
    /// subject measure.
    pub actors: Vec<String>,
    /// Constraint kinds applying to this subject; empty means
    /// every kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<ConstraintKind>,
}
impl SubjectDeclaration {
    /// Declared evidence: a declaration proves nothing yet.
    pub fn provenance(&self) -> Provenance {
        Provenance::Declared
    }
    /// Whether `kind` was declared for this subject.
    pub fn applies(&self, kind: ConstraintKind) -> bool {
        self.constraints.is_empty() || self.constraints.contains(&kind)
    }
}

/// Rejection of a subject declaration set, with a stable
/// [`code`] (one of the module constants) so reports and
/// validators downstream match on the code, not prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubjectDeclarationError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Subject the rejection belongs to, when known.
    pub subject: Option<String>,
}
impl std::fmt::Display for SubjectDeclarationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for SubjectDeclarationError {}

fn declaration_error(
    code: &'static str,
    message: impl Into<String>,
    subject: Option<String>,
) -> SubjectDeclarationError {
    SubjectDeclarationError {
        code,
        message: message.into(),
        subject,
    }
}

/// Validates one shot's subject declarations against the
/// budgets and identifier rules: unique subject ids, non-empty
/// groups with valid, non-duplicated actor identities, and no
/// duplicated constraint kinds. Whether the actors *exist* is
/// a separate check ([`validate_subject_actors`]) because the
/// document layer does not always know the assembly cast.
pub fn validate_subjects(
    declarations: &[SubjectDeclaration],
) -> Result<(), SubjectDeclarationError> {
    if declarations.len() > MAX_SUBJECTS_PER_SHOT {
        return Err(declaration_error(
            TOO_MANY_SUBJECTS,
            format!(
                "{} subjects exceed the budget of {MAX_SUBJECTS_PER_SHOT} per shot",
                declarations.len()
            ),
            None,
        ));
    }
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for declaration in declarations {
        let subject = Some(declaration.id.clone());
        if !valid_id(&declaration.id) {
            return Err(declaration_error(
                INVALID_SUBJECT_ID,
                format!("incorrect subject identifier: {:?}", declaration.id),
                subject,
            ));
        }
        if !ids.insert(declaration.id.as_str()) {
            return Err(declaration_error(
                DUPLICATE_SUBJECT_ID,
                format!("subject {} is declared twice", declaration.id),
                subject,
            ));
        }
        if declaration.actors.is_empty() {
            return Err(declaration_error(
                EMPTY_SUBJECT_GROUP,
                format!("subject {} declares no actor", declaration.id),
                subject.clone(),
            ));
        }
        if declaration.actors.len() > MAX_ACTORS_PER_GROUP {
            return Err(declaration_error(
                TOO_MANY_ACTORS,
                format!(
                    "subject {} groups {} actors over the budget of {MAX_ACTORS_PER_GROUP}",
                    declaration.id,
                    declaration.actors.len()
                ),
                subject.clone(),
            ));
        }
        let mut actors: BTreeSet<&str> = BTreeSet::new();
        for actor in &declaration.actors {
            if !valid_id(actor) {
                return Err(declaration_error(
                    INVALID_ACTOR_ID,
                    format!(
                        "subject {} declares incorrect actor identifier: {actor:?}",
                        declaration.id
                    ),
                    subject.clone(),
                ));
            }
            if !actors.insert(actor.as_str()) {
                return Err(declaration_error(
                    DUPLICATE_ACTOR_IN_GROUP,
                    format!("subject {} declares actor {actor} twice", declaration.id),
                    subject.clone(),
                ));
            }
        }
        let mut kinds: BTreeSet<ConstraintKind> = BTreeSet::new();
        for kind in &declaration.constraints {
            if !kinds.insert(*kind) {
                return Err(declaration_error(
                    DUPLICATE_CONSTRAINT,
                    format!(
                        "subject {} declares constraint {} twice",
                        declaration.id,
                        kind.name()
                    ),
                    subject.clone(),
                ));
            }
        }
    }
    Ok(())
}

/// Validates declared actors against a known cast (for
/// example the actor identities a resolved assembly carries):
/// every declared actor must exist, otherwise the subject
/// could never be observed and must be rejected
/// ([`UNKNOWN_SUBJECT_ACTOR`]) instead of silently judging
/// `Unknown` forever.
pub fn validate_subject_actors(
    declarations: &[SubjectDeclaration],
    known_actors: &BTreeSet<String>,
) -> Result<(), SubjectDeclarationError> {
    for declaration in declarations {
        for actor in &declaration.actors {
            if !known_actors.contains(actor) {
                return Err(declaration_error(
                    UNKNOWN_SUBJECT_ACTOR,
                    format!(
                        "subject {} declares actor {actor}, which is not in the known cast",
                        declaration.id
                    ),
                    Some(declaration.id.clone()),
                ));
            }
        }
    }
    Ok(())
}

/// Evaluated outcome of one constraint cell, one subject or
/// one shot. The four levels are reporting-distinct and never
/// coerced: `Inapplicable` (the constraint does not apply
/// here) and `Unknown` (it applies but no observation judged
/// it) are not passes, and aggregation keeps them visible.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Every applicable frame judged pass.
    Pass,
    /// At least one applicable frame breached the constraint.
    Fail,
    /// Applicable, but at least one in-window frame carried no
    /// observation for the subject.
    Unknown,
    /// The constraint does not apply to this subject/frame set.
    Inapplicable,
}
impl Verdict {
    /// Stable lowercase name of the verdict level.
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Unknown => "unknown",
            Verdict::Inapplicable => "inapplicable",
        }
    }
    /// Only an evaluated `Pass` certifies; every other level
    /// is reported as itself.
    pub fn passed(self) -> bool {
        self == Verdict::Pass
    }
}

/// Honest aggregation lattice: `Fail` dominates, then
/// `Unknown`, then `Pass`; `Inapplicable` cells are ignored
/// unless nothing else is present, in which case the whole is
/// `Inapplicable` — an empty or fully inapplicable set never
/// collapses to `Pass`.
pub fn aggregate_verdicts(verdicts: impl IntoIterator<Item = Verdict>) -> Verdict {
    let mut best = Verdict::Inapplicable;
    for verdict in verdicts {
        let rank = |v: Verdict| match v {
            Verdict::Inapplicable => 0,
            Verdict::Pass => 1,
            Verdict::Unknown => 2,
            Verdict::Fail => 3,
        };
        if rank(verdict) > rank(best) {
            best = verdict;
        }
    }
    best
}

/// Declared windows and percentages one assessment judges
/// against, on the ruling clock. Mirrors the leaf-rule
/// parameters of `failure_at` / `FilmRules` so the legacy and
/// evidence judgments read the same declared numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvidenceWindows {
    /// Exclusive end of the hidden window, on the ruling clock.
    pub keep_hidden_until: u32,
    /// Maximum tolerated visibility in the hidden window, %.
    pub max_visible_before_pct: u8,
    /// First frame of the reveal window, on the ruling clock.
    pub show_from: u32,
    /// Minimum required visibility in the reveal, %.
    pub min_visible_pct: u8,
    /// Minimum screen occupation in the reveal, %.
    pub min_screen_pct: u8,
}

/// One covering instance sharing a measured frame: subject
/// pixels it covers and the closest covered depth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OccluderShare {
    /// Identifier of the covering instance/primitive.
    pub by: String,
    /// Subject pixels covered by it.
    pub px: u32,
    /// Depth of the closest covered point, in centimeters.
    pub depth_cm: u32,
}

/// Measured evidence for one subject group in one frame: the
/// union mask counts, edge contact and the occluder breakdown
/// (sorted by occluder identifier). No rule has judged these
/// numbers yet; the same observation feeds every constraint
/// cell of the subject.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubjectObservation {
    /// Declared subject this observation measures.
    pub subject: String,
    /// Union pixels hit by any part of the group.
    pub isolated_px: u32,
    /// Union pixels whose nearest hit belongs to the group.
    pub visible_px: u32,
    /// Whether any group pixel touches the frame edge.
    pub clipped: bool,
    /// Covering instances, sorted by identifier.
    pub occluders: Vec<OccluderShare>,
}
impl SubjectObservation {
    /// An observation is measured evidence: no verdict yet.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
    /// Visible share of the union mask; `None` when the group
    /// projects no pixel (a fact the Framing cell judges as
    /// `out_of_view`, matching the legacy leaf rule).
    pub fn pct(&self) -> Option<f64> {
        (self.isolated_px > 0).then(|| 100.0 * self.visible_px as f64 / self.isolated_px as f64)
    }
    /// Screen occupancy share of the visible union pixels.
    pub fn screen_pct(&self) -> f64 {
        100.0 * self.visible_px as f64 / (W * H) as f64
    }
}

/// Rejection of physically impossible observation counts,
/// with the stable [`IMPOSSIBLE_OBSERVATION_COUNTS`] code so
/// callers at a public boundary can keep the source subject
/// and the reason instead of clamping counts into a pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservationCountsError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation with the offending counts.
    pub message: String,
    /// Subject the observation claims to measure, when known.
    pub subject: Option<String>,
}
impl std::fmt::Display for ObservationCountsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ObservationCountsError {}

fn counts_error(message: impl Into<String>, subject: &str) -> ObservationCountsError {
    ObservationCountsError {
        code: IMPOSSIBLE_OBSERVATION_COUNTS,
        message: message.into(),
        subject: Some(subject.to_string()),
    }
}

/// Validates that one observation's counts can describe a
/// single frame (SAI-129): visible pixels are a subset of the
/// isolated union (`visible_px <= isolated_px`, so the occluded
/// remainder `isolated_px - visible_px` is never negative),
/// occluder shares do not exceed that remainder (a full
/// breakdown sums to it; a dominant-only share may sum to
/// less, and no breakdown may sum to more), every listed
/// occluder covers at least one pixel, and a zero projection
/// cannot claim to touch the frame edge. Origin and clock
/// checks do not establish this consistency, so public
/// frontiers run this validation before any evaluation.
pub fn validate_observation_counts(
    observation: &SubjectObservation,
) -> Result<(), ObservationCountsError> {
    let subject = observation.subject.as_str();
    if observation.visible_px > observation.isolated_px {
        return Err(counts_error(
            format!(
                "subject {subject} visible_px {} exceeds isolated_px {}",
                observation.visible_px, observation.isolated_px
            ),
            subject,
        ));
    }
    if observation.isolated_px == 0 && observation.clipped {
        return Err(counts_error(
            format!("subject {subject} projects no pixel but claims clipped"),
            subject,
        ));
    }
    for share in &observation.occluders {
        if share.px == 0 {
            return Err(counts_error(
                format!("subject {subject} occluder {} covers zero pixels", share.by),
                subject,
            ));
        }
    }
    let occluded = u64::from(observation.isolated_px - observation.visible_px);
    let shares: u64 = observation
        .occluders
        .iter()
        .map(|share| u64::from(share.px))
        .sum();
    if shares > occluded {
        return Err(counts_error(
            format!(
                "subject {subject} occluder shares sum to {shares} pixels, \
                 exceeding occluded isolated_px - visible_px = {occluded} \
                 (isolated_px {}, visible_px {})",
                observation.isolated_px, observation.visible_px
            ),
            subject,
        ));
    }
    Ok(())
}

/// Converts a SAI-070 group measure
/// ([`crate::modules::transforms::measure_group`]) into the
/// observation this layer judges, preserving the sorted
/// occluder breakdown.
pub fn observation_from_group(
    subject: &str,
    measure: &crate::modules::transforms::GroupMeasurement,
) -> SubjectObservation {
    SubjectObservation {
        subject: subject.to_string(),
        isolated_px: measure.isolated_px,
        visible_px: measure.visible_px,
        clipped: measure.clipped,
        occluders: measure
            .occluders
            .iter()
            .map(|o| OccluderShare {
                by: o.by.clone(),
                px: o.px,
                depth_cm: o.depth_cm,
            })
            .collect(),
    }
}

/// One frame's subject observations, located on the ruling
/// clock by the caller (`at`): the shot the frame belongs to,
/// its position on the clock the declared windows are
/// expressed in, and what was measured per declared subject.
/// Frames may arrive in any order; assessment judges them in
/// `at` order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubjectFrameObservation {
    /// Shot the frame belongs to.
    pub shot: String,
    /// Frame position on the ruling clock.
    pub at: u32,
    /// Observations taken in this frame, one per measured
    /// subject; a declared subject without an entry is
    /// `Unknown` where its constraint applies.
    pub observations: Vec<SubjectObservation>,
}

/// Clock an [`EvidenceKey`] names. Mirrors the film layer's
/// two clocks without this module depending on it: the caller
/// resolves frame positions through the declared clock before
/// assessment and records here which clock they belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceClock {
    /// Time of the action in the world.
    World,
    /// Frame of the output assembly.
    Montage,
}
impl EvidenceClock {
    /// Stable lowercase name.
    pub fn name(self) -> &'static str {
        match self {
            EvidenceClock::World => "world",
            EvidenceClock::Montage => "montage",
        }
    }
}

/// Who produced the observations behind an evidence
/// (SAI-121): provenance of the *measures*, distinct from
/// the epistemic [`Provenance`] of judging them. The label
/// is assigned where the observations enter (the measuring
/// backend internally, the caller at the supplied boundary)
/// and is never rewritten downstream: supplied observations
/// cannot become internally generated evidence, and the
/// built-in Puerto renderer name (`cpu-puerto`) is reserved
/// for observations this crate measured itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceOrigin {
    /// Measured by this crate's built-in renderer.
    InternalGenerated,
    /// Supplied by the caller (external measurement over a
    /// resolved assembly); its backend, camera and revision
    /// are the caller's and are not claimed here.
    SuppliedExternal,
    /// Both internally generated and supplied observations
    /// contributed to the same evidence.
    Mixed,
    /// No observation from any origin judged this evidence:
    /// the missing evidence is recorded as itself instead of
    /// borrowing an origin.
    Missing,
    /// Legacy keys deserialized without an origin field:
    /// the origin is unknown and must not be guessed.
    #[default]
    Unspecified,
}
impl EvidenceOrigin {
    /// Stable lowercase name of the origin.
    pub fn name(self) -> &'static str {
        match self {
            EvidenceOrigin::InternalGenerated => "internal_generated",
            EvidenceOrigin::SuppliedExternal => "supplied_external",
            EvidenceOrigin::Mixed => "mixed",
            EvidenceOrigin::Missing => "missing",
            EvidenceOrigin::Unspecified => "unspecified",
        }
    }
    /// Whether the origin was explicitly recorded.
    pub fn is_specified(self) -> bool {
        self != EvidenceOrigin::Unspecified
    }
}

/// Identity of the evidence a verdict was produced from
/// (SAI-077 AC3): every [`ShotEvidence`] is keyed by the
/// backend that measured it, the asset digest it measured
/// (representation content, e.g. a subject-measure
/// fingerprint or resource hash; empty only for purely
/// procedural geometry), the camera identity (fingerprint or
/// declared camera, never a bare position that could alias
/// two cameras), the clock its frame positions belong to
/// and who produced the measures ([`EvidenceOrigin`],
/// SAI-121). Two evidences with different keys never
/// inherit each other's verdicts — see
/// [`compare_representations`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceKey {
    /// Measuring backend/representation, e.g. `cpu-puerto`
    /// (only for [`EvidenceOrigin::InternalGenerated`]),
    /// `proxy-simplified` or `detailed`.
    pub backend: String,
    /// Digest of the measured asset/representation content.
    /// Empty when no digest is claimed: purely procedural
    /// internal geometry, or supplied evidence whose
    /// revision/digest the caller did not record here.
    pub asset_digest: String,
    /// Camera identity the measures were taken from. Empty
    /// when no camera is claimed (supplied or missing
    /// evidence): an unknown camera is recorded as missing,
    /// never replaced by the film's declared camera.
    pub camera: String,
    /// Clock the frame positions belong to.
    pub clock: EvidenceClock,
    /// Who produced the observations behind this key.
    #[serde(default)]
    pub origin: EvidenceOrigin,
}
impl EvidenceKey {
    /// A key is usable evidence identity when backend and
    /// camera are named, the origin is specified and the
    /// backend does not claim the built-in renderer for
    /// evidence it did not generate; the ruling clock is
    /// typed, and the asset digest may legitimately be
    /// empty for procedural geometry with no external
    /// asset.
    pub fn is_complete(&self) -> bool {
        self.origin.is_specified()
            && !self.backend.is_empty()
            && !self.camera.is_empty()
            && (self.backend != "cpu-puerto" || self.origin == EvidenceOrigin::InternalGenerated)
    }
}

/// Evaluated verdict of one (subject, constraint) cell over a
/// shot's frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConstraintVerdict {
    /// Constraint judged.
    pub constraint: ConstraintKind,
    /// Whether the constraint applied to this subject over
    /// the judged frames at all.
    pub applicable: bool,
    /// Why: [`APPLICABLE`], [`NOT_DECLARED_FOR_SUBJECT`] or
    /// [`OUTSIDE_WINDOW`].
    pub applicability_reason: &'static str,
    /// Aggregated verdict of the cell.
    pub verdict: Verdict,
    /// First failing frame position on the ruling clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure_frame: Option<u32>,
    /// Failure reason (`early_reveal`, `occluded`,
    /// `too_small`, `clipped`, `out_of_view`,
    /// [`IMPOSSIBLE_OBSERVATION_COUNTS`] or
    /// [`DUPLICATE_OBSERVATION`]) or
    /// [`MISSING_OBSERVATION`] for `Unknown`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}
impl ConstraintVerdict {
    /// A constraint verdict is evaluated evidence.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}

/// Evaluated verdict of one declared subject: one cell per
/// constraint kind, in [`ConstraintKind::ALL`] order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubjectVerdict {
    /// Declared subject judged.
    pub subject: String,
    /// Aggregated subject verdict (see module lattice).
    pub verdict: Verdict,
    /// Per-constraint cells.
    pub cells: Vec<ConstraintVerdict>,
}

/// Evaluated evidence of one shot: per-subject verdicts and
/// the shot aggregate, keyed by the [`EvidenceKey`] of the
/// measures they were judged from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ShotEvidence {
    /// Shot judged.
    pub shot: String,
    /// Aggregated shot verdict over subjects, strongest
    /// first: `Fail`, then `Unknown`, then `Pass`, then
    /// `Inapplicable`; a shot with no declared
    /// subjects is `Inapplicable` under this layer (the legacy
    /// single-subject verdicts keep their own reports).
    pub verdict: Verdict,
    /// Per-subject verdicts, sorted by subject identifier.
    pub subjects: Vec<SubjectVerdict>,
    /// Evidence identity of the underlying measures.
    pub key: EvidenceKey,
}
impl ShotEvidence {
    /// Shot evidence is evaluated over measured observations.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
    /// Only a `Pass` verdict certifies the shot's subjects;
    /// `Fail`, `Unknown` and `Inapplicable` never do.
    pub fn passed(&self) -> bool {
        self.verdict.passed()
    }
    /// Verdict of one declared subject, if it was judged.
    pub fn subject_verdict(&self, subject: &str) -> Option<Verdict> {
        self.subjects
            .iter()
            .find(|s| s.subject == subject)
            .map(|s| s.verdict)
    }
}

/// Judges one observation against one constraint at one ruling
/// position: `Some(reason)` is a breach, using the same reason
/// vocabulary and percentage arithmetic as the legacy leaf
/// rule. A zero projection breaches RevealVisibility with
/// `out_of_view` (nothing can show the required share) and
/// RevealScreen with `too_small`; the Framing cell carries
/// the same fact as `out_of_view` in every window.
fn judge_frame(
    kind: ConstraintKind,
    observation: &SubjectObservation,
    windows: &EvidenceWindows,
) -> Option<&'static str> {
    let visible = u64::from(observation.visible_px) * 100;
    let isolated = u64::from(observation.isolated_px);
    match kind {
        ConstraintKind::HiddenVisibility => (visible
            > u64::from(windows.max_visible_before_pct) * isolated)
            .then_some("early_reveal"),
        ConstraintKind::RevealVisibility => {
            if isolated == 0 {
                Some("out_of_view")
            } else {
                (visible < u64::from(windows.min_visible_pct) * isolated).then_some("occluded")
            }
        }
        ConstraintKind::RevealScreen => {
            (visible < u64::from(windows.min_screen_pct) * (W * H) as u64).then_some("too_small")
        }
        ConstraintKind::Framing => {
            if isolated == 0 {
                Some("out_of_view")
            } else if observation.clipped {
                Some("clipped")
            } else {
                None
            }
        }
    }
}

/// The declaration a legacy single-subject document
/// implicitly makes: one subject over its stable actor with
/// every constraint applying. Documents without subject
/// declarations keep judging through the legacy paths
/// (`Brief::evaluate`, `assess_assembly`); this helper exists
/// so the evidence layer can state the same judgment in its
/// own vocabulary for comparison and migration, with actor
/// identity supplied by the caller (the Puerto measurer's
/// stable subject, e.g. `probe`).
pub fn legacy_declaration(subject: &str) -> SubjectDeclaration {
    SubjectDeclaration {
        id: subject.to_string(),
        actors: vec![subject.to_string()],
        constraints: Vec::new(),
    }
}

/// Assesses one shot's declared subjects over the observations
/// already taken for it: pure over its inputs, measuring
/// nothing. `frames` may carry other shots (filtered by
/// `shot`) and may arrive in any order. Each (subject,
/// constraint) cell aggregates only its applicable frames
/// (declared for the subject and inside the constraint's
/// window): first breach wins `Fail`, a missing observation
/// in any applicable frame yields `Unknown`, an applicable
/// set without breaches or gaps yields `Pass`, and a cell
/// with no applicable frame is `Inapplicable` with its reason
/// recorded. Subject and shot verdicts follow
/// [`aggregate_verdicts`]. An applicable observation whose
/// counts cannot describe one frame (see
/// [`validate_observation_counts`]) fails its cell with
/// [`IMPOSSIBLE_OBSERVATION_COUNTS`] at that frame instead of
/// being clamped into a pass, and two observations for one
/// subject in one frame fail it with [`DUPLICATE_OBSERVATION`];
/// the evidence key (source) is preserved either way.
pub fn assess_shot_evidence(
    shot: &str,
    declarations: &[SubjectDeclaration],
    frames: &[SubjectFrameObservation],
    windows: &EvidenceWindows,
    key: &EvidenceKey,
) -> ShotEvidence {
    let mut own: Vec<&SubjectFrameObservation> =
        frames.iter().filter(|frame| frame.shot == shot).collect();
    own.sort_by_key(|frame| frame.at);
    let mut subjects: Vec<SubjectVerdict> = Vec::with_capacity(declarations.len());
    let mut ordered: Vec<&SubjectDeclaration> = declarations.iter().collect();
    ordered.sort_by(|a, b| a.id.cmp(&b.id));
    for declaration in ordered {
        let mut cells: Vec<ConstraintVerdict> = Vec::with_capacity(ConstraintKind::ALL.len());
        for kind in ConstraintKind::ALL {
            cells.push(assess_cell(declaration, kind, &own, windows));
        }
        let verdict = aggregate_verdicts(cells.iter().map(|cell| cell.verdict));
        subjects.push(SubjectVerdict {
            subject: declaration.id.clone(),
            verdict,
            cells,
        });
    }
    let verdict = aggregate_verdicts(subjects.iter().map(|s| s.verdict));
    ShotEvidence {
        shot: shot.to_string(),
        verdict,
        subjects,
        key: key.clone(),
    }
}

fn assess_cell(
    declaration: &SubjectDeclaration,
    kind: ConstraintKind,
    frames: &[&SubjectFrameObservation],
    windows: &EvidenceWindows,
) -> ConstraintVerdict {
    let base = |applicable: bool, reason: &'static str, verdict: Verdict| ConstraintVerdict {
        constraint: kind,
        applicable,
        applicability_reason: reason,
        verdict,
        first_failure_frame: None,
        reason: None,
    };
    if !declaration.applies(kind) {
        return base(false, NOT_DECLARED_FOR_SUBJECT, Verdict::Inapplicable);
    }
    let mut applicable_frames = 0usize;
    let mut missing = false;
    let mut first_failure: Option<(u32, &'static str)> = None;
    for frame in frames {
        if !kind.in_window(frame.at, windows) {
            continue;
        }
        applicable_frames += 1;
        let mut matches = frame
            .observations
            .iter()
            .filter(|o| o.subject == declaration.id);
        let Some(observation) = matches.next() else {
            missing = true;
            continue;
        };
        if matches.next().is_some() {
            if first_failure.is_none() {
                first_failure = Some((frame.at, DUPLICATE_OBSERVATION));
            }
            continue;
        }
        if validate_observation_counts(observation).is_err() {
            if first_failure.is_none() {
                first_failure = Some((frame.at, IMPOSSIBLE_OBSERVATION_COUNTS));
            }
            continue;
        }
        if first_failure.is_none()
            && let Some(reason) = judge_frame(kind, observation, windows)
        {
            first_failure = Some((frame.at, reason));
        }
    }
    if applicable_frames == 0 {
        return base(false, OUTSIDE_WINDOW, Verdict::Inapplicable);
    }
    let mut cell = base(true, APPLICABLE, Verdict::Pass);
    if let Some((at, reason)) = first_failure {
        cell.verdict = Verdict::Fail;
        cell.first_failure_frame = Some(at);
        cell.reason = Some(reason);
    } else if missing {
        cell.verdict = Verdict::Unknown;
        cell.reason = Some(MISSING_OBSERVATION);
    }
    cell
}

/// Per-subject outcome when a proxy (simplified/other
/// backend) evidence is compared with the detailed one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubjectRepresentationComparison {
    /// Subject compared.
    pub subject: String,
    /// Verdict the proxy representation produced.
    pub proxy: Verdict,
    /// Verdict the detailed representation produced.
    pub detailed: Verdict,
    /// Whether the two levels differ (including a subject
    /// judged on only one side).
    pub divergent: bool,
}

/// Proxy-vs-detailed comparison (SAI-077 AC3): the two
/// evidences were judged separately from their own measures
/// under their own keys; the comparison's verdict is always
/// the *detailed* one — a `Pass` never inherits a proxy
/// `Pass`, and a detailed `Unknown` or `Fail` stands even
/// when the proxy passed. Subjects present on only one side
/// read `Inapplicable` on the other and diverge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepresentationComparison {
    /// Shot both evidences belong to.
    pub shot: String,
    /// Detailed verdict: the comparison verdict.
    pub verdict: Verdict,
    /// Whether any subject (or the shot aggregate) diverges.
    pub divergent: bool,
    /// Per-subject outcomes, sorted by subject identifier.
    pub subjects: Vec<SubjectRepresentationComparison>,
    /// Evidence key of the proxy side.
    pub proxy_key: EvidenceKey,
    /// Evidence key of the detailed side.
    pub detailed_key: EvidenceKey,
}
impl RepresentationComparison {
    /// A comparison is evaluated evidence over two evidences.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}

/// Compares a proxy representation's evidence with the
/// detailed representation's evidence for the same shot.
/// See [`RepresentationComparison`] for the no-inherited-pass
/// rule.
pub fn compare_representations(
    proxy: &ShotEvidence,
    detailed: &ShotEvidence,
) -> RepresentationComparison {
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for subject in proxy.subjects.iter().chain(detailed.subjects.iter()) {
        ids.insert(subject.subject.as_str());
    }
    let mut subjects: Vec<SubjectRepresentationComparison> = Vec::with_capacity(ids.len());
    let mut divergent = proxy.verdict != detailed.verdict;
    for id in ids {
        let proxy_verdict = proxy.subject_verdict(id).unwrap_or(Verdict::Inapplicable);
        let detailed_verdict = detailed
            .subject_verdict(id)
            .unwrap_or(Verdict::Inapplicable);
        let diverges = proxy_verdict != detailed_verdict;
        divergent |= diverges;
        subjects.push(SubjectRepresentationComparison {
            subject: id.to_string(),
            proxy: proxy_verdict,
            detailed: detailed_verdict,
            divergent: diverges,
        });
    }
    RepresentationComparison {
        shot: detailed.shot.clone(),
        verdict: detailed.verdict,
        divergent,
        subjects,
        proxy_key: proxy.key.clone(),
        detailed_key: detailed.key.clone(),
    }
}
