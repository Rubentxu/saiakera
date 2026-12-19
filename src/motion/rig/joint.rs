//! Joints, pose values and limit clamping (SAI-085).
//!
//! A joint connects a parent bone to a child bone and declares
//! exactly how the child's frame may move relative to the
//! parent's: nothing ([`JointKind::Fixed`]), one rotation about
//! an explicit local axis ([`JointKind::Revolute`]), a full
//! rotation decomposed into swing and twist about an explicit
//! twist axis ([`JointKind::Spherical`]), or — for mechanism
//! fixtures only, such as a piston slider — one translation
//! along an explicit axis ([`JointKind::Prismatic`]).
//!
//! Conventions, shared with SAI-070: right-handed, Y up; angles
//! are [`Radian`] (radians, never bare degrees); lengths are
//! [`Meter`] (meters); quaternions are `[x, y, z, w]` Hamilton
//! (glam `Quat::from_xyzw`), normalized before use; declared
//! axes are normalized before use, and a zero or non-finite axis
//! is rejected at validation. Angular limits lie within
//! `[-π, π]` radians.

use crate::geometry::Radian;
use crate::scene::Meter;
use glam::{Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Deterministic identifier of a joint, transparent over
/// `String` like the library's other concept ids (SAI-043).
#[derive(
    Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct JointId(pub String);
impl JointId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for JointId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for JointId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for JointId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One driven degree of freedom of a joint, with its typed
/// unit. The variant must match the joint kind: `Angle` for
/// revolute, `Rotation` for spherical, `Displacement` for
/// prismatic; fixed joints take no value at all.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JointValue {
    /// Revolute angle about the joint axis, in radians.
    Angle(Radian),
    /// Spherical rotation quaternion `[x, y, z, w]`
    /// (SAI-070 wire convention), normalized before use.
    Rotation([f32; 4]),
    /// Prismatic displacement along the joint axis, in meters.
    Displacement(Meter),
}

/// How a child bone may move relative to its parent bone.
/// Every angular limit is a [`Radian`] within `[-π, π]` with
/// `min ≤ max`; every declared axis is a finite non-zero vector
/// in the parent bone's frame, normalized before use.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum JointKind {
    /// No freedom and no pose value: the child keeps its rest
    /// frame relative to the parent, exactly.
    Fixed,
    /// One rotation about `axis` (parent frame). The pose angle
    /// is clamped into `[min, max]` at evaluation.
    Revolute {
        /// Local rotation axis, unit-normalized before use.
        axis: [f32; 3],
        /// Smallest admitted angle, in radians.
        min: Radian,
        /// Largest admitted angle, in radians.
        max: Radian,
    },
    /// A full rotation decomposed as swing × twist, where the
    /// twist is about `twist_axis` (parent frame) and is
    /// applied first. The swing magnitude is clamped to
    /// `swing_max` (in `[0, π]`) and the signed twist angle to
    /// `[twist_min, twist_max]` at evaluation.
    Spherical {
        /// Local twist axis, unit-normalized before use.
        twist_axis: [f32; 3],
        /// Largest admitted swing magnitude, in radians.
        swing_max: Radian,
        /// Smallest admitted signed twist angle, in radians.
        twist_min: Radian,
        /// Largest admitted signed twist angle, in radians.
        twist_max: Radian,
    },
    /// One translation along `axis` (parent frame). Fixture
    /// scope only (SAI-085): a mechanism slider/piston, never a
    /// limb segment — character rigs use revolute and spherical
    /// joints. The pose displacement is clamped into
    /// `[min, max]` meters at evaluation, and is the one joint
    /// kind that intentionally changes a segment length.
    Prismatic {
        /// Local sliding axis, unit-normalized before use.
        axis: [f32; 3],
        /// Smallest admitted displacement, in meters.
        min: Meter,
        /// Largest admitted displacement, in meters.
        max: Meter,
    },
}

/// The joint driving one child bone from its parent bone.
/// Exactly one joint drives each non-root bone, and its
/// `parent_bone` must equal that bone's declared parent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Joint {
    /// Identifier of the joint (pose keys name it).
    pub id: JointId,
    /// Bone whose frame the joint is expressed in.
    pub parent_bone: super::BoneId,
    /// Bone the joint moves.
    pub child_bone: super::BoneId,
    /// Kind and limits of the freedom.
    pub kind: JointKind,
}

/// A complete articulation input: the value of each driven
/// joint, keyed by joint id. A joint with no entry takes its
/// neutral value (zero angle, identity rotation, zero
/// displacement), clamped into its limits like any value —
/// so the rest pose is the empty pose whenever the limits
/// admit zero, as character rigs declare.
/// Angles and displacements outside a joint's limits are not
/// rejected here; forward kinematics clamps them into the
/// limits deterministically (see [`JointKind`]). Non-finite
/// values, unknown joints and wrong-kind values are rejected.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pose {
    /// Joint values by joint id, in stable (sorted) order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<JointId, JointValue>,
}

impl Pose {
    /// The rest pose: every joint at its neutral value.
    pub fn rest() -> Self {
        Self::default()
    }
    /// This pose with joint `id` driven to `angle` radians
    /// (a revolute joint). Out-of-limit angles clamp at FK.
    pub fn with_angle(mut self, id: impl Into<JointId>, angle: Radian) -> Self {
        self.values.insert(id.into(), JointValue::Angle(angle));
        self
    }
    /// This pose with joint `id` driven to the quaternion
    /// `[x, y, z, w]` (a spherical joint). Swing/twist clamp
    /// at FK.
    pub fn with_rotation(mut self, id: impl Into<JointId>, rotation: [f32; 4]) -> Self {
        self.values
            .insert(id.into(), JointValue::Rotation(rotation));
        self
    }
    /// This pose with joint `id` driven to `displacement`
    /// meters along its axis (a prismatic fixture joint).
    pub fn with_displacement(mut self, id: impl Into<JointId>, displacement: Meter) -> Self {
        self.values
            .insert(id.into(), JointValue::Displacement(displacement));
        self
    }
}

const PI: f32 = std::f32::consts::PI;

fn axis_error(path: &str, what: &str) -> super::RigError {
    super::RigError::at(
        super::INVALID_JOINT,
        format!("the {what} axis is not a finite non-zero vector"),
        path.to_string(),
    )
}

/// Validates one declared axis: finite components and a
/// finite, non-zero length (it is normalized before use).
pub(crate) fn check_axis(axis: [f32; 3], path: &str, what: &str) -> Result<(), super::RigError> {
    for (k, v) in axis.iter().enumerate() {
        if !v.is_finite() {
            return Err(super::RigError::at(
                super::INVALID_JOINT,
                format!("the {what} axis is not a finite number"),
                format!("{path}[{k}]"),
            ));
        }
    }
    let len_sq: f32 = axis.iter().map(|v| v * v).sum();
    if !(len_sq > 0.0 && len_sq.is_finite()) {
        return Err(axis_error(path, what));
    }
    Ok(())
}

fn check_angle_limit(value: Radian, path: String) -> Result<(), super::RigError> {
    if !value.0.is_finite() || !(-PI..=PI).contains(&value.0) {
        return Err(super::RigError::at(
            super::INVALID_JOINT,
            "the angular limit is not a finite angle within [-π, π] radians",
            path,
        ));
    }
    Ok(())
}

impl JointKind {
    /// Validates the declared axes and limits of this kind;
    /// `prefix` is the datum path of the enclosing joint.
    pub(crate) fn validate(&self, prefix: &str) -> Result<(), super::RigError> {
        match self {
            JointKind::Fixed => Ok(()),
            JointKind::Revolute { axis, min, max } => {
                check_axis(*axis, &format!("{prefix}.axis"), "declared")?;
                check_angle_limit(*min, format!("{prefix}.min"))?;
                check_angle_limit(*max, format!("{prefix}.max"))?;
                if min.0 > max.0 {
                    return Err(super::RigError::at(
                        super::INVALID_JOINT,
                        "the revolute limit minimum exceeds the maximum",
                        format!("{prefix}.min"),
                    ));
                }
                Ok(())
            }
            JointKind::Spherical {
                twist_axis,
                swing_max,
                twist_min,
                twist_max,
            } => {
                check_axis(*twist_axis, &format!("{prefix}.twist_axis"), "twist")?;
                check_angle_limit(*swing_max, format!("{prefix}.swing_max"))?;
                if swing_max.0 < 0.0 {
                    return Err(super::RigError::at(
                        super::INVALID_JOINT,
                        "the swing limit is negative; a magnitude cannot be below zero",
                        format!("{prefix}.swing_max"),
                    ));
                }
                check_angle_limit(*twist_min, format!("{prefix}.twist_min"))?;
                check_angle_limit(*twist_max, format!("{prefix}.twist_max"))?;
                if twist_min.0 > twist_max.0 {
                    return Err(super::RigError::at(
                        super::INVALID_JOINT,
                        "the twist limit minimum exceeds the maximum",
                        format!("{prefix}.twist_min"),
                    ));
                }
                Ok(())
            }
            JointKind::Prismatic { axis, min, max } => {
                check_axis(*axis, &format!("{prefix}.axis"), "declared")?;
                for (field, limit) in [("min", min), ("max", max)] {
                    if !limit.0.is_finite() {
                        return Err(super::RigError::at(
                            super::INVALID_JOINT,
                            "the prismatic limit is not a finite number of meters",
                            format!("{prefix}.{field}"),
                        ));
                    }
                }
                if min.0 > max.0 {
                    return Err(super::RigError::at(
                        super::INVALID_JOINT,
                        "the prismatic limit minimum exceeds the maximum",
                        format!("{prefix}.min"),
                    ));
                }
                Ok(())
            }
        }
    }

    /// Whether `value` is the kind of value this joint takes.
    pub(crate) fn accepts(&self, value: &JointValue) -> bool {
        matches!(
            (self, value),
            (JointKind::Revolute { .. }, JointValue::Angle(_))
                | (JointKind::Spherical { .. }, JointValue::Rotation(_))
                | (JointKind::Prismatic { .. }, JointValue::Displacement(_))
        )
    }

    /// The rotation and extra translation this joint applies
    /// for `value` (`None` is the neutral value), with every
    /// limit enforced by clamping. Pure and deterministic:
    /// equal inputs give bit-equal outputs. Callers have
    /// already validated that `value`, when present, matches
    /// this kind and is finite.
    pub(crate) fn clamped_motion(&self, value: Option<&JointValue>) -> (Quat, Vec3) {
        match self {
            JointKind::Fixed => (Quat::IDENTITY, Vec3::ZERO),
            JointKind::Revolute { axis, min, max } => {
                let angle = match value {
                    Some(JointValue::Angle(a)) => a.0.clamp(min.0, max.0),
                    _ => 0.0_f32.clamp(min.0, max.0),
                };
                let axis = Vec3::from_array(*axis).normalize();
                (Quat::from_axis_angle(axis, angle), Vec3::ZERO)
            }
            JointKind::Spherical {
                twist_axis,
                swing_max,
                twist_min,
                twist_max,
            } => {
                let axis = Vec3::from_array(*twist_axis).normalize();
                let raw = match value {
                    Some(JointValue::Rotation(q)) => {
                        Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize()
                    }
                    _ => Quat::IDENTITY,
                };
                (
                    clamp_spherical_swing_twist(raw, axis, swing_max.0, twist_min.0, twist_max.0),
                    Vec3::ZERO,
                )
            }
            JointKind::Prismatic { axis, min, max } => {
                let displacement = match value {
                    Some(JointValue::Displacement(d)) => d.0.clamp(min.0, max.0),
                    _ => 0.0_f32.clamp(min.0, max.0),
                };
                let axis = Vec3::from_array(*axis).normalize();
                (Quat::IDENTITY, axis * displacement)
            }
        }
    }
}

/// Clamps a unit quaternion's swing/twist decomposition about
/// unit `axis`: twist (about `axis`, applied first) is clamped
/// to the signed range `[twist_min, twist_max]` and the swing
/// magnitude to `swing_max`; the result is `swing × twist`,
/// re-normalized. In-range rotations pass through unchanged
/// (up to the shortest-path sign).
fn clamp_spherical_swing_twist(
    input: Quat,
    axis: Vec3,
    swing_max: f32,
    twist_min: f32,
    twist_max: f32,
) -> Quat {
    let q = if input.w < 0.0 { -input } else { input };
    let twist_vec = axis * axis.dot(Vec3::new(q.x, q.y, q.z));
    let twist = if twist_vec.length_squared() > 1e-12 {
        Quat::from_xyzw(twist_vec.x, twist_vec.y, twist_vec.z, q.w).normalize()
    } else {
        Quat::IDENTITY
    };
    let signed_twist = 2.0
        * axis
            .dot(Vec3::new(twist.x, twist.y, twist.z))
            .atan2(twist.w);
    let clamped_twist = Quat::from_axis_angle(axis, signed_twist.clamp(twist_min, twist_max));
    let swing = q * twist.inverse();
    let swing = if swing.w < 0.0 { -swing } else { swing };
    let swing_angle = 2.0 * swing.w.clamp(-1.0, 1.0).acos();
    let clamped_swing = if swing_angle > swing_max {
        let swing_axis = Vec3::new(swing.x, swing.y, swing.z);
        if swing_axis.length_squared() > 1e-12 {
            Quat::from_axis_angle(swing_axis.normalize(), swing_max)
        } else {
            Quat::IDENTITY
        }
    } else {
        swing
    };
    (clamped_swing * clamped_twist).normalize()
}
