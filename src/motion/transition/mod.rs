//! Explicit kinematic/dynamic ownership transitions
//! (SAI-090): one interval at a time, exactly one owner.
//!
//! An action is declared as a sequence of intervals. Each
//! interval names its ownership for every body in the scene:
//! [`Ownership::Kinematic`] (directed clip evaluation
//! through SAI-085 FK, the SAI-075 path) or
//! [`Ownership::Dynamic`] (fixed-step Rapier simulation
//! through the SAI-088 seam). [`resolve_transition`] bakes
//! each interval once through the SAI-089 entrances
//! ([`bake_directed_with_context`] /
//! [`bake_physics_with_context`]) and stitches the stored
//! samples into a single immutable
//! [`MotionTrack`] — playback afterwards is pure reading
//! over stored samples (SAI-076 mapped sampling), and never
//! steps physics in the renderer. The handoff between two
//! intervals is a boundary with exactly one owner: the
//! boundary sample is the outgoing interval's last stored
//! sample, appearances are counted once, and no interval's
//! first sample is stored twice.
//!
//! ## What transfers, and what cannot
//!
//! At a boundary the pose transfers as world placement
//! (translation + rotation per body) and its residual is
//! recorded ([`TransitionResidual::pose_error_m`]). The
//! velocity transfers as state, exactly once, by
//! assignment — never by addition: [`VelocityTransfer`]
//! applies a velocity to its target once and refuses a
//! second application with [`DOUBLE_TRANSFER`].
//!
//! - Dynamic → dynamic: the outgoing snapshot velocities
//!   are the transferred velocities. Loose bodies are
//!   seeded through their descriptor velocities (the one
//!   velocity entrance the SAI-088 seam offers); a template
//!   velocity that disagrees beyond the handoff tolerance
//!   is a [`VELOCITY_MISMATCH`], not a silent overwrite.
//! - Kinematic → dynamic: velocities are measured from the
//!   directed samples (finite difference of translation,
//!   quaternion delta for angular velocity). A rig pose is
//!   exactly representable at the boundary (the outgoing
//!   clip's end [`Pose`] plus its composed root), so the
//!   dynamic interval starts from that pose. Rig bone
//!   velocities, however, have **no setter** in the SAI-088
//!   seam (`RigDesc` carries a pose, not velocities), so a
//!   moving rig handoff to dynamic ownership is an
//!   [`IMPOSSIBLE_TRANSFER`] naming interval and body —
//!   unless the interval declares
//!   [`IntervalSpec::declare_velocity_drop`], in which case
//!   the dropped velocity is recorded per body and the
//!   dynamic interval starts from rest. A release from
//!   rest (transferred velocity within tolerance of zero)
//!   transfers exactly, with nothing dropped.
//! - Dynamic → kinematic (and kinematic → kinematic): a
//!   directed interval has no velocity state; its stored
//!   velocities are zero by the SAI-089 contract. The
//!   boundary sample still carries the outgoing velocity
//!   exactly once, but velocity cannot enter directed
//!   evolution: a moving handoff is an
//!   [`IMPOSSIBLE_TRANSFER`] unless declared as a drop.
//!
//! Nothing is dropped silently: every body whose velocity
//! does not enter the next interval's evolution appears in
//! [`TransitionResidual::dropped`].
//!
//! ## Ownership completeness
//!
//! Ownership is per interval and per body. A body with no
//! declared ownership in an interval is an
//! [`OWNERSHIP_GAP`]; intervals whose declared starts
//! overlap or skip samples are [`OWNERSHIP_OVERLAP`] /
//! [`OWNERSHIP_GAP`]; a per-body override contradicting the
//! interval's source kind is [`OWNERSHIP_CONFLICT`]. The
//! fixed ground slab is the one synthesized body: directed
//! intervals store its constant placement (it never moves,
//! so nothing is invented), while loose bodies absent from
//! a kinematic interval are a gap, never synthesized.
//! Pose discontinuities beyond the declared handoff
//! tolerances fail with [`POSE_DISCONTINUITY`] before the
//! incoming interval is simulated.
//!
//! ## Ground measurement per interval (SAI-123)
//!
//! Each dynamic interval builds its own ground probe
//! from its effective request (colliders after any
//! handoff pose override, plus that interval's ground);
//! samples are measured with the probe of the interval
//! whose range contains them, never with the first
//! dynamic interval's probe reused. A later interval
//! may therefore introduce ground earlier intervals
//! lacked, or declare different colliders (such as a
//! changed radius). Who owns a shared sample: the
//! boundary sample is stored once as the outgoing
//! interval's last sample, so the outgoing interval's
//! probe measures it; only when the outgoing interval
//! declares no applicable ground/colliders does the
//! incoming interval's probe measure it, as its first
//! sample. Kinematic intervals declare no physics
//! colliders, so samples owned exclusively by a
//! kinematic interval contribute no ground clearance;
//! the final clearance is `None` when no interval
//! covering the final sample declares applicable
//! ground/colliders. Replay is
//! pure reading over the stored samples, so reading
//! order never changes a measured residual. Step
//! budgets are checked during validation (see below):
//! cumulative steps, the initial sample and the
//! body-sample product use checked arithmetic and
//! refuse with [`TRANSITION_LIMIT_EXCEEDED`] before
//! anything is simulated, identically in debug and
//! release.
//!
//! ## Identity, bounds, determinism
//!
//! The resolved track's input digest
//! ([`transition_input_digest`]) covers ownership kinds,
//! per-interval source digests (the SAI-089 directed /
//! physics input digests of the templates), declared
//! starts, drop declarations, body overrides, the sample
//! clock and the handoff tolerances. Editing one
//! interval's ownership therefore rotates the digest and
//! misses in a [`MotionTrackStore`]; a camera never
//! appears in a spec, so camera-only edits still hit.
//! Caps (intervals, steps, bodies, stored body-samples,
//! on top of each interval's own SAI-088/089 caps) refuse
//! before anything is simulated. Under an
//! [`OperationContext`], one unit is charged per stored
//! sample in addition to the per-interval bake charges;
//! cancellation or budget exhaustion returns no track.
//!
//! Feature honesty mirrors SAI-088/089: without the
//! `rapier-backend` feature any dynamic interval fails
//! explicitly with [`BACKEND_DISABLED`] before any bake,
//! while kinematic-only specs resolve in every build.
//! Cross-platform bit-identity is **not** claimed for
//! physics intervals (SAI-088 scope): the stitched track
//! records the physics tolerance (1e-3 m) when any dynamic
//! interval is present, the directed tolerance (1e-4 m)
//! otherwise, and replay comparisons are made within
//! those tolerances. Reading stored samples is exact on
//! any platform; re-resolving elsewhere is not promised
//! bit-identical. The binary SAI-089 `source_kind` header
//! field records `physics` when any interval is dynamic;
//! the per-interval ownership truth lives in the spec,
//! the input digest and the [`ResidualReport`] — the
//! track solver stamp (`saiakera-transition-v1:…`) marks
//! stitched tracks as such.
//!
//! ## The stylized fall fixture
//!
//! [`stylized_fall_spec`] is an original scene built for
//! this module: an 11-bone figure (pelvis, torso, head,
//! two-segment arms and legs) stands, leans under directed
//! control into a held pose past its support, and is then
//! released to dynamic ownership, falls to the ground slab
//! and settles. It is a stylized balance-loss exercise for
//! ownership handoff and residual measurement — it makes
//! **no claim of injury realism** (no anatomy, mass
//! distribution or tissue model beyond unit-density
//! spheres), and none should be read into it. Active
//! ragdoll motors are out of scope: brackets holding the
//! lean are released, not driven. If a future fixture
//! needs driven recovery, that is a new extension, not a
//! silent addition here.
//!
//! ## Seam map and invariant ownership (SAI-101)
//!
//! Internally, resolution is split behind three seams;
//! the public surface of this module is unchanged.
//!
//! - **Handoff** (`handoff`): ownership completeness and
//!   transfer preparation. Defines the body universe
//!   (stored order) from typed bone/attachment/body/
//!   ground ids; validates caps, clock agreement, source
//!   shapes, declared starts and per-body overrides
//!   before simulating; prepares each boundary exactly
//!   once (pose override only on bone+joint id-set
//!   match, velocity by assignment, declared drops,
//!   pose gate).
//! - **Stitching** (`stitch`): composition. Bakes each
//!   prepared interval through the SAI-089 entrances
//!   as-is, reorders bodies to the handoff universe
//!   (synthesizing only the fixed ground), stores the
//!   shared boundary sample once, rewrites times on the
//!   owned sample clock, and seals digests/header.
//! - **Residuals** (`residual`): measurement only —
//!   joint segment error, ground clearance measured
//!   per interval with that interval's effective
//!   colliders/ground (collider actor/part preserved
//!   verbatim, matched by body id), final speeds,
//!   replay copy error. Never writes samples.
//!
//! Shared owners: `clock` alone checks dt/origin
//! agreement and converts sample index to seconds
//! (montage mapping stays the SAI-089 pure-reading API);
//! `pose_math` alone converts rotations, so handoff and
//! residual measurements cannot drift. Connascence:
//! meaning — stitch digests name inputs, handoff
//! validation never certifies a track (only the sealed
//! track's own validation does); position — handoff
//! defines body order, stitch preserves it in header
//! and samples, residuals look up by id; algorithm —
//! caps/clock/shape checks live once in `handoff`/
//! `clock` (bake still validates at bake time);
//! execution — exactly-once in `handoff` plus the
//! single boundary store in `stitch`; timing — `clock`;
//! identity — typed ids read in `handoff`, matched by
//! id string at stitch/residual boundaries.
//!
//! Units throughout: meters, radians, seconds,
//! right-handed Y-up, quaternions `[x, y, z, w]`.

use crate::modules::transforms::Affine3;
use crate::motion::bake::{
    BakeError, BakeLimits, DirectedBakeRequest, MotionTrack, PHYSICS_CROSS_PLATFORM_TOLERANCE,
    PhysicsBakeRequest,
};
use crate::motion::contact::Collider;
use crate::motion::physics::{GroundDesc, MotionKind, PhysicsConfig, PhysicsSceneDesc, RigDesc};
use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig};
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{Mat3, Vec3};
use serde::Serialize;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

mod clock;
mod handoff;
mod pose_math;
mod residual;
mod stitch;

pub use handoff::VelocityTransfer;
pub use stitch::transition_input_digest;

#[cfg(test)]
mod tests;

/// The transition spec is invalid: empty intervals, a
/// sample-clock mismatch, an unknown body override, an
/// invalid handoff tolerance, or a ground that changes
/// between dynamic intervals.
pub const INVALID_TRANSITION: &str = "invalid_transition";
/// A structural cap — intervals, total steps, bodies or
/// stored body-samples — would be exceeded. Refused
/// before anything is simulated.
pub const TRANSITION_LIMIT_EXCEEDED: &str = "transition_limit_exceeded";
/// An interval declares no ownership for a body in the
/// scene, or declared interval starts skip samples.
pub const OWNERSHIP_GAP: &str = "ownership_gap";
/// Declared interval starts would store the same samples
/// under two owners.
pub const OWNERSHIP_OVERLAP: &str = "ownership_overlap";
/// A per-body ownership override contradicts the
/// interval's source kind.
pub const OWNERSHIP_CONFLICT: &str = "ownership_conflict";
/// The handoff cannot be performed: a velocity would have
/// to enter a body whose ownership offers no velocity
/// state (a rig bone through the SAI-088 seam, or any body
/// entering directed ownership while moving), or the
/// outgoing velocity is unknown. Names interval and body.
pub const IMPOSSIBLE_TRANSFER: &str = "impossible_transfer";
/// Pose (or rotation) at the boundary differs between the
/// outgoing last sample and the incoming first sample by
/// more than the declared handoff tolerance.
pub const POSE_DISCONTINUITY: &str = "pose_discontinuity";
/// A loose body's template initial velocity disagrees
/// with the transferred velocity beyond tolerance: the
/// spec declares two different handoffs for one boundary.
pub const VELOCITY_MISMATCH: &str = "velocity_mismatch";
/// A [`VelocityTransfer`] was applied twice. Transfers
/// assign state; a second application is always an error,
/// never a second addition.
pub const DOUBLE_TRANSFER: &str = "double_transfer";
/// A dynamic interval was requested without the
/// `rapier-backend` feature compiled in (the SAI-088 code,
/// carried verbatim).
pub const BACKEND_DISABLED: &str = crate::motion::physics::BACKEND_DISABLED;

/// Transition resolution semantics version: bumped when
/// what a handoff means changes, rotating every
/// transition input digest.
pub const TRANSITION_GENERATOR_VERSION: u32 = 1;
/// Default cap on intervals in one spec.
pub const DEFAULT_MAX_INTERVALS: u64 = 64;
/// Default handoff pose tolerance, meters (the SAI-089
/// physics cross-platform tolerance).
pub const DEFAULT_MAX_POSE_ERROR_M: f32 = PHYSICS_CROSS_PLATFORM_TOLERANCE;
/// Default handoff velocity tolerance, m/s and rad/s.
pub const DEFAULT_MAX_VELOCITY_ERROR: f32 = 1.0e-3;
/// Solver stamp prefix of stitched tracks.
pub const TRANSITION_SOLVER_VERSION: &str = "saiakera-transition-v1";

/// Transition error with stable code, message and datum
/// path — the same shape as `rig::RigError`,
/// `contact::ContactError`, `physics::PhysicsError`,
/// `clip::ClipError` and `bake::BakeError`, serialized as
/// `{"error": {"code", "message", "path"}}`.
#[derive(Debug, Clone)]
pub struct TransitionError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error; for
    /// handoff failures it names the interval and body.
    pub message: String,
    /// Path of the failing datum, like `intervals[2]` or
    /// `intervals[2].body:shin_l`.
    pub path: Option<String>,
}
impl TransitionError {
    /// Error at `path` (like `intervals[2]`).
    pub fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    /// Error without a single datum path.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
}
impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for TransitionError {}
impl Serialize for TransitionError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            path: Option<&'a str>,
        }
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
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
impl From<OperationError> for TransitionError {
    /// SAI-048 aborts keep their stable code so callers see
    /// one code set across the resolver, rig, contact,
    /// physics, clip, bake and transition.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}
impl From<BakeError> for TransitionError {
    /// Bake defects keep their SAI-089 code, message and
    /// path (including `backend_disabled`): the transition
    /// resolver consumes baked interval tracks, it does
    /// not re-judge them.
    fn from(err: BakeError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::physics::PhysicsError> for TransitionError {
    fn from(err: crate::motion::physics::PhysicsError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::rig::RigError> for TransitionError {
    fn from(err: crate::motion::rig::RigError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::clip::ClipError> for TransitionError {
    fn from(err: crate::motion::clip::ClipError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::contact::ContactError> for TransitionError {
    fn from(err: crate::motion::contact::ContactError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}

/// Who owns a body during an interval: directed (FK)
/// evaluation or physics simulation. Declared per
/// interval, optionally refined per body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ownership {
    /// Directed clip + FK (SAI-075 + SAI-085); velocities
    /// are not state and store as zero (SAI-089).
    Kinematic,
    /// Fixed-step physics (SAI-088) through the bake seam.
    Dynamic,
}

impl Ownership {
    /// The stamped name used in track solver versions.
    fn stamp(self) -> &'static str {
        match self {
            Ownership::Kinematic => "kinematic",
            Ownership::Dynamic => "dynamic",
        }
    }
}

/// How one interval is resolved: the SAI-089 directed or
/// physics bake request that produces its stored samples.
#[derive(Clone, Debug)]
pub enum IntervalSource {
    /// Directed clip evaluation (SAI-075 + SAI-085 FK).
    Kinematic(DirectedBakeRequest),
    /// Fixed-step simulation (SAI-088 seam). The template
    /// declares colliders, properties and — for loose
    /// bodies — the expected handoff velocities; a rig
    /// pose template is overridden by a kinematic
    /// predecessor's end pose (see the module docs).
    Dynamic(PhysicsBakeRequest),
}

/// One owned interval: its source, its sample-clock
/// steps (the source request's), and the declarations
/// that govern its incoming handoff.
#[derive(Clone, Debug)]
pub struct IntervalSpec {
    /// Resolution source and its ownership kind.
    pub source: IntervalSource,
    /// Declared first stored sample index of this
    /// interval in the stitched track, when the caller
    /// pins it. `None` means "contiguous with the
    /// previous interval" (the first interval starts
    /// at sample 0). A pinned start behind the computed
    /// cumulative position is [`OWNERSHIP_OVERLAP`];
    /// ahead of it is [`OWNERSHIP_GAP`].
    pub declared_start: Option<u64>,
    /// Declares that velocity not entering this
    /// interval's evolution is dropped on purpose. The
    /// dropped velocities are recorded per body in the
    /// residual report; without this declaration a
    /// non-transferable moving handoff fails with
    /// [`IMPOSSIBLE_TRANSFER`].
    pub declare_velocity_drop: bool,
    /// Optional per-body ownership declarations. Each
    /// must agree with the interval's source kind;
    /// a contradiction is [`OWNERSHIP_CONFLICT`] and an
    /// unknown body is [`INVALID_TRANSITION`].
    pub body_ownership: BTreeMap<String, Ownership>,
}

impl IntervalSpec {
    /// A kinematic interval from a directed bake request.
    pub fn kinematic(request: DirectedBakeRequest) -> Self {
        Self {
            source: IntervalSource::Kinematic(request),
            declared_start: None,
            declare_velocity_drop: false,
            body_ownership: BTreeMap::new(),
        }
    }
    /// A dynamic interval from a physics bake request.
    pub fn dynamic(request: PhysicsBakeRequest) -> Self {
        Self {
            source: IntervalSource::Dynamic(request),
            declared_start: None,
            declare_velocity_drop: false,
            body_ownership: BTreeMap::new(),
        }
    }
    /// This interval with its declared start pinned.
    pub fn with_declared_start(mut self, start: u64) -> Self {
        self.declared_start = Some(start);
        self
    }
    /// This interval with its velocity-drop declaration set.
    pub fn with_velocity_drop_declared(mut self, declared: bool) -> Self {
        self.declare_velocity_drop = declared;
        self
    }
    /// This interval declaring `body`'s ownership.
    pub fn with_body_ownership(mut self, body: impl Into<String>, ownership: Ownership) -> Self {
        self.body_ownership.insert(body.into(), ownership);
        self
    }
    /// Ownership kind of this interval's source.
    pub fn ownership(&self) -> Ownership {
        match &self.source {
            IntervalSource::Kinematic(_) => Ownership::Kinematic,
            IntervalSource::Dynamic(_) => Ownership::Dynamic,
        }
    }
    /// Steps this interval resolves (samples = steps,
    /// shared boundary sample counted by the predecessor).
    pub fn steps(&self) -> u64 {
        match &self.source {
            IntervalSource::Kinematic(request) => request.steps,
            IntervalSource::Dynamic(request) => request.steps,
        }
    }
    /// Sample timestep of the source request, seconds.
    fn dt_secs(&self) -> f32 {
        match &self.source {
            IntervalSource::Kinematic(request) => request.dt_secs,
            IntervalSource::Dynamic(request) => request.config.dt_secs,
        }
    }
    /// World origin of the source request.
    fn world_origin(&self) -> u32 {
        match &self.source {
            IntervalSource::Kinematic(request) => request.world_origin,
            IntervalSource::Dynamic(request) => request.world_origin,
        }
    }
}

/// Declared handoff tolerances: pose translation
/// (meters), pose rotation (radians), linear velocity
/// (m/s) and angular velocity (rad/s). A boundary whose
/// measured residual exceeds its tolerance fails
/// explicitly (pose) or as an impossible/mismatched
/// transfer (velocity, unless a drop is declared).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandoffPolicy {
    /// Largest admitted pose translation error, meters.
    pub max_pose_error_m: f32,
    /// Largest admitted pose rotation error, radians.
    pub max_rotation_error_rad: f32,
    /// Largest admitted linear velocity error, m/s.
    pub max_velocity_error_mps: f32,
    /// Largest admitted angular velocity error, rad/s.
    pub max_angular_velocity_error_radps: f32,
}

impl Default for HandoffPolicy {
    fn default() -> Self {
        Self {
            max_pose_error_m: DEFAULT_MAX_POSE_ERROR_M,
            max_rotation_error_rad: DEFAULT_MAX_VELOCITY_ERROR,
            max_velocity_error_mps: DEFAULT_MAX_VELOCITY_ERROR,
            max_angular_velocity_error_radps: DEFAULT_MAX_VELOCITY_ERROR,
        }
    }
}

impl HandoffPolicy {
    /// Validates that every tolerance is finite and
    /// non-negative (zero admits only exact continuity).
    pub fn validate(&self) -> Result<(), TransitionError> {
        for (field, value) in [
            ("max_pose_error_m", self.max_pose_error_m),
            ("max_rotation_error_rad", self.max_rotation_error_rad),
            ("max_velocity_error_mps", self.max_velocity_error_mps),
            (
                "max_angular_velocity_error_radps",
                self.max_angular_velocity_error_radps,
            ),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(TransitionError::at(
                    INVALID_TRANSITION,
                    format!("{field} must be finite and non-negative"),
                    format!("handoff.{field}"),
                ));
            }
        }
        Ok(())
    }
}

/// A complete transition: ordered owned intervals over
/// one sample clock, plus the handoff tolerances and
/// caps. Resolve it with [`resolve_transition`] /
/// [`resolve_transition_with_context`].
#[derive(Clone, Debug)]
pub struct TransitionSpec {
    /// Source revision stamp recorded in the track
    /// header (provenance only; excluded from the input
    /// digest, SAI-089 discipline). Non-empty.
    pub source_revision: String,
    /// Owned intervals in playback order. At least one;
    /// consecutive intervals share exactly one boundary
    /// sample.
    pub intervals: Vec<IntervalSpec>,
    /// Shared sample clock timestep, seconds. Every
    /// interval source must declare this dt.
    pub dt_secs: f32,
    /// World frame of the first stored sample.
    pub world_origin: u32,
    /// Declared handoff tolerances.
    pub handoff: HandoffPolicy,
    /// Most intervals admitted (structural cap,
    /// refused before simulating).
    pub max_intervals: u64,
}

impl TransitionSpec {
    /// A spec of `intervals` at world origin 0 under the
    /// default handoff policy and interval cap.
    pub fn new(
        source_revision: impl Into<String>,
        intervals: Vec<IntervalSpec>,
        dt_secs: f32,
    ) -> Self {
        Self {
            source_revision: source_revision.into(),
            intervals,
            dt_secs,
            world_origin: 0,
            handoff: HandoffPolicy::default(),
            max_intervals: DEFAULT_MAX_INTERVALS,
        }
    }
    /// This spec with its world origin and handoff
    /// policy set.
    pub fn with_clock(mut self, world_origin: u32, handoff: HandoffPolicy) -> Self {
        self.world_origin = world_origin;
        self.handoff = handoff;
        self
    }
    /// This spec with its interval cap set.
    pub fn with_max_intervals(mut self, max_intervals: u64) -> Self {
        self.max_intervals = max_intervals;
        self
    }
    /// Total steps across intervals (stored samples =
    /// total steps + 1, boundaries shared). Saturating:
    /// a total that overflows `u64` saturates at
    /// `u64::MAX` here, while resolution
    /// ([`resolve_transition`]) refuses it with
    /// [`TRANSITION_LIMIT_EXCEEDED`] before simulating
    /// (SAI-123 checked accumulation in `handoff`).
    pub fn total_steps(&self) -> u64 {
        self.intervals
            .iter()
            .map(IntervalSpec::steps)
            .fold(0u64, u64::saturating_add)
    }
    /// Ownership kind per interval, in order.
    pub fn ownerships(&self) -> Vec<Ownership> {
        self.intervals.iter().map(IntervalSpec::ownership).collect()
    }
}

/// One velocity that did not enter the incoming
/// interval's evolution, recorded because the incoming
/// interval declared the drop (see
/// [`IntervalSpec::declare_velocity_drop`]). The boundary
/// sample itself still carries the outgoing velocity
/// exactly once; `dropped` describes evolution after it.
#[derive(Clone, Debug, PartialEq)]
pub struct DroppedVelocity {
    /// Body whose velocity was dropped.
    pub body: String,
    /// Dropped linear velocity, m/s.
    pub linear_velocity: [f32; 3],
    /// Dropped angular velocity, rad/s.
    pub angular_velocity: [f32; 3],
}

/// Residuals measured at one ownership boundary: pose
/// and rotation continuity between the outgoing last
/// sample and the incoming first sample, velocity
/// continuity between the transferred velocity and the
/// incoming interval's initial state, joint (segment)
/// error at the boundary samples, and ground contact
/// (SAI-087) at the boundary sample. A resolved track's
/// boundary was within the declared [`HandoffPolicy`]
/// tolerances on every field that gates (pose, rotation,
/// and velocity unless a drop was declared).
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionResidual {
    /// Outgoing interval index.
    pub from_interval: usize,
    /// Incoming interval index (`from_interval + 1`).
    pub to_interval: usize,
    /// Outgoing ownership kind.
    pub from_ownership: Ownership,
    /// Incoming ownership kind.
    pub to_ownership: Ownership,
    /// Boundary sample index in the stitched track (the
    /// outgoing interval's last sample).
    pub boundary_sample: u64,
    /// Max body translation distance between outgoing
    /// last and incoming first samples, meters.
    pub pose_error_m: f32,
    /// Max body rotation angle between the two samples,
    /// radians.
    pub rotation_error_rad: f32,
    /// Max |transferred − incoming initial| linear
    /// velocity over bodies, m/s. For a directed incoming
    /// interval the initial velocity state is zero; for
    /// a seeded loose body it is zero by assignment; for
    /// a rig entering dynamic ownership it is the
    /// transferred magnitude itself (the seam starts rig
    /// bodies from rest, admitted only at rest or under a
    /// declared drop).
    pub velocity_error_mps: f32,
    /// Angular counterpart of `velocity_error_mps`, rad/s.
    pub angular_velocity_error_radps: f32,
    /// Largest transferred linear speed at this boundary,
    /// m/s (the handoff magnitude, before any declaration).
    pub transferred_max_linear_speed_mps: f32,
    /// Largest transferred angular speed, rad/s.
    pub transferred_max_angular_speed_radps: f32,
    /// Velocities deliberately not carried into the
    /// incoming evolution (declared drops only).
    pub dropped: Vec<DroppedVelocity>,
    /// Max segment-length error over rig joints at the
    /// two boundary samples, meters (SAI-085 segment
    /// lengths against the resolved joint anchors).
    pub joint_error_m: f32,
    /// Minimum SAI-087 ground clearance over placed
    /// colliders at the boundary sample, meters
    /// (negative = penetration), when ground and
    /// colliders are declared. The shared boundary
    /// sample is owned by the outgoing interval, whose
    /// effective colliders/ground measure it; the
    /// incoming interval's probe is the fallback when
    /// the outgoing interval declares no applicable
    /// ground/colliders (SAI-123).
    pub ground_clearance_m: Option<f32>,
    /// Penetration depth at the boundary sample:
    /// `max(0, -ground_clearance_m)`.
    pub ground_penetration_m: Option<f32>,
}

/// Whole-track residuals of a resolved transition: the
/// per-boundary records plus track-wide bounds a consumer
/// can check without re-measuring (joint integrity,
/// ground contact, final rest state, and replay-vs-source
/// equivalence of the stored samples).
#[derive(Clone, Debug, PartialEq)]
pub struct ResidualReport {
    /// One record per boundary, in interval order.
    pub transitions: Vec<TransitionResidual>,
    /// Max segment-length error over every rig joint in
    /// every interval and every stitched sample, meters.
    /// Zero when no interval declares a rig.
    pub max_joint_error_m: f32,
    /// Minimum ground clearance over all applicable
    /// samples and placed colliders (SAI-087), meters,
    /// each sample measured once with its interval's
    /// effective colliders/ground (boundary samples by
    /// their outgoing owner, falling back to the
    /// incoming interval) (SAI-123); `None` when no
    /// sample is applicable.
    pub min_ground_clearance_m: Option<f32>,
    /// Ground clearance at the final sample (minimum
    /// over the covering interval's effective
    /// colliders), meters; `None` when no interval
    /// covering that sample declares applicable
    /// ground/colliders (SAI-123).
    pub final_ground_clearance_m: Option<f32>,
    /// Largest linear speed among non-ground bodies in
    /// the final sample, m/s — the rest-state bound.
    pub final_max_linear_speed_mps: f32,
    /// Largest angular speed in the final sample, rad/s.
    pub final_max_angular_speed_radps: f32,
    /// Max translation difference between stitched
    /// samples and the interval source samples they were
    /// copied from (replay equivalence), meters. Samples
    /// are copied, so this is zero up to sample-clock
    /// rewriting; it is measured, not assumed.
    pub replay_max_translation_error_m: f32,
    /// Rotation counterpart of the replay error, radians.
    pub replay_max_rotation_error_rad: f32,
}

/// Resolution output: the stitched, sealed
/// [`MotionTrack`] (SAI-089 shape — playable by pure
/// reading, never by stepping physics) and the residuals
/// measured while resolving it.
#[derive(Clone, Debug)]
pub struct ResolvedTransition {
    /// Stitched track over the shared sample clock.
    pub track: MotionTrack,
    /// Per-boundary and whole-track residuals.
    pub report: ResidualReport,
}

impl ResolvedTransition {
    /// The transition input digest of the resolved track
    /// (its header reuse key).
    pub fn input_digest(&self) -> &str {
        self.track.input_digest()
    }
}

/// [`resolve_transition_with_context`] under an unlimited
/// context (structural caps still bind).
pub fn resolve_transition(
    spec: &TransitionSpec,
    limits: &BakeLimits,
) -> Result<ResolvedTransition, TransitionError> {
    resolve_transition_with_context(spec, limits, &OperationContext::unlimited())
}

/// Resolves a transition spec: validates ownership
/// completeness, caps and the feature gate before
/// simulating anything; prepares each boundary handoff
/// exactly once (pose override / velocity seeding /
/// declared drops, with explicit failures for impossible
/// transfers); bakes each interval through SAI-089; and
/// stitches the stored samples into one sealed
/// [`MotionTrack`] plus the measured [`ResidualReport`].
///
/// The boundary sample between intervals is the outgoing
/// interval's last sample, stored once. Under a context,
/// one SAI-048 unit is charged per stored sample in
/// addition to the interval bake charges; cancellation
/// or budget exhaustion aborts with the operation code
/// and returns no track.
pub fn resolve_transition_with_context(
    spec: &TransitionSpec,
    limits: &BakeLimits,
    ctx: &OperationContext,
) -> Result<ResolvedTransition, TransitionError> {
    ctx.check()?;
    let validated = handoff::validate(spec, limits)?;
    let mut stitcher = stitch::Stitcher::new(&validated);
    let mut transitions: Vec<TransitionResidual> = Vec::new();
    let mut replay_translation = 0.0f32;
    let mut replay_rotation = 0.0f32;
    let mut prev: Option<handoff::PrevInterval> = None;
    // One ground probe per interval (SAI-123), built from
    // that interval's effective request, plus its
    // conceptual sample range in the stitched track:
    // interval `i` covers samples
    // `cumulative_before ..= cumulative_before + steps`,
    // sharing its first sample with the predecessor's
    // last. Kinematic intervals declare no physics
    // colliders, so their probe is `None`.
    let mut ground_intervals: Vec<residual::IntervalGround> = Vec::new();
    let mut cumulative_steps: u64 = 0;

    for (index, interval) in spec.intervals.iter().enumerate() {
        let prepared = match &prev {
            Some(prev_interval) => Some(handoff::prepare_boundary(
                index,
                interval,
                prev_interval,
                &validated,
                &spec.handoff,
            )?),
            None => None,
        };
        let effective = match &prepared {
            Some(preparation) => preparation.effective.clone(),
            None => interval.source.clone(),
        };
        let interval_probe = match &effective {
            IntervalSource::Dynamic(request) => Some(residual::GroundProbe::build(request)?),
            IntervalSource::Kinematic(_) => None,
        };
        // The checked cumulative total was proven during
        // validation, so this addition cannot overflow.
        let first_sample = cumulative_steps;
        let last_sample = first_sample + interval.steps();
        ground_intervals.push(residual::IntervalGround {
            first_sample,
            last_sample,
            probe: interval_probe,
        });
        cumulative_steps = last_sample;
        let baked = stitcher.bake(index, &effective, limits, ctx)?;
        if let (Some(prev_interval), Some(preparation)) = (&prev, &prepared) {
            transitions.push(residual::boundary_residual(
                prev_interval,
                preparation,
                interval.ownership(),
                baked.first_bodies(),
                &validated.rigs,
                residual::BoundaryProbes {
                    outgoing: ground_intervals
                        .get(prev_interval.index)
                        .and_then(|interval| interval.probe.as_ref()),
                    incoming: ground_intervals
                        .last()
                        .and_then(|interval| interval.probe.as_ref()),
                },
                stitcher.len() as u64 - 1,
            ));
        }
        let delta = stitcher.append(&baked, prev.is_some(), ctx)?;
        replay_translation = replay_translation.max(delta.translation_m);
        replay_rotation = replay_rotation.max(delta.rotation_rad);
        prev = Some(handoff::PrevInterval {
            index,
            samples: baked.reordered,
            ownership: interval.ownership(),
            kinematic_request: match &effective {
                IntervalSource::Kinematic(request) => Some(request.clone()),
                IntervalSource::Dynamic(_) => None,
            },
        });
    }

    let report = residual::assess(
        stitcher.samples(),
        &validated.rigs,
        &ground_intervals,
        validated.ground_id.as_deref(),
        transitions,
        replay_translation,
        replay_rotation,
    );
    let track = stitcher.seal(spec)?;
    Ok(ResolvedTransition { track, report })
}

// ---------------------------------------------------------------------
// Original stylized loss-of-balance-and-fall fixture (SAI-090).
// ---------------------------------------------------------------------

fn fall_meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn fall_root_at(x: f32, y: f32, z: f32) -> Affine3 {
    Affine3 {
        linear: Mat3::IDENTITY,
        translation: Vec3::new(x, y, z),
    }
}

fn revolute_z(id: &str, parent: &str, child: &str) -> Joint {
    Joint {
        id: JointId::new(id),
        parent_bone: BoneId::new(parent),
        child_bone: BoneId::new(child),
        kind: JointKind::Revolute {
            axis: [0.0, 0.0, 1.0],
            min: crate::geometry::Radian(-std::f32::consts::PI),
            max: crate::geometry::Radian(std::f32::consts::PI),
        },
    }
}

/// The fixture figure: pelvis root with torso/head above,
/// two-segment legs below and two-segment arms from the
/// torso, all hinge joints about Z (balance is lost in
/// the X–Y plane). Segment lengths are the rest offsets:
/// legs 0.45 + 0.45 m, torso 0.32 m, head 0.30 m, arms
/// 0.28 m + 0.28 m. An original stylized dummy — see the
/// module docs on the absence of any injury-realism claim.
fn fall_rig() -> Rig {
    let bone = |id: &str, parent: Option<&str>, rest: [Meter; 3]| {
        Bone::new(id, format!("i-{id}"), parent.map(BoneId::new), rest)
    };
    Rig {
        bones: vec![
            bone("pelvis", None, fall_meters(0.0, 0.0, 0.0)),
            bone("torso", Some("pelvis"), fall_meters(0.0, 0.32, 0.0)),
            bone("head", Some("torso"), fall_meters(0.0, 0.30, 0.0)),
            bone("thigh_l", Some("pelvis"), fall_meters(-0.09, -0.45, 0.0)),
            bone("shin_l", Some("thigh_l"), fall_meters(0.0, -0.45, 0.0)),
            bone("thigh_r", Some("pelvis"), fall_meters(0.09, -0.45, 0.0)),
            bone("shin_r", Some("thigh_r"), fall_meters(0.0, -0.45, 0.0)),
            bone("upper_arm_l", Some("torso"), fall_meters(-0.22, 0.22, 0.0)),
            bone(
                "forearm_l",
                Some("upper_arm_l"),
                fall_meters(0.0, -0.28, 0.0),
            ),
            bone("upper_arm_r", Some("torso"), fall_meters(0.22, 0.22, 0.0)),
            bone(
                "forearm_r",
                Some("upper_arm_r"),
                fall_meters(0.0, -0.28, 0.0),
            ),
        ],
        joints: vec![
            revolute_z("j-torso", "pelvis", "torso"),
            revolute_z("j-head", "torso", "head"),
            revolute_z("j-thigh-l", "pelvis", "thigh_l"),
            revolute_z("j-shin-l", "thigh_l", "shin_l"),
            revolute_z("j-thigh-r", "pelvis", "thigh_r"),
            revolute_z("j-shin-r", "thigh_r", "shin_r"),
            revolute_z("j-shoulder-l", "torso", "upper_arm_l"),
            revolute_z("j-elbow-l", "upper_arm_l", "forearm_l"),
            revolute_z("j-shoulder-r", "torso", "upper_arm_r"),
            revolute_z("j-elbow-r", "upper_arm_r", "forearm_r"),
        ],
        attachments: Vec::new(),
    }
}

/// The held lean pose: torso tipped toward +X, knees
/// bent, arms flung asymmetrically. The clip holds this
/// pose (root included) for its last 0.6 s, so the
/// release velocity is zero and the handoff to dynamic
/// ownership transfers pose and (zero) velocity exactly.
fn fall_held_pose() -> Pose {
    use crate::geometry::Radian;
    Pose::rest()
        .with_angle("j-torso", Radian::from_degrees(-20.0))
        .with_angle("j-head", Radian::from_degrees(10.0))
        .with_angle("j-thigh-l", Radian::from_degrees(12.0))
        .with_angle("j-shin-l", Radian::from_degrees(-18.0))
        .with_angle("j-thigh-r", Radian::from_degrees(8.0))
        .with_angle("j-shin-r", Radian::from_degrees(-14.0))
        .with_angle("j-shoulder-l", Radian::from_degrees(30.0))
        .with_angle("j-elbow-l", Radian::from_degrees(-20.0))
        .with_angle("j-shoulder-r", Radian::from_degrees(-35.0))
        .with_angle("j-elbow-r", Radian::from_degrees(25.0))
}

/// The loss-of-balance-and-fall transition spec: 1.2 s of
/// directed sway into the held lean (72 steps at 60 Hz),
/// then release to a 5 s dynamic fall onto the ground
/// slab (300 steps). Original stylized scene; no claim of
/// injury realism is made or implied (see the module docs).
pub fn stylized_fall_spec(source_revision: &str) -> Result<TransitionSpec, TransitionError> {
    use crate::geometry::Radian;
    use crate::motion::clip::{ClipDef, ClipId, Keyframe, LoopMode, RootMotionPolicy, RootPose};
    let rig = fall_rig();
    let held = fall_held_pose();
    let root_pose = |x: f32, y: f32| RootPose {
        translation: fall_meters(x, y, 0.0),
        yaw: Radian::ZERO,
    };
    let clip = ClipDef::new(
        ClipId::new("stylized-fall"),
        1.2,
        LoopMode::Once,
        RootMotionPolicy::ClipOwned,
        vec![
            Keyframe::new(0.0, Pose::rest()).with_root(root_pose(0.0, 0.0)),
            Keyframe::new(0.6, held.clone()).with_root(root_pose(0.12, -0.03)),
            Keyframe::new(1.2, held.clone()).with_root(root_pose(0.12, -0.03)),
        ],
    );
    let dt = 1.0 / 60.0;
    let directed = DirectedBakeRequest::new(source_revision, rig.clone(), clip, dt, 72)
        .with_placement(fall_root_at(0.0, 1.02, 0.0), 0);
    // Dynamic template: same rig, held pose at the composed
    // root (0.12, 0.99, 0); sphere colliders at bone origins
    // under FK at that pose. The resolver overrides the
    // pose/root from the directed end exactly, so this
    // template root is the coherent expectation, not a
    // second source of truth.
    let template_root = fall_root_at(0.12, 0.99, 0.0);
    let world = rig.evaluate_from(&held, template_root)?;
    let mut bone_colliders = Vec::new();
    for bone_world in &world.bones {
        bone_colliders.push((
            bone_world.bone.clone(),
            Collider::sphere(
                format!("c-{}", bone_world.bone),
                "figure",
                Some(bone_world.bone.as_str().to_string()),
                bone_world.world.translation,
                Meter(0.08),
            )?,
        ));
    }
    let rig_desc = RigDesc {
        rig,
        pose: held,
        root_affine: template_root,
        root_motion: MotionKind::Dynamic,
        bone_colliders,
        bone_props: std::collections::BTreeMap::new(),
    };
    let physics = PhysicsBakeRequest::new(
        source_revision,
        PhysicsSceneDesc {
            ground: Some(GroundDesc::new(Meter(0.0))),
            rigs: vec![rig_desc],
            bodies: Vec::new(),
        },
        PhysicsConfig::default(),
        300,
    );
    Ok(TransitionSpec::new(
        source_revision,
        vec![
            IntervalSpec::kinematic(directed),
            IntervalSpec::dynamic(physics),
        ],
        dt,
    ))
}
