//! One recipe for an original evade, impact and settled fall
//! (SAI-169): anticipation, dodge, a moving orbit during a
//! frozen hold, an explicit balance-loss impact with a single
//! control transfer, and a settled final interval.
//!
//! The brief form is one call — [`EvadeFallIntent::brief`]
//! validated against [`crate::motion::evade_fall::evade_fall_descriptor`], then
//! [`crate::motion::evade_fall::direct_evade_fall`] — expanding to an editable plan: a
//! typed descriptor, a authored clip over the existing
//! humanoid rig identities (SAI-073/SAI-107 joint and part
//! names), a SAI-090 transition spec (directed anticipation
//! and dodge, dynamic fall after the impact), a SAI-060
//! catalog registration (rooftop environment, Lur, the
//! evade-and-fall action, the bullet-time camera) and one
//! explicit film root rehearsal document carrying the sealed
//! track, the 144-output / 96-world time mapping and the
//! SAI-149 authored orbit. No second physics engine is built:
//! ownership, handoff, bake, contact intervals (SAI-168),
//! orbits (SAI-149) and replay (SAI-107) are reused as-is.
//!
//! ## Solver ownership and honesty (AC4)
//!
//! Dynamic intervals resolve only through the optional
//! Rapier seam (SAI-088/090). [`crate::motion::evade_fall::resolve_evade_fall`] tries the
//! transition spec first; when the backend is not compiled in
//! it reports the missing capability (`backend_disabled`) and
//! permits the verified directed bake of the full clip as a
//! fallback explicitly labelled
//! [`EvadeFallSource::DirectedFallback`]. A directed track
//! header reads `source_kind: directed` and solver
//! `saiakera-clip-fk-v1`; it is never labelled a simulation,
//! and [`EvadeFallSource::is_simulation`] is the only way the
//! distinction is stated.
//!
//! The Rapier seam builds joint frames coincident at the
//! template pose (the impact pose here), so its revolute
//! angles are template-relative. This recipe normalizes the
//! limits at that one boundary (`solver_rig`, SAI-207):
//! shifting each authored bound by the template angle makes
//! the solver enforce the rig's own absolute limits, while
//! evaluation always reads the authored rest frame from the
//! retained [`EvadeFallPlan::rig`]. A failing
//! natural-body-motion check localizes its worst joint,
//! segment and penetration by name and sample.
//!
//! ## Declared tolerances first (AC2, AC8)
//!
//! [`EvadeFallTolerances`] is part of the descriptor and is
//! fixed before any evaluation runs: support gap, penetration,
//! segment error, pose step, settle speed/drift, camera step
//! and hand-visibility fraction. Evaluation
//! ([`crate::motion::evade_fall::evaluate_evade_fall`]) only measures against them. The
//! five guide constraints expand to interval checks with
//! explicit evidence scopes; perceived naturalness stays a
//! human review item and is never inferred from joint limits.
//! Visibility is measured with the existing per-instance
//! raster measure (`draw_with_instance`) over the hold, kept
//! separate from motion facts; a hand out of frame, a foot
//! gap and a failed final rest fail in independent controls.
//!
//! ## Consumer limits, stated (AC5, AC9)
//!
//! Replay is rigid-part pose mapping only: the same bone and
//! attachment ids, zero pivots and root motion resolve in the
//! native actor consumer (SAI-107 modules resolution).
//! Skinning is unsupported and stays explicit in the
//! descriptor and in [`ReplayVerification`]. Hand anchors are
//! read from a baked track by pure sampling — no physics is
//! started to answer them — and no planar cutout mapping is
//! declared: [`PlanarSupport::Absent`] is the honest answer
//! for planar-art consumers. This recipe builds no cutout rig.
//!
//! Units throughout: meters, radians, seconds, right-handed
//! Y-up, quaternions `[x, y, z, w]`.

use crate::cinematic_composition::{
    ActionDef, CameraRigDef, Catalog, CharacterDef, Composition, EnvironmentDef, compose,
};
use crate::film::{Interpolation as MappingInterpolation, ShotTimeMapping, TimeRate, TimeSegment};
use crate::geometry::Radian;
use crate::modules::transforms::Affine3;
use crate::modules::{Assembly, Camera, CameraMode, Road as SceneRoad};
use crate::motion::bake::{
    BakeError, BakeLimits, DirectedBakeRequest, MotionTrack, PhysicsBakeRequest, bake_directed,
};
use crate::motion::clip::{
    ClipDef, ClipId, Interpolation, Keyframe, LoopMode, RootMotionPolicy, RootPose,
};
use crate::motion::contact::{
    Collider, ContactClock, ContactExpectation, ContactFrame, ContactIntervalReport,
    check_contact_interval, ground_query,
};
use crate::motion::physics::{
    BodyProps, GroundDesc, MotionKind, PhysicsConfig, PhysicsSceneDesc, RigDesc,
};
use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig, RigWorld};
use crate::motion::transition::{
    IntervalSpec, ResidualReport, TransitionError, TransitionSpec, resolve_transition,
};
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

#[cfg(test)]
mod tests;

/// Recipe identifier of the descriptor and the plan.
pub const RECIPE_ID: &str = "evade-and-fall";
/// Film root / scene identifier this recipe binds.
pub const SCENE_ID: &str = "rooftop";
/// Environment recipe identifier on the composition path.
pub const ENVIRONMENT_ID: &str = "urban-rooftop";
/// Stable actor identity the track is bound to.
pub const ACTOR_ID: &str = "Lur";
/// Camera preset name of the brief form.
pub const CAMERA_ID: &str = "bullet-time";
/// Look preset name of the brief form.
pub const LOOK_ID: &str = "wet-night";
/// Default outfit preset: a rigid jacket part, never cloth.
pub const OUTFIT_LONG_JACKET: &str = "long-jacket";
/// Descriptor version; bumped when its meaning changes.
pub const DESCRIPTOR_VERSION: u32 = 1;
/// Montage rate of the fixture: 24 fps.
pub const FPS: u32 = 24;
/// Local (montage) outputs of the shot: 6 s at 24 fps.
pub const LOCAL_FRAMES: u32 = 144;
/// Distinct world instants the mapping reads: 96.
pub const WORLD_FRAMES: u32 = 96;
/// First local frame of the frozen hold (world stands at 36).
pub const HOLD_FROM: u32 = 36;
/// First local frame after the hold; still reads world 36.
pub const HOLD_UNTIL: u32 = 84;
/// World frame of maximum dodge, where the hold begins.
pub const DODGE_WORLD: u32 = 36;
/// World frame of the second impact / control transfer.
pub const IMPACT_WORLD: u32 = 48;
/// World frame by which the fall has settled.
pub const SETTLE_WORLD: u32 = 84;
/// Last world frame of the track.
pub const LAST_WORLD: u32 = 95;
/// Actor height the authored rig is built at, meters.
pub const ACTOR_HEIGHT_M: f32 = 1.82;
/// Rooftop platform size the environment recipe resolves to.
pub const ROOFTOP_SIZE_M: f32 = 30.0;
/// Hand anchor offset in the forearm bone frame, meters:
/// the wrist end of the fore part.
pub const HAND_ANCHOR_LOCAL: [f32; 3] = [0.0, -0.28, 0.0];
/// Skin deformation support: rigid parts only (explicit).
pub const SKIN_SUPPORT: &str = "unsupported_rigid_part_pose_mapping_only";
/// The intent names a term the descriptor does not declare.
pub const UNSUPPORTED_TERM: &str = "unsupported_evade_fall_term";
/// The intent asks for a setting this installation cannot
/// resolve to authored assets (size, height, impact window).
pub const UNSUPPORTED_SETTING: &str = "unsupported_evade_fall_setting";
/// The intent itself is malformed (duration, constraints).
pub const INVALID_INTENT: &str = "invalid_evade_fall_intent";
/// Replay refused: actor, rig or bake identity mismatch.
pub const REPLAY_MISMATCH: &str = "evade_fall_replay_mismatch";
/// Evaluation could not be built (computation failure other
/// than contact-interval verdicts, which are data).
pub const EVALUATION_FAILED: &str = "evade_fall_evaluation_failed";

/// Error with stable code, message and datum path — the shape
/// every sibling motion module uses.
#[derive(Debug, Clone)]
pub struct EvadeFallError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `intent.camera`.
    pub path: Option<String>,
}
impl EvadeFallError {
    /// Error at `path`.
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
impl fmt::Display for EvadeFallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for EvadeFallError {}
impl Serialize for EvadeFallError {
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
impl From<BakeError> for EvadeFallError {
    fn from(err: BakeError) -> Self {
        match err.path {
            Some(p) => Self::at(err.code, err.message, p),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<TransitionError> for EvadeFallError {
    fn from(err: TransitionError) -> Self {
        match err.path {
            Some(p) => Self::at(err.code, err.message, p),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::rig::RigError> for EvadeFallError {
    fn from(err: crate::motion::rig::RigError) -> Self {
        match err.path {
            Some(p) => Self::at(err.code, err.message, p),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::clip::ClipError> for EvadeFallError {
    fn from(err: crate::motion::clip::ClipError) -> Self {
        match err.path {
            Some(p) => Self::at(err.code, err.message, p),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::contact::ContactError> for EvadeFallError {
    fn from(err: crate::motion::contact::ContactError) -> Self {
        match err.path {
            Some(p) => Self::at(err.code, err.message, p),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::motion::ik::IkError> for EvadeFallError {
    fn from(err: crate::motion::ik::IkError) -> Self {
        match err.path {
            Some(p) => Self::at(err.code, err.message, p),
            None => Self::new(err.code, err.message),
        }
    }
}
impl From<crate::cinematic_composition::CompositionError> for EvadeFallError {
    fn from(err: crate::cinematic_composition::CompositionError) -> Self {
        Self::new(err.code, err.message)
    }
}

/// Measurable tolerances declared by the fixture BEFORE any
/// evaluation (AC2): every verdict in
/// [`crate::motion::evade_fall::evaluate_evade_fall`] compares a measurement against
/// exactly these numbers. Distances/penetration in meters,
/// speeds in m/s, angles in radians, fractions unitless.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallTolerances {
    /// Largest foot-to-ground gap admitted while grounded,
    /// meters (SAI-168 expectation tolerance).
    pub support_gap_m: f32,
    /// Largest ground penetration admitted for any body
    /// collider at any sample, meters.
    pub penetration_m: f32,
    /// Largest segment-length error admitted, meters (the
    /// SAI-089 physics cross-platform tolerance).
    pub segment_error_m: f32,
    /// Largest per-sample bone translation step admitted,
    /// meters at 24 fps (7.2 m/s at the declared bound).
    pub pose_step_m: f32,
    /// Largest admitted joint-limit excess, radians, when a
    /// revolute angle measured from stored affines is read
    /// against the rig's own limits.
    pub joint_limit_tolerance_rad: f32,
    /// Largest final-sample linear speed admitted in the
    /// settled interval, m/s.
    pub settle_speed_mps: f32,
    /// Largest pelvis height drift admitted across the last
    /// 12 world samples, meters.
    pub settle_drift_m: f32,
    /// Largest camera eye step between consecutive local
    /// outputs admitted for a continuous move, meters.
    pub camera_step_m: f32,
    /// Smallest visible fraction of each fore (hand) part
    /// admitted in every hold frame it is measured.
    pub hand_visible_fraction_min: f32,
    /// Largest striker-to-torso separation admitted at the
    /// impact beat, meters (second impact contact).
    pub impact_gap_m: f32,
}
impl Default for EvadeFallTolerances {
    fn default() -> Self {
        Self {
            support_gap_m: 0.02,
            penetration_m: 0.01,
            segment_error_m: 0.001,
            pose_step_m: 0.30,
            joint_limit_tolerance_rad: 0.01,
            settle_speed_mps: 0.10,
            settle_drift_m: 0.05,
            camera_step_m: 0.50,
            hand_visible_fraction_min: 0.25,
            impact_gap_m: 0.05,
        }
    }
}

/// One of the five named guide constraints, expanded to
/// interval checks by [`crate::motion::evade_fall::evaluate_evade_fall`] (AC8).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintId {
    /// No cut or axis reversal; position/orientation step
    /// bound over all 144 local outputs.
    ContinuousCamera,
    /// Joint limits, segment integrity, pose continuity,
    /// penetration and the single transfer — motion facts
    /// only; perceived naturalness is human review.
    NaturalBodyMotion,
    /// Both hand parts individually in every hold frame.
    VisibleHands,
    /// Both feet supported in world [0, 48).
    GroundedFeet,
    /// Body support, height and residual speed in world
    /// [84, 96); a return to standing fails.
    RemainGrounded,
}
impl ConstraintId {
    /// Published guide name of the constraint.
    pub fn name(self) -> &'static str {
        match self {
            Self::ContinuousCamera => "continuous-camera",
            Self::NaturalBodyMotion => "natural-body-motion",
            Self::VisibleHands => "visible-hands",
            Self::GroundedFeet => "grounded-feet",
            Self::RemainGrounded => "remain-grounded",
        }
    }
    /// The five names, in guide order.
    pub fn all() -> [Self; 5] {
        [
            Self::ContinuousCamera,
            Self::NaturalBodyMotion,
            Self::VisibleHands,
            Self::GroundedFeet,
            Self::RemainGrounded,
        ]
    }
    /// Parses a published guide name.
    pub fn parse(name: &str) -> Option<Self> {
        Self::all().into_iter().find(|c| c.name() == name)
    }
}

/// The authored orbit of the hold window (SAI-149 form).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallOrbit {
    /// First local frame of the orbit window.
    pub from: u32,
    /// First local frame after the window (endpoints held
    /// outside it).
    pub until: u32,
    /// Signed angular span, degrees, reached through the
    /// declared direction (180 here, never a hidden arc).
    pub yaw_deg: f32,
    /// Horizontal radius from the anchor, meters.
    pub radius_m: f32,
    /// Eye height above the anchor plane, meters.
    pub height_m: f32,
    /// Published easing name (`smooth` = SAI-149 smoothstep).
    pub easing: &'static str,
}

/// One named beat of the world timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallBeat {
    /// Beat name (`anticipation`, `dodge`, `hold`, `impact`,
    /// `settle`, `rest`).
    pub name: &'static str,
    /// World frame of the beat.
    pub world: u32,
}

/// Capability declarations of the recipe: what is supported,
/// what is explicitly absent. Absence is data, never a
/// silent fallback (AC4, AC5, AC9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallCapabilities {
    /// Skin deformation support string ([`SKIN_SUPPORT`]).
    pub skin_deformation: &'static str,
    /// Whether any cloth simulation is implied (never).
    pub cloth_simulation: bool,
    /// Whether a planar cutout rig is built (never here).
    pub planar_cutout_rig: bool,
    /// Planar anchor mapping support (`absent`).
    pub planar_mapping: &'static str,
    /// Optional dynamic solver feature name.
    pub dynamic_solver_feature: &'static str,
}

/// The one public typed recipe descriptor (AC1): versioned,
/// serializable, mirrored by the TypeScript SDK
/// (`EVADE_FALL_DESCRIPTOR`) and cross-checked against it.
/// One descriptor serves the Rust library, the example
/// binary and the TS planning form; registration in the
/// discovery catalog is SAI-156's parallel surface and is
/// deliberately not duplicated here.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallDescriptor {
    /// Descriptor version ([`DESCRIPTOR_VERSION`]).
    pub version: u32,
    /// Recipe identifier ([`RECIPE_ID`]).
    pub recipe: &'static str,
    /// The one explicit film root / scene ([`SCENE_ID`]).
    pub root: &'static str,
    /// Scene identifier of the brief form.
    pub scene: &'static str,
    /// Environment recipe on the composition path.
    pub environment: &'static str,
    /// Actor identity the track binds to.
    pub actor: &'static str,
    /// Action identifier (the recipe itself).
    pub action: &'static str,
    /// Camera preset name.
    pub camera: &'static str,
    /// Look preset name.
    pub look: &'static str,
    /// Admitted outfit presets (rigid parts, no cloth sim).
    pub outfit_presets: Vec<&'static str>,
    /// Montage rate, frames per second.
    pub fps: u32,
    /// Local outputs per shot.
    pub local_frames: u32,
    /// Distinct world instants read.
    pub world_frames: u32,
    /// Hold window on the local clock {from, until}.
    pub hold: EvadeFallHold,
    /// Named beats of the world timeline.
    pub beats: Vec<EvadeFallBeat>,
    /// Authored orbit ruling the camera during the hold.
    pub orbit: EvadeFallOrbit,
    /// The five guide constraint names.
    pub constraints: Vec<&'static str>,
    /// Tolerances declared before evaluation.
    pub tolerances: EvadeFallTolerances,
    /// Rig bone identifiers in declaration order.
    pub rig_bones: Vec<&'static str>,
    /// Rig joint identifiers in declaration order.
    pub rig_joints: Vec<&'static str>,
    /// Semantic hand anchors: bone driving each anchor.
    pub hand_anchors: BTreeMap<&'static str, &'static str>,
    /// Actor height the rig is authored at, meters.
    pub actor_height_m: f32,
    /// Rooftop size the environment resolves to, meters.
    pub rooftop_size_m: f32,
    /// Capability declarations.
    pub capabilities: EvadeFallCapabilities,
}

/// Hold window declaration `{from, until}` on the local clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallHold {
    /// First held local frame.
    pub from: u32,
    /// First local frame after the hold.
    pub until: u32,
}

/// The installed evade-and-fall descriptor.
pub fn evade_fall_descriptor() -> EvadeFallDescriptor {
    let mut hand_anchors = BTreeMap::new();
    hand_anchors.insert("leftHand", "fore-l");
    hand_anchors.insert("rightHand", "fore-r");
    EvadeFallDescriptor {
        version: DESCRIPTOR_VERSION,
        recipe: RECIPE_ID,
        root: SCENE_ID,
        scene: SCENE_ID,
        environment: ENVIRONMENT_ID,
        actor: ACTOR_ID,
        action: RECIPE_ID,
        camera: CAMERA_ID,
        look: LOOK_ID,
        outfit_presets: vec![OUTFIT_LONG_JACKET, "none"],
        fps: FPS,
        local_frames: LOCAL_FRAMES,
        world_frames: WORLD_FRAMES,
        hold: EvadeFallHold {
            from: HOLD_FROM,
            until: HOLD_UNTIL,
        },
        beats: vec![
            EvadeFallBeat {
                name: "anticipation",
                world: 0,
            },
            EvadeFallBeat {
                name: "dodge",
                world: DODGE_WORLD,
            },
            EvadeFallBeat {
                name: "hold",
                world: DODGE_WORLD,
            },
            EvadeFallBeat {
                name: "impact",
                world: IMPACT_WORLD,
            },
            EvadeFallBeat {
                name: "settle",
                world: SETTLE_WORLD,
            },
            EvadeFallBeat {
                name: "rest",
                world: LAST_WORLD,
            },
        ],
        orbit: EvadeFallOrbit {
            from: HOLD_FROM,
            until: HOLD_UNTIL,
            yaw_deg: 180.0,
            radius_m: 4.0,
            height_m: 1.3,
            easing: "smooth",
        },
        constraints: ConstraintId::all().iter().map(|c| c.name()).collect(),
        tolerances: EvadeFallTolerances::default(),
        rig_bones: vec![
            "pelvis", "torso", "thigh-l", "shin-l", "foot-l", "thigh-r", "shin-r", "foot-r",
            "upper-l", "fore-l", "upper-r", "fore-r",
        ],
        rig_joints: vec![
            "waist",
            "hip-l",
            "knee-l",
            "ankle-l",
            "hip-r",
            "knee-r",
            "ankle-r",
            "shoulder-l",
            "elbow-l",
            "shoulder-r",
            "elbow-r",
        ],
        hand_anchors,
        actor_height_m: ACTOR_HEIGHT_M,
        rooftop_size_m: ROOFTOP_SIZE_M,
        capabilities: EvadeFallCapabilities {
            skin_deformation: SKIN_SUPPORT,
            cloth_simulation: false,
            planar_cutout_rig: false,
            planar_mapping: "absent",
            dynamic_solver_feature: "rapier-backend",
        },
    }
}

/// The brief SDK form (AC1): one typed call naming scene,
/// actor, action, camera, look, duration and constraints,
/// plus the editable recipe parameters. Every term is
/// validated against [`crate::motion::evade_fall::evade_fall_descriptor`] before
/// anything is built; unknown terms fail with the permitted
/// choices at the datum.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallIntent {
    /// Scene identifier (`rooftop`).
    pub scene: String,
    /// Actor identity (`Lur`).
    pub actor: String,
    /// Action identifier (`evade-and-fall`).
    pub action: String,
    /// Camera preset (`bullet-time`).
    pub camera: String,
    /// Look preset (`wet-night`).
    pub look: String,
    /// Shot duration in seconds (the fixture is 6 s).
    pub duration_seconds: f32,
    /// Guide constraint names to enforce (subset of five).
    pub constraints: Vec<String>,
    /// Actor height in meters (rig scales uniformly).
    pub actor_height_m: f32,
    /// Outfit preset identifier (rigid part, no cloth sim).
    pub outfit: String,
    /// World frame of the second impact / transfer.
    pub impact_world_frame: u32,
    /// Rooftop platform size in meters (30 authored).
    pub rooftop_size_m: f32,
    /// Author skyline blocks beyond the parapet.
    pub skyline: bool,
    /// Author antennae on the skyline blocks.
    pub antennas: bool,
    /// Author parapet/railings around the platform edge.
    pub railings: bool,
}
impl EvadeFallIntent {
    /// The brief form of the guide, verbatim: rooftop, Lur,
    /// evade-and-fall, bullet-time, wet-night, 6 s, all five
    /// constraints, 1.82 m, long-jacket, impact at world 48.
    pub fn brief() -> Self {
        Self {
            scene: SCENE_ID.into(),
            actor: ACTOR_ID.into(),
            action: RECIPE_ID.into(),
            camera: CAMERA_ID.into(),
            look: LOOK_ID.into(),
            duration_seconds: 6.0,
            constraints: ConstraintId::all()
                .iter()
                .map(|c| c.name().to_string())
                .collect(),
            actor_height_m: ACTOR_HEIGHT_M,
            outfit: OUTFIT_LONG_JACKET.into(),
            impact_world_frame: IMPACT_WORLD,
            rooftop_size_m: ROOFTOP_SIZE_M,
            skyline: true,
            antennas: true,
            railings: true,
        }
    }
    fn term(
        field: &'static str,
        value: &str,
        allowed: &str,
        what: &str,
    ) -> Result<(), EvadeFallError> {
        if value == allowed {
            return Ok(());
        }
        Err(EvadeFallError::at(
            UNSUPPORTED_TERM,
            format!("unknown {what} \"{value}\"; permitted choices: {allowed}"),
            format!("intent.{field}"),
        ))
    }
    /// Validates every term against the descriptor. Unknown
    /// scene/actor/action/camera/look/outfit/constraint terms
    /// name their permitted choices; unsupported settings
    /// (duration other than the 6 s fixture, a rooftop size
    /// other than the authored 30 m, an impact outside the
    /// authored {44, 48, 52}, a height outside the rig's
    /// uniform-scale range) fail precisely instead of being
    /// silently approximated.
    pub fn validate(&self, descriptor: &EvadeFallDescriptor) -> Result<(), EvadeFallError> {
        Self::term("scene", &self.scene, descriptor.scene, "scene")?;
        Self::term("actor", &self.actor, descriptor.actor, "actor")?;
        Self::term("action", &self.action, descriptor.action, "action")?;
        Self::term("camera", &self.camera, descriptor.camera, "camera")?;
        Self::term("look", &self.look, descriptor.look, "look")?;
        if !descriptor.outfit_presets.iter().any(|o| *o == self.outfit) {
            return Err(EvadeFallError::at(
                UNSUPPORTED_TERM,
                format!(
                    "unknown outfit \"{}\"; permitted choices: {}",
                    self.outfit,
                    descriptor.outfit_presets.join(", ")
                ),
                "intent.outfit",
            ));
        }
        for name in &self.constraints {
            if ConstraintId::parse(name).is_none() {
                let allowed: Vec<&str> = ConstraintId::all().iter().map(|c| c.name()).collect();
                return Err(EvadeFallError::at(
                    UNSUPPORTED_TERM,
                    format!(
                        "unknown constraint \"{name}\"; permitted choices: {}",
                        allowed.join(", ")
                    ),
                    "intent.constraints",
                ));
            }
        }
        if self.constraints.is_empty() {
            return Err(EvadeFallError::at(
                INVALID_INTENT,
                "the intent must declare at least one constraint",
                "intent.constraints",
            ));
        }
        if (self.duration_seconds - 6.0).abs() > 1e-6 {
            return Err(EvadeFallError::at(
                UNSUPPORTED_SETTING,
                format!(
                    "duration {} s is not the authored 6 s fixture at 24 fps (144 outputs)",
                    self.duration_seconds
                ),
                "intent.duration_seconds",
            ));
        }
        if (self.rooftop_size_m - ROOFTOP_SIZE_M).abs() > 1e-6 {
            return Err(EvadeFallError::at(
                UNSUPPORTED_SETTING,
                format!(
                    "rooftop size {} m has no authored asset; the supported setting is {} m",
                    self.rooftop_size_m, ROOFTOP_SIZE_M
                ),
                "intent.rooftop_size_m",
            ));
        }
        if !self.actor_height_m.is_finite() || !(1.2..=2.2).contains(&self.actor_height_m) {
            return Err(EvadeFallError::at(
                UNSUPPORTED_SETTING,
                format!(
                    "actor height {} m is outside the rig's uniform-scale range [1.2, 2.2] m (authored at {})",
                    self.actor_height_m, ACTOR_HEIGHT_M
                ),
                "intent.actor_height_m",
            ));
        }
        if ![44, 48, 52].contains(&self.impact_world_frame) {
            return Err(EvadeFallError::at(
                UNSUPPORTED_SETTING,
                format!(
                    "impact world frame {} is not authored; permitted choices: 44, 48, 52",
                    self.impact_world_frame
                ),
                "intent.impact_world_frame",
            ));
        }
        Ok(())
    }
}

/// An expanded, editable evade-and-fall plan: descriptor,
/// validated intent, the authored rig at the requested
/// height and the scale every authored number was built
/// with. Clips, bake requests, the transition spec, the
/// catalog registration and the film root are derived from
/// the plan by the methods below — no second declaration.
#[derive(Clone, Debug)]
pub struct EvadeFallPlan {
    /// The installed descriptor, echoed verbatim.
    pub descriptor: EvadeFallDescriptor,
    /// The validated brief intent.
    pub intent: EvadeFallIntent,
    /// Caller source revision (provenance stamp on tracks).
    pub source_revision: String,
    /// Lur rig at `intent.actor_height_m` (uniform scale).
    pub rig: Rig,
    /// Uniform scale over the authored 1.82 m rig.
    pub scale: f32,
}

/// Builds the brief plan, validating the intent against the
/// descriptor first. The brief call in Rust:
/// `direct_evade_fall(EvadeFallIntent::brief(), "rev")?`.
pub fn direct_evade_fall(
    intent: EvadeFallIntent,
    source_revision: impl Into<String>,
) -> Result<EvadeFallPlan, EvadeFallError> {
    let descriptor = evade_fall_descriptor();
    intent.validate(&descriptor)?;
    let scale = intent.actor_height_m / ACTOR_HEIGHT_M;
    let rig = lur_rig(scale, &intent.outfit);
    Ok(EvadeFallPlan {
        descriptor,
        intent,
        source_revision: source_revision.into(),
        rig,
        scale,
    })
}

fn m3(v: [f32; 3]) -> [Meter; 3] {
    [Meter(v[0]), Meter(v[1]), Meter(v[2])]
}
fn scaled(v: [f32; 3], s: f32) -> [Meter; 3] {
    m3([v[0] * s, v[1] * s, v[2] * s])
}

/// Lur's rig: the existing humanoid bone/joint identities
/// (SAI-073/SAI-107) authored at 1.82 m — feet bottoms rest
/// exactly on y=0, the head sphere tops at 1.82 m — scaled
/// uniformly to the requested height. The jacket shortcut
/// name is a rigid attachment on the torso when the outfit
/// preset declares one; it carries no cloth simulation.
pub fn lur_rig(scale: f32, outfit: &str) -> Rig {
    let bone = |id: &str, parent: Option<&str>, rest: [f32; 3]| {
        Bone::new(
            id,
            format!("lur-{id}"),
            parent.map(BoneId::new),
            scaled(rest, scale),
        )
    };
    let revolute_x = |id: &str, parent: &str, child: &str, lim: f32| Joint {
        id: JointId::new(id),
        parent_bone: BoneId::new(parent),
        child_bone: BoneId::new(child),
        kind: JointKind::Revolute {
            axis: [1.0, 0.0, 0.0],
            min: Radian(-lim),
            max: Radian(lim),
        },
    };
    let spherical = |id: &str, parent: &str, child: &str| Joint {
        id: JointId::new(id),
        parent_bone: BoneId::new(parent),
        child_bone: BoneId::new(child),
        kind: JointKind::Spherical {
            twist_axis: [0.0, 1.0, 0.0],
            swing_max: Radian(std::f32::consts::PI),
            twist_min: Radian(-std::f32::consts::PI),
            twist_max: Radian(std::f32::consts::PI),
        },
    };
    let mut attachments = Vec::new();
    if outfit == OUTFIT_LONG_JACKET {
        attachments.push(crate::motion::rig::Attachment::new(
            "jacket",
            "torso",
            "lur-jacket",
            scaled([0.0, 0.02, 0.0], scale),
        ));
    }
    Rig {
        bones: vec![
            bone("pelvis", None, [0.0, 0.97, 0.0]),
            bone("torso", Some("pelvis"), [0.0, 0.32, 0.0]),
            bone("thigh-l", Some("pelvis"), [-0.10, -0.05, 0.0]),
            bone("shin-l", Some("thigh-l"), [0.0, -0.46, 0.0]),
            bone("foot-l", Some("shin-l"), [0.0, -0.40, 0.0]),
            bone("thigh-r", Some("pelvis"), [0.10, -0.05, 0.0]),
            bone("shin-r", Some("thigh-r"), [0.0, -0.46, 0.0]),
            bone("foot-r", Some("shin-r"), [0.0, -0.40, 0.0]),
            bone("upper-l", Some("torso"), [-0.24, 0.24, 0.0]),
            bone("fore-l", Some("upper-l"), [0.0, -0.30, 0.0]),
            bone("upper-r", Some("torso"), [0.24, 0.24, 0.0]),
            bone("fore-r", Some("upper-r"), [0.0, -0.30, 0.0]),
        ],
        joints: vec![
            revolute_x("waist", "pelvis", "torso", std::f32::consts::FRAC_PI_2),
            spherical("hip-l", "pelvis", "thigh-l"),
            revolute_x("knee-l", "thigh-l", "shin-l", 2.617_993_9),
            revolute_x("ankle-l", "shin-l", "foot-l", 2.617_993_9),
            spherical("hip-r", "pelvis", "thigh-r"),
            revolute_x("knee-r", "thigh-r", "shin-r", 2.617_993_9),
            revolute_x("ankle-r", "shin-r", "foot-r", 2.617_993_9),
            spherical("shoulder-l", "torso", "upper-l"),
            revolute_x("elbow-l", "upper-l", "fore-l", 2.617_993_9),
            spherical("shoulder-r", "torso", "upper-r"),
            revolute_x("elbow-r", "upper-r", "fore-r", 2.617_993_9),
        ],
        attachments,
    }
}

/// One authored instance row of the Lur fixture:
/// (id, form, rest position, size-or-radius, parent, part).
/// Bone host positions equal the bone rest translations the
/// rig declares, so the rig validates against the assembly
/// it drives (SAI-085 cross-check).
fn lur_instance_rows(scale: f32) -> Vec<Value> {
    let row =
        |id: &str, form: &str, pos: [f32; 3], dims: [f32; 3], parent: Option<&str>, part: &str| {
            let mut v = json!({
                "id": id, "form": form,
                "position": [pos[0] * scale, pos[1] * scale, pos[2] * scale],
                "actor": ACTOR_ID, "part": part,
            });
            if form == "box" {
                v["size"] = json!([dims[0] * scale, dims[1] * scale, dims[2] * scale]);
            } else {
                v["radius"] = json!(dims[0] * scale);
            }
            if let Some(p) = parent {
                v["parent"] = json!(p);
            }
            v
        };
    vec![
        row(
            "lur-pelvis",
            "box",
            [0.0, 0.97, 0.0],
            [0.32, 0.22, 0.20],
            None,
            "pelvis",
        ),
        row(
            "lur-torso",
            "box",
            [0.0, 0.32, 0.0],
            [0.36, 0.54, 0.22],
            Some("lur-pelvis"),
            "torso",
        ),
        row(
            "lur-thigh-l",
            "box",
            [-0.10, -0.05, 0.0],
            [0.14, 0.48, 0.16],
            Some("lur-pelvis"),
            "thigh-l",
        ),
        row(
            "lur-shin-l",
            "box",
            [0.0, -0.46, 0.0],
            [0.11, 0.46, 0.12],
            Some("lur-thigh-l"),
            "shin-l",
        ),
        row(
            "lur-foot-l",
            "box",
            [0.0, -0.40, 0.0],
            [0.11, 0.12, 0.27],
            Some("lur-shin-l"),
            "foot-l",
        ),
        row(
            "lur-thigh-r",
            "box",
            [0.10, -0.05, 0.0],
            [0.14, 0.48, 0.16],
            Some("lur-pelvis"),
            "thigh-r",
        ),
        row(
            "lur-shin-r",
            "box",
            [0.0, -0.46, 0.0],
            [0.11, 0.46, 0.12],
            Some("lur-thigh-r"),
            "shin-r",
        ),
        row(
            "lur-foot-r",
            "box",
            [0.0, -0.40, 0.0],
            [0.11, 0.12, 0.27],
            Some("lur-shin-r"),
            "foot-r",
        ),
        row(
            "lur-upper-l",
            "box",
            [-0.24, 0.24, 0.0],
            [0.10, 0.36, 0.11],
            Some("lur-torso"),
            "upper-l",
        ),
        row(
            "lur-fore-l",
            "box",
            [0.0, -0.30, 0.0],
            [0.09, 0.56, 0.10],
            Some("lur-upper-l"),
            "fore-l",
        ),
        row(
            "lur-upper-r",
            "box",
            [0.24, 0.24, 0.0],
            [0.10, 0.36, 0.11],
            Some("lur-torso"),
            "upper-r",
        ),
        row(
            "lur-fore-r",
            "box",
            [0.0, -0.30, 0.0],
            [0.09, 0.56, 0.10],
            Some("lur-upper-r"),
            "fore-r",
        ),
        row(
            "lur-head",
            "sphere",
            [0.0, 0.41, 0.0],
            [0.12, 0.0, 0.0],
            Some("lur-torso"),
            "head",
        ),
    ]
}

/// Authored key table (unscaled meters/degrees, world
/// frames at 24 fps). Legs are never keyed directly: the
/// builder plants both feet with an exact sagittal two-link
/// solve at every key, so support contact is authored, not
/// hoped for. Foot targets sit in the hip planes (x = ±0.10 m
/// scaled); the fall keys walk the targets forward/down as
/// the body crumples.
struct KeySpec {
    frame: u32,
    dy: f32,
    dz: f32,
    foot_y: f32,
    foot_z: f32,
    waist_deg: f32,
    /// [flex_l, abduct_l, elbow_l, flex_r, abduct_r, elbow_r]
    /// degrees; flex forward is negative about X, abduct is a
    /// magnitude applied outward by side, elbow negative bends
    /// the forearm forward.
    arms: [f32; 6],
}

fn key_specs(impact: u32) -> Vec<KeySpec> {
    let struck = [55.0, 30.0, -10.0, 70.0, 15.0, -25.0];
    let mut keys = vec![
        KeySpec {
            frame: 0,
            dy: -0.015,
            dz: 0.0,
            foot_y: 0.075,
            foot_z: 0.02,
            waist_deg: 6.0,
            arms: [-18.0, 12.0, -30.0, -18.0, 12.0, -30.0],
        },
        KeySpec {
            frame: 12,
            dy: -0.06,
            dz: 0.02,
            foot_y: 0.075,
            foot_z: 0.02,
            waist_deg: 14.0,
            arms: [25.0, 10.0, -12.0, 25.0, 10.0, -12.0],
        },
        KeySpec {
            frame: 24,
            dy: -0.13,
            dz: -0.06,
            foot_y: 0.075,
            foot_z: 0.02,
            waist_deg: 28.0,
            arms: [120.0, 20.0, -40.0, -35.0, 30.0, -45.0],
        },
        KeySpec {
            frame: DODGE_WORLD,
            dy: -0.19,
            dz: -0.12,
            foot_y: 0.075,
            foot_z: 0.02,
            waist_deg: 42.0,
            arms: [168.0, 20.0, -25.0, -55.0, 40.0, -50.0],
        },
    ];
    keys.push(KeySpec {
        frame: if impact >= 48 { 42 } else { 38 },
        dy: -0.06,
        dz: -0.03,
        foot_y: 0.075,
        foot_z: 0.02,
        waist_deg: 8.0,
        arms: struck,
    });
    keys.push(KeySpec {
        frame: impact - 4,
        dy: -0.04,
        dz: -0.04,
        foot_y: 0.075,
        foot_z: 0.0,
        waist_deg: -5.0,
        arms: struck,
    });
    keys.push(KeySpec {
        frame: impact,
        dy: -0.04,
        dz: -0.04,
        foot_y: 0.075,
        foot_z: 0.0,
        waist_deg: -5.0,
        arms: struck,
    });
    keys
}

fn fall_key_specs() -> Vec<KeySpec> {
    vec![
        KeySpec {
            frame: 60,
            dy: -0.42,
            dz: -0.20,
            foot_y: 0.15,
            foot_z: 0.16,
            waist_deg: -25.0,
            arms: [10.0, 40.0, -20.0, -30.0, 30.0, -60.0],
        },
        KeySpec {
            frame: 72,
            dy: -0.60,
            dz: -0.28,
            foot_y: 0.12,
            foot_z: 0.26,
            waist_deg: -55.0,
            arms: [-5.0, 45.0, -25.0, -15.0, 40.0, -40.0],
        },
        KeySpec {
            frame: SETTLE_WORLD,
            dy: -0.68,
            dz: -0.32,
            foot_y: 0.065,
            foot_z: 0.32,
            waist_deg: -78.0,
            arms: [15.0, 50.0, -35.0, 5.0, 45.0, -30.0],
        },
        KeySpec {
            frame: LAST_WORLD,
            dy: -0.68,
            dz: -0.32,
            foot_y: 0.065,
            foot_z: 0.32,
            waist_deg: -78.0,
            arms: [15.0, 50.0, -35.0, 5.0, 45.0, -30.0],
        },
    ]
}

fn shoulder_quat(flex_deg: f32, abduct_deg: f32, side_sign: f32) -> [f32; 4] {
    let flex = Quat::from_axis_angle(Vec3::X, flex_deg.to_radians());
    let abd = Quat::from_axis_angle(Vec3::Z, side_sign * abduct_deg.to_radians());
    let q = abd * flex;
    [q.x, q.y, q.z, q.w]
}

/// Builds the pose and root placement of one key: waist and
/// arms authored, legs solved exactly in the sagittal plane
/// onto planted foot targets (root yaw is fixed at zero for
/// this clip, so no twist enters the leg frames).
fn build_key(_rig: &Rig, scale: f32, spec: &KeySpec) -> Result<(Pose, RootPose), EvadeFallError> {
    let mut base = Pose::rest()
        .with_angle("waist", Radian(spec.waist_deg.to_radians()))
        .with_rotation(
            "shoulder-l",
            shoulder_quat(spec.arms[0], spec.arms[1], -1.0),
        )
        .with_angle("elbow-l", Radian(spec.arms[2].to_radians()))
        .with_rotation("shoulder-r", shoulder_quat(spec.arms[3], spec.arms[4], 1.0))
        .with_angle("elbow-r", Radian(spec.arms[5].to_radians()));
    // Legs: exact planar two-link solve in the sagittal
    // (Y-Z) plane — the clip root yaw is fixed at zero, so
    // the pelvis frame never twists and both feet stay in
    // their hip planes. Hip pitch from the law of cosines
    // (knee forward branch), knee flexion positive about X,
    // ankle counter-rotated so the foot part rests flat.
    let leg = |side_sign: f32| -> Result<(f32, f32, f32), EvadeFallError> {
        let hip = Vec3::new(
            side_sign * 0.10 * scale,
            (0.97 + spec.dy - 0.05) * scale,
            spec.dz * scale,
        );
        let foot = Vec3::new(
            side_sign * 0.10 * scale,
            spec.foot_y * scale,
            spec.foot_z * scale,
        );
        let d = foot - hip;
        let (l1, l2) = (0.46 * scale, 0.40 * scale);
        let dist = (d.y * d.y + d.z * d.z).sqrt();
        if dist > l1 + l2 - 1e-4 || dist < (l1 - l2).abs() + 1e-4 {
            return Err(EvadeFallError::new(
                EVALUATION_FAILED,
                format!(
                    "planted foot unreachable at world frame {} (reach {:.3} m of {:.3} m)",
                    spec.frame,
                    dist,
                    l1 + l2
                ),
            ));
        }
        let alpha = (-d.z).atan2(-d.y);
        let beta = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist))
            .clamp(-1.0, 1.0)
            .acos();
        let theta1 = alpha - beta;
        let theta2 = ((dist * dist - l1 * l1 - l2 * l2) / (2.0 * l1 * l2))
            .clamp(-1.0, 1.0)
            .acos();
        Ok((theta1, theta2, -(theta1 + theta2)))
    };
    for (side, sign) in [("l", -1.0f32), ("r", 1.0f32)] {
        let (hip_pitch, knee, ankle) = leg(sign)?;
        let q = Quat::from_axis_angle(Vec3::X, hip_pitch);
        base = base
            .with_rotation(format!("hip-{side}"), [q.x, q.y, q.z, q.w])
            .with_angle(format!("knee-{side}"), Radian(knee))
            .with_angle(format!("ankle-{side}"), Radian(ankle));
    }
    let root = RootPose {
        translation: m3([0.0, spec.dy * scale, spec.dz * scale]),
        yaw: Radian::ZERO,
    };
    Ok((base, root))
}

fn build_clip(
    plan: &EvadeFallPlan,
    specs: &[KeySpec],
    id: &str,
    duration: f32,
) -> Result<ClipDef, EvadeFallError> {
    let mut keyframes = Vec::with_capacity(specs.len());
    for spec in specs {
        let (pose, root) = build_key(&plan.rig, plan.scale, spec)?;
        keyframes.push(
            Keyframe::new(spec.frame as f32 / FPS as f32, pose)
                .with_root(root)
                .with_interpolation(Interpolation::Smoothstep),
        );
    }
    let clip = ClipDef::new(
        ClipId::new(id),
        duration,
        LoopMode::Once,
        RootMotionPolicy::ClipOwned,
        keyframes,
    );
    clip.validate()?;
    clip.validate_against(&plan.rig)?;
    Ok(clip)
}

impl EvadeFallPlan {
    /// Sample timestep of every bake of this recipe: 1/24 s.
    pub fn dt_secs(&self) -> f32 {
        1.0 / FPS as f32
    }

    /// The full directed clip (anticipation to settled rest,
    /// world 0..95). This is the standard-action document
    /// `standard/actions/evade-and-fall.json` carries.
    pub fn directed_clip(&self) -> Result<ClipDef, EvadeFallError> {
        let mut specs = key_specs(self.intent.impact_world_frame);
        specs.extend(fall_key_specs());
        build_clip(self, &specs, RECIPE_ID, LAST_WORLD as f32 / FPS as f32)
    }

    /// The kinematic interval clip: anticipation and dodge
    /// through the held impact pose (world 0..impact). The
    /// identical keys at impact-4 and impact make the
    /// boundary velocity zero, so the SAI-090 handoff
    /// transfers pose and velocity exactly, once.
    pub fn kinematic_clip(&self) -> Result<ClipDef, EvadeFallError> {
        let specs = key_specs(self.intent.impact_world_frame);
        build_clip(
            self,
            &specs,
            "evade-and-fall-kinematic",
            self.intent.impact_world_frame as f32 / FPS as f32,
        )
    }

    /// Directed bake request of the full clip (95 steps).
    pub fn directed_request(&self) -> Result<DirectedBakeRequest, EvadeFallError> {
        Ok(DirectedBakeRequest::new(
            self.source_revision.clone(),
            self.rig.clone(),
            self.directed_clip()?,
            self.dt_secs(),
            LAST_WORLD as u64,
        ))
    }

    /// Root placement of the impact pose (clip root composed
    /// over the pelvis rest), for the dynamic template.
    fn impact_root(&self) -> Affine3 {
        Affine3 {
            linear: Mat3::IDENTITY,
            translation: Vec3::new(0.0, -0.04 * self.scale, -0.04 * self.scale),
        }
    }
}

/// Signed angle of `child` relative to `parent` about `axis`,
/// radians: the one angle-reading frame of this recipe (the
/// rig rest frame — identity at the rest pose). The evaluator
/// ([`sample_joint_readings`]) and the solver-rig normalization
/// ([`solver_rig`]) both read angles through this function, so
/// constraints and evaluation can never drift apart in frame.
fn relative_signed_angle(parent: Mat3, child: Mat3, axis: [f32; 3]) -> f32 {
    let qp = Quat::from_mat3(&parent).normalize();
    let qc = Quat::from_mat3(&child).normalize();
    let mut rel = qp.conjugate() * qc;
    if rel.w < 0.0 {
        rel = -rel;
    }
    let a = Vec3::from_array(axis).normalize();
    2.0 * (rel.xyz().dot(a)).atan2(rel.w)
}

/// Revolute limits re-expressed in the template frame
/// (SAI-207): the Rapier seam builds joint frames coincident
/// at the template pose, so its AngX angle is measured from
/// the template (`angle - template`), with the same sign as
/// [`relative_signed_angle`] (pinned by a deterministic hinge:
/// template -80 deg, authored max +10 deg, swing pins at
/// -70 deg). Subtracting the template angle therefore makes
/// the solver enforce the rig's own absolute `[min, max]`.
/// Bounds clamp to `[-pi, pi]`, the rig's validated range;
/// clamping only narrows the solver range, so the absolute
/// angle the solver can reach stays inside `[min, max]`.
fn template_relative_limits(min_rad: f32, max_rad: f32, template_rad: f32) -> (f32, f32) {
    let pi = std::f32::consts::PI;
    (
        (min_rad - template_rad).clamp(-pi, pi),
        (max_rad - template_rad).clamp(-pi, pi),
    )
}

/// The rig handed to the physics seam: authored bones and
/// spherical joints unchanged, revolute limits normalized to
/// the template frame by [`template_relative_limits`] at the
/// recipe-to-physics boundary (the one normalization boundary,
/// SAI-207 AC1). The authored rig stays in
/// [`EvadeFallPlan::rig`] untouched — evaluation, replay and
/// the directed clip all keep reading the authored version;
/// only the solver's enforcement frame changes. FK placement
/// is unaffected for this fixture: every template angle lies
/// inside its normalized range, so the solver rig places the
/// bodies exactly where the authored rig does (pinned in
/// `tests.rs`).
fn solver_rig(rig: &Rig, template: &RigWorld) -> Rig {
    let mut solver = rig.clone();
    for joint in &mut solver.joints {
        if let JointKind::Revolute { axis, min, max } = &mut joint.kind {
            let parent = template.bone(joint.parent_bone.as_str()).expect("FK covers");
            let child = template.bone(joint.child_bone.as_str()).expect("FK covers");
            let template_angle =
                relative_signed_angle(parent.world.linear, child.world.linear, *axis);
            let (lo, hi) = template_relative_limits(min.0, max.0, template_angle);
            *min = Radian(lo);
            *max = Radian(hi);
        }
    }
    solver
}

impl EvadeFallPlan {
    /// The SAI-090 transition spec: kinematic anticipation/
    /// dodge, one exactly-once handoff at the impact, then a
    /// dynamic fall-and-settle interval on the rooftop slab.
    /// Sphere colliders ride the bones at the impact pose
    /// (a capsule trunk plus head sphere bound the spine);
    /// friction is raised and restitution zeroed so the fall
    /// settles instead of skating. The dynamic interval runs
    /// on the `solver_rig` (revolute limits normalized to
    /// the template frame, SAI-207); the authored rig in
    /// [`Self::rig`] is retained unchanged for evaluation,
    /// replay and the directed clip.
    pub fn transition_spec(&self) -> Result<TransitionSpec, EvadeFallError> {
        let impact = self.intent.impact_world_frame;
        let rest = LAST_WORLD - impact;
        let kin = DirectedBakeRequest::new(
            self.source_revision.clone(),
            self.rig.clone(),
            self.kinematic_clip()?,
            self.dt_secs(),
            impact as u64,
        );
        let impact_pose = {
            let specs = key_specs(impact);
            build_key(&self.rig, self.scale, specs.last().expect("impact key"))?.0
        };
        let root = self.impact_root();
        let world = self.rig.evaluate_from(&impact_pose, root)?;
        // Colliders ride the bones at the impact pose: point
        // spheres at the limb origins (a capsule trunk plus
        // head sphere bound the spine), sized to the drawn
        // parts' widths. Drawn-box reach past a point sphere
        // is reported by evaluation as penetration (SAI-207
        // localization) instead of being modeled away:
        // box-wrapping capsule colliders were measured in the
        // SAI-207 probe and rejected — penetration fell
        // (0.209 -> 0.043 m) but the settle posture drifted
        // from the authored fold (knee peak 78 deg vs the
        // authored ~130 deg) and final speed worsened
        // (0.71 -> 1.57 m/s).
        let mut bone_colliders = Vec::new();
        let at = |bone: &str| -> Vec3 {
            world
                .bone(bone)
                .expect("FK covers every bone")
                .world
                .translation
        };
        let capsule =
            |bone: &str, a: Vec3, b: Vec3, r: f32| -> Result<Vec<Collider>, EvadeFallError> {
                let tag = if bone == "torso" {
                    "trunk".to_string()
                } else {
                    bone.to_string()
                };
                Ok(vec![Collider::capsule(
                    format!("c-{tag}"),
                    ACTOR_ID,
                    Some(bone.to_string()),
                    a,
                    b,
                    Meter(r * self.scale),
                )?])
            };
        for bone in &self.rig.bones {
            let id = bone.id.as_str();
            let cols: Vec<Collider> = match id {
                "pelvis" => vec![Collider::sphere(
                    "c-pelvis",
                    ACTOR_ID,
                    Some("pelvis".to_string()),
                    at(id),
                    Meter(0.17 * self.scale),
                )?],
                "torso" => {
                    let aff = world.bone(id).unwrap().world;
                    let mut v = capsule(
                        id,
                        at(id),
                        aff.apply_point(Vec3::new(0.0, 0.30 * self.scale, 0.0)),
                        0.16,
                    )?;
                    v.push(Collider::sphere(
                        "c-head",
                        ACTOR_ID,
                        Some("head".to_string()),
                        aff.apply_point(Vec3::new(0.0, 0.41 * self.scale, 0.0)),
                        Meter(0.12 * self.scale),
                    )?);
                    v
                }
                b if b.starts_with("thigh") => vec![Collider::sphere(
                    format!("c-{b}"),
                    ACTOR_ID,
                    Some(b.to_string()),
                    at(id),
                    Meter(0.11 * self.scale),
                )?],
                b if b.starts_with("shin") => vec![Collider::sphere(
                    format!("c-{b}"),
                    ACTOR_ID,
                    Some(b.to_string()),
                    at(id),
                    Meter(0.09 * self.scale),
                )?],
                b if b.starts_with("foot") => vec![Collider::sphere(
                    format!("c-{b}"),
                    ACTOR_ID,
                    Some(b.to_string()),
                    at(id),
                    Meter(0.07 * self.scale),
                )?],
                b if b.starts_with("upper") => vec![Collider::sphere(
                    format!("c-{b}"),
                    ACTOR_ID,
                    Some(b.to_string()),
                    at(id),
                    Meter(0.09 * self.scale),
                )?],
                b if b.starts_with("fore") => vec![Collider::sphere(
                    format!("c-{b}"),
                    ACTOR_ID,
                    Some(b.to_string()),
                    at(id),
                    Meter(0.08 * self.scale),
                )?],
                _ => capsule(id, at(id), at(id) + Vec3::NEG_Y * (0.1 * self.scale), 0.08)?,
            };
            bone_colliders.extend(cols.into_iter().map(|c| (bone.id.clone(), c)));
        }
        let mut bone_props: BTreeMap<BoneId, BodyProps> = BTreeMap::new();
        for bone in &self.rig.bones {
            bone_props.insert(
                bone.id.clone(),
                BodyProps {
                    friction: 1.0,
                    restitution: 0.0,
                    density: 1.0,
                    ccd: false,
                },
            );
        }
        let mut ground = GroundDesc::new(Meter(0.0));
        ground.half_extents_xz = [15.0, 15.0];
        let config = PhysicsConfig {
            dt_secs: self.dt_secs(),
            // Stiffest the seam admits (SAI-207): joint-limit
            // and segment constraints at 24 fps impact loads
            // soften visibly at lower iteration counts.
            solver_iterations: 64,
            ..Default::default()
        };
        let physics = PhysicsBakeRequest::new(
            self.source_revision.clone(),
            PhysicsSceneDesc {
                ground: Some(ground),
                rigs: vec![RigDesc {
                    rig: solver_rig(&self.rig, &world),
                    pose: impact_pose,
                    root_affine: root,
                    root_motion: MotionKind::Dynamic,
                    bone_colliders,
                    bone_props,
                }],
                bodies: Vec::new(),
            },
            config,
            rest as u64,
        );
        Ok(TransitionSpec::new(
            self.source_revision.clone(),
            vec![IntervalSpec::kinematic(kin), IntervalSpec::dynamic(physics)],
            self.dt_secs(),
        ))
    }
}

/// How a resolved evade-and-fall track came to exist
/// (AC4). The distinction is load-bearing: only
/// [`Self::Simulated`] may be called a simulation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvadeFallSource {
    /// SAI-090 transition resolved: directed intervals plus
    /// Rapier dynamic fall, one handoff at the impact.
    Simulated {
        /// Boundary sample index of the single transfer.
        boundary_sample: u64,
        /// Number of ownership boundaries resolved.
        transitions: usize,
    },
    /// The optional solver was absent; the verified directed
    /// bake of the full clip stands in, labelled as directed
    /// kinematic evaluation — never as simulation.
    DirectedFallback {
        /// Stable missing-capability code
        /// (`backend_disabled`).
        missing_capability: String,
        /// Feature that would enable the dynamic interval.
        solver_feature: &'static str,
    },
}
impl EvadeFallSource {
    /// Whether this source is a physics simulation.
    pub fn is_simulation(&self) -> bool {
        matches!(self, Self::Simulated { .. })
    }
    /// Published source name (`simulated` / `directed_fallback`).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Simulated { .. } => "simulated",
            Self::DirectedFallback { .. } => "directed_fallback",
        }
    }
}

/// Resolution output: the sealed track, its honest source,
/// and the SAI-090 residual report when simulated.
#[derive(Clone, Debug)]
pub struct EvadeFallOutcome {
    /// Sealed immutable track (96 samples at 24 fps).
    pub track: MotionTrack,
    /// How the track was resolved (see [`EvadeFallSource`]).
    pub source: EvadeFallSource,
    /// Transition residuals, when simulated.
    pub residual: Option<ResidualReport>,
}
impl EvadeFallOutcome {
    /// Steps actually taken to produce the track.
    pub fn steps_taken(&self) -> u64 {
        self.track.header().steps_taken
    }
    /// Whether the track claims a simulation source kind.
    pub fn is_simulation(&self) -> bool {
        self.source.is_simulation()
    }
}

/// Resolves the plan once (AC3): tries the SAI-090
/// transition (directed dodge, exactly-once transfer at the
/// impact, dynamic fall) and, only when the optional Rapier
/// backend is absent (`backend_disabled`), falls back to the
/// verified directed bake of the full clip under the
/// explicit [`EvadeFallSource::DirectedFallback`] label.
/// Any other transition failure propagates unchanged.
/// Camera never enters either request, so a camera-only
/// edit reuses this track by input digest with zero new
/// physics steps; changing the impact frame rotates the
/// digest and re-bakes.
pub fn resolve_evade_fall(
    plan: &EvadeFallPlan,
    limits: &BakeLimits,
) -> Result<EvadeFallOutcome, EvadeFallError> {
    let spec = plan.transition_spec()?;
    match resolve_transition(&spec, limits) {
        Ok(resolved) => {
            let boundary = resolved
                .report
                .transitions
                .first()
                .map(|t| t.boundary_sample)
                .unwrap_or(0);
            Ok(EvadeFallOutcome {
                track: resolved.track,
                source: EvadeFallSource::Simulated {
                    boundary_sample: boundary,
                    transitions: resolved.report.transitions.len(),
                },
                residual: Some(resolved.report),
            })
        }
        Err(err) if err.code == crate::motion::physics::BACKEND_DISABLED => {
            let track = bake_directed(&plan.directed_request()?, limits)?;
            Ok(EvadeFallOutcome {
                track,
                source: EvadeFallSource::DirectedFallback {
                    missing_capability: err.code.to_string(),
                    solver_feature: "rapier-backend",
                },
                residual: None,
            })
        }
        Err(err) => Err(EvadeFallError::from(err)),
    }
}

/// One local→world pair of the fixture clock (AC7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallTimePair {
    /// Local (montage) frame, 0..144.
    pub local: u32,
    /// World frame that local frame reads, 0..96 distinct.
    pub world: u32,
}

/// World frame a local output reads, from the declared
/// segment structure: identity to 36, frozen at 36 over
/// [36, 84), resuming at 36 from 84 on. `None` outside
/// the 144 outputs — no clamping, no extrapolation.
pub fn world_of_local(local: u32) -> Option<u32> {
    if local >= LOCAL_FRAMES {
        return None;
    }
    Some(if local < HOLD_FROM {
        local
    } else if local < HOLD_UNTIL {
        DODGE_WORLD
    } else {
        DODGE_WORLD + (local - HOLD_UNTIL)
    })
}

/// All 144 time pairs of the fixture, in local order.
pub fn evade_fall_time_pairs() -> Vec<EvadeFallTimePair> {
    (0..LOCAL_FRAMES)
        .map(|local| EvadeFallTimePair {
            local,
            world: world_of_local(local).expect("in range"),
        })
        .collect()
}

/// The `ShotTimeMapping` the film root installs: the same
/// segments [`world_of_local`] reads, in the engine's own
/// film-clock form (SAI-076), so the two authorities are
/// cross-checked rather than duplicated.
pub fn evade_fall_time_mapping() -> ShotTimeMapping {
    ShotTimeMapping {
        interpolation: MappingInterpolation::Hold,
        segments: vec![
            TimeSegment {
                local_start: 0,
                local_end: HOLD_FROM,
                rate: TimeRate::IDENTITY,
                world_at_start: 0,
            },
            TimeSegment {
                local_start: HOLD_FROM,
                local_end: HOLD_UNTIL,
                rate: TimeRate::ZERO,
                world_at_start: DODGE_WORLD as i64,
            },
            TimeSegment {
                local_start: HOLD_UNTIL,
                local_end: LOCAL_FRAMES,
                rate: TimeRate::IDENTITY,
                world_at_start: DODGE_WORLD as i64,
            },
        ],
    }
}

/// Camera form installed in a film root (AC5/AC9): the same
/// sealed track replayed from distinct views. Camera is
/// never part of the track inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilmCameraVariant {
    /// SAI-149 authored orbit over the hold window
    /// (the bullet-time preset of the brief form).
    BulletTimeOrbit,
    /// Fixed wide front view.
    FixedFront,
    /// Fixed side view (profile).
    FixedSide,
}

/// SAI-060 composition registration of this recipe (AC6):
/// Lur as a character at the authored height, the
/// urban-rooftop environment on the 30 m road, the
/// evade-and-fall action as its pelvis-root trajectory
/// summary, and the bullet-time camera in endpoint-orbital
/// form. The rigged actor itself is authored in the film
/// root skeleton (placements are rigid boxes; the pose
/// source there is the sealed track), so the composition
/// binds environment and identity while the skeleton
/// carries the articulated parts.
impl EvadeFallPlan {
    /// The catalog registering rooftop/Lur/action/camera.
    pub fn catalog(&self) -> Catalog {
        let s = self.scale;
        let mut characters = BTreeMap::new();
        characters.insert(ACTOR_ID.to_string(), CharacterDef {
            size: [f64::from(0.52 * s), f64::from(ACTOR_HEIGHT_M * s), f64::from(0.30 * s)],
            description: format!(
                "Lur: original stylized biped, {} m, outfit preset {} (rigid parts, no cloth simulation)",
                self.intent.actor_height_m, self.intent.outfit),
        });
        let mut environments = BTreeMap::new();
        environments.insert(
            ENVIRONMENT_ID.to_string(),
            EnvironmentDef {
                road: SceneRoad {
                    x_limits: [-15.0, 15.0],
                    z_limits: [-15.0, 15.0],
                },
                description: "Urban rooftop platform, 30 m square, parapet edge".into(),
            },
        );
        let key = |frame: u32, pos: [f32; 3]| crate::modules::Key {
            frame,
            position: [pos[0] * s, pos[1] * s, pos[2] * s],
            interpolation: crate::modules::Interp::default(),
        };
        let mut actions = BTreeMap::new();
        actions.insert(RECIPE_ID.to_string(), ActionDef {
            description: "Evade-and-fall pelvis root path over world frames (pose source is the sealed motion track in the film root)".into(),
            trajectory: crate::modules::Trajectory { keys: vec![
                key(0, [0.0, 0.97, 0.0]),
                key(12, [0.0, 0.91, 0.02]),
                key(24, [0.0, 0.84, -0.06]),
                key(DODGE_WORLD, [0.0, 0.78, -0.12]),
                key(self.intent.impact_world_frame, [0.0, 0.81, -0.10]),
                key(60, [0.0, 0.55, -0.20]),
                key(72, [0.0, 0.37, -0.28]),
                key(SETTLE_WORLD, [0.0, 0.29, -0.32]),
                key(LAST_WORLD, [0.0, 0.29, -0.32]),
            ]},
        });
        let mut cameras = BTreeMap::new();
        cameras.insert(
            CAMERA_ID.to_string(),
            CameraRigDef(Camera {
                eye: [0.0, 1.3, 4.0],
                eye_end: Some([0.0, 1.3, -4.0]),
                target: [0.0, 0.9, 0.0],
                target_actor: None,
                fov_deg: 38.0,
                up: None,
                mode: CameraMode::Orbital,
            }),
        );
        Catalog {
            version: 1,
            characters,
            props: BTreeMap::new(),
            vehicles: BTreeMap::new(),
            environments,
            cameras,
            actions,
            recipes: BTreeMap::new(),
        }
    }

    /// Trajectory keys of the overhead projectile sphere:
    /// approaches along −Z at head height and crosses the
    /// actor's z at the dodge peak, clearing the ducked head.
    fn projectile_keys() -> Vec<Value> {
        vec![
            json!({"fotograma": 0, "posicion": [0.0, 1.75, 5.0]}),
            json!({"fotograma": 24, "posicion": [0.0, 1.75, 1.6]}),
            json!({"fotograma": DODGE_WORLD, "posicion": [0.0, 1.75, -0.3]}),
            json!({"fotograma": IMPACT_WORLD, "posicion": [0.0, 1.75, -2.6]}),
            json!({"fotograma": LAST_WORLD, "posicion": [0.0, 1.75, -2.6]}),
        ]
    }

    /// Trajectory keys of the second striker sphere: enters
    /// from front-right, reaches the torso at the impact
    /// beat, then drops to the platform and rests.
    fn striker_keys() -> Vec<Value> {
        vec![
            json!({"fotograma": 0, "posicion": [3.2, 1.1, 2.6]}),
            json!({"fotograma": 24, "posicion": [2.2, 1.18, 1.4]}),
            json!({"fotograma": IMPACT_WORLD, "posicion": [0.27, 1.18, 0.19]}),
            json!({"fotograma": 60, "posicion": [0.30, 0.14, 0.19]}),
            json!({"fotograma": LAST_WORLD, "posicion": [0.30, 0.14, 0.19]}),
        ]
    }

    /// The rehearsal skeleton (before composition): rooftop
    /// platform and named details, rigged Lur instances, the
    /// jacket attachment part when the outfit declares it,
    /// both projectile instances on world trajectories, the
    /// sealed track as pose source, the hold time mapping
    /// and the variant camera. The bullet-time variant
    /// installs the SAI-149 authored orbit; endpoint-orbital
    /// catalog cameras and authored orbits are mutually
    /// exclusive forms, so the composition binds the
    /// environment while this skeleton carries the authored
    /// orbit declaration.
    fn skeleton(&self, track: &MotionTrack, variant: FilmCameraVariant) -> Value {
        let s = self.scale;
        let mut instances: Vec<Value> = vec![json!({
            "id": "ground", "form": "box", "size": [30.0, 0.1, 30.0],
            "position": [0.0, -0.05, 0.0],
        })];
        if self.intent.railings {
            for (id, pos, size) in [
                ("parapet-north", [0.0, 0.55, -14.85], [30.0, 1.1, 0.3]),
                ("parapet-south", [0.0, 0.55, 14.85], [30.0, 1.1, 0.3]),
                ("parapet-west", [-14.85, 0.55, 0.0], [0.3, 1.1, 30.0]),
                ("parapet-east", [14.85, 0.55, 0.0], [0.3, 1.1, 30.0]),
            ] {
                instances.push(json!({
                    "id": id, "form": "box", "size": size, "position": pos,
                    "actor": ENVIRONMENT_ID, "part": id,
                }));
            }
        }
        if self.intent.skyline {
            let blocks: [(f32, f32, f32, f32); 5] = [
                (-18.0, -14.0, 6.0, 9.0),
                (17.0, -17.0, 7.0, 12.0),
                (-19.0, 12.0, 5.0, 7.0),
                (16.0, 16.0, 8.0, 10.0),
                (0.0, -19.0, 9.0, 8.0),
            ];
            for (i, (x, z, w, h)) in blocks.iter().enumerate() {
                let top = h - 3.0;
                instances.push(json!({
                    "id": format!("skyline-{i}"), "form": "box",
                    "size": [*w, *h, *w], "position": [*x, top - h / 2.0, *z],
                    "actor": ENVIRONMENT_ID, "part": format!("skyline-{i}"),
                }));
                if self.intent.antennas {
                    instances.push(json!({
                        "id": format!("antenna-{i}"), "form": "box",
                        "size": [0.08, 2.5, 0.08], "position": [*x, top + 1.25, *z],
                        "actor": ENVIRONMENT_ID, "part": format!("antenna-{i}"),
                    }));
                }
            }
        }
        instances.push(json!({
            "id": "projectile", "form": "sphere", "radius": 0.12,
            "position": [0.0, 1.75, 5.0], "actor": "projectile", "part": "sphere-1",
            "trayectoria": {"claves": Self::projectile_keys()},
        }));
        instances.push(json!({
            "id": "striker", "form": "sphere", "radius": 0.14,
            "position": [3.2, 1.1, 2.6], "actor": "striker", "part": "sphere-2",
            "trayectoria": {"claves": Self::striker_keys()},
        }));
        instances.extend(lur_instance_rows(s));
        if self.intent.outfit == OUTFIT_LONG_JACKET {
            instances.push(json!({
                "id": "lur-jacket", "form": "box",
                "size": [0.40 * s, 0.62 * s, 0.26 * s],
                "position": [0.0, 1.31 * s, 0.0],
                "actor": ACTOR_ID, "part": "jacket",
            }));
        }
        let mapping =
            serde_json::to_value(evade_fall_time_mapping()).expect("time mapping serializes");
        let camera_entry = match variant {
            FilmCameraVariant::BulletTimeOrbit => json!({
                "id": "principal",
                "camera": {"eye": [0.0, 1.3, 4.0], "target": [0.0, 0.9, 0.0],
                           "fov_deg": 38.0, "mode": "orbital"},
                "orbit": {"from": HOLD_FROM, "until": HOLD_UNTIL,
                          "target": [0.0, 0.9, 0.0], "target_actor": "lur-pelvis", "yaw_deg": 180.0,
                          "radius": 4.0, "height": 1.3, "easing": "smooth"},
            }),
            FilmCameraVariant::FixedFront => json!({
                "id": "principal",
                "camera": {"eye": [0.0, 1.5, 6.5], "target": [0.0, 0.85, 0.0],
                           "fov_deg": 38.0, "mode": "fija"},
            }),
            FilmCameraVariant::FixedSide => json!({
                "id": "principal",
                "camera": {"eye": [6.5, 1.5, 0.0], "target": [0.0, 0.85, 0.0],
                           "fov_deg": 38.0, "mode": "fija"},
            }),
        };
        json!({
            "version": 1,
            "name": SCENE_ID,
            "scene": {
                "version": 1,
                "name": SCENE_ID,
                "road": {"x_limits": [-15.0, 15.0], "z_limits": [-15.0, 15.0]},
                "camera": {"eye": [0.0, 1.3, 4.0], "target": [0.0, 0.9, 0.0], "fov_deg": 38.0},
                "subject": ACTOR_ID,
                "instances": instances,
                "rig": serde_json::to_value(&self.rig).expect("rig serializes"),
                "motion_track": serde_json::to_value(
                    crate::modules::MotionTrackDocument(track.clone()))
                    .expect("track document serializes"),
            },
            "film": {
                "version": 1, "film": SCENE_ID, "fps": FPS, "subject": "probe",
                "shots": [{
                    "id": "principal", "start": 0, "end": LOCAL_FRAMES,
                    "world_origin": 0, "camera_end_cm": 0,
                    "time_mapping": mapping,
                }],
            },
            "cameras": [camera_entry],
        })
    }

    /// The one explicit film root (AC6): the skeleton
    /// composed on the existing SAI-060 path against this
    /// plan's catalog — the urban-rooftop environment must
    /// match the scene road or composition refuses — then
    /// validated as the rehearsal the engine will consume.
    pub fn film_root(
        &self,
        track: &MotionTrack,
        variant: FilmCameraVariant,
    ) -> Result<Value, EvadeFallError> {
        let composition = Composition {
            rehearsal: self.skeleton(track, variant),
            actors: Vec::new(),
            props: Vec::new(),
            vehicles: Vec::new(),
            camera_refs: BTreeMap::new(),
            environment: Some(crate::cinematic_composition::EnvironmentRef::new(
                ENVIRONMENT_ID,
            )),
            visual_intent: None,
        };
        let compiled = compose(&self.catalog(), &composition)?;
        Ok(compiled)
    }

    /// The film root as the typed rehearsal the native actor
    /// consumer samples (SAI-145/SAI-107).
    pub fn rehearsal(
        &self,
        track: &MotionTrack,
        variant: FilmCameraVariant,
    ) -> Result<crate::modules::rehearsal::Rehearsal, EvadeFallError> {
        let value = self.film_root(track, variant)?;
        let typed: crate::modules::rehearsal::Rehearsal =
            serde_json::from_value(value).map_err(|e| {
                EvadeFallError::new(
                    EVALUATION_FAILED,
                    format!("film root does not parse as rehearsal: {e}"),
                )
            })?;
        typed.validate().map_err(|e| {
            EvadeFallError::new(
                e.code,
                format!("film root rehearsal invalid: {} ({:?})", e.message, e.path),
            )
        })?;
        Ok(typed)
    }
}

/// Verdict of one expanded guide constraint (AC8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// Measured within the declared tolerances, complete
    /// coverage over its interval.
    Pass,
    /// Measured and at least one sample violates.
    Fail,
    /// Coverage incomplete (absent/unsupported/budget):
    /// unresolved, never a pass.
    Incomplete,
}

/// One expanded constraint check: status, evidence scope,
/// worst measurement against its declared threshold, and
/// whether a human must still review the perceived quality
/// (never inferred from the numbers).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConstraintCheck {
    /// Constraint identifier.
    pub id: ConstraintId,
    /// Published guide name.
    pub name: &'static str,
    /// Verdict.
    pub status: CheckStatus,
    /// What was actually measured, where (scope honesty).
    pub evidence_scope: &'static str,
    /// True when perceived quality remains human review
    /// (natural-body-motion always; others measurable).
    pub human_review_required: bool,
    /// Human-readable evidence summary with the numbers.
    pub detail: String,
    /// Worst measured value behind the verdict, when numeric.
    pub worst: Option<f32>,
    /// Declared threshold it was compared against.
    pub threshold: Option<f32>,
}

/// Measured facts at one named beat (AC2): pelvis placement,
/// spine pitch from stored affines, both foot clearances,
/// both hand anchors and segment integrity at that sample.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeatReading {
    /// Beat name.
    pub name: &'static str,
    /// World frame sampled.
    pub world: u32,
    /// Pelvis world translation, meters.
    pub pelvis: [f32; 3],
    /// Waist pitch measured from affines, degrees.
    pub waist_deg: f32,
    /// Foot-l box ground clearance, meters (negative =
    /// penetration).
    pub foot_l_clearance_m: f32,
    /// Foot-r box ground clearance, meters.
    pub foot_r_clearance_m: f32,
    /// Left hand anchor, meters.
    pub left_hand: [f32; 3],
    /// Right hand anchor, meters.
    pub right_hand: [f32; 3],
    /// Largest segment-length error at this sample, meters.
    pub segment_error_m: f32,
}

/// Per-hand-part visibility over the hold (AC8): worst
/// visible fraction and the local frame where it occurred,
/// from the existing per-instance raster measure.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HandVisibility {
    /// Semantic anchor name (`leftHand` / `rightHand`).
    pub anchor: &'static str,
    /// Instance measured (`lur-fore-l` / `lur-fore-r`).
    pub instance: &'static str,
    /// Worst visible/isolated fraction over the hold.
    pub worst_fraction: f32,
    /// Local frame of the worst fraction.
    pub worst_local: u32,
    /// Isolated pixels at the worst frame.
    pub worst_isolated_px: u32,
}

/// Whole-recipe evaluation (AC2/AC7/AC8): five constraint
/// checks, beat readings, the 144 time pairs with the
/// hold/resume distinction, SAI-168 contact interval
/// reports, and the worst measurements behind the verdicts.
/// Motion facts and visibility stay in separate controls.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvadeFallEvaluation {
    /// Honest resolution source of the evaluated track.
    pub source: EvadeFallSource,
    /// The five expanded constraint checks, guide order.
    pub checks: Vec<ConstraintCheck>,
    /// Beat readings at anticipation/dodge/hold/impact/
    /// settle/rest.
    pub beats: Vec<BeatReading>,
    /// All 144 local→world pairs.
    pub time_pairs: Vec<EvadeFallTimePair>,
    /// Local frames in the frozen hold [36, 84): 48.
    pub hold_local_frames: u32,
    /// First resumed-segment local frame (84): reads world
    /// 36 again — the 49th consecutive reading of it.
    pub first_resumed_local: u32,
    /// First local frame reading a new world sample (85→37).
    pub first_new_world_local: u32,
    /// Consecutive readings of world 36 including the first
    /// resumed output: 49.
    pub consecutive_dodge_readings: u32,
    /// Distinct world instants across the 144 outputs: 96.
    pub distinct_worlds: u32,
    /// SAI-168 interval reports (both feet grounded).
    pub contact_reports: Vec<ContactIntervalReport>,
    /// Largest ground penetration over all body colliders
    /// and samples, meters.
    pub max_penetration_m: f32,
    /// Largest segment-length error, meters.
    pub max_segment_error_m: f32,
    /// Largest per-sample bone step, meters.
    pub max_pose_step_m: f32,
    /// Largest joint-limit excess measured from affines,
    /// radians.
    pub max_joint_excess_rad: f32,
    /// Pelvis height drift across the last 12 samples.
    pub last12_pelvis_drift_m: f32,
    /// Largest linear speed in the final sample, m/s.
    pub final_max_speed_mps: f32,
    /// Ownership boundaries in the resolved track (1 when
    /// simulated, 0 in the directed fallback).
    pub transfers: usize,
    /// Largest camera eye step over consecutive locals.
    pub camera_max_step_m: f32,
    /// Signed azimuth span swept over the orbit window,
    /// degrees.
    pub camera_span_deg: f32,
    /// Per-hand visibility over the hold.
    pub hands: Vec<HandVisibility>,
    /// Striker-to-torso signed distance at the impact beat,
    /// meters (negative = touching/penetrating contact).
    pub impact_gap_m: Option<f32>,
    /// Projectile-to-head signed distance at the dodge
    /// beat, meters (positive = clear miss overhead).
    pub projectile_head_gap_m: Option<f32>,
}
impl EvadeFallEvaluation {
    /// The check for one constraint.
    pub fn check(&self, id: ConstraintId) -> Option<&ConstraintCheck> {
        self.checks.iter().find(|c| c.id == id)
    }
    /// Whether every expanded constraint passes.
    pub fn all_pass(&self) -> bool {
        self.checks.iter().all(|c| c.status == CheckStatus::Pass)
    }
}

/// Body colliders of one track sample, derived from the
/// stored affines: boxes ride pelvis/torso/limbs, a sphere
/// rides the head frame. Sizes are the authored instance
/// sizes (scaled), so clearance measures the drawn parts.
fn sample_colliders(
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    index: u64,
) -> Result<Vec<Collider>, EvadeFallError> {
    let frame = track.sample_exact(index)?;
    let s = plan.scale;
    let half = |bone: &str| -> Option<Vec3> {
        let h = match bone {
            "pelvis" => [0.16, 0.11, 0.10][..].to_vec(),
            "torso" => vec![0.18, 0.27, 0.11],
            b if b.starts_with("thigh") => vec![0.07, 0.24, 0.08],
            b if b.starts_with("shin") => vec![0.055, 0.23, 0.06],
            b if b.starts_with("foot") => vec![0.055, 0.06, 0.135],
            b if b.starts_with("upper") => vec![0.05, 0.18, 0.055],
            b if b.starts_with("fore") => vec![0.045, 0.28, 0.05],
            _ => return None,
        };
        Some(Vec3::new(h[0] * s, h[1] * s, h[2] * s))
    };
    let mut out = Vec::new();
    for bone in &plan.rig.bones {
        let affine = frame.affine_of(bone.id.as_str()).ok_or_else(|| {
            EvadeFallError::new(
                EVALUATION_FAILED,
                format!("track sample {index} has no body `{}`", bone.id),
            )
        })?;
        if let Some(h) = half(bone.id.as_str()) {
            out.push(Collider::cuboid(
                bone.id.as_str(),
                ACTOR_ID,
                Some(bone.id.as_str().to_string()),
                affine.translation,
                affine.linear,
                h,
            )?);
        }
        if bone.id.as_str() == "torso" {
            let head = affine.apply_point(Vec3::new(0.0, 0.41 * s, 0.0));
            out.push(Collider::sphere(
                "head",
                ACTOR_ID,
                Some("head".to_string()),
                head,
                Meter(0.12 * s),
            )?);
        }
    }
    out.push(Collider::cuboid(
        "ground-slab",
        ENVIRONMENT_ID,
        Some("ground".to_string()),
        Vec3::new(0.0, -0.1, 0.0),
        Mat3::IDENTITY,
        Vec3::new(15.0, 0.1, 15.0),
    )?);
    Ok(out)
}

fn ground_clearance(colliders: &[Collider], id: &str) -> Result<f32, EvadeFallError> {
    let c = colliders
        .iter()
        .find(|c| c.id.as_str() == id)
        .ok_or_else(|| EvadeFallError::new(EVALUATION_FAILED, format!("no collider `{id}`")))?;
    Ok(ground_query(c, Meter(0.0))?.clearance.0)
}

/// Segment-length error of one sample from stored affines:
/// distance between the parent joint anchor and the child
/// bone origin, against the rig's declared segment length.
/// Returns the worst error and the child bone it belongs to
/// (SAI-207 localization: a failing segment transient names
/// its bone and sample, never only an aggregate).
fn sample_segment_error(
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    index: u64,
) -> Result<(f32, String), EvadeFallError> {
    let frame = track.sample_exact(index)?;
    let mut worst = 0.0f32;
    let mut worst_bone = String::new();
    for bone in &plan.rig.bones {
        let Some(parent) = &bone.parent else { continue };
        let parent_aff = frame.affine_of(parent.as_str()).expect("parent body");
        let child_aff = frame.affine_of(bone.id.as_str()).expect("child body");
        let parent_bone = plan
            .rig
            .bones
            .iter()
            .find(|b| &b.id == parent)
            .expect("parent bone");
        let parent_pivot = Vec3::new(
            parent_bone.pivot[0].0,
            parent_bone.pivot[1].0,
            parent_bone.pivot[2].0,
        );
        let anchor = parent_aff.apply_point(parent_pivot);
        let measured = (child_aff.translation - anchor).length();
        let declared = plan.rig.segment_length(bone.id.as_str()).unwrap_or(0.0);
        let err = (measured - declared).abs();
        if err > worst {
            worst = err;
            worst_bone = bone.id.as_str().to_string();
        }
    }
    Ok((worst, worst_bone))
}

/// Signed waist pitch of one sample from stored affines,
/// degrees (positive = torso folded forward).
fn sample_waist_deg(track: &MotionTrack, index: u64) -> f32 {
    let frame = track.sample_exact(index).expect("sample");
    let pelvis = Quat::from_mat3(&frame.affine_of("pelvis").expect("pelvis").linear).normalize();
    let torso = Quat::from_mat3(&frame.affine_of("torso").expect("torso").linear).normalize();
    let mut rel = pelvis.conjugate() * torso;
    if rel.w < 0.0 {
        rel = -rel;
    }
    (2.0 * rel.x.atan2(rel.w)).to_degrees()
}

/// Per-joint readings of one sample measured from stored
/// affines, in rig declaration order:
/// `(joint id, angle, excess, lo, hi)` in radians. Revolute
/// joints read their signed angle about the declared axis
/// ([`relative_signed_angle`]) against the rig's own
/// `[min, max]`; spherical joints read total swing angle
/// against `[0, swing_max]` (π in this rig — reported, not
/// hidden); other kinds read 0 against `[0, 0]`. This is the
/// evaluator side of the one normalization boundary (SAI-207):
/// it always measures in the authored rest frame, whichever
/// rig the solver ran on.
fn sample_joint_readings(
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    index: u64,
) -> Vec<(String, f32, f32, f32, f32)> {
    let frame = track.sample_exact(index).expect("sample");
    let mut readings = Vec::with_capacity(plan.rig.joints.len());
    for joint in &plan.rig.joints {
        let parent = frame.affine_of(joint.parent_bone.as_str()).expect("parent");
        let child = frame.affine_of(joint.child_bone.as_str()).expect("child");
        let reading = match &joint.kind {
            JointKind::Revolute { axis, min, max } => {
                let signed = relative_signed_angle(parent.linear, child.linear, *axis);
                let excess = (min.0 - signed).max(0.0).max((signed - max.0).max(0.0));
                (joint.id.as_str().to_string(), signed, excess, min.0, max.0)
            }
            JointKind::Spherical { swing_max, .. } => {
                let qp = Quat::from_mat3(&parent.linear).normalize();
                let qc = Quat::from_mat3(&child.linear).normalize();
                let rel = qp.conjugate() * qc;
                let total = 2.0 * rel.w.abs().min(1.0).acos();
                let excess = (total - swing_max.0).max(0.0);
                (joint.id.as_str().to_string(), total, excess, 0.0, swing_max.0)
            }
            _ => (joint.id.as_str().to_string(), 0.0, 0.0, 0.0, 0.0),
        };
        readings.push(reading);
    }
    readings
}

/// Largest joint-limit excess of one sample measured from
/// stored affines (radians); see [`sample_joint_readings`].
/// Test-only convenience: evaluation consumes the readings
/// directly to localize the worst joint.
#[cfg(test)]
fn sample_joint_excess(plan: &EvadeFallPlan, track: &MotionTrack, index: u64) -> f32 {
    sample_joint_readings(plan, track, index)
        .into_iter()
        .map(|r| r.2)
        .fold(0.0f32, f32::max)
}

/// Semantic hand anchors of one stored sample by pure
/// reading (AC9): fore bone affine applied to
/// [`HAND_ANCHOR_LOCAL`] scaled by the plan's uniform scale.
/// No physics is started; a planar-art consumer may call
/// this on an existing track without resolving anything.
pub fn hand_anchors_at(
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    sample_index: u64,
) -> Result<[Vec3; 2], EvadeFallError> {
    let frame = track.sample_exact(sample_index)?;
    let offset = Vec3::from_array(HAND_ANCHOR_LOCAL) * plan.scale;
    let read = |bone: &str| -> Result<Vec3, EvadeFallError> {
        let aff = frame.affine_of(bone).ok_or_else(|| {
            EvadeFallError::new(
                EVALUATION_FAILED,
                format!("track sample {sample_index} has no body `{bone}`"),
            )
        })?;
        Ok(aff.apply_point(offset))
    };
    Ok([read("fore-l")?, read("fore-r")?])
}

/// Planar-art support of an anchor reading (AC9): this
/// recipe declares no planar mapping and builds no cutout
/// rig, so the honest answer is always `Absent` with the
/// reason; 3D anchors remain available by pure reading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum PlanarSupport {
    /// No declared planar mapping exists for this recipe.
    Absent {
        /// Why the mapping is absent.
        reason: &'static str,
    },
}
impl PlanarSupport {
    /// The recipe's declared planar support.
    pub fn absent() -> Self {
        Self::Absent {
            reason: "planar_cutout_mapping_not_declared_by_evade_fall_recipe",
        }
    }
}

/// One anchor reading (AC9): the same resolved joints, hand
/// anchors and bake identity every camera consumer sees at
/// a world frame, plus the explicit planar support.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnchorReading {
    /// World frame read.
    pub world_frame: u32,
    /// Bake identity (track input digest) the reading is
    /// bound to.
    pub bake_identity: String,
    /// Resolved joint identifiers (rig declaration order).
    pub resolved_joints: Vec<String>,
    /// Left hand anchor, meters.
    pub left_hand: [f32; 3],
    /// Right hand anchor, meters.
    pub right_hand: [f32; 3],
    /// Planar mapping support (explicit).
    pub planar: PlanarSupport,
}

/// Reads anchors at a world frame from a baked track —
/// pure sampling, no physics started (AC9).
pub fn anchor_reading(
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    world_frame: u32,
) -> Result<AnchorReading, EvadeFallError> {
    let [l, r] = hand_anchors_at(plan, track, u64::from(world_frame))?;
    Ok(AnchorReading {
        world_frame,
        bake_identity: track.input_digest().to_string(),
        resolved_joints: plan
            .rig
            .joints
            .iter()
            .map(|j| j.id.as_str().to_string())
            .collect(),
        left_hand: l.to_array(),
        right_hand: r.to_array(),
        planar: PlanarSupport::absent(),
    })
}

/// Evaluates a resolved outcome against the descriptor's
/// declared tolerances (AC2/AC7/AC8). `rehearsal` must be
/// the bullet-time film root of the same plan and track;
/// it supplies the camera path, the per-hand raster
/// visibility over the hold, and the projectile/striker
/// beats. Motion facts (track affines, SAI-168 intervals)
/// and visibility (rehearsal raster) are measured by
/// separate controls and reported separately.
pub fn evaluate_evade_fall(
    plan: &EvadeFallPlan,
    outcome: &EvadeFallOutcome,
    rehearsal: &crate::modules::rehearsal::Rehearsal,
) -> Result<EvadeFallEvaluation, EvadeFallError> {
    let track = &outcome.track;
    let tol = plan.descriptor.tolerances;
    let impact = plan.intent.impact_world_frame;
    let dt = f64::from(plan.dt_secs());
    if track.sample_count() != u64::from(WORLD_FRAMES) {
        return Err(EvadeFallError::new(
            EVALUATION_FAILED,
            format!(
                "track holds {} samples; the recipe fixture is {}",
                track.sample_count(),
                WORLD_FRAMES
            ),
        ));
    }
    // Per-sample colliders, contact frames, and raw measures.
    let mut frames: Vec<ContactFrame> = Vec::new();
    let mut per_sample: Vec<Vec<Collider>> = Vec::new();
    let mut max_penetration = 0.0f32;
    let mut worst_pen: (f32, String, u64) = (0.0, String::new(), 0);
    let mut max_segment = 0.0f32;
    let mut worst_seg: (f32, String, u64) = (0.0, String::new(), 0);
    let mut max_joint_excess = 0.0f32;
    // Worst joint-limit reading across all samples (SAI-207
    // localization): (joint, sample, angle, excess, lo, hi) rad.
    let mut worst_joint: Option<(String, u64, f32, f32, f32, f32)> = None;
    let mut max_pose_step = 0.0f32;
    let mut prev_translations: Option<BTreeMap<String, Vec3>> = None;
    let mut body_min_clearance: Vec<f32> = Vec::new();
    for index in 0..u64::from(WORLD_FRAMES) {
        let colliders = sample_colliders(plan, track, index)?;
        let mut sample_min = f32::INFINITY;
        for c in &colliders {
            if c.id.as_str() != "ground-slab" {
                let clearance = ground_query(c, Meter(0.0))?.clearance.0;
                let pen = -clearance;
                if pen > max_penetration {
                    max_penetration = pen;
                    worst_pen = (pen, c.id.as_str().to_string(), index);
                }
                sample_min = sample_min.min(clearance);
            }
        }
        body_min_clearance.push(sample_min);
        let (seg_err, seg_bone) = sample_segment_error(plan, track, index)?;
        if seg_err > max_segment {
            max_segment = seg_err;
            worst_seg = (seg_err, seg_bone, index);
        }
        for (joint_id, angle, excess, lo, hi) in sample_joint_readings(plan, track, index) {
            if excess > max_joint_excess {
                max_joint_excess = excess;
                worst_joint = Some((joint_id, index, angle, excess, lo, hi));
            }
        }
        let frame = track.sample_exact(index)?;
        let mut translations = BTreeMap::new();
        for body in &frame.bodies {
            translations.insert(
                body.body.as_str().to_string(),
                Vec3::from_array(body.translation),
            );
        }
        if let Some(prev) = &prev_translations {
            for (id, pos) in &translations {
                if let Some(p) = prev.get(id) {
                    max_pose_step = max_pose_step.max((*pos - *p).length());
                }
            }
        }
        prev_translations = Some(translations);
        frames.push(ContactFrame::new(frame.time_seconds, colliders.clone()));
        per_sample.push(colliders);
    }
    // SAI-168 declared-interval checks (declared before measuring).
    let expect = |a: &str, start: f64, end: f64| -> Result<ContactIntervalReport, EvadeFallError> {
        Ok(check_contact_interval(
            &ContactExpectation::new(
                a,
                "ground-slab",
                ContactClock::TrackSeconds,
                start,
                end,
                Meter(tol.support_gap_m),
            )?,
            &frames,
            &Default::default(),
        )?)
    };
    let impact_t = f64::from(impact) * dt;
    let foot_l = expect("foot-l", 0.0, impact_t)?;
    let foot_r = expect("foot-r", 0.0, impact_t)?;
    // Body support in the settled interval: the closest body
    // collider to the ground in every last-12 sample (feet,
    // shins or pelvis — whichever carries the body down).
    let body_support_worst = body_min_clearance[SETTLE_WORLD as usize..]
        .iter()
        .cloned()
        .fold(0.0f32, f32::max);
    // Settle measures over the last 12 world samples.
    let standing_pelvis_y = 0.97 * plan.scale;
    let mut pelvis_ys: Vec<f32> = Vec::new();
    for index in u64::from(SETTLE_WORLD)..u64::from(WORLD_FRAMES) {
        let f = track.sample_exact(index)?;
        pelvis_ys.push(f.affine_of("pelvis").expect("pelvis").translation.y);
    }
    let drift = pelvis_ys.iter().cloned().fold(0.0f32, f32::max)
        - pelvis_ys.iter().cloned().fold(f32::INFINITY, f32::min);
    let final_frame = track.sample_exact(u64::from(LAST_WORLD))?;
    let final_speed = final_frame
        .bodies
        .iter()
        .map(|b| Vec3::from_array(b.linear_velocity).length())
        .fold(0.0f32, f32::max);
    let final_pelvis_y = *pelvis_ys.last().expect("last sample");
    // Beats from stored affines.
    let beat_at = |name: &'static str, world: u32| -> Result<BeatReading, EvadeFallError> {
        let idx = u64::from(world);
        let colliders = &per_sample[world as usize];
        let frame = track.sample_exact(idx)?;
        let pelvis = frame.affine_of("pelvis").expect("pelvis").translation;
        let [lh, rh] = hand_anchors_at(plan, track, idx)?;
        Ok(BeatReading {
            name,
            world,
            pelvis: pelvis.to_array(),
            waist_deg: sample_waist_deg(track, idx),
            foot_l_clearance_m: ground_clearance(colliders, "foot-l")?,
            foot_r_clearance_m: ground_clearance(colliders, "foot-r")?,
            left_hand: lh.to_array(),
            right_hand: rh.to_array(),
            segment_error_m: sample_segment_error(plan, track, idx)?.0,
        })
    };
    let beats = vec![
        beat_at("anticipation", 0)?,
        beat_at("anticipation", 12)?,
        beat_at("dodge", DODGE_WORLD)?,
        beat_at("impact", impact)?,
        beat_at("settle", SETTLE_WORLD)?,
        beat_at("rest", LAST_WORLD)?,
    ];
    // Camera path and hands from the rehearsal (visibility
    // control, separate from motion facts).
    use crate::modules::rehearsal::PreparedRehearsal;
    let sampler = PreparedRehearsal::new(rehearsal);
    let samples = sampler
        .sample_range(
            crate::film::FrameInterval {
                start: 0,
                end: LOCAL_FRAMES,
            },
            None,
            &crate::render::Appearance::no_effects(),
        )
        .map_err(|e| EvadeFallError::new(e.code, e.message))?;
    let mut camera_max_step = 0.0f32;
    for w in samples.windows(2) {
        camera_max_step = camera_max_step.max((w[1].camera.eye - w[0].camera.eye).length());
    }
    let azimuth = |s: &crate::modules::rehearsal::ResolvedSample| -> f32 {
        let anchor = s
            .transforms
            .get("lur-pelvis")
            .map(|t| t.world)
            .unwrap_or(Vec3::ZERO);
        let d = s.camera.eye - anchor;
        d.x.atan2(d.z)
    };
    let mut span_deg = 0.0f32;
    let mut reversal = 0.0f32;
    for w in samples[HOLD_FROM as usize..=HOLD_UNTIL as usize].windows(2) {
        let mut d = azimuth(&w[1]) - azimuth(&w[0]);
        while d > std::f32::consts::PI {
            d -= 2.0 * std::f32::consts::PI;
        }
        while d < -std::f32::consts::PI {
            d += 2.0 * std::f32::consts::PI;
        }
        span_deg += d.to_degrees();
        if d.to_degrees() < 0.0 {
            reversal = reversal.max(-d.to_degrees());
        }
    }
    let mut hands: Vec<HandVisibility> = Vec::new();
    for (anchor_name, instance) in [("leftHand", "lur-fore-l"), ("rightHand", "lur-fore-r")] {
        let mut worst_fraction = 1.0f32;
        let mut worst_local = HOLD_FROM;
        let mut worst_iso = 0u32;
        for local in HOLD_FROM..HOLD_UNTIL {
            let s = &samples[local as usize];
            let (_, measure, _) = crate::modules::draw_with_instance(
                &s.resolved,
                &s.resolved_camera,
                &rehearsal.scene.road,
                instance,
                &crate::render::Appearance::no_effects(),
                false,
            );
            let fraction = if measure.isolated_px == 0 {
                0.0
            } else {
                measure.visible_px as f32 / measure.isolated_px as f32
            };
            if fraction < worst_fraction {
                worst_fraction = fraction;
                worst_local = local;
                worst_iso = measure.isolated_px;
            }
        }
        hands.push(HandVisibility {
            anchor: anchor_name,
            instance,
            worst_fraction,
            worst_local,
            worst_isolated_px: worst_iso,
        });
    }
    // Projectile beats from resolved scene colliders.
    let gap_at = |world: u32, a: &str, b: &str| -> Option<f32> {
        let s = samples.iter().find(|s| s.world_frame == world)?;
        let ra = s.resolved.iter().find(|r| r.id == a)?;
        let rb = s.resolved.iter().find(|r| r.id == b)?;
        let ca = Collider::from_resolved(ra, a).ok()?;
        let cb = Collider::from_resolved(rb, b).ok()?;
        Some(crate::motion::contact::pair_query(&ca, &cb).distance.0)
    };
    let impact_gap = gap_at(impact, "striker", "lur-torso");
    let projectile_gap = gap_at(DODGE_WORLD, "projectile", "lur-head");
    let transfers = match &outcome.source {
        EvadeFallSource::Simulated { transitions, .. } => *transitions,
        EvadeFallSource::DirectedFallback { .. } => 0,
    };
    Ok(EvadeFallEvaluation {
        source: outcome.source.clone(),
        checks: build_checks(
            plan,
            outcome,
            CheckData {
                foot_l: &foot_l,
                foot_r: &foot_r,
                body_support_worst,
                max_penetration,
                worst_pen,
                max_segment,
                worst_seg,
                max_joint_excess,
                worst_joint,
                max_pose_step,
                drift,
                final_speed,
                final_pelvis_y,
                standing_pelvis_y,
                camera_max_step,
                span_deg,
                reversal,
                hands: &hands,
                transfers,
            },
        ),
        beats,
        time_pairs: evade_fall_time_pairs(),
        hold_local_frames: HOLD_UNTIL - HOLD_FROM,
        first_resumed_local: HOLD_UNTIL,
        first_new_world_local: HOLD_UNTIL + 1,
        consecutive_dodge_readings: HOLD_UNTIL - HOLD_FROM + 1,
        distinct_worlds: samples
            .iter()
            .map(|s| s.world_frame)
            .collect::<std::collections::BTreeSet<_>>()
            .len() as u32,
        contact_reports: vec![foot_l, foot_r],
        max_penetration_m: max_penetration,
        max_segment_error_m: max_segment,
        max_pose_step_m: max_pose_step,
        max_joint_excess_rad: max_joint_excess,
        last12_pelvis_drift_m: drift,
        final_max_speed_mps: final_speed,
        transfers,
        camera_max_step_m: camera_max_step,
        camera_span_deg: span_deg,
        hands,
        impact_gap_m: impact_gap,
        projectile_head_gap_m: projectile_gap,
    })
}

struct CheckData<'a> {
    foot_l: &'a ContactIntervalReport,
    foot_r: &'a ContactIntervalReport,
    body_support_worst: f32,
    max_penetration: f32,
    /// Worst penetration localization: (meters, body, sample).
    worst_pen: (f32, String, u64),
    max_segment: f32,
    /// Worst segment-error localization: (meters, child bone, sample).
    worst_seg: (f32, String, u64),
    max_joint_excess: f32,
    /// Worst joint-limit reading, when any excess occurred:
    /// (joint, sample, angle, excess, lo, hi) in radians.
    worst_joint: Option<(String, u64, f32, f32, f32, f32)>,
    max_pose_step: f32,
    drift: f32,
    final_speed: f32,
    final_pelvis_y: f32,
    standing_pelvis_y: f32,
    camera_max_step: f32,
    span_deg: f32,
    reversal: f32,
    hands: &'a [HandVisibility],
    transfers: usize,
}

fn contact_worst(report: &ContactIntervalReport) -> f32 {
    report
        .observations
        .iter()
        .filter_map(|o| o.excess)
        .map(|e| e.0)
        .fold(f32::NEG_INFINITY, f32::max)
}

fn build_checks(
    plan: &EvadeFallPlan,
    outcome: &EvadeFallOutcome,
    d: CheckData,
) -> Vec<ConstraintCheck> {
    let tol = plan.descriptor.tolerances;
    let impact = plan.intent.impact_world_frame;
    let status_of = |r: &ContactIntervalReport| match r.status {
        crate::motion::contact::ContactCheckStatus::Passed => CheckStatus::Pass,
        crate::motion::contact::ContactCheckStatus::Failed => CheckStatus::Fail,
        crate::motion::contact::ContactCheckStatus::Incomplete => CheckStatus::Incomplete,
    };
    let cont_status = if d.camera_max_step <= tol.camera_step_m
        && (170.0..=190.0).contains(&d.span_deg.abs())
        && d.reversal <= 0.5
    {
        CheckStatus::Pass
    } else {
        CheckStatus::Fail
    };
    let natural_ok = d.max_segment <= tol.segment_error_m
        && d.max_penetration <= tol.penetration_m
        && d.max_joint_excess <= tol.joint_limit_tolerance_rad
        && d.max_pose_step <= tol.pose_step_m
        && (!outcome.source.is_simulation() || d.transfers == 1);
    let hands_worst = d
        .hands
        .iter()
        .map(|h| h.worst_fraction)
        .fold(1.0f32, f32::min);
    let hands_status = if d
        .hands
        .iter()
        .all(|h| h.worst_fraction >= tol.hand_visible_fraction_min)
    {
        CheckStatus::Pass
    } else {
        CheckStatus::Fail
    };
    let feet_status = match (status_of(d.foot_l), status_of(d.foot_r)) {
        (CheckStatus::Pass, CheckStatus::Pass) => CheckStatus::Pass,
        (CheckStatus::Fail, _) | (_, CheckStatus::Fail) => CheckStatus::Fail,
        _ => CheckStatus::Incomplete,
    };
    let remain_ok = d.body_support_worst <= tol.support_gap_m
        && d.drift <= tol.settle_drift_m
        && d.final_speed <= tol.settle_speed_mps
        && d.final_pelvis_y <= 0.55 * d.standing_pelvis_y;
    let remain_status = if remain_ok {
        CheckStatus::Pass
    } else {
        CheckStatus::Fail
    };
    let source_note = if outcome.source.is_simulation() {
        "simulated transition (directed + dynamic)".to_string()
    } else {
        "directed fallback bake — NOT a simulation".to_string()
    };
    // SAI-207 localization: every failing sub-measure names its
    // joint/bone/body and sample, so a failure is evidence, not
    // an aggregate expectation.
    let joint_note = match &d.worst_joint {
        Some((joint, sample, angle, _excess, lo, hi)) => format!(
            "worst joint-limit excess at {joint} sample {sample}: {:.1} deg vs authored [{:.1}, {:.1}] deg",
            angle.to_degrees(),
            lo.to_degrees(),
            hi.to_degrees()
        ),
        None => "no joint-limit excess on any sample".to_string(),
    };
    let seg_note = format!(
        "worst segment {} sample {} ({:.2e} m)",
        d.worst_seg.1, d.worst_seg.2, d.worst_seg.0
    );
    let pen_note = if d.max_penetration > 0.0 {
        format!(
            "worst penetration {} sample {} ({:.4} m)",
            d.worst_pen.1, d.worst_pen.2, d.worst_pen.0
        )
    } else {
        "no penetration".to_string()
    };
    vec![
        ConstraintCheck {
            id: ConstraintId::ContinuousCamera,
            name: ConstraintId::ContinuousCamera.name(),
            status: cont_status,
            evidence_scope: "rehearsal_eye_path_all_144_locals_and_azimuth_over_hold_window",
            human_review_required: false,
            detail: format!(
                "one shot, no cut; max eye step {:.4} m (tol {:.2}), signed azimuth span {:.2} deg over hold {}, worst reversal {:.3} deg",
                d.camera_max_step,
                tol.camera_step_m,
                d.span_deg,
                HOLD_UNTIL - HOLD_FROM,
                d.reversal
            ),
            worst: Some(d.camera_max_step),
            threshold: Some(tol.camera_step_m),
        },
        ConstraintCheck {
            id: ConstraintId::NaturalBodyMotion,
            name: ConstraintId::NaturalBodyMotion.name(),
            status: if natural_ok {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            evidence_scope: "track_affines_all_96_samples_segment_jointlimit_penetration_pose_step_plus_transfer_count",
            human_review_required: true,
            detail: format!(
                "segment err {:.2e} m (tol {:.3}), joint excess {:.4} rad (tol {:.2}), penetration {:.4} m (tol {:.2}), pose step {:.4} m (tol {:.2}), transfers {}; {}; {}; {}; {}; perceived naturalness is human review, never inferred from limits",
                d.max_segment,
                tol.segment_error_m,
                d.max_joint_excess,
                tol.joint_limit_tolerance_rad,
                d.max_penetration,
                tol.penetration_m,
                d.max_pose_step,
                tol.pose_step_m,
                d.transfers,
                joint_note,
                seg_note,
                pen_note,
                source_note
            ),
            worst: Some(d.max_segment),
            threshold: Some(tol.segment_error_m),
        },
        ConstraintCheck {
            id: ConstraintId::VisibleHands,
            name: ConstraintId::VisibleHands.name(),
            status: hands_status,
            evidence_scope: "draw_with_instance_raster_for_fore_parts_over_hold_locals_36_84",
            human_review_required: false,
            detail: format!(
                "worst visible fraction {:.3} (min {:.2}); {}",
                hands_worst,
                tol.hand_visible_fraction_min,
                d.hands
                    .iter()
                    .map(|h| format!(
                        "{} worst {:.3} at local {} ({} px isolated)",
                        h.anchor, h.worst_fraction, h.worst_local, h.worst_isolated_px
                    ))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            worst: Some(hands_worst),
            threshold: Some(tol.hand_visible_fraction_min),
        },
        ConstraintCheck {
            id: ConstraintId::GroundedFeet,
            name: ConstraintId::GroundedFeet.name(),
            status: feet_status,
            evidence_scope: "sai168_pair_intervals_foot_boxes_vs_ground_slab_world_0_to_impact",
            human_review_required: false,
            detail: format!(
                "foot-l worst excess {:.4} m, foot-r {:.4} m (support tol {:.2} m) over world [0, {}); impact releases support",
                contact_worst(d.foot_l),
                contact_worst(d.foot_r),
                tol.support_gap_m,
                impact
            ),
            worst: Some(contact_worst(d.foot_l).max(contact_worst(d.foot_r))),
            threshold: Some(tol.support_gap_m),
        },
        ConstraintCheck {
            id: ConstraintId::RemainGrounded,
            name: ConstraintId::RemainGrounded.name(),
            status: remain_status,
            evidence_scope: "body_min_clearance_last12_plus_drift_speed_height",
            human_review_required: false,
            detail: format!(
                "body support worst closest-clearance {:.4} m (tol {:.2}), last-12 height drift {:.4} m (tol {:.2}), final speed {:.4} m/s (tol {:.2}), final pelvis y {:.3} m vs standing {:.3} m — no return to standing admitted",
                d.body_support_worst,
                tol.support_gap_m,
                d.drift,
                tol.settle_drift_m,
                d.final_speed,
                tol.settle_speed_mps,
                d.final_pelvis_y,
                d.standing_pelvis_y
            ),
            worst: Some(d.body_support_worst.max(d.drift)),
            threshold: Some(tol.support_gap_m),
        },
    ]
}

/// Replay verification result (AC5): rigid part identities,
/// root-motion agreement and the explicit skinning limit.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplayVerification {
    /// Track body identifiers in stored order.
    pub body_ids: Vec<String>,
    /// Skin deformation support (explicitly unsupported).
    pub skin_deformation: &'static str,
    /// Largest pelvis world error between the assembly
    /// resolution and the track samples, meters.
    pub root_motion_max_error_m: f32,
    /// Largest bone world error over the seek sweep, meters.
    pub pose_max_error_m: f32,
    /// Seek frames checked, in the order checked (repeated
    /// seeks included to prove order independence).
    pub seeks: Vec<u32>,
}

/// Verifies that `track` replays on `assembly` for this
/// plan's actor (AC5): bake identity must match the expected
/// input digest, the assembly rig must be the plan rig, its
/// motion track must be this track, every bone host must
/// carry the Lur actor identity, and the track body ids must
/// be exactly the rig's bone+attachment ids. Any mismatch is
/// refused with [`REPLAY_MISMATCH`] naming the datum —
/// mismatched actor/rig/bake never resolves silently. Pose
/// agreement is then measured through the native consumer
/// (`resolve_at`) at out-of-order seek frames; pivots are
/// the rig's declared zero pivots, under which the resolved
/// pivot point coincides with the bone origin. Skinning is
/// unsupported and reported, never implied.
pub fn verify_replay(
    plan: &EvadeFallPlan,
    assembly: &Assembly,
    track: &MotionTrack,
    expected_input_digest: &str,
) -> Result<ReplayVerification, EvadeFallError> {
    let refuse = |datum: &str, message: String| {
        EvadeFallError::at(REPLAY_MISMATCH, message, datum.to_string())
    };
    if track.input_digest() != expected_input_digest {
        return Err(refuse(
            "bake.input_digest",
            format!(
                "bake identity {} does not match expected {}; refusing replay",
                track.input_digest(),
                expected_input_digest
            ),
        ));
    }
    let Some(rig) = &assembly.rig else {
        return Err(refuse(
            "rig",
            "assembly declares no rig; refusing track replay".into(),
        ));
    };
    if rig != &plan.rig {
        return Err(refuse(
            "rig",
            "assembly rig differs from the plan rig; refusing replay".into(),
        ));
    }
    let Some(embedded) = &assembly.motion_track else {
        return Err(refuse(
            "bake",
            "assembly carries no motion track; refusing replay".into(),
        ));
    };
    if embedded.track().input_digest() != track.input_digest() {
        return Err(refuse(
            "bake",
            "assembly motion track is a different bake; refusing replay".into(),
        ));
    }
    for bone in &plan.rig.bones {
        let host = assembly.instances.iter().find(|i| i.id == bone.instance);
        match host {
            Some(h) if h.actor.as_deref() == Some(ACTOR_ID) => {}
            Some(h) => {
                return Err(refuse(
                    "actor",
                    format!(
                        "bone host {} declares actor {:?}, expected {}; refusing replay",
                        h.id, h.actor, ACTOR_ID
                    ),
                ));
            }
            None => {
                return Err(refuse(
                    "rig",
                    format!("assembly is missing bone host instance {}", bone.instance),
                ));
            }
        }
    }
    let mut expected: Vec<String> = plan
        .rig
        .bones
        .iter()
        .map(|b| b.id.as_str().to_string())
        .collect();
    expected.extend(
        plan.rig
            .attachments
            .iter()
            .map(|a| a.id.as_str().to_string()),
    );
    let stored = track.header().body_ids.clone();
    // A simulated track also stores the fixed ground body;
    // every rig part must be present and nothing else may
    // ride along.
    let extra: Vec<&String> = stored
        .iter()
        .filter(|id| !expected.contains(id) && id.as_str() != "ground")
        .collect();
    let missing: Vec<&String> = expected.iter().filter(|id| !stored.contains(id)).collect();
    if !extra.is_empty() || !missing.is_empty() {
        return Err(refuse(
            "rig.body_ids",
            format!(
                "track bodies {:?} do not match rig parts {:?} (extra {:?}, missing {:?}); refusing replay",
                stored, expected, extra, missing
            ),
        ));
    }
    // Seek sweep: out of order, with one repeated frame.
    let seeks: Vec<u32> = vec![LAST_WORLD, 0, DODGE_WORLD, 60, SETTLE_WORLD, DODGE_WORLD];
    let mut root_err = 0.0f32;
    let mut pose_err = 0.0f32;
    let mut first_worlds: BTreeMap<u32, BTreeMap<String, Vec3>> = BTreeMap::new();
    for frame_no in &seeks {
        let resolved = crate::modules::resolve_at(assembly, *frame_no);
        let sample = track.sample_exact(u64::from(*frame_no))?;
        let mut worlds = BTreeMap::new();
        for bone in &plan.rig.bones {
            let r = resolved
                .iter()
                .find(|r| r.id == bone.instance)
                .ok_or_else(|| {
                    refuse(
                        "rig",
                        format!("resolved scene misses host {}", bone.instance),
                    )
                })?;
            worlds.insert(bone.instance.clone(), r.world);
            if let Some(state) = sample.body(bone.id.as_str()) {
                let err = (r.world - Vec3::from_array(state.translation)).length();
                pose_err = pose_err.max(err);
                if bone.id.as_str() == "pelvis" {
                    root_err = root_err.max(err);
                }
            }
        }
        if let Some(first) = first_worlds.get(frame_no) {
            if first != &worlds {
                return Err(refuse(
                    "pose",
                    "repeated seek changed the resolved pose".into(),
                ));
            }
        } else {
            first_worlds.insert(*frame_no, worlds);
        }
    }
    Ok(ReplayVerification {
        body_ids: track.header().body_ids.clone(),
        skin_deformation: SKIN_SUPPORT,
        root_motion_max_error_m: root_err,
        pose_max_error_m: pose_err,
        seeks,
    })
}
