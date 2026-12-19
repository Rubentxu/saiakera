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
//! Units throughout: meters, radians, seconds,
//! right-handed Y-up, quaternions `[x, y, z, w]`.

use crate::modules::transforms::Affine3;
use crate::motion::bake::{
    BakeError, BakeLimits, DIRECTED_CROSS_PLATFORM_TOLERANCE, DIRECTED_SOLVER_VERSION,
    DeterminismClass, DirectedBakeRequest, GENERATOR_VERSION, MotionTrack,
    PHYSICS_CROSS_PLATFORM_TOLERANCE, PHYSICS_SOLVER_VERSION, PhysicsBakeRequest, SampledBody,
    TRACK_UNITS, TRACK_VERSION, TrackHeader, TrackSample, TrackSourceKind,
    bake_directed_with_context, bake_physics_with_context, directed_input_digest,
    physics_input_digest,
};
use crate::motion::contact::{Collider, ColliderKind};
use crate::motion::physics::{
    GroundDesc, MotionKind, PhysicsConfig, PhysicsSceneDesc, RAPIER_BACKEND_ENABLED, RigDesc,
};
use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig};
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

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

/// One body's velocity at one boundary, applicable
/// exactly once. Applying **assigns** the velocity to the
/// target arrays (it never adds), and a second application
/// is [`DOUBLE_TRANSFER`] with the target untouched: the
/// exactly-once contract is enforced here, not by
/// convention, so a resolver path that tried to seed the
/// same handoff twice fails instead of doubling velocity.
#[derive(Clone, Debug, PartialEq)]
pub struct VelocityTransfer {
    /// Body whose velocity this carries.
    pub body: String,
    /// Linear velocity, m/s world space.
    pub linear_velocity: [f32; 3],
    /// Angular velocity, rad/s world space.
    pub angular_velocity: [f32; 3],
    applied: bool,
}

impl VelocityTransfer {
    /// A handoff velocity for `body`, not yet applied.
    pub fn new(
        body: impl Into<String>,
        linear_velocity: [f32; 3],
        angular_velocity: [f32; 3],
    ) -> Self {
        Self {
            body: body.into(),
            linear_velocity,
            angular_velocity,
            applied: false,
        }
    }
    /// Whether this transfer has been applied.
    pub fn is_applied(&self) -> bool {
        self.applied
    }
    /// Assigns the carried velocities to the target state
    /// arrays, exactly once. A second call is
    /// [`DOUBLE_TRANSFER`] and changes nothing.
    pub fn apply_once(
        &mut self,
        target_linear: &mut [f32; 3],
        target_angular: &mut [f32; 3],
    ) -> Result<(), TransitionError> {
        if self.applied {
            return Err(TransitionError::at(
                DOUBLE_TRANSFER,
                format!(
                    "the handoff velocity for body `{}` was already applied once; \
                     transfers assign by exactly-once application, never by addition",
                    self.body
                ),
                format!("body:{}", self.body),
            ));
        }
        *target_linear = self.linear_velocity;
        *target_angular = self.angular_velocity;
        self.applied = true;
        Ok(())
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
    /// total steps + 1, boundaries shared).
    pub fn total_steps(&self) -> u64 {
        self.intervals.iter().map(IntervalSpec::steps).sum()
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
    /// colliders are declared.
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
    /// Minimum ground clearance over all samples and
    /// placed colliders (SAI-087), meters; `None` when no
    /// dynamic interval declares ground + colliders.
    pub min_ground_clearance_m: Option<f32>,
    /// Ground clearance at the final sample (minimum
    /// over colliders), meters.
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

// ---------------------------------------------------------------------
// Internal helpers: body declarations, digests, quaternion math.
// ---------------------------------------------------------------------

fn push_chunk(buf: &mut Vec<u8>, chunk: &[u8]) {
    buf.extend_from_slice(&(chunk.len() as u64).to_le_bytes());
    buf.extend_from_slice(chunk);
}
fn push_str(buf: &mut Vec<u8>, value: &str) {
    push_chunk(buf, value.as_bytes());
}
fn push_u64(buf: &mut Vec<u8>, value: u64) {
    push_chunk(buf, &value.to_le_bytes());
}
fn push_f32(buf: &mut Vec<u8>, value: f32) {
    push_chunk(buf, &value.to_bits().to_le_bytes());
}
fn push_bool(buf: &mut Vec<u8>, value: bool) {
    push_chunk(buf, &[u8::from(value)]);
}

/// Bodies a physics description will store, in SAI-088
/// snapshot (declaration) order (the SAI-089 helper,
/// recomputed here because it is private to `bake`).
fn physics_body_ids(desc: &PhysicsSceneDesc) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(ground) = &desc.ground {
        ids.push(ground.id.as_str().to_string());
    }
    for rig_desc in &desc.rigs {
        for bone in &rig_desc.rig.bones {
            ids.push(bone.id.as_str().to_string());
        }
        for attachment in &rig_desc.rig.attachments {
            ids.push(attachment.id.as_str().to_string());
        }
    }
    for body in &desc.bodies {
        ids.push(body.id.as_str().to_string());
    }
    ids
}

/// Bodies one interval declares ownership for, in its
/// source's stored order (ground included only for
/// dynamic sources; kinematics synthesize it later).
fn declared_bodies(interval: &IntervalSpec) -> Vec<String> {
    match &interval.source {
        IntervalSource::Kinematic(request) => request
            .rig
            .bones
            .iter()
            .map(|b| b.id.as_str().to_string())
            .chain(
                request
                    .rig
                    .attachments
                    .iter()
                    .map(|a| a.id.as_str().to_string()),
            )
            .collect(),
        IntervalSource::Dynamic(request) => physics_body_ids(&request.desc),
    }
}

/// The ground slab declared by the first dynamic interval
/// that has one, when every dynamic ground agrees.
fn spec_ground(spec: &TransitionSpec) -> Option<GroundDesc> {
    spec.intervals
        .iter()
        .find_map(|interval| match &interval.source {
            IntervalSource::Dynamic(request) => request.desc.ground.clone(),
            IntervalSource::Kinematic(_) => None,
        })
}

/// Body universe of the stitched track in stored order,
/// with the ownership-gap check: every non-ground body
/// must be declared by every interval (a body missing
/// from one interval has no owner there). Ground is
/// first when any dynamic interval declares it.
fn universe_bodies(spec: &TransitionSpec) -> Result<Vec<String>, TransitionError> {
    let mut universe: Vec<String> = Vec::new();
    for interval in &spec.intervals {
        for body in declared_bodies(interval) {
            if !universe.contains(&body) {
                universe.push(body);
            }
        }
    }
    if let Some(ground) = spec_ground(spec) {
        let ground_id = ground.id.as_str().to_string();
        universe.retain(|body| body != &ground_id);
        universe.insert(0, ground_id);
    }
    for (index, interval) in spec.intervals.iter().enumerate() {
        let declared = declared_bodies(interval);
        for body in &universe {
            let is_ground = spec_ground(spec).is_some_and(|g| g.id.as_str() == body);
            if !is_ground && !declared.contains(body) {
                return Err(TransitionError::at(
                    OWNERSHIP_GAP,
                    format!(
                        "body `{body}` has no declared ownership in interval {index} \
                         ({:?}); every body needs an owner in every interval",
                        interval.ownership()
                    ),
                    format!("intervals[{index}].body:{body}"),
                ));
            }
        }
    }
    Ok(universe)
}

/// Rotation matrix → quaternion `[x, y, z, w]` (Shepperd's
/// method; recomputed here as in SAI-087/088/089).
fn mat3_to_quat(m: Mat3) -> Quat {
    let c = m.to_cols_array();
    let (m00, m10, m20) = (c[0], c[1], c[2]);
    let (m01, m11, m21) = (c[3], c[4], c[5]);
    let (m02, m12, m22) = (c[6], c[7], c[8]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m12 + m21) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize()
}

fn quat_of(body: &SampledBody) -> Quat {
    Quat::from_xyzw(
        body.rotation[0],
        body.rotation[1],
        body.rotation[2],
        body.rotation[3],
    )
    .normalize()
}

/// Angle of the shortest rotation between two unit
/// quaternions, radians in `[0, π]`. Computed as
/// `2·atan2(|vec|, w)` of the sign-aligned delta (the
/// [`angular_velocity_between`] form): near zero rotation
/// `acos(dot)` is ill-conditioned and reports ~1e-3 rad
/// of rounding noise for identical quaternions, which
/// would masquerade as replay/pose rotation error.
fn rotation_angle(a: Quat, b: Quat) -> f32 {
    let mut delta = b * a.inverse();
    if delta.w < 0.0 {
        delta = -delta;
    }
    2.0 * Vec3::new(delta.x, delta.y, delta.z).length().atan2(delta.w)
}

/// World angular velocity taking `qa` to `qb` over `dt`:
/// the quaternion delta `qb ∘ qa⁻¹` as axis × angle / dt.
fn angular_velocity_between(qa: Quat, qb: Quat, dt: f32) -> Vec3 {
    let mut qb = qb;
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    let dq = qb * qa.inverse();
    let vec = Vec3::new(dq.x, dq.y, dq.z);
    let len = vec.length();
    if len < 1.0e-8 || dt <= 0.0 {
        return Vec3::ZERO;
    }
    // Angle of dq is 2·atan2(|vec|, w) with w ≥ 0 after sign
    // alignment; the axis is the normalized vector part.
    let magnitude = (2.0 * len.atan2(dq.w)) / dt;
    vec.normalize() * magnitude
}

/// Affine of a stored body state (identity scale).
fn affine_of(body: &SampledBody) -> Affine3 {
    Affine3 {
        linear: Mat3::from_quat(quat_of(body)),
        translation: Vec3::from_array(body.translation),
    }
}

/// Body frame (translation + rotation) derived from a
/// world-space collider — the SAI-088 rule, recomputed
/// here for incoming-start affines of loose bodies.
fn frame_of_collider(collider: &Collider) -> Affine3 {
    match collider.kind {
        ColliderKind::Sphere { center, .. } => Affine3 {
            linear: Mat3::IDENTITY,
            translation: center,
        },
        ColliderKind::Capsule { seg_a, seg_b, .. } => {
            let mid = (seg_a + seg_b) * 0.5;
            let dir = seg_b - seg_a;
            let rot = if dir.length_squared() > 0.0 && dir.is_finite() {
                Quat::from_rotation_arc(Vec3::Y, dir.normalize())
            } else {
                Quat::IDENTITY
            };
            Affine3 {
                linear: Mat3::from_quat(rot),
                translation: mid,
            }
        }
        ColliderKind::Box {
            center, rotation, ..
        } => Affine3 {
            linear: rotation,
            translation: center,
        },
    }
}

/// Input digest of a transition spec: the SAI-089 reuse
/// key discipline applied to ownership. Covers the
/// generator versions, each interval's ownership kind,
/// the interval source's own SAI-089 input digest,
/// declared starts, drop declarations, body overrides,
/// the shared sample clock and the handoff tolerances.
/// The source revision is provenance and excluded, as in
/// SAI-089: editing an interval's ownership rotates the
/// digest, a camera-only or revision-only edit does not.
pub fn transition_input_digest(spec: &TransitionSpec) -> String {
    let mut buf: Vec<u8> = Vec::new();
    push_str(&mut buf, "transition");
    push_u64(&mut buf, u64::from(TRANSITION_GENERATOR_VERSION));
    push_u64(&mut buf, u64::from(GENERATOR_VERSION));
    push_str(&mut buf, PHYSICS_SOLVER_VERSION);
    push_str(&mut buf, DIRECTED_SOLVER_VERSION);
    push_f32(&mut buf, spec.dt_secs);
    push_u64(&mut buf, u64::from(spec.world_origin));
    push_u64(&mut buf, spec.max_intervals);
    let h = &spec.handoff;
    push_f32(&mut buf, h.max_pose_error_m);
    push_f32(&mut buf, h.max_rotation_error_rad);
    push_f32(&mut buf, h.max_velocity_error_mps);
    push_f32(&mut buf, h.max_angular_velocity_error_radps);
    push_u64(&mut buf, spec.intervals.len() as u64);
    for interval in &spec.intervals {
        push_str(&mut buf, interval.ownership().stamp());
        match &interval.source {
            IntervalSource::Kinematic(request) => {
                push_str(&mut buf, &directed_input_digest(request));
            }
            IntervalSource::Dynamic(request) => {
                push_str(&mut buf, &physics_input_digest(request));
            }
        }
        push_u64(&mut buf, interval.declared_start.unwrap_or(u64::MAX));
        push_bool(&mut buf, interval.declare_velocity_drop);
        push_u64(&mut buf, interval.body_ownership.len() as u64);
        for (body, ownership) in &interval.body_ownership {
            push_str(&mut buf, body);
            push_str(&mut buf, ownership.stamp());
        }
    }
    crate::planner::hash_document_revision(b"saiakera:transition-input:v1", &buf)
}

/// Fixed ground body state synthesized into kinematic
/// samples: the slab centre, identity rotation, zero
/// velocity (the SAI-088 ground placement, constant).
fn ground_body(ground: &GroundDesc) -> SampledBody {
    SampledBody {
        body: crate::motion::bake::BodyIdText::new(ground.id.as_str()),
        translation: [0.0, ground.ground_y.0 - ground.thickness * 0.5, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
    }
}

/// Reorders one baked interval track into universe order,
/// synthesizing the fixed ground body where the source
/// kind does not store it. Rewrite of sample times to the
/// stitched clock happens at append time.
fn reorder_track(
    source: &MotionTrack,
    universe: &[String],
    ground: Option<&GroundDesc>,
) -> Vec<TrackSample> {
    let mut out = Vec::with_capacity(source.samples.len());
    for sample in &source.samples {
        let mut bodies = Vec::with_capacity(universe.len());
        for id in universe {
            if let Some(body) = sample.bodies.iter().find(|b| b.body.as_str() == id) {
                bodies.push(body.clone());
            } else if let Some(ground) = ground.filter(|g| g.id.as_str() == id) {
                bodies.push(ground_body(ground));
            }
        }
        out.push(TrackSample {
            time_seconds: sample.time_seconds,
            bodies,
        });
    }
    out
}

/// Incoming-start world affines of a kinematic interval:
/// its clip sample at time 0 through FK under the
/// composed root, exactly as the directed bake reads it.
fn kinematic_start_affines(
    request: &DirectedBakeRequest,
) -> Result<BTreeMap<String, Affine3>, TransitionError> {
    let sample = request.clip.sample(0.0)?;
    let root = request.root_affine.compose(&sample.root_local_affine());
    let world = request.rig.evaluate_from(&sample.pose, root)?;
    let mut affines = BTreeMap::new();
    for bone in &world.bones {
        affines.insert(bone.bone.as_str().to_string(), bone.world);
    }
    for attachment in &world.attachments {
        affines.insert(attachment.attachment.as_str().to_string(), attachment.world);
    }
    Ok(affines)
}

/// Incoming-start world affines of a dynamic request:
/// FK affines per rig, collider frames for loose bodies,
/// the fixed placement for ground.
fn dynamic_start_affines(
    request: &PhysicsBakeRequest,
) -> Result<BTreeMap<String, Affine3>, TransitionError> {
    let mut affines = BTreeMap::new();
    if let Some(ground) = &request.desc.ground {
        affines.insert(
            ground.id.as_str().to_string(),
            Affine3 {
                linear: Mat3::IDENTITY,
                translation: Vec3::new(0.0, ground.ground_y.0 - ground.thickness * 0.5, 0.0),
            },
        );
    }
    for rig_desc in &request.desc.rigs {
        let world = rig_desc
            .rig
            .evaluate_from(&rig_desc.pose, rig_desc.root_affine)?;
        for bone in &world.bones {
            affines.insert(bone.bone.as_str().to_string(), bone.world);
        }
        for attachment in &world.attachments {
            affines.insert(attachment.attachment.as_str().to_string(), attachment.world);
        }
    }
    for body in &request.desc.bodies {
        affines.insert(
            body.id.as_str().to_string(),
            frame_of_collider(&body.collider),
        );
    }
    Ok(affines)
}

/// Transferred velocity per body at a boundary: stored
/// velocities for a dynamic predecessor; finite
/// differences of the last two stored samples for a
/// kinematic predecessor (`known = false` when that
/// predecessor stored a single sample).
#[derive(Clone, Copy)]
struct TransferredVelocity {
    linear: Vec3,
    angular: Vec3,
    known: bool,
}

fn transferred_velocities(
    prev_samples: &[TrackSample],
    prev_ownership: Ownership,
    dt_secs: f32,
) -> BTreeMap<String, TransferredVelocity> {
    let mut out = BTreeMap::new();
    let last = prev_samples.last();
    let previous = if prev_samples.len() >= 2 {
        Some(&prev_samples[prev_samples.len() - 2])
    } else {
        None
    };
    if let Some(last) = last {
        for body in &last.bodies {
            let id = body.body.as_str().to_string();
            match prev_ownership {
                Ownership::Dynamic => out.insert(
                    id,
                    TransferredVelocity {
                        linear: Vec3::from_array(body.linear_velocity),
                        angular: Vec3::from_array(body.angular_velocity),
                        known: true,
                    },
                ),
                Ownership::Kinematic => match previous {
                    Some(prev) => {
                        let prev_body = prev.bodies.iter().find(|b| b.body.as_str() == id);
                        match prev_body {
                            Some(prev_body) => {
                                let linear = (Vec3::from_array(body.translation)
                                    - Vec3::from_array(prev_body.translation))
                                    / dt_secs;
                                let angular = angular_velocity_between(
                                    quat_of(prev_body),
                                    quat_of(body),
                                    dt_secs,
                                );
                                out.insert(
                                    id,
                                    TransferredVelocity {
                                        linear,
                                        angular,
                                        known: true,
                                    },
                                )
                            }
                            None => out.insert(
                                id,
                                TransferredVelocity {
                                    linear: Vec3::ZERO,
                                    angular: Vec3::ZERO,
                                    known: false,
                                },
                            ),
                        }
                    }
                    None => out.insert(
                        id,
                        TransferredVelocity {
                            linear: Vec3::ZERO,
                            angular: Vec3::ZERO,
                            known: false,
                        },
                    ),
                },
            };
        }
    }
    out
}

/// Max segment-length error of one rig at one stored
/// sample: |parent-pivot world − child-pivot world|
/// against the SAI-085 segment length (the measurement
/// the SAI-088 tests apply to snapshots).
fn joint_error_at(rig: &Rig, bodies: &[SampledBody]) -> f32 {
    let affine_of_id = |id: &str| -> Option<Affine3> {
        bodies.iter().find(|b| b.body.as_str() == id).map(affine_of)
    };
    let mut worst = 0.0f32;
    for joint in &rig.joints {
        let rest = rig.segment_length(joint.child_bone.as_str());
        let (Some(parent), Some(child), Some(rest)) = (
            rig.bones.iter().find(|b| b.id == joint.parent_bone),
            rig.bones.iter().find(|b| b.id == joint.child_bone),
            rest,
        ) else {
            continue;
        };
        let (Some(parent_affine), Some(child_affine)) = (
            affine_of_id(parent.id.as_str()),
            affine_of_id(child.id.as_str()),
        ) else {
            continue;
        };
        let pivot = |bone: &Bone| Vec3::new(bone.pivot[0].0, bone.pivot[1].0, bone.pivot[2].0);
        let pa = parent_affine.apply_point(pivot(parent));
        let ca = child_affine.apply_point(pivot(child));
        worst = worst.max((pa.distance(ca) - rest).abs());
    }
    worst
}

/// Pre-simulation validation of the whole spec: revision,
/// clock agreement, per-interval source validation,
/// declared starts (gap/overlap), body overrides, ground
/// agreement, structural caps and the feature gate — in
/// that order, before any interval is baked.
fn validate_spec(
    spec: &TransitionSpec,
    limits: &BakeLimits,
    universe: &[String],
) -> Result<(), TransitionError> {
    if spec.source_revision.is_empty() {
        return Err(TransitionError::at(
            INVALID_TRANSITION,
            "source_revision must name the source document revision (non-empty)",
            "source_revision",
        ));
    }
    if spec.intervals.is_empty() {
        return Err(TransitionError::at(
            INVALID_TRANSITION,
            "the spec declares no intervals; ownership must be declared for at least one interval",
            "intervals",
        ));
    }
    if !spec.dt_secs.is_finite() || spec.dt_secs <= 0.0 {
        return Err(TransitionError::at(
            INVALID_TRANSITION,
            "dt_secs must be finite and positive, in seconds",
            "dt_secs",
        ));
    }
    spec.handoff.validate()?;
    limits.validate()?;
    if spec.max_intervals == 0 {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            "max_intervals must be at least 1",
            "max_intervals",
        ));
    }
    if spec.intervals.len() as u64 > spec.max_intervals {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the spec declares {} intervals and max_intervals is {}",
                spec.intervals.len(),
                spec.max_intervals
            ),
            "intervals",
        ));
    }
    let mut expected_start: u64 = 0;
    let mut reference_ground: Option<GroundDesc> = None;
    for (index, interval) in spec.intervals.iter().enumerate() {
        let path = format!("intervals[{index}]");
        if interval.dt_secs() != spec.dt_secs {
            return Err(TransitionError::at(
                INVALID_TRANSITION,
                format!(
                    "interval {index} samples at {} s but the spec clock is {} s; \\
                     a stitched track has one sample clock",
                    interval.dt_secs(),
                    spec.dt_secs
                ),
                format!("{path}.dt_secs"),
            ));
        }
        if interval.world_origin() != spec.world_origin {
            return Err(TransitionError::at(
                INVALID_TRANSITION,
                format!(
                    "interval {index} starts at world origin {} but the spec origin is {}",
                    interval.world_origin(),
                    spec.world_origin
                ),
                format!("{path}.world_origin"),
            ));
        }
        match &interval.source {
            IntervalSource::Kinematic(request) => {
                request.clip.validate()?;
                request.clip.validate_against(&request.rig)?;
                if request.rig.bones.is_empty() && request.rig.attachments.is_empty() {
                    return Err(TransitionError::at(
                        INVALID_TRANSITION,
                        "the rig declares no bodies",
                        format!("{path}.rig"),
                    ));
                }
            }
            IntervalSource::Dynamic(request) => {
                request.config.validate()?;
                if request.steps > request.config.max_steps {
                    return Err(TransitionError::at(
                        TRANSITION_LIMIT_EXCEEDED,
                        format!(
                            "interval {index} needs {} steps and its physics config max_steps is {}",
                            request.steps, request.config.max_steps
                        ),
                        format!("{path}.steps"),
                    ));
                }
                if let Some(ground) = &request.desc.ground {
                    ground.validate("ground")?;
                    match &reference_ground {
                        None => reference_ground = Some(ground.clone()),
                        Some(reference) if reference != ground => {
                            return Err(TransitionError::at(
                                INVALID_TRANSITION,
                                format!(
                                    "interval {index} declares a different ground slab \
                                     (`{}`) than an earlier dynamic interval (`{}`)",
                                    ground.id, reference.id
                                ),
                                format!("{path}.desc.ground"),
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(declared) = interval.declared_start {
            if declared < expected_start {
                return Err(TransitionError::at(
                    OWNERSHIP_OVERLAP,
                    format!(
                        "interval {index} declares start sample {declared} but samples \
                         before {expected_start} already have an owner; intervals may \
                         not overlap"
                    ),
                    format!("{path}.declared_start"),
                ));
            }
            if declared > expected_start {
                return Err(TransitionError::at(
                    OWNERSHIP_GAP,
                    format!(
                        "interval {index} declares start sample {declared} but the \
                         previous interval ends at sample {expected_start}; samples \
                         in between would have no owner"
                    ),
                    format!("{path}.declared_start"),
                ));
            }
        }
        let declared = declared_bodies(interval);
        for (body, ownership) in &interval.body_ownership {
            if !declared.contains(body) {
                return Err(TransitionError::at(
                    INVALID_TRANSITION,
                    format!(
                        "interval {index} declares ownership for body `{body}` which \
                         its source does not store"
                    ),
                    format!("{path}.body:{body}"),
                ));
            }
            if *ownership != interval.ownership() {
                return Err(TransitionError::at(
                    OWNERSHIP_CONFLICT,
                    format!(
                        "interval {index} declares body `{body}` as {:?} but its \
                         source resolves {:?}; one body has one owner per interval",
                        ownership,
                        interval.ownership()
                    ),
                    format!("{path}.body:{body}"),
                ));
            }
        }
        expected_start += interval.steps();
    }
    let total_steps = spec.total_steps();
    if total_steps > limits.max_steps {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition needs {total_steps} steps and max_steps is {}",
                limits.max_steps
            ),
            "steps",
        ));
    }
    if universe.len() as u64 > u64::from(limits.max_bodies) {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition stores {} bodies per sample and max_bodies is {}",
                universe.len(),
                limits.max_bodies
            ),
            "bodies",
        ));
    }
    let values = (total_steps + 1).saturating_mul(universe.len() as u64);
    if values > limits.max_sample_values {
        return Err(TransitionError::at(
            TRANSITION_LIMIT_EXCEEDED,
            format!(
                "the transition would store {values} body-samples and max_sample_values is {}",
                limits.max_sample_values
            ),
            "steps",
        ));
    }
    let has_dynamic = spec
        .intervals
        .iter()
        .any(|interval| interval.ownership() == Ownership::Dynamic);
    if has_dynamic && !RAPIER_BACKEND_ENABLED {
        return Err(TransitionError::new(
            BACKEND_DISABLED,
            "a dynamic interval needs the Rapier backend; enable the \
             `rapier-backend` feature (kinematic-only specs resolve without it)",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Ground-contact residuals (SAI-087 placement) and SAI-089 sealing.
// ---------------------------------------------------------------------

/// One collider in its body-local reference frame: the
/// template collider and the body affine at which the
/// physics builder localized it (`Rᵀ·(p − t)` per point).
struct ColliderRef {
    body: String,
    collider: Collider,
    build_affine: Affine3,
}

/// References from the first dynamic interval's effective
/// request (after any handoff pose override, matching
/// how the builder localized the colliders).
fn build_collider_refs(request: &PhysicsBakeRequest) -> Result<Vec<ColliderRef>, TransitionError> {
    let mut refs = Vec::new();
    for rig_desc in &request.desc.rigs {
        let world = rig_desc
            .rig
            .evaluate_from(&rig_desc.pose, rig_desc.root_affine)?;
        for (bone, collider) in &rig_desc.bone_colliders {
            if let Some(bone_world) = world.bone(bone.as_str()) {
                refs.push(ColliderRef {
                    body: bone.as_str().to_string(),
                    collider: collider.clone(),
                    build_affine: bone_world.world,
                });
            }
        }
    }
    for body in &request.desc.bodies {
        refs.push(ColliderRef {
            body: body.id.as_str().to_string(),
            collider: body.collider.clone(),
            build_affine: frame_of_collider(&body.collider),
        });
    }
    Ok(refs)
}

/// Places template colliders at one stored sample's body
/// affines: points map by `R_sample·R_buildᵀ·(p − t_build)
/// + t_sample`; box rotations by `R_sample·R_buildᵀ·R_box`.
fn place_colliders(refs: &[ColliderRef], bodies: &[SampledBody]) -> Vec<Collider> {
    let mut out = Vec::with_capacity(refs.len());
    for reference in refs {
        let Some(sample_body) = bodies.iter().find(|b| b.body.as_str() == reference.body) else {
            continue;
        };
        let sample_affine = affine_of(sample_body);
        let build_inv = reference.build_affine.linear.inverse();
        let rel = sample_affine.linear * build_inv;
        let place_point = |p: Vec3| -> Vec3 {
            sample_affine.translation + rel * (p - reference.build_affine.translation)
        };
        let kind = match reference.collider.kind {
            ColliderKind::Sphere { center, radius } => ColliderKind::Sphere {
                center: place_point(center),
                radius,
            },
            ColliderKind::Capsule {
                seg_a,
                seg_b,
                radius,
            } => ColliderKind::Capsule {
                seg_a: place_point(seg_a),
                seg_b: place_point(seg_b),
                radius,
            },
            ColliderKind::Box {
                center,
                rotation,
                half_extents,
            } => ColliderKind::Box {
                center: place_point(center),
                rotation: rel * rotation,
                half_extents,
            },
        };
        out.push(Collider {
            id: reference.collider.id.clone(),
            actor: reference.collider.actor.clone(),
            part: reference.collider.part.clone(),
            kind,
        });
    }
    out
}

/// Minimum SAI-087 ground clearance at one sample, meters
/// (negative = penetration), or `None` without ground /
/// colliders.
fn ground_clearance_at(
    refs: &[ColliderRef],
    ground: Option<&GroundDesc>,
    bodies: &[SampledBody],
) -> Option<f32> {
    let ground = ground?;
    if refs.is_empty() {
        return None;
    }
    let placed = place_colliders(refs, bodies);
    let mut worst: Option<f32> = None;
    for collider in &placed {
        if let Ok(report) = crate::motion::contact::ground_query(collider, ground.ground_y) {
            worst = Some(worst.map_or(report.clearance.0, |w: f32| w.min(report.clearance.0)));
        }
    }
    worst
}

/// Serializable mirror of the SAI-088 settings, rebuilt
/// from a config (the SAI-089 document form).
fn track_settings(config: &PhysicsConfig) -> crate::motion::bake::TrackPhysicsSettings {
    crate::motion::bake::TrackPhysicsSettings {
        dt_secs: config.dt_secs,
        gravity: config.gravity,
        solver_iterations: config.solver_iterations,
        modality: match config.modality {
            crate::motion::physics::JointModality::Multibody => "multibody".to_string(),
            crate::motion::physics::JointModality::Impulse => "impulse".to_string(),
        },
        max_bodies: config.max_bodies,
        max_joints: config.max_joints,
        max_colliders_per_body: config.max_colliders_per_body,
        max_steps: config.max_steps,
    }
}

/// Content digest sealing, recomputed with the SAI-089
/// recipe (domain-separated Blake3 over the header with
/// its seal blanked, plus every sample): the stitched
/// track must pass [`MotionTrack::validate`] unchanged.
fn seal_content_digest(header: &TrackHeader, samples: &[TrackSample]) -> String {
    #[derive(Serialize)]
    struct ContentView<'a> {
        header: &'a TrackHeader,
        samples: &'a [TrackSample],
    }
    let mut sealed = header.clone();
    sealed.content_digest = String::new();
    let bytes = serde_json::to_vec(&ContentView {
        header: &sealed,
        samples,
    })
    .expect("track content serializes");
    crate::planner::hash_document_revision(b"saiakera:motion-track-content:v1", &bytes)
}

/// Rig/collider digest field of a stitched header: hash
/// over the body universe and every interval's source
/// digest (ownership enters through the input digest;
/// this field names the stored bodies' provenance).
fn transition_rig_digest(spec: &TransitionSpec, universe: &[String]) -> String {
    let mut buf: Vec<u8> = Vec::new();
    push_u64(&mut buf, universe.len() as u64);
    for body in universe {
        push_str(&mut buf, body);
    }
    for interval in &spec.intervals {
        match &interval.source {
            IntervalSource::Kinematic(request) => {
                push_str(&mut buf, &directed_input_digest(request));
            }
            IntervalSource::Dynamic(request) => {
                push_str(&mut buf, &physics_input_digest(request));
            }
        }
    }
    crate::planner::hash_document_revision(b"saiakera:transition-rig:v1", &buf)
}

// ---------------------------------------------------------------------
// Resolver: boundary preparation, then per-interval bake + stitch.
// ---------------------------------------------------------------------

/// What the previous interval handed over, kept across
/// the loop iteration that consumes it.
struct PrevInterval {
    samples: Vec<TrackSample>,
    ownership: Ownership,
    kinematic_request: Option<DirectedBakeRequest>,
}

/// Velocity outcome of one boundary preparation:
/// residuals and declared drops.
struct BoundaryOutcome {
    velocity_error_mps: f32,
    angular_velocity_error_radps: f32,
    transferred_max_linear_speed_mps: f32,
    transferred_max_angular_speed_radps: f32,
    dropped: Vec<DroppedVelocity>,
}

impl BoundaryOutcome {
    fn observe(&mut self, transferred: &TransferredVelocity) {
        self.transferred_max_linear_speed_mps = self
            .transferred_max_linear_speed_mps
            .max(transferred.linear.length());
        self.transferred_max_angular_speed_radps = self
            .transferred_max_angular_speed_radps
            .max(transferred.angular.length());
    }
    fn observe_error(&mut self, linear_error: f32, angular_error: f32) {
        self.velocity_error_mps = self.velocity_error_mps.max(linear_error);
        self.angular_velocity_error_radps = self.angular_velocity_error_radps.max(angular_error);
    }
    fn record_drop(&mut self, body: &str, transferred: &TransferredVelocity) {
        self.dropped.push(DroppedVelocity {
            body: body.to_string(),
            linear_velocity: transferred.linear.to_array(),
            angular_velocity: transferred.angular.to_array(),
        });
    }
}

fn impossible(index: usize, body: &str, message: impl Into<String>) -> TransitionError {
    TransitionError::at(
        IMPOSSIBLE_TRANSFER,
        message.into(),
        format!("intervals[{index}].body:{body}"),
    )
}

/// Prepares a dynamic interval for its incoming handoff:
/// rig pose override from a kinematic predecessor, loose
/// velocity seeding (exactly once, by assignment), and
/// the rig-velocity seam rule (see the module docs).
#[allow(clippy::too_many_arguments)]
fn prepare_dynamic(
    index: usize,
    interval: &IntervalSpec,
    effective: &mut PhysicsBakeRequest,
    prev: &PrevInterval,
    transferred: &BTreeMap<String, TransferredVelocity>,
    policy: &HandoffPolicy,
    universe: &[String],
    ground_id: Option<&str>,
) -> Result<BoundaryOutcome, TransitionError> {
    // Pose override: a kinematic predecessor's end pose
    // (clip sample at its end time + composed root) is
    // exactly the FK pose the dynamic rig starts from.
    if prev.ownership == Ownership::Kinematic
        && effective.desc.rigs.len() == 1
        && let Some(kreq) = &prev.kinematic_request
    {
        let rig_desc = &mut effective.desc.rigs[0];
        let prev_ids: BTreeSet<String> = kreq
            .rig
            .bones
            .iter()
            .map(|b| b.id.as_str().to_string())
            .chain(
                kreq.rig
                    .attachments
                    .iter()
                    .map(|a| a.id.as_str().to_string()),
            )
            .collect();
        let next_ids: BTreeSet<String> = rig_desc
            .rig
            .bones
            .iter()
            .map(|b| b.id.as_str().to_string())
            .chain(
                rig_desc
                    .rig
                    .attachments
                    .iter()
                    .map(|a| a.id.as_str().to_string()),
            )
            .collect();
        let prev_joints: BTreeSet<String> = kreq
            .rig
            .joints
            .iter()
            .map(|j| j.id.as_str().to_string())
            .collect();
        let next_joints: BTreeSet<String> = rig_desc
            .rig
            .joints
            .iter()
            .map(|j| j.id.as_str().to_string())
            .collect();
        if prev_ids == next_ids && prev_joints == next_joints {
            let t_end = kreq.steps as f64 * f64::from(kreq.dt_secs);
            let sample = kreq.clip.sample(t_end)?;
            rig_desc.pose = sample.pose.clone();
            rig_desc.root_affine = kreq.root_affine.compose(&sample.root_local_affine());
        }
    }
    let loose_ids: BTreeSet<String> = effective
        .desc
        .bodies
        .iter()
        .map(|b| b.id.as_str().to_string())
        .collect();
    let mut outcome = BoundaryOutcome {
        velocity_error_mps: 0.0,
        angular_velocity_error_radps: 0.0,
        transferred_max_linear_speed_mps: 0.0,
        transferred_max_angular_speed_radps: 0.0,
        dropped: Vec::new(),
    };
    for body in universe {
        if Some(body.as_str()) == ground_id {
            continue;
        }
        let Some(tr) = transferred.get(body) else {
            continue;
        };
        outcome.observe(tr);
        if !tr.known && !interval.declare_velocity_drop {
            return Err(impossible(
                index,
                body,
                format!(
                    "interval {index} body `{body}`: the outgoing velocity at the \
                     handoff is unknown (the predecessor stored a single sample); \
                     declare a velocity drop or give the predecessor a step"
                ),
            ));
        }
        if loose_ids.contains(body) {
            let desc_body = effective
                .desc
                .bodies
                .iter_mut()
                .find(|b| b.id.as_str() == body)
                .expect("loose id set came from this descriptor");
            let template_linear = Vec3::from_array(desc_body.linear_velocity);
            let template_angular = Vec3::from_array(desc_body.angular_velocity);
            let linear_error = (tr.linear - template_linear).length();
            let angular_error = (tr.angular - template_angular).length();
            if interval.declare_velocity_drop {
                if linear_error > policy.max_velocity_error_mps
                    || angular_error > policy.max_angular_velocity_error_radps
                {
                    outcome.record_drop(body, tr);
                }
                outcome.observe_error(linear_error, angular_error);
            } else {
                if linear_error > policy.max_velocity_error_mps
                    || angular_error > policy.max_angular_velocity_error_radps
                {
                    return Err(TransitionError::at(
                        VELOCITY_MISMATCH,
                        format!(
                            "interval {index} body `{body}`: template velocity \
                             {template_linear:?} / {template_angular:?} disagrees with \
                             the transferred handoff {:?} / {:?} beyond tolerance; \
                             the spec declares two different handoffs",
                            tr.linear, tr.angular
                        ),
                        format!("intervals[{index}].body:{body}"),
                    ));
                }
                let mut transfer = VelocityTransfer::new(
                    body.clone(),
                    tr.linear.to_array(),
                    tr.angular.to_array(),
                );
                transfer.apply_once(
                    &mut desc_body.linear_velocity,
                    &mut desc_body.angular_velocity,
                )?;
                outcome.observe_error(0.0, 0.0);
            }
        } else {
            // Rig bone / attachment: the SAI-088 seam has
            // no velocity setter for these bodies.
            let linear_speed = tr.linear.length();
            let angular_speed = tr.angular.length();
            if linear_speed > policy.max_velocity_error_mps
                || angular_speed > policy.max_angular_velocity_error_radps
            {
                if interval.declare_velocity_drop {
                    outcome.record_drop(body, tr);
                    outcome.observe_error(linear_speed, angular_speed);
                } else {
                    return Err(impossible(
                        index,
                        body,
                        format!(
                            "interval {index} body `{body}`: transferring velocity \
                             {linear_speed:.6} m/s (angular {angular_speed:.6} rad/s) \
                             into dynamic ownership is impossible through the SAI-088 \
                             seam, which seeds rig poses but not rig velocities; \
                             declare a velocity drop on this interval or hand off \
                             from rest"
                        ),
                    ));
                }
            } else {
                outcome.observe_error(linear_speed, angular_speed);
            }
        }
    }
    Ok(outcome)
}

/// Prepares a kinematic interval for its incoming
/// handoff: directed ownership has no velocity state, so
/// a moving handoff is impossible unless declared dropped.
fn prepare_kinematic(
    index: usize,
    interval: &IntervalSpec,
    transferred: &BTreeMap<String, TransferredVelocity>,
    policy: &HandoffPolicy,
    universe: &[String],
    ground_id: Option<&str>,
) -> Result<BoundaryOutcome, TransitionError> {
    let mut outcome = BoundaryOutcome {
        velocity_error_mps: 0.0,
        angular_velocity_error_radps: 0.0,
        transferred_max_linear_speed_mps: 0.0,
        transferred_max_angular_speed_radps: 0.0,
        dropped: Vec::new(),
    };
    for body in universe {
        if Some(body.as_str()) == ground_id {
            continue;
        }
        let Some(tr) = transferred.get(body) else {
            continue;
        };
        outcome.observe(tr);
        if !tr.known && !interval.declare_velocity_drop {
            return Err(impossible(
                index,
                body,
                format!(
                    "interval {index} body `{body}`: the outgoing velocity at the \
                     handoff is unknown (the predecessor stored a single sample); \
                     declare a velocity drop or give the predecessor a step"
                ),
            ));
        }
        let linear_speed = tr.linear.length();
        let angular_speed = tr.angular.length();
        outcome.observe_error(linear_speed, angular_speed);
        if linear_speed > policy.max_velocity_error_mps
            || angular_speed > policy.max_angular_velocity_error_radps
        {
            if interval.declare_velocity_drop {
                outcome.record_drop(body, tr);
            } else {
                return Err(impossible(
                    index,
                    body,
                    format!(
                        "interval {index} body `{body}`: transferring velocity \
                         {linear_speed:.6} m/s (angular {angular_speed:.6} rad/s) \
                         into kinematic ownership is impossible: directed FK has \
                         no dynamic velocity state; declare a velocity drop on \
                         this interval or hand off from rest"
                    ),
                ));
            }
        }
    }
    Ok(outcome)
}

/// Pose/rotation residual between the outgoing last
/// sample and an incoming start-affine map.
struct PoseResidual {
    translation_m: f32,
    rotation_rad: f32,
    worst_body: String,
    worst_rotation_body: String,
}

fn pose_residual(
    prev_last: &TrackSample,
    next_affines: &BTreeMap<String, Affine3>,
    universe: &[String],
    ground_id: Option<&str>,
) -> PoseResidual {
    let mut translation_m = 0.0f32;
    let mut rotation_rad = 0.0f32;
    let mut worst_body = String::new();
    let mut worst_rotation_body = String::new();
    for body in universe {
        if Some(body.as_str()) == ground_id {
            continue;
        }
        let (Some(prev_body), Some(next)) = (
            prev_last.bodies.iter().find(|b| b.body.as_str() == body),
            next_affines.get(body),
        ) else {
            continue;
        };
        let dist = Vec3::from_array(prev_body.translation).distance(next.translation);
        let rot = rotation_angle(quat_of(prev_body), mat3_to_quat(next.linear));
        if dist > translation_m {
            translation_m = dist;
            worst_body = body.clone();
        }
        if rot > rotation_rad {
            rotation_rad = rot;
            worst_rotation_body = body.clone();
        }
    }
    PoseResidual {
        translation_m,
        rotation_rad,
        worst_body,
        worst_rotation_body,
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
    let universe = universe_bodies(spec)?;
    validate_spec(spec, limits, &universe)?;
    let ground = spec_ground(spec);
    let ground_id: Option<String> = ground.as_ref().map(|g| g.id.as_str().to_string());
    let mut rigs: Vec<Rig> = Vec::new();
    for interval in &spec.intervals {
        match &interval.source {
            IntervalSource::Kinematic(request) => rigs.push(request.rig.clone()),
            IntervalSource::Dynamic(request) => {
                for rig_desc in &request.desc.rigs {
                    rigs.push(rig_desc.rig.clone());
                }
            }
        }
    }
    let dt = f64::from(spec.dt_secs);
    let mut stitched: Vec<TrackSample> = Vec::new();
    let mut transitions: Vec<TransitionResidual> = Vec::new();
    let mut replay_translation = 0.0f32;
    let mut replay_rotation = 0.0f32;
    let mut prev: Option<PrevInterval> = None;
    let mut collider_refs: Option<Vec<ColliderRef>> = None;
    let mut first_physics_settings: Option<crate::motion::bake::TrackPhysicsSettings> = None;

    for (index, interval) in spec.intervals.iter().enumerate() {
        let mut effective = interval.source.clone();
        let mut boundary: Option<BoundaryOutcome> = None;
        let mut pose: Option<PoseResidual> = None;
        if let Some(prev_interval) = &prev {
            let transferred = transferred_velocities(
                &prev_interval.samples,
                prev_interval.ownership,
                spec.dt_secs,
            );
            boundary = Some(match &mut effective {
                IntervalSource::Dynamic(request) => prepare_dynamic(
                    index,
                    interval,
                    request,
                    prev_interval,
                    &transferred,
                    &spec.handoff,
                    &universe,
                    ground_id.as_deref(),
                )?,
                IntervalSource::Kinematic(_) => prepare_kinematic(
                    index,
                    interval,
                    &transferred,
                    &spec.handoff,
                    &universe,
                    ground_id.as_deref(),
                )?,
            });
            let next_affines = match &effective {
                IntervalSource::Kinematic(request) => kinematic_start_affines(request)?,
                IntervalSource::Dynamic(request) => dynamic_start_affines(request)?,
            };
            let prev_last = prev_interval
                .samples
                .last()
                .expect("a baked interval stores at least one sample");
            let residual = pose_residual(prev_last, &next_affines, &universe, ground_id.as_deref());
            if residual.translation_m > spec.handoff.max_pose_error_m
                || residual.rotation_rad > spec.handoff.max_rotation_error_rad
            {
                // Name the body responsible for the exceeded
                // dimension (a bone rotating about its own
                // pivot can jump in rotation at zero
                // translation error).
                let culprit = if residual.translation_m > spec.handoff.max_pose_error_m {
                    &residual.worst_body
                } else {
                    &residual.worst_rotation_body
                };
                return Err(TransitionError::at(
                    POSE_DISCONTINUITY,
                    format!(
                        "interval {index} body `{culprit}`: pose at the boundary differs by \
                         {:.6} m / {:.6} rad, beyond the declared handoff tolerance \
                         {:.6} m / {:.6} rad; the incoming interval would teleport \
                         the body",
                        residual.translation_m,
                        residual.rotation_rad,
                        spec.handoff.max_pose_error_m,
                        spec.handoff.max_rotation_error_rad
                    ),
                    format!("intervals[{index}].body:{culprit}"),
                ));
            }
            pose = Some(residual);
        }
        let source_track = match &effective {
            IntervalSource::Kinematic(request) => {
                bake_directed_with_context(request, limits, ctx).map_err(TransitionError::from)?
            }
            IntervalSource::Dynamic(request) => {
                if first_physics_settings.is_none() {
                    first_physics_settings = Some(track_settings(&request.config));
                }
                if collider_refs.is_none() {
                    collider_refs = Some(build_collider_refs(request)?);
                }
                bake_physics_with_context(request, limits, ctx).map_err(TransitionError::from)?
            }
        };
        let reordered = reorder_track(&source_track, &universe, ground.as_ref());
        for (sample_index, sample) in reordered.iter().enumerate() {
            if sample.bodies.len() != universe.len() {
                return Err(TransitionError::at(
                    OWNERSHIP_GAP,
                    format!(
                        "interval {index} sample {sample_index} stores {} bodies and \
                         the scene declares {}; a body has no owner there",
                        sample.bodies.len(),
                        universe.len()
                    ),
                    format!("intervals[{index}]"),
                ));
            }
        }
        if let (Some(prev_interval), Some(outcome), Some(residual)) = (&prev, &boundary, &pose) {
            let prev_last = prev_interval
                .samples
                .last()
                .expect("a baked interval stores at least one sample");
            let mut joint_error = 0.0f32;
            for rig in &rigs {
                joint_error = joint_error.max(joint_error_at(rig, &prev_last.bodies));
                joint_error = joint_error.max(joint_error_at(rig, &reordered[0].bodies));
            }
            let clearance = match &collider_refs {
                Some(refs) => ground_clearance_at(refs, ground.as_ref(), &prev_last.bodies),
                None => None,
            };
            transitions.push(TransitionResidual {
                from_interval: index - 1,
                to_interval: index,
                from_ownership: prev_interval.ownership,
                to_ownership: interval.ownership(),
                boundary_sample: stitched.len() as u64 - 1,
                pose_error_m: residual.translation_m,
                rotation_error_rad: residual.rotation_rad,
                velocity_error_mps: outcome.velocity_error_mps,
                angular_velocity_error_radps: outcome.angular_velocity_error_radps,
                transferred_max_linear_speed_mps: outcome.transferred_max_linear_speed_mps,
                transferred_max_angular_speed_radps: outcome.transferred_max_angular_speed_radps,
                dropped: outcome.dropped.clone(),
                joint_error_m: joint_error,
                ground_clearance_m: clearance,
                ground_penetration_m: clearance.map(|c| (-c).max(0.0)),
            });
        }
        let skip_first = prev.is_some();
        for (local_index, sample) in reordered.iter().enumerate() {
            if skip_first && local_index == 0 {
                continue;
            }
            ctx.charge(1)?;
            if let Some(source_sample) = source_track.samples.get(local_index) {
                for body in &sample.bodies {
                    if Some(body.body.as_str()) == ground_id.as_deref() {
                        continue;
                    }
                    if let Some(source_body) = source_sample
                        .bodies
                        .iter()
                        .find(|b| b.body.as_str() == body.body.as_str())
                    {
                        let dist = Vec3::from_array(body.translation)
                            .distance(Vec3::from_array(source_body.translation));
                        replay_translation = replay_translation.max(dist);
                        replay_rotation = replay_rotation
                            .max(rotation_angle(quat_of(body), quat_of(source_body)));
                    }
                }
            }
            let global_index = stitched.len() as u64;
            stitched.push(TrackSample {
                time_seconds: global_index as f64 * dt,
                bodies: sample.bodies.clone(),
            });
        }
        prev = Some(PrevInterval {
            samples: reordered,
            ownership: interval.ownership(),
            kinematic_request: match &effective {
                IntervalSource::Kinematic(request) => Some(request.clone()),
                IntervalSource::Dynamic(_) => None,
            },
        });
    }

    let mut max_joint_error = 0.0f32;
    for sample in &stitched {
        for rig in &rigs {
            max_joint_error = max_joint_error.max(joint_error_at(rig, &sample.bodies));
        }
    }
    let (mut min_clearance, mut final_clearance) = (None::<f32>, None::<f32>);
    if let Some(refs) = &collider_refs {
        for sample in &stitched {
            if let Some(clearance) = ground_clearance_at(refs, ground.as_ref(), &sample.bodies) {
                min_clearance = Some(min_clearance.map_or(clearance, |c| c.min(clearance)));
            }
        }
        if let Some(last) = stitched.last() {
            final_clearance = ground_clearance_at(refs, ground.as_ref(), &last.bodies);
        }
    }
    let (mut final_linear, mut final_angular) = (0.0f32, 0.0f32);
    if let Some(last) = stitched.last() {
        for body in &last.bodies {
            if Some(body.body.as_str()) == ground_id.as_deref() {
                continue;
            }
            final_linear = final_linear.max(Vec3::from_array(body.linear_velocity).length());
            final_angular = final_angular.max(Vec3::from_array(body.angular_velocity).length());
        }
    }

    let any_dynamic = spec
        .intervals
        .iter()
        .any(|interval| interval.ownership() == Ownership::Dynamic);
    let any_kinematic = spec
        .intervals
        .iter()
        .any(|interval| interval.ownership() == Ownership::Kinematic);
    let solver_stamp = match (any_dynamic, any_kinematic) {
        (true, true) => format!(
            "{TRANSITION_SOLVER_VERSION}:{}+{}",
            PHYSICS_SOLVER_VERSION, DIRECTED_SOLVER_VERSION
        ),
        (true, false) => format!("{TRANSITION_SOLVER_VERSION}:{PHYSICS_SOLVER_VERSION}"),
        _ => format!("{TRANSITION_SOLVER_VERSION}:{DIRECTED_SOLVER_VERSION}"),
    };
    let mut header = TrackHeader {
        version: TRACK_VERSION,
        generator_version: GENERATOR_VERSION,
        solver_version: solver_stamp,
        source_kind: if any_dynamic {
            TrackSourceKind::Physics
        } else {
            TrackSourceKind::Directed
        },
        source_revision: spec.source_revision.clone(),
        rig_collider_digest: transition_rig_digest(spec, &universe),
        input_digest: transition_input_digest(spec),
        content_digest: String::new(),
        determinism_class: DeterminismClass::SamePlatformBitIdentical,
        cross_platform_tolerance: if any_dynamic {
            PHYSICS_CROSS_PLATFORM_TOLERANCE
        } else {
            DIRECTED_CROSS_PLATFORM_TOLERANCE
        },
        units: TRACK_UNITS.to_string(),
        dt_secs: spec.dt_secs,
        world_origin: spec.world_origin,
        body_ids: universe,
        sample_count: 0,
        steps_taken: 0,
        physics_settings: first_physics_settings,
        directed_clip_fingerprint: None,
    };
    header.sample_count = stitched.len() as u64;
    header.steps_taken = header.sample_count.saturating_sub(1);
    header.content_digest = seal_content_digest(&header, &stitched);
    let track = MotionTrack {
        header,
        samples: stitched,
    };
    track.validate()?;
    Ok(ResolvedTransition {
        track,
        report: ResidualReport {
            transitions,
            max_joint_error_m: max_joint_error,
            min_ground_clearance_m: min_clearance,
            final_ground_clearance_m: final_clearance,
            final_max_linear_speed_mps: final_linear,
            final_max_angular_speed_radps: final_angular,
            replay_max_translation_error_m: replay_translation,
            replay_max_rotation_error_rad: replay_rotation,
        },
    })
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
