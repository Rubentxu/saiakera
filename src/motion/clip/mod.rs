//! Deterministic poses and procedural action clips (SAI-075)
//! over SAI-085 rigs.
//!
//! A [`ClipDef`] is reusable catalog data: an id, a declared
//! duration, a looping mode, a root-motion policy and a timed
//! sequence of keyframes, each carrying a rig [`Pose`] (SAI-085)
//! — joint values keyed by joint id. A clip has **no playback
//! state**: sampling is a pure function
//! [`ClipDef::sample`] of `(clip, world_seconds)`. The world
//! clock stays the caller's (SAI-001: world time, never montage
//! time); this module only maps a world time through the
//! declared looping mode onto a local clip time and blends the
//! two surrounding keyframes. Sampling frame N alone, in
//! sequence, or in any reordered sequence therefore yields the
//! bit-identical pose, and random access costs the same as
//! sequential access. Forward kinematics stays SAI-085's:
//! a sampled pose evaluated through
//! [`Rig::evaluate_from`](crate::motion::rig::Rig::evaluate_from)
//! preserves every segment length exactly as the rig contract
//! promises (prismatic fixture joints excepted, by design).
//! Nothing here scales, stretches or skins: rigid joint poses
//! only, no mesh deformation is claimed or applied.
//!
//! ## Pose validity and limits (SAI-085 semantics, unchanged)
//!
//! [`ClipDef::validate_against`] checks every keyframe pose
//! with [`Rig::validate_pose`](crate::motion::rig::Rig::validate_pose):
//! unknown joints, wrong-kind values, values for fixed joints
//! and non-finite values are rejected, with the rig's stable
//! `invalid_pose` code preserved. Out-of-limit values are
//! **admitted** by clip validation and **clamped at FK
//! evaluation**, exactly as a hand-built [`Pose`] is — limits
//! always win, and the clamp is the rig's, never a second
//! clamp invented here. Standalone [`ClipDef::validate`]
//! (no rig) still rejects non-finite values and zero
//! quaternions, inconsistent value kinds for one joint across
//! keyframes, and any structural defect listed there.
//!
//! ## Interpolation (explicit, no hidden easing)
//!
//! Each keyframe declares the curve applied to the segment
//! **leaving** it ([`Interpolation`], default
//! [`Interpolation::Linear`]):
//!
//! - `Linear`: `e = u`.
//! - `Smoothstep`: `e = u²·(3 − 2u)` (zero slope at both ends).
//! - `Step`: `e = 0` inside the segment — the start key holds
//!   until the next key.
//!
//! Angles and prismatic displacements lerp linearly in `e`
//! with **no angle wrapping**: an angle authored near `+π` in
//! one key and `−π` in the next blends through `0`, never the
//! short way around; authors keep keys on one branch.
//! Spherical rotations slerp on the shortest path
//! (quaternions are sign-aligned and normalized before use,
//! the SAI-070/085 convention; the rig's swing/twist clamp at
//! FK still applies to the result). A joint absent from a
//! keyframe takes its neutral value there (zero angle,
//! identity rotation, zero displacement), matching [`Pose`]
//! semantics. At an exact keyframe time the authored pose is
//! returned verbatim. The same easing governs the optional
//! root track under [`RootMotionPolicy::ClipOwned`].
//!
//! ## Looping, boundaries and phase
//!
//! The first keyframe time is `0` and the last equals the
//! declared `duration`. Boundary behaviour per
//! [`LoopMode`], all of it a pure function of world time:
//!
//! - `Once`: times before `0` hold the first keyframe, times
//!   at/after `duration` hold the last.
//! - `Loop`: world time wraps with `rem_euclid(duration)`, so
//!   `sample(duration) == sample(0)` (the seam shows the first
//!   keyframe, not the last) and negative times wrap too. A
//!   seamless loop must therefore author its last keyframe at
//!   `duration` equal to its first.
//! - `PingPong`: the local time mirrors with period
//!   `2·duration`; `sample(duration)` is the last keyframe and
//!   `sample(2·duration)` the first.
//!
//! [`ClipDef::sample_phase`] samples by normalized phase in
//! `[0, 1]` instead of seconds (phase control for gait cycles
//! and transitions): under `Loop`, phase `1` wraps to the
//! first keyframe (the seam rule above); under the other modes
//! it is the last keyframe. [`blend_poses`] /
//! [`blend_samples`] are the transition primitive: two poses
//! (or samples) at an explicit `u` under an explicit easing —
//! no hidden crossfade state anywhere.
//!
//! ## Root motion (explicit, never double-counted)
//!
//! Every clip declares its [`RootMotionPolicy`]:
//!
//! - `External` (default): the clip carries no root track and
//!   sampling always reports a zero root offset. Root
//!   displacement is owned solely by the caller (a trajectory
//!   or an explicit `root_world` placement); a clip sampled
//!   this way can never displace the root twice.
//! - `ClipOwned`: every keyframe carries a root translation
//!   (meters) and yaw (radians), blended like the pose. The
//!   caller composes [`ClipSample::root_local_affine`] exactly
//!   once — as the whole `root_world`, or under an external
//!   placement that does **not** also carry the same motion —
//!   and chooses one owner per placement, never both.
//!
//! ## IK reconciliation (SAI-086, consumed unchanged)
//!
//! Clips are FK pose tracks. Inverse kinematics is never
//! invoked implicitly by sampling and no skin deformation is
//! applied; where a caller wants a sampled pose refined
//! against contact targets it calls [`resolve_sample`],
//! which solves the caller's SAI-086 targets against the
//! sampled pose as base and reports the FK-measured residual
//! and causes exactly as SAI-086 does. Unsupported chains and
//! unmet targets surface as SAI-086 errors/causes, never as a
//! silently stretched pose: the merged pose still goes
//! through the same rig FK, so joint limits and segment
//! lengths hold for IK-refined poses too.
//!
//! ## Catalog, fingerprint and budgets
//!
//! Clips are data only: bounded JSON documents without any
//! executable key (`code`/`script`/`eval`/… are rejected by
//! [`ClipDef::parse`]), loaded through the duplicate-safe
//! [`ClipCatalog`] or from `standard/actions/` (the seven
//! presets idle/walk/run/turn/look/crouch/evade, embedded by
//! [`standard_catalog`] and loadable by
//! [`load_standard_clips`]). [`ClipDef::fingerprint`] is the
//! SAI-047/071 discipline applied here: Blake3 over a domain
//! separator and the canonical document bytes, so an edited
//! key rotates exactly that clip's fingerprint. Input is
//! bounded before it is read or decoded: [`ClipDef::parse`]
//! rejects documents over the shared
//! [`MAX_DOCUMENT_BYTES`](crate::cinematic_composition::MAX_DOCUMENT_BYTES)
//! cap before the execution-key scan builds any JSON value, and
//! [`load_standard_clips`] reads each preset through the same
//! bounded reader, consuming at most cap plus one byte from a
//! single file handle. Evaluation is
//! bounded by the `MAX_*` caps and, under an operation
//! context (SAI-048), charges one unit per keyframe plus one
//! per sampled/blended segment before the work — an abort
//! publishes no partial pose set. Units follow SAI-085:
//! seconds for times, [`Meter`] lengths, [`Radian`] angles,
//! right-handed Y-up, quaternions `[x, y, z, w]` Hamilton.

use crate::film::{FrameRate, WorldFrame};
use crate::geometry::Radian;
use crate::modules::transforms::Affine3;
use crate::motion::ik::{ContactTarget, MultiIkSolution, TwoBoneChain, solve_targets_from};
use crate::motion::rig::{JointId, JointValue, Pose, Rig, RigError, RigWorld};
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::path::Path;

#[cfg(test)]
mod tests;

/// A clip definition is structurally invalid: unsupported
/// version, malformed id, non-increasing or out-of-cap times,
/// a duration that disagrees with the last keyframe, a
/// non-finite pose/root value, inconsistent value kinds, a
/// root track at odds with the declared policy, or an
/// oversized document.
pub const INVALID_CLIP: &str = "invalid_clip";
/// A sampling input is invalid: a non-finite world time or
/// phase, a phase outside `[0, 1]`, a non-finite blend factor,
/// or an invalid sampling range/step/count.
pub const INVALID_CLIP_TIME: &str = "invalid_clip_time";
/// A second registration under an existing catalog id; the
/// first definition survives intact.
pub const DUPLICATE_CLIP: &str = "duplicate_clip";

/// Most keyframes of one clip.
pub const MAX_KEYFRAMES: usize = 256;
/// Most joint values carried by one keyframe pose (the rig
/// instance cap, as in SAI-085: no pose can drive more joints
/// than a rig may declare).
pub const MAX_POSE_VALUES: usize = 64;
/// Longest admitted clip duration, in seconds.
pub const MAX_CLIP_DURATION: f32 = 3600.0;
/// Most samples of one range evaluation or path measurement.
pub const MAX_RANGE_SAMPLES: u32 = 4096;
/// Largest admitted description text, in bytes.
pub const MAX_DESCRIPTION_BYTES: usize = 1024;

/// Clip error with stable code, message and datum path — the
/// same shape as `RigError`, serialized as
/// `{"error": {"code", "message", "path"}}`. Rig and SAI-048
/// operation rejections keep their stable codes.
#[derive(Debug, Clone)]
pub struct ClipError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `keyframes[2].time`.
    pub path: Option<String>,
}
impl ClipError {
    /// Error at `path` (like `keyframes[2].time`).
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
impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for ClipError {}
impl Serialize for ClipError {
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
impl From<RigError> for ClipError {
    /// SAI-085 rejections keep their stable code and path.
    fn from(err: RigError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            path: err.path,
        }
    }
}
impl From<crate::motion::ik::IkError> for ClipError {
    /// SAI-086 rejections keep their stable code and path.
    fn from(err: crate::motion::ik::IkError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            path: err.path,
        }
    }
}
impl From<OperationError> for ClipError {
    /// SAI-048 aborts keep their stable code so callers see one
    /// code set across sampling and FK.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}

/// Deterministic identifier of a clip, transparent over
/// `String` like the library's other concept ids. The same
/// rule as rig identifiers applies (SAI-085): non-empty, at
/// most 48 bytes of ASCII alphanumerics, `-` and `_`.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct ClipId(pub String);
impl ClipId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<&str> for ClipId {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
impl From<String> for ClipId {
    fn from(value: String) -> Self {
        Self(value)
    }
}
impl fmt::Display for ClipId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The scene identifier rule (SAI-085 `valid_id`): non-empty,
/// at most 48 bytes of ASCII alphanumerics, `-` and `_`.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// The blend curve of one keyframe segment (see the module
/// docs for the exact formulas). Declared per keyframe, so no
/// easing is ever hidden in the evaluator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    /// `e = u`: proportional blend.
    #[default]
    Linear,
    /// `e = u²·(3 − 2u)`: zero slope at both keys.
    Smoothstep,
    /// `e = 0` inside the segment: the start key holds.
    Step,
}

impl Interpolation {
    /// The eased blend factor for segment-local `u` in
    /// `[0, 1]` (clamped into that range first).
    pub fn ease(self, u: f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        match self {
            Interpolation::Linear => u,
            Interpolation::Smoothstep => u * u * (3.0 - 2.0 * u),
            Interpolation::Step => 0.0,
        }
    }
}

/// What sampling does outside `[0, duration]` (see the module
/// docs for the exact boundary rules).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoopMode {
    /// Hold the first keyframe before the start and the last
    /// after the end.
    #[default]
    Once,
    /// Wrap world time modulo the duration; the seam shows
    /// the first keyframe.
    Loop,
    /// Mirror the local time with period `2·duration`.
    PingPong,
}

/// Who owns root displacement for a placement (see the module
/// docs). Declared on every clip; silently assuming either
/// owner is what double-displaces roots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RootMotionPolicy {
    /// No root track: the caller owns root displacement and
    /// samples always report a zero root offset.
    #[default]
    External,
    /// The clip owns the root track: every keyframe carries
    /// its root translation/yaw and the caller composes it
    /// exactly once.
    ClipOwned,
}

/// One keyframe's root placement relative to the clip start:
/// a translation in meters and a yaw about +Y in radians,
/// blended like the pose under the segment easing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RootPose {
    /// Root origin offset, in meters.
    pub translation: [Meter; 3],
    /// Root yaw about +Y, in radians (no wrapping; see the
    /// module docs).
    pub yaw: Radian,
}

/// One timed pose of a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    /// Seconds from the clip start; the first key is `0` and
    /// times strictly increase.
    pub time: f32,
    /// Joint values at this key (SAI-085 [`Pose`]; absent
    /// joints are neutral when blended).
    #[serde(default)]
    pub pose: Pose,
    /// Root placement at this key. Required on every key
    /// under [`RootMotionPolicy::ClipOwned`], forbidden under
    /// [`RootMotionPolicy::External`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<RootPose>,
    /// Curve of the segment leaving this key. The last key's
    /// curve is never applied (no segment follows it) but is
    /// still validated as data.
    #[serde(default, skip_serializing_if = "is_linear")]
    pub interpolation: Interpolation,
}

fn is_linear(value: &Interpolation) -> bool {
    *value == Interpolation::Linear
}

impl Keyframe {
    /// A keyframe at `time` seconds with `pose` and a linear
    /// outgoing segment, no root track.
    pub fn new(time: f32, pose: Pose) -> Self {
        Self {
            time,
            pose,
            root: None,
            interpolation: Interpolation::Linear,
        }
    }
    /// This keyframe with its root placement set.
    pub fn with_root(mut self, root: RootPose) -> Self {
        self.root = Some(root);
        self
    }
    /// This keyframe with its outgoing curve set.
    pub fn with_interpolation(mut self, interpolation: Interpolation) -> Self {
        self.interpolation = interpolation;
        self
    }
}

/// A reusable action clip: catalog data (version 1), never
/// executable. The interpretation of every field is fixed by
/// the module docs; unknown fields are rejected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipDef {
    /// Document version; only `1` is admitted.
    pub version: u32,
    /// Catalog identifier of the clip.
    pub id: ClipId,
    /// Human-readable description (bounded).
    #[serde(default)]
    pub description: String,
    /// Declared duration in seconds; must equal the last
    /// keyframe time exactly.
    pub duration: f32,
    /// Boundary behaviour outside `[0, duration]`.
    #[serde(default)]
    pub loop_mode: LoopMode,
    /// Root-motion owner declaration.
    #[serde(default)]
    pub root_motion: RootMotionPolicy,
    /// Timed poses in strictly increasing order, first at 0.
    pub keyframes: Vec<Keyframe>,
}

/// Deterministic identifier of one clip definition: Blake3
/// (64 lower hex) over a domain separator and the canonical
/// document bytes (SAI-047/071 discipline). Equal fingerprints
/// mean equal clip data on every run.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct ClipFingerprint(pub String);

impl ClipFingerprint {
    /// The hex text of the fingerprint.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for ClipFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The value kind tag of a joint value, for cross-keyframe
/// consistency checks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Angle,
    Rotation,
    Displacement,
}

fn kind_of(value: &JointValue) -> ValueKind {
    match value {
        JointValue::Angle(_) => ValueKind::Angle,
        JointValue::Rotation(_) => ValueKind::Rotation,
        JointValue::Displacement(_) => ValueKind::Displacement,
    }
}

/// The neutral value of a kind (SAI-085 absent-joint semantics).
fn neutral(kind: ValueKind) -> JointValue {
    match kind {
        ValueKind::Angle => JointValue::Angle(Radian::ZERO),
        ValueKind::Rotation => JointValue::Rotation([0.0, 0.0, 0.0, 1.0]),
        ValueKind::Displacement => JointValue::Displacement(Meter::default()),
    }
}

fn invalid(message: impl Into<String>, path: impl Into<String>) -> ClipError {
    ClipError::at(INVALID_CLIP, message, path)
}

impl ClipDef {
    /// A clip of `duration` seconds under the declared modes;
    /// the caller supplies the keyframes (see
    /// [`ClipDef::validate`] before use).
    pub fn new(
        id: impl Into<ClipId>,
        duration: f32,
        loop_mode: LoopMode,
        root_motion: RootMotionPolicy,
        keyframes: Vec<Keyframe>,
    ) -> Self {
        Self {
            version: 1,
            id: id.into(),
            description: String::new(),
            duration,
            loop_mode,
            root_motion,
            keyframes,
        }
    }

    /// Validates the clip standalone (no rig): version,
    /// identifier, bounded description, duration caps and
    /// keyframe agreement, strictly increasing finite times
    /// from `0` to exactly `duration`, bounded pose sizes,
    /// finite pose/root values (quaternions also non-zero),
    /// one value kind per joint across keyframes, and root
    /// tracks consistent with the declared policy. Rig
    /// agreement (known joints, kinds, fixed joints) lives in
    /// [`ClipDef::validate_against`].
    pub fn validate(&self) -> Result<(), ClipError> {
        if self.version != 1 {
            return Err(invalid(
                format!("unsupported clip version {}", self.version),
                "version",
            ));
        }
        if !valid_id(self.id.as_str()) {
            return Err(invalid("incorrect clip identifier", "id"));
        }
        if self.description.len() > MAX_DESCRIPTION_BYTES {
            return Err(invalid(
                format!(
                    "the description is {} bytes; the maximum is {MAX_DESCRIPTION_BYTES}",
                    self.description.len()
                ),
                "description",
            ));
        }
        if !self.duration.is_finite() || self.duration <= 0.0 || self.duration > MAX_CLIP_DURATION {
            return Err(invalid(
                format!(
                    "the duration is not a finite positive number of seconds within {MAX_CLIP_DURATION}"
                ),
                "duration",
            ));
        }
        if self.keyframes.len() < 2 {
            return Err(invalid(
                "a clip needs at least two keyframes (start and end)",
                "keyframes",
            ));
        }
        if self.keyframes.len() > MAX_KEYFRAMES {
            return Err(invalid(
                format!(
                    "the clip declares {} keyframes; the maximum is {MAX_KEYFRAMES}",
                    self.keyframes.len()
                ),
                "keyframes",
            ));
        }
        let mut kinds: BTreeMap<String, ValueKind> = BTreeMap::new();
        for (i, key) in self.keyframes.iter().enumerate() {
            let prefix = format!("keyframes[{i}]");
            if !key.time.is_finite() {
                return Err(invalid(
                    "the keyframe time is not a finite number of seconds",
                    format!("{prefix}.time"),
                ));
            }
            if i == 0 && key.time != 0.0 {
                return Err(invalid(
                    "the first keyframe time must be exactly 0 seconds",
                    format!("{prefix}.time"),
                ));
            }
            if i > 0 && key.time <= self.keyframes[i - 1].time {
                return Err(invalid(
                    "keyframe times must strictly increase",
                    format!("{prefix}.time"),
                ));
            }
            match (self.root_motion, key.root) {
                (RootMotionPolicy::External, Some(_)) => {
                    return Err(invalid(
                        "the clip declares external root motion but this keyframe carries a root track",
                        format!("{prefix}.root"),
                    ));
                }
                (RootMotionPolicy::ClipOwned, None) => {
                    return Err(invalid(
                        "the clip declares clip-owned root motion but this keyframe has no root track",
                        format!("{prefix}.root"),
                    ));
                }
                _ => {}
            }
            if let Some(root) = &key.root {
                let finite =
                    root.translation.iter().all(|v| v.0.is_finite()) && root.yaw.0.is_finite();
                if !finite {
                    return Err(invalid(
                        "the root translation/yaw is not a finite value",
                        format!("{prefix}.root"),
                    ));
                }
            }
            if key.pose.values.len() > MAX_POSE_VALUES {
                return Err(invalid(
                    format!(
                        "the keyframe drives {} joints; the maximum is {MAX_POSE_VALUES}",
                        key.pose.values.len()
                    ),
                    format!("{prefix}.pose.values"),
                ));
            }
            for (joint, value) in &key.pose.values {
                let at = format!("{prefix}.pose.values[{joint}]");
                let finite = match value {
                    JointValue::Angle(a) => a.is_finite(),
                    JointValue::Displacement(d) => d.0.is_finite(),
                    JointValue::Rotation(q) => {
                        q.iter().all(|v| v.is_finite())
                            && q.iter().map(|v| v * v).sum::<f32>() > 0.0
                    }
                };
                if !finite {
                    return Err(invalid(
                        format!("the pose value for joint {joint} is not finite"),
                        at,
                    ));
                }
                match kinds.insert(joint.as_str().to_string(), kind_of(value)) {
                    Some(previous) if previous != kind_of(value) => {
                        return Err(invalid(
                            format!("joint {joint} changes value kind across keyframes"),
                            at,
                        ));
                    }
                    _ => {}
                }
            }
        }
        let last = self.keyframes.last().expect("at least two keyframes");
        if last.time != self.duration {
            return Err(invalid(
                "the last keyframe time must equal the declared duration exactly",
                "duration",
            ));
        }
        Ok(())
    }

    /// Validates the clip against a rig: standalone structure
    /// plus every keyframe pose through SAI-085's
    /// [`Rig::validate_pose`] (rig error codes and datum paths
    /// preserved, re-rooted under the keyframe). The rig
    /// itself is validated first. Out-of-limit values are
    /// admitted here and clamped at FK, per SAI-085.
    pub fn validate_against(&self, rig: &Rig) -> Result<(), ClipError> {
        self.validate()?;
        rig.validate()?;
        for (i, key) in self.keyframes.iter().enumerate() {
            rig.validate_pose(&key.pose).map_err(|err| {
                let path = err.path.map(|p| format!("keyframes[{i}].{p}"));
                ClipError {
                    code: err.code,
                    message: err.message,
                    path,
                }
            })?;
        }
        Ok(())
    }

    /// Parses one clip document through the bounded,
    /// duplicate-key-rejecting catalog reader
    /// (`parse_document`: byte cap plus duplicate-key
    /// rejection). The byte cap
    /// ([`MAX_DOCUMENT_BYTES`](crate::cinematic_composition::MAX_DOCUMENT_BYTES))
    /// is enforced before the execution-key scan builds any
    /// JSON value, so an oversized document is always rejected
    /// with the shared `input_too_large` code. Any executable
    /// key (`code`, `script`, `eval`, `exec`, `shell`,
    /// `command`) anywhere in the document is rejected
    /// outright: clips are data only. Structural validation is
    /// [`ClipDef::validate`]'s job; `parse` only proves the
    /// document has the declared shape.
    pub fn parse(bytes: &[u8]) -> Result<Self, ClipError> {
        if bytes.len() as u64 > crate::cinematic_composition::MAX_DOCUMENT_BYTES {
            // Mirrors the cap rejection `parse_document` would
            // produce below, raised before any JSON value is built.
            return Err(ClipError::new(
                crate::cinematic_composition::INPUT_TOO_LARGE,
                "invalid clip document: document exceeds byte limit",
            ));
        }
        reject_execution_keys(bytes)?;
        crate::cinematic_composition::parse_document::<Self>(bytes).map_err(|error| {
            ClipError::new(
                error.code,
                format!("invalid clip document: {}", error.message),
            )
        })
    }

    /// The SAI-047/071 fingerprint of this definition:
    /// domain-separated Blake3 over the canonical document
    /// bytes. Equal definitions fingerprint equally on every
    /// run; any authored change rotates the fingerprint.
    pub fn fingerprint(&self) -> ClipFingerprint {
        let bytes = serde_json::to_vec(self).expect("clip definition serializes");
        ClipFingerprint(crate::planner::hash_document_revision(
            b"saiakera:motion-clip:v1",
            &bytes,
        ))
    }
}

/// Keys that would declare executable behaviour instead of
/// data. The schema has no such declaration, so their
/// presence anywhere is rejected outright (defence in depth
/// on top of the closed tagged enums and
/// `deny_unknown_fields`).
const EXECUTION_KEYS: [&str; 6] = ["code", "script", "eval", "exec", "shell", "command"];

fn reject_execution_keys(bytes: &[u8]) -> Result<(), ClipError> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        // Not JSON at all: the typed parse below names the failure.
        return Ok(());
    };
    fn scan(value: &serde_json::Value) -> Option<&'static str> {
        match value {
            serde_json::Value::Object(map) => {
                for (key, nested) in map {
                    if let Some(found) = EXECUTION_KEYS.iter().find(|candidate| *candidate == key) {
                        return Some(found);
                    }
                    if let Some(found) = scan(nested) {
                        return Some(found);
                    }
                }
                None
            }
            serde_json::Value::Array(items) => items.iter().find_map(scan),
            _ => None,
        }
    }
    if let Some(found) = scan(&value) {
        return Err(ClipError::new(
            INVALID_CLIP,
            format!("`{found}` declares behaviour, and clips are data only"),
        ));
    }
    Ok(())
}

/// The outcome of sampling a clip once: the blended joint
/// pose, the blended root offset (zero under
/// [`RootMotionPolicy::External`]), the resolved local time
/// in seconds and the normalized phase. Pure output — a
/// sample keeps no reference to sequenced evaluation and is
/// identical however it was reached.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSample {
    /// Joint pose at this sample (SAI-085; limits clamp at FK).
    pub pose: Pose,
    /// Root translation offset in meters (zero under
    /// `External`).
    pub root_translation: [Meter; 3],
    /// Root yaw offset in radians (zero under `External`).
    pub root_yaw: Radian,
    /// Resolved local clip time in seconds, after the
    /// looping/boundary mapping.
    pub time: f64,
    /// Normalized phase `time / duration` in `[0, 1]`.
    pub phase: f32,
}

impl ClipSample {
    /// The identity sample (rest pose, zero root): the
    /// `u = 0` end of every blend.
    pub fn rest() -> Self {
        Self {
            pose: Pose::rest(),
            root_translation: [Meter::default(); 3],
            root_yaw: Radian::ZERO,
            time: 0.0,
            phase: 0.0,
        }
    }

    /// The rigid root placement of this sample: yaw about +Y
    /// composed with the translation (`p ↦ R_yaw·p + t`).
    /// Compose it exactly once into a placement (see the
    /// module docs on root-motion ownership); under
    /// `External` it is the identity map.
    pub fn root_local_affine(&self) -> Affine3 {
        let yaw = Quat::from_axis_angle(Vec3::Y, self.root_yaw.0);
        Affine3 {
            linear: Mat3::from_quat(yaw),
            translation: Vec3::new(
                self.root_translation[0].0,
                self.root_translation[1].0,
                self.root_translation[2].0,
            ),
        }
    }
}

/// Blends one joint value pair at eased factor `e`. Absent
/// sides take the neutral value of the other side's kind; two
/// absent sides stay absent. Kind mismatches are validation
/// errors, so sampling a validated clip never sees one — the
/// blend entry points surface them explicitly instead.
fn blend_value(
    a: Option<&JointValue>,
    b: Option<&JointValue>,
    e: f32,
) -> Result<Option<JointValue>, ClipError> {
    let (a, b) = match (a, b) {
        (None, None) => return Ok(None),
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, &neutral(kind_of(a))),
        (None, Some(b)) => (&neutral(kind_of(b)), b),
    };
    let blended = match (a, b) {
        (JointValue::Angle(x), JointValue::Angle(y)) => {
            JointValue::Angle(Radian(x.0 + (y.0 - x.0) * e))
        }
        (JointValue::Displacement(x), JointValue::Displacement(y)) => {
            JointValue::Displacement(Meter(x.0 + (y.0 - x.0) * e))
        }
        (JointValue::Rotation(x), JointValue::Rotation(y)) => {
            let qa = Quat::from_xyzw(x[0], x[1], x[2], x[3]).normalize();
            let mut qb = Quat::from_xyzw(y[0], y[1], y[2], y[3]).normalize();
            if qa.dot(qb) < 0.0 {
                qb = -qb;
            }
            let q = qa.slerp(qb, e);
            JointValue::Rotation([q.x, q.y, q.z, q.w])
        }
        _ => {
            return Err(ClipError::new(
                INVALID_CLIP,
                "joint value kinds do not match across the blend",
            ));
        }
    };
    Ok(Some(blended))
}

/// Blends two poses at raw factor `u` (clamped to `[0, 1]`) —
/// the transition primitive. `u` non-finite is
/// [`INVALID_CLIP_TIME`]; kind-mismatched joints are
/// [`INVALID_CLIP`]. Absent joints blend from/to neutral, so
/// blending a sparse pose against a full one fades the extra
/// joints out instead of dropping them.
pub fn blend_poses(
    a: &Pose,
    b: &Pose,
    u: f32,
    interpolation: Interpolation,
) -> Result<Pose, ClipError> {
    if !u.is_finite() {
        return Err(ClipError::new(
            INVALID_CLIP_TIME,
            "the blend factor is not a finite number",
        ));
    }
    let e = interpolation.ease(u);
    let mut joints: BTreeSet<&JointId> = BTreeSet::new();
    joints.extend(a.values.keys());
    joints.extend(b.values.keys());
    let mut values = BTreeMap::new();
    for joint in joints {
        if let Some(value) = blend_value(a.values.get(joint), b.values.get(joint), e)? {
            values.insert(joint.clone(), value);
        }
    }
    Ok(Pose { values })
}

/// Blends two samples (pose and root track) at raw factor
/// `u` — the clip-transition primitive. Phase and local time
/// lerp plainly (they are positions, not curves).
pub fn blend_samples(
    a: &ClipSample,
    b: &ClipSample,
    u: f32,
    interpolation: Interpolation,
) -> Result<ClipSample, ClipError> {
    if !u.is_finite() {
        return Err(ClipError::new(
            INVALID_CLIP_TIME,
            "the blend factor is not a finite number",
        ));
    }
    let e = interpolation.ease(u);
    let mut root_translation = [Meter::default(); 3];
    for (dst, (x, y)) in root_translation
        .iter_mut()
        .zip(a.root_translation.iter().zip(b.root_translation.iter()))
    {
        *dst = Meter(x.0 + (y.0 - x.0) * e);
    }
    Ok(ClipSample {
        pose: blend_poses(&a.pose, &b.pose, u, interpolation)?,
        root_translation,
        root_yaw: Radian(a.root_yaw.0 + (b.root_yaw.0 - a.root_yaw.0) * e),
        time: a.time + (b.time - a.time) * f64::from(u.clamp(0.0, 1.0)),
        phase: a.phase + (b.phase - a.phase) * u.clamp(0.0, 1.0),
    })
}

fn invalid_time(message: impl Into<String>) -> ClipError {
    ClipError::new(INVALID_CLIP_TIME, message)
}

impl ClipDef {
    /// Maps a world time (seconds, any finite value) to a
    /// local clip time under the declared looping mode. The
    /// mapping is computed in `f64` so distant world times
    /// keep seam precision; the result lies in
    /// `[0, duration]`.
    fn local_time(&self, world_seconds: f64) -> Result<f64, ClipError> {
        if !world_seconds.is_finite() {
            return Err(invalid_time(
                "the world time is not a finite number of seconds",
            ));
        }
        let duration = f64::from(self.duration);
        Ok(match self.loop_mode {
            LoopMode::Once => world_seconds.clamp(0.0, duration),
            LoopMode::Loop => world_seconds.rem_euclid(duration),
            LoopMode::PingPong => {
                let period = 2.0 * duration;
                let folded = world_seconds.rem_euclid(period);
                if folded <= duration {
                    folded
                } else {
                    period - folded
                }
            }
        })
    }

    /// The blended sample at an already-resolved local time
    /// in `[0, duration]`. Exact keyframe times return the
    /// authored key verbatim (pose and root); segment
    /// interiors blend under the start key's curve.
    fn sample_at_local(&self, local: f64) -> Result<ClipSample, ClipError> {
        let duration = f64::from(self.duration);
        let local32 = local as f32;
        let exact = self.keyframes.iter().find(|key| key.time == local32);
        let (pose, root_translation, root_yaw) = if let Some(key) = exact {
            let root = key.root.unwrap_or(RootPose {
                translation: [Meter::default(); 3],
                yaw: Radian::ZERO,
            });
            (key.pose.clone(), root.translation, root.yaw)
        } else {
            // Segment `i` with keys[i].time <= local < keys[i+1].time.
            let i = self
                .keyframes
                .partition_point(|key| f64::from(key.time) <= local)
                .saturating_sub(1)
                .min(self.keyframes.len() - 2);
            let from = &self.keyframes[i];
            let to = &self.keyframes[i + 1];
            let span = f64::from(to.time) - f64::from(from.time);
            let u = ((local - f64::from(from.time)) / span) as f32;
            let e = from.interpolation.ease(u);
            let pose = blend_poses(&from.pose, &to.pose, u, from.interpolation)?;
            let (root_translation, root_yaw) = match (from.root, to.root) {
                (Some(a), Some(b)) => {
                    let mut translation = [Meter::default(); 3];
                    for (dst, (x, y)) in translation
                        .iter_mut()
                        .zip(a.translation.iter().zip(b.translation.iter()))
                    {
                        *dst = Meter(x.0 + (y.0 - x.0) * e);
                    }
                    (translation, Radian(a.yaw.0 + (b.yaw.0 - a.yaw.0) * e))
                }
                _ => ([Meter::default(); 3], Radian::ZERO),
            };
            (pose, root_translation, root_yaw)
        };
        Ok(ClipSample {
            pose,
            root_translation,
            root_yaw,
            time: local,
            phase: (local / duration) as f32,
        })
    }

    /// Charges one sample's evaluation to `ctx`: one unit per
    /// clip keyframe plus one for the segment blend. Aborts
    /// before any blending work, so a cancelled sampling
    /// publishes nothing.
    fn charge_sample(&self, ctx: Option<&OperationContext>) -> Result<(), ClipError> {
        if let Some(ctx) = ctx {
            ctx.charge(self.keyframes.len() as u64 + 1)?;
        }
        Ok(())
    }

    fn sample_inner(
        &self,
        world_seconds: f64,
        ctx: Option<&OperationContext>,
    ) -> Result<ClipSample, ClipError> {
        self.validate()?;
        self.sample_validated(world_seconds, ctx)
    }

    /// Samples a clip the caller has already validated (SAI-124):
    /// the time mapping, the per-sample charge and the blend run
    /// exactly as in [`ClipDef::sample_inner`], minus the
    /// revalidation. Repeated-sampling entry points that validate
    /// once up front (the range sampler) go through here so an
    /// unchanged definition costs one validation per sweep, not
    /// one per sample.
    fn sample_validated(
        &self,
        world_seconds: f64,
        ctx: Option<&OperationContext>,
    ) -> Result<ClipSample, ClipError> {
        let local = self.local_time(world_seconds)?;
        self.charge_sample(ctx)?;
        self.sample_at_local(local)
    }

    /// Samples the clip at a world time in seconds: a pure
    /// function of the clip and that time. The clip is
    /// validated first (bounded by the `MAX_*` caps); joint
    /// limits are not enforced here — FK clamps them (§ module
    /// docs). Non-finite times are rejected.
    pub fn sample(&self, world_seconds: f64) -> Result<ClipSample, ClipError> {
        self.sample_inner(world_seconds, None)
    }

    /// [`ClipDef::sample`] under a shared SAI-048 context:
    /// charges one unit per keyframe plus one per sample
    /// before blending; an abort publishes no sample.
    pub fn sample_with_context(
        &self,
        world_seconds: f64,
        ctx: &OperationContext,
    ) -> Result<ClipSample, ClipError> {
        self.sample_inner(world_seconds, Some(ctx))
    }

    /// Samples by normalized phase in `[0, 1]` (phase control)
    /// instead of seconds. Under [`LoopMode::Loop`] phase `1`
    /// wraps to the seam (the first keyframe); under the other
    /// modes it is the last keyframe. Phases outside `[0, 1]`
    /// or non-finite are rejected.
    pub fn sample_phase(&self, phase: f32) -> Result<ClipSample, ClipError> {
        self.validate()?;
        if !phase.is_finite() || !(0.0..=1.0).contains(&phase) {
            return Err(invalid_time(
                "the phase is not a finite number within [0, 1]",
            ));
        }
        let local = if self.loop_mode == LoopMode::Loop && phase == 1.0 {
            0.0
        } else {
            f64::from(phase) * f64::from(self.duration)
        };
        self.sample_at_local(local)
    }

    /// Samples at a **world** frame (SAI-001 world clock — the
    /// shared action clock, never montage time): the frame is
    /// converted to exact seconds through `rate`
    /// ([`FrameRate::time_at`]) and sampled as
    /// [`ClipDef::sample`]. The caller owns frame-rate lookup;
    /// the clip itself never reads a shot or montage clock.
    pub fn sample_world_frame(
        &self,
        frame: WorldFrame,
        rate: FrameRate,
    ) -> Result<ClipSample, ClipError> {
        let seconds = rate.time_at(u64::from(frame.get())).to_f64();
        self.sample(seconds)
    }

    /// Samples once per step over `[start, end]` inclusive
    /// (`start + k·step`, deterministic), under a shared
    /// context charged per sample. The definition is
    /// validated once for the whole range (SAI-124); charging,
    /// cancellation and per-sample time errors are unchanged.
    /// The count is the number of those emitted instants that
    /// do not pass `end` (SAI-130), capped at
    /// [`MAX_RANGE_SAMPLES`]; an abort publishes no partial
    /// range. This is the long-range evaluation entry point:
    /// random access to any single sample gives the identical
    /// pose (see the module docs).
    pub fn sample_range_with_context(
        &self,
        start: f64,
        end: f64,
        step: f64,
        ctx: &OperationContext,
    ) -> Result<Vec<ClipSample>, ClipError> {
        self.validate()?;
        if !start.is_finite() || !end.is_finite() || !step.is_finite() || step <= 0.0 {
            return Err(invalid_time(
                "the range start/end/step must be finite with a positive step",
            ));
        }
        if end < start {
            return Err(invalid_time("the range end precedes its start"));
        }
        // Count with the same operation that generates the
        // instants below: find the first index up to the cap
        // whose emitted instant passes `end`. That index is
        // the inclusive count (indices `0..count` are inside).
        // The search stops at the cap, so its cost is bounded
        // for tiny steps, large offsets and grids whose
        // emitted instants do not progress past `end`; no
        // index up to the cap outside means the request
        // exceeds the cap and rejects here, before the
        // allocation and any sampling charge. No division and
        // no `end - start` are involved, so a quotient just
        // below an integer (e.g. `1.16 / 0.04` below 29) cannot
        // drop an endpoint the emitted grid reaches, and no
        // epsilon can pull in a grid point one representable
        // value past `end`.
        let Some(count) = (0..=u64::from(MAX_RANGE_SAMPLES))
            .find(|&k| start + k as f64 * step > end)
            .filter(|&first_outside| first_outside > 0)
        else {
            return Err(invalid_time(format!(
                "the range needs more than {MAX_RANGE_SAMPLES} samples; \
                 the maximum is {MAX_RANGE_SAMPLES}"
            )));
        };
        let mut samples = Vec::with_capacity(count as usize);
        for k in 0..count {
            let at = start + k as f64 * step;
            // Already validated once above (SAI-124): per-sample
            // charging and time mapping still run for every sample.
            samples.push(self.sample_validated(at, Some(ctx))?);
        }
        Ok(samples)
    }

    /// The sampled pose, with the clip validated against
    /// `rig` first (SAI-085 pose checks per keyframe). Limits
    /// still clamp only at FK evaluation.
    pub fn sample_for_rig(&self, rig: &Rig, world_seconds: f64) -> Result<ClipSample, ClipError> {
        self.validate_against(rig)?;
        self.sample(world_seconds)
    }

    /// Samples and runs SAI-085 forward kinematics under
    /// `root_world` in one call: clip validation against the
    /// rig, sampling, then [`Rig::evaluate_from`]. The
    /// clip's own root offset is **not** folded in here —
    /// compose [`ClipSample::root_local_affine`] into
    /// `root_world` exactly once beforehand under
    /// `ClipOwned`, or pass the caller's placement under
    /// `External` (the no-double-displacement rule).
    pub fn evaluate_for_rig(
        &self,
        rig: &Rig,
        world_seconds: f64,
        root_world: Affine3,
    ) -> Result<RigWorld, ClipError> {
        let sample = self.sample_for_rig(rig, world_seconds)?;
        Ok(rig.evaluate_from(&sample.pose, root_world)?)
    }

    /// [`ClipDef::evaluate_for_rig`] under a shared SAI-048
    /// context: sampling charges per keyframe, FK charges per
    /// bone/attachment, all against the one budget.
    pub fn evaluate_for_rig_with_context(
        &self,
        rig: &Rig,
        world_seconds: f64,
        root_world: Affine3,
        ctx: &OperationContext,
    ) -> Result<RigWorld, ClipError> {
        self.validate_against(rig)?;
        let sample = self.sample_with_context(world_seconds, ctx)?;
        Ok(rig.evaluate_from_with_context(&sample.pose, root_world, ctx)?)
    }
}

/// Catalog id of the idle preset (`standard/actions/idle.json`).
pub const IDLE_CLIP: &str = "idle";
/// Catalog id of the walk preset.
pub const WALK_CLIP: &str = "walk";
/// Catalog id of the run preset.
pub const RUN_CLIP: &str = "run";
/// Catalog id of the turn preset.
pub const TURN_CLIP: &str = "turn";
/// Catalog id of the look preset.
pub const LOOK_CLIP: &str = "look";
/// Catalog id of the crouch preset.
pub const CROUCH_CLIP: &str = "crouch";
/// Catalog id of the evade preset.
pub const EVADE_CLIP: &str = "evade";

/// The seven standard preset ids, in catalog order. The
/// presets are authored for the SAI-073 humanoid rig's joint
/// names and limits (`waist`, `neck`, `head-turn`,
/// `shoulder-l/r`, `elbow-l/r`, `wrist-l/r`, `hip-l/r`,
/// `knee-l/r`, `ankle-l/r`); against any other rig they must
/// go through [`ClipDef::validate_against`] like any clip.
pub const PRESET_IDS: [&str; 7] = [
    IDLE_CLIP,
    WALK_CLIP,
    RUN_CLIP,
    TURN_CLIP,
    LOOK_CLIP,
    CROUCH_CLIP,
    EVADE_CLIP,
];

/// A validated set of clip definitions by catalog id, with
/// duplicate-safe registration (a second claim on an id is
/// rejected, never an override — the SAI-071 catalog rule).
#[derive(Clone, Debug, Default)]
pub struct ClipCatalog {
    clips: BTreeMap<String, ClipDef>,
}

impl ClipCatalog {
    /// An empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// The underlying id-to-definition map.
    pub fn clips(&self) -> &BTreeMap<String, ClipDef> {
        &self.clips
    }

    /// Number of registered clips.
    pub fn len(&self) -> usize {
        self.clips.len()
    }

    /// Whether the catalog declares nothing.
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }

    /// The definition registered under `id`, when present.
    pub fn get(&self, id: &str) -> Option<&ClipDef> {
        self.clips.get(id)
    }

    /// Registers `definition` under `id` after validating both
    /// and checking they name the same clip. A duplicate id is
    /// rejected with [`DUPLICATE_CLIP`]; the first definition
    /// survives intact.
    pub fn register(
        &mut self,
        id: impl Into<String>,
        definition: ClipDef,
    ) -> Result<(), ClipError> {
        let id = id.into();
        if !valid_id(&id) {
            return Err(invalid(
                format!("clip id `{id}` is not a valid identifier"),
                "id",
            ));
        }
        if definition.id.as_str() != id {
            return Err(invalid(
                format!(
                    "the definition id {} does not match catalog id {id}",
                    definition.id
                ),
                "id",
            ));
        }
        definition.validate()?;
        if self.clips.contains_key(&id) {
            return Err(ClipError::new(
                DUPLICATE_CLIP,
                format!("duplicate clip definition: {id}"),
            ));
        }
        self.clips.insert(id, definition);
        Ok(())
    }

    /// Validates every registered definition (registration
    /// already did; this re-checks maps built by hand — here,
    /// definitions whose ids drifted from their keys).
    pub fn validate(&self) -> Result<(), ClipError> {
        for (id, definition) in &self.clips {
            if definition.id.as_str() != id.as_str() {
                return Err(invalid(
                    format!(
                        "the definition id {} does not match catalog id {id}",
                        definition.id
                    ),
                    "id",
                ));
            }
            definition.validate()?;
        }
        Ok(())
    }

    /// The fingerprint of the clip registered under `id`.
    pub fn fingerprint(&self, id: &str) -> Result<ClipFingerprint, ClipError> {
        let definition = self
            .get(id)
            .ok_or_else(|| ClipError::new(INVALID_CLIP, format!("unknown clip: {id}")))?;
        Ok(definition.fingerprint())
    }
}

/// The embedded standard presets: the seven documents of
/// `standard/actions/`, parsed through the bounded reader and
/// registered under their catalog ids. Parsing happens on
/// every call (no shared mutable state); the bytes are
/// compile-time embeds of the on-disk files, so the presets
/// in code and on disk cannot drift apart.
pub fn standard_catalog() -> Result<ClipCatalog, ClipError> {
    let mut catalog = ClipCatalog::new();
    for (id, bytes) in [
        (
            IDLE_CLIP,
            include_str!("../../../standard/actions/idle.json"),
        ),
        (
            WALK_CLIP,
            include_str!("../../../standard/actions/walk.json"),
        ),
        (RUN_CLIP, include_str!("../../../standard/actions/run.json")),
        (
            TURN_CLIP,
            include_str!("../../../standard/actions/turn.json"),
        ),
        (
            LOOK_CLIP,
            include_str!("../../../standard/actions/look.json"),
        ),
        (
            CROUCH_CLIP,
            include_str!("../../../standard/actions/crouch.json"),
        ),
        (
            EVADE_CLIP,
            include_str!("../../../standard/actions/evade.json"),
        ),
    ] {
        let definition = ClipDef::parse(bytes.as_bytes())?;
        catalog.register(id, definition)?;
    }
    Ok(catalog)
}

/// Loads the seven standard preset files from
/// `<root>/actions/<id>.json` (the `standard/` directory)
/// into a validated [`ClipCatalog`]. Files are read in preset
/// order, charged one operation unit each, canonicalized
/// inside the root (a symlink escaping it is rejected), and
/// never mutated. Each file is read through the shared
/// bounded reader
/// ([`read_document_bytes`](crate::cinematic_composition::read_document_bytes)),
/// which consumes at most cap plus one byte from a single
/// file handle before the cap is enforced; an oversized
/// preset rejects the whole load with the shared
/// `input_too_large` code and no partial catalog is returned.
pub fn load_standard_clips(root: &Path, ctx: &OperationContext) -> Result<ClipCatalog, ClipError> {
    ctx.check()?;
    if !root.is_dir() {
        return Err(invalid(
            format!("standard clips folder does not exist: {}", root.display()),
            "actions",
        ));
    }
    let canonical_root = std::fs::canonicalize(root).map_err(|error| {
        invalid(
            format!("cannot resolve standard clips {}: {error}", root.display()),
            "actions",
        )
    })?;
    let mut catalog = ClipCatalog::new();
    for id in PRESET_IDS {
        let path = root.join("actions").join(format!("{id}.json"));
        ctx.charge(1)?;
        let canonical = std::fs::canonicalize(&path).map_err(|error| {
            invalid(
                format!("cannot resolve {}: {error}", path.display()),
                "actions",
            )
        })?;
        if !canonical.starts_with(&canonical_root) {
            return Err(invalid(
                format!("standard clip file escapes the folder: {}", path.display()),
                "actions",
            ));
        }
        let bytes =
            crate::cinematic_composition::read_document_bytes(&canonical).map_err(|error| {
                if error.code == crate::cinematic_composition::INPUT_TOO_LARGE {
                    ClipError::new(
                        error.code,
                        format!("invalid clip document: {}", error.message),
                    )
                } else {
                    invalid(
                        format!("cannot read {}: {}", path.display(), error.message),
                        "actions",
                    )
                }
            })?;
        let definition = ClipDef::parse(&bytes)?;
        catalog.register(id, definition)?;
    }
    Ok(catalog)
}

/// The outcome of refining a sampled pose against contact
/// targets: the sample, the IK-merged pose (the sample pose
/// with the targets' solved joints driven) and SAI-086's
/// FK-measured solution report.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedSample {
    /// The clip sample that seeded the solve.
    pub sample: ClipSample,
    /// Merged pose: `sample.pose` with every non-conflicting
    /// target's solved joints.
    pub pose: Pose,
    /// SAI-086 outcome (residuals and causes measured on FK).
    pub solution: MultiIkSolution,
}

/// Refines the clip sample at `world_seconds` against
/// SAI-086 contact `targets` (expressed in `root_world`'s
/// world space, like [`solve_targets_from`]). Sampling never
/// invokes IK implicitly; this explicit entry point is the
/// whole reconciliation: the sample is the solver's base
/// pose, limits still clamp at FK, and unmet/conflicting
/// targets are reported by SAI-086, never stretched into
/// place. Unsupported chains reject with the SAI-086 code.
pub fn resolve_sample(
    rig: &Rig,
    clip: &ClipDef,
    world_seconds: f64,
    targets: &[(TwoBoneChain, ContactTarget)],
    root_world: Affine3,
) -> Result<ResolvedSample, ClipError> {
    let sample = clip.sample_for_rig(rig, world_seconds)?;
    let solution = solve_targets_from(rig, targets, &sample.pose, root_world)?;
    Ok(ResolvedSample {
        pose: solution.pose.clone(),
        sample,
        solution,
    })
}

/// One bone effector path measured over a clip: the sampled
/// world points plus path statistics. This is the foot-slide
/// instrument: over a gait cycle a planted foot should stay
/// near one world point, so a large `max_step` (per-sample
/// jump) or path length relative to the cycle's net root
/// travel quantifies sliding instead of asserting it away.
#[derive(Clone, Debug, PartialEq)]
pub struct BonePathReport {
    /// Bone whose effector point was tracked.
    pub bone: String,
    /// Sampled world points, in sample order.
    pub points: Vec<Vec3>,
    /// Sum of consecutive point distances, in meters.
    pub path_length: Meter,
    /// Distance first → last point, in meters.
    pub net_displacement: Meter,
    /// Largest consecutive point distance, in meters.
    pub max_step: Meter,
}

/// One bone-path measurement request: the rig and clip, the
/// bone and effector offset (meters, in the bone frame), the
/// caller's constant root placement, and the world-time range
/// `[start, end]` (seconds) sampled at `steps` points.
#[derive(Clone, Copy, Debug)]
pub struct BonePathQuery<'a> {
    /// Rig whose FK places the effector.
    pub rig: &'a Rig,
    /// Clip sampled over the range.
    pub clip: &'a ClipDef,
    /// Bone to track.
    pub bone: &'a str,
    /// Effector offset in the bone frame, in meters.
    pub effector: [Meter; 3],
    /// Caller's constant root placement.
    pub root_world: Affine3,
    /// First world time in seconds.
    pub start: f64,
    /// Last world time in seconds.
    pub end: f64,
    /// Sample count (1..=[`MAX_RANGE_SAMPLES`]).
    pub steps: u32,
}

fn measure_path_inner(
    query: &BonePathQuery<'_>,
    ctx: Option<&OperationContext>,
) -> Result<BonePathReport, ClipError> {
    let rig = query.rig;
    let clip = query.clip;
    let bone = query.bone;
    let (start, end, steps) = (query.start, query.end, query.steps);
    clip.validate_against(rig)?;
    if !rig.bones.iter().any(|b| b.id.as_str() == bone) {
        return Err(invalid(format!("unknown bone {bone}"), "bone"));
    }
    if !start.is_finite() || !end.is_finite() || end < start {
        return Err(invalid_time("the measurement range is invalid"));
    }
    if steps == 0 || steps > MAX_RANGE_SAMPLES {
        return Err(invalid_time(format!(
            "the measurement steps must be within 1..={MAX_RANGE_SAMPLES}"
        )));
    }
    if !query.effector.iter().all(|v| v.0.is_finite()) {
        return Err(invalid("the effector offset is not finite", "effector"));
    }
    let offset = Vec3::new(
        query.effector[0].0,
        query.effector[1].0,
        query.effector[2].0,
    );
    let mut points = Vec::with_capacity(steps as usize);
    for k in 0..steps {
        let at = if steps == 1 {
            start
        } else {
            start + (end - start) * f64::from(k) / f64::from(steps - 1)
        };
        let sample = match ctx {
            Some(ctx) => clip.sample_with_context(at, ctx)?,
            None => clip.sample(at)?,
        };
        // The sample's own root offset is folded in exactly
        // once here (identity under External), so a ClipOwned
        // gait measures against its moving root and an
        // External one against the caller's constant placement.
        let root = query.root_world.compose(&sample.root_local_affine());
        let world = match ctx {
            Some(ctx) => rig.evaluate_from_with_context(&sample.pose, root, ctx)?,
            None => rig.evaluate_from(&sample.pose, root)?,
        };
        let bone_world = world
            .bone(bone)
            .ok_or_else(|| invalid(format!("unknown bone {bone}"), "bone"))?;
        points.push(bone_world.world.apply_point(offset));
    }
    let mut path_length = 0.0_f32;
    let mut max_step = 0.0_f32;
    for pair in points.windows(2) {
        let step = (pair[1] - pair[0]).length();
        path_length += step;
        max_step = max_step.max(step);
    }
    let net = if points.len() >= 2 {
        (points[points.len() - 1] - points[0]).length()
    } else {
        0.0
    };
    Ok(BonePathReport {
        bone: bone.to_string(),
        points,
        path_length: Meter(path_length),
        net_displacement: Meter(net),
        max_step: Meter(max_step),
    })
}

/// Measures one bone effector's world path while the query's
/// clip plays over its world-time range (the foot-slide
/// measurement over a gait fixture). The sample's root offset
/// is folded in exactly once (see the module docs);
/// FK charges apply per sample under the context variant.
pub fn measure_bone_path(query: BonePathQuery<'_>) -> Result<BonePathReport, ClipError> {
    measure_path_inner(&query, None)
}

/// [`measure_bone_path`] under a shared SAI-048 context:
/// sampling and FK charge against the one budget and an abort
/// publishes no report.
pub fn measure_bone_path_with_context(
    query: BonePathQuery<'_>,
    ctx: &OperationContext,
) -> Result<BonePathReport, ClipError> {
    measure_path_inner(&query, Some(ctx))
}
