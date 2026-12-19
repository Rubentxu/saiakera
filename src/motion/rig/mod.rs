//! Typed rig and joint constraints (SAI-085) over SAI-070.
//!
//! The rig is an articulation overlay on the canonical scene,
//! never a second scene graph: every [`Bone`] names a host
//! assembly [`Instance`](crate::modules::Instance) by id, a
//! bone's parent must be the host instance's declared parent
//! (checked by [`Rig::validate_against`]), the bone's rest
//! translation and pivot must equal the host instance's
//! `position` and SAI-070 pivot, and semantic identity stays
//! the host instance's `(actor, part)` ([`transforms`]) unless
//! the bone declares the same pair. Attachments bind further
//! instances (props) rigidly to a bone frame and replace —
//! never duplicate — their placement: an attachment target
//! must be an assembly root in the validated scene.
//!
//! ## Bones, joints and frames
//!
//! A bone's frame is its host instance's frame. Its rest
//! translation is expressed in the parent bone's frame (the
//! world for a root) and its [`pivot`](Bone::pivot) is the
//! SAI-070 pivot: the proximal joint point, invariant under
//! the bone's own joint rotation. Forward kinematics builds
//! each child's local map with the very same
//! [`LocalTransform::affine`](crate::modules::transforms::LocalTransform::affine)
//! the canonical resolver uses (identity scale, the joint
//! rotation, the bone pivot) and composes it under the
//! parent's world [`Affine3`] — so a pose evaluated here and
//! the corresponding SAI-070 resolution agree exactly. Rig
//! linear parts are pure rotations (no scale is ever applied),
//! hence rigid: the segment between a parent joint anchor
//! (`parent.pivot` in the parent frame) and the child joint
//! anchor (`rest_translation + child.pivot` in the parent
//! frame) keeps its rest length under every pose, within
//! [`LENGTH_TOLERANCE`] meters of f32 rounding. The one
//! exception is a prismatic fixture joint, whose displacement
//! changes that length by design. Attachments are rigid by
//! construction: their world affine is the bone's world affine
//! composed with one fixed local affine.
//!
//! ## Pose, limits and determinism
//!
//! A [`Pose`] is an input, not state: forward kinematics is a
//! pure function of `(rig, pose, root_world)`, so the same
//! pose always yields bit-identical world affines and
//! evaluating frames in any order (random access through the
//! world clock, which the caller resolves into poses) matches
//! sequential evaluation exactly. Out-of-limit pose values are
//! clamped into the joint limits at evaluation (see
//! [`JointKind`]); unknown joints, wrong-kind values, values
//! for fixed joints and non-finite values are rejected before
//! any transform is computed. Validation is bounded and
//! charges the shared SAI-048 operation context where applicable
//! (one unit per bone and per attachment, like the SAI-070
//! resolver's per-instance charge) — no parallel budget.
//!
//! ## Units and conventions
//!
//! Right-handed, Y up. Lengths are [`Meter`] (meters), angles
//! are [`Radian`](crate::geometry::Radian) (radians) — typed units reused from
//! [`crate::scene`] and [`crate::geometry`], never bare `f32`
//! quantities and never degrees. Quaternions follow the SAI-070
//! wire convention `[x, y, z, w]`, Hamilton, normalized before
//! use. Hierarchy depth reuses SAI-070's
//! [`MAX_HIERARCHY_DEPTH`]; bone/attachment counts reuse the
//! v1 scene's 64-instance cap ([`MAX_BONES`],
//! [`MAX_ATTACHMENTS`]).

pub mod joint;

use crate::modules::transforms::{self, Affine3, LocalTransform};
use crate::modules::{Assembly, SceneError};
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

pub use joint::{Joint, JointId, JointKind, JointValue, Pose};

#[cfg(test)]
mod tests;

/// The rig structure is invalid: duplicate or malformed
/// identifiers, unknown bone/joint references, a joint that
/// does not match its bone's parent, a bone host claimed
/// twice, an attachment target that is also a bone host, or a
/// declaration inconsistent with the canonical scene.
pub const INVALID_RIG: &str = "invalid_rig";
/// The bone unions form a cycle.
pub const RIG_CYCLE: &str = "rig_cycle";
/// A joint declaration is invalid: a zero/non-finite axis, a
/// non-finite or out-of-range angular limit, or a minimum
/// above its maximum.
pub const INVALID_JOINT: &str = "invalid_joint";
/// A pose is invalid for this rig: an unknown joint, a value
/// of the wrong kind, a value for a fixed joint, or a
/// non-finite value.
pub const INVALID_POSE: &str = "invalid_pose";
/// A bone rest translation, pivot or attachment offset is not
/// a finite number of meters (the SAI-070 transform code for
/// quaternion/pivot defects is reused unchanged).
pub const INVALID_REST: &str = "invalid_rest";

/// Maximum bones of one rig: the v1 scene instance cap (64),
/// reused so a rig validated against a scene can never claim
/// more hosts than the scene can declare.
pub const MAX_BONES: usize = 64;
/// Maximum attachments of one rig: the same v1 64-instance cap.
pub const MAX_ATTACHMENTS: usize = 64;
/// Segment-length preservation tolerance, in meters: f32
/// rounding of the composed rotations. Rest and posed segment
/// lengths differ by at most this much (prismatic fixture
/// displacement excluded, by design).
pub const LENGTH_TOLERANCE: f32 = 1.0e-5;
/// Cross-check tolerance, in meters, between a bone's declared
/// rest translation/pivot and its host instance's.
const REST_MATCH_TOLERANCE: f32 = 1.0e-6;

/// Rig error with stable code, message and datum path — the
/// same shape as [`SceneError`] and `geometry::GeometryError`,
/// serialized as `{"error": {"code", "message", "path"}}`.
#[derive(Debug, Clone)]
pub struct RigError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `bones[2].parent`.
    pub path: Option<String>,
}
impl RigError {
    /// Error at `path` (like `bones[2].parent`).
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
impl fmt::Display for RigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for RigError {}
impl Serialize for RigError {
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
impl From<OperationError> for RigError {
    /// SAI-048 aborts keep their stable code so callers see one
    /// code set across the resolver and the rig.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}
impl From<SceneError> for RigError {
    /// SAI-070 rejects (transform validation, budget aborts)
    /// keep their stable code, message and path.
    fn from(err: SceneError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            path: err.path,
        }
    }
}

/// Deterministic identifier of a bone, transparent over
/// `String` like the library's other concept ids (SAI-043).
#[derive(
    Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct BoneId(pub String);
impl BoneId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for BoneId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for BoneId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for BoneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Deterministic identifier of an attachment, transparent
/// over `String` like the library's other concept ids.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct AttachmentId(pub String);
impl AttachmentId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for AttachmentId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for AttachmentId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for AttachmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The scene identifier rule (SAI-070 `valid_id`, not exported
/// outside `modules`): non-empty, at most 48 bytes of ASCII
/// alphanumerics, `-` and `_`. Rig identifiers follow the same
/// rule so they stay interchangeable with instance ids.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// One bone: a typed view of a host assembly instance plus its
/// rest frame in the parent bone. The bone carries no second
/// transform of its own — [`Bone::rest_translation`] and
/// [`Bone::pivot`] are the host instance's `position` and
/// SAI-070 pivot, cross-checked by [`Rig::validate_against`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    /// Identifier of the bone (joints and attachments name it).
    pub id: BoneId,
    /// Host instance this bone articulates: its frame, and its
    /// `(actor, part)` identity, are the bone's.
    pub instance: String,
    /// Parent bone, or `None` for a rig root. In a validated
    /// scene this mirrors the host instance's `parent` chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<BoneId>,
    /// Rest origin offset in the parent bone's frame (the
    /// world for a root), in meters: the segment vector from
    /// the parent joint anchor, before `pivot` is added.
    pub rest_translation: [Meter; 3],
    /// Proximal joint point (SAI-070 pivot), in meters from
    /// the bone origin; invariant under this bone's own joint
    /// rotation. Absent components are not representable:
    /// declare `[0, 0, 0]` explicitly or omit for the origin.
    #[serde(default, skip_serializing_if = "is_zero_meters")]
    pub pivot: [Meter; 3],
    /// Declared semantic actor. When present it must equal
    /// the host instance's effective actor; when absent the
    /// host's identity is inherited unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Declared part within the actor, same rule as `actor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

impl Bone {
    /// A bone with zero pivot and inherited identity.
    pub fn new(
        id: impl Into<BoneId>,
        instance: impl Into<String>,
        parent: Option<BoneId>,
        rest_translation: [Meter; 3],
    ) -> Self {
        Self {
            id: id.into(),
            instance: instance.into(),
            parent,
            rest_translation,
            pivot: [Meter::default(); 3],
            actor: None,
            part: None,
        }
    }
    /// Pivot offset as a vector, in meters.
    fn pivot_vec(&self) -> Vec3 {
        Vec3::new(self.pivot[0].0, self.pivot[1].0, self.pivot[2].0)
    }
    /// Rest translation as a vector, in meters.
    fn rest_vec(&self) -> Vec3 {
        Vec3::new(
            self.rest_translation[0].0,
            self.rest_translation[1].0,
            self.rest_translation[2].0,
        )
    }
}

fn is_zero_meters(pivot: &[Meter; 3]) -> bool {
    pivot.iter().all(|v| v.0 == 0.0)
}

/// A rigid attachment of one instance (a prop) to a bone
/// frame. The instance keeps its own identity in the scene;
/// only its placement is governed here, by the fixed local
/// map `translation + pivot + R·(p − pivot)` of SAI-070
/// (identity scale), so it follows the bone rigidly under
/// every pose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    /// Identifier of the attachment.
    pub id: AttachmentId,
    /// Bone frame the instance is rigidly bound to.
    pub bone: BoneId,
    /// Attached instance (never also a bone host).
    pub instance: String,
    /// Local origin offset in the bone frame, in meters.
    pub translation: [Meter; 3],
    /// Local rotation quaternion `[x, y, z, w]` (SAI-070
    /// convention), normalized before use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    /// Local pivot (SAI-070), in meters; zero when omitted.
    #[serde(default, skip_serializing_if = "is_zero_meters")]
    pub pivot: [Meter; 3],
}

impl Attachment {
    /// An attachment with identity rotation and zero pivot.
    pub fn new(
        id: impl Into<AttachmentId>,
        bone: impl Into<BoneId>,
        instance: impl Into<String>,
        translation: [Meter; 3],
    ) -> Self {
        Self {
            id: id.into(),
            bone: bone.into(),
            instance: instance.into(),
            translation,
            rotation: None,
            pivot: [Meter::default(); 3],
        }
    }
    /// The fixed local affine into the bone frame, built with
    /// the canonical SAI-070 map.
    fn local_affine(&self) -> Affine3 {
        LocalTransform {
            rotation: self.rotation,
            scale: None,
            pivot: Some(self.pivot),
        }
        .affine(Vec3::new(
            self.translation[0].0,
            self.translation[1].0,
            self.translation[2].0,
        ))
    }
}

/// A typed rig over a canonical scene: bones (host instances
/// with rest frames), the joints driving them and rigid
/// attachments. Declaration order is preserved in evaluation
/// output; the hierarchy itself is the bones' parent links.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rig {
    /// Bones in declaration order.
    #[serde(default)]
    pub bones: Vec<Bone>,
    /// Joints in declaration order; one per non-root bone.
    #[serde(default)]
    pub joints: Vec<Joint>,
    /// Rigid attachments in declaration order.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

/// World result for one bone: its composed affine (the same
/// [`Affine3`] the SAI-070 resolver produces for its host
/// instance) plus the identity it carries.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneWorld {
    /// Bone evaluated.
    pub bone: BoneId,
    /// Host instance of the bone.
    pub instance: String,
    /// Semantic actor: the bone's declared actor, or the host
    /// instance id by the SAI-070 default (refined to the
    /// host's effective actor by [`Rig::evaluate_on`]).
    pub actor: String,
    /// Part within the actor, when the bone declares one
    /// (refined by [`Rig::evaluate_on`]).
    pub part: Option<String>,
    /// World affine of the bone frame (rotation only).
    pub world: Affine3,
}

/// World result for one attachment: the bone's world affine
/// composed with the attachment's fixed local affine.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachmentWorld {
    /// Attachment evaluated.
    pub attachment: AttachmentId,
    /// Bone the instance is bound to.
    pub bone: BoneId,
    /// Attached instance.
    pub instance: String,
    /// World affine of the attached instance frame.
    pub world: Affine3,
}

/// The result of one forward-kinematics evaluation: every
/// bone and attachment world, in declaration order. Pure
/// output of `(rig, pose, root_world)` — no state is kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RigWorld {
    /// Bone worlds in bone declaration order.
    pub bones: Vec<BoneWorld>,
    /// Attachment worlds in attachment declaration order.
    pub attachments: Vec<AttachmentWorld>,
}

impl RigWorld {
    /// World of bone `id`, when evaluated.
    pub fn bone(&self, id: &str) -> Option<&BoneWorld> {
        self.bones.iter().find(|b| b.bone.as_str() == id)
    }
    /// World of attachment `id`, when evaluated.
    pub fn attachment(&self, id: &str) -> Option<&AttachmentWorld> {
        self.attachments
            .iter()
            .find(|a| a.attachment.as_str() == id)
    }
}

fn check_meters(values: &[Meter; 3], path: &str, what: &str) -> Result<(), RigError> {
    for (k, v) in values.iter().enumerate() {
        if !v.0.is_finite() {
            return Err(RigError::at(
                INVALID_REST,
                format!("the {what} is not a finite number of meters"),
                format!("{path}[{k}]"),
            ));
        }
    }
    Ok(())
}

/// Reuses SAI-070's transform validation (finite non-zero
/// quaternion, finite pivot) with the rig datum path.
fn check_local(rotation: Option<[f32; 4]>, pivot: [Meter; 3], path: &str) -> Result<(), RigError> {
    let local = LocalTransform {
        rotation,
        scale: None,
        pivot: Some(pivot),
    };
    local.validate(0).map_err(|err| {
        let remapped = err
            .path
            .as_deref()
            .map(|p| p.replacen("instances[0].transform", path, 1));
        RigError {
            code: err.code,
            message: err.message,
            path: remapped,
        }
    })
}

impl Rig {
    /// Validates the rig standalone: bounded counts, unique
    /// well-formed identifiers, one host instance per bone,
    /// one joint per non-root bone matching its parent, valid
    /// axes and limits, finite rest data, acyclic and within
    /// SAI-070's depth cap. Cross-checks against a concrete
    /// scene live in [`Rig::validate_against`].
    pub fn validate(&self) -> Result<(), RigError> {
        if self.bones.len() > MAX_BONES {
            return Err(RigError::at(
                INVALID_RIG,
                format!(
                    "the rig declares {} bones; the maximum is {MAX_BONES}",
                    self.bones.len()
                ),
                "bones",
            ));
        }
        if self.joints.len() > MAX_BONES {
            return Err(RigError::at(
                INVALID_RIG,
                format!(
                    "the rig declares {} joints; the maximum is {MAX_BONES}",
                    self.joints.len()
                ),
                "joints",
            ));
        }
        if self.attachments.len() > MAX_ATTACHMENTS {
            return Err(RigError::at(
                INVALID_RIG,
                format!(
                    "the rig declares {} attachments; the maximum is {MAX_ATTACHMENTS}",
                    self.attachments.len()
                ),
                "attachments",
            ));
        }
        let mut bone_index: BTreeMap<&str, usize> = BTreeMap::new();
        let mut hosts: BTreeSet<&str> = BTreeSet::new();
        for (i, bone) in self.bones.iter().enumerate() {
            if !valid_id(bone.id.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    "incorrect bone identifier",
                    format!("bones[{i}].id"),
                ));
            }
            if bone_index.insert(bone.id.as_str(), i).is_some() {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the bone identifier {} is repeated", bone.id),
                    format!("bones[{i}].id"),
                ));
            }
            if !valid_id(&bone.instance) {
                return Err(RigError::at(
                    INVALID_RIG,
                    "incorrect host instance identifier",
                    format!("bones[{i}].instance"),
                ));
            }
            if !hosts.insert(bone.instance.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("two bones claim host instance {}", bone.instance),
                    format!("bones[{i}].instance"),
                ));
            }
            for (field, value) in [("actor", &bone.actor), ("part", &bone.part)] {
                if let Some(v) = value
                    && !valid_id(v)
                {
                    return Err(RigError::at(
                        INVALID_RIG,
                        format!("incorrect {field} identifier"),
                        format!("bones[{i}].{field}"),
                    ));
                }
            }
            check_meters(
                &bone.rest_translation,
                &format!("bones[{i}].rest_translation"),
                "rest translation",
            )?;
            check_meters(&bone.pivot, &format!("bones[{i}].pivot"), "pivot")?;
        }
        // Parent links, cycles and depth (SAI-070 cap reused).
        for (i, bone) in self.bones.iter().enumerate() {
            if let Some(parent) = &bone.parent
                && !bone_index.contains_key(parent.as_str())
            {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the parent bone {parent} does not exist in the rig"),
                    format!("bones[{i}].parent"),
                ));
            }
        }
        self.check_cycles_and_depth(&bone_index)?;
        self.validate_joints(&bone_index)?;
        self.validate_attachments(&bone_index, &hosts)?;
        Ok(())
    }

    /// Rejects parent cycles and chains deeper than SAI-070's
    /// cap, naming the closing bone. Assumes every declared
    /// parent exists (checked by the caller).
    fn check_cycles_and_depth(&self, bone_index: &BTreeMap<&str, usize>) -> Result<(), RigError> {
        for start in 0..self.bones.len() {
            let mut path: Vec<usize> = Vec::new();
            let mut current = start;
            loop {
                if path.contains(&current) {
                    let at = path.iter().position(|&n| n == current).unwrap_or(0);
                    let cycle: Vec<String> = path[at..]
                        .iter()
                        .map(|&n| self.bones[n].id.to_string())
                        .collect();
                    return Err(RigError::at(
                        RIG_CYCLE,
                        format!("the bone parents form a cycle: {}", cycle.join(" -> ")),
                        format!("bones[{current}].parent"),
                    ));
                }
                path.push(current);
                match &self.bones[current].parent {
                    Some(parent) => current = bone_index[parent.as_str()],
                    None => break,
                }
                if path.len() > transforms::MAX_HIERARCHY_DEPTH + 1 {
                    let node = path[transforms::MAX_HIERARCHY_DEPTH];
                    return Err(RigError::at(
                        transforms::HIERARCHY_TOO_DEEP,
                        format!(
                            "the rig hierarchy exceeds {} levels",
                            transforms::MAX_HIERARCHY_DEPTH
                        ),
                        format!("bones[{node}].parent"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// One joint per non-root bone, matching its parent, with
    /// valid axes and limits; no joint for a root.
    fn validate_joints(&self, bone_index: &BTreeMap<&str, usize>) -> Result<(), RigError> {
        let mut joint_ids: BTreeSet<&str> = BTreeSet::new();
        let mut driven: BTreeSet<&str> = BTreeSet::new();
        for (j, joint) in self.joints.iter().enumerate() {
            let prefix = format!("joints[{j}]");
            if !valid_id(joint.id.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    "incorrect joint identifier",
                    format!("{prefix}.id"),
                ));
            }
            if !joint_ids.insert(joint.id.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the joint identifier {} is repeated", joint.id),
                    format!("{prefix}.id"),
                ));
            }
            let Some(&child_at) = bone_index.get(joint.child_bone.as_str()) else {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the joint drives unknown bone {}", joint.child_bone),
                    format!("{prefix}.child_bone"),
                ));
            };
            if !bone_index.contains_key(joint.parent_bone.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the joint parent bone {} does not exist", joint.parent_bone),
                    format!("{prefix}.parent_bone"),
                ));
            }
            if joint.parent_bone == joint.child_bone {
                return Err(RigError::at(
                    INVALID_RIG,
                    "a joint cannot drive its own parent bone",
                    format!("{prefix}.child_bone"),
                ));
            }
            if self.bones[child_at].parent.as_ref() != Some(&joint.parent_bone) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!(
                        "the joint parent {} is not the parent of bone {}",
                        joint.parent_bone, joint.child_bone
                    ),
                    format!("{prefix}.parent_bone"),
                ));
            }
            if !driven.insert(joint.child_bone.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("bone {} is driven by two joints", joint.child_bone),
                    format!("{prefix}.child_bone"),
                ));
            }
            joint.kind.validate(&prefix)?;
        }
        for (i, bone) in self.bones.iter().enumerate() {
            match &bone.parent {
                Some(_) if !driven.contains(bone.id.as_str()) => {
                    return Err(RigError::at(
                        INVALID_RIG,
                        format!("bone {} declares a parent but no joint drives it", bone.id),
                        format!("bones[{i}].parent"),
                    ));
                }
                None if driven.contains(bone.id.as_str()) => {
                    return Err(RigError::at(
                        INVALID_RIG,
                        format!("root bone {} must not be driven by a joint", bone.id),
                        format!("bones[{i}].parent"),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Attachments name existing bones, claim each instance
    /// once, never claim a bone host, and carry finite local
    /// data (quaternion/pivot via SAI-070 validation).
    fn validate_attachments(
        &self,
        bone_index: &BTreeMap<&str, usize>,
        hosts: &BTreeSet<&str>,
    ) -> Result<(), RigError> {
        let mut ids: BTreeSet<&str> = BTreeSet::new();
        let mut targets: BTreeSet<&str> = BTreeSet::new();
        for (i, attachment) in self.attachments.iter().enumerate() {
            let prefix = format!("attachments[{i}]");
            if !valid_id(attachment.id.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    "incorrect attachment identifier",
                    format!("{prefix}.id"),
                ));
            }
            if !ids.insert(attachment.id.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the attachment identifier {} is repeated", attachment.id),
                    format!("{prefix}.id"),
                ));
            }
            if !bone_index.contains_key(attachment.bone.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the attachment bone {} does not exist", attachment.bone),
                    format!("{prefix}.bone"),
                ));
            }
            if !valid_id(&attachment.instance) {
                return Err(RigError::at(
                    INVALID_RIG,
                    "incorrect attached instance identifier",
                    format!("{prefix}.instance"),
                ));
            }
            if hosts.contains(attachment.instance.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!(
                        "instance {} is both a bone host and an attachment target",
                        attachment.instance
                    ),
                    format!("{prefix}.instance"),
                ));
            }
            if !targets.insert(attachment.instance.as_str()) {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("instance {} is attached twice", attachment.instance),
                    format!("{prefix}.instance"),
                ));
            }
            check_meters(
                &attachment.translation,
                &format!("{prefix}.translation"),
                "attachment translation",
            )?;
            check_local(attachment.rotation, attachment.pivot, &prefix)?;
        }
        Ok(())
    }

    /// Validates this rig against a canonical scene: every
    /// bone host and attachment target exists, declared
    /// `(actor, part)` identity equals the host's effective
    /// identity, the bone parent chain mirrors the instances'
    /// declared `parent` chain exactly (the no-second-graph
    /// rule), rest translations and pivots match the hosts'
    /// `position`/SAI-070 pivot within 1e-6 meters, and
    /// attachment targets
    /// are scene roots (their rig binding is their only
    /// placement). The scene itself is not re-validated here;
    /// this checks only the rig's claims about it.
    pub fn validate_against(&self, scene: &Assembly) -> Result<(), RigError> {
        self.validate()?;
        let instances: BTreeMap<&str, usize> = scene
            .instances
            .iter()
            .enumerate()
            .map(|(i, inst)| (inst.id.as_str(), i))
            .collect();
        let bone_host: BTreeMap<&str, &str> = self
            .bones
            .iter()
            .map(|b| (b.id.as_str(), b.instance.as_str()))
            .collect();
        for (i, bone) in self.bones.iter().enumerate() {
            let prefix = format!("bones[{i}]");
            let Some(&host_at) = instances.get(bone.instance.as_str()) else {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!(
                        "the host instance {} does not exist in the scene",
                        bone.instance
                    ),
                    format!("{prefix}.instance"),
                ));
            };
            let host = &scene.instances[host_at];
            let effective = transforms::effective_actor(&host.id, host.actor.as_deref());
            if let Some(actor) = &bone.actor
                && *actor != effective
            {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the declared actor {actor} is not the host actor {effective}"),
                    format!("{prefix}.actor"),
                ));
            }
            if let Some(part) = &bone.part
                && host.part.as_ref() != Some(part)
            {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!("the declared part {part} is not the host part"),
                    format!("{prefix}.part"),
                ));
            }
            // Single-graph rule: the bone chain is the instance
            // parent chain, restricted to bone hosts.
            let scene_parent_host = host.parent.as_deref().and_then(|p| {
                bone_host
                    .iter()
                    .find(|(_, h)| **h == p)
                    .map(|(bone_id, _)| *bone_id)
            });
            let mirrored = match (&bone.parent, &host.parent) {
                (None, None) => true,
                (Some(parent), Some(_)) => scene_parent_host == Some(parent.as_str()),
                _ => false,
            };
            if !mirrored {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!(
                        "bone {} parent does not mirror instance {} parent; \
                         the rig must not declare a second hierarchy",
                        bone.id, bone.instance
                    ),
                    format!("{prefix}.parent"),
                ));
            }
            for (k, declared) in bone.rest_translation.iter().enumerate() {
                if (declared.0 - host.position[k]).abs() > REST_MATCH_TOLERANCE {
                    return Err(RigError::at(
                        INVALID_RIG,
                        "the rest translation does not match the host instance position",
                        format!("{prefix}.rest_translation[{k}]"),
                    ));
                }
            }
            let host_pivot = host.transform.as_ref().map_or([0.0; 3], |t| {
                let p = t.pivot_vec();
                [p.x, p.y, p.z]
            });
            for (k, declared) in bone.pivot.iter().enumerate() {
                if (declared.0 - host_pivot[k]).abs() > REST_MATCH_TOLERANCE {
                    return Err(RigError::at(
                        INVALID_RIG,
                        "the pivot does not match the host instance pivot",
                        format!("{prefix}.pivot[{k}]"),
                    ));
                }
            }
        }
        for (i, attachment) in self.attachments.iter().enumerate() {
            let prefix = format!("attachments[{i}]");
            let Some(&target_at) = instances.get(attachment.instance.as_str()) else {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!(
                        "the attached instance {} does not exist in the scene",
                        attachment.instance
                    ),
                    format!("{prefix}.instance"),
                ));
            };
            if scene.instances[target_at].parent.is_some() {
                return Err(RigError::at(
                    INVALID_RIG,
                    format!(
                        "attached instance {} declares a scene parent; \
                         its rig attachment must be its only placement",
                        attachment.instance
                    ),
                    format!("{prefix}.instance"),
                ));
            }
        }
        Ok(())
    }

    /// Validates a pose for this rig: every key names a known
    /// joint, carries the value kind that joint takes, never
    /// drives a fixed joint, and is finite (quaternions also
    /// non-zero). Out-of-limit values are admitted here and
    /// clamped at evaluation. Assumes the rig validates;
    /// evaluation checks both.
    pub fn validate_pose(&self, pose: &Pose) -> Result<(), RigError> {
        let joints: BTreeMap<&str, &Joint> =
            self.joints.iter().map(|j| (j.id.as_str(), j)).collect();
        for (id, value) in &pose.values {
            let path = format!("pose.values[{id}]");
            let Some(joint) = joints.get(id.as_str()) else {
                return Err(RigError::at(
                    INVALID_POSE,
                    format!("the pose drives unknown joint {id}"),
                    path,
                ));
            };
            if matches!(joint.kind, JointKind::Fixed) {
                return Err(RigError::at(
                    INVALID_POSE,
                    format!("joint {id} is fixed and takes no pose value"),
                    path,
                ));
            }
            if !joint.kind.accepts(value) {
                return Err(RigError::at(
                    INVALID_POSE,
                    format!("the pose value kind does not match joint {id}"),
                    path,
                ));
            }
            let finite = match value {
                JointValue::Angle(a) => a.is_finite(),
                JointValue::Displacement(d) => d.0.is_finite(),
                JointValue::Rotation(q) => {
                    q.iter().all(|v| v.is_finite()) && q.iter().map(|v| v * v).sum::<f32>() > 0.0
                }
            };
            if !finite {
                return Err(RigError::at(
                    INVALID_POSE,
                    format!("the pose value for joint {id} is not finite"),
                    path,
                ));
            }
        }
        Ok(())
    }

    /// Rest segment length of a child bone, in meters: the
    /// distance from the parent joint anchor
    /// (`parent.pivot`) to the child joint anchor
    /// (`rest_translation + child.pivot`), both in the parent
    /// frame. `None` for a root bone. Forward kinematics
    /// preserves this length under every fixed, revolute and
    /// spherical pose within [`LENGTH_TOLERANCE`].
    pub fn segment_length(&self, bone: &str) -> Option<f32> {
        let bone = self.bones.iter().find(|b| b.id.as_str() == bone)?;
        let parent_id = bone.parent.as_ref()?;
        let parent = self.bones.iter().find(|b| &b.id == parent_id)?;
        let child_anchor = bone.rest_vec() + bone.pivot_vec();
        Some((child_anchor - parent.pivot_vec()).length())
    }

    /// Forward kinematics at the identity root placement:
    /// every bone and attachment world for `pose`. Pure and
    /// deterministic — same rig, same pose, bit-identical
    /// output, in any call order. Validates rig and pose
    /// first; out-of-limit values clamp (see [`JointKind`]).
    pub fn evaluate(&self, pose: &Pose) -> Result<RigWorld, RigError> {
        self.evaluate_core(pose, Affine3::identity(), None)
    }

    /// [`Rig::evaluate`] under a shared SAI-048 operation
    /// context: one budget unit charged per bone and per
    /// attachment before it is composed, so an abort
    /// publishes no partial pose set.
    pub fn evaluate_with_context(
        &self,
        pose: &Pose,
        ctx: &OperationContext,
    ) -> Result<RigWorld, RigError> {
        self.evaluate_core(pose, Affine3::identity(), Some(ctx))
    }

    /// Forward kinematics under an explicit root placement:
    /// the whole rig is composed under `root_world` (the
    /// caller's world-clock placement of the root bone).
    pub fn evaluate_from(&self, pose: &Pose, root_world: Affine3) -> Result<RigWorld, RigError> {
        self.evaluate_core(pose, root_world, None)
    }

    /// [`Rig::evaluate_from`] under a shared operation context.
    pub fn evaluate_from_with_context(
        &self,
        pose: &Pose,
        root_world: Affine3,
        ctx: &OperationContext,
    ) -> Result<RigWorld, RigError> {
        self.evaluate_core(pose, root_world, Some(ctx))
    }

    /// [`Rig::evaluate`] refined against a canonical scene:
    /// cross-validates the rig ([`Rig::validate_against`]) and
    /// reports each bone's host effective `(actor, part)`
    /// identity from the scene, exactly as the SAI-070 resolver
    /// reports it.
    pub fn evaluate_on(&self, scene: &Assembly, pose: &Pose) -> Result<RigWorld, RigError> {
        self.validate_against(scene)?;
        let mut world = self.evaluate(pose)?;
        for bone_world in &mut world.bones {
            if let Some(host) = scene
                .instances
                .iter()
                .find(|inst| inst.id == bone_world.instance)
            {
                bone_world.actor = transforms::effective_actor(&host.id, host.actor.as_deref());
                bone_world.part = host.part.clone();
            }
        }
        Ok(world)
    }

    /// Common FK core. Each child's local map is the SAI-070
    /// [`LocalTransform::affine`] with the joint rotation
    /// (limits clamped), this bone's pivot and unit scale —
    /// the canonical map, not a rig-private one — composed
    /// under the parent's world affine. Memoized walk:
    /// parents are always computed before children, in any
    /// declaration order, with no recursion and no state
    /// kept between calls.
    fn evaluate_core(
        &self,
        pose: &Pose,
        root_world: Affine3,
        ctx: Option<&OperationContext>,
    ) -> Result<RigWorld, RigError> {
        self.validate()?;
        self.validate_pose(pose)?;
        let bone_index: BTreeMap<&str, usize> = self
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| (b.id.as_str(), i))
            .collect();
        let joint_by_child: BTreeMap<&str, &Joint> = self
            .joints
            .iter()
            .map(|j| (j.child_bone.as_str(), j))
            .collect();
        let mut worlds: Vec<Option<Affine3>> = vec![None; self.bones.len()];
        for start in 0..self.bones.len() {
            transforms::charge_node(ctx).map_err(RigError::from)?;
            if worlds[start].is_some() {
                continue;
            }
            // Walk to the root collecting uncomputed bones,
            // then fold root-first.
            let mut path: Vec<usize> = Vec::new();
            let mut current = start;
            loop {
                if worlds[current].is_some() {
                    break;
                }
                path.push(current);
                match &self.bones[current].parent {
                    Some(parent) => current = bone_index[parent.as_str()],
                    None => break,
                }
            }
            for &node in path.iter().rev() {
                let bone = &self.bones[node];
                let (rotation, extra) = match (&bone.parent, joint_by_child.get(bone.id.as_str())) {
                    (None, _) => (Quat::IDENTITY, Vec3::ZERO),
                    (Some(_), Some(joint)) => joint.kind.clamped_motion(pose.values.get(&joint.id)),
                    (Some(_), None) => {
                        return Err(RigError::at(
                            INVALID_RIG,
                            format!("bone {} has no driving joint", bone.id),
                            format!("bones[{node}].parent"),
                        ));
                    }
                };
                let local = LocalTransform {
                    rotation: Some([rotation.x, rotation.y, rotation.z, rotation.w]),
                    scale: None,
                    pivot: Some(bone.pivot),
                }
                .affine(bone.rest_vec() + extra);
                let parent_world = match &bone.parent {
                    Some(parent) => {
                        worlds[bone_index[parent.as_str()]].expect("parents folded before children")
                    }
                    None => root_world,
                };
                worlds[node] = Some(parent_world.compose(&local));
            }
        }
        let mut bones = Vec::with_capacity(self.bones.len());
        for (i, bone) in self.bones.iter().enumerate() {
            bones.push(BoneWorld {
                bone: bone.id.clone(),
                instance: bone.instance.clone(),
                actor: bone.actor.clone().unwrap_or_else(|| bone.instance.clone()),
                part: bone.part.clone(),
                world: worlds[i].expect("every chain folded"),
            });
        }
        let mut attachments = Vec::with_capacity(self.attachments.len());
        for attachment in &self.attachments {
            transforms::charge_node(ctx).map_err(RigError::from)?;
            let bone_world =
                worlds[bone_index[attachment.bone.as_str()]].expect("attachment bone evaluated");
            attachments.push(AttachmentWorld {
                attachment: attachment.id.clone(),
                bone: attachment.bone.clone(),
                instance: attachment.instance.clone(),
                world: bone_world.compose(&attachment.local_affine()),
            });
        }
        Ok(RigWorld { bones, attachments })
    }
}
