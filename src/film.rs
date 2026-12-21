//! Assembly of shots over a shared world.
//!
//! A film declares its shots in output order. Each shot carries its interval
//! [start, end), its origin on the world clock and its camera. The camera
//! may change at a cut; the world does not restart: the subject follows the
//! world clock and only the camera changes per shot.
//!
//! Responsibilities (SAI-046), also sections of this module:
//!
//! - Document: [`Film`], [`Shot`], [`FilmRules`], [`FilmEvent`] — the
//!   declared v1 JSON surface and its validation. It measures nothing.
//! - Timeline: typed frame conversion ([`Shot`] conversions,
//!   [`Placement`], [`ClockValue`], `Film::locate_montage`) — pure clock
//!   arithmetic returning `None`/errors outside the take, never clamping.
//!   Primitive `u32` inputs remain only on adapter surfaces (`locate`,
//!   `query`, `parse_frame`) that delegate to the typed core.
//! - Observation: [`ShotMeasurement`], [`FrameQuery`], `CutSample` — what
//!   was measured in a frame, with no rule applied.
//! - Assessment: [`assess_assembly`] over synthetic
//!   [`AssemblyFrameObservation`]s, and cut continuity via
//!   `planner::assess_cut` — declared rules judging observations.
//! - Repair: [`FilmPatch`], [`ExpectedMeasures`], `Film::repair` — a
//!   search over evaluated evidence proposing the sole authorized
//!   property (`camera_end_cm`); eligibility ([`repair_evidence`]) and
//!   selection ([`select_repair_candidate`]) are pure decisions, and a
//!   proposal is never an approval (see `planner::Provenance`).
use crate::operation::{OperationContext, OperationError};
use crate::planner::evidence::{
    EvidenceKey, EvidenceWindows, ShotEvidence, SubjectDeclaration, SubjectFrameObservation,
    SubjectObservation, assess_shot_evidence, validate_subjects,
};
use crate::planner::{
    CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict, Diagnostic, Displacement,
    Measurement, Occlusion, Provenance, assess_cut, failure_at, measure_view,
};
use crate::scene::{Centimeter, Layout, View};
use glam::Vec3;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Read;
use std::ops::Deref;

/// Identifier of the film schema.
pub const SCHEMA: &str = "saiakera.film.v1";

/// The film cannot be read or does not meet the contract.
pub const INVALID_SCENE: &str = "invalid_scene";
/// The command arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The requested frame is outside the assembly.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// There is a gap between assembly shots.
pub const GAP_IN_TIMELINE: &str = "gap_in_timeline";
/// Two assembly shots overlap.
pub const OVERLAPPING_SHOTS: &str = "overlapping_shots";
/// A shot identifier is repeated.
pub const DUPLICATE_SHOT_ID: &str = "duplicate_shot_id";
/// A reference (subject or shot) does not exist in the film.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// A rule interval has no frames in the take.
pub const EMPTY_INTERVAL: &str = "empty_interval";
/// An event falls outside the take: assembly, world or declared shot.
pub const EVENT_OUT_OF_RANGE: &str = "event_out_of_range";
/// An event identifier is repeated.
pub const DUPLICATE_EVENT_ID: &str = "duplicate_event_id";
/// Stable subject of Puerto: the probe.
pub const PROBE_SUBJECT: &str = "probe";
/// The repair patch belongs to another film revision.
pub const STALE_REVISION: &str = "stale_revision";
/// The patch points at a shot different from the authorized-to-repair one.
pub const UNAUTHORIZED_SHOT: &str = "unauthorized_shot";
/// The patch camera end is not in the authorized list.
pub const END_NOT_ALLOWED: &str = "end_not_allowed";
/// The patch is not a readable repair patch or touches foreign fields.
pub const INVALID_PATCH: &str = "invalid_patch";
/// Sole repairable property of a shot: its camera. Neither the previous shot,
/// nor the clock (interval or world origin), nor the rules, events or continuity
/// rule can be touched by a patch.
pub const AUTHORIZED_PROPERTY: &str = "camera_end_cm";
/// The declared frame rate is zero or out of budget.
pub const INVALID_FRAME_RATE: &str = "invalid_frame_rate";
/// A range exceeds the frame budget before reserving resources.
pub const FRAME_BUDGET_EXCEEDED: &str = "frame_budget_exceeded";
/// Frame budget of the full assembly.
pub const MAX_FRAMES: u32 = 1_000_000;
/// Shot budget of the assembly.
pub const MAX_SHOTS: usize = 64;
/// Budget of each rational-rate component.
pub const MAX_RATE_COMPONENT: u32 = 1_000_000;
/// Byte cap of a film or patch document read from disk (SAI-048):
/// mirrors the CLI boundary's 16 MiB (SAI-039), so the library
/// loaders bound the same inputs the CLI already bounds. The excess
/// is rejected before parsing, with [`INPUT_TOO_LARGE`].
pub const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
/// Stable code: the input exceeds [`MAX_INPUT_BYTES`] and is rejected
/// before deserializing (same vocabulary as the CLI's `input_too_large`).
pub const INPUT_TOO_LARGE: &str = "input_too_large";
/// The declared per-shot time mapping (SAI-076) does not meet its
/// contract: segments must tile the shot's local frames, rates must
/// be bounded rationals, exact world positions must stay in range,
/// and the first segment must start at the shot's `world_origin`.
pub const INVALID_TIME_MAPPING: &str = "invalid_time_mapping";
/// Budget of time-mapping segments declared by one shot.
pub const MAX_TIME_MAPPING_SEGMENTS: usize = 128;
/// Budget of a time-rate denominator (world frames per montage frame).
pub const MAX_TIME_RATE_DENOMINATOR: u32 = 10_000;
/// Largest admitted |rate| of a time mapping, world frames per
/// montage frame: 8x fast-motion is the ceiling, zero is freeze.
pub const MAX_TIME_RATE_MAGNITUDE: i64 = 8;
/// Largest number of montage frames one clock-range query may
/// span (SAI-143): the reading is a cheap locator projection, not
/// a sweep, but a hostile or mistaken request must not grow an
/// unbounded response either, so oversized ranges are rejected
/// with [`FRAME_BUDGET_EXCEEDED`] before any frame is located.
pub const MAX_CLOCK_RANGE_FRAMES: u32 = 256;

fn default_subject() -> ActorId {
    ActorId::from(PROBE_SUBJECT)
}

fn default_min_displacement_px() -> f32 {
    CUT_DISPLACEMENT_THRESHOLD_PX
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

/// Greatest common divisor by Euclid, to reduce exact fractions.
fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// New identifier types per concept (SAI-043).
///
/// In v1 all were bare `String`: the type did not prevent delivering a film
/// identifier where a shot's was expected, nor a take's where an actor's was.
/// Each wrapper is transparent in serde (`#[serde(transparent)]` over `String`)
/// and in the JSON schema (delegates to `String`'s schema inline), so v1 documents
/// read and write byte-for-byte equally. Shape validation stays in
/// [`Film::validate`] / `takes::valid_take_id`: wrapping does not validate, it distinguishes.
/// `takes::valid_take_id`: envolver no valida, distingue.
macro_rules! id_newtype {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub String);
        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                String::json_schema(generator)
            }
        }
        impl $name {
            /// Builds the identifier from any text.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            /// The text of the identifier.
            pub fn as_str(&self) -> &str {
                &self.0
            }
            /// The text of the identifier, consuming the wrapper.
            pub fn into_string(self) -> String {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl Deref for $name {
            type Target = String;
            fn deref(&self) -> &String {
                &self.0
            }
        }
        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
        impl AsRef<String> for $name {
            fn as_ref(&self) -> &String {
                &self.0
            }
        }
        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_string())
            }
        }
        impl From<&String> for $name {
            fn from(value: &String) -> Self {
                Self(value.clone())
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }
        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }
        impl PartialEq<String> for $name {
            fn eq(&self, other: &String) -> bool {
                &self.0 == other
            }
        }
        impl PartialEq<&String> for $name {
            fn eq(&self, other: &&String) -> bool {
                &self.0 == *other
            }
        }
        impl PartialEq<$name> for String {
            fn eq(&self, other: &$name) -> bool {
                self == &other.0
            }
        }
        impl PartialEq<$name> for &str {
            fn eq(&self, other: &$name) -> bool {
                *self == other.0.as_str()
            }
        }
        impl PartialEq<$name> for &String {
            fn eq(&self, other: &$name) -> bool {
                *self == &other.0
            }
        }
    };
}

id_newtype!(
    FilmId,
    "Identifier of the film (v1 `film` field): names the whole assembly, not a shot nor a take."
);
id_newtype!(
    ActorId,
    "Identificador de actor: el sujeto estable al que miran reglas y eventos. En Puerto es `probe`; en `modulos`, la instancia objetivo."
);
id_newtype!(
    ShotId,
    "Identifier of an assembly shot (`id` field of each `Shot`): unique among a film's shots."
);
id_newtype!(
    EventId,
    "Identifier of a film event (`id` field of `FilmEvent`): unique among declared events."
);
id_newtype!(
    TakeId,
    "Identifier of a store take (SAI-008): Blake3 of the content, 64 lowercase hex; names an immutable file of `takes`, not a shot."
);

/// Frame position on a concrete clock (SAI-043).
///
/// In v1 the three clocks were bare interchangeable `u32` by mistake: the
/// assembly (output) frame, the world (shared action) one and the local (inside
/// the shot) one are now distinguished by type. Transparent in serde over `u32`
/// and in the inline JSON schema, like the identifiers.
macro_rules! frame_newtype {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone,
            Copy,
            Debug,
            Default,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u32);
        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                u32::json_schema(generator)
            }
        }
        impl $name {
            /// The integer index of the frame on its clock.
            pub fn get(self) -> u32 {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
        impl From<u32> for $name {
            fn from(frame: u32) -> Self {
                Self(frame)
            }
        }
        impl From<u16> for $name {
            fn from(frame: u16) -> Self {
                Self(u32::from(frame))
            }
        }
        impl From<$name> for u32 {
            fn from(frame: $name) -> Self {
                frame.0
            }
        }
    };
}

frame_newtype!(
    MontageFrame,
    "Frame of the output assembly (global screen clock): the index counted by a shot's `frame`, `start` and `end`."
);
frame_newtype!(
    WorldFrame,
    "Frame of the world clock (global action clock): the index `world_origin` hangs from and what the action shows without restarting at cuts."
);
frame_newtype!(
    LocalFrame,
    "Frame inside the shot (local clock): 0 at the shot's first frame and `len - 1` at the last; it is what moves that shot's camera."
);

/// Exact rational time rate of a mapping segment, in world frames
/// per montage frame (SAI-076).
///
/// The sign carries the direction of reading: `1`, `1/4` (slow) and
/// `4` (fast) read stored world movement forward, `0` freezes it and
/// a negative rate reads it backwards. Reverse reading never
/// re-integrates anything: it only addresses stored world samples in
/// descending order, so random access stays a pure function of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimeRate {
    /// Signed numerator of the rate (world frames).
    pub numerator: i64,
    /// Denominator of the rate (montage frames), never zero.
    pub denominator: u32,
}
impl TimeRate {
    /// Normal reading: one world frame per montage frame.
    pub const IDENTITY: Self = Self {
        numerator: 1,
        denominator: 1,
    };
    /// Frozen reading: the world position does not advance.
    pub const ZERO: Self = Self {
        numerator: 0,
        denominator: 1,
    };
    /// The rate as an exact `(numerator, denominator)` pair.
    pub fn parts(self) -> (i128, i128) {
        (i128::from(self.numerator), i128::from(self.denominator))
    }
}

/// How an exact world position becomes the sampled world frame a
/// montage frame shows (SAI-076). The mapping declares it; nothing
/// samples implicitly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    /// The stored frame containing the exact position: `floor`.
    #[default]
    Hold,
    /// The nearest stored frame: `floor(exact + 1/2)` (halves up).
    Nearest,
    /// The exact fractional position is kept and handed to whoever
    /// reads stored movement (linear interpolation between stored
    /// samples); the sampled frame itself is the `Hold` frame.
    Linear,
}

/// One constant-rate segment of a shot's time mapping (SAI-076).
///
/// Segment bounds are *local* frames of the shot (`0` at its first
/// montage frame), never montage frames: the mapping is declared
/// inside the shot, and only the shot's conversion to the montage
/// clock may speak of montage positions. The exact world position
/// at local frame `L` of the segment is
/// `world_at_start + (L - local_start) * rate`, kept as an exact
/// rational so slow motion at a rational frame rate never passes
/// through a float.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimeSegment {
    /// First local frame of the segment (included).
    pub local_start: u32,
    /// First local frame after the segment (excluded).
    pub local_end: u32,
    /// World frames read per montage frame, signed.
    pub rate: TimeRate,
    /// Exact world frame at `local_start`. The first segment of a
    /// shot must declare the shot's `world_origin`: the origin stays
    /// the single offset authority a mapping generalizes.
    pub world_at_start: i64,
}

/// Per-shot mapping between montage (local) time and world time
/// (SAI-076): rate, offset and freeze/slow/reverse/repeat segments
/// over the shot's local frames, with explicit interpolation and
/// range semantics. No second timeline is created: montage frames
/// still tile the assembly and world frames still name instants of
/// the one world clock; the mapping only says which world position
/// each local frame reads.
///
/// Range semantics: no clamping, no extrapolation. A local frame
/// outside the tiled segments, or an exact position outside
/// `[0, u32::MAX]`, resolves to `None`; a *validated* film therefore
/// resolves every frame of the shot. Within a segment the rate is
/// constant, hence monotonic (non-decreasing, frozen, or
/// non-increasing when reversed); across segments the position may
/// jump, repeat an earlier world interval or go backwards, and
/// every such boundary is classified by
/// [`ShotTimeMapping::discontinuities`] instead of being rejected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShotTimeMapping {
    /// How exact positions become sampled world frames.
    #[serde(default)]
    pub interpolation: Interpolation,
    /// Segments tiling `[0, frame_count)` of the shot, in order.
    pub segments: Vec<TimeSegment>,
}

/// Exact world position in frame units, as a reduced fraction
/// `numerator / denominator` (SAI-076). With a `Linear` mapping this
/// is the position a reader of stored movement interpolates at;
/// with `Hold`/`Nearest` only its sampled frame is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ExactWorldPosition {
    /// Signed numerator in world frames.
    pub numerator: i128,
    /// Positive denominator (montage-frame units of the rate).
    pub denominator: u32,
}
impl ExactWorldPosition {
    /// The exact position of an integer world frame.
    pub fn from_world(frame: WorldFrame) -> Self {
        Self {
            numerator: i128::from(frame.get()),
            denominator: 1,
        }
    }
    /// Value in world frames as a float, for surfaces that consume
    /// positions geometrically; never to decide ranges.
    pub fn to_f64(self) -> f64 {
        self.numerator as f64 / f64::from(self.denominator.max(1))
    }
    /// Sampled world frame under `interpolation`, if the position
    /// is inside `[0, u32::MAX]`: `Hold`/`Linear` floor it,
    /// `Nearest` rounds halves up. Never clamps.
    pub fn sampled(self, interpolation: Interpolation) -> Option<WorldFrame> {
        if self.numerator < 0 {
            return None;
        }
        let den = i128::from(self.denominator.max(1));
        let frame = match interpolation {
            Interpolation::Hold | Interpolation::Linear => floor_div(self.numerator, den),
            Interpolation::Nearest => floor_div(2 * self.numerator + den, 2 * den),
        };
        u32::try_from(frame).ok().map(WorldFrame)
    }
}

fn floor_div(a: i128, b: i128) -> i128 {
    let q = a / b;
    if a % b != 0 && (a < 0) != (b < 0) {
        q - 1
    } else {
        q
    }
}

fn ceil_div(a: i128, b: i128) -> i128 {
    // b > 0 at every call site.
    -floor_div(-a, b)
}

fn gcd_i128(mut a: i128, mut b: i128) -> i128 {
    a = a.abs();
    b = b.abs();
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    if a == 0 { 1 } else { a }
}

/// Why a segment boundary is not a plain continuation (SAI-076).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MappingDiscontinuityKind {
    /// The segment re-reads a world interval an earlier segment of
    /// the same shot already read (takes precedence over jumps).
    Repeat,
    /// The segment starts ahead of where the previous one ended.
    ForwardJump,
    /// The segment starts behind where the previous one ended,
    /// without overlapping any earlier interval.
    BackwardJump,
}

/// A classified discontinuity at a segment boundary (SAI-076,
/// acceptance 3): declared by the segment's own `world_at_start`,
/// reported in the manifest, never an automatic error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct MappingDiscontinuity {
    /// Local frame where the discontinuous segment starts.
    pub local_frame: u32,
    /// Classification of the boundary.
    pub kind: MappingDiscontinuityKind,
    /// Exact world position the previous segment ended at
    /// (its `local_end`, exclusive sentinel).
    pub from_world: ExactWorldPosition,
    /// Exact world position the new segment starts at.
    pub to_world: ExactWorldPosition,
}

impl ShotTimeMapping {
    /// Segment containing a local frame, if any.
    fn segment_at(&self, local: LocalFrame) -> Option<&TimeSegment> {
        self.segments
            .iter()
            .find(|s| local.get() >= s.local_start && local.get() < s.local_end)
    }

    /// Exact world position read at a local frame: the segment's
    /// constant-rate integration from its declared start. `None`
    /// outside every segment (no extrapolation); for an unvalidated
    /// mapping the exact position may still be negative, which is
    /// reported as such here and refused only when sampled.
    pub fn exact_at(&self, local: LocalFrame) -> Option<ExactWorldPosition> {
        let segment = self.segment_at(local)?;
        let (p, q) = segment.rate.parts();
        let num = i128::from(segment.world_at_start) * q
            + i128::from(local.get() - segment.local_start) * p;
        let den = u32::try_from(q).unwrap_or(u32::MAX);
        let g = gcd_i128(num, i128::from(den));
        Some(ExactWorldPosition {
            numerator: num / g,
            denominator: (i128::from(den) / g) as u32,
        })
    }

    /// World frame a local frame shows: the exact position sampled
    /// under the declared interpolation. `None` outside the shot or
    /// outside the world range; never clamps.
    pub fn sampled_at(&self, local: LocalFrame) -> Option<WorldFrame> {
        self.exact_at(local)?.sampled(self.interpolation)
    }

    /// First local frame (in montage order) whose sampled world
    /// frame is `world`, if any: the inverse reading. Freeze and
    /// slow motion are many-to-one, so the inverse is defined as
    /// the earliest occurrence; a world frame skipped by a jump or
    /// by sampling resolves to `None`, never to a neighbour.
    pub fn local_of_world(&self, world: WorldFrame) -> Option<LocalFrame> {
        for segment in &self.segments {
            if let Some(local) = segment_local_of_world(segment, self.interpolation, world) {
                return Some(local);
            }
        }
        None
    }

    /// Sampled world interval `[min, max + 1)` the mapping reads:
    /// extremes of a constant-rate segment are at its ends, so two
    /// samples per segment decide it. For the identity mapping this
    /// is exactly the legacy `[world_origin, world_origin + len)`.
    pub fn world_interval(&self) -> Option<FrameInterval> {
        let mut lo: Option<u32> = None;
        let mut hi: Option<u32> = None;
        for segment in &self.segments {
            for local in [segment.local_start, segment.local_end.saturating_sub(1)] {
                if segment.local_start >= segment.local_end || local < segment.local_start {
                    continue;
                }
                let Some(frame) = self.sampled_at(LocalFrame(local)) else {
                    continue;
                };
                lo = Some(lo.map_or(frame.get(), |v: u32| v.min(frame.get())));
                hi = Some(hi.map_or(frame.get(), |v: u32| v.max(frame.get())));
            }
        }
        let (lo, hi) = (lo?, hi?);
        Some(FrameInterval {
            start: lo,
            end: hi.saturating_add(1),
        })
    }

    /// Classified boundaries between consecutive segments (the
    /// continuous ones are omitted): a boundary is a `Repeat` when
    /// the new segment's exact world interval overlaps any earlier
    /// segment's, else a forward/backward jump against the previous
    /// segment's end position.
    pub fn discontinuities(&self) -> Vec<MappingDiscontinuity> {
        let mut result = Vec::new();
        let mut earlier: Vec<(ExactWorldPosition, ExactWorldPosition)> = Vec::new();
        for (index, segment) in self.segments.iter().enumerate() {
            let (p, q) = segment.rate.parts();
            let start = ExactWorldPosition {
                numerator: i128::from(segment.world_at_start),
                denominator: 1,
            };
            let end_num = i128::from(segment.world_at_start) * q
                + i128::from(segment.local_end - segment.local_start) * p;
            let end = ExactWorldPosition {
                numerator: end_num,
                denominator: u32::try_from(q).unwrap_or(u32::MAX),
            };
            let (lo, hi) = if end_num < start.numerator * q {
                (end, start)
            } else {
                (start, end)
            };
            if index > 0 {
                let previous = &self.segments[index - 1];
                let (pp, pq) = previous.rate.parts();
                let prev_end = ExactWorldPosition {
                    numerator: i128::from(previous.world_at_start) * pq
                        + i128::from(previous.local_end - previous.local_start) * pp,
                    denominator: u32::try_from(pq).unwrap_or(u32::MAX),
                };
                // Read sets are half-open [lo, hi) over exact positions
                // (the `end` sentinel belongs to the next segment), with
                // a zero-rate segment reading the single point lo == hi.
                let cmp_exact = |a: ExactWorldPosition, b: ExactWorldPosition| {
                    (a.numerator * i128::from(b.denominator))
                        .cmp(&(b.numerator * i128::from(a.denominator)))
                };
                let repeats = earlier.iter().any(|&(elo, ehi)| {
                    use std::cmp::Ordering::{Equal, Less};
                    let a_point = cmp_exact(lo, hi) == Equal;
                    let b_point = cmp_exact(elo, ehi) == Equal;
                    if a_point && b_point {
                        cmp_exact(lo, elo) == Equal
                    } else if a_point {
                        cmp_exact(lo, elo) != Less && cmp_exact(lo, ehi) == Less
                    } else if b_point {
                        cmp_exact(elo, lo) != Less && cmp_exact(elo, hi) == Less
                    } else {
                        cmp_exact(lo, ehi) == Less && cmp_exact(elo, hi) == Less
                    }
                });
                // A position-continuous boundary is no discontinuity,
                // even when the next segment re-reads earlier world
                // (a freeze releasing into motion, a reverse reading
                // back over just-read frames): only a boundary that
                // jumps in position can be a repeat or a jump.
                let continuous =
                    start.numerator * i128::from(prev_end.denominator) == prev_end.numerator;
                let kind = if continuous {
                    None
                } else if repeats {
                    Some(MappingDiscontinuityKind::Repeat)
                } else if start.numerator * i128::from(prev_end.denominator) > prev_end.numerator {
                    Some(MappingDiscontinuityKind::ForwardJump)
                } else if start.numerator * i128::from(prev_end.denominator) < prev_end.numerator {
                    Some(MappingDiscontinuityKind::BackwardJump)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    result.push(MappingDiscontinuity {
                        local_frame: segment.local_start,
                        kind,
                        from_world: prev_end,
                        to_world: start,
                    });
                }
            }
            earlier.push((lo, hi));
        }
        result
    }

    /// Validates the mapping for a shot of `frame_count` frames
    /// whose single offset authority is `world_origin` (SAI-076):
    /// segments tile `[0, frame_count)`, rates are bounded
    /// rationals, every exact endpoint (starts and exclusive ends,
    /// which bound each constant-rate segment) stays inside
    /// `[0, u32::MAX]`, and the first segment starts at the origin.
    /// Failures carry [`INVALID_TIME_MAPPING`] with the shot path.
    pub fn validate(
        &self,
        frame_count: u32,
        world_origin: u32,
        path: &str,
    ) -> Result<(), FilmError> {
        let fail =
            |detail: String| FilmError::new(INVALID_TIME_MAPPING, format!("{path}: {detail}"));
        if self.segments.is_empty() || self.segments.len() > MAX_TIME_MAPPING_SEGMENTS {
            return Err(fail(format!(
                "a shot declares between 1 and {MAX_TIME_MAPPING_SEGMENTS} time-mapping segments"
            )));
        }
        let mut expected = 0u32;
        for (index, segment) in self.segments.iter().enumerate() {
            let seg_path = format!("{path}.segments[{index}]");
            if segment.local_start != expected || segment.local_end <= segment.local_start {
                return Err(fail(format!(
                    "{seg_path}: segments must tile the shot's local frames [0, {frame_count}) without gaps or overlaps (expected start {expected}, got [{}, {}))",
                    segment.local_start, segment.local_end
                )));
            }
            expected = segment.local_end;
            let rate = segment.rate;
            if rate.denominator == 0 || rate.denominator > MAX_TIME_RATE_DENOMINATOR {
                return Err(fail(format!(
                    "{seg_path}.rate.denominator: {} is outside 1..={MAX_TIME_RATE_DENOMINATOR}",
                    rate.denominator
                )));
            }
            if rate.numerator.abs() > MAX_TIME_RATE_MAGNITUDE * i64::from(rate.denominator) {
                return Err(fail(format!(
                    "{seg_path}.rate: {} / {} exceeds the |rate| <= {MAX_TIME_RATE_MAGNITUDE} bound",
                    rate.numerator, rate.denominator
                )));
            }
            let max_world = i128::from(u32::MAX);
            if !(0..=max_world).contains(&i128::from(segment.world_at_start)) {
                return Err(fail(format!(
                    "{seg_path}.world_at_start: {} is outside the world clock range",
                    segment.world_at_start
                )));
            }
            let (p, q) = rate.parts();
            let end_num = i128::from(segment.world_at_start) * q
                + i128::from(segment.local_end - segment.local_start) * p;
            if end_num < 0 || end_num > max_world * q {
                return Err(fail(format!(
                    "{seg_path}: the segment's exact world range leaves [0, {}] (reverse reading never clamps)",
                    u32::MAX
                )));
            }
        }
        if expected != frame_count {
            return Err(fail(format!(
                "segments end at local frame {expected}, but the shot has {frame_count} frames"
            )));
        }
        if i128::from(self.segments[0].world_at_start) != i128::from(world_origin) {
            return Err(fail(format!(
                "the first segment starts at world {}, but the shot's world_origin is {world_origin}: the origin is the single offset authority the mapping generalizes",
                self.segments[0].world_at_start
            )));
        }
        Ok(())
    }
}

/// Smallest local frame of `segment` sampling to `world`, solved on
/// the exact rational position (no scan): sampling `world` means
/// the segment numerator `C + k*p` (over the rate denominator `q`)
/// lies in `[A, B)`, with `A`/`B` per interpolation.
fn segment_local_of_world(
    segment: &TimeSegment,
    interpolation: Interpolation,
    world: WorldFrame,
) -> Option<LocalFrame> {
    let (p, q) = segment.rate.parts();
    let y = i128::from(world.get());
    let (a, b) = match interpolation {
        Interpolation::Hold | Interpolation::Linear => (y * q, (y + 1) * q),
        Interpolation::Nearest => (ceil_div((2 * y - 1) * q, 2), ceil_div((2 * y + 1) * q, 2)),
    };
    let c = i128::from(segment.world_at_start) * q;
    let k: i128 = if p == 0 {
        if a <= c && c < b {
            0
        } else {
            return None;
        }
    } else if p > 0 {
        ceil_div(a - c, p).max(0)
    } else {
        // Numerator decreases: first k that drops below B.
        ceil_div(c - (b - 1), -p).max(0)
    };
    let num = c + k * p;
    let local = i128::from(segment.local_start) + k;
    if num < a
        || num >= b
        || local < i128::from(segment.local_start)
        || local >= i128::from(segment.local_end)
    {
        return None;
    }
    u32::try_from(local).ok().map(LocalFrame)
}

/// Half-open interval `[start, end)` of frames on a clock: `end` is the first
/// frame outside the interval, as in `Shot.start`/`Shot.end` and in `FilmRules` windows.
/// `Shot.start`/`Shot.end` y en las ventanas de `FilmRules`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameInterval {
    /// First frame inside the interval (included).
    pub start: u32,
    /// First frame outside the interval (excluded).
    pub end: u32,
}
impl FrameInterval {
    /// Frames of the interval: `end - start` (0 if empty).
    pub fn len(self) -> u32 {
        self.end.saturating_sub(self.start)
    }
    /// Whether the interval contains no frame.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
    /// Whether `frame` falls inside: `start <= frame < end`.
    pub fn contains(self, frame: u32) -> bool {
        frame >= self.start && frame < self.end
    }
    /// Whether a montage frame falls inside: the typed reading of
    /// [`FrameInterval::contains`] for assembly intervals.
    pub fn contains_montage(self, frame: MontageFrame) -> bool {
        self.contains(frame.get())
    }
    /// Whether a world frame falls inside: the typed reading of
    /// [`FrameInterval::contains`] for world intervals.
    pub fn contains_world(self, frame: WorldFrame) -> bool {
        self.contains(frame.get())
    }
}

/// Exact rational frame rate, in frames per second.
///
/// It is the new clock surface: `24000/1001` is stored and read without going
/// through an integer nor a float. V1's whole `fps` still declares the whole
/// approximation for surfaces still consuming it (`guide`, the scene view); when
/// `frame_rate` is present, it rules in all assembly times.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}
impl FrameRate {
    /// Exact seconds occupied by `frame` frames at this rate, reduced to a fraction.
    /// No floats: the product fits in `u128` for every `u64` frame and in-budget components.
    /// para todo fotograma `u64` y componentes dentro de presupuesto.
    pub fn time_at(self, frame: u64) -> TimeFraction {
        let num = u128::from(self.denominator) * u128::from(frame);
        let den = u64::from(self.numerator.max(1));
        let g = gcd(num, u128::from(den));
        let g = if g == 0 { 1 } else { g };
        TimeFraction {
            numerator: num / g,
            denominator: (u128::from(den) / g) as u64,
        }
    }
}

/// Exact instant in seconds, as a reduced fraction `numerator / denominator`.
/// The start of frame `n` is `n` times the period: at `24000/1001`, frame 24000
/// starts at `1001/1` seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TimeFraction {
    pub numerator: u128,
    pub denominator: u64,
}
impl TimeFraction {
    /// Value in seconds as float, for the inherited v1 field and to feed the view;
    /// never to check times.
    pub fn to_f64(self) -> f64 {
        self.numerator as f64 / self.denominator.max(1) as f64
    }
}

/// Film error with stable client code.
#[derive(Debug, Clone)]
pub struct FilmError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl FilmError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for FilmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for FilmError {}

/// A shared-operation abort (SAI-048) surfaces with its own stable
/// code (`operation_cancelled` / `operation_budget_exceeded`), never
/// as a verdict: whoever receives it has no report from the sweep.
impl From<OperationError> for FilmError {
    fn from(e: OperationError) -> Self {
        Self::new(e.code, e.message)
    }
}
impl Serialize for FilmError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

/// A film: shots in order over a shared world.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Film {
    pub version: u8,
    /// Identifier of the film.
    pub film: FilmId,
    /// Frames per second of the assembly, v1 surface.
    ///
    /// Current inputs declare it whole and stay valid as is. An input with
    /// `frame_rate` may omit it (worth 0 and not serialized) or declare the whole
    /// approximation v1 surfaces (`guide`, view) still consume; in that case the
    /// rational rate rules over assembly times.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fps: u16,
    /// Exact rational frame rate, if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<FrameRate>,
    /// Shots of the assembly, in output order.
    pub shots: Vec<Shot>,
    /// Stable subject of rules and events. In Puerto, the probe.
    #[serde(default = "default_subject")]
    pub subject: ActorId,
    /// Puerto visibility rules over the assembly, if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<FilmRules>,
    /// Events anchored to an identified clock, if declared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<FilmEvent>,
    /// Preservation of movement sense across cuts, if requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity: Option<ContinuityRule>,
}

/// Clock a rule or event belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Clock {
    /// Time of the action in the world. Moving a cut does not shift the instant.
    World,
    /// Frame of the output assembly. Moving a cut does shift it in the world.
    Montage,
}
impl Clock {
    /// The value of this clock at a located frame, still typed by clock:
    /// the declared clock is not lost by collapsing both into a bare
    /// `u32` (SAI-046). The primitive reading is
    /// [`ClockValue::get`], taken only at assessment boundaries.
    pub fn value(self, montage: MontageFrame, world: WorldFrame) -> ClockValue {
        match self {
            Clock::World => ClockValue::World(world),
            Clock::Montage => ClockValue::Montage(montage),
        }
    }
}

/// A frame position together with the clock it belongs to (SAI-046).
///
/// Rules and events declare a [`Clock`]; evaluating them resolves the
/// position through that clock without erasing which clock it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockValue {
    Montage(MontageFrame),
    World(WorldFrame),
}
impl ClockValue {
    /// Clock this value belongs to.
    pub fn clock(self) -> Clock {
        match self {
            ClockValue::Montage(_) => Clock::Montage,
            ClockValue::World(_) => Clock::World,
        }
    }
    /// Primitive position on its clock, for the leaf rule that compares
    /// against declared windows on the same clock.
    pub fn get(self) -> u32 {
        match self {
            ClockValue::Montage(frame) => frame.get(),
            ClockValue::World(frame) => frame.get(),
        }
    }
    /// The same position as a montage frame, if this value is montage.
    pub fn montage(self) -> Option<MontageFrame> {
        match self {
            ClockValue::Montage(frame) => Some(frame),
            ClockValue::World(_) => None,
        }
    }
    /// The same position as a world frame, if this value is world.
    pub fn world(self) -> Option<WorldFrame> {
        match self {
            ClockValue::World(frame) => Some(frame),
            ClockValue::Montage(_) => None,
        }
    }
}

/// Puerto visibility rules over the full assembly.
///
/// The hidden window is `[0, keep_hidden_until)` and the reveal one,
/// `[show_from, ...)`, both on the declared clock. The aesthetic note, if any,
/// is kept in the report and does not alter the geometric verdict.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilmRules {
    /// Clock windows are expressed on.
    pub clock: Clock,
    /// Exclusive end of the hidden window, on the declared clock.
    pub keep_hidden_until: u32,
    /// Maximum tolerated visibility in the hidden window, as a percentage.
    pub max_visible_before_pct: u8,
    /// First frame of the reveal, on the declared clock.
    pub show_from: u32,
    /// Minimum required visibility in the reveal, as a percentage.
    pub min_visible_pct: u8,
    /// Minimum screen occupation in the reveal, as a percentage.
    pub min_screen_pct: u8,
    /// Free aesthetic note: does not change the geometric verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
impl FilmRules {
    /// Rules are the declared constraint; the verdict over them is
    /// [`FilmVerdict`]'s, not the rules'.
    pub fn provenance(&self) -> Provenance {
        Provenance::Declared
    }
}

/// Preservation of movement direction across cuts.
///
/// The sense is checked comparing neighboring shots' internal displacements:
/// the cut's framing jump does not count. Only required if `preserve_direction`
/// is true; otherwise the report measures the sense but allows the same cut,
/// without judging whether an intentional jump is artistic.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContinuityRule {
    /// Whether keeping movement sense across cuts is requested.
    pub preserve_direction: bool,
    /// Minimum checkable displacement, in frame pixels.
    #[serde(default = "default_min_displacement_px")]
    pub min_displacement_px: f32,
}

/// Event bound to an identified clock and a stable subject.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilmEvent {
    /// Unique identifier of the event.
    pub id: EventId,
    /// Clock the instant belongs to.
    pub clock: Clock,
    /// Instant on the declared clock: world or assembly frame.
    pub at: u32,
    /// Stable subject it refers to; must be the film's.
    pub subject: ActorId,
    /// Shot the event is bound to, if declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<ShotId>,
    /// Free aesthetic note: does not change the geometric verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A shot of the assembly.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    /// Unique identifier of the shot.
    pub id: ShotId,
    /// First frame of the shot in the assembly.
    pub start: u32,
    /// Last frame of the shot in the assembly, exclusive.
    pub end: u32,
    /// World frame where the shot starts.
    pub world_origin: u32,
    /// Final travel of the shot's camera, in centimeters.
    pub camera_end_cm: u16,
    /// Subjects this shot declares (SAI-077): actor groups
    /// measured per shot with their applicable constraints.
    /// Optional and legacy-compatible: documents without the
    /// field declare no subjects and keep the legacy
    /// single-subject assessment unchanged; the field is
    /// omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<SubjectDeclaration>,
    /// Optional per-shot time mapping (SAI-076) generalizing
    /// `world_origin`: which world position each local frame reads
    /// (normal, slow, freeze, reverse, repeat). Absent, the shot
    /// reads the legacy identity `world_origin + local`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_mapping: Option<ShotTimeMapping>,
}

impl Shot {
    /// Frames of the shot: `end - start` in the assembly.
    pub fn frame_count(&self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    /// Interval of the shot on the assembly clock, `[start, end)`.
    pub fn montage_interval(&self) -> FrameInterval {
        FrameInterval {
            start: self.start,
            end: self.end,
        }
    }

    /// Interval of the shot on the world clock.
    ///
    /// Without a time mapping this is the legacy
    /// `[world_origin, world_origin + frame_count)`. With one, it is
    /// the sampled interval `[min, max + 1)` the mapping actually
    /// reads (a reverse segment contributes its descending range;
    /// for the identity mapping both readings coincide exactly).
    pub fn world_interval(&self) -> FrameInterval {
        if let Some(mapping) = &self.time_mapping
            && let Some(interval) = mapping.world_interval()
        {
            return interval;
        }
        FrameInterval {
            start: self.world_origin,
            end: self.world_origin.saturating_add(self.frame_count()),
        }
    }

    /// The shot's declared time mapping, if any (SAI-076).
    pub fn time_mapping(&self) -> Option<&ShotTimeMapping> {
        self.time_mapping.as_ref()
    }

    /// Exact world position a local frame reads: under a mapping,
    /// its exact rational position (the `Linear` reading surface);
    /// without one, the legacy integer `world_origin + local`.
    /// `None` outside the shot; never clamps.
    pub fn exact_world_of_local(&self, local: LocalFrame) -> Option<ExactWorldPosition> {
        if let Some(mapping) = &self.time_mapping {
            return mapping.exact_at(local);
        }
        self.world_of_local(local)
            .map(ExactWorldPosition::from_world)
    }

    /// Classified discontinuities of the shot's time mapping
    /// (SAI-076): empty without a mapping.
    pub fn mapping_discontinuities(&self) -> Vec<MappingDiscontinuity> {
        self.time_mapping
            .as_ref()
            .map_or_else(Vec::new, ShotTimeMapping::discontinuities)
    }

    /// Whether an assembly frame belongs to this shot.
    pub fn contains_montage(&self, frame: MontageFrame) -> bool {
        self.montage_interval().contains(frame.get())
    }

    /// Local frame of an assembly frame of the shot, if it falls inside
    /// `[start, end)`: the inverse shifts by `start`.
    pub fn local_of_montage(&self, frame: MontageFrame) -> Option<LocalFrame> {
        self.contains_montage(frame)
            .then(|| LocalFrame(frame.get() - self.start))
    }

    /// Assembly frame of a local frame of the shot, if `< frame_count`: the inverse
    /// of [`Shot::local_of_montage`].
    pub fn montage_of_local(&self, local: LocalFrame) -> Option<MontageFrame> {
        (local.get() < self.frame_count()).then(|| MontageFrame(self.start + local.get()))
    }

    /// World frame of a local frame of the shot, if `< frame_count`.
    ///
    /// Without a time mapping this is the legacy shift by
    /// `world_origin`. With one, it is the mapping's sampled world
    /// frame (slow/freeze/reverse/repeat reading of stored world
    /// movement). `None` outside the shot; never clamps.
    pub fn world_of_local(&self, local: LocalFrame) -> Option<WorldFrame> {
        if let Some(mapping) = &self.time_mapping {
            return mapping.sampled_at(local);
        }
        (local.get() < self.frame_count()).then(|| WorldFrame(self.world_origin + local.get()))
    }

    /// Local frame of a world frame of the shot, if it is read.
    ///
    /// Legacy: the shift against `world_interval`. Under a time
    /// mapping: the earliest local frame sampling to `world` (see
    /// [`ShotTimeMapping::local_of_world`]); world frames skipped
    /// by a jump resolve to `None`.
    pub fn local_of_world(&self, world: WorldFrame) -> Option<LocalFrame> {
        if let Some(mapping) = &self.time_mapping {
            return mapping.local_of_world(world);
        }
        self.world_interval()
            .contains(world.get())
            .then(|| LocalFrame(world.get() - self.world_origin))
    }

    /// Assembly frame of a world frame of the shot, if it falls in its world interval:
    /// composes the two previous ones.
    pub fn montage_of_world(&self, world: WorldFrame) -> Option<MontageFrame> {
        self.local_of_world(world)
            .and_then(|local| self.montage_of_local(local))
    }

    /// World frame of an assembly frame of the shot, if it falls in
    /// `[start, end)`: composes `local_of_montage` with `world_of_local`.
    pub fn world_of_montage(&self, frame: MontageFrame) -> Option<WorldFrame> {
        self.local_of_montage(frame)
            .and_then(|local| self.world_of_local(local))
    }

    /// Final travel of the camera in world meters: the cm→m conversion of
    /// [`Centimeter::to_meters`] over the field declared in centimeters. Library surface:
    /// the binary still declares and compares v1's whole cm integer.
    /// binario sigue declarando y comparando el entero en cm de v1.
    #[allow(dead_code)]
    pub fn camera_end_m(&self) -> f32 {
        Centimeter::from(self.camera_end_cm).to_meters()
    }
}

/// Position in space.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
impl From<Vec3> for Point {
    fn from(v: Vec3) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

/// Geometric measure of the subject in an assembly frame.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ShotMeasurement {
    /// Subject pixels inside the frame.
    pub isolated_px: u32,
    /// Subject pixels that are seen.
    pub visible_px: u32,
    /// Whether the subject touches the framing edge.
    pub clipped: bool,
    /// Geometric state of the subject in the frame.
    pub diagnostic: Diagnostic,
    /// What covers the subject in the frame, if anything covers it.
    pub occlusion: Option<Occlusion>,
}
impl ShotMeasurement {
    /// A shot measurement is observed evidence: no rule has judged it yet.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
    /// Visible share of the subject, as in `Measurement::pct`.
    pub fn pct(&self) -> Option<f64> {
        (self.isolated_px > 0).then(|| 100.0 * self.visible_px as f64 / self.isolated_px as f64)
    }
}
impl From<Measurement> for ShotMeasurement {
    fn from(m: Measurement) -> Self {
        Self {
            isolated_px: m.isolated_px,
            visible_px: m.visible_px,
            clipped: m.clipped,
            diagnostic: m.diagnostic,
            occlusion: m.occlusion,
        }
    }
}

/// Query of an assembly frame.
#[derive(Clone, Debug, Serialize)]
pub struct FrameQuery {
    /// Identifier of the query schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Frames per second of the assembly, v1 surface.
    pub fps: u16,
    /// Effective rational rate of the assembly.
    pub frame_rate: FrameRate,
    /// Shot the frame belongs to.
    pub shot: ShotId,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
    /// Exact start instant of the frame in the assembly.
    pub montage_time: TimeFraction,
    /// Exact world instant corresponding to this frame.
    pub world_time_fraction: TimeFraction,
    /// World time, in seconds.
    pub world_time: f64,
    /// Final travel of the shot's camera, in centimeters.
    pub camera_end_cm: u16,
    /// Position of the camera.
    pub eye: Point,
    /// Position of the subject in the world.
    pub probe: Point,
    /// Measure of the subject in this frame.
    pub measurement: ShotMeasurement,
    /// Failure reason under declared rules, if the frame fails.
    /// With no declared rules the field is omitted, as in the SAI-001 reading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<&'static str>,
    /// Exact world position this frame reads under the shot's time
    /// mapping (SAI-076): present only on mapped shots, so legacy
    /// queries serialize exactly as before. The three clocks stay
    /// distinct in the query itself: `montage_time` (montage),
    /// `world_time_fraction`/`world_exact` (world) and
    /// `local_frame` (local, scaled by the film rate for seconds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_exact: Option<ExactWorldPosition>,
}

/// One row of a clock-range reading (SAI-143): where one montage
/// frame sits on the three clocks, and nothing else — no view, no
/// measurement, no image. The wire names are short by contract
/// (`montage`, `local`, `world`): this projection is the cheap
/// reading an editor polls to learn the time of a freeze, and its
/// compact form stays bounded well under the transport caps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ClockRangeRow {
    /// Frame on the assembly (montage) clock.
    #[serde(rename = "montage")]
    pub montage_frame: u32,
    /// Shot the frame belongs to.
    pub shot: ShotId,
    /// Frame inside the shot, on the shot's local clock.
    #[serde(rename = "local")]
    pub local_frame: u32,
    /// World frame the montage frame reads, under the shot's
    /// declared time mapping when it has one.
    #[serde(rename = "world")]
    pub world_frame: u32,
}

/// A declared pause intersecting a clock-range query (SAI-143):
/// an interval of montage frames over which a shot's time mapping
/// declares a zero rate, so the world clock is frozen while the
/// montage advances. Derived only from segments whose declared
/// rate numerator is `0`: repeated sampled frames under a nonzero
/// rate (slow motion holding one world frame for several montage
/// frames) are not a pause, however often the sampled world frame
/// repeats. Reported clipped to the queried range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ClockPause {
    /// Shot declaring the pause.
    pub shot: ShotId,
    /// First montage frame of the pause intersection (included).
    pub start: u32,
    /// First montage frame after the pause intersection (excluded).
    pub end: u32,
    /// The single world frame read throughout a zero-rate segment.
    #[serde(rename = "world")]
    pub world_frame: u32,
}

/// Clock reading of a bounded montage range `[start, end)`
/// (SAI-143): one ordered row per montage frame plus the declared
/// pauses intersecting the range. This is the domain result the
/// CLI and MCP adapters publish under their revision envelope;
/// compactly serialized it carries no schema, film or revision
/// fields of its own, so a 15-row reading stays small before any
/// transport framing is added around it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ClockRange {
    /// First montage frame of the range (included).
    pub start: u32,
    /// First montage frame after the range (excluded).
    pub end: u32,
    /// One row per montage frame, in assembly order.
    pub rows: Vec<ClockRangeRow>,
    /// Declared pauses intersecting the range, in assembly order.
    pub pauses: Vec<ClockPause>,
}

/// Shot of the assembly, with its interval and world origin.
#[derive(Clone, Debug, Serialize)]
pub struct ShotInfo {
    pub id: ShotId,
    /// First frame of the shot in the assembly.
    pub start: u32,
    /// Last frame of the shot in the assembly, exclusive.
    pub end: u32,
    /// Frames of the shot.
    pub frames: u32,
    /// Exact start instant of the shot in the assembly.
    pub start_time: TimeFraction,
    /// Exact end instant of the shot in the assembly, exclusive.
    pub end_time: TimeFraction,
    /// World frame where the shot starts.
    pub world_origin: u32,
    /// World frame where the shot ends, exclusive.
    pub world_end: u32,
    /// Final travel of the shot's camera, in centimeters.
    pub camera_end_cm: u16,
    /// Time-mapping manifest of the shot (SAI-076), present only
    /// when the shot declares a mapping: the three clocks kept
    /// distinct (montage interval, local interval, sampled world
    /// interval) and every discontinuity classified. `world_origin`
    /// above stays the declared anchor the mapping generalizes;
    /// `world_end` is the sampled interval end under a mapping.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_mapping: Option<ShotMappingInfo>,
}

/// Manifest view of a shot's time mapping (SAI-076, acceptance 3):
/// montage, local and world intervals side by side — never
/// conflated — plus the classified discontinuities.
#[derive(Clone, Debug, Serialize)]
pub struct ShotMappingInfo {
    /// Declared interpolation of the mapping.
    pub interpolation: Interpolation,
    /// Interval of the shot on the montage clock.
    pub montage_interval: FrameInterval,
    /// Interval of the shot on its local clock: `[0, frame_count)`.
    pub local_interval: FrameInterval,
    /// Sampled interval of world frames the mapping reads.
    pub world_interval: Option<FrameInterval>,
    /// Segment boundaries that are not continuations, classified
    /// (`repeat` / `forward_jump` / `backward_jump`); a declared
    /// discontinuity is reported, never an automatic error.
    pub discontinuities: Vec<MappingDiscontinuity>,
}
impl ShotInfo {
    fn from_shot(s: &Shot, rate: FrameRate) -> Self {
        let world_end = s.world_interval().end;
        Self {
            id: s.id.clone(),
            start: s.start,
            end: s.end,
            frames: s.end - s.start,
            start_time: rate.time_at(u64::from(s.start)),
            end_time: rate.time_at(u64::from(s.end)),
            world_origin: s.world_origin,
            world_end,
            camera_end_cm: s.camera_end_cm,
            time_mapping: s.time_mapping.as_ref().map(|mapping| ShotMappingInfo {
                interpolation: mapping.interpolation,
                montage_interval: s.montage_interval(),
                local_interval: FrameInterval {
                    start: 0,
                    end: s.frame_count(),
                },
                world_interval: mapping.world_interval(),
                discontinuities: mapping.discontinuities(),
            }),
        }
    }
}

/// Cut between two shots: the last frame of the previous and the first of the
/// next, with the same clock.
#[derive(Clone, Debug, Serialize)]
pub struct Cut {
    /// Identifier of the previous shot.
    pub from: ShotId,
    /// Identifier of the next shot.
    pub to: ShotId,
    /// Last frame of the previous shot.
    pub before: FrameQuery,
    /// First frame of the next shot.
    pub after: FrameQuery,
}

/// First breach of the rules, with its three coordinates.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct FailurePoint {
    /// Assembly frame.
    pub montage_frame: u32,
    /// Shot of the frame.
    pub shot: ShotId,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
    /// Reason of the breach.
    pub reason: &'static str,
}

/// First frame of each shot entering the reveal window.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RevealStart {
    /// Assembly frame.
    pub montage_frame: u32,
    /// Shot entering the reveal.
    pub shot: ShotId,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
}

/// Geometric verdict of the assembly under declared rules.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct FilmVerdict {
    /// Clock windows were evaluated on.
    pub clock: Clock,
    /// Stable subject evaluated.
    pub subject: ActorId,
    /// Whether the assembly passes all rules.
    pub passed: bool,
    /// Assembly frames breaching some rule.
    pub failed_frames: u32,
    /// First frame breaching, if any.
    pub first_failure: Option<FailurePoint>,
    /// Maximum visibility in the hidden window, as a percentage.
    pub hidden_max_pct: f64,
    /// Minimum visibility in the reveal window, as a percentage.
    pub reveal_min_pct: f64,
    /// Where the reveal starts in each shot reaching it.
    pub reveal_starts: Vec<RevealStart>,
}
impl FilmVerdict {
    /// A verdict is declared rules applied to measured observations.
    pub fn provenance(&self) -> Provenance {
        Provenance::Evaluated
    }
}

/// Event resolved to its assembly, shot and world coordinates.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ResolvedEvent {
    /// Identifier of the event.
    pub id: EventId,
    /// Declared clock.
    pub clock: Clock,
    /// Declared subject.
    pub subject: ActorId,
    /// Declared instant, on its clock.
    pub declared_at: u32,
    /// Assembly frame (global output instant).
    pub montage_frame: u32,
    /// Shot the instant belongs to.
    pub shot: ShotId,
    /// Frame inside the shot (local instant).
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
    /// Shot declared as bound, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared_shot: Option<ShotId>,
    /// Declared aesthetic note, if any. Does not alter the verdict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Report of the assembly.
#[derive(Clone, Debug, Serialize)]
pub struct FilmReport {
    /// Identifier of the film schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Frames per second of the assembly, v1 surface.
    pub fps: u16,
    /// Effective rational rate of the assembly.
    pub frame_rate: FrameRate,
    /// Frames of the assembly.
    pub frames: u32,
    /// Exact duration of the assembly, in fractional seconds.
    pub duration: TimeFraction,
    /// Shots of the assembly, in output order.
    pub shots: Vec<ShotInfo>,
    /// Cuts between shots, with the query of both their sides.
    pub cuts: Vec<Cut>,
    /// Movement continuity at each cut, if the rule was declared. In the same
    /// order as `cuts`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub continuity: Vec<CutContinuity>,
    /// Declared rules, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<FilmRules>,
    /// Geometric verdict, if rules are declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<FilmVerdict>,
    /// Resolved events, if declared.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ResolvedEvent>,
}

/// Location of an assembly frame.
#[derive(Clone, Debug)]
pub struct Placement {
    /// Shot the frame belongs to.
    pub shot: Shot,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
}
/// Typed accessors are library surface for external consumers (SAI-023); the
/// binary still reads v1's whole fields.
/// campos enteros de v1.
impl Placement {
    /// Builds a placement from typed frames: the core constructor, so
    /// the three clocks meet already distinguished (SAI-046). The
    /// primitive fields remain the published reading of the same frame.
    pub fn new(shot: Shot, local: LocalFrame, world: WorldFrame) -> Self {
        Self {
            shot,
            local_frame: local.get(),
            world_frame: world.get(),
        }
    }
    /// The same frame on the assembly (output) clock, typed: the shot's `start`
    /// plus the local one.
    pub fn montage(&self) -> MontageFrame {
        MontageFrame(self.shot.start + self.local_frame)
    }
    /// The same frame on the shot's local clock, typed.
    pub fn local(&self) -> LocalFrame {
        LocalFrame(self.local_frame)
    }
    /// The same frame on the world clock, typed.
    pub fn world(&self) -> WorldFrame {
        WorldFrame(self.world_frame)
    }
}

/// Instant located in its three coordinates, typed by clock (SAI-046):
/// timeline resolution never collapses the clocks into bare integers;
/// the published primitive fields are read at the report boundary.
#[derive(Clone, Debug)]
struct Instant {
    montage_frame: MontageFrame,
    shot: ShotId,
    local_frame: LocalFrame,
    world_frame: WorldFrame,
}

/// Shot and film identifiers: the same limits as in v1.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// One observed assembly frame for assessment (SAI-046): its typed
/// position on the three clocks plus what was measured there. This is
/// the observation the assembly assessment consumes, so tests can
/// build it synthetically — no view, no rendering — and judge decisions
/// exactly as a measured sweep is judged.
#[derive(Clone, Debug)]
pub struct AssemblyFrameObservation {
    pub montage: MontageFrame,
    pub shot: ShotId,
    pub local: LocalFrame,
    pub world: WorldFrame,
    pub measurement: ShotMeasurement,
}
impl AssemblyFrameObservation {
    /// An assembly observation is measured evidence at a located frame.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
}

/// Geometric verdict of an assembly under declared rules (SAI-046):
/// the pure assessment seam behind `Film::report`. Each observation is
/// classified with the value of the clock declared in `rules` (SAI-046
/// typed [`ClockValue`]); aesthetic notes are not consulted. Pure over
/// its observations: it measures nothing.
pub fn assess_assembly(
    observations: &[AssemblyFrameObservation],
    rules: &FilmRules,
    subject: &ActorId,
) -> FilmVerdict {
    let mut verdict = FilmVerdict {
        clock: rules.clock,
        subject: subject.clone(),
        passed: true,
        failed_frames: 0,
        first_failure: None,
        hidden_max_pct: 0.,
        reveal_min_pct: 100.,
        reveal_starts: Vec::new(),
    };
    for observation in observations {
        let at = rules
            .clock
            .value(observation.montage, observation.world)
            .get();
        if at >= rules.show_from
            && !verdict
                .reveal_starts
                .iter()
                .any(|r| r.shot == observation.shot)
        {
            verdict.reveal_starts.push(RevealStart {
                montage_frame: observation.montage.get(),
                shot: observation.shot.clone(),
                local_frame: observation.local.get(),
                world_frame: observation.world.get(),
            });
        }
        let pct = observation.measurement.pct().unwrap_or(0.);
        if at < rules.keep_hidden_until {
            verdict.hidden_max_pct = verdict.hidden_max_pct.max(pct);
        }
        if at >= rules.show_from {
            verdict.reveal_min_pct = verdict.reveal_min_pct.min(pct);
        }
        // The leaf rule judges counts only; the frame label carried by
        // the temp measurement is unused (`at` rules).
        let measured = Measurement {
            frame: 0,
            isolated_px: observation.measurement.isolated_px,
            visible_px: observation.measurement.visible_px,
            clipped: observation.measurement.clipped,
            diagnostic: observation.measurement.diagnostic,
            occlusion: observation.measurement.occlusion,
        };
        if let Some(reason) = failure_at(
            &measured,
            at,
            rules.keep_hidden_until,
            rules.max_visible_before_pct,
            rules.show_from,
            rules.min_visible_pct,
            rules.min_screen_pct,
        ) {
            verdict.passed = false;
            verdict.failed_frames += 1;
            if verdict.first_failure.is_none() {
                verdict.first_failure = Some(FailurePoint {
                    montage_frame: observation.montage.get(),
                    shot: observation.shot.clone(),
                    local_frame: observation.local.get(),
                    world_frame: observation.world.get(),
                    reason,
                });
            }
        }
    }
    verdict
}

/// One observed assembly frame for subject-evidence
/// assessment (SAI-077): typed positions plus the per-subject
/// observations taken in that frame. The legacy
/// [`AssemblyFrameObservation`] stays the single-subject
/// input of [`assess_assembly`]; this parallel input feeds
/// [`assess_film_evidence`] without changing legacy behavior.
#[derive(Clone, Debug)]
pub struct FilmSubjectFrameObservation {
    /// Assembly frame.
    pub montage: MontageFrame,
    /// Shot the frame belongs to.
    pub shot: ShotId,
    /// Frame inside the shot.
    pub local: LocalFrame,
    /// World frame.
    pub world: WorldFrame,
    /// Per-subject observations taken in this frame.
    pub observations: Vec<SubjectObservation>,
}
impl FilmSubjectFrameObservation {
    /// A subject-frame observation is measured evidence.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
}

/// Assesses declared shot subjects over subject observations
/// (SAI-077): the film-level wrapper of
/// [`planner::evidence::assess_shot_evidence`]. Frame
/// positions resolve through the rules' declared clock
/// exactly as in [`assess_assembly`]; shots are reported in
/// declaration order — pass `Film::shots` subjects as
/// `(shot.id, shot.subjects)` pairs — and `key` stamps every
/// evidence with the identity of the measures behind it.
/// Pure over its inputs: it measures nothing, and a declared
/// subject without observations is `Unknown`, never a pass.
pub fn assess_film_evidence(
    observations: &[FilmSubjectFrameObservation],
    declarations: &[(ShotId, Vec<SubjectDeclaration>)],
    rules: &FilmRules,
    key: &EvidenceKey,
) -> Vec<ShotEvidence> {
    let windows = EvidenceWindows {
        keep_hidden_until: rules.keep_hidden_until,
        max_visible_before_pct: rules.max_visible_before_pct,
        show_from: rules.show_from,
        min_visible_pct: rules.min_visible_pct,
        min_screen_pct: rules.min_screen_pct,
    };
    let frames: Vec<SubjectFrameObservation> = observations
        .iter()
        .map(|o| SubjectFrameObservation {
            shot: o.shot.to_string(),
            at: rules.clock.value(o.montage, o.world).get(),
            observations: o.observations.clone(),
        })
        .collect();
    declarations
        .iter()
        .map(|(shot, subjects)| {
            assess_shot_evidence(shot.as_str(), subjects, &frames, &windows, key)
        })
        .collect()
}

impl Film {
    /// Effective rate of the assembly: the declared rational or, failing that, v1's
    /// whole `fps` as a fraction over 1.
    pub fn rate(&self) -> FrameRate {
        self.frame_rate.unwrap_or(FrameRate {
            numerator: u32::from(self.fps.max(1)),
            denominator: 1,
        })
    }

    /// Exact start instant of assembly frame `frame`, in reduced fractional seconds.
    /// Accepts large indices without going through the view's `u16` surface: frame 24000
    /// at `24000/1001` starts exactly at `1001` seconds.
    /// a `24000/1001` empieza exactamente en `1001` segundos.
    pub fn time_at_frame(&self, frame: u64) -> TimeFraction {
        self.rate().time_at(frame)
    }

    /// Exact start instant of world frame `frame`.
    pub fn time_at_world_frame(&self, frame: u64) -> TimeFraction {
        self.rate().time_at(frame)
    }

    /// Exact instant of an exact world position under a time
    /// mapping (SAI-076): the position in world frames scaled by
    /// the film rate's period, reduced, never through a float —
    /// at `24000/1001`, exact world frame 2 is `1001/12000` s.
    /// `None` for a negative position or a fraction the `u64`
    /// denominator cannot budget (callers fall back to the sampled
    /// frame's instant).
    fn time_at_exact_world(&self, exact: ExactWorldPosition) -> Option<TimeFraction> {
        if exact.numerator < 0 {
            return None;
        }
        let rate = self.rate();
        let num = exact.numerator * i128::from(rate.denominator);
        let den = i128::from(exact.denominator) * i128::from(rate.numerator.max(1));
        let g = gcd_i128(num, den);
        let denominator = u64::try_from(den / g).ok()?;
        let numerator = u128::try_from(num / g).ok()?;
        Some(TimeFraction {
            numerator,
            denominator: denominator.max(1),
        })
    }

    /// Exact duration of the full assembly.
    pub fn duration(&self) -> TimeFraction {
        self.time_at_frame(u64::from(self.frames()))
    }

    /// Validates the assembly: output order, gaps, overlaps and identifiers.
    pub fn validate(&self) -> Result<(), FilmError> {
        if self.version != 1 {
            return Err(FilmError::new(
                INVALID_SCENE,
                "Only version 1 of the film is admitted",
            ));
        }
        if !valid_id(&self.film) {
            return Err(FilmError::new(INVALID_SCENE, "Incorrect film identifier"));
        }
        if self.fps == 0 && self.frame_rate.is_none() {
            return Err(FilmError::new(
                INVALID_SCENE,
                "$.fps: falta la frecuencia entera o la tasa racional frame_rate",
            ));
        }
        if self.fps != 0 && !(1..=60).contains(&self.fps) {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!("$.fps: invalid rate: {} (1..=60)", self.fps),
            ));
        }
        if let Some(rate) = &self.frame_rate {
            if rate.numerator == 0 {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate.numerator: la tasa no puede ser nula",
                ));
            }
            if rate.denominator == 0 {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate.denominator: la tasa no puede ser nula",
                ));
            }
            if rate.numerator > MAX_RATE_COMPONENT {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    format!(
                        "$.frame_rate.numerator: {} supera el presupuesto de {MAX_RATE_COMPONENT}",
                        rate.numerator
                    ),
                ));
            }
            if rate.denominator > MAX_RATE_COMPONENT {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    format!(
                        "$.frame_rate.denominator: {} supera el presupuesto de {MAX_RATE_COMPONENT}",
                        rate.denominator
                    ),
                ));
            }
            let num = u128::from(rate.numerator);
            let den = u128::from(rate.denominator);
            if num > 1000 * den {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate: la tasa supera los 1000 fotogramas por segundo",
                ));
            }
            if den > 1000 * num {
                return Err(FilmError::new(
                    INVALID_FRAME_RATE,
                    "$.frame_rate: la tasa es inferior a 1/1000 fotogramas por segundo",
                ));
            }
        }
        if self.shots.is_empty() || self.shots.len() > MAX_SHOTS {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!("$.shots: a film carries between 1 and {MAX_SHOTS} shots"),
            ));
        }
        let mut ids: BTreeSet<&str> = BTreeSet::new();
        let mut expected = 0u32;
        for (index, shot) in self.shots.iter().enumerate() {
            if !valid_id(&shot.id) {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!("$.shots[{index}].id: identificador incorrecto: {}", shot.id),
                ));
            }
            if !ids.insert(shot.id.as_str()) {
                return Err(FilmError::new(
                    DUPLICATE_SHOT_ID,
                    format!("$.shots[{index}].id: shot {} is repeated", shot.id),
                ));
            }
            if shot.montage_interval().is_empty() {
                return Err(FilmError::new(
                    EMPTY_INTERVAL,
                    format!(
                        "$.shots[{index}].end: shot {} has no frames ([{}, {}) empty)",
                        shot.id, shot.start, shot.end
                    ),
                ));
            }
            if shot.end > MAX_FRAMES {
                return Err(FilmError::new(
                    FRAME_BUDGET_EXCEEDED,
                    format!(
                        "$.shots[{index}].end: {} fotogramas superan el presupuesto de {MAX_FRAMES}",
                        shot.end
                    ),
                ));
            }
            if shot.camera_end_cm > 900 {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!(
                        "$.shots[{index}].camera_end_cm: shot {}'s camera exceeds the 900 cm lane",
                        shot.id
                    ),
                ));
            }
            if shot
                .world_origin
                .checked_add(shot.end - shot.start)
                .is_none()
            {
                return Err(FilmError::new(
                    FRAME_BUDGET_EXCEEDED,
                    format!(
                        "$.shots[{index}].world_origin: shot {}'s world clock overflows the budget",
                        shot.id
                    ),
                ));
            }
            if let Err(error) = validate_subjects(&shot.subjects) {
                return Err(FilmError::new(
                    error.code,
                    format!("$.shots[{index}].subjects: {}", error.message),
                ));
            }
            if let Some(mapping) = &shot.time_mapping {
                mapping.validate(
                    shot.frame_count(),
                    shot.world_origin,
                    &format!("$.shots[{index}].time_mapping"),
                )?;
            }
            if shot.start < expected {
                return Err(FilmError::new(
                    OVERLAPPING_SHOTS,
                    format!(
                        "$.shots[{index}].start: shot {} overlaps the previous one",
                        shot.id
                    ),
                ));
            }
            if shot.start > expected {
                return Err(FilmError::new(
                    GAP_IN_TIMELINE,
                    format!(
                        "$.shots[{index}].start: faltan fotogramas entre {expected} y {}",
                        shot.start
                    ),
                ));
            }
            expected = shot.end;
        }
        if !valid_id(&self.subject) {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!("$.subject: identificador incorrecto: {}", self.subject),
            ));
        }
        if self.subject != PROBE_SUBJECT {
            return Err(FilmError::new(
                UNKNOWN_REFERENCE,
                format!(
                    "$.subject: subject {} does not exist in Puerto; the only stable subject is {}",
                    self.subject, PROBE_SUBJECT
                ),
            ));
        }
        if let Some(rules) = &self.rules {
            self.validate_rules(rules)?;
        }
        if let Some(rule) = &self.continuity
            && (!rule.min_displacement_px.is_finite() || rule.min_displacement_px < 0.0)
        {
            return Err(FilmError::new(
                INVALID_SCENE,
                "$.continuity.min_displacement_px: the threshold must be a non-negative number",
            ));
        }
        let mut event_ids: BTreeSet<&str> = BTreeSet::new();
        for (index, event) in self.events.iter().enumerate() {
            if !valid_id(&event.id) {
                return Err(FilmError::new(
                    INVALID_SCENE,
                    format!(
                        "$.events[{index}].id: identificador incorrecto: {}",
                        event.id
                    ),
                ));
            }
            if !event_ids.insert(event.id.as_str()) {
                return Err(FilmError::new(
                    DUPLICATE_EVENT_ID,
                    format!("$.events[{index}].id: event {} is repeated", event.id),
                ));
            }
            self.resolve_event(index, event)?;
        }
        Ok(())
    }

    /// Validates rule windows and that they have frames in the take.
    fn validate_rules(&self, rules: &FilmRules) -> Result<(), FilmError> {
        if rules.max_visible_before_pct >= rules.min_visible_pct || rules.min_visible_pct > 100 {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!(
                    "$.rules.min_visible_pct: incompatible percentages (maximum before {}%, minimum at reveal {}%)",
                    rules.max_visible_before_pct, rules.min_visible_pct
                ),
            ));
        }
        if !(1..=100).contains(&rules.min_screen_pct) {
            return Err(FilmError::new(
                INVALID_SCENE,
                format!(
                    "$.rules.min_screen_pct: invalid minimum occupation: {}%",
                    rules.min_screen_pct
                ),
            ));
        }
        if rules.keep_hidden_until == 0 {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                "$.rules.keep_hidden_until: the hidden interval [0, 0) is empty",
            ));
        }
        if rules.show_from <= rules.keep_hidden_until {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                format!(
                    "$.rules.show_from: the reveal starts at {} and overlaps the hidden interval [0, {})",
                    rules.show_from, rules.keep_hidden_until
                ),
            ));
        }
        if !self.window_has_frames(rules.clock, 0, Some(rules.keep_hidden_until)) {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                format!(
                    "$.rules.keep_hidden_until: la ventana oculta [0, {}) no tiene fotogramas en la toma",
                    rules.keep_hidden_until
                ),
            ));
        }
        if !self.window_has_frames(rules.clock, rules.show_from, None) {
            return Err(FilmError::new(
                EMPTY_INTERVAL,
                format!(
                    "$.rules.show_from: the reveal window from {} has no frames in the take",
                    rules.show_from
                ),
            ));
        }
        Ok(())
    }

    /// Whether some shot contributes frames to window `[lo, hi)` of the given clock.
    fn window_has_frames(&self, clock: Clock, lo: u32, hi: Option<u32>) -> bool {
        self.shots.iter().any(|shot| {
            let seg = match clock {
                Clock::Montage => shot.montage_interval(),
                Clock::World => shot.world_interval(),
            };
            lo < seg.end && hi.is_none_or(|h| h > seg.start)
        })
    }

    /// Instant of the given clock in assembly, shot and world coordinates.
    ///
    /// On the world clock, if two shots cover the same instant the first in assembly
    /// order rules.
    fn instant_of(&self, clock: Clock, at: u32) -> Option<Instant> {
        match clock {
            Clock::Montage => self.shots.iter().find_map(|shot| {
                shot.local_of_montage(MontageFrame(at)).and_then(|local| {
                    shot.world_of_local(local).map(|world| Instant {
                        montage_frame: MontageFrame(at),
                        shot: shot.id.clone(),
                        local_frame: local,
                        world_frame: world,
                    })
                })
            }),
            Clock::World => self.shots.iter().find_map(|shot| {
                shot.local_of_world(WorldFrame(at)).and_then(|local| {
                    shot.montage_of_world(WorldFrame(at))
                        .map(|montage| Instant {
                            montage_frame: montage,
                            shot: shot.id.clone(),
                            local_frame: local,
                            world_frame: WorldFrame(at),
                        })
                })
            }),
        }
    }

    /// Resolves an event and checks its references and its take.
    fn resolve_event(&self, index: usize, event: &FilmEvent) -> Result<ResolvedEvent, FilmError> {
        if event.subject != self.subject {
            return Err(FilmError::new(
                UNKNOWN_REFERENCE,
                format!(
                    "$.events[{index}].subject: subject {} is not the film's stable subject {}",
                    event.subject, self.subject
                ),
            ));
        }
        if let Some(shot) = &event.shot
            && !self.shots.iter().any(|s| &s.id == shot)
        {
            return Err(FilmError::new(
                UNKNOWN_REFERENCE,
                format!("$.events[{index}].shot: shot {shot} does not exist in the film"),
            ));
        }
        let instant = self.instant_of(event.clock, event.at).ok_or_else(|| {
            FilmError::new(
                EVENT_OUT_OF_RANGE,
                format!(
                    "$.events[{index}].at: instant {} of clock {:?} is outside the take",
                    event.at, event.clock
                ),
            )
        })?;
        if let Some(shot) = &event.shot
            && instant.shot != *shot
        {
            return Err(FilmError::new(
                EVENT_OUT_OF_RANGE,
                format!(
                    "$.events[{index}].at: instant {} falls in shot {}, outside declared take {}",
                    event.at, instant.shot, shot
                ),
            ));
        }
        Ok(ResolvedEvent {
            id: event.id.clone(),
            clock: event.clock,
            subject: event.subject.clone(),
            declared_at: event.at,
            montage_frame: instant.montage_frame.get(),
            shot: instant.shot,
            local_frame: instant.local_frame.get(),
            world_frame: instant.world_frame.get(),
            declared_shot: event.shot.clone(),
            note: event.note.clone(),
        })
    }

    /// Value of the rules clock at a located frame, typed by clock
    /// (SAI-046): the core never sees a bare integer whose clock is lost.
    fn rule_clock(&self, clock: Clock, placement: &Placement) -> ClockValue {
        clock.value(placement.montage(), placement.world())
    }

    /// Failure reason of a frame under the rules, if it breaches. The
    /// declared-clock value crosses into the leaf rule as a primitive
    /// position on that same clock — the single assessment boundary.
    fn failure_of(
        &self,
        rules: &FilmRules,
        placement: &Placement,
        m: &Measurement,
    ) -> Option<&'static str> {
        failure_at(
            m,
            self.rule_clock(rules.clock, placement).get(),
            rules.keep_hidden_until,
            rules.max_visible_before_pct,
            rules.show_from,
            rules.min_visible_pct,
            rules.min_screen_pct,
        )
    }

    /// Frames of the assembly.
    pub fn frames(&self) -> u32 {
        self.shots.last().map_or(0, |s| s.end)
    }

    /// The film document is the declared side of the pipeline.
    pub fn provenance(&self) -> Provenance {
        Provenance::Declared
    }

    /// Locates an assembly frame by its typed montage position: shot,
    /// local frame and world frame (SAI-046 core timeline API).
    pub fn locate_montage(&self, frame: MontageFrame) -> Result<Placement, FilmError> {
        for shot in &self.shots {
            if let Some(local) = shot.local_of_montage(frame)
                && let Some(world) = shot.world_of_local(local)
            {
                return Ok(Placement::new(shot.clone(), local, world));
            }
        }
        Err(FilmError::new(
            FRAME_OUT_OF_RANGE,
            format!(
                "Frame {frame} is outside the assembly of {} frames",
                self.frames()
            ),
        ))
    }

    /// Locates the assembly frame: shot, local frame and world.
    ///
    /// Adapter surface for CLI/guide/lab callers that carry the v1
    /// primitive position; the conversion to [`MontageFrame`] happens
    /// here, once, and the typed core is [`Film::locate_montage`].
    pub fn locate(&self, frame: u32) -> Result<Placement, FilmError> {
        self.locate_montage(MontageFrame(frame))
    }

    /// World view at an assembly frame. The camera advances with the shot's local
    /// frame; the subject and background follow the world clock, so the cut does not
    /// restart the world.
    ///
    /// The one view construction of the crate (SAI-114): `guide` and
    /// `package` render through it instead of replicating the clock,
    /// so camera endpoints and world seconds cannot drift from the
    /// film clock (rational rate, untruncated world frame).
    pub(crate) fn view_of(&self, p: &Placement) -> View {
        let frames = p.shot.frame_count();
        let layout = Layout::puerto();
        let montage_seconds = self.time_at_frame(u64::from(p.montage().get())).to_f64() as f32;
        let mut view = View::with_layout_clock(
            p.local().get(),
            frames,
            montage_seconds,
            p.shot.camera_end_cm,
            layout,
        );
        // The world clock belongs to the scene: the probe and background of that instant
        // are asked of it and the shot keeps them. The instant arrives from the exact
        // fraction; with no rational rate it coincides with the v1 calculation.
        let world_seconds = self
            .time_at_world_frame(u64::from(p.world().get()))
            .to_f64() as f32;
        let world = View::with_layout_clock(
            p.world().get(),
            frames,
            world_seconds,
            p.shot.camera_end_cm,
            layout,
        );
        view.drone = world.drone;
        view.seconds = world.seconds;
        view
    }

    /// Queries an assembly frame by its typed montage position
    /// (SAI-046 core API): locates, builds the view, measures and
    /// judges that single frame under the declared rules, if any.
    pub fn query_montage(&self, frame: MontageFrame) -> Result<FrameQuery, FilmError> {
        self.query_montage_with_ctx(frame, &OperationContext::unlimited())
    }

    /// Like [`Film::query_montage`], charging the measured frame to
    /// the shared operation context first (SAI-048).
    pub fn query_montage_with_ctx(
        &self,
        frame: MontageFrame,
        ctx: &OperationContext,
    ) -> Result<FrameQuery, FilmError> {
        let p = self.locate_montage(frame)?;
        ctx.charge(1)?;
        let view = self.view_of(&p);
        // `measure_view` labels the measurement on the v1 `u16` surface;
        // the world position crosses as the label only, judging uses
        // the typed placement above.
        let m = measure_view(&view, p.world().get() as u16);
        let failure = match &self.rules {
            Some(rules) => self.failure_of(rules, &p, &m),
            None => None,
        };
        let world_exact = p.shot.exact_world_of_local(p.local());
        let world_time_fraction = match world_exact {
            Some(exact) if exact.numerator >= 0 && p.shot.time_mapping.is_some() => self
                .time_at_exact_world(exact)
                .unwrap_or_else(|| self.time_at_world_frame(u64::from(p.world().get()))),
            _ => self.time_at_world_frame(u64::from(p.world().get())),
        };
        Ok(FrameQuery {
            schema: "saiakera.film.frame.v1",
            film: self.film.clone(),
            fps: self.fps,
            frame_rate: self.rate(),
            shot: p.shot.id.clone(),
            local_frame: p.local().get(),
            world_frame: p.world().get(),
            montage_time: self.time_at_frame(u64::from(frame.get())),
            world_time_fraction,
            world_time: world_time_fraction.to_f64(),
            camera_end_cm: p.shot.camera_end_cm,
            eye: view.eye.into(),
            probe: view.drone.into(),
            measurement: ShotMeasurement::from(m),
            failure,
            world_exact: p
                .shot
                .time_mapping
                .is_some()
                .then_some(world_exact)
                .flatten(),
        })
    }

    /// Queries an assembly frame.
    ///
    /// Adapter surface for CLI/guide/lab callers carrying the v1
    /// primitive position; the typed core is [`Film::query_montage`].
    pub fn query(&self, frame: u32) -> Result<FrameQuery, FilmError> {
        self.query_montage(MontageFrame(frame))
    }

    /// Like [`Film::query`], charging the measured frame to the
    /// shared operation context first (SAI-048).
    pub fn query_with_ctx(
        &self,
        frame: u32,
        ctx: &OperationContext,
    ) -> Result<FrameQuery, FilmError> {
        self.query_montage_with_ctx(MontageFrame(frame), ctx)
    }

    /// Reads the clock of a bounded montage range `[start, end)`
    /// in one call (SAI-143): for every montage frame, its shot,
    /// local frame and sampled world frame, plus the declared
    /// pauses intersecting the range (see [`ClockPause`]).
    ///
    /// This is a locator projection only: it resolves placements
    /// through [`Film::locate_montage`] and never builds a view,
    /// measures a frame or draws anything, so no raster or JPEG
    /// encoder is ever invoked. Empty or reversed ranges fail
    /// with [`INVALID_ARGUMENT`], ranges spanning more than
    /// [`MAX_CLOCK_RANGE_FRAMES`] frames with
    /// [`FRAME_BUDGET_EXCEEDED`], and ranges leaving the assembly
    /// with [`FRAME_OUT_OF_RANGE`] — all before the first frame
    /// is located.
    pub fn clock_range(&self, range: FrameInterval) -> Result<ClockRange, FilmError> {
        self.clock_range_with_ctx(range, &OperationContext::unlimited())
    }

    /// Like [`Film::clock_range`], consulting the shared operation
    /// context between rows (SAI-048): a cancellation aborts the
    /// reading and no completed range is published, however many
    /// rows were already located. Rows are located, never
    /// measured, so nothing is charged to the frame budget.
    pub fn clock_range_with_ctx(
        &self,
        range: FrameInterval,
        ctx: &OperationContext,
    ) -> Result<ClockRange, FilmError> {
        if range.end <= range.start {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                format!(
                    "Clock range [{}, {}) is empty or reversed",
                    range.start, range.end
                ),
            ));
        }
        let len = range.end - range.start;
        if len > MAX_CLOCK_RANGE_FRAMES {
            return Err(FilmError::new(
                FRAME_BUDGET_EXCEEDED,
                format!(
                    "Clock range [{}, {}) spans {len} frames, over the {MAX_CLOCK_RANGE_FRAMES}-frame bound",
                    range.start, range.end
                ),
            ));
        }
        if range.end > self.frames() {
            return Err(FilmError::new(
                FRAME_OUT_OF_RANGE,
                format!(
                    "Clock range [{}, {}) is outside the assembly of {} frames",
                    range.start,
                    range.end,
                    self.frames()
                ),
            ));
        }
        let mut rows = Vec::with_capacity(len as usize);
        for montage in range.start..range.end {
            ctx.check()?;
            let p = self.locate_montage(MontageFrame(montage))?;
            rows.push(ClockRangeRow {
                montage_frame: montage,
                shot: p.shot.id.clone(),
                local_frame: p.local_frame,
                world_frame: p.world_frame,
            });
        }
        ctx.check()?;
        Ok(ClockRange {
            start: range.start,
            end: range.end,
            rows,
            pauses: self.declared_pauses(range),
        })
    }

    /// Declared pauses intersecting `range`, clipped to it: the
    /// zero-rate segments of each shot's time mapping, in
    /// assembly order. A segment qualifies by its declared rate
    /// alone — slow motion at a nonzero rate repeats sampled
    /// world frames under `Hold` without ever being a pause.
    fn declared_pauses(&self, range: FrameInterval) -> Vec<ClockPause> {
        let mut pauses = Vec::new();
        for shot in &self.shots {
            let Some(mapping) = &shot.time_mapping else {
                continue;
            };
            for segment in &mapping.segments {
                if segment.rate.numerator != 0 {
                    continue;
                }
                let start = (shot.start + segment.local_start).max(range.start);
                let end = (shot.start + segment.local_end).min(range.end);
                if start >= end {
                    continue;
                }
                let Some(world) = mapping.sampled_at(LocalFrame(segment.local_start)) else {
                    continue;
                };
                pauses.push(ClockPause {
                    shot: shot.id.clone(),
                    start,
                    end,
                    world_frame: world.get(),
                });
            }
        }
        pauses
    }

    /// Geometric verdict of the assembly under declared rules.
    ///
    /// Each output frame is classified with the value of the clock declared in the
    /// rules: moving a cut does not shift a world window, but does an assembly one.
    /// Aesthetic notes are not consulted.
    #[allow(dead_code)]
    fn evaluate_rules(&self, rules: &FilmRules) -> Result<FilmVerdict, FilmError> {
        self.evaluate_rules_with_ctx(rules, &OperationContext::unlimited())
    }

    /// Like the rules sweep behind [`Film::report`], charging every
    /// measured frame to the shared context before measuring it
    /// (SAI-048): an abort returns no verdict.
    fn evaluate_rules_with_ctx(
        &self,
        rules: &FilmRules,
        ctx: &OperationContext,
    ) -> Result<FilmVerdict, FilmError> {
        // Observation and assessment are distinct steps (SAI-046): this
        // sweep only measures located frames; `assess_assembly` judges.
        let mut observations = Vec::new();
        for montage_frame in 0..self.frames() {
            let p = self.locate_montage(MontageFrame(montage_frame))?;
            ctx.charge(1)?;
            let view = self.view_of(&p);
            let m = measure_view(&view, p.world().get() as u16);
            observations.push(AssemblyFrameObservation {
                montage: p.montage(),
                shot: p.shot.id.clone(),
                local: p.local(),
                world: p.world(),
                measurement: ShotMeasurement::from(m),
            });
        }
        Ok(assess_assembly(&observations, rules, &self.subject))
    }

    /// Sample of the subject in an assembly frame, for continuity.
    #[allow(dead_code)]
    fn cut_sample(&self, montage_frame: MontageFrame) -> Result<CutSample, FilmError> {
        self.cut_sample_with_ctx(montage_frame, &OperationContext::unlimited())
    }

    /// Like the cut sample behind continuity, charging the measured
    /// frame to the shared context first (SAI-048).
    fn cut_sample_with_ctx(
        &self,
        montage_frame: MontageFrame,
        ctx: &OperationContext,
    ) -> Result<CutSample, FilmError> {
        let p = self.locate_montage(montage_frame)?;
        ctx.charge(1)?;
        let view = self.view_of(&p);
        let m = measure_view(&view, p.world().get() as u16);
        // `CutSample::from_view` is the observation adapter: typed
        // placement ends here, at its published primitive fields.
        Ok(CutSample::from_view(
            p.montage().get(),
            &p.shot.id,
            p.local().get(),
            p.world().get(),
            p.shot.camera_end_cm,
            &view,
            &m,
        ))
    }

    /// Continuity of the cut between two neighboring shots under the declared rule.
    #[allow(dead_code)]
    fn continuity_of(
        &self,
        rule: &ContinuityRule,
        from: &Shot,
        to: &Shot,
    ) -> Result<CutContinuity, FilmError> {
        self.continuity_of_with_ctx(rule, from, to, &OperationContext::unlimited())
    }

    /// Like the cut continuity assessment, charging every sampled
    /// frame to the shared context (SAI-048).
    fn continuity_of_with_ctx(
        &self,
        rule: &ContinuityRule,
        from: &Shot,
        to: &Shot,
        ctx: &OperationContext,
    ) -> Result<CutContinuity, FilmError> {
        let before_prev = (from.end - from.start >= 2)
            .then(|| self.cut_sample_with_ctx(MontageFrame(from.end - 2), ctx))
            .transpose()?;
        let before_last = self.cut_sample_with_ctx(MontageFrame(from.end - 1), ctx)?;
        let after_first = self.cut_sample_with_ctx(MontageFrame(to.start), ctx)?;
        let after_next = (to.end - to.start >= 2)
            .then(|| self.cut_sample_with_ctx(MontageFrame(to.start + 1), ctx))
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

    /// Report of the assembly with the query of both sides of each cut.
    ///
    /// Validates before querying any frame: an out-of-budget input or with null rate is
    /// rejected without reserving render nor measure resources, also if the film was
    /// built in code and did not arrive via `load`.
    pub fn report(&self) -> Result<FilmReport, FilmError> {
        self.report_with_ctx(&OperationContext::unlimited())
    }

    /// Like [`Film::report`], charging every measured frame (cut
    /// queries, continuity samples and the rules sweep) to the
    /// shared context (SAI-048): an abort returns no report, so no
    /// verdict is certified from a partial sweep.
    pub fn report_with_ctx(&self, ctx: &OperationContext) -> Result<FilmReport, FilmError> {
        self.validate()?;
        let mut cuts = Vec::new();
        let mut continuity = Vec::new();
        for pair in self.shots.windows(2) {
            cuts.push(Cut {
                from: pair[0].id.clone(),
                to: pair[1].id.clone(),
                before: self.query_with_ctx(pair[0].end - 1, ctx)?,
                after: self.query_with_ctx(pair[1].start, ctx)?,
            });
            if let Some(rule) = &self.continuity {
                continuity.push(self.continuity_of_with_ctx(rule, &pair[0], &pair[1], ctx)?);
            }
        }
        let verdict = match &self.rules {
            Some(rules) => Some(self.evaluate_rules_with_ctx(rules, ctx)?),
            None => None,
        };
        let events = self
            .events
            .iter()
            .enumerate()
            .map(|(index, event)| self.resolve_event(index, event))
            .collect::<Result<Vec<_>, FilmError>>()?;
        let rate = self.rate();
        Ok(FilmReport {
            schema: SCHEMA,
            film: self.film.clone(),
            fps: self.fps,
            frame_rate: rate,
            frames: self.frames(),
            duration: self.duration(),
            shots: self
                .shots
                .iter()
                .map(|s| ShotInfo::from_shot(s, rate))
                .collect(),
            cuts,
            continuity,
            rules: self.rules.clone(),
            verdict,
            events,
        })
    }
}

/// Measures a repaired candidate must reproduce when checked.
///
/// The search fixes them and independent checking contrasts them with those from
/// applying the patch over the base: if they differ, the patch is worthless even
/// if the document is readable.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExpectedMeasures {
    /// Whether the repaired assembly passes the declared rules.
    pub visibility_passed: bool,
    /// Assembly frames breaching the rules.
    pub failed_frames: u32,
    /// Minimum visibility in the reveal window, as a percentage.
    pub reveal_min_pct: f64,
    /// Maximum visibility in the hidden window, as a percentage.
    pub hidden_max_pct: f64,
    /// Verdict of continuity of the incoming cut: `preserved`, `inverted` or
    /// `indeterminate`.
    pub continuity_verdict: String,
    /// Whether the cut certifies under the applied rule.
    pub continuity_certified: bool,
}

/// Repair patch of a shot: only its camera.
///
/// There are no variants to touch another shot, the clock, the rules or continuity,
/// and unknown fields are rejected. The JSON document may be valid as text and still
/// not be an authorized patch.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilmPatch {
    /// Fixes the shot's final camera travel.
    SetCameraEnd {
        /// Authorized shot being repaired.
        shot: ShotId,
        /// Revision of the film the change is proposed over.
        base_revision: String,
        /// New final camera travel, in centimeters.
        end_cm: u16,
        /// Measures independent checking must reproduce.
        expected: ExpectedMeasures,
    },
}
impl FilmPatch {
    /// A patch document declares a repair proposal over evaluated
    /// evidence; applying it additionally requires the caller's
    /// approval inputs (see `Film::apply_film_patch`).
    pub fn provenance(&self) -> Provenance {
        Provenance::Declared
    }
}

/// Measures recomputed when applying a patch, to contrast them with the expected ones.
/// With no declared rules there is no visibility evidence and fields stay `None`:
/// that never counts as valid.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq)]
pub struct ActualMeasures {
    /// Whether the assembly passes the rules, if any.
    pub visibility_passed: Option<bool>,
    /// Frames breaching the rules, if any.
    pub failed_frames: Option<u32>,
    /// Minimum visibility in the reveal, if there are rules.
    pub reveal_min_pct: Option<f64>,
    /// Maximum visibility in the hidden window, if there are rules.
    pub hidden_max_pct: Option<f64>,
    /// Verdict of continuity of the incoming cut.
    pub continuity_verdict: String,
    /// Whether the cut certifies under the applied rule.
    pub continuity_certified: bool,
}

/// Internal displacement of a shot next to the cut, reproduced in the search report
/// without the full samples.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct RepairDisplacement {
    pub from_frame: u32,
    pub to_frame: u32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub magnitude_px: f32,
}
impl From<Displacement> for RepairDisplacement {
    fn from(d: Displacement) -> Self {
        Self {
            from_frame: d.from_frame,
            to_frame: d.to_frame,
            dx_px: d.dx_px,
            dy_px: d.dy_px,
            magnitude_px: d.magnitude_px,
        }
    }
}

/// A camera candidate of the repaired shot, with its discard if any.
///
/// `eligible` is only true with sufficient evidence: declared and passed rules and
/// certified cut. An indeterminate continuity verdict is not valid, although raw
/// displacements keep the sense.
/// conserven el sentido.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairCandidate {
    /// Final camera travel tried, in centimeters.
    pub end_cm: u16,
    /// Whether it is the end already declared by the shot in the base.
    pub is_current: bool,
    /// Whether the assembly with this camera passes the rules (`None` with no rules).
    pub visibility_passed: Option<bool>,
    /// Frames breaching the rules with this camera, if any.
    pub failed_frames: Option<u32>,
    /// First breach, with global and local instant.
    pub first_failure: Option<FailurePoint>,
    /// Minimum visibility in the reveal, if there are rules.
    pub reveal_min_pct: Option<f64>,
    /// Maximum visibility in the hidden window, if there are rules.
    pub hidden_max_pct: Option<f64>,
    /// Verdict of continuity of the incoming cut.
    pub continuity_verdict: String,
    /// Reason of the indeterminate verdict, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuity_reason: Option<&'static str>,
    /// Whether the cut certifies under the applied rule.
    pub continuity_certified: bool,
    /// Internal displacement of the previous shot.
    pub displacement_before: Option<RepairDisplacement>,
    /// Internal displacement of the repaired shot next to the cut.
    pub displacement_after: Option<RepairDisplacement>,
    /// Raw scalar product of both displacements: its sign says whether the internal
    /// senses oppose, although with insufficient evidence the verdict stays indeterminate.
    /// el veredicto siga indeterminado.
    pub raw_dot_px2: Option<f64>,
    /// Whether the candidate satisfies visibility and junction with evidence.
    pub eligible: bool,
    /// `selected`, `eligible` (valid but not chosen) or `discarded`.
    pub disposition: &'static str,
    /// Stable code of the discard, if the candidate is not valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_code: Option<&'static str>,
    /// Readable detail of the discard, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_detail: Option<String>,
}

/// Coordinates of a frame: assembly, shot, local and world.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq)]
pub struct FrameCoords {
    pub montage_frame: u32,
    pub shot: ShotId,
    pub local_frame: u32,
    pub world_frame: u32,
}

/// Compact diagnosis of the base for the repaired shot: distinguishes shot, revision
/// and global and local instant of the first failure, with no samples nor images. Both
/// sides of the cut are recovered with `frame`.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairDiagnosis {
    /// Shot the first failure belongs to (or the repaired one, if none).
    pub shot: ShotId,
    /// Revision of the diagnosed film.
    pub base_revision: String,
    /// Camera end declared by the repaired shot in the base.
    pub end_cm: u16,
    /// Assembly frame of the first failure, if any.
    pub montage_frame: Option<u32>,
    /// Frame inside the first failure's shot, if any.
    pub local_frame: Option<u32>,
    /// World frame of the first failure, if any.
    pub world_frame: Option<u32>,
    /// Reason of the first failure, if any.
    pub reason: Option<&'static str>,
    /// Last frame of the shot before the cut.
    pub cut_before: FrameCoords,
    /// First frame of the repaired shot after the cut.
    pub cut_after: FrameCoords,
}

/// Located conflict when no candidate is valid: both shots stay intact and no patch
/// is proposed.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairConflict {
    /// Shot sought to be repaired.
    pub target_shot: ShotId,
    /// Locked shots, kept as is.
    pub locked_shots: Vec<ShotId>,
    /// All shots of the film, untouched.
    pub preserved_shots: Vec<ShotId>,
    /// Candidates considered and discarded with their cause.
    pub candidates_considered: usize,
}

/// Report of the repair search of the second shot.
///
/// The search does not write the film: it works on copies and returns a typed patch
/// or a located conflict. The target shot's sole authorized property is `camera_end_cm`.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct RepairReport {
    /// Identifier of the search schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Revision of the searched film, over which the patch is valid.
    pub base_revision: String,
    /// Authorized shot to repair.
    pub target_shot: ShotId,
    /// Locked shots: no changes proposed on them.
    pub locked_shots: Vec<ShotId>,
    /// Authorized properties of the target shot.
    pub authorized_properties: Vec<&'static str>,
    /// Candidates tried, with the discard cause of each.
    pub candidates: Vec<RepairCandidate>,
    /// `proposed`, `already_valid` or `conflict`.
    pub status: &'static str,
    /// Proposed patch, if the search found a valid candidate.
    pub patch: Option<FilmPatch>,
    /// Compact diagnosis of the base at the repaired shot.
    pub diagnosis: RepairDiagnosis,
    /// Located conflict, if no candidate is valid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<RepairConflict>,
}

/// Result of checking a patch over the base via the report route.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct CheckReport {
    /// Identifier of the check schema.
    pub schema: &'static str,
    /// Identifier of the film.
    pub film: FilmId,
    /// Revision of the checked base.
    pub base_revision: String,
    /// Shot repaired by the patch.
    pub shot: ShotId,
    /// Applied camera end, in centimeters.
    pub end_cm: u16,
    /// Whether recomputed measures reproduce the patch's expected ones.
    pub measures_match: bool,
    /// Whether the candidate satisfies visibility and junction with evidence.
    pub selectable: bool,
    /// Whether the check passes: same measures and valid candidate.
    pub passed: bool,
    /// Measures fixed by the patch.
    pub expected: ExpectedMeasures,
    /// Measures recomputed over the patched film.
    pub actual: ActualMeasures,
    /// First breach of the patched film, if any.
    pub first_failure: Option<FailurePoint>,
}

/// Evaluated evidence of a repair candidate (SAI-046): why a camera
/// candidate may or may not be proposed as a patch. Pure decision over
/// evaluated inputs only — a declared visibility verdict and the
/// assessed cut continuity. Raw displacements (their scalar product's
/// sign) are inference over the samples: they explain a discard but
/// are deliberately not an input here, so no inference can certify a
/// candidate that the evaluated verdicts did not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairEvidence {
    /// Declared rules passed and the cut certifies: patchable.
    Eligible,
    /// No rules declared: there is no visibility evidence at all.
    MissingRules,
    /// Declared visibility rules were breached.
    VisibilityFailed,
    /// The assessed internal movement reverses across the cut.
    DirectionInverted,
    /// Continuity is indeterminate or otherwise not certified (missing
    /// or covered samples, movement under threshold), even if the raw
    /// displacements happen to keep their sense.
    DirectionNotCertified,
}
impl RepairEvidence {
    /// Only fully eligible evaluated evidence allows a patch proposal.
    pub fn allows_patch(self) -> bool {
        matches!(self, RepairEvidence::Eligible)
    }
}

/// Eligibility of a repair candidate from evaluated evidence (SAI-046):
/// visibility passed under declared rules (`None` when no rules are
/// declared) and a certified cut. See [`RepairEvidence`].
pub fn repair_evidence(
    visibility_passed: Option<bool>,
    continuity: &CutContinuity,
) -> RepairEvidence {
    match visibility_passed {
        None => RepairEvidence::MissingRules,
        Some(false) => RepairEvidence::VisibilityFailed,
        Some(true) if !continuity.certified => {
            if continuity.verdict == CutVerdict::Inverted {
                RepairEvidence::DirectionInverted
            } else {
                RepairEvidence::DirectionNotCertified
            }
        }
        Some(true) => RepairEvidence::Eligible,
    }
}

/// Observation of a repair candidate for selection (SAI-046): the
/// candidate's declared end plus its evaluated evidence. Buildable
/// synthetically, so selection is testable without measuring anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepairObservation {
    pub end_cm: u16,
    pub evidence: RepairEvidence,
}

/// Index of the eligible candidate closest to the current end (tie:
/// smallest end), or `None` if no candidate is eligible. Pure
/// decision over observations, like the planner's `select_candidate`.
pub fn select_repair_candidate(current_cm: u16, candidates: &[RepairObservation]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.evidence.allows_patch())
        .min_by_key(|(_, c)| (c.end_cm.abs_diff(current_cm), c.end_cm))
        .map(|(i, _)| i)
}

/// Stable name of the continuity verdict.
fn verdict_name(verdict: CutVerdict) -> &'static str {
    match verdict {
        CutVerdict::Preserved => "preserved",
        CutVerdict::Inverted => "inverted",
        CutVerdict::Indeterminate => "indeterminate",
    }
}

impl Film {
    /// Document revision of the full film (SAI-047): Blake3 of the
    /// declared film alone (`domain + DOCUMENT_REVISION_VERSION +
    /// canonical JSON`), rules included. Touching a locked shot, a
    /// clock or a rule — any declared content — produces another
    /// revision and invalidates patches; source-text edits, input
    /// formatting, cache state and appearance never do. Published as
    /// `base_revision` keeping the field name with the new semantics:
    /// pre-SAI-047 revisions mixed `scene.rs`/`planner.rs`/`film.rs`
    /// source bytes in, so they never match now and old film patches
    /// are rejected as `stale_revision`. Old evidence and stored
    /// takes keep their historical revisions: take identifiers
    /// derived from a base revision stay meaningful as records, and
    /// reading old evidence JSON still works (the revision is an
    /// opaque string on read).
    pub fn revision(&self) -> String {
        crate::planner::hash_document_revision(
            b"saiakera:film-document:v1",
            &serde_json::to_vec(self).expect("Film serialization"),
        )
    }

    /// Continuity rule applied when searching: the declared one or, failing that, keeping
    /// direction with the default threshold. The film report still shows only the declared rule.
    /// Provenance note (SAI-046): the fallback is a search-local default,
    /// not a declared rule — it can only make repair eligibility
    /// stricter, and the report never presents it as declared.
    fn effective_continuity_rule(&self) -> ContinuityRule {
        self.continuity.unwrap_or(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: CUT_DISPLACEMENT_THRESHOLD_PX,
        })
    }

    /// Continuity of the cut incoming to shot `target_idx`.
    #[allow(dead_code)]
    fn continuity_assessment(&self, target_idx: usize) -> Result<CutContinuity, FilmError> {
        self.continuity_assessment_with_ctx(target_idx, &OperationContext::unlimited())
    }

    /// Like the incoming-cut assessment, charging its samples to
    /// the shared context (SAI-048).
    fn continuity_assessment_with_ctx(
        &self,
        target_idx: usize,
        ctx: &OperationContext,
    ) -> Result<CutContinuity, FilmError> {
        let rule = self.effective_continuity_rule();
        self.continuity_of_with_ctx(
            &rule,
            &self.shots[target_idx - 1],
            &self.shots[target_idx],
            ctx,
        )
    }

    /// Evaluates a camera candidate of the target shot over a copy: the full film is
    /// never written during the search.
    #[allow(dead_code)]
    fn repair_candidate(
        &self,
        target_idx: usize,
        end_cm: u16,
    ) -> Result<(RepairCandidate, RepairEvidence), FilmError> {
        self.repair_candidate_with_ctx(target_idx, end_cm, &OperationContext::unlimited())
    }

    /// Like one candidate evaluation, charging its rules sweep and
    /// continuity samples to the shared context (SAI-048).
    fn repair_candidate_with_ctx(
        &self,
        target_idx: usize,
        end_cm: u16,
        ctx: &OperationContext,
    ) -> Result<(RepairCandidate, RepairEvidence), FilmError> {
        let mut candidate_film = self.clone();
        candidate_film.shots[target_idx].camera_end_cm = end_cm;
        let verdict = match &candidate_film.rules {
            Some(rules) => Some(candidate_film.evaluate_rules_with_ctx(rules, ctx)?),
            None => None,
        };
        let continuity = candidate_film.continuity_assessment_with_ctx(target_idx, ctx)?;
        let raw_dot_px2 = match (
            &continuity.displacement_before,
            &continuity.displacement_after,
        ) {
            (Some(a), Some(b)) => Some(
                f64::from(a.dx_px) * f64::from(b.dx_px) + f64::from(a.dy_px) * f64::from(b.dy_px),
            ),
            _ => None,
        };
        let visibility_passed = verdict.as_ref().map(|v| v.passed);
        // Eligibility is the pure evaluated-evidence decision (SAI-046);
        // the raw dot product below only explains the discard in prose.
        let evidence = repair_evidence(visibility_passed, &continuity);
        let eligible = evidence.allows_patch();
        let (discard_code, discard_detail) = match evidence {
            RepairEvidence::Eligible => (None, None),
            RepairEvidence::MissingRules => (
                Some("missing_rules"),
                Some("sin reglas declaradas: no hay evidencia de visibilidad".to_string()),
            ),
            RepairEvidence::VisibilityFailed => {
                let detail = match verdict.as_ref().and_then(|v| v.first_failure.as_ref()) {
                    Some(f) => format!(
                        "F{} en {} (local {}, mundo {}): {}",
                        f.montage_frame, f.shot, f.local_frame, f.world_frame, f.reason
                    ),
                    None => "las reglas no se cumplen".to_string(),
                };
                (Some("visibility_failed"), Some(detail))
            }
            RepairEvidence::DirectionInverted => (
                Some("direction_inverted"),
                Some("el desplazamiento interno posterior invierte al anterior".to_string()),
            ),
            RepairEvidence::DirectionNotCertified => {
                let reason = continuity.reason.unwrap_or("no_certified");
                let raw = match raw_dot_px2 {
                    Some(dot) if dot < 0.0 => " con desplazamientos internos opuestos (dot<0)",
                    Some(_) => " con desplazamientos internos del mismo signo",
                    None => "",
                };
                (
                    Some("direction_not_certified"),
                    Some(format!(
                        "continuidad {}: el corte no se certifica{raw}",
                        reason
                    )),
                )
            }
        };
        let failed_frames = verdict.as_ref().map(|v| v.failed_frames);
        let reveal_min_pct = verdict.as_ref().map(|v| v.reveal_min_pct);
        let hidden_max_pct = verdict.as_ref().map(|v| v.hidden_max_pct);
        let first_failure = verdict.and_then(|v| v.first_failure);
        Ok((
            RepairCandidate {
                end_cm,
                is_current: end_cm == self.shots[target_idx].camera_end_cm,
                visibility_passed,
                failed_frames,
                first_failure,
                reveal_min_pct,
                hidden_max_pct,
                continuity_verdict: verdict_name(continuity.verdict).to_string(),
                continuity_reason: continuity.reason,
                continuity_certified: continuity.certified,
                displacement_before: continuity.displacement_before.map(RepairDisplacement::from),
                displacement_after: continuity.displacement_after.map(RepairDisplacement::from),
                raw_dot_px2,
                eligible,
                disposition: if eligible { "eligible" } else { "discarded" },
                discard_code,
                discard_detail,
            },
            evidence,
        ))
    }

    /// Searches a camera for the target shot without touching any other field: neither the
    /// previous shot, nor the target's clock (its interval and world origin), nor the
    /// rules. Authorized candidates are the declared ends plus the current one, as in
    /// the planner.
    pub fn repair(
        &self,
        target_shot: &str,
        candidate_ends_cm: &[u16],
    ) -> Result<RepairReport, FilmError> {
        self.repair_with_ctx(
            target_shot,
            candidate_ends_cm,
            &OperationContext::unlimited(),
        )
    }

    /// Like [`Film::repair`], charging every candidate's sweep to
    /// the one shared context (SAI-048): an abort mid-search returns
    /// no report and proposes no patch.
    pub fn repair_with_ctx(
        &self,
        target_shot: &str,
        candidate_ends_cm: &[u16],
        ctx: &OperationContext,
    ) -> Result<RepairReport, FilmError> {
        self.validate()?;
        if candidate_ends_cm.is_empty() || candidate_ends_cm.len() > 24 {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                "Between 1 and 24 authorized camera ends",
            ));
        }
        if candidate_ends_cm.iter().any(|&v| v > 900) {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                "Authorized ends are in a 0 to 900 cm lane",
            ));
        }
        let target_idx = self
            .shots
            .iter()
            .position(|s| s.id == target_shot)
            .ok_or_else(|| {
                FilmError::new(
                    UNKNOWN_REFERENCE,
                    format!("$.target_shot: shot {target_shot} does not exist in the film"),
                )
            })?;
        if target_idx == 0 {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                format!("Shot {target_shot} has no previous cut to repair"),
            ));
        }
        let current = self.shots[target_idx].camera_end_cm;
        let ends: BTreeSet<u16> = candidate_ends_cm.iter().copied().chain([current]).collect();
        let evaluated = ends
            .into_iter()
            .map(|end| self.repair_candidate_with_ctx(target_idx, end, ctx))
            .collect::<Result<Vec<_>, _>>()?;
        let (mut candidates, evidences): (Vec<_>, Vec<_>) = evaluated.into_iter().unzip();
        // Selection is the pure decision over observations (SAI-046):
        // measuring/judging above produced candidates and evidence;
        // choosing among them looks at nothing else.
        let observations: Vec<RepairObservation> = candidates
            .iter()
            .zip(&evidences)
            .map(|(c, evidence)| RepairObservation {
                end_cm: c.end_cm,
                evidence: *evidence,
            })
            .collect();
        let chosen = select_repair_candidate(current, &observations).map(|i| candidates[i].end_cm);
        let base_revision = self.revision();
        let (status, patch) = match chosen {
            None => ("conflict", None),
            Some(end) if end == current => ("already_valid", None),
            Some(end) => {
                let c = candidates.iter().find(|c| c.end_cm == end).expect("chosen");
                let patch = FilmPatch::SetCameraEnd {
                    shot: ShotId::from(target_shot),
                    base_revision: base_revision.clone(),
                    end_cm: end,
                    expected: ExpectedMeasures {
                        visibility_passed: true,
                        failed_frames: c.failed_frames.expect("chosen con reglas"),
                        reveal_min_pct: c.reveal_min_pct.expect("chosen con reglas"),
                        hidden_max_pct: c.hidden_max_pct.expect("chosen con reglas"),
                        continuity_verdict: c.continuity_verdict.clone(),
                        continuity_certified: c.continuity_certified,
                    },
                };
                ("proposed", Some(patch))
            }
        };
        if let Some(end) = chosen {
            for c in &mut candidates {
                if c.end_cm == end {
                    c.disposition = "selected";
                }
            }
        }
        let current_candidate = candidates
            .iter()
            .find(|c| c.is_current)
            .expect("the current candidate is always evaluated");
        let failure = current_candidate.first_failure.clone();
        let (shot, montage_frame, local_frame, world_frame, reason) = match &failure {
            Some(f) => (
                f.shot.clone(),
                Some(f.montage_frame),
                Some(f.local_frame),
                Some(f.world_frame),
                Some(f.reason),
            ),
            None => (ShotId::from(target_shot), None, None, None, None),
        };
        let before = self.locate(self.shots[target_idx - 1].end - 1)?;
        let after = self.locate(self.shots[target_idx].start)?;
        let coords = |p: &Placement| FrameCoords {
            montage_frame: p.montage().get(),
            shot: p.shot.id.clone(),
            local_frame: p.local().get(),
            world_frame: p.world().get(),
        };
        let locked_shots: Vec<ShotId> = self
            .shots
            .iter()
            .filter(|s| s.id != target_shot)
            .map(|s| s.id.clone())
            .collect();
        let preserved_shots: Vec<ShotId> = self.shots.iter().map(|s| s.id.clone()).collect();
        let considered = candidates.len();
        let conflict = (status == "conflict").then(|| RepairConflict {
            target_shot: ShotId::from(target_shot),
            locked_shots: locked_shots.clone(),
            preserved_shots,
            candidates_considered: considered,
        });
        Ok(RepairReport {
            schema: "saiakera.repair.v1",
            film: self.film.clone(),
            base_revision: base_revision.clone(),
            target_shot: ShotId::from(target_shot),
            locked_shots,
            authorized_properties: vec![AUTHORIZED_PROPERTY],
            candidates,
            status,
            patch,
            diagnosis: RepairDiagnosis {
                shot,
                base_revision,
                end_cm: current,
                montage_frame,
                local_frame,
                world_frame,
                reason,
                cut_before: coords(&before),
                cut_after: coords(&after),
            },
            conflict,
        })
    }

    /// Applies a repair patch after checking it points at the authorized shot, over the
    /// current revision and with an authorized end. Anything else is rejected although
    /// the document is valid.
    pub fn apply_film_patch(
        &self,
        patch: &FilmPatch,
        authorized_shot: &str,
        authorized_ends_cm: &[u16],
    ) -> Result<Film, FilmError> {
        let FilmPatch::SetCameraEnd {
            shot,
            base_revision,
            end_cm,
            ..
        } = patch;
        if shot != authorized_shot {
            return Err(FilmError::new(
                UNAUTHORIZED_SHOT,
                format!("The patch points at shot {shot}; only {authorized_shot} can be repaired"),
            ));
        }
        if *base_revision != self.revision() {
            return Err(FilmError::new(
                STALE_REVISION,
                "The patch belongs to another film revision",
            ));
        }
        if !authorized_ends_cm.contains(end_cm) {
            return Err(FilmError::new(
                END_NOT_ALLOWED,
                format!("End {end_cm} cm is not authorized for {authorized_shot}"),
            ));
        }
        let mut patched = self.clone();
        let target = patched
            .shots
            .iter_mut()
            .find(|s| &s.id == shot)
            .ok_or_else(|| {
                FilmError::new(
                    UNKNOWN_REFERENCE,
                    format!("Shot {shot} does not exist in the film"),
                )
            })?;
        // Sole possible write of the patch: the target's camera.
        target.camera_end_cm = *end_cm;
        patched.validate()?;
        Ok(patched)
    }

    /// Checks a patch via the independent full-report route: applies over the base,
    /// revalidates and recomputes the verdict and the cut.
    pub fn check_film_patch(
        &self,
        patch: &FilmPatch,
        authorized_shot: &str,
        authorized_ends_cm: &[u16],
    ) -> Result<CheckReport, FilmError> {
        self.check_film_patch_with_ctx(
            patch,
            authorized_shot,
            authorized_ends_cm,
            &OperationContext::unlimited(),
        )
    }

    /// Like [`Film::check_film_patch`], charging the full-report
    /// recheck and its continuity samples to the shared context
    /// (SAI-048): an abort returns no check, so nothing is
    /// certified selectable from a partial recheck.
    pub fn check_film_patch_with_ctx(
        &self,
        patch: &FilmPatch,
        authorized_shot: &str,
        authorized_ends_cm: &[u16],
        ctx: &OperationContext,
    ) -> Result<CheckReport, FilmError> {
        let FilmPatch::SetCameraEnd {
            shot,
            end_cm,
            expected,
            ..
        } = patch;
        let patched = self.apply_film_patch(patch, authorized_shot, authorized_ends_cm)?;
        let target_idx = patched
            .shots
            .iter()
            .position(|s| &s.id == shot)
            .expect("the applied patch names an existing shot");
        if target_idx == 0 {
            return Err(FilmError::new(
                INVALID_ARGUMENT,
                format!("Shot {shot} has no previous cut to check"),
            ));
        }
        let report = patched.report_with_ctx(ctx)?;
        let continuity = patched.continuity_assessment_with_ctx(target_idx, ctx)?;
        let actual = ActualMeasures {
            visibility_passed: report.verdict.as_ref().map(|v| v.passed),
            failed_frames: report.verdict.as_ref().map(|v| v.failed_frames),
            reveal_min_pct: report.verdict.as_ref().map(|v| v.reveal_min_pct),
            hidden_max_pct: report.verdict.as_ref().map(|v| v.hidden_max_pct),
            continuity_verdict: verdict_name(continuity.verdict).to_string(),
            continuity_certified: continuity.certified,
        };
        let recomputed = report.verdict.as_ref().map(|v| ExpectedMeasures {
            visibility_passed: v.passed,
            failed_frames: v.failed_frames,
            reveal_min_pct: v.reveal_min_pct,
            hidden_max_pct: v.hidden_max_pct,
            continuity_verdict: actual.continuity_verdict.clone(),
            continuity_certified: actual.continuity_certified,
        });
        let measures_match = recomputed.as_ref() == Some(expected);
        let selectable = actual.visibility_passed == Some(true) && actual.continuity_certified;
        Ok(CheckReport {
            schema: "saiakera.check-film.v1",
            film: self.film.clone(),
            base_revision: self.revision(),
            shot: shot.clone(),
            end_cm: *end_cm,
            measures_match,
            selectable,
            passed: measures_match && selectable,
            expected: expected.clone(),
            actual,
            first_failure: report.verdict.and_then(|v| v.first_failure),
        })
    }
}

/// Reads the authorized ends from an argument `550,506,900`.
pub fn parse_candidate_ends(text: &str) -> Result<Vec<u16>, FilmError> {
    if text.trim().is_empty() {
        return Err(FilmError::new(
            INVALID_ARGUMENT,
            "Faltan los finales autorizados",
        ));
    }
    let ends: Result<Vec<u16>, _> = text
        .split(',')
        .map(|part| part.trim().parse::<u16>())
        .collect();
    let ends = ends.map_err(|_| {
        FilmError::new(
            INVALID_ARGUMENT,
            format!("Ends {text} are not a list of centimeters"),
        )
    })?;
    if ends.len() > 24 {
        return Err(FilmError::new(
            INVALID_ARGUMENT,
            "Se permiten hasta 24 finales autorizados",
        ));
    }
    if ends.iter().any(|&v| v > 900) {
        return Err(FilmError::new(
            INVALID_ARGUMENT,
            "Authorized ends are in a 0 to 900 cm lane",
        ));
    }
    Ok(ends)
}

/// Reads a document bounded to `max_bytes` (SAI-048): at most one
/// byte past the limit is read and an excess is rejected with
/// [`INPUT_TOO_LARGE`] before parsing; a read failure keeps the
/// caller's input code, never the budget code.
fn read_bytes_bounded(
    path: &str,
    max_bytes: u64,
    io_code: &'static str,
) -> Result<Vec<u8>, FilmError> {
    let mut file = fs::File::open(path)
        .map_err(|e| FilmError::new(io_code, format!("No se puede leer {path}: {e}")))?;
    let mut raw = Vec::new();
    std::io::Read::take(&mut file, max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| FilmError::new(io_code, format!("No se puede leer {path}: {e}")))?;
    if raw.len() as u64 > max_bytes {
        return Err(FilmError::new(
            INPUT_TOO_LARGE,
            format!("{path} exceeds the input maximum of {max_bytes} bytes"),
        ));
    }
    Ok(raw)
}

/// Reads a repair patch from a file. A valid JSON touching a locked shot, the clock
/// or a rule is not a patch and is rejected.
pub fn load_patch(path: &str) -> Result<FilmPatch, FilmError> {
    let raw = read_bytes_bounded(path, MAX_INPUT_BYTES, INVALID_PATCH)?;
    serde_json::from_slice(&raw).map_err(|e| {
        FilmError::new(
            INVALID_PATCH,
            format!("The patch is not a repair patch: {e}"),
        )
    })
}

/// Reads the frame number from an argument.
pub fn parse_frame(text: &str) -> Result<u32, FilmError> {
    text.parse::<u32>()
        .map_err(|_| FilmError::new(INVALID_ARGUMENT, format!("Frame {text} is not a number")))
}

/// Reads the film from a file and validates it.
pub fn load(path: &str) -> Result<Film, FilmError> {
    let raw = read_bytes_bounded(path, MAX_INPUT_BYTES, INVALID_SCENE)?;
    let film: Film = serde_json::from_slice(&raw).map_err(|e| {
        FilmError::new(
            INVALID_SCENE,
            format!("The film does not meet the contract: {e}"),
        )
    })?;
    film.validate()?;
    Ok(film)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED};
    use crate::planner::Brief;

    /// Editable example of the two-view assembly.
    fn film() -> Film {
        serde_json::from_str(include_str!("../examples/two-views.json")).unwrap()
    }

    /// Two queries describe the same frame if their data coincide.
    fn same(a: &FrameQuery, b: &FrameQuery) -> bool {
        a.shot == b.shot
            && a.local_frame == b.local_frame
            && a.world_frame == b.world_frame
            && a.world_time == b.world_time
            && a.eye == b.eye
            && a.probe == b.probe
            && a.measurement.isolated_px == b.measurement.isolated_px
            && a.measurement.visible_px == b.measurement.visible_px
            && a.measurement.clipped == b.measurement.clipped
            && a.measurement.diagnostic == b.measurement.diagnostic
    }

    #[test]
    fn example_declares_a_and_b_at_24_fps() {
        let f = film();
        f.validate().unwrap();
        assert_eq!(f.fps, 24);
        assert_eq!(f.shots.len(), 2);
        assert_eq!((f.shots[0].start, f.shots[0].end), (0, 60));
        assert_eq!((f.shots[1].start, f.shots[1].end), (60, 120));
        assert_eq!(f.frames(), 120);
        // The report queries both sides of the cut.
        let report = f.report().unwrap();
        assert_eq!(report.cuts.len(), 1);
        assert_eq!(report.cuts[0].from, "A");
        assert_eq!(report.cuts[0].to, "B");
        assert_eq!(report.cuts[0].before.local_frame, 59);
        assert_eq!(report.cuts[0].after.local_frame, 0);
    }

    /// SAI-047: the film revision hashes the declared film alone
    /// (domain + document version + canonical JSON). The inline
    /// recipe is the oracle pinning out source bytes; a round trip
    /// through a differently formatted serialization keeps the
    /// revision, and a declared-content edit rotates it.
    #[test]
    fn document_revision_hashes_only_the_film_content() {
        let f = film();
        let mut h = blake3::Hasher::new();
        h.update(b"saiakera:film-document:v1");
        h.update(&crate::planner::DOCUMENT_REVISION_VERSION.to_le_bytes());
        h.update(&serde_json::to_vec(&f).unwrap());
        assert_eq!(h.finalize().to_hex().to_string(), f.revision());

        let reparsed: Film =
            serde_json::from_str(&serde_json::to_string_pretty(&f).unwrap()).unwrap();
        assert_eq!(reparsed.revision(), f.revision());

        let mut changed = f.clone();
        changed.shots[0].camera_end_cm += 1;
        assert_ne!(changed.revision(), f.revision());
    }

    #[test]
    fn f59_is_a59_and_f60_is_b0_with_world_60() {
        let f = film();
        let a59 = f.query(59).unwrap();
        assert_eq!(a59.shot, "A");
        assert_eq!(a59.local_frame, 59);
        assert_eq!(a59.world_frame, 59);
        assert_eq!(a59.world_time, 59.0 / 24.0);
        let b0 = f.query(60).unwrap();
        assert_eq!(b0.shot, "B");
        assert_eq!(b0.local_frame, 0);
        assert_eq!(b0.world_frame, 60);
        assert_eq!(b0.world_time, 60.0 / 24.0);
    }

    #[test]
    fn the_query_order_does_not_alter_the_positions() {
        let f = film();
        let primero = f.query(60).unwrap();
        let medio = f.query(59).unwrap();
        let segundo = f.query(60).unwrap();
        assert!(same(&primero, &segundo));
        // Sequential travel gives the same positions.
        let mut seq = Vec::new();
        for frame in 0..f.frames() {
            seq.push(f.query(frame).unwrap());
        }
        assert!(same(&seq[60], &primero));
        assert!(same(&seq[59], &medio));
        assert!(same(&seq[60], &segundo));
    }

    #[test]
    fn f120_gap_overlap_and_repeated_id_give_identifiable_errors() {
        let f = film();
        assert_eq!(f.query(120).unwrap_err().code, FRAME_OUT_OF_RANGE);
        let hueco = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    start: 62,
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(hueco.validate().unwrap_err().code, GAP_IN_TIMELINE);
        let solape = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    start: 58,
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(solape.validate().unwrap_err().code, OVERLAPPING_SHOTS);
        let repetido = Film {
            shots: vec![
                f.shots[0].clone(),
                Shot {
                    id: "A".into(),
                    ..f.shots[1].clone()
                },
            ],
            ..f.clone()
        };
        assert_eq!(repetido.validate().unwrap_err().code, DUPLICATE_SHOT_ID);
    }

    #[test]
    fn the_world_does_not_restart_at_the_cut() {
        let f = film();
        let b0 = f.query(60).unwrap();
        // The same world instant, with a single 120-frame camera.
        let mut continuo = f.clone();
        continuo.shots = vec![Shot {
            id: "X".into(),
            start: 0,
            end: 120,
            world_origin: 0,
            camera_end_cm: 200,
            subjects: Vec::new(),
            time_mapping: None,
        }];
        continuo.validate().unwrap();
        let x60 = continuo.query(60).unwrap();
        // The probe is at the same world point: the camera changes, not the world.
        assert_eq!(b0.probe, x60.probe);
        assert_eq!(b0.world_frame, x60.world_frame);
        // The camera does change: B0 travels its own lane from the origin.
        assert_ne!(b0.eye, x60.eye);
        // And the world does not restart: B0 is not where A0 was.
        let a0 = f.query(0).unwrap();
        assert_ne!(b0.probe, a0.probe);
    }

    #[test]
    fn assembly_measure_matches_v1_reading() {
        let f = film();
        // Shot A is a 60-frame v1 scene with the same camera.
        let b = Brief {
            preference: None,
            version: 1,
            shot: "puerto-01".into(),
            fps: 24,
            frames: 60,
            camera_end_cm: 200,
            candidate_ends_cm: vec![],
            keep_hidden_until: 1,
            max_visible_before_pct: 0,
            show_from: 3,
            min_visible_pct: 90,
            min_screen_pct: 3,
        };
        b.validate().unwrap();
        let e = b.evaluate_with_layout(200, Layout::puerto());
        for (local, m) in e.samples.iter().enumerate() {
            let q = f.query(local as u32).unwrap();
            assert_eq!(q.shot, "A");
            assert_eq!(q.local_frame, local as u32);
            assert_eq!(q.measurement.isolated_px, m.isolated_px);
            assert_eq!(q.measurement.visible_px, m.visible_px);
            assert_eq!(q.measurement.clipped, m.clipped);
            assert_eq!(q.measurement.diagnostic, m.diagnostic);
            assert_eq!(
                q.measurement.occlusion.map(|o| (o.by, o.depth_cm, o.px)),
                m.occlusion.map(|o| (o.by, o.depth_cm, o.px))
            );
        }
    }

    #[test]
    fn film_input_is_distinguished_from_v1() {
        // The film schema accepts neither a v1 scene nor vice versa.
        assert!(serde_json::from_str::<Film>(include_str!("../examples/puerto.json")).is_err());
        assert!(serde_json::from_str::<Brief>(include_str!("../examples/two-views.json")).is_err());
    }

    /// SAI-005 AC1: world rules evaluate on [0, 24) and [72, ...). With a cut at F60
    /// the reveal starts at B12 and with a cut at F64 at B8.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates the full assembly in release")]
    fn world_reveal_starts_at_b12_or_b8_per_cut() {
        let c60: Film =
            serde_json::from_str(include_str!("../examples/film-corte-60.json")).unwrap();
        let c64: Film =
            serde_json::from_str(include_str!("../examples/film-corte-64.json")).unwrap();
        c60.validate().unwrap();
        c64.validate().unwrap();
        let v60 = c60
            .report()
            .unwrap()
            .verdict
            .expect("hay reglas declaradas");
        let v64 = c64
            .report()
            .unwrap()
            .verdict
            .expect("hay reglas declaradas");
        assert_eq!(v60.clock, Clock::World);
        assert_eq!(
            v60.reveal_starts,
            vec![RevealStart {
                montage_frame: 72,
                shot: "B".into(),
                local_frame: 12,
                world_frame: 72,
            }]
        );
        assert_eq!(
            v64.reveal_starts,
            vec![RevealStart {
                montage_frame: 72,
                shot: "B".into(),
                local_frame: 8,
                world_frame: 72,
            }]
        );
        // The first breach is at that same world instant.
        let f60 = v60.first_failure.as_ref().expect("fails at the reveal");
        assert_eq!(
            (
                f60.montage_frame,
                f60.shot.as_str(),
                f60.local_frame,
                f60.world_frame
            ),
            (72, "B", 12, 72)
        );
        let f64 = v64.first_failure.as_ref().expect("fails at the reveal");
        assert_eq!(
            (
                f64.montage_frame,
                f64.shot.as_str(),
                f64.local_frame,
                f64.world_frame
            ),
            (72, "B", 8, 72)
        );
        // The world hidden window [0, 24) holds in both assemblies.
        assert_eq!(v60.hidden_max_pct, 0.0);
        assert_eq!(v64.hidden_max_pct, 0.0);
        // Same world instant, same probe: the local one changes, not the action.
        let q60 = c60.query(72).unwrap();
        let q64 = c64.query(72).unwrap();
        assert_eq!(q60.probe, q64.probe);
        assert_eq!((q60.local_frame, q64.local_frame), (12, 8));
        assert_eq!(q60.failure, Some(f60.reason));
        assert_eq!(q64.failure, Some(f64.reason));
    }

    /// SAI-005 AC2: with different world origins (0 and 30), the action event at world
    /// 72 and the assembly one at 72 resolve differently and the report shows the correct
    /// global and local instants.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates the full assembly in release")]
    fn action_and_assembly_events_resolve_differently() {
        let f: Film = serde_json::from_str(include_str!("../examples/film-relojes.json")).unwrap();
        f.validate().unwrap();
        let report = f.report().unwrap();
        assert_eq!(report.events.len(), 2);
        let accion = &report.events[0];
        assert_eq!(
            (accion.id.as_str(), accion.clock, accion.declared_at),
            ("accion-72", Clock::World, 72)
        );
        assert_eq!(
            (
                accion.montage_frame,
                accion.shot.as_str(),
                accion.local_frame,
                accion.world_frame
            ),
            (102, "B", 42, 72)
        );
        let assembly_event = &report.events[1];
        assert_eq!(
            (
                assembly_event.id.as_str(),
                assembly_event.clock,
                assembly_event.declared_at
            ),
            ("montaje-72", Clock::Montage, 72)
        );
        assert_eq!(
            (
                assembly_event.montage_frame,
                assembly_event.shot.as_str(),
                assembly_event.local_frame,
                assembly_event.world_frame
            ),
            (72, "B", 12, 42)
        );
        // Resolved coordinates coincide with the direct query.
        let q = f.query(accion.montage_frame).unwrap();
        assert_eq!(
            (q.shot.as_str(), q.local_frame, q.world_frame),
            ("B", 42, 72)
        );
        let q = f.query(assembly_event.montage_frame).unwrap();
        assert_eq!(
            (q.shot.as_str(), q.local_frame, q.world_frame),
            ("B", 12, 42)
        );
    }

    /// SAI-005 AC3: nonexistent reference, empty interval and out-of-take event are
    /// rejected with path and cause.
    #[test]
    fn interval_reference_and_out_of_take_give_path_and_cause() {
        let base: Film =
            serde_json::from_str(include_str!("../examples/film-relojes.json")).unwrap();
        base.validate().unwrap();
        // Nonexistent subject.
        let mut f = base.clone();
        f.events[0].subject = "otra".into();
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, UNKNOWN_REFERENCE);
        assert!(e.message.contains("$.events[0].subject"), "{}", e.message);
        assert!(e.message.contains("otra"), "{}", e.message);
        // Nonexistent shot.
        let mut f = base.clone();
        f.events[1].shot = Some("Z".into());
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, UNKNOWN_REFERENCE);
        assert!(e.message.contains("$.events[1].shot"), "{}", e.message);
        assert!(e.message.contains('Z'), "{}", e.message);
        // Empty hidden interval: [0, 0).
        let mut f = base.clone();
        f.rules.as_mut().unwrap().keep_hidden_until = 0;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(
            e.message.contains("$.rules.keep_hidden_until"),
            "{}",
            e.message
        );
        // The reveal overlaps the hidden interval.
        let mut f = base.clone();
        f.rules.as_mut().unwrap().show_from = 24;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(e.message.contains("$.rules.show_from"), "{}", e.message);
        // Reveal with no frames: the covered world ends before 90.
        let mut f = base.clone();
        f.rules.as_mut().unwrap().show_from = 90;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(e.message.contains("$.rules.show_from"), "{}", e.message);
        // Assembly event outside the take.
        let mut f = base.clone();
        f.events[1].at = 120;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EVENT_OUT_OF_RANGE);
        assert!(e.message.contains("$.events[1].at"), "{}", e.message);
        // World event in a world-clock gap.
        let mut f = base.clone();
        f.events[0].at = 95;
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EVENT_OUT_OF_RANGE);
        assert!(e.message.contains("$.events[0].at"), "{}", e.message);
        // Event bound to a shot not containing the instant.
        let mut f = base.clone();
        f.events[1].shot = Some("A".into());
        let e = f.validate().unwrap_err();
        assert_eq!(e.code, EVENT_OUT_OF_RANGE);
        assert!(e.message.contains("$.events[1].at"), "{}", e.message);
        assert!(e.message.contains('A'), "{}", e.message);
    }

    /// SAI-005 AC3: the aesthetic note is kept in the report, but does not change the
    /// geometric verdict.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates the full assembly in release")]
    fn aesthetic_note_does_not_change_verdict() {
        let con_notas: Film =
            serde_json::from_str(include_str!("../examples/film-relojes.json")).unwrap();
        let mut sin_notas = con_notas.clone();
        sin_notas.rules.as_mut().unwrap().note = None;
        for event in &mut sin_notas.events {
            event.note = None;
        }
        let v_con = con_notas
            .report()
            .unwrap()
            .verdict
            .expect("there are rules");
        let v_sin = sin_notas
            .report()
            .unwrap()
            .verdict
            .expect("there are rules");
        assert_eq!(v_con, v_sin);
        let report = con_notas.report().unwrap();
        assert_eq!(
            report.events[1].note.as_deref(),
            Some("El gesto debe leerse claro justo tras el corte")
        );
        assert_eq!(
            report.rules.expect("there are rules").note.as_deref(),
            Some("Paleta cálida en la revelación")
        );
    }

    /// With no declared rules there is no verdict: the SAI-001 reading is kept.
    #[test]
    fn no_rules_no_verdict_as_in_sai_001() {
        let f = film();
        let report = f.report().unwrap();
        assert!(report.rules.is_none());
        assert!(report.verdict.is_none());
        assert!(report.events.is_empty());
        assert_eq!(f.query(60).unwrap().failure, None);
    }

    /// SAI-006 in the assembly: with the declared rule, the report brings the cut's
    /// continuity with both shots and the four samples. In Puerto shot B's first frame
    /// fully covers the subject, so the verdict is indeterminate and does not certify if
    /// fully covers the subject, so the verdict is indeterminate and does not certify if
    /// direction was required; with free direction the same cut is allowed.
    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "mide fotogramas completos; se ejecuta en release"
    )]
    fn puerto_continuity_is_indeterminate_due_to_occlusion() {
        let mut exigir = film();
        exigir.continuity = Some(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: 0.25,
        });
        let informe = exigir.report().unwrap().continuity;
        assert_eq!(informe.len(), 1);
        let corte = &informe[0];
        assert_eq!(corte.from_shot, "A");
        assert_eq!(corte.to_shot, "B");
        assert_eq!(corte.frame_before_cut, Some(59));
        assert_eq!(corte.frame_after_cut, Some(60));
        assert!(corte.position_before_cut.is_some());
        assert!(corte.position_after_cut.is_some());
        assert_eq!(corte.threshold_px, 0.25);
        assert_eq!(corte.verdict, crate::planner::CutVerdict::Indeterminate);
        assert_eq!(corte.reason, Some("subject_covered"));
        assert!(!corte.certified);
        assert_eq!(corte.samples.len(), 4);
        let mut libre = exigir.clone();
        libre.continuity.as_mut().unwrap().preserve_direction = false;
        let corte = &libre.report().unwrap().continuity[0];
        assert_eq!(corte.verdict, crate::planner::CutVerdict::Indeterminate);
        assert!(corte.certified);
    }

    /// With no declared rule the report brings no continuity: the previous assembly
    /// reading is kept.
    #[test]
    fn no_continuity_rule_no_continuity_in_report() {
        let report = film().report().unwrap();
        assert!(report.continuity.is_empty());
        let v = serde_json::to_value(&report).unwrap();
        assert!(v.get("continuity").is_none());
    }

    #[test]
    fn negative_continuity_threshold_does_not_validate() {
        let mut f = film();
        f.continuity = Some(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: -1.0,
        });
        assert_eq!(f.validate().unwrap_err().code, INVALID_SCENE);
    }

    /// Repair example: two shots with rules and required continuity.
    fn repara() -> Film {
        serde_json::from_str(include_str!("../examples/film-repara.json")).unwrap()
    }

    /// SAI-096 P1 (pilot SAI-067): the patch `repair` selects at 450 cm
    /// carries reveal 96.68780061215567; serialized to JSON and parsed
    /// back it must reproduce bit-exact, or `check-film`'s exact measure
    /// equality fails on a 1-ULP parse difference. The in-process route
    /// always agreed; only the JSON round-trip drifted.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn sai096_repair_check_json_roundtrip_at_450() {
        let f: Film =
            serde_json::from_str(include_str!("../examples/film-repara-libre.json")).unwrap();
        let report = f.repair("B", &[450]).unwrap();
        assert_eq!(report.status, "proposed");
        let patch = report.patch.clone().expect("patch at 450");
        let FilmPatch::SetCameraEnd {
            end_cm, expected, ..
        } = &patch;
        assert_eq!(*end_cm, 450);
        let pilot_value: f64 = "96.68780061215567".parse().unwrap();
        assert_eq!(expected.reveal_min_pct.to_bits(), pilot_value.to_bits());
        // The prescribed flow travels through a JSON file: serialize the
        // patch exactly as the CLI publishes it, parse it back as
        // `check-film` does, and require the same bits and a passing check.
        let bytes = serde_json::to_vec(&patch).unwrap();
        let reparsed: FilmPatch = serde_json::from_slice(&bytes).unwrap();
        let FilmPatch::SetCameraEnd {
            expected: reparsed_expected,
            ..
        } = &reparsed;
        assert_eq!(
            reparsed_expected.reveal_min_pct.to_bits(),
            expected.reveal_min_pct.to_bits(),
            "serialized reveal must parse back bit-exact"
        );
        assert_eq!(
            reparsed_expected.hidden_max_pct.to_bits(),
            expected.hidden_max_pct.to_bits()
        );
        let check = f.check_film_patch(&reparsed, "B", &[450]).unwrap();
        assert!(check.measures_match, "{check:?}");
        assert!(check.passed, "{check:?}");
        assert_eq!(check.actual.reveal_min_pct, Some(expected.reveal_min_pct));
    }

    /// SAI-096 P1 battery: over the pilot's authorized ends the search
    /// selects 450 cm, and every end it proposes (450 alone, 500, 550,
    /// 900 alone) survives the repair -> JSON file -> check-film
    /// round-trip with measures matching. Ends the search discards
    /// propose no patch and certify nothing.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn sai096_repair_check_json_roundtrip_battery_of_ends() {
        let f: Film =
            serde_json::from_str(include_str!("../examples/film-repara-libre.json")).unwrap();
        let pilot_ends = [250, 300, 350, 400, 450, 500, 550, 600, 650, 700, 800];
        let report = f.repair("B", &pilot_ends).unwrap();
        let patch = report
            .patch
            .clone()
            .expect("the pilot ends propose a patch");
        let FilmPatch::SetCameraEnd { end_cm, .. } = &patch;
        assert_eq!(*end_cm, 450, "the search selects the closest eligible end");
        let bytes = serde_json::to_vec(&patch).unwrap();
        let reparsed: FilmPatch = serde_json::from_slice(&bytes).unwrap();
        let check = f.check_film_patch(&reparsed, "B", &pilot_ends).unwrap();
        assert!(check.measures_match && check.passed, "{check:?}");
        for end in [450_u16, 500, 550, 900] {
            let single = f.repair("B", &[end]).unwrap();
            assert_eq!(single.status, "proposed", "end {end} alone proposes");
            let patch = single.patch.expect("patch");
            let bytes = serde_json::to_vec(&patch).unwrap();
            let reparsed: FilmPatch = serde_json::from_slice(&bytes).unwrap();
            let check = f.check_film_patch(&reparsed, "B", &[end]).unwrap();
            assert!(check.measures_match && check.passed, "end {end}: {check:?}");
        }
    }

    fn candidate(report: &RepairReport, end_cm: u16) -> &RepairCandidate {
        report
            .candidates
            .iter()
            .find(|c| c.end_cm == end_cm)
            .unwrap_or_else(|| panic!("no candidate for {end_cm}"))
    }

    /// SAI-007 AC1: in `film-repara.json` the 550 cm candidate passes the whole film's
    /// visibility (world F72 at B42) but its internal displacements oppose A's and the cut
    /// does not certify: discarded with that cause. The 400 cm one does not even pass
    /// visibility and fails at F102 (world 72, local 42). The report identifies both. In
    /// Puerto's geometry no camera end changes the sign (shot B's clock, locked, fixes it)
    /// nor certifies the cut (shot B's entrance stays covered), so with no selectable
    /// candidate the search returns conflict.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn ac1_visible_reversing_candidate_discarded_with_cause_and_identified() {
        let f = repara();
        f.validate().unwrap();
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        assert_eq!(report.target_shot, "B");
        assert_eq!(report.locked_shots, vec!["A".to_string()]);
        assert_eq!(report.authorized_properties, vec![AUTHORIZED_PROPERTY]);
        assert_eq!(report.base_revision, f.revision());
        let visible = candidate(&report, 550);
        assert_eq!(visible.visibility_passed, Some(true));
        assert_eq!(visible.continuity_verdict, "indeterminate");
        assert_eq!(visible.continuity_reason, Some("subject_covered"));
        assert!(!visible.continuity_certified);
        assert!(!visible.eligible);
        assert_eq!(visible.disposition, "discarded");
        assert_eq!(visible.discard_code, Some("direction_not_certified"));
        assert!(visible.raw_dot_px2.is_some_and(|d| d < 0.0));
        assert!(
            visible
                .discard_detail
                .as_deref()
                .is_some_and(|d| d.contains("opuestos")),
            "{:?}",
            visible.discard_detail
        );
        let short_candidate = candidate(&report, 400);
        assert_eq!(short_candidate.visibility_passed, Some(false));
        assert_eq!(short_candidate.discard_code, Some("visibility_failed"));
        let fallo = short_candidate
            .first_failure
            .as_ref()
            .expect("fallo localizado");
        assert_eq!(
            (
                fallo.montage_frame,
                fallo.shot.as_str(),
                fallo.local_frame,
                fallo.world_frame,
                fallo.reason
            ),
            (102, "B", 42, 72, "occluded")
        );
        // With no candidate with sufficient evidence there is no patch: conflict.
        assert_eq!(report.status, "conflict");
        assert!(report.patch.is_none());
        assert!(report.candidates.iter().all(|c| !c.eligible));
        let conflicto = report.conflict.as_ref().expect("conflicto localizado");
        assert_eq!(
            conflicto.preserved_shots,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(conflicto.locked_shots, vec!["A".to_string()]);
        assert_eq!(conflicto.candidates_considered, 3);
        // The base was not written nor touched in memory.
        assert_eq!(f.shots[0].camera_end_cm, 200);
        assert_eq!(f.shots[1].camera_end_cm, 400);
        assert_eq!(f.shots[1].world_origin, 30);
    }

    /// SAI-007 AC2: with direction free as declared by the direction, the search proposes
    /// 550 cm and independent checking over the base reproduces the same measures via the
    /// full report. Touching A, the clock or the rule is rejected although the document is
    /// valid as JSON.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn ac2_check_reproduces_measures_and_rejects_intrusions() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        let antes = serde_json::to_vec(&f).unwrap();
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        assert_eq!(
            serde_json::to_vec(&f).unwrap(),
            antes,
            "the search does not write"
        );
        assert_eq!(report.status, "proposed");
        let patch = report.patch.clone().expect("parche propuesto");
        let FilmPatch::SetCameraEnd {
            shot,
            base_revision,
            end_cm,
            expected,
        } = &patch;
        assert_eq!(shot, "B");
        assert_eq!(base_revision, &f.revision());
        assert_eq!(*end_cm, 550);
        assert!(expected.visibility_passed);
        assert_eq!(expected.failed_frames, 0);
        assert_eq!(expected.continuity_verdict, "indeterminate");
        assert!(expected.continuity_certified);
        let chosen = candidate(&report, 550);
        assert_eq!(chosen.disposition, "selected");
        assert_eq!(
            candidate(&report, 900).disposition,
            "eligible",
            "valid but not chosen"
        );
        // Independent route: apply over the base and recompute with report().
        let check = f.check_film_patch(&patch, "B", &[400, 550, 900]).unwrap();
        assert!(check.measures_match, "{check:?}");
        assert!(check.selectable);
        assert!(check.passed);
        assert_eq!(check.actual.visibility_passed, Some(true));
        assert_eq!(check.actual.reveal_min_pct, Some(expected.reveal_min_pct));
        let aplicada = f.apply_film_patch(&patch, "B", &[400, 550, 900]).unwrap();
        assert_eq!(
            serde_json::to_value(&aplicada.shots[0]).unwrap(),
            serde_json::to_value(&f.shots[0]).unwrap(),
            "A intacto"
        );
        assert_eq!(aplicada.shots[1].world_origin, f.shots[1].world_origin);
        assert_eq!(
            serde_json::to_value(&aplicada.rules).unwrap(),
            serde_json::to_value(&f.rules).unwrap()
        );
        assert_eq!(
            serde_json::to_value(aplicada.continuity).unwrap(),
            serde_json::to_value(f.continuity).unwrap()
        );
        assert_eq!(aplicada.shots[1].camera_end_cm, 550);
        let veredicto = aplicada.report().unwrap().verdict.expect("there are rules");
        assert!(veredicto.passed);
        assert_eq!(veredicto.reveal_min_pct, expected.reveal_min_pct);
        // Touching A: the patch points at another shot and is rejected.
        let mut sobre_a = patch.clone();
        let FilmPatch::SetCameraEnd { shot, .. } = &mut sobre_a;
        *shot = "A".into();
        assert_eq!(
            f.apply_film_patch(&sobre_a, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            UNAUTHORIZED_SHOT
        );
        // Touching the clock or the rule in the document: another revision, old patch out.
        let mut reloj = f.clone();
        reloj.shots[1].world_origin = 31;
        assert_eq!(
            reloj
                .check_film_patch(&patch, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            STALE_REVISION
        );
        let mut regla = f.clone();
        regla.rules.as_mut().unwrap().min_visible_pct = 91;
        assert_eq!(
            regla
                .check_film_patch(&patch, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            STALE_REVISION
        );
        let mut plano_a = f.clone();
        plano_a.shots[0].camera_end_cm = 300;
        assert_eq!(
            plano_a
                .check_film_patch(&patch, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            STALE_REVISION
        );
        // A valid JSON with foreign fields is not a repair patch.
        let mut json = serde_json::to_value(&patch).unwrap();
        json["world_origin"] = serde_json::json!(60);
        assert!(serde_json::from_value::<FilmPatch>(json).is_err());
        let mut json = serde_json::to_value(&patch).unwrap();
        json["expected"]["min_visible_pct"] = serde_json::json!(1);
        assert!(serde_json::from_value::<FilmPatch>(json).is_err());
        // Unauthorized end, although the revision is current.
        let no_autorizado = FilmPatch::SetCameraEnd {
            shot: "B".into(),
            base_revision: f.revision(),
            end_cm: 500,
            expected: expected.clone(),
        };
        assert_eq!(
            f.apply_film_patch(&no_autorizado, "B", &[400, 550, 900])
                .unwrap_err()
                .code,
            END_NOT_ALLOWED
        );
    }

    /// SAI-007 AC2: the already-valid current candidate is kept with no patch.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn ac2_already_valid_base_gets_no_patch() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        f.shots[1].camera_end_cm = 550;
        let report = f.repair("B", &[550, 900]).unwrap();
        assert_eq!(report.status, "already_valid");
        assert!(report.patch.is_none());
        assert!(report.conflict.is_none());
        assert_eq!(candidate(&report, 550).disposition, "selected");
    }

    /// SAI-007 AC3: if every option is blocked (at Puerto's F60 cut none passes F72) both
    /// shots are kept and a located conflict with no patch is returned. With no rules nor
    /// shots are kept and a located conflict with no patch is returned. With no rules nor
    /// evidence nothing is labeled valid either.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn ac3_conflict_without_patch_and_evidence_is_not_valid() {
        let mut f: Film =
            serde_json::from_str(include_str!("../examples/film-corte-60.json")).unwrap();
        f.continuity = Some(ContinuityRule {
            preserve_direction: true,
            min_displacement_px: 0.25,
        });
        let antes = serde_json::to_vec(&f).unwrap();
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        assert_eq!(report.status, "conflict");
        assert!(report.patch.is_none());
        assert_eq!(serde_json::to_vec(&f).unwrap(), antes);
        for c in &report.candidates {
            assert_eq!(c.discard_code, Some("visibility_failed"), "{c:?}");
            let fallo = c.first_failure.as_ref().expect("fallo en F72");
            assert_eq!(
                (
                    fallo.montage_frame,
                    fallo.shot.as_str(),
                    fallo.local_frame,
                    fallo.world_frame
                ),
                (72, "B", 12, 72)
            );
        }
        let conflicto = report.conflict.as_ref().expect("conflicto localizado");
        assert_eq!(
            conflicto.preserved_shots,
            vec!["A".to_string(), "B".to_string()]
        );
        assert_eq!(conflicto.candidates_considered, 3);
        // With no declared rules there is no visibility evidence: conflict.
        let sin_reglas = film();
        let report = sin_reglas.repair("B", &[400, 550]).unwrap();
        assert_eq!(report.status, "conflict");
        assert!(report.patch.is_none());
        for c in &report.candidates {
            assert_eq!(c.visibility_passed, None);
            assert!(!c.eligible);
            assert_eq!(c.discard_code, Some("missing_rules"));
        }
    }

    /// SAI-007 AC4: the diagnosis distinguishes shot, revision and global and local
    /// instant, and the client recovers both sides of the cut with `frame` queries over
    /// the patched film, with no video.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn ac4_diagnosis_locates_and_cut_recovered_by_frames() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        let report = f.repair("B", &[400, 550, 900]).unwrap();
        let d = &report.diagnosis;
        assert_eq!(d.shot, "B");
        assert_eq!(d.base_revision, f.revision());
        assert_eq!(d.end_cm, 400);
        assert_eq!(
            (d.montage_frame, d.local_frame, d.world_frame, d.reason),
            (Some(102), Some(42), Some(72), Some("occluded"))
        );
        assert_eq!(
            (
                d.cut_before.montage_frame,
                d.cut_before.shot.as_str(),
                d.cut_before.local_frame,
                d.cut_before.world_frame
            ),
            (59, "A", 59, 59)
        );
        assert_eq!(
            (
                d.cut_after.montage_frame,
                d.cut_after.shot.as_str(),
                d.cut_after.local_frame,
                d.cut_after.world_frame
            ),
            (60, "B", 0, 30)
        );
        let bytes = serde_json::to_string(d).unwrap();
        assert!(bytes.len() < 768, "diagnosis of {} bytes", bytes.len());
        assert!(!bytes.contains("samples"), "sin muestras completas");
        // Both sides of the junction, recovered by frame after the patch.
        let patch = report.patch.clone().expect("parche propuesto");
        let aplicada = f.apply_film_patch(&patch, "B", &[400, 550, 900]).unwrap();
        let antes = aplicada.query(59).unwrap();
        let despues = aplicada.query(60).unwrap();
        assert_eq!((antes.shot.as_str(), antes.local_frame), ("A", 59));
        assert_eq!((despues.shot.as_str(), despues.local_frame), ("B", 0));
        assert_eq!(despues.world_frame, 30);
        let continuity = aplicada
            .continuity_of(
                &ContinuityRule {
                    preserve_direction: false,
                    min_displacement_px: 0.25,
                },
                &aplicada.shots[0],
                &aplicada.shots[1],
            )
            .unwrap();
        assert_eq!(continuity.samples.len(), 4);
        // Each sample coincides with the frame query of its instant.
        for (sample, montage) in continuity.samples.iter().zip([58u32, 59, 60, 61]) {
            let frame = aplicada.query(montage).unwrap();
            assert_eq!(sample.montage_frame, montage);
            assert_eq!(sample.shot, frame.shot);
            assert_eq!(sample.local_frame, frame.local_frame);
            assert_eq!(sample.world_frame, frame.world_frame);
            assert_eq!(sample.isolated_px, frame.measurement.isolated_px);
            assert_eq!(sample.visible_px, frame.measurement.visible_px);
        }
        assert_eq!(continuity.samples[2].shot, "B");
        assert_eq!(continuity.samples[2].camera_end_cm, 550);
        assert_eq!(continuity.samples[1].camera_end_cm, 200);
    }

    /// Unknown target, no previous cut or impossible list: identifiable error, never a
    /// conflict disguised as valid.
    #[test]
    fn unauthorized_target_or_list_rejected() {
        let f = repara();
        assert_eq!(f.repair("Z", &[550]).unwrap_err().code, UNKNOWN_REFERENCE);
        assert_eq!(f.repair("A", &[550]).unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(f.repair("B", &[]).unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(f.repair("B", &[901]).unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(
            f.repair("B", &[400; 25]).unwrap_err().code,
            INVALID_ARGUMENT
        );
        assert_eq!(parse_candidate_ends("550,900").unwrap(), vec![550, 900]);
        assert_eq!(parse_candidate_ends("").unwrap_err().code, INVALID_ARGUMENT);
        assert_eq!(
            parse_candidate_ends("550,").unwrap_err().code,
            INVALID_ARGUMENT
        );
    }

    /// SAI-010 AC1: the input supported by El paso's script reproduces its 13 contiguous
    /// shots, 960 frames and exact 40 s; F575 is from S08, F576 opens S09 and F959 closes S13.
    /// shots, 960 frames and exact 40 s; F575 is from S08, F576 opens S09 and F959 closes S13.
    #[test]
    fn el_paso_from_script_is_13_shots_and_exact_40_seconds() {
        let guion: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/paso/guion.json")).unwrap();
        let esperado: Vec<(String, u32, u32)> = guion["shots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap().to_string(),
                    s["start"].as_u64().unwrap() as u32,
                    s["end"].as_u64().unwrap() as u32,
                )
            })
            .collect();
        let f: Film = serde_json::from_str(include_str!("../examples/paso.json")).unwrap();
        f.validate().unwrap();
        let actual: Vec<(String, u32, u32)> = f
            .shots
            .iter()
            .map(|s| (s.id.to_string(), s.start, s.end))
            .collect();
        assert_eq!(actual, esperado);
        assert_eq!(f.shots.len(), 13);
        assert_eq!(f.frames(), 960);
        assert_eq!(
            f.rate(),
            FrameRate {
                numerator: 24,
                denominator: 1
            }
        );
        assert_eq!(
            f.duration(),
            TimeFraction {
                numerator: 40,
                denominator: 1
            }
        );
        let f575 = f.locate(575).unwrap();
        assert_eq!(f575.shot.id, "S08");
        assert_eq!(f575.local_frame, 95);
        let f576 = f.locate(576).unwrap();
        assert_eq!(f576.shot.id, "S09");
        assert_eq!(f576.local_frame, 0);
        let f959 = f.locate(959).unwrap();
        assert_eq!(f959.shot.id, "S13");
        assert_eq!(f959.local_frame, 71);
        let report = f.report().unwrap();
        assert_eq!(report.frames, 960);
        assert_eq!(report.shots.len(), 13);
        assert_eq!(
            report.duration,
            TimeFraction {
                numerator: 40,
                denominator: 1
            }
        );
        assert_eq!(
            report.shots[7].end_time,
            TimeFraction {
                numerator: 24,
                denominator: 1
            }
        );
        assert_eq!(
            report.shots[12].end_time,
            TimeFraction {
                numerator: 40,
                denominator: 1
            }
        );
    }

    /// SAI-010 AC2: rate 24000/1001 is stored and reopened exactly and frame F24000's
    /// start is 1001 s by whole arithmetic, with no float.
    #[test]
    fn rate_24000_1001_kept_and_f24000_starts_at_1001s() {
        let f: Film = serde_json::from_str(include_str!("../examples/ritmo-23976.json")).unwrap();
        f.validate().unwrap();
        assert_eq!(
            f.rate(),
            FrameRate {
                numerator: 24000,
                denominator: 1001
            }
        );
        let texto = serde_json::to_string(&f).unwrap();
        assert!(texto.contains("\"numerator\":24000"), "{texto}");
        assert!(texto.contains("\"denominator\":1001"), "{texto}");
        let reabierta: Film = serde_json::from_str(&texto).unwrap();
        assert_eq!(reabierta.frame_rate, f.frame_rate);
        assert_eq!(reabierta.rate(), f.rate());
        assert_eq!(
            f.time_at_frame(24000),
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(
            f.time_at_frame(0),
            TimeFraction {
                numerator: 0,
                denominator: 1
            }
        );
        for frame in [1u64, 1001, 23999, 24000, 24001, 999_983] {
            let t = f.time_at_frame(frame);
            // Exact whole identity: t == frame * 1001 / 24000.
            assert_eq!(
                t.numerator * 24000,
                u128::from(frame) * 1001 * u128::from(t.denominator),
                "fotograma {frame}"
            );
        }
        let q = f.query(24000).unwrap();
        assert_eq!(q.shot, "L1");
        assert_eq!(q.frame_rate, f.rate());
        assert_eq!(
            q.montage_time,
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(
            q.world_time_fraction,
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(q.world_time, 1001.0);
    }

    /// SAI-010 AC3: null rate, out-of-budget range, overlap and empty cut produce
    /// located errors by path and code.
    #[test]
    fn null_rate_budget_overlap_and_empty_cut_located() {
        let base = film();
        let mut nula = base.clone();
        nula.fps = 0;
        nula.frame_rate = None;
        let e = nula.validate().unwrap_err();
        assert_eq!(e.code, INVALID_SCENE);
        assert!(e.message.contains("$.fps"), "{}", e.message);

        let mut num_cero = base.clone();
        num_cero.frame_rate = Some(FrameRate {
            numerator: 0,
            denominator: 1001,
        });
        let e = num_cero.validate().unwrap_err();
        assert_eq!(e.code, INVALID_FRAME_RATE);
        assert!(
            e.message.contains("$.frame_rate.numerator"),
            "{}",
            e.message
        );

        let mut den_cero = base.clone();
        den_cero.frame_rate = Some(FrameRate {
            numerator: 24000,
            denominator: 0,
        });
        let e = den_cero.validate().unwrap_err();
        assert_eq!(e.code, INVALID_FRAME_RATE);
        assert!(
            e.message.contains("$.frame_rate.denominator"),
            "{}",
            e.message
        );

        let mut enorme = base.clone();
        enorme.shots[1].end = MAX_FRAMES + 1;
        let e = enorme.validate().unwrap_err();
        assert_eq!(e.code, FRAME_BUDGET_EXCEEDED);
        assert!(e.message.contains("$.shots[1].end"), "{}", e.message);

        let mut mundo = base.clone();
        mundo.shots[0].world_origin = u32::MAX;
        let e = mundo.validate().unwrap_err();
        assert_eq!(e.code, FRAME_BUDGET_EXCEEDED);
        assert!(
            e.message.contains("$.shots[0].world_origin"),
            "{}",
            e.message
        );

        let mut solape = base.clone();
        solape.shots[1].start = 58;
        let e = solape.validate().unwrap_err();
        assert_eq!(e.code, OVERLAPPING_SHOTS);
        assert!(e.message.contains("$.shots[1].start"), "{}", e.message);

        let mut vacio = base.clone();
        vacio.shots[1].end = vacio.shots[1].start;
        let e = vacio.validate().unwrap_err();
        assert_eq!(e.code, EMPTY_INTERVAL);
        assert!(e.message.contains("$.shots[1].end"), "{}", e.message);
    }

    /// The v1 input with whole `fps` stays valid as is, its effective rate is the fraction
    /// over 1 and its serialized form gains no rational field.
    /// over 1 and its serialized form gains no rational field.
    #[test]
    fn v1_input_keeps_rate_and_shape() {
        let f = film();
        assert_eq!(f.frame_rate, None);
        assert_eq!(
            f.rate(),
            FrameRate {
                numerator: 24,
                denominator: 1
            }
        );
        let texto = serde_json::to_string(&f).unwrap();
        assert!(texto.contains("\"fps\":24"), "{texto}");
        assert!(!texto.contains("frame_rate"), "{texto}");
        let reabierta: Film = serde_json::from_str(&texto).unwrap();
        assert_eq!(reabierta.rate(), f.rate());
        assert_eq!(
            reabierta.duration(),
            TimeFraction {
                numerator: 5,
                denominator: 1
            }
        );
    }

    /// SAI-043 (AC1/AC3): concept identifiers read the real v1 fixtures and serialize
    /// transparently, without changing a byte of the declared shape.
    /// transparently, without changing a byte of the declared shape.
    #[test]
    fn typed_ids_read_v1_and_serialize_transparently() {
        let f = load("examples/two-views.json").unwrap();
        assert_eq!(f.film, "puerto-corte");
        assert_eq!(f.subject, "probe");
        assert_eq!(f.shots[0].id, "A");
        assert_eq!(f.shots[1].id, "B");
        let texto = serde_json::to_string(&f).unwrap();
        assert!(texto.contains("\"film\":\"puerto-corte\""), "{texto}");
        assert!(texto.contains("\"id\":\"A\""), "{texto}");
        assert!(texto.contains("\"id\":\"B\""), "{texto}");
        assert!(
            !texto.contains("\"0\":"),
            "sin envoltura de objeto: {texto}"
        );
        let reabierta: Film = serde_json::from_str(&texto).unwrap();
        assert_eq!(serde_json::to_string(&reabierta).unwrap(), texto);

        let relojes = load("examples/film-relojes.json").unwrap();
        assert_eq!(relojes.film, "puerto-relojes");
        assert_eq!(relojes.events[0].id, "accion-72");
        assert_eq!(relojes.events[0].subject, "probe");
        assert_eq!(relojes.events[1].shot, Some(ShotId::from("B")));
        let texto = serde_json::to_string(&relojes).unwrap();
        assert!(texto.contains("\"shot\":\"B\""), "{texto}");

        // The JSON schema still declares bare strings and integers: generated evidence does
        // not change because of the wrappers.
        let esquema = serde_json::to_value(schemars::schema_for!(Film)).unwrap();
        assert_eq!(esquema["properties"]["film"]["type"], "string");
        let plano = &esquema["$defs"]["Shot"]["properties"];
        assert_eq!(plano["id"]["type"], "string");
        assert_eq!(plano["start"]["type"], "integer");
    }

    /// SAI-043 (AC1/AC2): intervals `[start, end)` and conversions between the three
    /// clocks, at F0, at the cut boundary and in the displaced world of the clock example
    /// (shot B: assembly [60, 120), world [30, 90)).
    /// (shot B: assembly [60, 120), world [30, 90)).
    #[test]
    fn intervals_and_clocks_at_boundaries() {
        let f = load("examples/film-relojes.json").unwrap();
        let (a, b) = (&f.shots[0], &f.shots[1]);
        assert_eq!(a.montage_interval().len(), 60);
        assert!(!a.montage_interval().is_empty());
        assert!(FrameInterval { start: 5, end: 5 }.is_empty());
        assert!(a.montage_interval().contains(0)); // F0 incluido
        assert!(a.montage_interval().contains(59));
        assert!(!a.montage_interval().contains(60)); // fin exclusivo: ya es B
        assert_eq!(b.world_interval().len(), 60);

        assert_eq!(a.local_of_montage(MontageFrame(0)), Some(LocalFrame(0)));
        assert_eq!(b.local_of_montage(MontageFrame(59)), None);
        assert_eq!(b.local_of_montage(MontageFrame(60)), Some(LocalFrame(0)));
        assert_eq!(b.local_of_montage(MontageFrame(119)), Some(LocalFrame(59)));
        assert_eq!(b.local_of_montage(MontageFrame(120)), None);
        assert_eq!(b.montage_of_local(LocalFrame(0)), Some(MontageFrame(60)));
        assert_eq!(b.montage_of_local(LocalFrame(59)), Some(MontageFrame(119)));
        assert_eq!(b.montage_of_local(LocalFrame(60)), None);

        assert_eq!(b.world_of_local(LocalFrame(0)), Some(WorldFrame(30)));
        assert_eq!(b.world_of_local(LocalFrame(59)), Some(WorldFrame(89)));
        assert_eq!(b.world_of_local(LocalFrame(60)), None);
        assert_eq!(b.local_of_world(WorldFrame(29)), None);
        assert_eq!(b.local_of_world(WorldFrame(30)), Some(LocalFrame(0)));
        assert_eq!(b.local_of_world(WorldFrame(89)), Some(LocalFrame(59)));
        assert_eq!(b.local_of_world(WorldFrame(90)), None);
        // The inverse composes: world 72 is assembly 102 (local 42).
        assert_eq!(b.montage_of_world(WorldFrame(72)), Some(MontageFrame(102)));
        assert_eq!(b.montage_of_world(WorldFrame(90)), None);

        // Placement exposes the same frame on the three clocks.
        let primero = f.locate(0).unwrap();
        assert_eq!(primero.montage(), MontageFrame(0));
        assert_eq!(primero.local(), LocalFrame(0));
        assert_eq!(primero.world(), WorldFrame(0));
        let tras_corte = f.locate(60).unwrap();
        assert_eq!(tras_corte.montage(), MontageFrame(60));
        assert_eq!(tras_corte.local(), LocalFrame(0));
        assert_eq!(tras_corte.world(), WorldFrame(30));
        assert_eq!(tras_corte.shot.id, "B");
    }

    /// SAI-043 (AC2): exact instants at rate limits — whole 24/1, whole 25/1 with no 24,
    /// and rational 24000/1001.
    #[test]
    fn exact_times_at_rate_limits() {
        let f = film(); // two-views a 24 fps enteros
        assert_eq!(
            f.time_at_frame(0),
            TimeFraction {
                numerator: 0,
                denominator: 1
            }
        );
        assert_eq!(
            f.time_at_frame(24),
            TimeFraction {
                numerator: 1,
                denominator: 1
            }
        );
        assert_eq!(
            f.time_at_frame(60),
            TimeFraction {
                numerator: 5,
                denominator: 2
            }
        );
        assert_eq!(
            f.duration(),
            TimeFraction {
                numerator: 5,
                denominator: 1
            }
        );

        let mut a25 = film();
        a25.fps = 25;
        assert_eq!(
            a25.time_at_frame(25),
            TimeFraction {
                numerator: 1,
                denominator: 1
            }
        );
        assert_eq!(
            a25.time_at_frame(50),
            TimeFraction {
                numerator: 2,
                denominator: 1
            }
        );

        let ritmo = load("examples/ritmo-23976.json").unwrap();
        assert_eq!(ritmo.film, "ritmo-23976");
        assert_eq!(
            ritmo.time_at_frame(24000),
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
        assert_eq!(
            FrameRate {
                numerator: 30000,
                denominator: 1001
            }
            .time_at(30000),
            TimeFraction {
                numerator: 1001,
                denominator: 1
            }
        );
    }

    /// SAI-043 (AC2): declared travel in centimeters reaches meters via the typed
    /// conversion, without leaving v1's whole integer.
    #[test]
    fn shot_centimeters_in_meters() {
        let f = film();
        assert_eq!(f.shots[0].camera_end_cm, 200);
        assert_eq!(f.shots[0].camera_end_m(), 2.0);
        assert_eq!(f.shots[1].camera_end_cm, 400);
        assert_eq!(f.shots[1].camera_end_m(), 4.0);
    }

    // --- SAI-046 seams: synthetic observation/assessment/repair, no rendering ---

    fn synthetic_observation(
        montage: u32,
        shot: &str,
        local: u32,
        world: u32,
        visible_px: u32,
    ) -> AssemblyFrameObservation {
        AssemblyFrameObservation {
            montage: MontageFrame(montage),
            shot: ShotId::from(shot),
            local: LocalFrame(local),
            world: WorldFrame(world),
            measurement: ShotMeasurement {
                isolated_px: 200_000,
                visible_px,
                clipped: false,
                diagnostic: Diagnostic::Clear,
                occlusion: None,
            },
        }
    }

    fn synthetic_rules() -> FilmRules {
        FilmRules {
            clock: Clock::World,
            keep_hidden_until: 24,
            max_visible_before_pct: 0,
            show_from: 72,
            min_visible_pct: 90,
            min_screen_pct: 1,
            note: None,
        }
    }

    #[test]
    fn synthetic_assembly_assessment_without_rendering() {
        // A(0..60, world 0..) then B(montage 60.., world 20..): the world
        // reveal at 72 falls on B local 52 / montage 112.
        let subject = ActorId::from(PROBE_SUBJECT);
        let clean = vec![
            synthetic_observation(0, "A", 0, 0, 0),
            synthetic_observation(1, "A", 1, 1, 0),
            synthetic_observation(60, "B", 0, 20, 0),
            synthetic_observation(112, "B", 52, 72, 200_000),
        ];
        let verdict = assess_assembly(&clean, &synthetic_rules(), &subject);
        assert!(verdict.passed);
        assert_eq!(verdict.failed_frames, 0);
        assert_eq!(verdict.hidden_max_pct, 0.0);
        assert_eq!(verdict.reveal_min_pct, 100.0);
        assert_eq!(
            verdict.reveal_starts,
            vec![RevealStart {
                montage_frame: 112,
                shot: "B".into(),
                local_frame: 52,
                world_frame: 72,
            }]
        );
        assert_eq!(verdict.provenance(), Provenance::Evaluated);
        assert_eq!(clean[0].provenance(), Provenance::Measured);
        assert_eq!(clean[0].measurement.provenance(), Provenance::Measured);
        assert_eq!(synthetic_rules().provenance(), Provenance::Declared);

        // Same positions, one early-revealed hidden frame: the failure
        // is located on all three clocks without measuring anything.
        let early = vec![
            synthetic_observation(0, "A", 0, 0, 0),
            synthetic_observation(1, "A", 1, 1, 100_000),
            synthetic_observation(112, "B", 52, 72, 200_000),
        ];
        let verdict = assess_assembly(&early, &synthetic_rules(), &subject);
        assert!(!verdict.passed);
        assert_eq!(verdict.failed_frames, 1);
        assert_eq!(verdict.hidden_max_pct, 50.0);
        assert_eq!(
            verdict.first_failure,
            Some(FailurePoint {
                montage_frame: 1,
                shot: "A".into(),
                local_frame: 1,
                world_frame: 1,
                reason: "early_reveal",
            })
        );
    }

    fn synthetic_continuity(
        verdict: CutVerdict,
        certified: bool,
        reason: Option<&'static str>,
    ) -> CutContinuity {
        CutContinuity {
            from_shot: "A".into(),
            to_shot: "B".into(),
            frame_before_cut: Some(59),
            frame_after_cut: Some(60),
            position_before_cut: None,
            position_after_cut: None,
            // Both internal displacements keep their sense (raw dot > 0):
            // an inference that must not certify anything by itself.
            displacement_before: Some(Displacement {
                from_frame: 58,
                to_frame: 59,
                dx_px: 1.0,
                dy_px: 0.0,
                magnitude_px: 1.0,
            }),
            displacement_after: Some(Displacement {
                from_frame: 60,
                to_frame: 61,
                dx_px: 1.0,
                dy_px: 0.0,
                magnitude_px: 1.0,
            }),
            threshold_px: CUT_DISPLACEMENT_THRESHOLD_PX,
            direction_required: true,
            verdict,
            reason,
            certified,
            samples: Vec::new(),
        }
    }

    #[test]
    fn repair_evidence_requires_evaluated_verdicts_not_raw_sense() {
        let preserved = synthetic_continuity(CutVerdict::Preserved, true, None);
        let inverted = synthetic_continuity(CutVerdict::Inverted, false, None);
        let indeterminate =
            synthetic_continuity(CutVerdict::Indeterminate, false, Some("below_threshold"));

        assert_eq!(
            repair_evidence(Some(true), &preserved),
            RepairEvidence::Eligible
        );
        // Indeterminate with same-sense raw displacements: not eligible.
        assert_eq!(
            repair_evidence(Some(true), &indeterminate),
            RepairEvidence::DirectionNotCertified
        );
        assert!(!RepairEvidence::DirectionNotCertified.allows_patch());
        assert_eq!(
            repair_evidence(Some(true), &inverted),
            RepairEvidence::DirectionInverted
        );
        // No declared rules: no visibility evidence, whatever the cut says.
        assert_eq!(
            repair_evidence(None, &preserved),
            RepairEvidence::MissingRules
        );
        // Failed visibility dominates even a preserved cut.
        assert_eq!(
            repair_evidence(Some(false), &preserved),
            RepairEvidence::VisibilityFailed
        );
        assert_eq!(preserved.provenance(), Provenance::Evaluated);
    }

    #[test]
    fn synthetic_repair_selection_picks_closest_eligible() {
        let candidates = [
            RepairObservation {
                end_cm: 450,
                evidence: RepairEvidence::DirectionNotCertified,
            },
            RepairObservation {
                end_cm: 550,
                evidence: RepairEvidence::Eligible,
            },
            RepairObservation {
                end_cm: 500,
                evidence: RepairEvidence::Eligible,
            },
        ];
        // The closest end overall (450) is ineligible; 500 wins among eligible.
        let chosen = select_repair_candidate(400, &candidates).expect("eligible candidate");
        assert_eq!(candidates[chosen].end_cm, 500);
        // Tie on distance: the smallest end wins.
        let tied = [
            RepairObservation {
                end_cm: 500,
                evidence: RepairEvidence::Eligible,
            },
            RepairObservation {
                end_cm: 300,
                evidence: RepairEvidence::Eligible,
            },
        ];
        assert_eq!(
            tied[select_repair_candidate(400, &tied).unwrap()].end_cm,
            300
        );
        // Nothing eligible: no selection (a conflict, never a guess).
        assert_eq!(select_repair_candidate(400, &candidates[..1]), None);
        assert_eq!(select_repair_candidate(400, &[]), None);
    }

    #[test]
    fn typed_timeline_core_and_primitive_adapters_agree() {
        let f = film();
        // Typed core and primitive adapter locate the same frame.
        let typed = f.locate_montage(MontageFrame(60)).unwrap();
        let adapter = f.locate(60).unwrap();
        assert_eq!(typed.montage(), MontageFrame(60));
        assert_eq!(typed.local(), LocalFrame(0));
        assert_eq!(typed.world(), WorldFrame(60));
        assert_eq!(adapter.montage(), typed.montage());
        assert_eq!(adapter.local_frame, typed.local_frame);
        assert_eq!(adapter.world_frame, typed.world_frame);
        // Query likewise, F59/F60 across the cut.
        let a59 = f.query_montage(MontageFrame(59)).unwrap();
        assert_eq!(
            (a59.shot.as_str(), a59.local_frame, a59.world_frame),
            ("A", 59, 59)
        );
        assert_eq!(a59.measurement.provenance(), Provenance::Measured);

        // ClockValue keeps the declared clock attached to the position.
        let world = Clock::World.value(MontageFrame(112), WorldFrame(72));
        assert_eq!(world.clock(), Clock::World);
        assert_eq!(world.get(), 72);
        assert_eq!(world.world(), Some(WorldFrame(72)));
        assert_eq!(world.montage(), None);
        let montage = Clock::Montage.value(MontageFrame(112), WorldFrame(72));
        assert_eq!(montage.clock(), Clock::Montage);
        assert_eq!(montage.montage(), Some(MontageFrame(112)));

        // Typed interval containment at the cut boundary, both clocks.
        let b = &f.shots[1];
        assert!(!b.montage_interval().contains_montage(MontageFrame(59)));
        assert!(b.montage_interval().contains_montage(MontageFrame(60)));
        assert!(b.world_interval().contains_world(WorldFrame(60)));
        assert!(!b.world_interval().contains_world(WorldFrame(59)));
        assert_eq!(
            b.world_of_montage(MontageFrame(60)),
            Some(WorldFrame(b.world_origin))
        );
        assert_eq!(f.provenance(), Provenance::Declared);
    }

    /// SAI-048: the film loaders read bounded before parsing; an
    /// oversized input is named with the budget code even when its
    /// content is not JSON at all (size is decided first).
    #[test]
    fn oversized_film_input_is_rejected_before_parsing() {
        let dir = std::env::temp_dir().join(format!("sai048-film-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grande.json");
        fs::write(&path, "this is not JSON and is larger than the test cap").unwrap();
        let err = read_bytes_bounded(path.to_str().unwrap(), 8, INVALID_SCENE).unwrap_err();
        assert_eq!(err.code, INPUT_TOO_LARGE, "{err}");
        assert_eq!(MAX_INPUT_BYTES, 16 * 1024 * 1024);
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-048: a pre-cancelled token aborts the repair search at
    /// the first charged frame: no report, no patch, nothing charged.
    #[test]
    fn cancelled_repair_certifies_nothing() {
        let f = repara();
        let ctx = OperationContext::new(1_000_000);
        ctx.token().cancel();
        let err = f
            .repair_with_ctx("B", &[400, 550, 900], &ctx)
            .expect_err("a cancelled search proposes nothing");
        assert_eq!(err.code, OPERATION_CANCELLED, "{err}");
        assert_eq!(ctx.used(), 0);
    }

    /// SAI-048: repair and its independent check are two parts of
    /// one operation under one budget. A budget that fits the
    /// repair alone (plus ten frames) rejects the check with the
    /// budget code instead of certifying it from a partial recheck.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "evaluates full candidates in release")]
    fn shared_budget_spans_repair_and_check() {
        let mut f = repara();
        f.continuity.as_mut().unwrap().preserve_direction = false;
        let ctx = OperationContext::new(1_000_000);
        let repair = f.repair_with_ctx("B", &[400, 550, 900], &ctx).unwrap();
        let patch = repair.patch.clone().expect("proposed patch");
        let used = ctx.used();
        assert!(used > 0, "the repair charged its sweeps");
        let ctx2 = OperationContext::new(used + 10);
        f.repair_with_ctx("B", &[400, 550, 900], &ctx2)
            .expect("the repair alone fits the derived budget");
        assert_eq!(ctx2.used(), used, "the same search charges the same");
        let err = f
            .check_film_patch_with_ctx(&patch, "B", &[400, 550, 900], &ctx2)
            .expect_err("the check is a second part of the same operation");
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");
    }

    // ---- SAI-076: time mapping over the one world clock ----

    fn seg(
        local_start: u32,
        local_end: u32,
        num: i64,
        den: u32,
        world_at_start: i64,
    ) -> TimeSegment {
        TimeSegment {
            local_start,
            local_end,
            rate: TimeRate {
                numerator: num,
                denominator: den,
            },
            world_at_start,
        }
    }

    fn mapping(interpolation: Interpolation, segments: Vec<TimeSegment>) -> ShotTimeMapping {
        ShotTimeMapping {
            interpolation,
            segments,
        }
    }

    /// Shot A of the two-view example (frames 0..60, origin 0) with
    /// the given mapping declared.
    fn mapped_a(m: ShotTimeMapping) -> Film {
        let mut f = film();
        f.shots[0].time_mapping = Some(m);
        f
    }

    #[test]
    fn sai076_identity_mapping_equals_legacy_everywhere() {
        let legacy = film();
        let mapped = mapped_a(mapping(Interpolation::Hold, vec![seg(0, 60, 1, 1, 0)]));
        mapped.validate().unwrap();
        for frame in 0..legacy.frames() {
            let a = legacy.query(frame).unwrap();
            let b = mapped.query(frame).unwrap();
            assert!(same(&a, &b), "frame {frame}");
            assert_eq!(a.montage_time, b.montage_time, "frame {frame}");
            assert_eq!(
                a.world_time_fraction, b.world_time_fraction,
                "frame {frame}"
            );
        }
        assert_eq!(
            mapped.shots[0].world_interval(),
            legacy.shots[0].world_interval()
        );
        for local in 0..60 {
            assert_eq!(
                mapped.shots[0].world_of_local(LocalFrame(local)),
                legacy.shots[0].world_of_local(LocalFrame(local))
            );
            assert_eq!(
                mapped.shots[0].local_of_world(WorldFrame(local)),
                legacy.shots[0].local_of_world(WorldFrame(local))
            );
        }
        assert_eq!(mapped.report().unwrap().shots[0].world_end, 60);
    }

    #[test]
    fn sai076_slow_known_answers_per_interpolation() {
        let cases = [
            (Interpolation::Hold, vec![0, 0, 0, 0, 1, 1, 1, 1]),
            (Interpolation::Nearest, vec![0, 0, 1, 1, 1, 1, 2, 2]),
            (Interpolation::Linear, vec![0, 0, 0, 0, 1, 1, 1, 1]),
        ];
        for (interpolation, expected) in cases {
            let f = mapped_a(mapping(interpolation, vec![seg(0, 60, 1, 4, 0)]));
            f.validate().unwrap();
            for (local, want) in expected.iter().enumerate() {
                assert_eq!(
                    f.shots[0].world_of_local(LocalFrame(local as u32)),
                    Some(WorldFrame(*want)),
                    "{interpolation:?} local {local}"
                );
            }
            // The exact position is interpolation-independent.
            assert_eq!(
                f.shots[0].exact_world_of_local(LocalFrame(5)),
                Some(ExactWorldPosition {
                    numerator: 5,
                    denominator: 4,
                })
            );
        }
    }

    #[test]
    fn sai076_freeze_segment_holds_one_world_frame() {
        let f = mapped_a(mapping(
            Interpolation::Hold,
            vec![
                seg(0, 10, 1, 1, 0),
                seg(10, 20, 0, 1, 10),
                seg(20, 60, 1, 1, 10),
            ],
        ));
        f.validate().unwrap();
        for local in 10..20 {
            assert_eq!(
                f.shots[0].world_of_local(LocalFrame(local)),
                Some(WorldFrame(10)),
                "frozen local {local}"
            );
        }
        assert_eq!(
            f.shots[0].world_of_local(LocalFrame(20)),
            Some(WorldFrame(10))
        );
        assert_eq!(
            f.shots[0].world_of_local(LocalFrame(21)),
            Some(WorldFrame(11))
        );
        assert!(f.shots[0].mapping_discontinuities().is_empty());
    }

    #[test]
    fn sai076_reverse_reads_stored_world_backwards() {
        let f = mapped_a(mapping(
            Interpolation::Hold,
            vec![
                seg(0, 10, 1, 1, 0),
                seg(10, 20, 0, 1, 10),
                seg(20, 30, -1, 1, 10),
                seg(30, 60, 1, 1, 2),
            ],
        ));
        f.validate().unwrap();
        // Descent 10, 9, ..., 1 over locals 20..30: stored samples
        // addressed backwards, never re-integrated.
        for local in 20..30u32 {
            assert_eq!(
                f.shots[0].world_of_local(LocalFrame(local)),
                Some(WorldFrame(30 - local)),
                "reversed local {local}"
            );
        }
        // Boundary at 30 restarts inside the already-read [0, 10).
        let discs = f.shots[0].mapping_discontinuities();
        assert_eq!(discs.len(), 1);
        assert_eq!(discs[0].local_frame, 30);
        assert_eq!(discs[0].kind, MappingDiscontinuityKind::Repeat);
        assert_eq!(f.shots[0].world_interval().start, 0);
        assert_eq!(f.shots[0].world_interval().end, 32);
        // Random access: asking out of order changes nothing.
        assert_eq!(f.query(25).unwrap().world_frame, 5);
        assert_eq!(f.query(20).unwrap().world_frame, 10);
        assert_eq!(f.query(25).unwrap().world_frame, 5);
    }

    #[test]
    fn sai076_discontinuities_are_classified_not_errors() {
        let f = mapped_a(mapping(
            Interpolation::Hold,
            vec![
                seg(0, 10, 1, 1, 0),
                seg(10, 20, 1, 1, 0),
                seg(20, 30, 1, 1, 100),
                seg(30, 60, 1, 1, 50),
            ],
        ));
        f.validate().unwrap();
        let discs = f.shots[0].mapping_discontinuities();
        assert_eq!(
            discs
                .iter()
                .map(|d| (d.local_frame, d.kind))
                .collect::<Vec<_>>(),
            vec![
                (10, MappingDiscontinuityKind::Repeat),
                (20, MappingDiscontinuityKind::ForwardJump),
                (30, MappingDiscontinuityKind::BackwardJump),
            ]
        );
        assert_eq!(discs[0].from_world.numerator, 10);
        assert_eq!(discs[0].to_world.numerator, 0);
    }

    #[test]
    fn sai076_invalid_mappings_rejected_with_stable_code() {
        let cases: Vec<Vec<TimeSegment>> = vec![
            // Gap between segments.
            vec![seg(0, 10, 1, 1, 0), seg(11, 60, 1, 1, 11)],
            // First segment does not start at the origin.
            vec![seg(0, 60, 1, 1, 5)],
            // Zero denominator.
            vec![seg(0, 60, 1, 0, 0)],
            // Rate magnitude beyond the bound.
            vec![seg(0, 60, 9, 1, 0)],
            // Reverse reading leaves the world range (never clamps).
            vec![
                seg(0, 10, 1, 1, 0),
                seg(10, 20, -1, 1, 5),
                seg(20, 60, 1, 1, 0),
            ],
            // Tile does not reach the shot's last frame.
            vec![seg(0, 59, 1, 1, 0)],
        ];
        for segments in cases {
            let f = mapped_a(mapping(Interpolation::Hold, segments));
            let err = f.validate().expect_err("invalid mapping must be rejected");
            assert_eq!(err.code, INVALID_TIME_MAPPING, "{err}");
            assert!(err.message.contains("time_mapping"), "{err}");
        }
    }

    #[test]
    fn sai076_boundaries_and_first_occurrence_inverse() {
        let f = mapped_a(mapping(Interpolation::Hold, vec![seg(0, 60, 1, 4, 0)]));
        f.validate().unwrap();
        let shot = &f.shots[0];
        // No extrapolation past either end, no clamping.
        assert_eq!(shot.world_of_local(LocalFrame(60)), None);
        assert_eq!(shot.exact_world_of_local(LocalFrame(60)), None);
        // Slow motion is many-to-one: inverse is the first occurrence.
        assert_eq!(shot.local_of_world(WorldFrame(0)), Some(LocalFrame(0)));
        assert_eq!(shot.local_of_world(WorldFrame(1)), Some(LocalFrame(4)));
        assert_eq!(shot.local_of_world(WorldFrame(15)), None);

        // Inverse agrees with a brute-force first-occurrence scan
        // over a freeze + reverse + restart mapping.
        let m = mapping(
            Interpolation::Hold,
            vec![
                seg(0, 10, 1, 1, 0),
                seg(10, 20, 0, 1, 10),
                seg(20, 30, -1, 1, 10),
                seg(30, 60, 1, 1, 2),
            ],
        );
        for world in 0..40u32 {
            let scanned = (0..60u32)
                .find(|&l| m.sampled_at(LocalFrame(l)) == Some(WorldFrame(world)))
                .map(LocalFrame);
            assert_eq!(
                m.local_of_world(WorldFrame(world)),
                scanned,
                "world {world}"
            );
        }
        // A world frame skipped by a forward jump has no local.
        let jumped = mapping(
            Interpolation::Hold,
            vec![seg(0, 10, 1, 1, 0), seg(10, 60, 1, 1, 100)],
        );
        assert_eq!(jumped.local_of_world(WorldFrame(55)), None);
        assert_eq!(jumped.local_of_world(WorldFrame(0)), Some(LocalFrame(0)));
    }

    /// SAI-114: one validated shot clock. World coverage is the
    /// sampled interval `[min, max + 1)` the mapping actually reads,
    /// for legacy identity, freeze, fractional-rate and reverse
    /// shots alike; the exclusive end is never inferred from the
    /// last sample (the reverse case descends from its maximum).
    /// The brute-force scan below is the independent oracle for the
    /// endpoint method `Shot::world_interval` uses.
    #[test]
    fn sai114_world_coverage_is_the_sampled_interval_on_every_case() {
        const LEGACY: &str = r#"{
          "version": 1, "film": "sai114", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400}
          ]}"#;
        const BULLET: &str = r#"{
          "version": 1, "film": "sai114", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400,
             "time_mapping": {"interpolation": "hold", "segments": [
               {"local_start": 0, "local_end": 72, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 48}]}}
          ]}"#;
        const FREEZE: &str = r#"{
          "version": 1, "film": "sai114", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400,
             "time_mapping": {"interpolation": "hold", "segments": [
               {"local_start": 0, "local_end": 12, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 48},
               {"local_start": 12, "local_end": 48, "rate": {"numerator": 0, "denominator": 1}, "world_at_start": 60},
               {"local_start": 48, "local_end": 72, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 60}]}}
          ]}"#;
        const REVERSE: &str = r#"{
          "version": 1, "film": "sai114", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400,
             "time_mapping": {"interpolation": "hold", "segments": [
               {"local_start": 0, "local_end": 72, "rate": {"numerator": -1, "denominator": 2}, "world_at_start": 48}]}}
          ]}"#;
        const FRACTIONAL: &str = r#"{
          "version": 1, "film": "sai114", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400,
             "time_mapping": {"interpolation": "hold", "segments": [
               {"local_start": 0, "local_end": 72, "rate": {"numerator": 1, "denominator": 3}, "world_at_start": 48}]}}
          ]}"#;
        // (name, film, want interval start, want exclusive end,
        //  want distinct sampled worlds, want last sample)
        let cases: [(&str, &str, u32, u32, usize, u32); 5] = [
            ("legacy identity", LEGACY, 48, 120, 72, 119),
            // Bullet time: 72 output frames read 36 distinct worlds
            // 48..=83, each twice; exclusive upper bound 84.
            ("bullet half rate", BULLET, 48, 84, 36, 83),
            ("freeze then resume", FREEZE, 48, 84, 36, 83),
            // Reverse: last sample 12, maximum 48 at local 0.
            ("reverse half rate", REVERSE, 12, 49, 37, 12),
            ("fractional third rate", FRACTIONAL, 48, 72, 24, 71),
        ];
        for (name, doc, want_start, want_end, want_distinct, want_last) in cases {
            let f: Film = serde_json::from_str(doc).unwrap();
            f.validate().unwrap();
            let shot = &f.shots[1];
            let mut seen = std::collections::BTreeSet::new();
            let mut last = 0;
            for local in 0..shot.frame_count() {
                let world = shot.world_of_local(LocalFrame(local)).unwrap();
                seen.insert(world.get());
                last = world.get();
            }
            assert_eq!(*seen.iter().next().unwrap(), want_start, "{name} min");
            assert_eq!(
                seen.iter().next_back().unwrap() + 1,
                want_end,
                "{name} scanned end"
            );
            assert_eq!(seen.len(), want_distinct, "{name} distinct");
            assert_eq!(last, want_last, "{name} last sample");
            assert_eq!(
                (shot.world_interval().start, shot.world_interval().end),
                (want_start, want_end),
                "{name} world_interval"
            );
            assert_eq!(
                f.report().unwrap().shots[1].world_end,
                want_end,
                "{name} report world_end"
            );
            // Both coverage edges resolve back to a local frame
            // reading them; the exclusive bound itself never does.
            for edge in [want_start, want_end - 1] {
                let local = shot
                    .local_of_world(WorldFrame(edge))
                    .unwrap_or_else(|| panic!("{name} edge {edge} must resolve"));
                assert_eq!(
                    shot.world_of_local(local),
                    Some(WorldFrame(edge)),
                    "{name} edge {edge}"
                );
            }
            assert_eq!(
                shot.local_of_world(WorldFrame(want_end)),
                None,
                "{name} exclusive bound"
            );
        }
        // The bullet-time known answers: montage 59 is B's local
        // 11, 60 its local 12, 95/96 locals 47/48, 119 the tail.
        let f: Film = serde_json::from_str(BULLET).unwrap();
        for (montage, want) in [(59, 53), (60, 54), (95, 71), (96, 72), (119, 83)] {
            assert_eq!(
                f.query(montage).unwrap().world_frame,
                want,
                "montage {montage}"
            );
        }
        // Legacy identity keeps the pre-mapping answers everywhere.
        let legacy: Film = serde_json::from_str(LEGACY).unwrap();
        for montage in [59, 60, 95, 96, 119] {
            assert_eq!(legacy.query(montage).unwrap().world_frame, montage);
        }
    }

    /// SAI-138 AC1: a long cut keeps full-width local indices in
    /// continuity samples — local 65536 must neither wrap to 0
    /// nor clamp. Only the four cut samples are measured; no long
    /// film is rendered.
    #[test]
    fn sai138_long_cut_continuity_keeps_full_width_local_frames() {
        let f: Film = serde_json::from_str(
            r#"{"version": 1, "film": "sai138", "fps": 24, "subject": "probe",
                "continuity": {"preserve_direction": true, "min_displacement_px": 0.25},
                "shots": [
                  {"id": "A", "start": 0, "end": 65538, "world_origin": 0, "camera_end_cm": 200},
                  {"id": "B", "start": 65538, "end": 65540, "world_origin": 65538, "camera_end_cm": 200}
                ]}"#,
        )
        .unwrap();
        f.validate().unwrap();
        let at_max = f.query(65535).unwrap();
        assert_eq!((at_max.local_frame, at_max.world_frame), (65535, 65535));
        let past_max = f.query(65536).unwrap();
        assert_eq!((past_max.local_frame, past_max.world_frame), (65536, 65536));
        let continuity = f
            .continuity_of(
                &ContinuityRule {
                    preserve_direction: true,
                    min_displacement_px: 0.25,
                },
                &f.shots[0],
                &f.shots[1],
            )
            .unwrap();
        assert_eq!(continuity.samples.len(), 4);
        // Every sample coincides with the frame query of its
        // instant, at full width on both sides of the boundary.
        for (sample, montage) in continuity
            .samples
            .iter()
            .zip([65536u32, 65537, 65538, 65539])
        {
            let frame = f.query(montage).unwrap();
            assert_eq!(sample.montage_frame, montage);
            assert_eq!(sample.shot, frame.shot);
            assert_eq!(sample.local_frame, frame.local_frame);
            assert_eq!(sample.world_frame, frame.world_frame);
        }
    }

    #[test]
    fn sai076_rational_framerate_exact_world_time() {
        let mut f = mapped_a(mapping(Interpolation::Hold, vec![seg(0, 60, 1, 2, 0)]));
        f.frame_rate = Some(FrameRate {
            numerator: 24000,
            denominator: 1001,
        });
        f.validate().unwrap();
        let q = f.query_montage(MontageFrame(8)).unwrap();
        assert_eq!(q.world_frame, 4);
        // Exact world position 4 frames at 24000/1001 fps:
        // 4 * 1001/24000 s, reduced.
        assert_eq!(q.world_time_fraction.numerator, 1001);
        assert_eq!(q.world_time_fraction.denominator, 6000);
        assert_eq!(
            q.world_exact,
            Some(ExactWorldPosition {
                numerator: 4,
                denominator: 1,
            })
        );
    }

    #[test]
    fn sai076_manifest_distinguishes_clocks_and_legacy_omits() {
        let f = mapped_a(mapping(
            Interpolation::Nearest,
            vec![seg(0, 10, 1, 1, 0), seg(10, 60, 1, 1, 0)],
        ));
        f.validate().unwrap();
        let report = f.report().unwrap();
        let info = report.shots[0].time_mapping.as_ref().unwrap();
        assert_eq!(info.interpolation, Interpolation::Nearest);
        assert_eq!(info.montage_interval, FrameInterval { start: 0, end: 60 });
        assert_eq!(info.local_interval, FrameInterval { start: 0, end: 60 });
        // Segment two reads 0..50 again: sampled world range [0, 50).
        assert_eq!(
            info.world_interval,
            Some(FrameInterval { start: 0, end: 50 })
        );
        assert_eq!(info.discontinuities.len(), 1);
        assert_eq!(
            info.discontinuities[0].kind,
            MappingDiscontinuityKind::Repeat
        );
        assert_eq!(report.shots[0].world_end, 50);

        // Legacy documents serialize without any mapping surface.
        let legacy_json = serde_json::to_string(&film()).unwrap();
        assert!(!legacy_json.contains("time_mapping"), "{legacy_json}");
        let legacy_report = serde_json::to_string(&film().report().unwrap()).unwrap();
        assert!(!legacy_report.contains("time_mapping"), "{legacy_report}");
        let legacy_query = serde_json::to_string(&film().query(0).unwrap()).unwrap();
        assert!(!legacy_query.contains("world_exact"), "{legacy_query}");
        let mapped_query = serde_json::to_string(&f.query(0).unwrap()).unwrap();
        assert!(mapped_query.contains("\"world_exact\""), "{mapped_query}");
        assert!(mapped_query.contains("\"numerator\":0"), "{mapped_query}");
    }
}
