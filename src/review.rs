//! Decisive-review selection and reversible correction
//! (SAI-153, Orbe v2.1): eight event-derived stills and a
//! camera patch that never replaces the approved take.
//!
//! An author who has seen a compare result (SAI-152) needs
//! evidence, not 84 pictures: which frames explain the shot,
//! and a small reversible change such as shifting the camera
//! while keeping the existing action. [`preview_review`] is
//! the one host operation: it preflights every declared
//! index before drawing anything, resolves each distinct
//! world instant once through one prepared rehearsal,
//! measures the take camera natively over the frames the
//! selection needs ([`measure_group`](crate::modules::transforms::measure_group)
//! at the native 576 x 324 surface, as in compare), derives
//! the decisive events from the clock and the occlusion
//! series ([`select_review_candidates`]), and publishes a
//! bounded, revision-bound summary ([`ReviewReport`]).
//! References travel by default (`bytes_attached` stays 0);
//! an explicit image request may draw and encode stills but
//! still omits every payload, publishing only its digest.
//!
//! Semantics:
//!
//! - Selection is derived, never hard-coded: shot bounds,
//!   occlusion onset and peak, and every declared hold
//!   (pre-hold, start, middle, end) name candidates by the
//!   same rules on any duration and across cuts. On the
//!   original Orbe (doc-006) those rules name exactly
//!   0, 13, 19, 23, 24, 42, 60 and 83. Eight stills are
//!   review evidence only; they never satisfy a
//!   full-interval check (`covers_all_frames` stays false).
//! - The default page holds at most
//!   [`MAX_REVIEW_LIMIT`] events in priority order; events
//!   the limit hides are disclosed in `omitted` with a
//!   bounded `cursor:` continuation. An explicit ordered
//!   frame list is deduplicated, validated before drawing,
//!   and returned exactly as requested.
//! - A [`ReviewSession`] retains resolved worlds and frame
//!   facts keyed by motion and per-shot camera digests, so
//!   counters are honest deltas: changing only the page or
//!   the look reuses worlds and facts (zero new
//!   projections), changing one camera re-measures only
//!   that shot's frames, and changing the action re-resolves
//!   the worlds it depends on. Changing appearance
//!   invalidates only encoded stills.
//! - A [`CameraPatch`] binds a yaw delta to the source
//!   revision, rotates only camera eyes about their
//!   targets, leaves scene, film and subject ids untouched,
//!   and reverses by the negated delta. It persists and
//!   approves nothing: take authority stays with
//!   [`crate::takes`], and compare candidates
//!   (SAI-152) are consumed through
//!   [`crate::compare::document_revision`] and the orrery
//!   plan wire, never re-searched here.
//! - [`ReviewReport::inspect`] and [`review_clock`] are
//!   pure reads: they draw nothing, encode nothing and
//!   mutate nothing, in the report or the session.
use crate::compare::{OrreryPlanWire, document_revision, orrery_plan_from_wire};
use crate::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use crate::modules::transforms::measure_group;
use crate::modules::{Camera, CameraMode, Resolved, ResolvedCamera, draw_with};
use crate::operation::{OperationContext, OperationError, WorkUnits};
use crate::procedural::orrery::OrreryPlan;
use crate::render::Appearance;
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema identifier of a review summary.
pub const REVIEW_SCHEMA: &str = "saiakera.review.v1";
/// Maximum events one default review page returns.
pub const MAX_REVIEW_LIMIT: u32 = 8;
/// Maximum distinct frames one explicit list may name.
pub const MAX_EXPLICIT_FRAMES: usize = 64;
/// Maximum stills one request may ask to encode.
pub const MAX_IMAGES: u32 = 8;
/// Largest absolute camera yaw delta a patch admits.
pub const MAX_PATCH_YAW_DEG: i32 = 360;
/// Still-reference prefix minted for returned stills.
pub const STILL_PREFIX: &str = "sai-review-still/v1";
/// Stable code: the return limit is zero or over policy.
pub const INVALID_LIMIT: &str = "invalid_limit";
/// Stable code: the image request is over policy.
pub const INVALID_IMAGES: &str = "invalid_images";
/// Stable code: the declared look is not a permitted choice.
pub const INVALID_LOOK: &str = "invalid_look";
/// Stable code: an explicit frame is outside the film.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Stable code: the explicit frame list itself is invalid.
pub const INVALID_FRAMES: &str = "invalid_frames";
/// Stable code: the continuation cursor is out of range.
pub const INVALID_CURSOR: &str = "invalid_cursor";
/// Stable code: the request names a moved-on revision.
pub const STALE_REVISION: &str = "stale_revision";
/// Stable code: a patch targets what it may not change.
pub const PATCH_OUT_OF_SCOPE: &str = "patch_out_of_scope";
/// Stable code: a patch yaw lies outside the admitted range.
pub const YAW_OUT_OF_POLICY: &str = "yaw_out_of_policy";
/// Stable code: a still handle from a moved-on revision.
pub const STALE_REVIEW_REFERENCE: &str = "stale_review_reference";
/// Stable code: a still handle this report never minted.
pub const FOREIGN_REVIEW_REFERENCE: &str = "foreign_review_reference";
/// Stable code: an encoded still could not be produced.
pub const ENCODING_FAILED: &str = "encoding_failed";
/// Permitted look words, in declaration order.
pub const LOOK_WORDS: [&str; 2] = ["neutral", "blue-night"];
/// Native surface width of one encoded still.
pub const STILL_WIDTH: usize = 576;
/// Native surface height of one encoded still.
pub const STILL_HEIGHT: usize = 324;

/// Refusal of a review request, with a stable [`Self::code`],
/// the document path it belongs to and the safe next action.
/// Preflight refusals are raised before any sampling,
/// projection or encoding, so they certify nothing and draw
/// nothing.
#[derive(Clone, Debug)]
pub struct ReviewError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
    /// Bounded next step the caller may safely take.
    pub next_action: Option<String>,
}
impl ReviewError {
    fn at(
        code: &'static str,
        message: impl Into<String>,
        path: impl Into<String>,
        next_action: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
            next_action: Some(next_action.into()),
        }
    }
    /// Provenance of a refusal: declared input judged wrong.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}
impl fmt::Display for ReviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for ReviewError {}
impl Serialize for ReviewError {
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
            next_action: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
                next_action: self.next_action.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<OperationError> for ReviewError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: None,
            next_action: None,
        }
    }
}
impl From<crate::modules::SceneError> for ReviewError {
    fn from(error: crate::modules::SceneError) -> Self {
        Self {
            code: match error.code {
                c if c == crate::modules::INVALID_SCENE => "invalid_document",
                c if c == crate::modules::INVALID_ARGUMENT => "invalid_argument",
                other => other,
            },
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}
impl From<crate::compare::CompareError> for ReviewError {
    fn from(error: crate::compare::CompareError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}

/// Measured fact of one montage frame under the take camera:
/// the subject union mask against the resolved world, at
/// full precision. Stored so selection and inspection never
/// need a second measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewFrameFact {
    /// Montage (output) frame index.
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
impl ReviewFrameFact {
    /// Covered fraction of the subject in this frame; `None`
    /// when nothing was measured (a coverage gap, never zero).
    pub fn covered_fraction(&self) -> Option<f64> {
        (self.isolated_px > 0).then(|| f64::from(self.occluded_px) / f64::from(self.isolated_px))
    }
}

/// One shot span on the montage clock with its declared
/// zero-rate holds as montage ranges `[start, end)`. The
/// selector's clock input: derived from the film alone, so
/// a clock-only read needs no sampling at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShotSpan {
    /// Stable shot identifier.
    pub shot: String,
    /// First montage frame of the shot (included).
    pub start: u32,
    /// First montage frame after the shot (excluded).
    pub end: u32,
    /// Declared holds inside the shot, in montage ranges.
    pub holds: Vec<(u32, u32)>,
}

/// Derives the shot spans and hold ranges of one document
/// from its film time mappings. Pure clock algebra: samples
/// and measures nothing.
pub fn shot_spans(document: &Rehearsal) -> Vec<ShotSpan> {
    document
        .film
        .shots
        .iter()
        .map(|shot| {
            let holds = shot.time_mapping().map_or_else(Vec::new, |mapping| {
                mapping
                    .segments
                    .iter()
                    .filter(|segment| segment.rate.parts().0 == 0)
                    .map(|segment| {
                        (
                            shot.start + segment.local_start,
                            shot.start + segment.local_end,
                        )
                    })
                    .collect()
            });
            ShotSpan {
                shot: shot.id.as_str().to_string(),
                start: shot.start,
                end: shot.end,
                holds,
            }
        })
        .collect()
}

/// One event-derived review candidate, in priority order.
/// Carries every identity an image-free event row needs
/// except the evidence reference, which the report mints
/// against its revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewCandidate {
    /// Stable event identifier (`uno:hold-start`).
    pub event_id: String,
    /// Shot the frame belongs to.
    pub shot: String,
    /// Why this frame explains the shot (stable word).
    pub reason: &'static str,
    /// Montage (output) frame.
    pub montage: u32,
    /// Frame inside the shot, on its local clock.
    pub local: u32,
    /// World frame sampled at this output.
    pub world: u32,
    /// Truncation rank: lower survives a small limit first.
    pub priority: u32,
}

fn hold_event_id(shot: &str, kind: &str, index: usize, total: usize) -> String {
    if total > 1 {
        format!("{shot}:{kind}#{index}")
    } else {
        format!("{shot}:{kind}")
    }
}

/// Selects the decisive candidates of a take from its shot
/// spans and its full occlusion series. Pure over the
/// facts: re-selecting with another page costs zero
/// measures. Per shot the rules name the first and last
/// frames, the occlusion onset (first frame with any
/// occluded pixel) and peak (worst covered fraction, first
/// on tie), and for every hold the last frame before it,
/// its first and middle frames and its first resumed
/// frame. A frame named by several rules keeps the
/// highest-priority reason. Priorities, in survival order:
/// shot-start, shot-end, occlusion-onset, occlusion-peak,
/// hold-start, hold-end, pre-hold, hold-mid.
pub fn select_review_candidates(
    spans: &[ShotSpan],
    facts: &[ReviewFrameFact],
) -> Vec<ReviewCandidate> {
    let mut pool: Vec<ReviewCandidate> = Vec::new();
    let push = |shot: &str,
                reason: &'static str,
                priority: u32,
                montage: u32,
                local: u32,
                world: u64,
                event_id: String,
                pool: &mut Vec<ReviewCandidate>| {
        let _ = world;
        pool.push(ReviewCandidate {
            event_id,
            shot: shot.to_string(),
            reason,
            montage,
            local,
            world: facts.get(montage as usize).map_or(0, |fact| fact.world),
            priority,
        });
    };
    for span in spans {
        if span.end <= span.start {
            continue;
        }
        let at = |montage: u32| facts.get(montage as usize);
        push(
            &span.shot,
            "shot-start",
            0,
            span.start,
            0,
            0,
            format!("{}:shot-start", span.shot),
            &mut pool,
        );
        push(
            &span.shot,
            "shot-end",
            1,
            span.end - 1,
            span.end - 1 - span.start,
            0,
            format!("{}:shot-end", span.shot),
            &mut pool,
        );
        let mut onset: Option<u32> = None;
        let mut peak: Option<(u32, f64)> = None;
        for montage in span.start..span.end {
            let Some(fact) = at(montage) else { continue };
            if fact.occluded_px > 0 {
                onset.get_or_insert(montage);
                if let Some(fraction) = fact.covered_fraction()
                    && peak.is_none_or(|(_, best)| fraction > best)
                {
                    peak = Some((montage, fraction));
                }
            }
        }
        if let Some(montage) = onset {
            push(
                &span.shot,
                "occlusion-onset",
                2,
                montage,
                montage - span.start,
                0,
                format!("{}:occlusion-onset", span.shot),
                &mut pool,
            );
        }
        if let Some((montage, _)) = peak {
            push(
                &span.shot,
                "occlusion-peak",
                3,
                montage,
                montage - span.start,
                0,
                format!("{}:occlusion-peak", span.shot),
                &mut pool,
            );
        }
        let total = span.holds.len();
        for (index, &(hold_start, hold_end)) in span.holds.iter().enumerate() {
            if hold_start > span.start {
                let montage = hold_start - 1;
                push(
                    &span.shot,
                    "pre-hold",
                    6,
                    montage,
                    montage - span.start,
                    0,
                    hold_event_id(&span.shot, "pre-hold", index, total),
                    &mut pool,
                );
            }
            push(
                &span.shot,
                "hold-start",
                4,
                hold_start,
                hold_start - span.start,
                0,
                hold_event_id(&span.shot, "hold-start", index, total),
                &mut pool,
            );
            let mid = hold_start + (hold_end - hold_start) / 2;
            push(
                &span.shot,
                "hold-mid",
                7,
                mid,
                mid - span.start,
                0,
                hold_event_id(&span.shot, "hold-mid", index, total),
                &mut pool,
            );
            if hold_end < span.end {
                push(
                    &span.shot,
                    "hold-end",
                    5,
                    hold_end,
                    hold_end - span.start,
                    0,
                    hold_event_id(&span.shot, "hold-end", index, total),
                    &mut pool,
                );
            }
        }
    }
    pool.sort_by(|a, b| {
        (a.priority, a.montage, &a.event_id).cmp(&(b.priority, b.montage, &b.event_id))
    });
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    pool.retain(|candidate| seen.insert(candidate.montage));
    pool
}

/// One selected event, image-free: the stable shot, event,
/// subject, montage range, local frame, world sample,
/// reason and evidence reference of one decisive frame.
/// Page layout and encoding stay outside selection: this
/// row never carries pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectedEvent {
    /// Stable event identifier.
    pub event_id: String,
    /// Shot the frame belongs to.
    pub shot: String,
    /// Measured subject actor.
    pub subject: String,
    /// Montage range `[start, end)` of the shot, in frames.
    pub shot_range: [u32; 2],
    /// Montage (output) frame of the event.
    pub montage: u32,
    /// Frame inside the shot, on its local clock.
    pub local: u32,
    /// World frame sampled at this output.
    pub world: u32,
    /// Why this frame was selected (stable word).
    pub reason: String,
    /// Revision-bound evidence reference.
    pub evidence_ref: String,
    /// Pose digest of the sampled world (camera-independent).
    pub pose_digest: String,
}

/// One returned still reference. The payload never travels
/// in the report: an encoded still publishes only its
/// digest and byte count (`bytes_attached` stays 0).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StillRef {
    /// Revision-bound still handle for `inspect`.
    #[serde(rename = "ref")]
    pub reference: String,
    /// Montage (output) frame.
    pub montage: u32,
    /// Shot the frame belongs to.
    pub shot: String,
    /// Frame inside the shot, on its local clock.
    pub local: u32,
    /// World frame sampled at this output.
    pub world: u32,
    /// Whether an image was drawn and encoded for this still.
    pub encoded: bool,
    /// Blake3 hex of the encoded bytes, when encoded.
    pub payload_digest: Option<String>,
    /// Encoded byte count, when encoded (never attached).
    pub encoded_bytes: usize,
}

/// One candidate the page limit hid, disclosed so the
/// omission is never silent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OmittedEvent {
    /// Stable event identifier of the hidden candidate.
    pub event_id: String,
    /// Montage frame of the hidden candidate.
    pub montage: u32,
    /// Why it was selected (stable word).
    pub reason: String,
}

/// Exact coverage claim of a review: named frames only.
/// Eight stills never satisfy a full-interval check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewCoverage {
    /// Always `review_selection`.
    pub kind: &'static str,
    /// Whether every montage frame was checked (never here).
    pub covers_all_frames: bool,
    /// Whether this report satisfies a full-interval check.
    pub complete_interval_check: bool,
    /// Distinct frames backing this report with facts
    /// (projected this call or retained by the session).
    pub checked_frames: usize,
    /// Total montage frames of the film.
    pub total_frames: u32,
}

/// Honest per-call work accounting. Sampling, projection
/// and encoding are counted apart, and bytes actually
/// attached to the report apart from those encoded: a
/// reference-only preview encodes nothing and attaches
/// nothing, while an explicit image request may encode and
/// still attach nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewCounters {
    /// Scene preparations in this call (0 or 1).
    pub preparations: u64,
    /// Distinct world instants resolved in this call.
    pub worlds_resolved: usize,
    /// Clock rows computed in this call (clock reads only).
    pub clock_rows: usize,
    /// Native projections (view checks) taken in this call.
    pub projections: usize,
    /// Stills drawn and JPEG-encoded in this call.
    pub encodings: usize,
    /// Bytes those encodings produced (not attached).
    pub encoded_bytes: usize,
    /// Bytes of image payload attached to this report.
    pub bytes_attached: usize,
}

/// What this call reused from the session instead of
/// redoing: the invalidation ledger of AC3/AC8.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewReuse {
    /// Worlds came from the retained motion key.
    pub worlds_reused: bool,
    /// At least one frame fact came from the retained set.
    pub facts_reused: bool,
    /// Frame facts measured fresh in this call.
    pub facts_measured: usize,
}

/// Bounded summary of one review preview, bound to the
/// document revision and the measured subject. Carries no
/// image payload and replaces nothing: the approved take
/// is untouched by selection, inspection and patching.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewReport {
    /// Schema identifier ([`REVIEW_SCHEMA`]).
    pub schema: &'static str,
    /// Document revision the evidence binds to.
    pub revision: String,
    /// Measured subject actor.
    pub subject: String,
    /// Exact invocation seed.
    pub seed: u64,
    /// `default_selection` or `explicit_frames`.
    pub mode: &'static str,
    /// Declared look of any encoded stills.
    pub look: String,
    /// Exact coverage claim (never a full-interval pass).
    pub coverage: ReviewCoverage,
    /// Selected events, image-free, in presentation order.
    pub events: Vec<SelectedEvent>,
    /// Only the requested still references.
    pub stills: Vec<StillRef>,
    /// Frame facts of the returned stills, in still order.
    pub frame_facts: Vec<ReviewFrameFact>,
    /// Candidates the limit hid from this page.
    pub omitted: Vec<OmittedEvent>,
    /// Bounded continuation (`cursor:N`) when events remain.
    pub continuation: Option<String>,
    /// Bounded next step when events remain hidden.
    pub next_step: Option<String>,
    /// Per-call work accounting.
    pub counters: ReviewCounters,
    /// Session reuse ledger for this call.
    pub reuse: ReviewReuse,
}
impl ReviewReport {
    /// A report is evaluated evidence over measured views.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Evaluated
    }
    /// Resolves one still handle to its event and retained
    /// fact. Pure: draws nothing, mutates nothing. Stale
    /// handles (same frame, moved-on revision) and foreign
    /// handles are denied distinctly.
    pub fn inspect(&self, reference: &str) -> Result<StillDetail, ReviewError> {
        let Some(rest) = reference.strip_prefix(STILL_PREFIX) else {
            return Err(ReviewError {
                code: FOREIGN_REVIEW_REFERENCE,
                message: format!("still handle `{reference}` was not minted by a review"),
                path: None,
                next_action: Some(
                    "inspect a still reference returned by this review report".to_string(),
                ),
            });
        };
        let Some((montage_text, revision)) =
            rest.strip_prefix(':').and_then(|r| r.rsplit_once(':'))
        else {
            return Err(ReviewError {
                code: FOREIGN_REVIEW_REFERENCE,
                message: format!("still handle `{reference}` is malformed"),
                path: None,
                next_action: Some(
                    "inspect a still reference returned by this review report".to_string(),
                ),
            });
        };
        if revision != self.revision {
            return Err(ReviewError::at(
                STALE_REVIEW_REFERENCE,
                format!(
                    "still handle for montage {montage_text} binds revision {revision}, not {}",
                    self.revision
                ),
                "ref",
                "re-run the preview against the current revision and inspect its still references",
            ));
        }
        let montage: u32 = montage_text.parse().map_err(|_| ReviewError {
            code: FOREIGN_REVIEW_REFERENCE,
            message: format!("still handle `{reference}` is malformed"),
            path: None,
            next_action: Some(
                "inspect a still reference returned by this review report".to_string(),
            ),
        })?;
        let Some(still) = self.stills.iter().find(|s| s.montage == montage) else {
            return Err(ReviewError {
                code: FOREIGN_REVIEW_REFERENCE,
                message: format!(
                    "still handle names montage {montage}, which this report did not return"
                ),
                path: None,
                next_action: Some(
                    "inspect a still reference returned by this review report".to_string(),
                ),
            });
        };
        let fact = self
            .frame_facts
            .iter()
            .find(|f| f.montage == montage)
            .copied()
            .ok_or_else(|| ReviewError {
                code: FOREIGN_REVIEW_REFERENCE,
                message: format!("montage {montage} has no retained fact in this report"),
                path: None,
                next_action: Some(
                    "inspect a still reference returned by this review report".to_string(),
                ),
            })?;
        Ok(StillDetail {
            still: still.clone(),
            event: self.events.iter().find(|e| e.montage == montage).cloned(),
            fact,
        })
    }
}

/// Resolved still detail: the reference, its image-free
/// event (when the still came from a selection) and its
/// retained frame fact.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StillDetail {
    /// The still reference that was inspected.
    pub still: StillRef,
    /// Its selected event, when it has one.
    pub event: Option<SelectedEvent>,
    /// Retained measured fact of the frame.
    pub fact: ReviewFrameFact,
}

/// Mints the still handle of one montage frame under a revision.
pub fn still_handle(montage: u32, revision: &str) -> String {
    format!("{STILL_PREFIX}:{montage}:{revision}")
}

/// Mints the evidence reference of one event under a revision.
pub fn evidence_handle(event_id: &str, revision: &str) -> String {
    format!("sai-review-evidence/v1:{event_id}:{revision}")
}

/// One review preview request: the document once, the
/// measured subject, the exact seed, an optional explicit
/// ordered frame list, and the return and image policy.
#[derive(Clone, Debug)]
pub struct ReviewRequest {
    /// Editable rehearsal document to review.
    pub document: Rehearsal,
    /// Semantic actor measured as the subject (`sol`).
    pub subject: String,
    /// Exact invocation seed the document was expanded with.
    pub seed: u64,
    /// Explicit ordered montage frames; `None` selects the
    /// decisive events by the published rules.
    pub frames: Option<Vec<u32>>,
    /// Maximum events one default page returns, `1..=8`.
    pub limit: u32,
    /// Stills to draw and encode, `0..=8`. Payloads are
    /// never attached either way.
    pub images: u32,
    /// Declared look word (`neutral` or `blue-night`).
    pub look: String,
    /// Continuation offset into the priority-ordered
    /// candidates (default selection only).
    pub cursor: Option<u32>,
    /// Revision the caller expects; a mismatch refuses
    /// before any work with [`STALE_REVISION`].
    pub expected_revision: Option<String>,
}
impl ReviewRequest {
    /// Declared input, judged before evaluation.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}

fn digest_parts(domain: &str, parts: &[&[u8]]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain.as_bytes());
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().to_hex().to_string()
}

fn json_bytes<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

/// Motion identity of one document: scene plus film
/// serialized. Camera-only edits keep it; any action edit
/// rotates it, which is what invalidates retained worlds.
pub fn motion_digest(document: &Rehearsal) -> String {
    digest_parts(
        "saiakera:review-motion:v1",
        &[&json_bytes(&document.scene), &json_bytes(&document.film)],
    )
}

/// Camera identity of one shot camera, declaration included.
pub fn shot_camera_digest(shot_camera: &crate::modules::rehearsal::ShotCamera) -> String {
    digest_parts(
        "saiakera:review-camera:v1",
        &[shot_camera.id.as_bytes(), &json_bytes(shot_camera)],
    )
}

#[derive(Clone, Debug)]
struct MontageBase {
    span_index: usize,
    local: u32,
    world: u32,
    eye: Vec3,
    target: Vec3,
    fov_deg: f32,
    pose_digest: String,
    instant: f32,
}

#[derive(Clone, Debug)]
struct WorldSet {
    spans: Vec<ShotSpan>,
    worlds: BTreeMap<u32, Vec<Resolved>>,
    bases: Vec<MontageBase>,
}

#[derive(Clone, Debug)]
struct CachedFact {
    fact: ReviewFrameFact,
    camera_digest: String,
}

/// Cumulative session accounting, for callers that must
/// prove a refusal drew nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewTotals {
    /// Scene preparations across the session.
    pub preparations: u64,
    /// Distinct world instants resolved across the session.
    pub worlds_resolved: usize,
    /// Native projections across the session.
    pub projections: usize,
    /// Stills encoded across the session.
    pub encodings: usize,
}

/// Retained review state across previews (one authoring
/// session): resolved worlds keyed by motion digest and
/// frame facts keyed by motion, subject and per-shot camera
/// digest. Retention is what makes the invalidation
/// counters honest: a hit truly skips the work, a rotated
/// digest truly redoes only what depended on it.
#[derive(Clone, Debug, Default)]
pub struct ReviewSession {
    worlds: BTreeMap<String, WorldSet>,
    facts: BTreeMap<String, BTreeMap<u32, CachedFact>>,
    totals: ReviewTotals,
    // SAI-177: encoded still bytes retained by (montage, payload
    // digest) so a storyboard page can be composed from already
    // drawn stills without re-rasterizing. Reports never carry
    // payloads; the bytes stay inside the session.
    payloads: BTreeMap<(u32, String), Vec<u8>>,
}
impl ReviewSession {
    /// A fresh, empty session.
    pub fn new() -> Self {
        Self::default()
    }
    /// Cumulative work this session has actually done.
    pub fn totals(&self) -> ReviewTotals {
        self.totals
    }
    /// Bytes of an encoded still this session drew, by montage
    /// frame and the payload digest its report published.
    /// `None` when this session never encoded that still (or
    /// encoded different bytes under a moved-on revision).
    pub fn encoded_payload(&self, montage: u32, payload_digest: &str) -> Option<&[u8]> {
        self.payloads
            .get(&(montage, payload_digest.to_string()))
            .map(Vec::as_slice)
    }
}

fn fixed_camera(base: &MontageBase) -> Result<ResolvedCamera, ReviewError> {
    let camera = Camera {
        eye: base.eye.to_array(),
        eye_end: None,
        target: base.target.to_array(),
        target_actor: None,
        fov_deg: base.fov_deg,
        up: None,
        mode: CameraMode::Fixed,
    };
    ResolvedCamera::new(&camera).map_err(ReviewError::from)
}

fn look_appearance(look: &str, seed: u64, instant: f32) -> Appearance {
    match look {
        "blue-night" => Appearance::night(seed, instant, 0.0),
        _ => Appearance::no_effects(),
    }
}

fn encode_still_jpeg(rgb: &[u8]) -> Result<Vec<u8>, ReviewError> {
    let expected = STILL_WIDTH * STILL_HEIGHT * 3;
    if rgb.len() != expected {
        return Err(ReviewError::at(
            ENCODING_FAILED,
            format!(
                "drawn still carries {} pixel bytes, not the native {expected}",
                rgb.len()
            ),
            "images",
            "report the surface mismatch; no still was encoded",
        ));
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 88)
        .encode(
            rgb,
            u16::try_from(STILL_WIDTH).unwrap_or(u16::MAX),
            u16::try_from(STILL_HEIGHT).unwrap_or(u16::MAX),
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|error| {
            ReviewError::at(
                ENCODING_FAILED,
                format!("still encoding failed: {error}"),
                "images",
                "retry the preview; no payload was attached",
            )
        })?;
    Ok(out)
}

struct Preflight {
    revision: String,
    total_frames: u32,
    explicit: Option<Vec<u32>>,
    spans: Vec<ShotSpan>,
    camera_digests: BTreeMap<String, String>,
}

/// Judges every declared field before any sampling,
/// projection or encoding exists. Invalid explicit indices
/// are refused here, by raw position, with the admitted
/// range and the safe next action.
fn preflight(request: &ReviewRequest) -> Result<Preflight, ReviewError> {
    request.document.validate().map_err(ReviewError::from)?;
    let revision = document_revision(&request.document, &request.subject, request.seed);
    if let Some(expected) = &request.expected_revision
        && expected != &revision
    {
        return Err(ReviewError::at(
            STALE_REVISION,
            format!("the request binds revision {expected}, but the document is at {revision}"),
            "expected_revision",
            "re-run the preview against the current revision; retained evidence binds to it",
        ));
    }
    if request.limit == 0 || request.limit > MAX_REVIEW_LIMIT {
        return Err(ReviewError::at(
            INVALID_LIMIT,
            format!(
                "limit {} is outside the admitted 1..={MAX_REVIEW_LIMIT} policy",
                request.limit
            ),
            "limit",
            format!("name a limit in 1..={MAX_REVIEW_LIMIT} or omit it for the default page"),
        ));
    }
    if request.images > MAX_IMAGES {
        return Err(ReviewError::at(
            INVALID_IMAGES,
            format!(
                "images {} exceeds the admitted 0..={MAX_IMAGES} policy",
                request.images
            ),
            "images",
            format!("encode at most {MAX_IMAGES} stills, or 0 for references only"),
        ));
    }
    if !LOOK_WORDS.contains(&request.look.as_str()) {
        return Err(ReviewError::at(
            INVALID_LOOK,
            format!(
                "unknown look `{}`; permitted choices: {}",
                request.look,
                LOOK_WORDS.join(", ")
            ),
            "look",
            format!("declare look as one of: {}", LOOK_WORDS.join(", ")),
        ));
    }
    if request.frames.is_some() && request.cursor.is_some() {
        return Err(ReviewError::at(
            INVALID_CURSOR,
            "a cursor paginates the default selection only; an explicit frame list is returned whole",
            "cursor",
            "omit the cursor, or omit frames to page the default selection",
        ));
    }
    let total_frames = request.document.film.frames();
    let explicit = request.frames.as_ref().map(|frames| -> Result<Vec<u32>, ReviewError> {
        if frames.is_empty() {
            return Err(ReviewError::at(
                INVALID_FRAMES,
                "an explicit frame list names no frames",
                "frames",
                "name at least one montage frame, or omit frames for the default selection",
            ));
        }
        for (index, frame) in frames.iter().enumerate() {
            if *frame >= total_frames {
                return Err(ReviewError::at(
                    FRAME_OUT_OF_RANGE,
                    format!(
                        "frame {frame} is outside the admitted montage range 0..{total_frames}"
                    ),
                    format!("frames[{index}]"),
                    format!(
                        "request frames in 0..{total_frames}, or omit frames for the default selection"
                    ),
                ));
            }
        }
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut distinct: Vec<u32> = Vec::new();
        for frame in frames {
            if seen.insert(*frame) {
                distinct.push(*frame);
            }
        }
        if distinct.len() > MAX_EXPLICIT_FRAMES {
            return Err(ReviewError::at(
                INVALID_FRAMES,
                format!(
                    "the explicit list names {} distinct frames over the policy cap of {MAX_EXPLICIT_FRAMES}",
                    distinct.len()
                ),
                "frames",
                format!("name at most {MAX_EXPLICIT_FRAMES} distinct frames per preview"),
            ));
        }
        Ok(distinct)
    });
    let camera_digests = request
        .document
        .cameras
        .iter()
        .map(|shot_camera| (shot_camera.id.clone(), shot_camera_digest(shot_camera)))
        .collect();
    Ok(Preflight {
        revision,
        total_frames,
        explicit: explicit.transpose()?,
        spans: shot_spans(&request.document),
        camera_digests,
    })
}

fn span_index_of(spans: &[ShotSpan], montage: u32) -> Option<usize> {
    spans
        .iter()
        .position(|span| montage >= span.start && montage < span.end)
}

impl ReviewSession {
    /// Runs one review preview over retained session state.
    /// Preflight refusals happen before any work; the report
    /// counters are this call's honest deltas.
    pub fn preview(
        &mut self,
        request: &ReviewRequest,
        ctx: &OperationContext,
    ) -> Result<ReviewReport, ReviewError> {
        let pre = preflight(request)?;
        let motion_key = motion_digest(&request.document);
        let fact_key = digest_parts(
            "saiakera:review-facts:v1",
            &[motion_key.as_bytes(), request.subject.as_bytes()],
        );
        let needed: Vec<u32> = match &pre.explicit {
            Some(frames) => frames.clone(),
            None => (0..pre.total_frames).collect(),
        };
        let mut missing: Vec<u32> = Vec::new();
        let mut reused_any = false;
        {
            let cached = self.facts.get(&fact_key);
            for &montage in &needed {
                let want = span_index_of(&pre.spans, montage)
                    .and_then(|index| pre.spans.get(index))
                    .and_then(|span| pre.camera_digests.get(&span.shot))
                    .map(String::as_str)
                    .unwrap_or("");
                match cached.and_then(|entries| entries.get(&montage)) {
                    Some(entry) if entry.camera_digest == want => reused_any = true,
                    _ => missing.push(montage),
                }
            }
        }
        let worlds_hit = self.worlds.contains_key(&motion_key);
        ctx.charge_work(WorkUnits {
            calls: 1,
            samples: missing.len() as u64
                + if worlds_hit {
                    0
                } else {
                    u64::from(pre.total_frames)
                },
            ..WorkUnits::default()
        })?;

        let mut preparations: u64 = 0;
        let mut worlds_resolved: usize = 0;
        if !worlds_hit {
            let sampler = PreparedRehearsal::new(&request.document);
            let mut worlds: BTreeMap<u32, Vec<Resolved>> = BTreeMap::new();
            let mut bases: Vec<MontageBase> = Vec::with_capacity(pre.total_frames as usize);
            for montage in 0..pre.total_frames {
                ctx.check()?;
                let sample = sampler.sample(montage).map_err(ReviewError::from)?;
                let span_index = span_index_of(&pre.spans, montage).ok_or_else(|| {
                    ReviewError::at(
                        "invalid_document",
                        format!("montage frame {montage} belongs to no shot"),
                        "pelicula.shots",
                        "declare shots tiling the montage clock",
                    )
                })?;
                worlds
                    .entry(sample.world_frame)
                    .or_insert_with(|| sample.resolved.clone());
                bases.push(MontageBase {
                    span_index,
                    local: sample.local_frame,
                    world: sample.world_frame,
                    eye: sample.camera.eye,
                    target: sample.camera.target,
                    fov_deg: sample.camera.fov_deg,
                    pose_digest: sample.pose_digest,
                    instant: sample.appearance_instant,
                });
            }
            preparations = sampler.preparation_count();
            worlds_resolved = worlds.len();
            self.totals.preparations += preparations;
            self.totals.worlds_resolved += worlds_resolved;
            self.worlds.insert(
                motion_key.clone(),
                WorldSet {
                    spans: pre.spans.clone(),
                    worlds,
                    bases,
                },
            );
        }

        let subject_group = vec![request.subject.clone()];
        let mut measured: usize = 0;
        for &montage in &missing {
            ctx.check()?;
            let (fact, digest) = {
                let set = &self.worlds[&motion_key];
                let base = &set.bases[montage as usize];
                let camera = fixed_camera(base)?;
                let got = measure_group(&set.worlds[&base.world], &camera, &subject_group);
                let shot = &set.spans[base.span_index].shot;
                let digest = pre.camera_digests.get(shot).cloned().unwrap_or_default();
                (
                    ReviewFrameFact {
                        montage,
                        world: base.world,
                        isolated_px: got.isolated_px,
                        visible_px: got.visible_px,
                        occluded_px: got.occluded_px,
                        clipped: got.clipped,
                    },
                    digest,
                )
            };
            self.facts.entry(fact_key.clone()).or_default().insert(
                montage,
                CachedFact {
                    fact,
                    camera_digest: digest,
                },
            );
            measured += 1;
        }
        self.totals.projections += measured;

        let facts_by_montage: BTreeMap<u32, ReviewFrameFact> = self
            .facts
            .get(&fact_key)
            .map(|entries| {
                entries
                    .iter()
                    .map(|(montage, entry)| (*montage, entry.fact))
                    .collect()
            })
            .unwrap_or_default();
        let set = &self.worlds[&motion_key];
        let event_for = |event_id: String,
                         shot: &str,
                         montage: u32,
                         local: u32,
                         world: u32,
                         reason: &str|
         -> SelectedEvent {
            let span = &set.spans[span_index_of(&set.spans, montage).unwrap_or(0)];
            SelectedEvent {
                event_id: event_id.clone(),
                shot: shot.to_string(),
                subject: request.subject.clone(),
                shot_range: [span.start, span.end],
                montage,
                local,
                world,
                reason: reason.to_string(),
                evidence_ref: evidence_handle(&event_id, &pre.revision),
                pose_digest: set.bases[montage as usize].pose_digest.clone(),
            }
        };

        let (mode, events, omitted, continuation, next_step) = match &pre.explicit {
            Some(frames) => {
                let events: Vec<SelectedEvent> = frames
                    .iter()
                    .map(|&montage| {
                        let base = &set.bases[montage as usize];
                        let shot = set.spans[base.span_index].shot.clone();
                        event_for(
                            format!("explicit:{montage}"),
                            &shot,
                            montage,
                            base.local,
                            base.world,
                            "explicit",
                        )
                    })
                    .collect();
                ("explicit_frames", events, Vec::new(), None, None)
            }
            None => {
                let full: Vec<ReviewFrameFact> = (0..pre.total_frames)
                    .map(|montage| facts_by_montage[&montage])
                    .collect();
                let candidates = select_review_candidates(&set.spans, &full);
                let cursor = request.cursor.unwrap_or(0) as usize;
                if cursor > candidates.len() {
                    return Err(ReviewError::at(
                        INVALID_CURSOR,
                        format!(
                            "cursor {cursor} is beyond the {} selected events",
                            candidates.len()
                        ),
                        "cursor",
                        format!("continue with a cursor in 0..={}", candidates.len()),
                    ));
                }
                let page_end = (cursor + request.limit as usize).min(candidates.len());
                let mut events: Vec<SelectedEvent> = candidates[cursor..page_end]
                    .iter()
                    .map(|candidate| {
                        event_for(
                            candidate.event_id.clone(),
                            &candidate.shot,
                            candidate.montage,
                            candidate.local,
                            candidate.world,
                            candidate.reason,
                        )
                    })
                    .collect();
                events.sort_by_key(|event| event.montage);
                let omitted: Vec<OmittedEvent> = candidates[page_end..]
                    .iter()
                    .map(|candidate| OmittedEvent {
                        event_id: candidate.event_id.clone(),
                        montage: candidate.montage,
                        reason: candidate.reason.to_string(),
                    })
                    .collect();
                let (continuation, next_step) = if omitted.is_empty() {
                    (None, None)
                } else {
                    (
                        Some(format!("cursor:{page_end}")),
                        Some(format!(
                            "preview again with cursor:{page_end} for the remaining {} event(s)",
                            omitted.len()
                        )),
                    )
                };
                (
                    "default_selection",
                    events,
                    omitted,
                    continuation,
                    next_step,
                )
            }
        };

        let mut stills: Vec<StillRef> = events
            .iter()
            .map(|event| StillRef {
                reference: still_handle(event.montage, &pre.revision),
                montage: event.montage,
                shot: event.shot.clone(),
                local: event.local,
                world: event.world,
                encoded: false,
                payload_digest: None,
                encoded_bytes: 0,
            })
            .collect();
        let frame_facts: Vec<ReviewFrameFact> = stills
            .iter()
            .map(|still| facts_by_montage[&still.montage])
            .collect();

        let mut encodings: usize = 0;
        let mut encoded_bytes: usize = 0;
        let encode_count = (request.images as usize).min(stills.len());
        for still in stills.iter_mut().take(encode_count) {
            let base = &set.bases[still.montage as usize];
            let camera = fixed_camera(base)?;
            let appearance = look_appearance(&request.look, request.seed, base.instant);
            let (rgb, _, _) = draw_with(
                &set.worlds[&base.world],
                &camera,
                &request.document.scene.road,
                &request.subject,
                &appearance,
                false,
            );
            let jpeg = encode_still_jpeg(&rgb)?;
            let digest = blake3::hash(&jpeg).to_hex().to_string();
            self.payloads
                .insert((still.montage, digest.clone()), jpeg.clone());
            still.encoded = true;
            still.payload_digest = Some(digest);
            still.encoded_bytes = jpeg.len();
            encodings += 1;
            encoded_bytes += jpeg.len();
        }
        self.totals.encodings += encodings;

        Ok(ReviewReport {
            schema: REVIEW_SCHEMA,
            revision: pre.revision,
            subject: request.subject.clone(),
            seed: request.seed,
            mode,
            look: request.look.clone(),
            coverage: ReviewCoverage {
                kind: "review_selection",
                covers_all_frames: false,
                complete_interval_check: false,
                checked_frames: needed.len(),
                total_frames: pre.total_frames,
            },
            events,
            stills,
            frame_facts,
            omitted,
            continuation,
            next_step,
            counters: ReviewCounters {
                preparations,
                worlds_resolved,
                clock_rows: 0,
                projections: measured,
                encodings,
                encoded_bytes,
                bytes_attached: 0,
            },
            reuse: ReviewReuse {
                worlds_reused: worlds_hit,
                facts_reused: reused_any,
                facts_measured: measured,
            },
        })
    }
}

/// Stateless preview over a fresh session (one call, no
/// retention): the SDK and CLI transport shape.
pub fn preview_review(
    request: &ReviewRequest,
    ctx: &OperationContext,
) -> Result<ReviewReport, ReviewError> {
    ReviewSession::new().preview(request, ctx)
}

impl OrreryPlan {
    /// Review facade over the installed plan (SAI-153):
    /// consumes the expanded document, subject and seed the
    /// plan already carries, like `find_best_takes`.
    pub fn review_preview(&self, frames: Option<Vec<u32>>) -> Result<ReviewReport, ReviewError> {
        let request = ReviewRequest {
            document: self.document.clone(),
            subject: self.subject.clone(),
            seed: self.seed,
            frames,
            limit: MAX_REVIEW_LIMIT,
            images: 0,
            look: "neutral".to_string(),
            cursor: None,
            expected_revision: None,
        };
        preview_review(&request, &OperationContext::unlimited())
    }
}

/// One montage row of a clock-only read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockRow {
    /// Shot the frame belongs to.
    pub shot: String,
    /// Montage (output) frame.
    pub montage: u32,
    /// Frame inside the shot, on its local clock.
    pub local: u32,
    /// World frame sampled at this output.
    pub world: u32,
}

/// One declared pause intersecting the read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockPause {
    /// Shot the pause belongs to.
    pub shot: String,
    /// First montage frame of the pause (included).
    pub start: u32,
    /// First montage frame after the pause (excluded).
    pub end: u32,
    /// The single world frame read throughout the pause.
    pub world: u32,
}

/// Result of a clock-only read: the whole montage clock
/// with its pauses, drawing and measuring nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockReport {
    /// Document revision the rows bind to.
    pub revision: String,
    /// Measured subject actor (revision scope).
    pub subject: String,
    /// Formal montage/local/world rows, in montage order.
    pub rows: Vec<ClockRow>,
    /// Declared zero-rate pauses.
    pub pauses: Vec<ClockPause>,
    /// Always zero projections, encodings and attachments.
    pub counters: ReviewCounters,
}

/// Reads the whole montage clock (shot, local and world
/// per frame, plus declared pauses) from the film mapping
/// alone. Draws nothing: preparations, worlds resolved and
/// projections all stay 0, only `clock_rows` counts.
pub fn review_clock(
    document: &Rehearsal,
    subject: &str,
    seed: u64,
) -> Result<ClockReport, ReviewError> {
    document.validate().map_err(ReviewError::from)?;
    let revision = document_revision(document, subject, seed);
    let spans = shot_spans(document);
    let mut rows: Vec<ClockRow> = Vec::new();
    let mut pauses: Vec<ClockPause> = Vec::new();
    for (span_index, span) in spans.iter().enumerate() {
        let shot = &document.film.shots[span_index];
        for montage in span.start..span.end {
            let local = montage - span.start;
            let world = shot
                .world_of_local(crate::film::LocalFrame(local))
                .map(|frame| frame.get())
                .ok_or_else(|| {
                    ReviewError::at(
                        "invalid_clock",
                        format!("montage frame {montage} resolves to no world frame"),
                        "pelicula.shots",
                        "declare a time mapping tiling every local frame",
                    )
                })?;
            rows.push(ClockRow {
                shot: span.shot.clone(),
                montage,
                local,
                world,
            });
        }
        for &(start, end) in &span.holds {
            let world = shot
                .world_of_local(crate::film::LocalFrame(start - span.start))
                .map(|frame| frame.get())
                .ok_or_else(|| {
                    ReviewError::at(
                        "invalid_clock",
                        format!("pause at montage {start} resolves to no world frame"),
                        "pelicula.shots",
                        "declare a time mapping tiling every local frame",
                    )
                })?;
            pauses.push(ClockPause {
                shot: span.shot.clone(),
                start,
                end,
                world,
            });
        }
    }
    let clock_rows = rows.len();
    Ok(ClockReport {
        revision,
        subject: subject.to_string(),
        rows,
        pauses,
        counters: ReviewCounters {
            preparations: 0,
            worlds_resolved: 0,
            clock_rows,
            projections: 0,
            encodings: 0,
            encoded_bytes: 0,
            bytes_attached: 0,
        },
    })
}

/// One reversible camera correction: a yaw delta bound to
/// the revision it was made against, optionally scoped to
/// one shot camera. Applying it changes no scene, no film
/// and no subject identity; reversing it restores the
/// original eyes. It persists and approves nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPatch {
    /// Revision of the document this patch binds to.
    pub base_revision: String,
    /// Shot camera to move, or `None` for every camera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<String>,
    /// Yaw delta in degrees, `-360..=360`.
    pub yaw_deg: i32,
}

fn rotate_eye(eye: [f32; 3], target: [f32; 3], yaw_deg: i32) -> [f32; 3] {
    let radians = f64::from(yaw_deg).to_radians();
    let (sin, cos) = (radians.sin() as f32, radians.cos() as f32);
    let eye = Vec3::from_array(eye);
    let target = Vec3::from_array(target);
    let rel = eye - target;
    (target + Vec3::new(rel.x * cos + rel.z * sin, rel.y, -rel.x * sin + rel.z * cos)).to_array()
}

/// Applies one camera patch to a clone of the document.
/// Stale revisions and out-of-scope targets refuse before
/// anything is rotated; the input document never changes.
pub fn apply_camera_patch(
    document: &Rehearsal,
    patch: &CameraPatch,
    subject: &str,
    seed: u64,
) -> Result<Rehearsal, ReviewError> {
    if !(-MAX_PATCH_YAW_DEG..=MAX_PATCH_YAW_DEG).contains(&patch.yaw_deg) {
        return Err(ReviewError::at(
            YAW_OUT_OF_POLICY,
            format!(
                "yaw {} leaves the admitted -{MAX_PATCH_YAW_DEG}..={MAX_PATCH_YAW_DEG} policy",
                patch.yaw_deg
            ),
            "patch.yaw_deg",
            format!("name a yaw in -{MAX_PATCH_YAW_DEG}..={MAX_PATCH_YAW_DEG}"),
        ));
    }
    let revision = document_revision(document, subject, seed);
    if patch.base_revision != revision {
        return Err(ReviewError::at(
            STALE_REVISION,
            format!(
                "the patch binds revision {}, but the document is at {revision}",
                patch.base_revision
            ),
            "patch.base_revision",
            "rebase the patch onto the current revision before applying it",
        ));
    }
    if let Some(shot) = &patch.shot
        && !document.cameras.iter().any(|camera| &camera.id == shot)
    {
        let permitted: Vec<&str> = document
            .cameras
            .iter()
            .map(|camera| camera.id.as_str())
            .collect();
        return Err(ReviewError::at(
            PATCH_OUT_OF_SCOPE,
            format!(
                "no shot camera `{shot}` exists; permitted choices: {}",
                permitted.join(", ")
            ),
            "patch.shot",
            format!(
                "name one of: {}, or omit shot to patch every camera",
                permitted.join(", ")
            ),
        ));
    }
    let mut patched = document.clone();
    for shot_camera in &mut patched.cameras {
        if let Some(shot) = &patch.shot
            && &shot_camera.id != shot
        {
            continue;
        }
        shot_camera.camera.eye = rotate_eye(
            shot_camera.camera.eye,
            shot_camera.camera.target,
            patch.yaw_deg,
        );
        if let Some(eye_end) = shot_camera.camera.eye_end {
            shot_camera.camera.eye_end = Some(rotate_eye(
                eye_end,
                shot_camera.camera.target,
                patch.yaw_deg,
            ));
        }
        if let Some(path) = &mut shot_camera.path {
            for key in &mut path.keys {
                key.eye = rotate_eye(key.eye, key.target, patch.yaw_deg);
            }
        }
    }
    Ok(patched)
}

/// Mints the reversal of one patch against the patched
/// document's revision: the negated delta, same scope.
pub fn reverse_camera_patch(patch: &CameraPatch, patched_revision: &str) -> CameraPatch {
    CameraPatch {
        base_revision: patched_revision.to_string(),
        shot: patch.shot.clone(),
        yaw_deg: -patch.yaw_deg,
    }
}

/// One `review` wire request: either an editable rehearsal
/// document or an installed orrery plan wire, plus the
/// declared frames, return policy and look. Unknown fields
/// refuse at deserialization, naming the field. Read from
/// stdin (`review -`) or a request file by the CLI.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewWireRequest {
    /// Editable rehearsal document to review, when named.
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
    /// Explicit ordered montage frames, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<Vec<u32>>,
    /// Maximum events one default page returns (default 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Stills to encode (default 0, references only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<u32>,
    /// Declared look word (default `neutral`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    /// Continuation offset for the default selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    /// Revision the caller expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
}
impl ReviewWireRequest {
    /// Resolves the wire request into the one native request.
    /// The orrery plan expands through compare's wire
    /// reader (SAI-152); no second expansion exists here.
    pub fn into_request(self) -> Result<ReviewRequest, ReviewError> {
        let (document, subject, seed) = match (self.document, self.orrery_plan) {
            (Some(document), None) => {
                let subject = self.subject.ok_or_else(|| {
                    ReviewError::at(
                        "invalid_plan_wire",
                        "a document review names its measured subject",
                        "subject",
                        "declare subject and seed alongside the document",
                    )
                })?;
                let seed = self.seed.ok_or_else(|| {
                    ReviewError::at(
                        "invalid_plan_wire",
                        "a document review names its exact seed",
                        "seed",
                        "declare subject and seed alongside the document",
                    )
                })?;
                (document, subject, seed)
            }
            (None, Some(wire)) => {
                let plan = orrery_plan_from_wire(&wire)?;
                (plan.document, plan.subject, plan.seed)
            }
            (Some(_), Some(_)) => {
                return Err(ReviewError::at(
                    "invalid_plan_wire",
                    "name either document or orrery_plan, not both",
                    "orrery_plan",
                    "send one source per review request",
                ));
            }
            (None, None) => {
                return Err(ReviewError::at(
                    "invalid_plan_wire",
                    "a review request names no source",
                    "document",
                    "send a document or an orrery_plan wire",
                ));
            }
        };
        Ok(ReviewRequest {
            document,
            subject,
            seed,
            frames: self.frames,
            limit: self.limit.unwrap_or(MAX_REVIEW_LIMIT),
            images: self.images.unwrap_or(0),
            look: self.look.unwrap_or_else(|| "neutral".to_string()),
            cursor: self.cursor,
            expected_revision: self.expected_revision,
        })
    }
}
