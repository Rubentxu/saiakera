//! Play and retime a storyboard as an animatic without
//! re-rendering the shot (SAI-182): a temporal assembly from
//! the stills SAI-177 already materialized, through the
//! current external encoder and the SAI-159 job controls.
//!
//! The contract, stated once:
//!
//! - [`AnimaticTimeline::build`] publishes a range manifest
//!   *before* anything is encoded. The ranges cover the
//!   source montage `[0, total)` exactly once (first check on
//!   the Orbe board: `[0,13) [13,19) [19,23) [23,24)
//!   [24,42) [42,60) [60,83) [83,84)`), and the manifest
//!   refuses a missing first frame, a gap, an overlap, a
//!   zero-length hold or an invalid source panel with a
//!   located error — unless the caller explicitly names a
//!   [`GapPolicy`] fill, which is then disclosed per range.
//! - Encoding reuses the board's materialized JPEG stills
//!   (decoded once per distinct payload, cached by digest)
//!   and draws no scene again: a warm complete board costs
//!   at most eight source stills and zero new scene renders.
//!   Each panel still is held for its whole range, one-frame
//!   holds included; no action between stills is invented.
//! - The output clock is exact rational arithmetic
//!   ([`crate::film::FrameRate`]). When the output rate
//!   differs from the source rate, each output frame reads
//!   the source frame covering its instant, so every panel
//!   boundary lands within one output tick of its exact
//!   rational position. A world hold (a zero-rate segment)
//!   never stops montage time: ranges always advance on the
//!   montage clock while `world` repeats.
//! - Cancellation publishes nothing and preserves the last
//!   complete version: the direct entry point keeps its
//!   last completed movie in the session, and the job
//!   backend ([`AnimaticBackend`]) leaves any earlier
//!   complete job artifact untouched. The artifact is
//!   labelled `animatic` in its report, its encoder
//!   metadata and its backend name; retained frames are
//!   disclosed (`distinct_source_stills`, `held_frames`)
//!   and `certifies_continuous_action` stays false — repeated
//!   held images are never continuous-action evidence.
//!
//! Scope exclusions: no audio mixing, no event selection
//! (the board's panels are the input, taken as arranged),
//! and no interpolation of unobserved action between
//! stills. The additive seam into [`crate::storyboard`] is
//! two read-only accessors (encoded still bytes and total
//! frame count); this module never draws, measures or
//! approves a take.
use crate::budget::Amount;
use crate::film::FrameRate;
use crate::headless_encode::{ColorRange, PixelFormat, discover_encoder};
use crate::jobs::{CinematicInput, JobInput, JobIntention, job_input_digest};
use crate::operation::OperationContext;
use crate::storyboard::{BoardPanel, StoryboardSession};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Schema identifier of an animatic range manifest.
pub const ANIMATIC_SCHEMA: &str = "saiakera.animatic.v1";
/// Schema identifier of one animatic encode report.
pub const ANIMATIC_REPORT_SCHEMA: &str = "saiakera.animatic-report.v1";
/// Artifact kind every animatic report and backend carries.
pub const ARTIFACT_KIND: &str = "animatic";
/// Prefix of the job backend name an animatic profile binds.
pub const ANIMATIC_BACKEND_PREFIX: &str = "animatic-v1-";
/// Maximum output frames one bounded encode admits (mirrors
/// the headless encode profile bound).
pub const MAX_OUTPUT_FRAMES: u32 = 3600;
/// Maximum source frames one modelled timeline admits.
pub const MAX_SOURCE_FRAMES: u32 = 360_000;
/// Maximum retime edges one plan may name.
pub const MAX_EDGE_EDITS: usize = 64;

/// The animatic request is not usable.
pub const INVALID_ANIMATIC: &str = "invalid_animatic";
/// No range starts at montage frame 0 and no fill covers it.
pub const MISSING_FIRST_FRAME: &str = "missing_first_frame";
/// A montage interval is covered by no range (or trails off).
pub const RANGE_GAP: &str = "range_gap";
/// A montage interval is covered by more than one range.
pub const RANGE_OVERLAP: &str = "range_overlap";
/// A hold would carry zero frames.
pub const EMPTY_HOLD: &str = "empty_hold";
/// A range names a source panel this board cannot supply.
pub const INVALID_SOURCE_PANEL: &str = "invalid_source_panel";
/// Stable code: the animatic revision moved on (stale edit).
pub const STALE_ANIMATIC_REVISION: &str = "stale_animatic_revision";
/// Stable code: no retime edit stands to undo.
pub const NOTHING_TO_UNDO: &str = "nothing_to_undo";
/// Stable code: the operation needs a built timeline first.
pub const ANIMATIC_NOT_BUILT: &str = "animatic_not_built";
/// Stable code: the named edit boundary is not an internal edge.
pub const EDGE_OUT_OF_RANGE: &str = "edge_out_of_range";
/// Stable code: the animatic profile is not usable.
pub const INVALID_ANIMATIC_PROFILE: &str = "invalid_animatic_profile";
/// Stable code: the requested output exceeds the bounded encode.
pub const OUTPUT_TOO_LONG: &str = "output_too_long";
/// Stable code: a materialized source still is unavailable.
pub const STILL_UNAVAILABLE: &str = "still_unavailable";

/// Refusal of an animatic request, with a stable [`Self::code`],
/// the datum path it belongs to and the safe next action.
#[derive(Clone, Debug)]
pub struct AnimaticError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Path of the failing datum, like `ranges[3].start`.
    pub path: Option<String>,
    /// Bounded next step the caller may safely take.
    pub next_action: Option<String>,
}
impl AnimaticError {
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
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
            next_action: None,
        }
    }
    /// Provenance of a refusal: declared input judged wrong.
    pub fn provenance(&self) -> crate::planner::Provenance {
        crate::planner::Provenance::Declared
    }
}
impl fmt::Display for AnimaticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for AnimaticError {}
impl Serialize for AnimaticError {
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
impl From<crate::operation::OperationError> for AnimaticError {
    fn from(error: crate::operation::OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: None,
            next_action: None,
        }
    }
}
impl From<crate::storyboard::StoryboardError> for AnimaticError {
    fn from(error: crate::storyboard::StoryboardError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: error.next_action,
        }
    }
}
impl From<crate::headless_encode::EncodeError> for AnimaticError {
    fn from(error: crate::headless_encode::EncodeError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}
impl From<crate::jobs::JobError> for AnimaticError {
    fn from(error: crate::jobs::JobError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}
impl From<AnimaticError> for crate::jobs::JobError {
    /// Animatic failures cross into the job ledger with their
    /// code unchanged — cancellation keeps
    /// `operation_cancelled`, so the ledger fences and marks
    /// the attempt exactly like any other backend.
    fn from(error: AnimaticError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
        }
    }
}

/// How a build treats montage time no range starts on. The
/// default is [`Self::Refuse`]; a fill is an explicit caller
/// choice and every filled interval is disclosed in the
/// manifest. Overlaps are never filled: they always refuse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GapPolicy {
    /// Refuse the first gap (or missing first frame) located.
    #[default]
    Refuse,
    /// Extend the previous range forward over the gap. A
    /// leading gap still refuses: there is no previous range.
    ExtendPrevious,
    /// Extend the next range backward over the gap. A
    /// trailing gap still refuses: there is no next range.
    ExtendNext,
}
impl GapPolicy {
    /// Stable published name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Refuse => "refuse",
            Self::ExtendPrevious => "extend_previous",
            Self::ExtendNext => "extend_next",
        }
    }
    /// Reads a wire word, refusing unknown choices located.
    pub fn from_word(word: &str) -> Result<Self, AnimaticError> {
        match word {
            "refuse" => Ok(Self::Refuse),
            "extend_previous" => Ok(Self::ExtendPrevious),
            "extend_next" => Ok(Self::ExtendNext),
            other => Err(AnimaticError::at(
                INVALID_ANIMATIC,
                format!(
                    "unknown gap policy `{other}`; permitted choices: refuse, extend_previous, extend_next"
                ),
                "gap_policy",
                "name gap_policy as refuse, extend_previous or extend_next",
            )),
        }
    }
}

/// One held panel over the montage clock: the source still
/// (`source_montage`) is held for every source frame in
/// `[source_start, source_end)`. `world` repeats under a
/// declared world hold while the montage range advances.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticRange {
    /// Zero-based board panel index supplying the still.
    pub panel_index: usize,
    /// Stable event identifier of the source panel.
    pub event_id: String,
    /// Shot the source frame belongs to.
    pub shot: String,
    /// First montage frame of the hold (included).
    pub source_start: u32,
    /// First montage frame after the hold (excluded).
    pub source_end: u32,
    /// Montage frame of the held still.
    pub source_montage: u32,
    /// World frame sampled at the held still.
    pub world: u32,
    /// Revision-bound still handle of the source panel.
    pub still_ref: String,
}
impl AnimaticRange {
    /// Held source frames: `source_end - source_start`.
    pub fn len(&self) -> u32 {
        self.source_end.saturating_sub(self.source_start)
    }
    /// Whether the hold carries no frame.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Whether the held still's own frame sits in its range.
    pub fn contains_source(&self) -> bool {
        self.source_montage >= self.source_start && self.source_montage < self.source_end
    }
}

/// One disclosed fill: montage `[start, end)` a gap policy
/// attached to `panel_index` instead of refusing the build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticFill {
    /// Panel whose range absorbed the gap.
    pub panel_index: usize,
    /// First filled montage frame (included).
    pub start: u32,
    /// First montage frame after the fill (excluded).
    pub end: u32,
}

/// Exact duration of the output: frame count plus the
/// reduced seconds fraction at the output rate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticDuration {
    /// Output frames of the animatic.
    pub frames: u32,
    /// Seconds numerator of the exact duration fraction.
    pub seconds_numerator: u64,
    /// Seconds denominator of the exact duration fraction.
    pub seconds_denominator: u64,
    /// Duration in seconds as a float, for display only.
    pub seconds: f64,
}

/// Bounded animatic range manifest, published before any
/// encode: exact source coverage, the rational output
/// mapping, disclosed fills and the retained-frame counts.
/// Image-free; it approves nothing and certifies no
/// continuous action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticManifest {
    /// Schema identifier ([`ANIMATIC_SCHEMA`]).
    pub schema: String,
    /// Always `animatic` ([`ARTIFACT_KIND`]).
    pub artifact_kind: String,
    /// Held stills never certify continuous action (false).
    pub certifies_continuous_action: bool,
    /// Document revision every panel binds to.
    pub source_revision: String,
    /// Live board revision at build.
    pub board_revision: String,
    /// Live animatic revision (`{board}#a{edit_count}`).
    pub animatic_revision: String,
    /// Net retime edits applied (undo decrements).
    pub edit_count: u32,
    /// Blake3 of the canonical ranges, rates and revisions.
    pub manifest_digest: String,
    /// Total source (montage) frames covered exactly once.
    pub total_source_frames: u32,
    /// Exact source frame rate.
    pub source_rate: FrameRate,
    /// Exact output frame rate.
    pub output_rate: FrameRate,
    /// Output frames covering the source duration.
    pub output_frames: u32,
    /// Exact output duration.
    pub duration: AnimaticDuration,
    /// Gap policy the build applied.
    pub gap_policy: GapPolicy,
    /// Filled intervals the policy absorbed (disclosed).
    pub fills: Vec<AnimaticFill>,
    /// Held ranges in montage order.
    pub ranges: Vec<AnimaticRange>,
    /// Output range `[start, end)` parallel to `ranges`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_ranges: Vec<[u32; 2]>,
    /// Distinct source stills the ranges hold.
    pub distinct_source_stills: usize,
    /// Source frames showing a still held from an earlier
    /// source frame of the same range.
    pub held_source_frames: u32,
    /// Editing this timeline approves a take (always false).
    pub approves_take: bool,
}
impl AnimaticManifest {
    /// Panel index holding source montage `frame`.
    pub fn panel_at_source(&self, frame: u32) -> Result<usize, AnimaticError> {
        self.ranges
            .iter()
            .find(|range| frame >= range.source_start && frame < range.source_end)
            .map(|range| range.panel_index)
            .ok_or_else(|| {
                AnimaticError::at(
                    INVALID_ANIMATIC,
                    format!(
                        "source frame {frame} is outside the covered 0..{}",
                        self.total_source_frames
                    ),
                    "frame",
                    "name a source frame inside the manifest ranges",
                )
            })
    }
    /// Panel index shown at output frame `frame`.
    pub fn panel_at_output(&self, frame: u32) -> Result<usize, AnimaticError> {
        if self.output_ranges.len() != self.ranges.len() {
            return Err(AnimaticError::plain(
                INVALID_ANIMATIC,
                "the manifest carries no output mapping; rebuild the timeline",
            ));
        }
        self.output_ranges
            .iter()
            .zip(&self.ranges)
            .find(|(range, _)| frame >= range[0] && frame < range[1])
            .map(|(_, range)| range.panel_index)
            .ok_or_else(|| {
                AnimaticError::at(
                    INVALID_ANIMATIC,
                    format!(
                        "output frame {frame} is outside the covered 0..{}",
                        self.output_frames
                    ),
                    "frame",
                    "name an output frame inside the manifest output ranges",
                )
            })
    }
    /// Output range `[start, end)` of one panel position in
    /// `ranges` order (position, not panel index).
    pub fn output_range(&self, range_position: usize) -> Result<[u32; 2], AnimaticError> {
        self.output_ranges
            .get(range_position)
            .copied()
            .ok_or_else(|| {
                AnimaticError::at(
                    EDGE_OUT_OF_RANGE,
                    format!(
                        "range position {range_position} is outside the manifest's {} range(s)",
                        self.ranges.len()
                    ),
                    "ranges",
                    format!("name a range position in 0..{}", self.ranges.len()),
                )
            })
    }
}

/// Source montage frame covering output frame `output`:
/// `floor(output * source_rate / output_rate)` in exact
/// rational arithmetic, so a boundary stays within one
/// output tick of its exact position at any rate pair.
pub fn source_frame_at_output(output: u32, source_rate: FrameRate, output_rate: FrameRate) -> u32 {
    let numerator = u128::from(output)
        * u128::from(source_rate.numerator.max(1))
        * u128::from(output_rate.denominator.max(1));
    let denominator =
        u128::from(source_rate.denominator.max(1)) * u128::from(output_rate.numerator.max(1));
    u32::try_from(numerator / denominator).unwrap_or(u32::MAX)
}

/// Output frames covering `total_source_frames` of source:
/// the ceiling of the exact frame count at the output rate.
pub fn output_frames_for(
    total_source_frames: u32,
    source_rate: FrameRate,
    output_rate: FrameRate,
) -> u32 {
    let numerator = u128::from(total_source_frames)
        * u128::from(source_rate.denominator.max(1))
        * u128::from(output_rate.numerator.max(1));
    let denominator =
        u128::from(source_rate.numerator.max(1)) * u128::from(output_rate.denominator.max(1));
    let frames = numerator.div_ceil(denominator.max(1));
    u32::try_from(frames).unwrap_or(u32::MAX)
}

/// Exact output tick at which source frame `boundary`
/// starts: `floor(boundary * output_rate / source_rate)`.
pub fn source_boundary_output_tick(
    boundary: u32,
    source_rate: FrameRate,
    output_rate: FrameRate,
) -> u32 {
    source_frame_at_output(boundary, output_rate, source_rate)
}

fn output_ranges_for(
    ranges: &[AnimaticRange],
    total_source_frames: u32,
    source_rate: FrameRate,
    output_rate: FrameRate,
) -> Vec<[u32; 2]> {
    let output_frames = output_frames_for(total_source_frames, source_rate, output_rate);
    let mut out: Vec<[u32; 2]> = Vec::with_capacity(ranges.len());
    let mut position = 0usize;
    for output in 0..output_frames {
        let source = source_frame_at_output(output, source_rate, output_rate);
        while position + 1 < ranges.len() && source >= ranges[position + 1].source_start {
            position += 1;
        }
        // Ranges the output clock jumps over get their
        // zero-width slot first, so positions never skip.
        while out.len() < position {
            let skipped = out.len();
            let tick =
                source_boundary_output_tick(ranges[skipped].source_start, source_rate, output_rate);
            out.push([tick, tick]);
        }
        if out.len() == position {
            out.push([output, output + 1]);
        } else {
            out[position][1] = output + 1;
        }
    }
    // A range no output frame reads (possible only when the
    // output rate is far below the source rate) still gets a
    // zero-width slot at its exact tick, disclosed as empty
    // by start == end rather than silently dropped.
    while out.len() < ranges.len() {
        let tick =
            source_boundary_output_tick(ranges[out.len()].source_start, source_rate, output_rate);
        out.push([tick, tick]);
    }
    out
}

fn duration_of(frames: u32, rate: FrameRate) -> AnimaticDuration {
    let exact = rate.time_at(u64::from(frames));
    AnimaticDuration {
        frames,
        seconds_numerator: u64::try_from(exact.numerator).unwrap_or(u64::MAX),
        seconds_denominator: exact.denominator,
        seconds: exact.to_f64(),
    }
}

fn manifest_digest_of(
    source_revision: &str,
    board_revision: &str,
    edit_count: u32,
    total_source_frames: u32,
    source_rate: FrameRate,
    output_rate: FrameRate,
    ranges: &[AnimaticRange],
) -> String {
    let canonical = serde_json::json!({
        "source_revision": source_revision,
        "board_revision": board_revision,
        "edit_count": edit_count,
        "total_source_frames": total_source_frames,
        "source_rate": {"numerator": source_rate.numerator, "denominator": source_rate.denominator},
        "output_rate": {"numerator": output_rate.numerator, "denominator": output_rate.denominator},
        "ranges": ranges.iter().map(|range| serde_json::json!({
            "panel_index": range.panel_index,
            "event_id": range.event_id,
            "shot": range.shot,
            "source_start": range.source_start,
            "source_end": range.source_end,
            "source_montage": range.source_montage,
            "world": range.world,
            "still_ref": range.still_ref,
        })).collect::<Vec<_>>(),
    });
    blake3::hash(canonical.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// Validates and completes `ranges` over `[0, total)`:
/// sorted by start, each hold non-empty and holding its own
/// still, contiguous with no gap or overlap once the named
/// [`GapPolicy`] fills (if any) are applied. Returns the
/// completed ranges and the disclosed fills. Refusals name
/// the failing range position.
pub fn validate_ranges(
    ranges: &[AnimaticRange],
    total_source_frames: u32,
    gap_policy: GapPolicy,
) -> Result<(Vec<AnimaticRange>, Vec<AnimaticFill>), AnimaticError> {
    if total_source_frames == 0 || total_source_frames > MAX_SOURCE_FRAMES {
        return Err(AnimaticError::at(
            INVALID_ANIMATIC,
            format!("total source frames {total_source_frames} is outside 1..={MAX_SOURCE_FRAMES}"),
            "total_source_frames",
            "model a bounded film before arranging an animatic",
        ));
    }
    if ranges.is_empty() {
        return Err(AnimaticError::at(
            MISSING_FIRST_FRAME,
            "no panel range starts at montage frame 0",
            "ranges",
            "name at least the panel holding frame 0",
        ));
    }
    let mut sorted: Vec<AnimaticRange> = ranges.to_vec();
    sorted.sort_by_key(|range| (range.source_start, range.panel_index));
    for (position, range) in sorted.iter().enumerate() {
        if range.is_empty() {
            return Err(AnimaticError::at(
                EMPTY_HOLD,
                format!(
                    "panel {} holds zero frames at [{}, {})",
                    range.panel_index, range.source_start, range.source_end
                ),
                format!("ranges[{position}].source_end"),
                "give every hold at least one source frame",
            ));
        }
        if !range.contains_source() {
            return Err(AnimaticError::at(
                INVALID_SOURCE_PANEL,
                format!(
                    "panel {} still at montage {} sits outside its hold [{}, {})",
                    range.panel_index, range.source_montage, range.source_start, range.source_end
                ),
                format!("ranges[{position}].source_montage"),
                "hold each panel still inside its own range",
            ));
        }
        if range.event_id.is_empty() || range.still_ref.is_empty() {
            return Err(AnimaticError::at(
                INVALID_SOURCE_PANEL,
                format!(
                    "panel {} names no event or still reference",
                    range.panel_index
                ),
                format!("ranges[{position}]"),
                "arrange the timeline from a built board's panels",
            ));
        }
        if range.source_end > total_source_frames {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC,
                format!(
                    "panel {} range ends at {}, past the {} source frames",
                    range.panel_index, range.source_end, total_source_frames
                ),
                format!("ranges[{position}].source_end"),
                "end every hold inside the film",
            ));
        }
        if let Some(previous) = sorted[..position]
            .iter()
            .find(|other| other.panel_index == range.panel_index)
        {
            let _ = previous;
            return Err(AnimaticError::at(
                INVALID_SOURCE_PANEL,
                format!("panel {} is held by two ranges", range.panel_index),
                format!("ranges[{position}].panel_index"),
                "hold each board panel exactly once",
            ));
        }
    }
    let mut fills: Vec<AnimaticFill> = Vec::new();
    if sorted[0].source_start != 0 {
        match gap_policy {
            GapPolicy::ExtendNext => {
                fills.push(AnimaticFill {
                    panel_index: sorted[0].panel_index,
                    start: 0,
                    end: sorted[0].source_start,
                });
                sorted[0].source_start = 0;
            }
            GapPolicy::Refuse | GapPolicy::ExtendPrevious => {
                return Err(AnimaticError::at(
                    MISSING_FIRST_FRAME,
                    format!(
                        "the first hold starts at montage {}, so frame 0 shows no panel",
                        sorted[0].source_start
                    ),
                    "ranges[0].source_start",
                    "start the first hold at frame 0, or choose gap_policy extend_next",
                ));
            }
        }
    }
    for position in 1..sorted.len() {
        let previous_end = sorted[position - 1].source_end;
        let start = sorted[position].source_start;
        if start < previous_end {
            return Err(AnimaticError::at(
                RANGE_OVERLAP,
                format!(
                    "panel {} starts at {}, inside panel {}'s hold ending at {}",
                    sorted[position].panel_index,
                    start,
                    sorted[position - 1].panel_index,
                    previous_end
                ),
                format!("ranges[{position}].source_start"),
                "move the earlier hold's end to this start; overlaps always refuse",
            ));
        }
        if start > previous_end {
            match gap_policy {
                GapPolicy::Refuse => {
                    return Err(AnimaticError::at(
                        RANGE_GAP,
                        format!(
                            "montage frame {previous_end} shows no panel (gap {}..{}) before panel {}",
                            previous_end, start, sorted[position].panel_index
                        ),
                        format!("ranges[{position}].source_start"),
                        "close the gap, or choose gap_policy extend_previous or extend_next",
                    ));
                }
                GapPolicy::ExtendPrevious => {
                    fills.push(AnimaticFill {
                        panel_index: sorted[position - 1].panel_index,
                        start: previous_end,
                        end: start,
                    });
                    sorted[position - 1].source_end = start;
                }
                GapPolicy::ExtendNext => {
                    fills.push(AnimaticFill {
                        panel_index: sorted[position].panel_index,
                        start: previous_end,
                        end: start,
                    });
                    sorted[position].source_start = previous_end;
                }
            }
        }
    }
    let last_end = sorted[sorted.len() - 1].source_end;
    if last_end < total_source_frames {
        match gap_policy {
            GapPolicy::ExtendPrevious => {
                fills.push(AnimaticFill {
                    panel_index: sorted[sorted.len() - 1].panel_index,
                    start: last_end,
                    end: total_source_frames,
                });
                let last = sorted.len() - 1;
                sorted[last].source_end = total_source_frames;
            }
            GapPolicy::Refuse | GapPolicy::ExtendNext => {
                return Err(AnimaticError::at(
                    RANGE_GAP,
                    format!(
                        "montage frame {last_end} shows no panel (trailing gap to {total_source_frames})"
                    ),
                    "ranges",
                    "extend the last hold to the film end, or choose gap_policy extend_previous",
                ));
            }
        }
    }
    Ok((sorted, fills))
}

fn animatic_revision_of(board_revision: &str, edit_count: u32) -> String {
    format!("{board_revision}#a{edit_count}")
}

#[derive(Clone, Debug)]
struct EdgeHistory {
    edge_index: usize,
    previous_frame: u32,
    previous_edit_count: u32,
}

/// Editable animatic timeline over one board: the published
/// [`AnimaticManifest`] plus the retime history. Moving an
/// internal edge by one frame shifts one montage frame from
/// one held still to its neighbour; undo restores the exact
/// earlier ranges, digest and revision. Total duration is
/// invariant under internal edge moves.
#[derive(Clone, Debug)]
pub struct AnimaticTimeline {
    manifest: AnimaticManifest,
    history: Vec<EdgeHistory>,
}
impl AnimaticTimeline {
    /// Builds a timeline from explicit ranges (advanced
    /// consumers and validation probes). Board-derived
    /// builds prefer [`Self::from_panels`].
    pub fn from_ranges(
        ranges: Vec<AnimaticRange>,
        total_source_frames: u32,
        source_revision: impl Into<String>,
        board_revision: impl Into<String>,
        source_rate: FrameRate,
        output_rate: FrameRate,
        gap_policy: GapPolicy,
    ) -> Result<Self, AnimaticError> {
        let (ranges, fills) = validate_ranges(&ranges, total_source_frames, gap_policy)?;
        Self::assemble(
            ranges,
            fills,
            total_source_frames,
            source_revision.into(),
            board_revision.into(),
            source_rate,
            output_rate,
            gap_policy,
        )
    }
    /// Builds the default timeline from board panels: each
    /// panel holds from its own montage frame to the next
    /// panel's frame (the last to the film end). Panels must
    /// stand in montage order; the first must sit at frame
    /// 0 unless the named gap policy fills backwards.
    pub fn from_panels(
        panels: &[BoardPanel],
        total_source_frames: u32,
        source_rate: FrameRate,
        output_rate: FrameRate,
        gap_policy: GapPolicy,
    ) -> Result<Self, AnimaticError> {
        if panels.is_empty() {
            return Err(AnimaticError::at(
                MISSING_FIRST_FRAME,
                "no board panel holds montage frame 0",
                "panels",
                "build a complete board manifest first",
            ));
        }
        for window in panels.windows(2) {
            if window[1].montage <= window[0].montage {
                return Err(AnimaticError::at(
                    INVALID_SOURCE_PANEL,
                    format!(
                        "board panels {} and {} do not stand in montage order ({} then {})",
                        window[0].index, window[1].index, window[0].montage, window[1].montage
                    ),
                    "panels",
                    "arrange the timeline from panels in presentation order",
                ));
            }
        }
        let source_revision = panels[0].source_revision.clone();
        let ranges: Vec<AnimaticRange> = panels
            .iter()
            .enumerate()
            .map(|(position, panel)| AnimaticRange {
                panel_index: panel.index,
                event_id: panel.event_id.clone(),
                shot: panel.shot.clone(),
                source_start: panel.montage,
                source_end: panels
                    .get(position + 1)
                    .map_or(total_source_frames, |next| next.montage),
                source_montage: panel.montage,
                world: panel.world,
                still_ref: panel.still_ref.clone(),
            })
            .collect();
        // The board revision at build is derived by the
        // session build path; here the source revision plus
        // edit count 0 names the originating arrangement.
        let board_revision = format!("{source_revision}#e0");
        Self::from_ranges(
            ranges,
            total_source_frames,
            source_revision,
            board_revision,
            source_rate,
            output_rate,
            gap_policy,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        ranges: Vec<AnimaticRange>,
        fills: Vec<AnimaticFill>,
        total_source_frames: u32,
        source_revision: String,
        board_revision: String,
        source_rate: FrameRate,
        output_rate: FrameRate,
        gap_policy: GapPolicy,
    ) -> Result<Self, AnimaticError> {
        let output_frames = output_frames_for(total_source_frames, source_rate, output_rate);
        let output_ranges =
            output_ranges_for(&ranges, total_source_frames, source_rate, output_rate);
        let held_source_frames: u32 = ranges
            .iter()
            .map(|range| range.len())
            .sum::<u32>()
            .saturating_sub(ranges.len() as u32);
        let manifest_digest = manifest_digest_of(
            &source_revision,
            &board_revision,
            0,
            total_source_frames,
            source_rate,
            output_rate,
            &ranges,
        );
        Ok(Self {
            manifest: AnimaticManifest {
                schema: ANIMATIC_SCHEMA.to_string(),
                artifact_kind: ARTIFACT_KIND.to_string(),
                certifies_continuous_action: false,
                source_revision,
                animatic_revision: animatic_revision_of(&board_revision, 0),
                board_revision,
                edit_count: 0,
                manifest_digest,
                total_source_frames,
                source_rate,
                output_rate,
                output_frames,
                duration: duration_of(output_frames, output_rate),
                gap_policy,
                fills,
                distinct_source_stills: ranges.len(),
                ranges,
                output_ranges,
                held_source_frames,
                approves_take: false,
            },
            history: Vec::new(),
        })
    }

    /// The published manifest of this timeline.
    pub fn manifest(&self) -> &AnimaticManifest {
        &self.manifest
    }
    /// Live animatic revision (`{board}#a{edit_count}`).
    pub fn revision(&self) -> &str {
        &self.manifest.animatic_revision
    }
    /// Net retime edits applied (undo decrements).
    pub fn edit_count(&self) -> u32 {
        self.manifest.edit_count
    }

    fn refresh(&mut self) {
        let manifest = &mut self.manifest;
        manifest.output_frames = output_frames_for(
            manifest.total_source_frames,
            manifest.source_rate,
            manifest.output_rate,
        );
        manifest.output_ranges = output_ranges_for(
            &manifest.ranges,
            manifest.total_source_frames,
            manifest.source_rate,
            manifest.output_rate,
        );
        manifest.duration = duration_of(manifest.output_frames, manifest.output_rate);
        manifest.held_source_frames = manifest
            .ranges
            .iter()
            .map(|range| range.len())
            .sum::<u32>()
            .saturating_sub(manifest.ranges.len() as u32);
        manifest.distinct_source_stills = manifest.ranges.len();
        manifest.manifest_digest = manifest_digest_of(
            &manifest.source_revision,
            &manifest.board_revision,
            manifest.edit_count,
            manifest.total_source_frames,
            manifest.source_rate,
            manifest.output_rate,
            &manifest.ranges,
        );
        manifest.animatic_revision =
            animatic_revision_of(&manifest.board_revision.clone(), manifest.edit_count);
    }

    /// Moves internal edge `edge_index` (the boundary at the
    /// start of range `edge_index`, so `1..ranges.len()`) to
    /// source frame `new_frame`, against the live animatic
    /// revision. Both neighbouring holds must keep at least
    /// one frame; a move that would empty either refuses
    /// located and changes nothing. Retime approves no take.
    pub fn move_edge(
        &mut self,
        edge_index: usize,
        new_frame: u32,
        expected_revision: &str,
    ) -> Result<&AnimaticManifest, AnimaticError> {
        if expected_revision != self.manifest.animatic_revision {
            return Err(AnimaticError::at(
                STALE_ANIMATIC_REVISION,
                format!(
                    "the edit binds animatic revision {expected_revision}, but the timeline is at {}",
                    self.manifest.animatic_revision
                ),
                "expected_animatic_revision",
                "re-read the animatic manifest and retime against its animatic_revision",
            ));
        }
        let count = self.manifest.ranges.len();
        if edge_index == 0 || edge_index >= count {
            return Err(AnimaticError::at(
                EDGE_OUT_OF_RANGE,
                format!("edge {edge_index} is not an internal boundary of {count} range(s)"),
                "edge",
                format!("name an internal edge in 1..{count}"),
            ));
        }
        let previous_start = self.manifest.ranges[edge_index - 1].source_start;
        let next_end = self.manifest.ranges[edge_index].source_end;
        if new_frame <= previous_start {
            return Err(AnimaticError::at(
                EMPTY_HOLD,
                format!(
                    "moving edge {edge_index} to {new_frame} would empty panel {}'s hold",
                    self.manifest.ranges[edge_index - 1].panel_index
                ),
                "frame",
                format!(
                    "name a frame after {} so the earlier hold keeps a frame",
                    previous_start
                ),
            ));
        }
        if new_frame >= next_end {
            return Err(AnimaticError::at(
                EMPTY_HOLD,
                format!(
                    "moving edge {edge_index} to {new_frame} would empty panel {}'s hold",
                    self.manifest.ranges[edge_index].panel_index
                ),
                "frame",
                format!("name a frame before {next_end} so the later hold keeps a frame"),
            ));
        }
        let previous_frame = self.manifest.ranges[edge_index].source_start;
        self.history.push(EdgeHistory {
            edge_index,
            previous_frame,
            previous_edit_count: self.manifest.edit_count,
        });
        self.manifest.ranges[edge_index - 1].source_end = new_frame;
        self.manifest.ranges[edge_index].source_start = new_frame;
        self.manifest.edit_count += 1;
        self.refresh();
        Ok(&self.manifest)
    }

    /// Undoes the last retime, restoring its boundary, the
    /// earlier digest and the earlier animatic revision.
    pub fn undo_edge(
        &mut self,
        expected_revision: &str,
    ) -> Result<&AnimaticManifest, AnimaticError> {
        if expected_revision != self.manifest.animatic_revision {
            return Err(AnimaticError::at(
                STALE_ANIMATIC_REVISION,
                format!(
                    "the undo binds animatic revision {expected_revision}, but the timeline is at {}",
                    self.manifest.animatic_revision
                ),
                "expected_animatic_revision",
                "re-read the animatic manifest and undo against its animatic_revision",
            ));
        }
        let history = self.history.pop().ok_or_else(|| {
            AnimaticError::at(
                NOTHING_TO_UNDO,
                "no retime edit stands to undo",
                "undo",
                "move an edit edge first, then undo it against the live animatic revision",
            )
        })?;
        self.manifest.ranges[history.edge_index - 1].source_end = history.previous_frame;
        self.manifest.ranges[history.edge_index].source_start = history.previous_frame;
        self.manifest.edit_count = history.previous_edit_count;
        self.refresh();
        Ok(&self.manifest)
    }
}

/// Typed animatic encode profile: frame size (the board
/// still surface), exact rational output rate, pixel format,
/// color range, encoder name and quality. Bound with the
/// manifest digest into the job backend name, so a changed
/// profile or timeline under a reused idempotency key
/// conflicts at submit — before any frame is fed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticProfile {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Exact rational output frame rate.
    pub output_rate: FrameRate,
    /// Declared color range.
    pub range: ColorRange,
    /// Declared pixel format.
    pub pixel_format: PixelFormat,
    /// Encoder name as discovered in the external ffmpeg.
    pub encoder: String,
    /// Encoder quality (x264-style CRF, 0..=51).
    pub crf: u8,
}
impl AnimaticProfile {
    /// The board-surface profile: 576x324 stills, limited
    /// YUV 4:2:0 through libx264 at CRF 18 (sharper than the
    /// broadcast default so one-frame holds stay legible),
    /// at the caller's exact output rate.
    pub fn board_surface(output_rate: FrameRate) -> Self {
        Self {
            width: 576,
            height: 324,
            output_rate,
            range: ColorRange::Limited,
            pixel_format: PixelFormat::Yuv420p,
            encoder: "libx264".to_string(),
            crf: 18,
        }
    }
    /// Validates dimensions, rate, encoder name and the
    /// 4:2:0 even-dimension rule, in a fixed order.
    pub fn validate(&self) -> Result<(), AnimaticError> {
        if self.width == 0 || self.width > 8192 {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!("width {} is outside 1..=8192", self.width),
                "profile.width",
                "name a frame width in 1..=8192 pixels",
            ));
        }
        if self.height == 0 || self.height > 8192 {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!("height {} is outside 1..=8192", self.height),
                "profile.height",
                "name a frame height in 1..=8192 pixels",
            ));
        }
        if self.pixel_format.requires_even_dimensions()
            && (!self.width.is_multiple_of(2) || !self.height.is_multiple_of(2))
        {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!(
                    "pixel format {} requires even dimensions, got {}x{}",
                    self.pixel_format.name(),
                    self.width,
                    self.height
                ),
                "profile.pixel_format",
                "use even dimensions for yuv420p, or declare rgba8",
            ));
        }
        let (num, den) = (
            u128::from(self.output_rate.numerator),
            u128::from(self.output_rate.denominator),
        );
        if num == 0 || den == 0 || num > den * 1000 || den > num * 1000 {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!(
                    "output rate {}/{} is outside 1/1000..=1000 fps",
                    self.output_rate.numerator, self.output_rate.denominator
                ),
                "profile.output_rate",
                "name an exact output rate between 1/1000 and 1000 fps",
            ));
        }
        if self.encoder.is_empty()
            || self.encoder.len() > 64
            || self
                .encoder
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!("encoder `{}` is not a usable encoder name", self.encoder),
                "profile.encoder",
                "name an encoder discovered in the external ffmpeg",
            ));
        }
        if self.crf > 51 {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!("crf {} is outside 0..=51", self.crf),
                "profile.crf",
                "name a CRF in 0..=51",
            ));
        }
        Ok(())
    }
    /// ffmpeg framerate text for the exact output rate.
    pub fn framerate_string(&self) -> String {
        if self.output_rate.denominator == 1 {
            self.output_rate.numerator.to_string()
        } else {
            format!(
                "{}/{}",
                self.output_rate.numerator.max(1),
                self.output_rate.denominator.max(1)
            )
        }
    }
    /// Blake3 of the canonical profile plus bound manifest
    /// digest: any profile or timeline change rotates it.
    pub fn digest(&self, manifest_digest: &str) -> String {
        let canonical = serde_json::json!({
            "width": self.width,
            "height": self.height,
            "output_rate": {"numerator": self.output_rate.numerator, "denominator": self.output_rate.denominator},
            "range": self.range.name(),
            "pixel_format": self.pixel_format.name(),
            "encoder": self.encoder,
            "crf": self.crf,
            "manifest_digest": manifest_digest,
        });
        blake3::hash(canonical.to_string().as_bytes())
            .to_hex()
            .to_string()
    }
    /// Backend name bound into the job intention.
    pub fn backend_name(&self, manifest_digest: &str) -> String {
        format!(
            "{ANIMATIC_BACKEND_PREFIX}{}",
            &self.digest(manifest_digest)[..16]
        )
    }
    /// Tight RGBA bytes of one frame at this profile's size.
    pub fn frame_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// Builds the job intention binding `manifest` + `profile`:
/// the backend name carries both digests, and the render
/// input declares the output frame count with the nominal
/// integer output rate (the authoritative exact rate rides
/// in the profile digest). A changed timeline or profile
/// under a reused idempotency key conflicts at submit.
#[allow(clippy::too_many_arguments)]
pub fn animatic_intention(
    project_id: impl Into<String>,
    owner: impl Into<String>,
    idempotency_key: impl Into<String>,
    base_revision: impl Into<String>,
    manifest: &AnimaticManifest,
    profile: &AnimaticProfile,
    quota: Amount,
    expires_on: impl Into<String>,
) -> JobIntention {
    let nominal_fps = {
        let num = u64::from(manifest.output_rate.numerator.max(1));
        let den = u64::from(manifest.output_rate.denominator.max(1));
        u16::try_from((num + den / 2) / den)
            .unwrap_or(u16::MAX)
            .max(1)
    };
    let input = JobInput::Cinematic(CinematicInput {
        frame: 0,
        count: manifest.output_frames,
        fps: nominal_fps,
        end_cm: 0,
    });
    JobIntention {
        project_id: project_id.into(),
        owner: owner.into(),
        idempotency_key: idempotency_key.into(),
        base_revision: base_revision.into(),
        backend: profile.backend_name(&manifest.manifest_digest),
        input_digest: job_input_digest(&input),
        input,
        quota,
        expires_on: expires_on.into(),
    }
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn temp_path(tag: &str, suffix: &str) -> PathBuf {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "saiakera-{tag}-{}-{sequence}.{suffix}",
        std::process::id()
    ))
}

/// Decodes one board JPEG still to tight RGBA at `width` x
/// `height` through the external ffmpeg — the same external
/// tool the encoder uses, so no codec dependency enters the
/// portable build. A wrong-sized decode is refused rather
/// than padded into a shifted image.
pub fn decode_still_rgba(jpeg: &[u8], width: u32, height: u32) -> Result<Vec<u8>, AnimaticError> {
    let input_path = temp_path("animatic-still", "jpg");
    std::fs::write(&input_path, jpeg).map_err(|e| {
        AnimaticError::plain(
            crate::headless_encode::ENCODER_FAILED,
            format!("could not stage the board still for decoding: {e}"),
        )
    })?;
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            &input_path.to_string_lossy(),
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .output();
    let _ = std::fs::remove_file(&input_path);
    let output = output.map_err(|e| {
        AnimaticError::plain(
            crate::headless_encode::ENCODER_UNAVAILABLE,
            format!("could not start the external ffmpeg decoder: {e}"),
        )
    })?;
    if !output.status.success() {
        return Err(AnimaticError::plain(
            crate::headless_encode::ENCODER_FAILED,
            format!(
                "decoding the board still failed with {}; no frame returned",
                output.status
            ),
        ));
    }
    let expected = width as usize * height as usize * 4;
    if output.stdout.len() != expected {
        return Err(AnimaticError::at(
            crate::headless_encode::ENCODER_FAILED,
            format!(
                "decoded still carries {} bytes, expected {expected} for {}x{} rgba",
                output.stdout.len(),
                width,
                height
            ),
            "still.bytes",
            "decode the still at the profile size or name the board surface size",
        ));
    }
    Ok(output.stdout)
}

/// Streaming animatic encoder over the external ffmpeg:
/// tight RGBA frames in session order, one labelled movie
/// out. Mirrors the headless encoder's argument shape and
/// adds the animatic metadata label. Dropping or aborting
/// kills the child and removes the partial file, so a
/// cancelled encode surfaces no partial movie bytes.
#[derive(Debug)]
pub struct AnimaticEncoder {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    output_path: PathBuf,
    profile: AnimaticProfile,
    frames_written: u64,
}
impl AnimaticEncoder {
    /// Starts the declared encoder after discovering it; an
    /// absent encoder is `encoder_unavailable`, never a
    /// substitution.
    pub fn start(profile: &AnimaticProfile) -> Result<Self, AnimaticError> {
        profile.validate()?;
        if discover_encoder(&profile.encoder).is_none() {
            return Err(AnimaticError::at(
                crate::headless_encode::ENCODER_UNAVAILABLE,
                format!(
                    "encoder `{}` was not discovered in the external ffmpeg",
                    profile.encoder
                ),
                "profile.encoder",
                "discover the declared encoder in ffmpeg, or name an available one",
            ));
        }
        let output_path = temp_path("animatic-encode", "mp4");
        let size = format!("{}x{}", profile.width, profile.height);
        let mut args: Vec<String> = vec![
            "-y".into(),
            "-f".into(),
            "rawvideo".into(),
            "-pixel_format".into(),
            "rgba".into(),
            "-video_size".into(),
            size,
            "-framerate".into(),
            profile.framerate_string(),
            "-i".into(),
            "pipe:0".into(),
            "-an".into(),
            "-c:v".into(),
            profile.encoder.clone(),
            "-pix_fmt".into(),
            profile.pixel_format.name().into(),
            "-crf".into(),
            profile.crf.to_string(),
        ];
        if profile.range == ColorRange::Limited && profile.pixel_format == PixelFormat::Yuv420p {
            args.extend([
                "-vf".into(),
                "scale=in_range=pc:out_range=tv".into(),
                "-color_range".into(),
                "tv".into(),
            ]);
        }
        args.extend([
            "-metadata".into(),
            "title=Saiakera animatic - held storyboard stills".into(),
            "-metadata".into(),
            "comment=saiakera animatic; held stills are not continuous action; distinct source stills disclosed in the report".into(),
            output_path.to_string_lossy().into_owned(),
        ]);
        let mut child = Command::new("ffmpeg")
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                AnimaticError::plain(
                    crate::headless_encode::ENCODER_UNAVAILABLE,
                    format!("could not start the external ffmpeg: {e}"),
                )
            })?;
        let stdin = child.stdin.take();
        Ok(Self {
            child: Some(child),
            stdin,
            output_path,
            profile: profile.clone(),
            frames_written: 0,
        })
    }
    /// Frames fed to the encoder so far.
    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }
    /// Feeds one tight RGBA frame in session order.
    pub fn write_frame(&mut self, rgba: &[u8]) -> Result<(), AnimaticError> {
        if rgba.len() != self.profile.frame_bytes() {
            return Err(AnimaticError::at(
                crate::headless_encode::ENCODER_FAILED,
                format!(
                    "frame holds {} bytes, expected {} for {}x{} rgba",
                    rgba.len(),
                    self.profile.frame_bytes(),
                    self.profile.width,
                    self.profile.height
                ),
                "frames.bytes",
                "feed tight rgba frames at the profile size",
            ));
        }
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            AnimaticError::plain(
                crate::headless_encode::ENCODER_FAILED,
                "encoder stdin is closed",
            )
        })?;
        stdin.write_all(rgba).map_err(|e| {
            AnimaticError::plain(
                crate::headless_encode::ENCODER_FAILED,
                format!("could not feed the encoder: {e}"),
            )
        })?;
        self.frames_written += 1;
        Ok(())
    }
    /// Kills the encoder child and removes its partial file.
    pub fn abort(&mut self) {
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.output_path);
    }
    /// Closes stdin, waits, and returns the movie bytes;
    /// a non-zero encoder exit returns no bytes.
    pub fn finish(mut self) -> Result<Vec<u8>, AnimaticError> {
        self.stdin = None;
        let Some(mut child) = self.child.take() else {
            return Err(AnimaticError::plain(
                crate::headless_encode::ENCODER_FAILED,
                "encoder already finished",
            ));
        };
        let status = child.wait().map_err(|e| {
            AnimaticError::plain(
                crate::headless_encode::ENCODER_FAILED,
                format!("could not wait for the encoder: {e}"),
            )
        })?;
        if !status.success() {
            let _ = std::fs::remove_file(&self.output_path);
            return Err(AnimaticError::plain(
                crate::headless_encode::ENCODER_FAILED,
                format!("the encoder exited with {status}; no movie bytes returned"),
            ));
        }
        let bytes = std::fs::read(&self.output_path).map_err(|e| {
            AnimaticError::plain(
                crate::headless_encode::ENCODER_FAILED,
                format!("could not read the encoded movie: {e}"),
            )
        });
        let _ = std::fs::remove_file(&self.output_path);
        bytes
    }
}
impl Drop for AnimaticEncoder {
    fn drop(&mut self) {
        self.abort();
    }
}

/// Exact coverage claim of an animatic report: output frames
/// covered by held stills, with the retained-frame disclosure
/// kept apart from any continuous-action claim (never made).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticCoverage {
    /// Always `animatic_hold_timeline`.
    pub kind: String,
    /// Output frames the timeline covers.
    pub output_frames_covered: u32,
    /// Total output frames of the movie.
    pub total_output_frames: u32,
    /// Distinct source stills held.
    pub distinct_source_stills: usize,
    /// Output frames repeating an earlier held still.
    pub held_frames: u32,
    /// Whether continuous action was verified (never here).
    pub continuous_action_verified: bool,
}

/// Honest per-encode accounting, on separate axes: scene
/// renders this call (always zero — stills are reused),
/// JPEG decodes, cache hits, encoded frames and the board
/// rasterization count before/after (equal on a warm board).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticCounters {
    /// New scene renders this call (always 0).
    pub scene_renders: u64,
    /// Board JPEG stills decoded this call.
    pub still_decodes: u64,
    /// Still lookups served from the decode cache.
    pub decode_cache_hits: u64,
    /// Output frames fed to the encoder.
    pub frames_encoded: u64,
    /// Board rasterizations before this call.
    pub rasterizations_before: usize,
    /// Board rasterizations after this call.
    pub rasterizations_after: usize,
}

/// Bounded result descriptor of one animatic encode: the
/// manifest and profile identity, the retained-frame
/// disclosure and the movie digest. Carries no payload —
/// the movie itself is the returned artifact (or the job
/// artifact under [`AnimaticBackend`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnimaticReport {
    /// Report schema (`saiakera.animatic-report.v1`).
    #[serde(default = "animatic_report_schema")]
    pub schema: String,
    /// Always `animatic` ([`ARTIFACT_KIND`]).
    pub artifact_kind: String,
    /// Held stills never certify continuous action (false).
    pub certifies_continuous_action: bool,
    /// Document revision every panel binds to.
    pub source_revision: String,
    /// Live board revision at encode.
    pub board_revision: String,
    /// Live animatic revision at encode.
    pub animatic_revision: String,
    /// Manifest digest the encode bound.
    pub manifest_digest: String,
    /// Job backend name binding profile + manifest.
    pub backend: String,
    /// Declared encode profile.
    pub profile: AnimaticProfile,
    /// Discovered encoder facts, when discovery ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoder: Option<crate::headless_encode::EncoderInfo>,
    /// Output frames encoded.
    pub output_frames: u32,
    /// Exact output duration.
    pub duration: AnimaticDuration,
    /// Exact coverage claim with retained-frame disclosure.
    pub coverage: AnimaticCoverage,
    /// Blake3 hex of the movie bytes.
    pub movie_digest: String,
    /// Movie byte count.
    pub movie_bytes: usize,
    /// Honest per-call work accounting.
    pub counters: AnimaticCounters,
    /// Encoding approves a take (always false).
    pub approves_take: bool,
}
fn animatic_report_schema() -> String {
    ANIMATIC_REPORT_SCHEMA.to_string()
}

/// One completed animatic retained by a session: its report
/// plus the movie bytes. A later cancelled attempt never
/// replaces it.
#[derive(Clone, Debug)]
pub struct CompletedAnimatic {
    /// Bounded result descriptor of the completion.
    pub report: AnimaticReport,
    /// Movie bytes of the completion.
    pub bytes: Arc<Vec<u8>>,
}

/// Retained animatic state across calls: the editable
/// timeline, decoded stills keyed by payload digest, and
/// the last complete movie. Retention is what makes a warm
/// repeat cost zero decodes and zero scene renders.
#[derive(Clone, Debug, Default)]
pub struct AnimaticSession {
    timeline: Option<AnimaticTimeline>,
    decoded: BTreeMap<String, Arc<Vec<u8>>>,
    last_complete: Option<CompletedAnimatic>,
}
impl AnimaticSession {
    /// A fresh, empty session.
    pub fn new() -> Self {
        Self::default()
    }
    /// Whether a timeline stands in this session.
    pub fn is_built(&self) -> bool {
        self.timeline.is_some()
    }
    /// The last complete movie this session produced.
    pub fn last_complete(&self) -> Option<&CompletedAnimatic> {
        self.last_complete.as_ref()
    }
    fn timeline(&self) -> Result<&AnimaticTimeline, AnimaticError> {
        self.timeline.as_ref().ok_or_else(|| {
            AnimaticError::at(
                ANIMATIC_NOT_BUILT,
                "no animatic timeline stands in this session",
                "timeline",
                "build an animatic timeline from a board first",
            )
        })
    }
    /// Builds the range manifest from the board standing in
    /// `storyboard` — before any encode, drawing and
    /// encoding nothing. The board revision bound is the
    /// live one, so later caption edits are visible as a
    /// moved board revision on rebuild.
    pub fn build(
        &mut self,
        storyboard: &StoryboardSession,
        source_rate: FrameRate,
        output_rate: FrameRate,
        gap_policy: GapPolicy,
    ) -> Result<&AnimaticManifest, AnimaticError> {
        let view = storyboard.view()?;
        let total = storyboard.total_frames().ok_or_else(|| {
            AnimaticError::at(
                ANIMATIC_NOT_BUILT,
                "the board session retains no film total to cover",
                "board",
                "build a board manifest first",
            )
        })?;
        let mut timeline = AnimaticTimeline::from_panels(
            &view.panels,
            total,
            source_rate,
            output_rate,
            gap_policy,
        )?;
        timeline.manifest.board_revision = view.board_revision.clone();
        timeline.refresh();
        self.timeline = Some(timeline);
        Ok(&self.timeline.as_ref().expect("just built").manifest)
    }
    /// The published manifest, when a timeline stands.
    pub fn manifest(&self) -> Result<&AnimaticManifest, AnimaticError> {
        Ok(&self.timeline()?.manifest)
    }
    /// Live animatic revision, when a timeline stands.
    pub fn animatic_revision(&self) -> Option<String> {
        self.timeline
            .as_ref()
            .map(|timeline| timeline.revision().to_string())
    }
    /// Moves one internal edit edge (see
    /// [`AnimaticTimeline::move_edge`]).
    pub fn move_edge(
        &mut self,
        edge_index: usize,
        new_frame: u32,
        expected_revision: &str,
    ) -> Result<&AnimaticManifest, AnimaticError> {
        let timeline = self.timeline.as_mut().ok_or_else(|| {
            AnimaticError::at(
                ANIMATIC_NOT_BUILT,
                "no animatic timeline stands in this session",
                "timeline",
                "build an animatic timeline from a board first",
            )
        })?;
        timeline.move_edge(edge_index, new_frame, expected_revision)
    }
    /// Undoes the last retime edit.
    pub fn undo_edge(
        &mut self,
        expected_revision: &str,
    ) -> Result<&AnimaticManifest, AnimaticError> {
        let timeline = self.timeline.as_mut().ok_or_else(|| {
            AnimaticError::at(
                ANIMATIC_NOT_BUILT,
                "no animatic timeline stands in this session",
                "timeline",
                "build an animatic timeline from a board first",
            )
        })?;
        timeline.undo_edge(expected_revision)
    }

    fn decoded_still(
        &mut self,
        storyboard: &StoryboardSession,
        panel_index: usize,
        width: u32,
        height: u32,
        ctx: &OperationContext,
    ) -> Result<(Arc<Vec<u8>>, bool), AnimaticError> {
        let still = storyboard.materialized(panel_index).ok_or_else(|| {
            AnimaticError::at(
                STILL_UNAVAILABLE,
                format!("panel {panel_index} is not materialized in this board session"),
                "materialize",
                "materialize every board panel before encoding the animatic",
            )
        })?;
        let digest = still.payload_digest.clone();
        if let Some(hit) = self.decoded.get(&digest) {
            return Ok((Arc::clone(hit), false));
        }
        ctx.check()?;
        let jpeg = storyboard.encoded_still_bytes(panel_index)?;
        let rgba = decode_still_rgba(jpeg, width, height)?;
        let retained = Arc::new(rgba);
        self.decoded.insert(digest, Arc::clone(&retained));
        Ok((retained, true))
    }

    /// Encodes the timeline to one labelled animatic movie,
    /// reusing the board's materialized stills and drawing
    /// no scene. `hook` runs with each output frame index
    /// before it is fed (the cancellation seam embedders
    /// and tests drive through the shared token). On any
    /// refusal or cancellation no bytes are returned and
    /// the last complete movie stands untouched.
    pub fn encode(
        &mut self,
        storyboard: &StoryboardSession,
        profile: &AnimaticProfile,
        ctx: &OperationContext,
        hook: &mut dyn FnMut(u32),
    ) -> Result<AnimaticReport, AnimaticError> {
        let manifest = self.timeline()?.manifest.clone();
        self.encode_manifest(storyboard, &manifest, profile, ctx, hook)
    }

    fn encode_manifest(
        &mut self,
        storyboard: &StoryboardSession,
        manifest: &AnimaticManifest,
        profile: &AnimaticProfile,
        ctx: &OperationContext,
        hook: &mut dyn FnMut(u32),
    ) -> Result<AnimaticReport, AnimaticError> {
        profile.validate()?;
        if profile.output_rate != manifest.output_rate {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                format!(
                    "profile output rate {}/{} does not match the manifest rate {}/{}",
                    profile.output_rate.numerator,
                    profile.output_rate.denominator,
                    manifest.output_rate.numerator,
                    manifest.output_rate.denominator
                ),
                "profile.output_rate",
                "encode at the manifest's output rate, or rebuild the timeline at the profile rate",
            ));
        }
        if manifest.output_frames > MAX_OUTPUT_FRAMES {
            return Err(AnimaticError::at(
                OUTPUT_TOO_LONG,
                format!(
                    "the timeline covers {} output frames over the {MAX_OUTPUT_FRAMES} bound",
                    manifest.output_frames
                ),
                "output_frames",
                "retime or trim the film before encoding an animatic",
            ));
        }
        let encoder_info = discover_encoder(&profile.encoder).ok_or_else(|| {
            AnimaticError::at(
                crate::headless_encode::ENCODER_UNAVAILABLE,
                format!(
                    "encoder `{}` was not discovered in the external ffmpeg",
                    profile.encoder
                ),
                "profile.encoder",
                "discover the declared encoder in ffmpeg, or name an available one",
            )
        })?;
        let rasterizations_before = storyboard.rasterizations();
        let mut stills: BTreeMap<usize, Arc<Vec<u8>>> = BTreeMap::new();
        let mut decodes: u64 = 0;
        let mut cache_hits: u64 = 0;
        for range in &manifest.ranges {
            let (rgba, decoded_now) = self.decoded_still(
                storyboard,
                range.panel_index,
                profile.width,
                profile.height,
                ctx,
            )?;
            if decoded_now {
                decodes += 1;
            } else {
                cache_hits += 1;
            }
            stills.insert(range.panel_index, rgba);
        }
        let mut encoder = AnimaticEncoder::start(profile)?;
        let write_result = (|| -> Result<(), AnimaticError> {
            for output in 0..manifest.output_frames {
                ctx.check()?;
                hook(output);
                ctx.check()?;
                ctx.charge(1)?;
                let panel = manifest.panel_at_output(output)?;
                let rgba = stills.get(&panel).ok_or_else(|| {
                    AnimaticError::plain(
                        STILL_UNAVAILABLE,
                        format!("panel {panel} was not decoded for this encode"),
                    )
                })?;
                encoder.write_frame(rgba)?;
            }
            Ok(())
        })();
        if let Err(error) = write_result {
            encoder.abort();
            return Err(error);
        }
        let frames_encoded = encoder.frames_written();
        let movie = encoder.finish()?;
        let rasterizations_after = storyboard.rasterizations();
        let report = AnimaticReport {
            schema: ANIMATIC_REPORT_SCHEMA.to_string(),
            artifact_kind: ARTIFACT_KIND.to_string(),
            certifies_continuous_action: false,
            source_revision: manifest.source_revision.clone(),
            board_revision: manifest.board_revision.clone(),
            animatic_revision: manifest.animatic_revision.clone(),
            manifest_digest: manifest.manifest_digest.clone(),
            backend: profile.backend_name(&manifest.manifest_digest),
            profile: profile.clone(),
            encoder: Some(encoder_info),
            output_frames: manifest.output_frames,
            duration: manifest.duration,
            coverage: AnimaticCoverage {
                kind: "animatic_hold_timeline".to_string(),
                output_frames_covered: manifest.output_frames,
                total_output_frames: manifest.output_frames,
                distinct_source_stills: manifest.distinct_source_stills,
                held_frames: manifest
                    .output_frames
                    .saturating_sub(manifest.distinct_source_stills as u32),
                continuous_action_verified: false,
            },
            movie_digest: blake3::hash(&movie).to_hex().to_string(),
            movie_bytes: movie.len(),
            counters: AnimaticCounters {
                scene_renders: 0,
                still_decodes: decodes,
                decode_cache_hits: cache_hits,
                frames_encoded,
                rasterizations_before,
                rasterizations_after,
            },
            approves_take: false,
        };
        self.last_complete = Some(CompletedAnimatic {
            report: report.clone(),
            bytes: Arc::new(movie),
        });
        Ok(report)
    }

    /// A job backend over the current timeline and the
    /// board's materialized stills, for the SAI-159 ledger:
    /// submission binds manifest + profile, execution reuses
    /// stills and draws nothing, cancellation fences through
    /// the existing job contracts and never touches an
    /// earlier complete artifact.
    pub fn job_backend(
        &self,
        storyboard: &StoryboardSession,
        profile: &AnimaticProfile,
    ) -> Result<AnimaticBackend, AnimaticError> {
        let manifest = self.timeline()?.manifest.clone();
        let mut jpegs: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
        for range in &manifest.ranges {
            if storyboard.materialized(range.panel_index).is_none() {
                return Err(AnimaticError::at(
                    STILL_UNAVAILABLE,
                    format!(
                        "panel {} is not materialized in this board session",
                        range.panel_index
                    ),
                    "materialize",
                    "materialize every board panel before submitting the animatic job",
                ));
            }
            jpegs.insert(
                range.panel_index,
                storyboard.encoded_still_bytes(range.panel_index)?.to_vec(),
            );
        }
        let backend_name = profile.backend_name(&manifest.manifest_digest);
        Ok(AnimaticBackend {
            manifest,
            profile: profile.clone(),
            backend_name,
            jpegs,
            decoded: BTreeMap::new(),
            frame_hook: None,
        })
    }
}

/// [`crate::jobs::RenderBackend`] over one animatic
/// timeline: decodes the retained board JPEGs once, feeds
/// held frames to the external encoder in output order and
/// returns the complete movie bytes. The frame hook is the
/// embedder cancellation seam (shared token checks run
/// before every frame).
pub struct AnimaticBackend {
    manifest: AnimaticManifest,
    profile: AnimaticProfile,
    backend_name: String,
    jpegs: BTreeMap<usize, Vec<u8>>,
    decoded: BTreeMap<usize, Arc<Vec<u8>>>,
    frame_hook: Option<Box<dyn FnMut(u32) + Send>>,
}
impl AnimaticBackend {
    /// Attaches a per-frame hook run before each output
    /// frame is fed (after the cancellation check).
    pub fn with_frame_hook(mut self, hook: impl FnMut(u32) + Send + 'static) -> Self {
        self.frame_hook = Some(Box::new(hook));
        self
    }
    /// Backend name binding this manifest + profile.
    pub fn backend_name(&self) -> String {
        self.profile.backend_name(&self.manifest.manifest_digest)
    }
}
impl AnimaticBackend {
    fn render_animatic(
        &mut self,
        input: &JobInput,
        ctx: &OperationContext,
    ) -> Result<Vec<u8>, AnimaticError> {
        let declared_count = input.cinematic_fields().map(|clock| clock.count);
        if declared_count != Some(self.manifest.output_frames) {
            return Err(AnimaticError::at(
                crate::jobs::INVALID_INTENTION,
                match declared_count {
                    Some(count) => format!(
                        "job input declares {count} frames but the bound timeline covers {} output frames",
                        self.manifest.output_frames
                    ),
                    None => "job input is not a cinematic frame-count declaration".to_string(),
                },
                "input.count",
                "submit the intention built by animatic_intention for this timeline",
            ));
        }
        self.profile.validate()?;
        if self.profile.output_rate != self.manifest.output_rate {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC_PROFILE,
                "profile output rate does not match the bound timeline rate",
                "profile.output_rate",
                "rebuild the backend from matching manifest and profile",
            ));
        }
        for range in &self.manifest.ranges {
            if !self.decoded.contains_key(&range.panel_index) {
                ctx.check()?;
                let jpeg = self.jpegs.get(&range.panel_index).ok_or_else(|| {
                    AnimaticError::plain(
                        STILL_UNAVAILABLE,
                        format!(
                            "panel {} still was not retained for this backend",
                            range.panel_index
                        ),
                    )
                })?;
                let rgba = decode_still_rgba(jpeg, self.profile.width, self.profile.height)?;
                self.decoded.insert(range.panel_index, Arc::new(rgba));
            }
        }
        let mut encoder = AnimaticEncoder::start(&self.profile)?;
        let result = (|| -> Result<(), AnimaticError> {
            for output in 0..self.manifest.output_frames {
                ctx.check()?;
                if let Some(hook) = self.frame_hook.as_mut() {
                    hook(output);
                }
                ctx.check()?;
                ctx.charge(1)?;
                let panel = self.manifest.panel_at_output(output)?;
                let rgba = self.decoded.get(&panel).ok_or_else(|| {
                    AnimaticError::plain(
                        STILL_UNAVAILABLE,
                        format!("panel {panel} was not decoded for this backend"),
                    )
                })?;
                encoder.write_frame(rgba)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            encoder.abort();
            return Err(error);
        }
        encoder.finish()
    }
}
impl crate::jobs::RenderBackend for AnimaticBackend {
    fn name(&self) -> &str {
        &self.backend_name
    }
    fn render(
        &mut self,
        input: &JobInput,
        ctx: &OperationContext,
    ) -> Result<Vec<u8>, crate::jobs::JobError> {
        self.render_animatic(input, ctx)
            .map_err(crate::jobs::JobError::from)
    }
}

/// One retime edit named by internal edge, applied against
/// the live animatic revision inside one invocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeEdit {
    /// Internal boundary to move (`1..ranges.len()`).
    pub boundary: usize,
    /// New source frame of the boundary.
    pub frame: u32,
}

/// Bounded plan decoded from one animatic wire request:
/// gap policy, optional exact output rate, retime edges in
/// order and whether to undo the last edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimaticPlan {
    /// Gap policy the build applies.
    pub gap_policy: GapPolicy,
    /// Exact output rate; `None` reads the source rate.
    pub output_rate: Option<FrameRate>,
    /// Retime edges applied in order after the build.
    pub edges: Vec<EdgeEdit>,
    /// Undo the last retime after applying edges.
    pub undo_last: bool,
}

/// One `animatic` wire request: an editable rehearsal
/// document or an installed orrery plan wire (the same
/// source vocabulary as `storyboard`), plus the animatic
/// policy. Unknown fields refuse at deserialization.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimaticWireRequest {
    /// Editable rehearsal document, when named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<crate::modules::rehearsal::Rehearsal>,
    /// Installed orrery plan wire, when named instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orrery_plan: Option<crate::compare::OrreryPlanWire>,
    /// Measured subject actor (document form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Exact seed (document form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Maximum panels one page returns (default 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Continuation offset for the default selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    /// Declared look word (default `neutral`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    /// Revision the caller expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    /// Gap policy word (default `refuse`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_policy: Option<String>,
    /// Exact output rate; omitted reads the source rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_rate: Option<FrameRate>,
    /// Retime edges applied in order after the build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<EdgeEdit>,
    /// Undo the last retime after applying edges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_last: Option<bool>,
}
impl AnimaticWireRequest {
    /// Resolves the wire request into the native board
    /// request and animatic plan. Source resolution reuses
    /// the storyboard wire reader; no second expansion
    /// exists here.
    pub fn into_native(
        self,
    ) -> Result<(crate::storyboard::StoryboardRequest, AnimaticPlan), AnimaticError> {
        let gap_policy = match &self.gap_policy {
            Some(word) => GapPolicy::from_word(word)?,
            None => GapPolicy::Refuse,
        };
        if self.edges.len() > MAX_EDGE_EDITS {
            return Err(AnimaticError::at(
                INVALID_ANIMATIC,
                format!(
                    "the plan names {} retime edges over the {MAX_EDGE_EDITS} cap",
                    self.edges.len()
                ),
                "edges",
                format!("name at most {MAX_EDGE_EDITS} retime edges"),
            ));
        }
        let board_wire = crate::storyboard::StoryboardWireRequest {
            document: self.document,
            orrery_plan: self.orrery_plan,
            subject: self.subject,
            seed: self.seed,
            limit: self.limit,
            cursor: self.cursor,
            look: self.look,
            expected_revision: self.expected_revision,
            dialogue: None,
            operation: None,
            materialize: None,
            edits: Vec::new(),
            undo_last: None,
        };
        let (request, _) = board_wire.into_native()?;
        Ok((
            request,
            AnimaticPlan {
                gap_policy,
                output_rate: self.output_rate,
                edges: self.edges,
                undo_last: self.undo_last.unwrap_or(false),
            },
        ))
    }
}

/// Builds the timeline from the standing board under
/// `plan`, applies its retime edges in order (each against
/// the live animatic revision), then the optional undo.
/// The output rate defaults to the source rate.
pub fn prepare_animatic<'a>(
    session: &'a mut AnimaticSession,
    storyboard: &StoryboardSession,
    plan: &AnimaticPlan,
    source_rate: FrameRate,
) -> Result<&'a AnimaticManifest, AnimaticError> {
    let output_rate = plan.output_rate.unwrap_or(source_rate);
    session.build(storyboard, source_rate, output_rate, plan.gap_policy)?;
    for edge in &plan.edges {
        let revision = session.animatic_revision().expect("just built");
        session.move_edge(edge.boundary, edge.frame, &revision)?;
    }
    if plan.undo_last {
        let revision = session.animatic_revision().expect("just built");
        session.undo_edge(&revision)?;
    }
    session.manifest()
}
