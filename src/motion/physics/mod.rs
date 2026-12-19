//! Optional bounded rigid-body simulation over Rapier (SAI-088).
//!
//! Physics lives outside the renderer: this module consumes
//! SAI-087 [`Collider`] proxies and SAI-085 [`Rig`]s, steps a
//! fixed-timestep Rapier world, and publishes resolved states
//! ([`Snapshot`] / [`BodyState`]) that CPU and Bevy consumers
//! alike render from. There is no second scene model: a rig
//! bone becomes a body in its FK frame, a loose body takes its
//! frame from its world collider, ground is a fixed slab, and
//! joint anchors/limits come from the rig declarations. The
//! bake store belongs to SAI-089; this module produces resolved
//! states per step, which is the seam the bake will record.
//! Directed-clip blending belongs to SAI-090 and is not done
//! here: initial conditions are an explicit rig pose.
//!
//! ## Backend gating
//!
//! Everything Rapier is behind the off-by-default
//! `rapier-backend` feature (`rapier3d` 0.36.1, pure Rust, no
//! FFI), following the SAI-087 `parry-backend` pattern: the
//! default and musl builds compile no Rapier code (verified
//! with `cargo tree` without the feature). Compatibility was
//! verified by resolving and running rapier3d 0.36.1 against
//! the crate's pinned stack — a single `parry3d` 0.31.1 in the
//! lockfile (Rapier 0.36 stacks on Parry 0.31) alongside
//! `glam` 0.30, with values crossing through `[f32; 3]` arrays.
//! Without the feature, [`RAPIER_BACKEND_ENABLED`] is `false`
//! and building a world is an explicit [`BACKEND_DISABLED`]
//! error — never a silent no-op or fallback.
//!
//! ## Joint modality: multibody by default, impulse compared
//!
//! The task record asks for a bounded comparison of Rapier
//! multibody (Featherstone articulation) joints against
//! impulse (iterative constraint) joints on the record's
//! fixtures — articulated chains, gravity, ground contact —
//! and one chosen default. The comparison fixture (a released
//! pendulum chain under gravity, 120 steps at 1/60 s, default
//! solver iterations) was measured before choosing:
//! multibody anchor drift was 0.0–1e-6 m for 1- and 3-link
//! chains, impulse drift 1.7e-4 m (1 link) growing to
//! 8.4e-2 m (3 links) as iterative correction lags the chain.
//! The in-tree test `impulse_modality_comparison` re-measures
//! both through this module's public API on the rig fixture
//! (1 m links): multibody drift 9.5e-7 m vs impulse
//! 8.8e-3 m over the same 120 steps. Multibody is
//! therefore the default ([`JointModality::Multibody`]):
//! rigs are trees, and for trees multibody constraints hold
//! by construction while the impulse path is kept available
//! for later non-tree uses (loops, dynamic attachments in
//! SAI-090) where articulation cannot apply. Unsupported
//! setups are errors, never fallbacks: a spherical joint
//! whose swing/twist limits are narrower than free rotation
//! is [`UNSUPPORTED_JOINT`] (Rapier has no swing-cone limit),
//! and a multibody insertion Rapier refuses (non-tree
//! topology) is [`UNSUPPORTED_TOPOLOGY`].
//!
//! ## Determinism: measured scope, declared knobs
//!
//! Determinism is measured, not assumed. With the feature on,
//! repeating a build from the same descriptors and config and
//! stepping the same count yields bit-identical snapshots on
//! the measured platform/config (see the
//! `reproducibility_bit_identical` test): Rapier stepping is
//! single-threaded here (`parallel` is never enabled), bodies
//! and joints are inserted in declaration order, and no
//! hash-map iteration reaches the solver. The configuration
//! surface that affects trajectories — and therefore the
//! scope of any reproducibility claim — is exactly:
//! `dt` ([`PhysicsConfig::dt_secs`]), solver iterations
//! ([`PhysicsConfig::solver_iterations`]), gravity, body
//! insertion order (descriptor order), per-body CCD flags,
//! friction/restitution/density, joint modality and limits,
//! and the `enhanced-determinism` Rapier feature this crate
//! enables (libm-forced transcendentals). Cross-platform
//! bit-identity is NOT claimed: f32 rounding, FMA contraction
//! and libm availability can diverge across targets/CPUs, so
//! a trajectory replayed elsewhere must be compared within a
//! stated tolerance, never bit-wise. That variance is a
//! measured risk carried to SAI-089/SAI-095, not a promise.
//!
//! ## Bounds and errors
//!
//! Resource use is bounded two ways, SAI-048 style:
//! structural caps in [`PhysicsConfig`] (max bodies, joints,
//! colliders per body, steps) are validated before anything
//! is built and enforced again at each step — exceeding one
//! is [`PHYSICS_LIMIT_EXCEEDED`], never a truncation; and
//! the `*_with_context` entry points charge one shared
//! SAI-048 unit per body/joint built and per step taken, so
//! cancellation or budget exhaustion aborts with the
//! operation code and publishes no world/snapshot. Caps
//! bound memory linearly: arenas grow with body/joint/
//! collider counts and a snapshot holds one state per body.
//! Degenerate setups (zero-length revolute/spherical
//! segment, non-finite values, duplicate ids, out-of-range
//! config) are explicit errors with stable codes. Building
//! is atomic: an error publishes no world. `run_steps`
//! checks its step count against the cap up front, but a
//! context abort mid-run leaves the already-taken steps in
//! place (documented at [`PhysicsWorld::run_steps`]).

#[cfg(feature = "rapier-backend")]
mod rapier_backend;

use crate::modules::transforms::Affine3;
use crate::motion::contact::Collider;
use crate::motion::rig::{Bone, BoneId, JointKind, Pose, Rig};
use crate::operation::OperationError;
use crate::scene::Meter;
use glam::{Quat, Vec3};
use serde::Serialize;
use std::collections::BTreeMap;
#[cfg(feature = "rapier-backend")]
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

#[cfg(test)]
mod tests;

#[cfg(feature = "rapier-backend")]
pub use rapier_backend::PhysicsWorld;

/// The configuration or descriptor data is invalid:
/// non-finite or out-of-range values, duplicate ids,
/// unknown bone references, or parameters outside the
/// declared bounds.
pub const INVALID_PHYSICS: &str = "invalid_physics";
/// A joint declaration has no physics equivalent here: a
/// spherical joint with swing/twist limits narrower than
/// free rotation (Rapier has no swing cone), rejected
/// explicitly instead of silently freeing the joint.
pub const UNSUPPORTED_JOINT: &str = "unsupported_joint";
/// The joint graph is not a tree Rapier multibody
/// articulation accepts (a cycle or a body linked twice):
/// insertion was refused, never rewired silently.
pub const UNSUPPORTED_TOPOLOGY: &str = "unsupported_topology";
/// A structural cap — bodies, joints, colliders per body or
/// steps — would be exceeded. Nothing is truncated.
pub const PHYSICS_LIMIT_EXCEEDED: &str = "physics_limit_exceeded";
/// A revolute/spherical segment has zero length, so its
/// swing is undefined: a degenerate setup, rejected.
pub const DEGENERATE_PHYSICS: &str = "degenerate_physics";
/// The world was requested without the `rapier-backend`
/// feature compiled in. Explicit, never a silent fallback.
pub const BACKEND_DISABLED: &str = "backend_disabled";

/// Whether the Rapier backend is compiled into this build.
pub const RAPIER_BACKEND_ENABLED: bool = cfg!(feature = "rapier-backend");

/// Largest admitted fixed timestep, in seconds (20 Hz): a
/// slower step cannot represent the declared fixtures.
pub const MAX_DT_SECS: f32 = 0.05;
/// Largest admitted solver iteration count per step.
pub const MAX_SOLVER_ITERATIONS: u32 = 64;
/// Default fixed timestep: 1/60 s.
pub const DEFAULT_DT_SECS: f32 = 1.0 / 60.0;
/// Default solver iterations per step (Rapier's default).
pub const DEFAULT_SOLVER_ITERATIONS: u32 = 4;
/// Default cap on bodies in one world (ground, rig bones,
/// attachments and loose bodies together).
pub const DEFAULT_MAX_BODIES: u32 = 256;
/// Default cap on joints in one world.
pub const DEFAULT_MAX_JOINTS: u32 = 512;
/// Default cap on colliders attached to one body.
pub const DEFAULT_MAX_COLLIDERS_PER_BODY: u32 = 8;
/// Default cap on steps one world may take (10 simulated
/// minutes at 60 Hz).
pub const DEFAULT_MAX_STEPS: u64 = 36_000;
/// Rest-contact tolerance inherited from SAI-087, in meters:
/// ground clearance within this of zero reads as resting.
pub const REST_TOLERANCE: f32 = 1.0e-3;

/// Physics error with stable code, message and datum path —
/// the same shape as `rig::RigError` and
/// `contact::ContactError`, serialized as
/// `{"error": {"code", "message", "path"}}`.
#[derive(Debug, Clone)]
pub struct PhysicsError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `config.dt_secs`.
    pub path: Option<String>,
}
impl PhysicsError {
    /// Error at `path` (like `config.dt_secs`).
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
impl fmt::Display for PhysicsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for PhysicsError {}
impl Serialize for PhysicsError {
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
impl From<OperationError> for PhysicsError {
    /// SAI-048 aborts keep their stable code so callers see one
    /// code set across the resolver, rig, contact and physics.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}
impl From<crate::motion::rig::RigError> for PhysicsError {
    /// Rig validation defects keep their SAI-085 code, message
    /// and path: the physics builder consumes rigs, it does
    /// not re-judge them.
    fn from(err: crate::motion::rig::RigError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::contact::ContactError> for PhysicsError {
    /// Collider defects keep their SAI-087 code, message and path.
    fn from(err: crate::motion::contact::ContactError) -> Self {
        match err.path {
            Some(path) => Self::at(err.code, err.message, path),
            None => Self::new(err.code, err.message),
        }
    }
}

/// Deterministic identifier of a body, transparent over
/// `String` like the library's other concept ids (SAI-043).
/// Rig bone bodies carry their bone id, attachments their
/// attachment id, loose and ground bodies their declared id;
/// all must be unique in one world.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct BodyId(pub String);
impl BodyId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for BodyId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for BodyId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for BodyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How rig joints are solved. [`JointModality::Multibody`]
/// (Featherstone articulation) is the default: rigs are
/// trees and measured anchor drift on chains is at f32
/// rounding, where impulse joints drift with chain length
/// (see the module docs). [`JointModality::Impulse`] solves
/// each joint as an iterative constraint between independent
/// bodies; kept for later non-tree uses, never substituted
/// silently — the builds differ in trajectory, so the choice
/// is part of the declared configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JointModality {
    /// Articulated multibody tree (default).
    #[default]
    Multibody,
    /// Iterative impulse constraints between rigid bodies.
    Impulse,
}

/// Fixed-step simulation configuration: the determinism
/// surface of the module docs. Every field is validated by
/// [`PhysicsConfig::validate`] before a world is built;
/// out-of-range values are [`INVALID_PHYSICS`], never
/// clamped silently.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PhysicsConfig {
    /// Fixed timestep in seconds; finite, in `(0, `
    /// [`MAX_DT_SECS`]`. Every step advances exactly this.
    pub dt_secs: f32,
    /// Gravity acceleration in m/s² (world space). Default
    /// `[0, -9.81, 0]`: Y up, like the rest of the crate.
    pub gravity: [f32; 3],
    /// Solver iterations per step, in `1..=`
    /// [`MAX_SOLVER_ITERATIONS`].
    pub solver_iterations: u32,
    /// Joint solving modality (see [`JointModality`]).
    pub modality: JointModality,
    /// Maximum bodies (ground + rig bones + attachments +
    /// loose bodies) in one world; at least 1.
    pub max_bodies: u32,
    /// Maximum joints in one world; at least 1.
    pub max_joints: u32,
    /// Maximum colliders attached to one body; at least 1.
    pub max_colliders_per_body: u32,
    /// Maximum steps one world may take over its lifetime;
    /// at least 1. Stepping past it is
    /// [`PHYSICS_LIMIT_EXCEEDED`], not a silent stop.
    pub max_steps: u64,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            dt_secs: DEFAULT_DT_SECS,
            gravity: [0.0, -9.81, 0.0],
            solver_iterations: DEFAULT_SOLVER_ITERATIONS,
            modality: JointModality::Multibody,
            max_bodies: DEFAULT_MAX_BODIES,
            max_joints: DEFAULT_MAX_JOINTS,
            max_colliders_per_body: DEFAULT_MAX_COLLIDERS_PER_BODY,
            max_steps: DEFAULT_MAX_STEPS,
        }
    }
}

impl PhysicsConfig {
    /// Validates every field against its declared bounds.
    pub fn validate(&self) -> Result<(), PhysicsError> {
        if !self.dt_secs.is_finite() || self.dt_secs <= 0.0 || self.dt_secs > MAX_DT_SECS {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                format!(
                    "dt_secs must be finite and in (0, {MAX_DT_SECS}] seconds (fixed-step bound)"
                ),
                "config.dt_secs",
            ));
        }
        let gravity = Vec3::from_array(self.gravity);
        if !gravity.is_finite() || !gravity.length_squared().is_finite() {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "gravity must be finite, in m/s^2",
                "config.gravity",
            ));
        }
        if self.solver_iterations == 0 || self.solver_iterations > MAX_SOLVER_ITERATIONS {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                format!("solver_iterations must be in 1..={MAX_SOLVER_ITERATIONS}"),
                "config.solver_iterations",
            ));
        }
        for (field, value) in [
            ("max_bodies", self.max_bodies),
            ("max_joints", self.max_joints),
            ("max_colliders_per_body", self.max_colliders_per_body),
        ] {
            if value == 0 {
                return Err(PhysicsError::at(
                    INVALID_PHYSICS,
                    format!("{field} must be at least 1"),
                    format!("config.{field}"),
                ));
            }
        }
        if self.max_steps == 0 {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "max_steps must be at least 1",
                "config.max_steps",
            ));
        }
        Ok(())
    }
}

/// Whether a body is held fixed or simulated dynamically.
/// Kinematic bodies are out of scope for this bounded task:
/// directed motion enters as initial conditions (the rig
/// pose), and SAI-090 owns blending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionKind {
    /// Immovable body (anchors, ground).
    Fixed,
    /// Simulated rigid body.
    Dynamic,
}

/// Physical properties shared by every collider of a body.
/// Validated at build: friction finite and non-negative,
/// restitution in `[0, 1]`, density finite and positive.
/// Density only matters to dynamic bodies.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BodyProps {
    /// Coulomb friction coefficient (Rapier default 0.5).
    pub friction: f32,
    /// Restitution (bounciness) in `[0, 1]`; default 0.
    pub restitution: f32,
    /// Mass density in kg/m³; default 1.
    pub density: f32,
    /// Enable continuous collision detection for this body.
    /// Required when the declared speeds move the body more
    /// than a collider thickness per step (see the tunneling
    /// test); off by default because CCD costs steps.
    pub ccd: bool,
}

impl Default for BodyProps {
    fn default() -> Self {
        Self {
            friction: 0.5,
            restitution: 0.0,
            density: 1.0,
            ccd: false,
        }
    }
}

impl BodyProps {
    /// Validates the properties at datum path `prefix`.
    pub fn validate(&self, prefix: &str) -> Result<(), PhysicsError> {
        if !self.friction.is_finite() || self.friction < 0.0 {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "friction must be finite and non-negative",
                format!("{prefix}.friction"),
            ));
        }
        if !self.restitution.is_finite() || !(0.0..=1.0).contains(&self.restitution) {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "restitution must be finite and in [0, 1]",
                format!("{prefix}.restitution"),
            ));
        }
        if !self.density.is_finite() || self.density <= 0.0 {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "density must be finite and positive, in kg/m^3",
                format!("{prefix}.density"),
            ));
        }
        Ok(())
    }
}

/// One loose (non-rig) body: a SAI-087 world-space collider
/// plus motion, initial velocities and physical properties.
/// The body frame is derived from the collider — sphere
/// center, capsule midpoint with Y along the segment, box
/// center/rotation — so the collider sits at its local
/// origin. Velocities are world-space m/s and rad/s.
#[derive(Clone, Debug)]
pub struct BodyDesc {
    /// Stable body identifier (unique in the world).
    pub id: BodyId,
    /// World-space physical proxy at build time.
    pub collider: Collider,
    /// Fixed or dynamic.
    pub motion: MotionKind,
    /// Initial linear velocity, `[x, y, z]` m/s.
    pub linear_velocity: [f32; 3],
    /// Initial angular velocity, `[x, y, z]` rad/s.
    pub angular_velocity: [f32; 3],
    /// Friction, restitution, density and CCD flag.
    pub props: BodyProps,
}

impl BodyDesc {
    /// A dynamic body at rest from a world collider.
    pub fn dynamic(id: impl Into<BodyId>, collider: Collider) -> Self {
        Self {
            id: id.into(),
            collider,
            motion: MotionKind::Dynamic,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            props: BodyProps::default(),
        }
    }
    /// A fixed body from a world collider.
    pub fn fixed(id: impl Into<BodyId>, collider: Collider) -> Self {
        Self {
            motion: MotionKind::Fixed,
            ..Self::dynamic(id, collider)
        }
    }
}

/// Static ground slab: a fixed cuboid whose top face is the
/// plane `y = ground_y`, centered at the world origin in X/Z
/// with `half_extents_xz` half extents and `thickness` depth
/// below the plane. Validated at build (finite, positive).
#[derive(Clone, Debug, PartialEq)]
pub struct GroundDesc {
    /// Body identifier of the slab (unique in the world).
    pub id: BodyId,
    /// Height of the slab's top face, in meters.
    pub ground_y: Meter,
    /// Half extents in X and Z, in meters; positive.
    pub half_extents_xz: [f32; 2],
    /// Slab thickness below the plane, in meters; positive.
    pub thickness: f32,
}

impl GroundDesc {
    /// A 20 m × 20 m slab, 1 m thick, under id `ground`.
    pub fn new(ground_y: Meter) -> Self {
        Self {
            id: BodyId::new("ground"),
            ground_y,
            half_extents_xz: [10.0, 10.0],
            thickness: 1.0,
        }
    }
    /// Validates the slab dimensions at build.
    pub fn validate(&self, prefix: &str) -> Result<(), PhysicsError> {
        if !self.ground_y.0.is_finite() {
            return Err(PhysicsError::at(
                INVALID_PHYSICS,
                "ground_y must be finite, in meters",
                format!("{prefix}.ground_y"),
            ));
        }
        for (field, value) in [
            ("half_extents_xz[0]", self.half_extents_xz[0]),
            ("half_extents_xz[1]", self.half_extents_xz[1]),
            ("thickness", self.thickness),
        ] {
            if !value.is_finite() || value <= 0.0 {
                return Err(PhysicsError::at(
                    INVALID_PHYSICS,
                    format!("{field} must be finite and positive, in meters"),
                    format!("{prefix}.{field}"),
                ));
            }
        }
        Ok(())
    }
}

/// One rig as a physics subtree: the SAI-085 rig, its
/// initial pose and root placement (the FK inputs that place
/// every bone body), the root's motion kind, world-space
/// colliders already attached to bones, and per-bone
/// property overrides. Bone bodies are dynamic unless they
/// are the root of a [`MotionKind::Fixed`] rig; bone ids
/// become body ids and must be unique across the world.
/// Attachments become bodies rigidly (fixed-joint) bound to
/// their bone, without colliders in this bounded task —
/// a declared limit, not a silent drop: their resolved
/// affines are published like every other body's.
#[derive(Clone, Debug)]
pub struct RigDesc {
    /// The typed rig (validated as SAI-085 validates it).
    pub rig: Rig,
    /// Initial pose placing the bone bodies.
    pub pose: Pose,
    /// Root placement composed under the rig (FK input).
    pub root_affine: Affine3,
    /// Whether the root bone body is fixed or dynamic.
    /// Non-root bones are always dynamic under their joints.
    pub root_motion: MotionKind,
    /// World-space colliders per bone (several allowed, up
    /// to `max_colliders_per_body`). Derive them with
    /// SAI-087 from the same FK affines the builder uses —
    /// `rig.evaluate_from(&pose, &root_affine)` — so local
    /// offsets are the descriptor placements; any consistent
    /// world collider converts correctly regardless.
    pub bone_colliders: Vec<(BoneId, Collider)>,
    /// Per-bone property overrides; bones absent here take
    /// [`BodyProps::default()`]. Keys must name rig bones.
    pub bone_props: BTreeMap<BoneId, BodyProps>,
}

impl RigDesc {
    /// A dynamic-root rig at rest pose, identity root.
    pub fn new(rig: Rig) -> Self {
        Self {
            rig,
            pose: Pose::rest(),
            root_affine: Affine3::identity(),
            root_motion: MotionKind::Dynamic,
            bone_colliders: Vec::new(),
            bone_props: BTreeMap::new(),
        }
    }
}

/// Everything one world is built from, in declared order:
/// an optional ground slab, then rigs in slice order (bones
/// in FK order, attachments after their rig's bones), then
/// loose bodies in slice order. This insertion order is
/// part of the determinism surface — the same descriptors
/// in a different order are a different configuration.
#[derive(Clone, Debug, Default)]
pub struct PhysicsSceneDesc {
    /// Optional static ground slab.
    pub ground: Option<GroundDesc>,
    /// Rig subtrees, in insertion order.
    pub rigs: Vec<RigDesc>,
    /// Loose bodies, in insertion order.
    pub bodies: Vec<BodyDesc>,
}

/// Resolved state of one body after a step: translation in
/// meters, rotation quaternion `[x, y, z, w]` (the SAI-070
/// wire convention), velocities in m/s and rad/s. This is
/// the seam CPU renderers, Bevy and the SAI-089 bake consume;
/// the renderer never reads Rapier state directly.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BodyState {
    /// Body this state belongs to.
    pub body: BodyId,
    /// World translation, meters.
    pub translation: [f32; 3],
    /// World rotation quaternion `[x, y, z, w]`, normalized.
    pub rotation: [f32; 4],
    /// Linear velocity, m/s.
    pub linear_velocity: [f32; 3],
    /// Angular velocity, rad/s.
    pub angular_velocity: [f32; 3],
}

impl BodyState {
    /// The rigid world placement (identity scale): the
    /// SAI-070 [`Affine3`] a renderer composes under.
    pub fn affine(&self) -> Affine3 {
        let quat = Quat::from_xyzw(
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
            self.rotation[3],
        )
        .normalize();
        Affine3 {
            linear: glam::Mat3::from_quat(quat),
            translation: Vec3::from_array(self.translation),
        }
    }
}

/// Resolved state of every body after `step` fixed steps:
/// bodies in build (declaration) order, `time_seconds` the
/// simulated time `step * dt` (f64 product of the declared
/// step count and timestep). One snapshot is one resolved
/// pose set — publishing it is what a bake records (SAI-089).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    /// Steps taken when this snapshot was read.
    pub step: u64,
    /// Simulated time in seconds: `step as f64 * dt as f64`.
    pub time_seconds: f64,
    /// Body states in declaration order.
    pub bodies: Vec<BodyState>,
}

impl Snapshot {
    /// State of body `id`, when present.
    pub fn body(&self, id: &BodyId) -> Option<&BodyState> {
        self.bodies.iter().find(|b| &b.body == id)
    }
    /// World affine of body `id`, when present — for a rig
    /// bone body, the bone's resolved placement, directly
    /// comparable with SAI-085 FK output.
    pub fn affine_of(&self, id: &BodyId) -> Option<Affine3> {
        self.body(id).map(BodyState::affine)
    }
}

/// Feature-off world stub: with no `rapier-backend` feature
/// there is nothing to step, and building says so with
/// [`BACKEND_DISABLED`] instead of disappearing from the API.
/// The real [`PhysicsWorld`] (feature on) shares these
/// signatures; the descriptor/config types above are always
/// available so validation code compiles in both builds.
#[cfg(not(feature = "rapier-backend"))]
pub struct PhysicsWorld {
    config: PhysicsConfig,
}

#[cfg(not(feature = "rapier-backend"))]
impl PhysicsWorld {
    /// Returns [`BACKEND_DISABLED`]: compile with
    /// `--features rapier-backend` to simulate.
    pub fn build(_desc: &PhysicsSceneDesc, config: &PhysicsConfig) -> Result<Self, PhysicsError> {
        config.validate()?;
        Err(PhysicsError::new(
            BACKEND_DISABLED,
            "the Rapier backend is not compiled in; enable the `rapier-backend` feature",
        ))
    }

    /// The configuration this (unbuilt) world was asked for.
    pub fn config(&self) -> &PhysicsConfig {
        &self.config
    }
}

/// Depth of each bone (root = 0), for deterministic joint
/// insertion: parents always precede children. The rig is
/// validated acyclic before this is used in the builder.
#[allow(dead_code)]
pub(crate) fn bone_depths(rig: &Rig) -> BTreeMap<BoneId, usize> {
    let parent_of: BTreeMap<&str, Option<&str>> = rig
        .bones
        .iter()
        .map(|b| (b.id.as_str(), b.parent.as_ref().map(|p| p.as_str())))
        .collect();
    let mut depths = BTreeMap::new();
    for bone in &rig.bones {
        let mut depth = 0usize;
        let mut current = bone.parent.as_ref().map(|p| p.as_str());
        let mut guard = 0usize;
        while let Some(parent) = current {
            depth += 1;
            guard += 1;
            if guard > rig.bones.len() {
                break;
            }
            current = parent_of.get(parent).copied().flatten();
        }
        depths.insert(bone.id.clone(), depth);
    }
    depths
}

/// Joint anchor of `child` in its parent bone's frame — the
/// SAI-085 child joint anchor (`rest_translation + pivot`) —
/// and of the parent (`parent.pivot`). Exposed for tests and
/// for consumers measuring segment preservation on resolved
/// snapshots without a second FK implementation.
pub fn joint_anchors(parent: &Bone, child: &Bone) -> (Vec3, Vec3) {
    let parent_anchor = Vec3::new(parent.pivot[0].0, parent.pivot[1].0, parent.pivot[2].0);
    let child_anchor = Vec3::new(
        child.rest_translation[0].0 + child.pivot[0].0,
        child.rest_translation[1].0 + child.pivot[1].0,
        child.rest_translation[2].0 + child.pivot[2].0,
    );
    (parent_anchor, child_anchor)
}

/// Whether `kind` has a faithful physics equivalent here:
/// fixed, revolute (with optional limits) and prismatic
/// always; spherical only when its swing/twist limits admit
/// every rotation (Rapier ball joints have no swing cone),
/// otherwise [`UNSUPPORTED_JOINT`] naming the joint.
pub fn check_joint_supported(kind: &JointKind, joint_path: &str) -> Result<(), PhysicsError> {
    if let JointKind::Spherical {
        twist_axis: _,
        swing_max,
        twist_min,
        twist_max,
    } = kind
    {
        let eps = 1.0e-6;
        let pi = std::f32::consts::PI;
        if swing_max.0 < pi - eps || twist_min.0 > -pi + eps || twist_max.0 < pi - eps {
            return Err(PhysicsError::at(
                UNSUPPORTED_JOINT,
                "a spherical joint with swing/twist limits narrower than free rotation \
                 has no Rapier equivalent (no swing cone); refusing to free it silently",
                joint_path.to_string(),
            ));
        }
    }
    Ok(())
}

/// Ids declared more than once in `ids`, first repeat order —
/// the duplicate check shared by the builder's id validation.
#[cfg(feature = "rapier-backend")]
pub(crate) fn first_duplicate<'a>(ids: &[&'a str]) -> Option<&'a str> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    ids.iter().copied().find(|id| !seen.insert(*id))
}
