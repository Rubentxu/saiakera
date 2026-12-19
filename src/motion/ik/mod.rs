//! Bounded analytic inverse kinematics and contact targets
//! (SAI-086) over SAI-085 rigs.
//!
//! Given end-effector contact targets (a world position, an
//! optional bend pole and an optional desired end orientation),
//! this module solves the two joints of a two-bone chain
//! (a limb: root bone → mid bone → end bone) analytically:
//! the law of cosines places the mid joint on the reachable
//! circle, an explicit signed angle about each declared joint
//! axis — or, for a spherical root joint, the unique rotation
//! carrying the rest upper-arm direction and hinge axis onto
//! the bend plane — gives the joint values, and forward
//! kinematics (SAI-085, consumed unchanged) verifies the
//! result. The reported residual is measured on that FK
//! evaluation, never on the solver's internal geometry, so a
//! mismatch between the two can only make a solution look
//! worse, never better. Segment lengths are never stretched:
//! unreachable targets are aimed at with the reach clamped to
//! `[|L1 − L2|, L1 + L2]`, and the shortfall is reported.
//!
//! ## Supported chains (declared scope)
//!
//! Exactly two combinations, both over the chain's two driven
//! joints (the joint driving the mid bone and the joint
//! driving the end bone):
//!
//! - **Revolute + revolute (planar)**: both axes are parallel
//!   (as declared, in their parent frames) and both segment
//!   directions at rest are perpendicular to their hinge axis.
//!   Motion stays in the plane perpendicular to the axis; a
//!   target off that plane is solved by projection and the
//!   dropped component is reported ([`IkCause::OutOfPlane`]).
//! - **Spherical + revolute**: a ball root joint (hip or
//!   shoulder) plus a hinge (knee or elbow) whose axis is
//!   perpendicular to both segment directions at rest. The
//!   spherical rotation is the one mapping the rest basis
//!   `(upper direction, hinge axis, their cross)` onto
//!   `(solved upper direction, bend-plane normal, their
//!   cross)`; its swing/twist decomposition must respect the
//!   declared limits (clamped by the same decomposition the
//!   SAI-085 FK clamp uses, reimplemented here because the
//!   rig's copy is private), and the hinge angle then follows
//!   by signed angle about the hinge axis.
//!
//! Every other combination — a fixed or prismatic joint in
//! the chain, revolute + spherical, spherical + spherical,
//! non-parallel revolute axes, or rest geometry whose segment
//! direction is not perpendicular to its hinge axis — is
//! rejected with [`UNSUPPORTED_CHAIN`]; a chain whose bones
//! are not parent → child → grandchild, or that names unknown
//! bones/joints, is rejected with [`INVALID_CHAIN`]. Zero or
//! near-zero segment lengths are [`DEGENERATE_CHAIN`].
//!
//! ## Branch policy (deterministic, documented)
//!
//! The elbow/knee offset from the root→target line has two
//! mirror solutions. The solver picks exactly one, in this
//! order, and never searches: (1) the side of the caller's
//! pole direction (its component perpendicular to the
//! root→target direction); (2) failing that, the side of the
//! base pose's mid joint; (3) failing that, a fixed
//! perpendicular (the bend-plane normal crossed with the
//! root→target direction, positive sign; planar case the
//! axis crossed with it). Joint-limit clamping applies to
//! the picked branch only — the other branch is not tried
//! secretly. There is no randomness and no iteration: equal
//! inputs give bit-equal joint values, in any call order.
//!
//! ## Residuals, limits and honesty
//!
//! A [`IkSolution`] always carries a pose, the FK-achieved
//! effector position, the residual vector and distance, an
//! optional orientation residual (radians, when the target
//! declared an orientation), the list of [`IkCause`]s that
//! bound the solution and whether it `reached` the target.
//! `reached` holds only when the cause list is empty, the
//! FK residual is within [`POSITION_TOLERANCE`] and any
//! orientation residual is within
//! [`ORIENTATION_TOLERANCE`]. Unreachable targets report
//! [`IkCause::TooFar`] / [`IkCause::TooClose`]; a target at
//! the chain root is [`IkCause::SingularTarget`] (its
//! direction is undefined, so it is never reported reached,
//! even when an equal-length fold lands exactly on it);
//! clamped joints report [`IkCause::JointLimit`],
//! [`IkCause::SwingLimit`] or [`IkCause::TwistLimit`] naming
//! the joint. Orientation targets are verified against the
//! position solution's end orientation, not solved for: a
//! two-bone position solution determines the end orientation,
//! so a mismatch is reported ([`IkCause::OrientationUnmet`]),
//! never silently absorbed. Nothing is clamped-and-claimed:
//! clamping only ever produces a worse, reported residual.
//!
//! ## Multiple targets and conflicts
//!
//! [`solve_targets`] solves several chains against one base
//! pose and merges their joint values. Two targets conflict
//! when one's driven joints can move the other's effector:
//! they share a driven joint, or one's solved joints drive
//! an ancestor of the other's chain. Conflicting targets
//! keep the base pose values, are reported in
//! [`MultiIkSolution::conflicts`] with per-target
//! [`IkCause::TargetConflict`], and are never partially
//! satisfied by dropping one silently. Disjoint chains
//! (two feet, two hands, feet and hands together) solve
//! independently against the base pose and merge exactly.
//!
//! ## Charges, units and tolerances
//!
//! The plain entry points run FK twice per target (base
//! evaluation and verification) without a context, like
//! SAI-085's plain FK. The `with_context` entry points thread
//! one SAI-048 [`OperationContext`](crate::operation::OperationContext):
//! each internal FK evaluation charges one unit per bone and
//! per attachment (the rig's own accounting), so a single
//! solve charges two evaluations and a multi solve charges
//! two per target plus one merged verification; cancellation
//! and budget aborts keep their stable operation codes and
//! publish no solution. Positions are meters ([`Meter`]),
//! angles radians ([`Radian`]), quaternions `[x, y, z, w]`
//! Hamilton normalized before use, right-handed Y-up — the
//! SAI-070/085 conventions, reused unchanged. The effector
//! point of a chain is a declared offset in the end bone's
//! frame (default its origin); the target is that point's
//! desired world position, in the same world space as the
//! `root_world` placement the caller evaluates FK under.
//!
//! The spherical clamp decomposition below duplicates the
//! SAI-085 joint clamp (private to `rig::joint`) so IK can
//! predict exactly what FK will do with a spherical value;
//! if that decomposition changes there, this copy must
//! change with it. IK never writes into `rig`: it consumes
//! `Rig::validate`, `Rig::validate_pose`, bone/joint
//! declarations and FK evaluations only.

use crate::geometry::Radian;
use crate::modules::transforms::Affine3;
use crate::motion::rig::{BoneId, JointId, JointKind, JointValue, Pose, Rig, RigError};
use crate::operation::OperationContext;
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;

#[cfg(test)]
mod tests;

/// A contact target is invalid: a non-finite position, pole or
/// orientation component, a zero pole direction, or a zero
/// orientation quaternion.
pub const INVALID_TARGET: &str = "invalid_ik_target";
/// A chain declaration is invalid: unknown bones or joints, or
/// bones that are not parent → child → grandchild.
pub const INVALID_CHAIN: &str = "invalid_ik_chain";
/// The chain's joint kinds or rest geometry are outside the
/// declared analytic scope (see the module docs).
pub const UNSUPPORTED_CHAIN: &str = "unsupported_ik_chain";
/// A chain segment has (near-)zero length: the effector sits
/// on its proximal joint anchor, or the mid joint sits on the
/// root anchor.
pub const DEGENERATE_CHAIN: &str = "degenerate_ik_chain";
/// The caller's root placement is not a usable rigid map
/// (non-finite or singular linear part).
pub const INVALID_ROOT_PLACEMENT: &str = "invalid_ik_root_placement";

/// Position residual at or below which a solution counts as
/// having reached its target, in meters (f32 FK rounding over
/// the composed rotations stays well under this).
pub const POSITION_TOLERANCE: f32 = 1.0e-4;
/// Orientation residual at or below which a declared
/// orientation counts as met, in radians.
pub const ORIENTATION_TOLERANCE: f32 = 1.0e-3;
/// Distance below which a target is singular (at the chain
/// root) or a direction is undefined, in meters.
pub const SINGULAR_EPSILON: f32 = 1.0e-6;
/// Segment length below which a chain is degenerate, in meters.
pub const DEGENERATE_EPSILON: f32 = 1.0e-6;
/// Angle by which a limit must be exceeded before it counts
/// as binding, in radians (decomposition rounding stays
/// below this).
pub const LIMIT_EPSILON: f32 = 1.0e-5;
/// Relative tolerance for the rest-geometry perpendicularity
/// and axis-parallelism scope checks (dimensionless, against
/// the segment length or the unit axes).
pub const GEOMETRY_TOLERANCE: f32 = 1.0e-4;

/// IK rejection with stable code, message and datum path —
/// the same shape as [`RigError`]; rig and SAI-048 operation
/// rejections keep their codes through the `From` impls.
#[derive(Debug, Clone)]
pub struct IkError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `target.position[1]`.
    pub path: Option<String>,
}
impl IkError {
    /// Error at `path` (like `target.position[1]`).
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
impl fmt::Display for IkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for IkError {}
impl Serialize for IkError {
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
impl From<RigError> for IkError {
    /// SAI-085 rejections (including inherited rig cycles and
    /// pose defects) keep their stable code, message and path.
    fn from(err: RigError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            path: err.path,
        }
    }
}
impl From<crate::operation::OperationError> for IkError {
    /// SAI-048 aborts keep their stable code so callers see one
    /// code set across FK and IK.
    fn from(err: crate::operation::OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}

/// A two-bone limb chain: `root_bone` parents `mid_bone`,
/// which parents `end_bone`. The end effector (a foot, a
/// hand) is the point [`effector`](Self::effector) in the end
/// bone's frame; the zero offset is the end bone's origin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TwoBoneChain {
    /// Bone whose frame the first (mid) joint is expressed in;
    /// its placement comes from the caller's base pose and
    /// root placement, never from this solver.
    pub root_bone: BoneId,
    /// Bone driven by the first chain joint (the proximal
    /// joint anchor is its pivot; the next joint anchor is
    /// `end_bone.rest_translation + end_bone.pivot` in its
    /// frame, per SAI-085 segment geometry).
    pub mid_bone: BoneId,
    /// Bone driven by the second chain joint.
    pub end_bone: BoneId,
    /// Effector point in the end bone's frame, in meters.
    /// Absent (the default) means the end bone's origin.
    #[serde(default, skip_serializing_if = "is_zero_meters")]
    pub effector: [Meter; 3],
}

fn is_zero_meters(values: &[Meter; 3]) -> bool {
    values.iter().all(|v| v.0 == 0.0)
}

impl TwoBoneChain {
    /// A chain whose effector is the end bone's origin.
    pub fn new(
        root_bone: impl Into<BoneId>,
        mid_bone: impl Into<BoneId>,
        end_bone: impl Into<BoneId>,
    ) -> Self {
        Self {
            root_bone: root_bone.into(),
            mid_bone: mid_bone.into(),
            end_bone: end_bone.into(),
            effector: [Meter::default(); 3],
        }
    }
    /// This chain with the effector point declared in the end
    /// bone's frame, in meters (for example a foot point past
    /// the ankle bone's origin, or a hand point past the wrist).
    pub fn with_effector(mut self, effector: [Meter; 3]) -> Self {
        self.effector = effector;
        self
    }
}

/// One end-effector contact target in world space: a position,
/// an optional bend pole and an optional desired orientation.
/// The pole is a direction (not a point) the mid joint should
/// bend toward; it only selects the branch (see module docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContactTarget {
    /// Desired world position of the chain's effector point,
    /// in meters, in the world space of the caller's root
    /// placement.
    pub position: [Meter; 3],
    /// Optional bend-pole direction, world space, normalized
    /// before use. Absent selects the documented fallback
    /// branch policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pole: Option<[f32; 3]>,
    /// Optional desired end-bone orientation quaternion
    /// `[x, y, z, w]` (SAI-070 convention), normalized before
    /// use. Verified against the solution, not solved for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<[f32; 4]>,
}

impl ContactTarget {
    /// A position-only target.
    pub fn new(position: [Meter; 3]) -> Self {
        Self {
            position,
            pole: None,
            orientation: None,
        }
    }
    /// This target with a bend-pole direction (world space).
    pub fn with_pole(mut self, pole: [f32; 3]) -> Self {
        self.pole = Some(pole);
        self
    }
    /// This target with a desired end orientation quaternion
    /// `[x, y, z, w]`.
    pub fn with_orientation(mut self, orientation: [f32; 4]) -> Self {
        self.orientation = Some(orientation);
        self
    }
}

/// Why a solution did not (fully) reach its target. A solved
/// target with an empty cause list reached it within
/// tolerance; every other outcome names its bounds here, in
/// the order the solver encountered them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "cause", deny_unknown_fields)]
pub enum IkCause {
    /// The target is farther than `L1 + L2`: the reach was
    /// clamped to full extension along the target direction
    /// and the shortfall is the residual. No stretching.
    TooFar,
    /// The target is closer than `|L1 − L2|`: the chain was
    /// folded to its minimum reach along the target direction
    /// and the excess is the residual.
    TooClose,
    /// Planar chains only: the target lies off the bend
    /// plane; the in-plane projection was solved and the
    /// dropped component is part of the residual.
    OutOfPlane,
    /// The target sits on the chain root, where no direction
    /// exists. A best-effort fold along the fallback
    /// direction is returned, but the target is never
    /// reported reached.
    SingularTarget,
    /// A revolute joint's ideal angle lies outside its
    /// declared `[min, max]`; the joint was clamped to the
    /// nearer limit and the residual reflects that.
    JointLimit {
        /// Joint whose limit bound the solution.
        joint: JointId,
    },
    /// A spherical joint's swing exceeds `swing_max`; the
    /// swing was clamped (as FK would) and reported.
    SwingLimit {
        /// Spherical joint whose swing limit bound it.
        joint: JointId,
    },
    /// A spherical joint's twist lies outside
    /// `[twist_min, twist_max]`; the twist was clamped (as FK
    /// would) and reported.
    TwistLimit {
        /// Spherical joint whose twist limit bound it.
        joint: JointId,
    },
    /// The target declared an orientation and the solved end
    /// orientation differs from it by more than
    /// [`ORIENTATION_TOLERANCE`]. The position may still have
    /// been reached; the target as a whole has not.
    OrientationUnmet,
    /// Multi-target solves only: this target conflicts with
    /// target `other` (their driven joints interact); its
    /// joints kept the base pose and nothing was satisfied
    /// on its behalf.
    TargetConflict {
        /// Index of the earliest conflicting target.
        other: usize,
    },
    /// Safety net: no declared cause explains the residual,
    /// yet the FK-measured residual exceeds tolerance. The
    /// numbers are reported as measured; this cause exists so
    /// the outcome can never read as reached by accident.
    ResidualAboveTolerance,
}

/// The outcome of solving one chain against one target: the
/// merged pose (the caller's base pose with this chain's two
/// joints driven), where FK actually places the effector,
/// and why it did or did not reach the target.
#[derive(Clone, Debug, PartialEq)]
pub struct IkSolution {
    /// Base pose merged with the solved chain joints. Other
    /// joints keep the base pose's values.
    pub pose: Pose,
    /// FK-achieved effector position in world space, in
    /// meters, measured on the verification evaluation.
    pub achieved_position: Vec3,
    /// Residual vector `target − achieved`, in meters.
    pub residual: Vec3,
    /// Residual distance `|residual|`, in meters.
    pub residual_distance: f32,
    /// Orientation residual in radians — the angle between
    /// the FK end orientation and the target's declared
    /// orientation — when the target declared one.
    pub orientation_residual: Option<f32>,
    /// Bounds that shaped this solution, in encounter order.
    pub causes: Vec<IkCause>,
    /// Whether the target was reached: no causes, position
    /// residual within [`POSITION_TOLERANCE`] and any
    /// orientation residual within [`ORIENTATION_TOLERANCE`].
    pub reached: bool,
}

impl IkSolution {
    /// The solved value of joint `id` in this pose, when the
    /// chain drove it (absent joints keep the base pose's
    /// neutral value at FK, per SAI-085).
    pub fn joint_value(&self, id: &str) -> Option<&JointValue> {
        self.pose.values.get(&JointId::new(id))
    }
}

/// One conflicting pair of a multi-target solve: targets
/// `first` and `second` (indices into the caller's slice)
/// cannot both be satisfied because target drives interrupt
/// each other; `joint` is one shared or interfering joint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IkConflict {
    /// Index of the earlier conflicting target.
    pub first: usize,
    /// Index of the later conflicting target.
    pub second: usize,
    /// A joint both targets depend on (shared, or driving an
    /// ancestor of the other's chain).
    pub joint: JointId,
}

/// The outcome of [`solve_targets`]: one merged pose, one
/// [`IkSolution`] per input target (in input order; a
/// conflicted target's solution is measured on the merged
/// pose its non-conflicting peers produced, with its own
/// chain's joints at base values), and every conflict found.
#[derive(Clone, Debug, PartialEq)]
pub struct MultiIkSolution {
    /// Base pose merged with every non-conflicting chain's
    /// solved joints.
    pub pose: Pose,
    /// Per-target outcomes, aligned with the input slice.
    pub outcomes: Vec<IkSolution>,
    /// Every conflicting pair, earliest first.
    pub conflicts: Vec<IkConflict>,
    /// Whether every target reached and no conflict exists.
    pub reached: bool,
}

fn meters_vec(values: &[Meter; 3]) -> Vec3 {
    Vec3::new(values[0].0, values[1].0, values[2].0)
}

fn check_target_finite(target: &ContactTarget, prefix: &str) -> Result<(), IkError> {
    for (k, v) in target.position.iter().enumerate() {
        if !v.0.is_finite() {
            return Err(IkError::at(
                INVALID_TARGET,
                "the target position is not a finite number of meters",
                format!("{prefix}.position[{k}]"),
            ));
        }
    }
    if let Some(pole) = &target.pole {
        for (k, v) in pole.iter().enumerate() {
            if !v.is_finite() {
                return Err(IkError::at(
                    INVALID_TARGET,
                    "the bend pole is not a finite number",
                    format!("{prefix}.pole[{k}]"),
                ));
            }
        }
        let len_sq: f32 = pole.iter().map(|v| v * v).sum();
        if !(len_sq > 0.0 && len_sq.is_finite()) {
            return Err(IkError::at(
                INVALID_TARGET,
                "the bend pole direction has zero length",
                format!("{prefix}.pole"),
            ));
        }
    }
    if let Some(q) = &target.orientation {
        for (k, v) in q.iter().enumerate() {
            if !v.is_finite() {
                return Err(IkError::at(
                    INVALID_TARGET,
                    "the target orientation is not a finite number",
                    format!("{prefix}.orientation[{k}]"),
                ));
            }
        }
        let len_sq: f32 = q.iter().map(|v| v * v).sum();
        if !(len_sq > 0.0 && len_sq.is_finite()) {
            return Err(IkError::at(
                INVALID_TARGET,
                "the target orientation quaternion has zero length",
                format!("{prefix}.orientation"),
            ));
        }
    }
    Ok(())
}

/// Signed angle from `from` to `to` about unit `axis`, in
/// `(-π, π]`: `atan2(axis · (from × to), from · to)`. The
/// inputs' lengths cancel in the ratio; a half-turn maps to
/// `+π` either way.
fn signed_angle(from: Vec3, to: Vec3, axis: Vec3) -> f32 {
    from.cross(to).dot(axis).atan2(from.dot(to))
}

/// Component of `v` perpendicular to unit `axis`.
fn perpendicular(v: Vec3, axis: Vec3) -> Vec3 {
    v - axis * v.dot(axis)
}

/// A deterministic unit vector perpendicular to `axis`:
/// the canonical axis least aligned with it, crossed in.
fn any_perpendicular(axis: Vec3) -> Vec3 {
    let mut best = Vec3::X;
    let mut best_dot = axis.x.abs();
    for cand in [Vec3::Y, Vec3::Z] {
        let d = axis.dot(cand).abs();
        if d < best_dot {
            best = cand;
            best_dot = d;
        }
    }
    axis.cross(best).normalize()
}

/// Whether `value` violates `[min, max]` by more than
/// [`LIMIT_EPSILON`]; returns the clamped value and whether
/// the limit bound it.
fn clamp_limit(value: f32, min: f32, max: f32) -> (f32, bool) {
    let clamped = value.clamp(min, max);
    (clamped, (value - clamped).abs() > LIMIT_EPSILON)
}

/// Clamps reach `d` into `[|L1 − L2|, L1 + L2]`; returns the
/// clamped distance and whether the target lay beyond either
/// bound by more than [`POSITION_TOLERANCE`].
fn aim_distance(d: f32, l1: f32, l2: f32) -> (f32, bool, bool) {
    let lo = (l1 - l2).abs();
    let hi = l1 + l2;
    (
        d.clamp(lo, hi),
        d > hi + POSITION_TOLERANCE,
        d < lo - POSITION_TOLERANCE,
    )
}

/// The mid-joint point for an aimed distance from the root
/// anchor: on the root→target axis at the law-of-cosines
/// foot, offset by `bend` (a unit vector perpendicular to
/// `dir`) by the circle height. A zero aimed distance (only
/// possible with equal segment lengths) folds the mid joint
/// out along `dir` by `L1`, landing the effector back on the
/// root anchor.
fn circle_point(a: Vec3, dir: Vec3, bend: Vec3, d_eff: f32, l1: f32, l2: f32) -> Vec3 {
    if d_eff < SINGULAR_EPSILON {
        return a + dir * l1;
    }
    let along = (l1 * l1 - l2 * l2 + d_eff * d_eff) / (2.0 * d_eff);
    let height = (l1 * l1 - along * along).max(0.0).sqrt();
    a + dir * along + bend * height
}

/// Best hinge angle (about unit `axis`) carrying segment
/// `s2` toward `desired` (both in the mid bone's frame):
/// the signed angle between their components perpendicular
/// to the axis — exact when the desired direction keeps the
/// axis component a hinge rotation preserves, the closest
/// achievable direction otherwise. A desired direction
/// parallel to the axis keeps angle zero.
fn hinge_angle(s2: Vec3, desired: Vec3, axis: Vec3) -> f32 {
    let from = perpendicular(s2, axis);
    let to = perpendicular(desired, axis);
    if from.length_squared() < 1.0e-12 || to.length_squared() < 1.0e-12 {
        0.0
    } else {
        signed_angle(from, to, axis)
    }
}

/// The result of clamping a spherical rotation with the
/// SAI-085 swing/twist decomposition (copied semantics —
/// see the module docs): the clamped quaternion and which
/// limits bound it beyond [`LIMIT_EPSILON`].
struct SphericalClamp {
    quat: Quat,
    swing_bound: bool,
    twist_bound: bool,
}

fn clamp_spherical(
    input: Quat,
    axis: Vec3,
    swing_max: f32,
    twist_min: f32,
    twist_max: f32,
) -> SphericalClamp {
    let q = if input.w < 0.0 { -input } else { input };
    let twist_vec = axis * axis.dot(Vec3::new(q.x, q.y, q.z));
    let twist = if twist_vec.length_squared() > 1.0e-12 {
        Quat::from_xyzw(twist_vec.x, twist_vec.y, twist_vec.z, q.w).normalize()
    } else {
        Quat::IDENTITY
    };
    let signed_twist = 2.0
        * axis
            .dot(Vec3::new(twist.x, twist.y, twist.z))
            .atan2(twist.w);
    let (clamped_twist_angle, twist_bound) = clamp_limit(signed_twist, twist_min, twist_max);
    let clamped_twist = Quat::from_axis_angle(axis, clamped_twist_angle);
    let swing = q * twist.inverse();
    let swing = if swing.w < 0.0 { -swing } else { swing };
    let swing_angle = 2.0 * swing.w.clamp(-1.0, 1.0).acos();
    let swing_bound = swing_angle > swing_max + LIMIT_EPSILON;
    let clamped_swing = if swing_angle > swing_max {
        let swing_axis = Vec3::new(swing.x, swing.y, swing.z);
        if swing_axis.length_squared() > 1.0e-12 {
            Quat::from_axis_angle(swing_axis.normalize(), swing_max)
        } else {
            Quat::IDENTITY
        }
    } else {
        swing
    };
    SphericalClamp {
        quat: (clamped_swing * clamped_twist).normalize(),
        swing_bound,
        twist_bound,
    }
}

/// How the two chain joints may move: the declared scope of
/// the module docs, with axes normalized and limits as f32.
#[derive(Clone, Copy, Debug)]
enum PlanKind {
    /// Revolute + revolute: parallel hinge axes `axis1`
    /// (root frame) and `axis2` (mid frame).
    Planar {
        axis1: Vec3,
        min1: f32,
        max1: f32,
        axis2: Vec3,
        min2: f32,
        max2: f32,
    },
    /// Spherical root (twist about `twist_axis`, root frame)
    /// + revolute hinge (`hinge_axis`, mid frame).
    Spherical {
        twist_axis: Vec3,
        swing_max: f32,
        twist_min: f32,
        twist_max: f32,
        hinge_axis: Vec3,
        hinge_min: f32,
        hinge_max: f32,
    },
}

/// A chain resolved against a rig: rest geometry in the
/// frames the solver works in, segment lengths, driven joint
/// ids and the supported kind combination.
#[derive(Clone, Debug)]
struct ChainPlan {
    /// Joint driving the mid bone.
    mid_joint: JointId,
    /// Joint driving the end bone.
    end_joint: JointId,
    /// Root anchor (mid pivot image) in the root bone frame.
    a_root: Vec3,
    /// Mid-joint anchor in the mid bone frame (the end
    /// bone's `rest + pivot`).
    b_in_mid: Vec3,
    /// Upper segment vector in the mid frame.
    s1: Vec3,
    /// Forearm segment vector in the end frame
    /// (effector − end pivot).
    s2: Vec3,
    /// Upper segment length `|s1|`.
    l1: f32,
    /// Forearm segment length `|s2|`.
    l2: f32,
    /// Effector point in the end bone frame.
    effector: Vec3,
    /// End bone id (FK lookup of the achieved point).
    end_bone: BoneId,
    kind: PlanKind,
}

fn bone_vec(bone: &crate::motion::rig::Bone) -> (Vec3, Vec3) {
    (meters_vec(&bone.rest_translation), meters_vec(&bone.pivot))
}

fn find_bone<'a>(
    rig: &'a Rig,
    id: &BoneId,
    path: String,
) -> Result<&'a crate::motion::rig::Bone, IkError> {
    rig.bones.iter().find(|b| &b.id == id).ok_or_else(|| {
        IkError::at(
            INVALID_CHAIN,
            format!("the chain bone {id} does not exist in the rig"),
            path,
        )
    })
}

fn unit_axis(axis: [f32; 3], path: String, what: &str) -> Result<Vec3, IkError> {
    let v = Vec3::from_array(axis);
    let len = v.length();
    if !len.is_finite() || len <= 0.0 {
        return Err(IkError::at(
            UNSUPPORTED_CHAIN,
            format!("the {what} axis is not a finite non-zero vector"),
            path,
        ));
    }
    Ok(v / len)
}

/// Resolves `chain` against `rig` into a [`ChainPlan`],
/// rejecting unknown bones, broken parent links, unsupported
/// joint-kind combinations, non-perpendicular rest geometry
/// and degenerate segments with their stable codes. Assumes
/// the rig itself validates (callers check first); the
/// lookups here stay total regardless.
fn plan_chain(rig: &Rig, chain: &TwoBoneChain, prefix: &str) -> Result<ChainPlan, IkError> {
    for (k, v) in chain.effector.iter().enumerate() {
        if !v.0.is_finite() {
            return Err(IkError::at(
                INVALID_CHAIN,
                "the effector offset is not a finite number of meters",
                format!("{prefix}.effector[{k}]"),
            ));
        }
    }
    find_bone(rig, &chain.root_bone, format!("{prefix}.root_bone"))?;
    let mid = find_bone(rig, &chain.mid_bone, format!("{prefix}.mid_bone"))?;
    let end = find_bone(rig, &chain.end_bone, format!("{prefix}.end_bone"))?;
    if mid.parent.as_ref() != Some(&chain.root_bone) {
        return Err(IkError::at(
            INVALID_CHAIN,
            format!(
                "the mid bone {} is not a child of the root bone {}",
                chain.mid_bone, chain.root_bone
            ),
            format!("{prefix}.mid_bone"),
        ));
    }
    if end.parent.as_ref() != Some(&chain.mid_bone) {
        return Err(IkError::at(
            INVALID_CHAIN,
            format!(
                "the end bone {} is not a child of the mid bone {}",
                chain.end_bone, chain.mid_bone
            ),
            format!("{prefix}.end_bone"),
        ));
    }
    let joint_of = |bone: &BoneId, field: &str| -> Result<crate::motion::rig::Joint, IkError> {
        rig.joints
            .iter()
            .find(|j| &j.child_bone == bone)
            .cloned()
            .ok_or_else(|| {
                IkError::at(
                    INVALID_CHAIN,
                    format!("no joint drives chain bone {bone}"),
                    format!("{prefix}.{field}"),
                )
            })
    };
    let joint_mid = joint_of(&chain.mid_bone, "mid_bone")?;
    let joint_end = joint_of(&chain.end_bone, "end_bone")?;
    let (rest_mid, pivot_mid) = bone_vec(mid);
    let (rest_end, pivot_end) = bone_vec(end);
    let a_root = rest_mid + pivot_mid;
    let b_in_mid = rest_end + pivot_end;
    let s1 = b_in_mid - pivot_mid;
    let effector = meters_vec(&chain.effector);
    let s2 = effector - pivot_end;
    let l1 = s1.length();
    let l2 = s2.length();
    if !matches!(
        l1.partial_cmp(&DEGENERATE_EPSILON),
        Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
    ) {
        return Err(IkError::at(
            DEGENERATE_CHAIN,
            "the upper segment has near-zero length; the mid joint sits on the root anchor",
            format!("{prefix}.end_bone"),
        ));
    }
    if !matches!(
        l2.partial_cmp(&DEGENERATE_EPSILON),
        Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
    ) {
        return Err(IkError::at(
            DEGENERATE_CHAIN,
            "the forearm segment has near-zero length; the effector sits on the mid joint anchor",
            format!("{prefix}.effector"),
        ));
    }
    let unsupported =
        |message: &str| IkError::at(UNSUPPORTED_CHAIN, message.to_string(), prefix.to_string());
    let perpendicular_to =
        |segment: Vec3, axis: Vec3, len: f32| segment.dot(axis).abs() <= GEOMETRY_TOLERANCE * len;
    let kind = match (&joint_mid.kind, &joint_end.kind) {
        (
            JointKind::Revolute {
                axis: a1,
                min: mn1,
                max: mx1,
            },
            JointKind::Revolute {
                axis: a2,
                min: mn2,
                max: mx2,
            },
        ) => {
            let axis1 = unit_axis(*a1, format!("{prefix}.mid_joint.axis"), "first hinge")?;
            let axis2 = unit_axis(*a2, format!("{prefix}.end_joint.axis"), "second hinge")?;
            if 1.0 - axis1.dot(axis2).abs() > GEOMETRY_TOLERANCE {
                return Err(unsupported(
                    "planar two-bone IK requires parallel revolute axes; this chain's axes are not parallel",
                ));
            }
            if !perpendicular_to(s1, axis1, l1) || !perpendicular_to(s2, axis2, l2) {
                return Err(unsupported(
                    "planar two-bone IK requires both segment directions perpendicular to their hinge axis at rest",
                ));
            }
            PlanKind::Planar {
                axis1,
                min1: mn1.0,
                max1: mx1.0,
                axis2,
                min2: mn2.0,
                max2: mx2.0,
            }
        }
        (
            JointKind::Spherical {
                twist_axis,
                swing_max,
                twist_min,
                twist_max,
            },
            JointKind::Revolute {
                axis: a2,
                min: mn2,
                max: mx2,
            },
        ) => {
            let twist = unit_axis(
                *twist_axis,
                format!("{prefix}.mid_joint.twist_axis"),
                "twist",
            )?;
            let hinge = unit_axis(*a2, format!("{prefix}.end_joint.axis"), "hinge")?;
            if !perpendicular_to(s1, hinge, l1) || !perpendicular_to(s2, hinge, l2) {
                return Err(unsupported(
                    "spherical-root two-bone IK requires the hinge axis perpendicular to both segment directions at rest",
                ));
            }
            PlanKind::Spherical {
                twist_axis: twist,
                swing_max: swing_max.0,
                twist_min: twist_min.0,
                twist_max: twist_max.0,
                hinge_axis: hinge,
                hinge_min: mn2.0,
                hinge_max: mx2.0,
            }
        }
        _ => {
            return Err(unsupported(
                "two-bone IK supports revolute+revolute and spherical+revolute chains; this chain uses another joint combination",
            ));
        }
    };
    Ok(ChainPlan {
        mid_joint: joint_mid.id,
        end_joint: joint_end.id,
        a_root,
        b_in_mid,
        s1,
        s2,
        l1,
        l2,
        effector,
        end_bone: chain.end_bone.clone(),
        kind,
    })
}

fn check_root_world(root_world: &Affine3) -> Result<(), IkError> {
    let l = root_world.linear;
    let finite = l.x_axis.is_finite()
        && l.y_axis.is_finite()
        && l.z_axis.is_finite()
        && root_world.translation.is_finite();
    let det = l.determinant();
    if !finite || !det.is_finite() || det.abs() <= 1.0e-12 {
        return Err(IkError::at(
            INVALID_ROOT_PLACEMENT,
            "the root placement is not a finite, non-singular map",
            "root_world",
        ));
    }
    Ok(())
}

fn evaluate_fk(
    rig: &Rig,
    pose: &Pose,
    root_world: &Affine3,
    ctx: Option<&OperationContext>,
) -> Result<crate::motion::rig::RigWorld, IkError> {
    match ctx {
        Some(ctx) => rig
            .evaluate_from_with_context(pose, *root_world, ctx)
            .map_err(IkError::from),
        None => rig.evaluate_from(pose, *root_world).map_err(IkError::from),
    }
}
/// Measures a candidate pose on an FK evaluation: residual
/// against the target, orientation residual when declared,
/// and the final `reached` verdict. `causes` carries the
/// geometry/limit causes the solver already encountered;
/// orientation and the residual safety net are appended
/// here, in that order.
fn measure(
    end_world: &Affine3,
    effector: Vec3,
    target: &ContactTarget,
    pose: Pose,
    mut causes: Vec<IkCause>,
) -> IkSolution {
    let achieved_position = end_world.apply_point(effector);
    let residual = meters_vec(&target.position) - achieved_position;
    let residual_distance = residual.length();
    let orientation_residual = target.orientation.map(|q| {
        let desired = Mat3::from_quat(Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize());
        let achieved = end_world.linear;
        let trace = achieved.x_axis.dot(desired.x_axis)
            + achieved.y_axis.dot(desired.y_axis)
            + achieved.z_axis.dot(desired.z_axis);
        ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos()
    });
    if orientation_residual.is_some_and(|a| a > ORIENTATION_TOLERANCE) {
        causes.push(IkCause::OrientationUnmet);
    }
    if causes.is_empty() && residual_distance > POSITION_TOLERANCE {
        causes.push(IkCause::ResidualAboveTolerance);
    }
    let reached = causes.is_empty()
        && residual_distance <= POSITION_TOLERANCE
        && orientation_residual.is_none_or(|a| a <= ORIENTATION_TOLERANCE);
    IkSolution {
        pose,
        achieved_position,
        residual,
        residual_distance,
        orientation_residual,
        causes,
        reached,
    }
}

/// Solves one planned chain against one target. Assumes the
/// rig and base pose validate and the target is finite
/// (callers check, to name multi-target paths); FK
/// revalidates regardless.
#[allow(clippy::too_many_arguments)]
fn solve_with_plan(
    rig: &Rig,
    plan: &ChainPlan,
    chain: &TwoBoneChain,
    target: &ContactTarget,
    base_pose: &Pose,
    root_world: &Affine3,
    ctx: Option<&OperationContext>,
) -> Result<IkSolution, IkError> {
    let base_world = evaluate_fk(rig, base_pose, root_world, ctx)?;
    let root_world_bone = base_world
        .bone(chain.root_bone.as_str())
        .expect("validated chain bone evaluated");
    let w = root_world_bone.world;
    let inv_linear = w.inverse_linear();
    let to_root_point = |p: Vec3| inv_linear * (p - w.translation);
    let to_root_dir = |v: Vec3| inv_linear * v;
    let a = plan.a_root;
    let target_root = to_root_point(meters_vec(&target.position));
    let pole_root = target.pole.and_then(|p| {
        let v = to_root_dir(Vec3::from_array(p));
        let len = v.length();
        if len > SINGULAR_EPSILON && len.is_finite() {
            Some(v / len)
        } else {
            None
        }
    });
    let mid_world = base_world
        .bone(chain.mid_bone.as_str())
        .expect("validated chain bone evaluated");
    let b0_root = to_root_point(mid_world.world.apply_point(plan.b_in_mid));
    let rest_offset = b0_root - a;

    let mut causes: Vec<IkCause> = Vec::new();
    let (values, limit_causes): (Vec<(JointId, JointValue)>, Vec<IkCause>) = match plan.kind {
        PlanKind::Planar {
            axis1,
            min1,
            max1,
            axis2,
            min2,
            max2,
        } => {
            let d = target_root - a;
            let singular = d.length() < SINGULAR_EPSILON;
            let out_of_plane = d.dot(axis1).abs() > POSITION_TOLERANCE;
            let d_plane = perpendicular(d, axis1);
            let dist = d_plane.length();
            let dir = if dist >= SINGULAR_EPSILON {
                d_plane / dist
            } else if let Some(pole) = pole_root
                .map(|p| perpendicular(p, axis1))
                .filter(|v| v.length() > SINGULAR_EPSILON)
            {
                pole.normalize()
            } else if perpendicular(rest_offset, axis1).length() > SINGULAR_EPSILON {
                perpendicular(rest_offset, axis1).normalize()
            } else {
                any_perpendicular(axis1)
            };
            let (d_eff, too_far, too_close) = aim_distance(dist, plan.l1, plan.l2);
            if singular {
                causes.push(IkCause::SingularTarget);
            }
            if too_far {
                causes.push(IkCause::TooFar);
            }
            if too_close {
                causes.push(IkCause::TooClose);
            }
            if out_of_plane {
                causes.push(IkCause::OutOfPlane);
            }
            let t_eff = a + dir * d_eff;
            let bend0 = axis1.cross(dir).normalize();
            let mut sign = 1.0_f32;
            for c in [pole_root, Some(rest_offset)].into_iter().flatten() {
                let comp = perpendicular(perpendicular(c, dir), axis1);
                if comp.length() > SINGULAR_EPSILON {
                    if comp.dot(bend0) < 0.0 {
                        sign = -1.0;
                    }
                    break;
                }
            }
            let bend = bend0 * sign;
            let b = circle_point(a, dir, bend, d_eff, plan.l1, plan.l2);
            let mut limits: Vec<IkCause> = Vec::new();
            let (theta1, bound1) = clamp_limit(signed_angle(plan.s1, b - a, axis1), min1, max1);
            if bound1 {
                limits.push(IkCause::JointLimit {
                    joint: plan.mid_joint.clone(),
                });
            }
            let r1 = Mat3::from_quat(Quat::from_axis_angle(axis1, theta1));
            let b_cur = a + r1 * plan.s1;
            let d2_mid = r1.transpose() * (t_eff - b_cur);
            let (theta2, bound2) = clamp_limit(hinge_angle(plan.s2, d2_mid, axis2), min2, max2);
            if bound2 {
                limits.push(IkCause::JointLimit {
                    joint: plan.end_joint.clone(),
                });
            }
            (
                vec![
                    (plan.mid_joint.clone(), JointValue::Angle(Radian(theta1))),
                    (plan.end_joint.clone(), JointValue::Angle(Radian(theta2))),
                ],
                limits,
            )
        }
        PlanKind::Spherical {
            twist_axis,
            swing_max,
            twist_min,
            twist_max,
            hinge_axis,
            hinge_min,
            hinge_max,
        } => {
            let d = target_root - a;
            let dist = d.length();
            let singular = dist < SINGULAR_EPSILON;
            let dir = if !singular {
                d / dist
            } else if let Some(pole) = pole_root {
                pole
            } else if rest_offset.length() > SINGULAR_EPSILON {
                rest_offset.normalize()
            } else {
                Vec3::X
            };
            let (d_eff, too_far, too_close) = aim_distance(dist, plan.l1, plan.l2);
            if singular {
                causes.push(IkCause::SingularTarget);
            }
            if too_far {
                causes.push(IkCause::TooFar);
            }
            if too_close {
                causes.push(IkCause::TooClose);
            }
            let t_eff = a + dir * d_eff;
            let mut bend_dir: Option<Vec3> = None;
            for c in [pole_root, Some(rest_offset)].into_iter().flatten() {
                let comp = perpendicular(c, dir);
                if comp.length() > SINGULAR_EPSILON {
                    bend_dir = Some(comp.normalize());
                    break;
                }
            }
            let bend_dir = bend_dir.unwrap_or_else(|| any_perpendicular(dir));
            let b = circle_point(a, dir, bend_dir, d_eff, plan.l1, plan.l2);
            let f1 = (b - a).normalize();
            let f2 = dir.cross(bend_dir).normalize();
            let f3 = f1.cross(f2);
            let e1 = plan.s1 / plan.l1;
            let e2 = hinge_axis;
            let e3 = e1.cross(e2);
            let r_desired = Mat3::from_cols(f1, f2, f3) * Mat3::from_cols(e1, e2, e3).transpose();
            let clamped = clamp_spherical(
                Quat::from_mat3(&r_desired),
                twist_axis,
                swing_max,
                twist_min,
                twist_max,
            );
            let mut limits: Vec<IkCause> = Vec::new();
            if clamped.twist_bound {
                limits.push(IkCause::TwistLimit {
                    joint: plan.mid_joint.clone(),
                });
            }
            if clamped.swing_bound {
                limits.push(IkCause::SwingLimit {
                    joint: plan.mid_joint.clone(),
                });
            }
            let r1 = Mat3::from_quat(clamped.quat);
            let b_cur = a + r1 * plan.s1;
            let d2_mid = r1.transpose() * (t_eff - b_cur);
            let (theta2, bound2) = clamp_limit(
                hinge_angle(plan.s2, d2_mid, hinge_axis),
                hinge_min,
                hinge_max,
            );
            if bound2 {
                limits.push(IkCause::JointLimit {
                    joint: plan.end_joint.clone(),
                });
            }
            let q = clamped.quat;
            (
                vec![
                    (
                        plan.mid_joint.clone(),
                        JointValue::Rotation([q.x, q.y, q.z, q.w]),
                    ),
                    (plan.end_joint.clone(), JointValue::Angle(Radian(theta2))),
                ],
                limits,
            )
        }
    };
    causes.extend(limit_causes);
    let mut pose = base_pose.clone();
    for (id, value) in values {
        pose.values.insert(id, value);
    }
    let verified = evaluate_fk(rig, &pose, root_world, ctx)?;
    let end_world = verified
        .bone(plan.end_bone.as_str())
        .expect("validated chain bone evaluated");
    Ok(measure(
        &end_world.world,
        plan.effector,
        target,
        pose,
        causes,
    ))
}

/// Shared single-solve entry: validates rig, base pose,
/// target, chain and root placement (in that order, so an
/// invalid rig's code wins), then solves.
fn solve_single(
    rig: &Rig,
    chain: &TwoBoneChain,
    target: &ContactTarget,
    base_pose: &Pose,
    root_world: &Affine3,
    ctx: Option<&OperationContext>,
) -> Result<IkSolution, IkError> {
    rig.validate().map_err(IkError::from)?;
    rig.validate_pose(base_pose).map_err(IkError::from)?;
    check_root_world(root_world)?;
    check_target_finite(target, "target")?;
    let plan = plan_chain(rig, chain, "chain")?;
    solve_with_plan(rig, &plan, chain, target, base_pose, root_world, ctx)
}

/// Analytic two-bone IK at the identity root placement: the
/// target is expressed in the rig's world space as
/// [`Rig::evaluate`](crate::motion::rig::Rig::evaluate)
/// reports it. See the module docs for scope, branch policy
/// and residual semantics.
pub fn solve_two_bone(
    rig: &Rig,
    chain: &TwoBoneChain,
    target: &ContactTarget,
    base_pose: &Pose,
) -> Result<IkSolution, IkError> {
    solve_single(rig, chain, target, base_pose, &Affine3::identity(), None)
}

/// [`solve_two_bone`] under an explicit root placement: the
/// target is expressed in the world space of
/// `root_world`-placed FK evaluations
/// ([`Rig::evaluate_from`](crate::motion::rig::Rig::evaluate_from)).
pub fn solve_two_bone_from(
    rig: &Rig,
    chain: &TwoBoneChain,
    target: &ContactTarget,
    base_pose: &Pose,
    root_world: Affine3,
) -> Result<IkSolution, IkError> {
    solve_single(rig, chain, target, base_pose, &root_world, None)
}

/// [`solve_two_bone_from`] under a shared SAI-048 operation
/// context: two FK evaluations are charged (base and
/// verification), one unit per bone and attachment each;
/// cancellation or budget aborts publish no solution.
pub fn solve_two_bone_with_context(
    rig: &Rig,
    chain: &TwoBoneChain,
    target: &ContactTarget,
    base_pose: &Pose,
    root_world: Affine3,
    ctx: &OperationContext,
) -> Result<IkSolution, IkError> {
    solve_single(rig, chain, target, base_pose, &root_world, Some(ctx))
}

/// Joints whose values can move the given bone's frame: walk
/// from the bone to its rig root collecting each driving
/// joint (the bone's own first). Used for multi-target
/// conflict detection.
fn affected_joints(rig: &Rig, end_bone: &BoneId) -> Vec<JointId> {
    let joint_by_child: std::collections::BTreeMap<&str, &JointId> = rig
        .joints
        .iter()
        .map(|j| (j.child_bone.as_str(), &j.id))
        .collect();
    let mut out = Vec::new();
    let mut current = Some(end_bone.clone());
    while let Some(id) = current {
        if let Some(joint) = joint_by_child.get(id.as_str()) {
            out.push((*joint).clone());
        }
        current = rig
            .bones
            .iter()
            .find(|b| b.id == id)
            .and_then(|b| b.parent.clone());
    }
    out
}

fn solve_multi(
    rig: &Rig,
    targets: &[(TwoBoneChain, ContactTarget)],
    base_pose: &Pose,
    root_world: &Affine3,
    ctx: Option<&OperationContext>,
) -> Result<MultiIkSolution, IkError> {
    rig.validate().map_err(IkError::from)?;
    rig.validate_pose(base_pose).map_err(IkError::from)?;
    check_root_world(root_world)?;
    let mut plans: Vec<ChainPlan> = Vec::with_capacity(targets.len());
    for (i, (chain, target)) in targets.iter().enumerate() {
        check_target_finite(target, &format!("targets[{i}].target"))?;
        plans.push(plan_chain(rig, chain, &format!("targets[{i}].chain"))?);
    }
    if targets.is_empty() {
        return Ok(MultiIkSolution {
            pose: base_pose.clone(),
            outcomes: Vec::new(),
            conflicts: Vec::new(),
            reached: true,
        });
    }
    let solved: Vec<[JointId; 2]> = plans
        .iter()
        .map(|p| [p.mid_joint.clone(), p.end_joint.clone()])
        .collect();
    let affected: Vec<Vec<JointId>> = targets
        .iter()
        .map(|(chain, _)| affected_joints(rig, &chain.end_bone))
        .collect();
    let interferes = |i: usize, j: usize| -> Option<JointId> {
        solved[i]
            .iter()
            .find(|id| affected[j].contains(id))
            .or_else(|| solved[j].iter().find(|id| affected[i].contains(id)))
            .cloned()
    };
    let mut conflicts: Vec<IkConflict> = Vec::new();
    let mut partner: Vec<Option<usize>> = vec![None; targets.len()];
    for i in 0..targets.len() {
        for j in (i + 1)..targets.len() {
            if let Some(joint) = interferes(i, j) {
                conflicts.push(IkConflict {
                    first: i,
                    second: j,
                    joint,
                });
                if partner[i].is_none() {
                    partner[i] = Some(j);
                }
                if partner[j].is_none() {
                    partner[j] = Some(i);
                }
            }
        }
    }
    let mut merged = base_pose.clone();
    let mut individual: Vec<Option<IkSolution>> = Vec::with_capacity(targets.len());
    for (i, (chain, target)) in targets.iter().enumerate() {
        if partner[i].is_some() {
            individual.push(None);
            continue;
        }
        let solution = solve_with_plan(rig, &plans[i], chain, target, base_pose, root_world, ctx)?;
        for joint in &solved[i] {
            if let Some(value) = solution.pose.values.get(joint) {
                merged.values.insert(joint.clone(), *value);
            }
        }
        individual.push(Some(solution));
    }
    let verified = evaluate_fk(rig, &merged, root_world, ctx)?;
    let mut outcomes: Vec<IkSolution> = Vec::with_capacity(targets.len());
    for (i, (_, target)) in targets.iter().enumerate() {
        let end_world = verified
            .bone(plans[i].end_bone.as_str())
            .expect("validated chain bone evaluated");
        let causes: Vec<IkCause> = match (&partner[i], &individual[i]) {
            (Some(other), _) => vec![IkCause::TargetConflict { other: *other }],
            (None, Some(solution)) => solution
                .causes
                .iter()
                .filter(|c| {
                    !matches!(
                        c,
                        IkCause::OrientationUnmet | IkCause::ResidualAboveTolerance
                    )
                })
                .cloned()
                .collect(),
            (None, None) => Vec::new(),
        };
        outcomes.push(measure(
            &end_world.world,
            plans[i].effector,
            target,
            merged.clone(),
            causes,
        ));
    }
    let reached = conflicts.is_empty() && outcomes.iter().all(|o| o.reached);
    Ok(MultiIkSolution {
        pose: merged,
        outcomes,
        conflicts,
        reached,
    })
}

/// Solves several contact targets against one base pose at
/// the identity root placement and merges the results; see
/// [`solve_targets_from`] and the module docs for conflict
/// semantics.
pub fn solve_targets(
    rig: &Rig,
    targets: &[(TwoBoneChain, ContactTarget)],
    base_pose: &Pose,
) -> Result<MultiIkSolution, IkError> {
    solve_multi(rig, targets, base_pose, &Affine3::identity(), None)
}

/// [`solve_targets`] under an explicit root placement (the
/// targets are expressed in that placement's world space).
/// Conflicting targets — pairs whose driven joints interact
/// — keep their base pose values and are reported in
/// [`MultiIkSolution::conflicts`], never silently dropped
/// or partially satisfied.
pub fn solve_targets_from(
    rig: &Rig,
    targets: &[(TwoBoneChain, ContactTarget)],
    base_pose: &Pose,
    root_world: Affine3,
) -> Result<MultiIkSolution, IkError> {
    solve_multi(rig, targets, base_pose, &root_world, None)
}

/// [`solve_targets_from`] under a shared SAI-048 operation
/// context: two FK evaluations per non-conflicting target
/// plus one merged verification (one unit per bone and
/// attachment each); aborts publish no solution.
pub fn solve_targets_with_context(
    rig: &Rig,
    targets: &[(TwoBoneChain, ContactTarget)],
    base_pose: &Pose,
    root_world: Affine3,
    ctx: &OperationContext,
) -> Result<MultiIkSolution, IkError> {
    solve_multi(rig, targets, base_pose, &root_world, Some(ctx))
}
