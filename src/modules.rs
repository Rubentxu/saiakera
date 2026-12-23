//! Editable assembly of modules and their beacons.
//!
//! A scene declares opaque pieces with their size in meters, instances that
//! may share shape and parent-child unions. When resolving the scene each
//! beacon keeps its parent's position: moving the platform also moves
//! its light and leaves its identifier intact.
//!
//! An instance may also declare an explicit rigid trajectory:
//! local position keys per world-clock frame ([`Key`]).
//! [`resolve_at`] samples the pose of a concrete frame as a pure function
//! of that integer, with no accumulated state, so the order in which
//! shots are read changes no pose; [`resolve`] keeps the static v1 pose
//! (`position`) for scenes without trajectories. Trajectory keys are
//! sorted and deduplicated once per scene preparation ([`PreparedScene`],
//! SAI-110) and the prepared keys are reused by every later sample, so
//! multi-frame sampling pays the normalization a single time.
//!
//! SAI-070 adds optional per-node rotation/scale/pivot
//! ([`transforms::LocalTransform`]) and semantic actor/part
//! identity ([`transforms`]) beside that translation: a parent's
//! rotation now propagates to its children, while a document
//! declaring neither field resolves exactly as v1 did. There is
//! still no rigid-body engine or skeletal animation here.
//!
//! ## Articulated authoring (SAI-107)
//!
//! A scene may additionally declare a typed rig
//! ([`crate::motion::rig::Rig`]) over its existing instances
//! and exactly one pose source for it: an action clip
//! ([`ClipBinding`]: a [`crate::motion::clip::ClipDef`] plus
//! the world-clock rate that addresses it in frames) or a
//! sealed motion track ([`MotionTrackDocument`]). Resolution
//! stays the single canonical fold above — no second scene
//! graph and no second engine: at a world-clock frame the
//! clip is sampled and SAI-085 forward kinematics evaluated
//! (or the stored track read), and each bone host's local
//! affine is replaced by its FK local (joint rotation about
//! the bone pivot over the rest translation, limits clamped
//! by the rig) before the usual parent composition, so
//! non-host descendants and rigid attachments follow through
//! the same resolver every surface (CLI, rehearsal encoding,
//! preview measurement) already consumes. The clip root
//! offset is composed exactly once into the rig roots under
//! `ClipOwned` (identity under `External`, where the caller
//! owns root placement through the root host's static
//! `position`). A track answers frames inside its stored
//! window exactly and holds its end samples outside it, the
//! same reserve a trajectory applies beyond its keys. Bone
//! hosts therefore declare no trajectory and no
//! rotation/scale transform of their own — articulation owns
//! their locals — while documents declaring none of the new
//! fields resolve bit-identically to v1. The static
//! [`resolve`] pose of an articulated scene is the rig rest
//! pose (neutral joints, attachments bound), which the
//! validation constraints keep equal to the SAI-070 fold of
//! the declared positions and pivots. The `--move` edit
//! refuses rig-owned instances (bone hosts and attachment
//! instances) with [`RIG_OWNED_MOVE`] instead of reporting a
//! displacement that resolution would overwrite (SAI-139);
//! free instances — including non-host descendants of bone
//! hosts — still move normally.
//!
//! ## Subject identity (SAI-108)
//!
//! One vocabulary for "subject" across validation, the preview
//! renderer and the planner evidence layer (SAI-077):
//!
//! | Term | Meaning | Declared by |
//! |---|---|---|
//! | Actor / character | Narrative identity (SAI-070 `actor`) | `Instance.actor`, defaulting to the instance id |
//! | Instance / part | Renderable piece (`Instance.id`, `Instance.part`) | `Instance.id` |
//! | Declared subject | `Assembly.subject`: actor identity, or a legacy instance id naming that instance's actor | `Assembly.subject` |
//! | Measured subject | Union of every part of the resolved actor (SAI-091 mask-collapse semantics) | [`draw_with`] / [`transforms::measure_group`] |
//!
//! Resolution ([`resolve_subject`]) is deterministic: parts
//! whose actor equals the declared subject win first; otherwise
//! a declared instance id expands to the union of its actor's
//! parts. A single-part actor therefore measures exactly its
//! one legacy instance — byte-identical verdicts for v1 scenes
//! — while a multi-part character (a procedural humanoid's
//! pelvis, torso, limbs, …) is measured as a whole, so its own
//! parts can never occlude it in its own verdict. Parts of the
//! same actor are never reported as occluders of the subject.
//! Per-instance measurement stays available explicitly through
//! [`draw_with_instance`] for callers that mean one renderable
//! part, and the camera `target_actor` keeps its point-anchor
//! reading: an instance id anchors at that instance, an actor
//! identity anchors at its first part
//! ([`transforms::actor_world`]). The documented anchor of a
//! resolved subject is that same first part: rehearsal cut
//! centers, tracking/orbital camera anchors (by actor identity)
//! and key-sample screen positions all read it through
//! [`subject_anchor`], so they never diverge from the measured
//! union's identity. Explicit inspection of one renderable
//! part stays a separate surface ([`draw_with_instance`]).
//!
//! The epistemology chain is preserved end to end and never
//! short-circuited: Declared (`Assembly.subject`) ->
//! Resolved ([`resolve_subject`], admission in
//! [`Assembly::validate`]) -> Observed (pixels hit in
//! [`draw_with`]) -> Measured ([`Measurement`], provenance
//! `Measured`) -> Evaluated (SAI-077 verdicts in
//! `crate::planner::evidence`, which judge observations and
//! report `Pass`/`Fail`/`Unknown`/`Inapplicable`). Declaring
//! or resolving a subject proves no render, and a measurement
//! is not an approval.
use crate::geometry::Radian;
use crate::motion::bake::{BakeLimits, MotionTrack};
use crate::motion::clip::ClipDef;
use crate::motion::rig::{Pose, Rig};
use crate::planner::{Diagnostic, Provenance};
use crate::render::{Appearance, AppearanceView, grade, simplified_water};
use crate::scene::{H, Meter, W};
use glam::{Vec3, vec3};
use jpeg_encoder::{ColorType, Encoder, EncodingError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs;

/// Full editable 3D rehearsal (SAI-014): scene with trajectories,
/// interval montage and camera per shot to MP4 with manifest.
pub mod rehearsal;

/// Blind package and viewer response (SAI-017): bounded first
/// projection, capture before delivering the rest and
/// later comparison, with no geometric verdicts. Declared
/// here —not in `main.rs`, reserved to SAI-026's parallel wave—;
/// CLI wiring remains as next step after that integration.
#[allow(dead_code)]
pub mod blind;

/// Local assembly with shot substitution and recovery of the
/// previous one (SAI-035): segment manifest with identity and fingerprint
/// per source, honest FFmpeg export (reused/re-encoded) and
/// join review with the `received` comparator. Declared
/// here —not in `main.rs`, reserved to the budget parallel wave
/// (SAI-032)—, same precedent as `blind`; CLI wiring remains
/// as next step after that integration.
#[allow(dead_code)]
pub mod assembly;

/// Environment replacement keeping the interior (SAI-030):
/// registered material with provenance and license, local
/// composition with proportional mask and new background (exact interior
/// before compression and after decoding a lossless output),
/// explicit temporal correspondence at different rates and
/// external export disabled without material authorization.
/// Declared here, same precedent as `assembly` and `blind`; the
/// `environment` command in `main.rs` wires it (compose/export).
#[allow(dead_code)]
pub mod environment;

/// Hierarchical transforms, pivots and semantic part identity
/// (SAI-070): local TRS beside the legacy `position`, explicit
/// pivots, actor identity separated from renderable parts, and
/// bounded deterministic composition in the canonical resolver.
pub mod transforms;

pub use transforms::{Affine3, LocalTransform};

/// Bounded opaque indexed-mesh view (SAI-163): real mesh
/// triangles under a resolved instance's affine, drawn to a
/// native still with matching ID, depth and normal buffers
/// through the resolved camera. Separate from the primitive
/// `draw_with` path above, which is unchanged: mesh coverage
/// is its own observation and never enters a Puerto measure.
pub mod meshview;

/// Identifier of the editable scene schema.
pub const SCHEMA: &str = "saiakera.modulos.v1";

/// The scene cannot be read or does not match the contract.
pub const INVALID_SCENE: &str = "invalid_scene";
/// Two instances declare the same identifier.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// A dimension is missing, negative or not a finite number.
pub const INVALID_DIMENSION: &str = "invalid_dimension";
/// The union declares a parent that does not exist.
pub const MISSING_PARENT: &str = "missing_parent";
/// The unions form a cycle.
pub const PARENT_CYCLE: &str = "parent_cycle";
/// The scene does not declare the requested instance.
pub const UNKNOWN_INSTANCE: &str = "unknown_instance";
/// The command arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The camera is inside a solid volume of the scene (SAI-013).
pub const CAMERA_INSIDE_SOLID: &str = "camera_inside_solid";
/// Two keys declare contradictory positions in the same frame (SAI-012).
pub const CONTRADICTORY_KEY: &str = "contradictory_key";
/// The `--move` target is rig-owned (bone host or attachment
/// instance): forward kinematics owns its pose, so the edit
/// would be silently overwritten at resolution (SAI-139).
pub const RIG_OWNED_MOVE: &str = "rig_owned_move";

/// Margin within which two hits count as the same point, in meters.
const TIE_TOLERANCE: f32 = 1.0e-4;
/// Water level in the scene plane, in meters.
const WATER_Y: f32 = -0.55;

/// Scene error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct SceneError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `instances[2].parent`.
    pub path: Option<String>,
}
impl SceneError {
    fn with_path(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    fn without_path(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
}
impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for SceneError {}
impl Serialize for SceneError {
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

/// Shape of an opaque piece.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Opaque box with sides in meters.
    Box,
    /// Opaque sphere with radius in meters.
    Sphere,
}

/// Instance of a piece in the scene.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    /// Unique identifier of the instance.
    pub id: String,
    /// Shape of the piece.
    pub form: Form,
    /// Box sides in meters, in [x, y, z].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 3]>,
    /// Sphere radius in meters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Local position in meters: on the parent if declared, in the world if not.
    pub position: [f32; 3],
    /// Parent of the union.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Rigid trajectory on the world clock (SAI-012). Without it the
    /// instance always keeps `position`; with it, [`resolve_at`]
    /// interpolates the local position of each frame and `position` stays
    /// as the static v1 pose used by [`resolve`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "trayectoria", alias = "trajectory")]
    pub trajectory: Option<Trajectory>,
    /// Local rotation/scale/pivot (SAI-070). The translation of
    /// the TRS stays `position` (or its trajectory sample), so a
    /// document without this field is exactly the v1 node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<LocalTransform>,
    /// Semantic actor this renderable part belongs to (SAI-070).
    /// Absent means the instance is its own actor: the identity
    /// defaults to `id`, as in v1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Name of this part within its actor (SAI-070), e.g.
    /// `torso`. `(actor, part)` is unique in a scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// Representation label of this part (SAI-070): `proxy`,
    /// `articulated`, `cinematic` or any scene identifier.
    /// Groundwork for semantic LOD; resolution never branches
    /// geometry on it, so swapping it keeps the actor identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub representation: Option<String>,
}

/// Shape of the segment between one key and the next (SAI-012).
///
/// Each key declares it and it governs the stretch leaving it until the
/// next; the last key's governs no stretch. With `u` between 0 and 1
/// inside the segment, position advances `from + (to - from) * shape(u)`:
/// `desde + (hasta - desde) * forma(u)`:
///
/// - `lineal`: `u`; constant speed in the stretch (published v1 value).
/// - `suave`: `u²(3-2u)`, the v1 smoothing of [`smooth`]; starts and brakes at
///   rest (the modules' convergence, with smooth start and braking).
/// - `acelera`: `u²`; uniform acceleration from rest (the cart starting:
///   zero speed at the key and constant at the stretch's end_sql).
/// - `frena`: `2u-u²`; uniform braking to rest (the cart stopping:
///   constant speed entering and zero at the stretch's end).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Interp {
    /// Linear advance in the frame (published v1 value `lineal`).
    #[default]
    #[serde(rename = "lineal", alias = "linear")]
    Linear,
    /// V1 smoothing: starts and brakes at rest (published v1 value `suave`).
    #[serde(rename = "suave", alias = "smooth")]
    Smooth,
    /// Uniform acceleration from rest: `u²` (published v1 value `acelera`).
    #[serde(rename = "acelera", alias = "accelerates")]
    Accelerates,
    /// Uniform braking to rest: `2u-u²` (published v1 value `frena`).
    #[serde(rename = "frena", alias = "brakes")]
    Brakes,
}
impl Interp {
    /// Fraction of the stretch traveled at `u` (0..=1).
    fn shape(self, u: f32) -> f32 {
        match self {
            Interp::Linear => u,
            Interp::Smooth => smooth(u),
            Interp::Accelerates => u * u,
            Interp::Brakes => 2.0 * u - u * u,
        }
    }
}
fn is_linear(interpolation: &Interp) -> bool {
    *interpolation == Interp::Linear
}

/// A trajectory key: the local position at a world-clock frame (SAI-012).
/// reloj del mundo (SAI-012).
///
/// The frame is the integer index of the full montage (the same clock
/// as the film's `world_origin`), not the take's nor the camera's `u`:
/// sampling a loose take thus keeps speed and phase.
/// Before the first key and after the last, the piece stays at that key's
/// position.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// World-clock frame where the piece occupies `position` (published v1 field).
    #[serde(rename = "fotograma", alias = "frame")]
    pub frame: u32,
    /// Local position in meters, in [x, y, z]: on the parent if there is one.
    #[serde(rename = "posicion", alias = "position")]
    pub position: [f32; 3],
    /// Shape of the stretch to the next key; by default, linear.
    #[serde(default, skip_serializing_if = "is_linear")]
    #[serde(rename = "interp", alias = "interpolation")]
    pub interpolation: Interp,
}

/// Explicit rigid trajectory of an instance (SAI-012): it only translates,
/// never rotates or deforms, so a child beacon follows its platform keeping
/// its exact relative displacement.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Trajectory {
    /// Keys in declared order; sampling sorts them by frame.
    #[serde(rename = "claves", alias = "keys")]
    pub keys: Vec<Key>,
}

/// Cap of keys per trajectory: the full script uses eight.
const MAX_KEYS: usize = 256;

impl Trajectory {
    /// Local position at a world-clock frame.
    ///
    /// Pure function of the received integer: finds the segment containing
    /// it and interpolates it with the shape declared at the starting key.
    /// Before the first key it returns its position and after the last, its own.
    /// An empty trajectory moves nothing: it returns the origin, and the caller
    /// falls back to the static position (validating it is [`Assembly::validate`]'s job).
    ///
    /// This single-shot entry point prepares the keys on every call
    /// (SAI-110). Sampling many frames of one scene should prepare a
    /// [`PreparedScene`] (or a [`PreparedTrajectory`]) once and reuse it:
    /// the prepared keys are normalized exactly as this call normalizes
    /// them, so every sampled position is unchanged.
    pub fn position_at(&self, frame: u32) -> Vec3 {
        PreparedTrajectory::prepare(self).position_at(frame)
    }

    /// Declared frames, in order: the instants [`Assembly::validate`] checks
    /// besides the static pose.
    fn frames(&self) -> impl Iterator<Item = u32> + '_ {
        self.keys.iter().map(|c| c.frame)
    }

    /// Validates the trajectory of instance `i` (SAI-012).
    ///
    /// Two keys in the same frame with different position —or different
    /// interpolation, which changes the next stretch— contradict each other and are
    /// rejected with [`CONTRADICTORY_KEY`] and the second key's path;
    /// an identical duplicate contradicts nothing and sampling merges it.
    fn validate(&self, i: usize, id: &str) -> Result<(), SceneError> {
        let prefix = format!("instances[{i}].trayectoria.claves");
        if self.keys.is_empty() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                format!("The trajectory of {id} declares no keys"),
                &prefix,
            ));
        }
        if self.keys.len() > MAX_KEYS {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                format!(
                    "The trajectory of {id} declares {} keys; the maximum is {MAX_KEYS}",
                    self.keys.len()
                ),
                &prefix,
            ));
        }
        let mut seen: BTreeMap<u32, (&[f32; 3], Interp)> = BTreeMap::new();
        for (j, key) in self.keys.iter().enumerate() {
            for (k, v) in key.position.iter().enumerate() {
                if !v.is_finite() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "The key position is not a finite number",
                        format!("{prefix}[{j}].posicion[{k}]"),
                    ));
                }
            }
            if let Some((preview, previous_interp)) = seen.get(&key.frame)
                && (*preview != &key.position || *previous_interp != key.interpolation)
            {
                return Err(SceneError::with_path(
                    CONTRADICTORY_KEY,
                    format!("Two contradictory keys for {id} at frame {}", key.frame),
                    format!("{prefix}[{j}].fotograma"),
                ));
            }
            seen.insert(key.frame, (&key.position, key.interpolation));
        }
        Ok(())
    }
}

/// Keys of a [`Trajectory`] normalized once for sampling (SAI-110):
/// borrowed references to the declared keys, stably sorted by frame
/// with identical duplicates removed.
///
/// Preparation reproduces, once, the normalization sampling used to redo
/// on every call: order among same-frame keys keeps the declared one
/// (stable sort) and the first identical duplicate wins. Two
/// contradictory keys in the same frame are rejected by
/// [`Trajectory::validate`] before certifying the scene; contradictory
/// keys are retained here in declared order, so sampling an unvalidated
/// trajectory through the prepared keys returns exactly what
/// [`Trajectory::position_at`] returned. The keys borrow the trajectory
/// they prepare, so a prepared trajectory cannot outlive it.
#[derive(Clone, Debug)]
pub struct PreparedTrajectory<'a> {
    keys: Vec<&'a Key>,
}

impl<'a> PreparedTrajectory<'a> {
    /// Normalizes `trajectory`'s declared keys for repeated sampling.
    pub fn prepare(trajectory: &'a Trajectory) -> Self {
        let mut keys: Vec<&Key> = trajectory.keys.iter().collect();
        keys.sort_by_key(|c| c.frame);
        let mut output: Vec<&Key> = Vec::with_capacity(keys.len());
        for key in keys {
            let duplicate = output.last().is_some_and(|preview: &&Key| {
                preview.frame == key.frame
                    && preview.position == key.position
                    && preview.interpolation == key.interpolation
            });
            if !duplicate {
                output.push(key);
            }
        }
        Self { keys: output }
    }

    /// Prepared keys in sampling order: sorted by frame, with no
    /// identical duplicates.
    pub fn keys(&self) -> &[&'a Key] {
        &self.keys
    }

    /// Local position at a world-clock frame, with the semantics of
    /// [`Trajectory::position_at`] over the prepared keys.
    pub fn position_at(&self, frame: u32) -> Vec3 {
        let Some(first) = self.keys.first() else {
            return Vec3::ZERO;
        };
        if frame <= first.frame {
            return Vec3::from_array(first.position);
        }
        for pair in self.keys.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            if frame <= to.frame {
                let u = (frame - from.frame) as f32 / (to.frame - from.frame) as f32;
                return Vec3::from_array(from.position)
                    .lerp(Vec3::from_array(to.position), from.interpolation.shape(u));
            }
        }
        Vec3::from_array(self.keys.last().expect("has keys").position)
    }
}

/// Prepared trajectories of every instance of a scene, aligned with
/// `Assembly::instances` (SAI-110): entry `i` is the prepared trajectory
/// of instance `i`, or `None` when the instance declares none or an
/// empty one (the static `position` then rules, as sampling always did).
struct PreparedTrajectories<'a>(Vec<Option<PreparedTrajectory<'a>>>);

impl<'a> PreparedTrajectories<'a> {
    fn prepare(scene: &'a Assembly) -> Self {
        Self(
            scene
                .instances
                .iter()
                .map(|inst| match &inst.trajectory {
                    Some(trajectory) if !trajectory.keys.is_empty() => {
                        Some(PreparedTrajectory::prepare(trajectory))
                    }
                    _ => None,
                })
                .collect(),
        )
    }

    /// Effective local position of instance `index` at `frame`: its
    /// prepared trajectory sample, or its static `position`.
    fn local_at(&self, index: usize, inst: &Instance, frame: u32) -> Vec3 {
        match &self.0[index] {
            Some(trajectory) => trajectory.position_at(frame),
            None => Vec3::from_array(inst.position),
        }
    }
}

/// A scene with its trajectories prepared once (SAI-110).
///
/// [`PreparedScene::new`] normalizes every declared trajectory a single
/// time; [`PreparedScene::resolve_at`] then resolves any world-clock
/// frame reusing those keys, with results identical to [`resolve_at`].
/// Multi-frame loops should prepare once instead of paying the
/// normalization per frame; the stateless [`resolve_at`] prepares once
/// per resolution (shared by the locals and the published `local` of
/// each instance), [`Assembly::validate`] prepares once for its
/// whole key-frame sweep, and the rehearsal prepares once for its
/// validation and encoding sweeps (SAI-124).
pub struct PreparedScene<'a> {
    scene: &'a Assembly,
    trajectories: PreparedTrajectories<'a>,
}

impl<'a> PreparedScene<'a> {
    /// Prepares the trajectories of `scene` for repeated sampling.
    pub fn new(scene: &'a Assembly) -> Self {
        Self {
            scene,
            trajectories: PreparedTrajectories::prepare(scene),
        }
    }

    /// The scene this preparation belongs to.
    pub fn scene(&self) -> &'a Assembly {
        self.scene
    }

    /// Prepared trajectory of instance `instance`, if it declares a
    /// non-empty one.
    pub fn trajectory(&self, instance: usize) -> Option<&PreparedTrajectory<'a>> {
        self.trajectories.0[instance].as_ref()
    }

    /// Resolves the scene at a world-clock frame reusing the prepared
    /// keys; identical to [`resolve_at`] on [`PreparedScene::scene`].
    pub fn resolve_at(&self, frame: u32) -> Vec<Resolved> {
        resolve_core(
            self.scene,
            Some(frame),
            None,
            Some(&self.trajectories),
            false,
        )
        .expect("no context, no abort")
    }

    /// Prepared resolution under a shared operation context
    /// (SAI-145): the same prepared keys and the same core as
    /// [`PreparedScene::resolve_at`], with the context charging
    /// one unit per scene node exactly as
    /// [`resolve_at_with_context`] does, so preparation and
    /// budget/cancellation share one resolution path. Unvalidated
    /// articulations keep the documented legacy fallback of the
    /// plain entry points; use
    /// [`PreparedScene::resolve_at_checked_with_context`] when a
    /// declared rig/clip/track must never fall back silently.
    pub fn resolve_at_with_context(
        &self,
        frame: u32,
        ctx: &crate::operation::OperationContext,
    ) -> Result<Vec<Resolved>, SceneError> {
        resolve_core(
            self.scene,
            Some(frame),
            Some(ctx),
            Some(&self.trajectories),
            false,
        )
    }

    /// Prepared resolution that never substitutes a rest or legacy
    /// pose for a declared articulation it cannot evaluate
    /// (SAI-145): a rig with a clip, a motion track, or wrong-kind
    /// pose channels that fail rig/clip evaluation returns the
    /// evaluator's stable code instead of the plain resolver's
    /// documented reserve. Scenes without a rig, and rigs with no
    /// pose source (the legitimately static rest pose), resolve
    /// exactly as [`PreparedScene::resolve_at`] does.
    pub fn resolve_at_checked(&self, frame: u32) -> Result<Vec<Resolved>, SceneError> {
        resolve_core(
            self.scene,
            Some(frame),
            None,
            Some(&self.trajectories),
            true,
        )
    }

    /// [`PreparedScene::resolve_at_checked`] under a shared
    /// operation context: strict articulation evaluation and the
    /// per-node budget/cancellation charge on the same prepared
    /// resolution path (SAI-145).
    pub fn resolve_at_checked_with_context(
        &self,
        frame: u32,
        ctx: &crate::operation::OperationContext,
    ) -> Result<Vec<Resolved>, SceneError> {
        resolve_core(
            self.scene,
            Some(frame),
            Some(ctx),
            Some(&self.trajectories),
            true,
        )
    }
}

impl Instance {
    /// Local position of the instance at a world-clock frame (SAI-012):
    /// interpolated by its trajectory if declared and non-empty, its static
    /// `position` otherwise.
    pub fn position_at(&self, frame: u32) -> Vec3 {
        match &self.trajectory {
            Some(trajectory) if !trajectory.keys.is_empty() => trajectory.position_at(frame),
            _ => Vec3::from_array(self.position),
        }
    }
}

/// Largest admitted clip world-clock rate, in frames per
/// second (SAI-107): the rate only addresses clip time from
/// the integer world frame, so a generous bound keeps the
/// conversion exact-looking without admitting nonsense.
pub const MAX_FRAMES_PER_SECOND: f32 = 1000.0;
/// Clip world-clock rate of a binding that declares none:
/// the 24 fps montage rate the v1 examples use.
pub const DEFAULT_FRAMES_PER_SECOND: f32 = 24.0;

fn default_frames_per_second() -> f32 {
    DEFAULT_FRAMES_PER_SECOND
}

/// Clip pose source of an articulated scene (SAI-107): the
/// action clip plus the world-clock rate addressing it.
/// [`resolve_at`] samples the clip at `frame /
/// frames_per_second` seconds — the same world clock
/// trajectories use, never a shot-local clock — so sampling
/// any frame in any order gives the same pose.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipBinding {
    /// Action clip driving the scene rig (SAI-075 data).
    pub clip: ClipDef,
    /// World-clock frames per second addressing the clip;
    /// finite and in `(0, 1000]`. Absent means
    /// [`DEFAULT_FRAMES_PER_SECOND`].
    #[serde(default = "default_frames_per_second")]
    pub frames_per_second: f32,
}

/// Sealed motion track embedded as authored scene data
/// (SAI-107): the replay pose source of an articulated
/// scene. The wire shape is exactly the track's canonical
/// document (SAI-089/104), so a track published by
/// `MotionTrack::publish` travels unchanged; the wrapper
/// exists because the track type carries no JSON Schema,
/// and the schema published for this field is honestly
/// generic. Ingress runs the track's own frontier
/// ([`MotionTrack::from_bytes`] under the default bake
/// limits), so no invalid track parses; [`Assembly::validate`]
/// adds the referential checks (rig coverage, windows).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct MotionTrackDocument(pub MotionTrack);

impl<'de> Deserialize<'de> for MotionTrackDocument {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let bytes = serde_json::to_vec(&value).map_err(serde::de::Error::custom)?;
        MotionTrack::from_bytes(&bytes, &BakeLimits::default())
            .map(MotionTrackDocument)
            .map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for MotionTrackDocument {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("MotionTrackDocument")
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        serde_json::Value::json_schema(generator)
    }
}

impl MotionTrackDocument {
    /// The sealed track this document carries.
    pub fn track(&self) -> &MotionTrack {
        &self.0
    }
}

/// Joined road between the two shores.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Road {
    /// Road ends in meters over X.
    pub x_limits: [f32; 2],
    /// Road ends in meters over Z.
    pub z_limits: [f32; 2],
}

/// Camera movement in the rehearsal (SAI-013). Only these three, on rigid
/// bodies: the declaration does not animate the world, it only chooses from
/// where to look when sampling instant `u` with [`camera_at`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CameraMode {
    /// The camera does not move: constant `eye` and target.
    #[default]
    #[serde(rename = "fija", alias = "fixed")]
    Fixed,
    /// The eye travels from `eye` to `eye_end` with constant target (point or actor).
    Travelling,
    /// The eye travels from `eye` to `eye_end` always looking at the target actor.
    /// Requires `target_actor`.
    #[serde(rename = "seguimiento", alias = "tracking")]
    Tracking,
    /// The eye orbits the anchor (point target or `target_actor`):
    /// `eye` and `eye_end` are the orbit endpoints relative to the
    /// anchor, interpolated in radius/azimuth/elevation by
    /// [`camera_at`] (SAI-076; typed form: [`OrbitSpec`]) along the
    /// shortest arc between the endpoints. On a rehearsal shot
    /// camera the authored form ([`AuthoredOrbit`], SAI-149) takes
    /// this mode instead: it declares direction and angular span
    /// explicitly — a full turn included — over a local-frame
    /// window, and [`camera_at`] rejects it because the window
    /// lives on the shot camera, not on this base camera.
    /// Requires `eye_end`, or an authored orbit on the shot camera.
    Orbital,
    /// The eye and target follow the declared [`CameraPath`] keys
    /// on the rehearsal shot camera (SAI-148): neither an endpoint
    /// pair nor a shortest arc can reproduce a radius that moves
    /// inward and outward while the target moves. Sampled with
    /// [`camera_at_with_path`]; [`camera_at`] rejects it because
    /// the keys live on the shot camera, not on this base camera.
    /// Requires `path` on the shot camera and forbids `eye_end`
    /// and `target_actor`.
    Path,
}
impl CameraMode {
    /// Stable name of the mode, for the report (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            CameraMode::Fixed => "fija",
            CameraMode::Travelling => "travelling",
            CameraMode::Tracking => "seguimiento",
            CameraMode::Orbital => "orbital",
            CameraMode::Path => "path",
        }
    }
}

/// Preview camera.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// Camera position in meters. In travelling and tracking it is the
    /// initial end, at `u = 0`.
    pub eye: [f32; 3],
    /// Final end of the eye, at `u = 1`. Only with travelling or tracking mode;
    /// in fixed it is surplus and rejected (published v1 values).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eye_end: Option<[f32; 3]>,
    /// Point the camera looks at, in meters. Point target: it rules if no
    /// `target_actor` is declared.
    pub target: [f32; 3],
    /// Target actor: point anchor of the camera. An instance id
    /// anchors at that instance (the legacy reading); an actor
    /// identity with no such instance anchors at the actor's
    /// first part ([`transforms::actor_world`]). It prevails
    /// over `target` when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_actor: Option<String>,
    /// Vertical field of view in degrees.
    #[serde(default = "default_fov")]
    pub fov_deg: f32,
    /// Vertical axis of the camera; by default, the world Y axis. If parallel
    /// to the gaze the documented reserve of [`ResolvedCamera::new`] applies and the report signals it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<[f32; 3]>,
    /// Camera movement; by default, fixed (published v1 value).
    #[serde(default)]
    #[serde(rename = "modo", alias = "mode")]
    pub mode: CameraMode,
}
fn default_fov() -> f32 {
    38.0
}

/// Typed orbital camera control (SAI-076): the camera orbits a
/// declared anchor — a point target or a `target_actor` — at a
/// declared radius, with azimuth and elevation interpolating
/// between the start and end values along the same smoothed `u`
/// the travelling modes use ([`smooth`]). Radius is a [`Meter`],
/// angles are [`Radian`] (the SAI-043 typed units), never bare
/// floats of the wrong kind. An absent `*_end` holds its start
/// value: a fixed-angle orbit around a moving anchor, or a static
/// offset around a frozen one.
///
/// Convention: right-handed, `up` is the orbit axis (the camera's
/// declared `up`, world Y by default). Azimuth 0 looks along the
/// projection of world `+Z` on the plane perpendicular to `up`
/// (world `+X` when `up` is parallel to `Z`); azimuth grows toward
/// `up × d0`. Elevation is the angle above that plane, bounded to
/// ±85° so the gaze is never parallel to `up` and the stable-up
/// reserve of [`ResolvedCamera::new`] is never needed on an orbit.
/// Azimuth span is bounded to one full turn per shot; the typed
/// form may declare `azimuth_end = azimuth + 2π` for it, while the
/// endpoint-derived form ([`OrbitSpec::from_endpoints`], used by
/// [`camera_at`] in [`CameraMode::Orbital`]) takes the shortest way.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrbitSpec {
    /// Distance from the anchor, in meters (`0 < radius <= 1000`).
    pub radius: Meter,
    /// Final radius; absent holds `radius`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius_end: Option<Meter>,
    /// Start azimuth around `up`, in radians (any finite value;
    /// sin/cos make it periodic and deterministic).
    pub azimuth: Radian,
    /// Final azimuth; absent holds `azimuth`. The span
    /// `|azimuth_end - azimuth|` may not exceed one full turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub azimuth_end: Option<Radian>,
    /// Start elevation above the plane perpendicular to `up`, in
    /// radians, within ±85°.
    pub elevation: Radian,
    /// Final elevation; absent holds `elevation`. Same bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_end: Option<Radian>,
}
impl OrbitSpec {
    /// Largest admitted orbit radius, in meters.
    pub const MAX_RADIUS_METERS: f32 = 1000.0;
    /// Largest admitted |elevation|: 85°, the stable-up bound.
    pub const MAX_ELEVATION: Radian = Radian(1.483_529_9);

    /// A static orbit: constant radius, azimuth and elevation.
    pub fn new(radius: Meter, azimuth: Radian, elevation: Radian) -> Self {
        Self {
            radius,
            radius_end: None,
            azimuth,
            azimuth_end: None,
            elevation,
            elevation_end: None,
        }
    }

    /// An arc orbit (SAI-149): constant radius and elevation while
    /// the azimuth sweeps the caller's signed `yaw_span` from
    /// `azimuth` — the direction and the span are selected
    /// explicitly, never shortened to the nearest equivalent
    /// endpoint (`azimuth_end = azimuth + yaw_span`, so a full
    /// turn declares `±2π` and returns to the start position
    /// through the opposite quarter-turn positions). Bounds stay
    /// with [`OrbitSpec::validate`]: `|yaw_span|` may not exceed
    /// one full turn per shot.
    pub fn arc(radius: Meter, azimuth: Radian, elevation: Radian, yaw_span: Radian) -> Self {
        Self {
            radius,
            radius_end: None,
            azimuth,
            azimuth_end: Some(Radian(azimuth.0 + yaw_span.0)),
            elevation,
            elevation_end: None,
        }
    }

    /// Validates the typed bounds (finite, radius in `(0, 1000]`,
    /// elevation within ±85°, azimuth span within one turn) with
    /// the datum path. [`INVALID_DIMENSION`] on failure.
    pub fn validate(&self, path: &str) -> Result<(), SceneError> {
        let bad = |message: &str, datum: &str| {
            SceneError::with_path(INVALID_DIMENSION, message, format!("{path}.{datum}"))
        };
        let check_radius = |radius: Meter, datum: &str| -> Result<(), SceneError> {
            if !radius.0.is_finite() || radius.0 <= 0.0 || radius.0 > Self::MAX_RADIUS_METERS {
                Err(bad(
                    "The orbit radius must be a finite number in (0, 1000] meters",
                    datum,
                ))
            } else {
                Ok(())
            }
        };
        check_radius(self.radius, "radius")?;
        if let Some(end) = self.radius_end {
            check_radius(end, "radius_end")?;
        }
        if !self.azimuth.is_finite() {
            return Err(bad("The orbit azimuth must be finite", "azimuth"));
        }
        if let Some(end) = self.azimuth_end {
            if !end.is_finite() {
                return Err(bad("The orbit azimuth end must be finite", "azimuth_end"));
            }
            if (end.0 - self.azimuth.0).abs() > std::f32::consts::TAU {
                return Err(bad(
                    "The orbit azimuth span may not exceed one full turn",
                    "azimuth_end",
                ));
            }
        }
        let check_elevation = |elevation: Radian, datum: &str| -> Result<(), SceneError> {
            if !elevation.is_finite() || elevation.0.abs() > Self::MAX_ELEVATION.0 {
                Err(bad(
                    "The orbit elevation must be finite and within \u{00b1}85\u{00b0}",
                    datum,
                ))
            } else {
                Ok(())
            }
        };
        check_elevation(self.elevation, "elevation")?;
        if let Some(end) = self.elevation_end {
            check_elevation(end, "elevation_end")?;
        }
        Ok(())
    }

    /// Interpolated `(radius, azimuth, elevation)` at instant `u`
    /// in `[0, 1]`, with the travelling modes' smoothing; exact at
    /// both ends. Pure function of `u`: random access is safe.
    fn params_at(&self, u: f32) -> (f32, f32, f32) {
        let s = smooth(u);
        let lerp = |from: f32, to: Option<f32>| from + (to.unwrap_or(from) - from) * s;
        (
            lerp(self.radius.0, self.radius_end.map(|m| m.0)),
            lerp(self.azimuth.0, self.azimuth_end.map(|a| a.0)),
            lerp(self.elevation.0, self.elevation_end.map(|e| e.0)),
        )
    }

    /// Eye position at instant `u` of the orbit around `anchor`,
    /// under the camera's declared up axis (`None` = world Y, the
    /// same default as [`ResolvedCamera::new`]). Deterministic and
    /// bounded by [`OrbitSpec::validate`]; the caller still applies
    /// the usual inside-solid and degenerate checks ([`camera_at_orbit`]).
    pub fn eye_at(
        &self,
        anchor: Vec3,
        up_declared: Option<Vec3>,
        u: f32,
    ) -> Result<Vec3, SceneError> {
        if !u.is_finite() || !(0.0..=1.0).contains(&u) {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                "The camera instant goes from 0 to 1",
            ));
        }
        self.validate("camera.orbit")?;
        let (up, d0, d1) = orbit_basis(up_declared);
        let (radius, azimuth, elevation) = self.params_at(u);
        let horizontal = d0 * azimuth.cos() + d1 * azimuth.sin();
        let direction = horizontal * elevation.cos() + up * elevation.sin();
        Ok(anchor + direction * radius)
    }

    /// Derives the typed spec from absolute `eye`/`eye_end`
    /// endpoints around `anchor` — the [`CameraMode::Orbital`]
    /// reading: each endpoint becomes radius/azimuth/elevation
    /// relative to the anchor, azimuth taking the shortest span.
    /// Endpoint elevations beyond ±85° or radii outside `(0, 1000]`
    /// are rejected with the endpoint's own path (`camera.eye` /
    /// `camera.eye_end`), never silently clamped.
    pub fn from_endpoints(
        eye: Vec3,
        eye_end: Vec3,
        anchor: Vec3,
        up_declared: Option<Vec3>,
    ) -> Result<Self, SceneError> {
        let (up, d0, d1) = orbit_basis(up_declared);
        let angles = |point: Vec3, path: &str| -> Result<(Meter, Radian, Radian), SceneError> {
            let offset = point - anchor;
            let radius = offset.length();
            if !offset.is_finite()
                || radius.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
                || radius > Self::MAX_RADIUS_METERS
            {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "The orbit endpoint must be a finite distance in (0, 1000] meters from the anchor",
                    path,
                ));
            }
            let direction = offset / radius;
            let elevation = direction.dot(up).clamp(-1.0, 1.0).asin();
            if elevation.abs() > Self::MAX_ELEVATION.0 {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "The orbit endpoint elevation exceeds \u{00b1}85\u{00b0}: the stable-up bound",
                    path,
                ));
            }
            let azimuth = direction.dot(d1).atan2(direction.dot(d0));
            Ok((Meter(radius), Radian(azimuth), Radian(elevation)))
        };
        let (radius, azimuth, elevation) = angles(eye, "camera.eye")?;
        let (radius_end, azimuth_end_raw, elevation_end) = angles(eye_end, "camera.eye_end")?;
        let delta = (azimuth_end_raw.0 - azimuth.0 + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        Ok(Self {
            radius,
            radius_end: Some(radius_end),
            azimuth,
            azimuth_end: Some(Radian(azimuth.0 + delta)),
            elevation,
            elevation_end: Some(elevation_end),
        })
    }
}

/// Sampling policy of a [`CameraPath`] (SAI-148): how the segment
/// fraction between two keys advances the eye and the target.
/// Declared on the path itself, never left to the sampler.
///
/// - `lineal`: the fraction itself; constant speed in the segment.
/// - `suave`: the v1 smoothing `u²(3−2u)` applied
///   inside the segment; rest at both keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CameraPathSampling {
    /// Advances with the segment fraction (published v1 value `lineal`).
    #[default]
    #[serde(rename = "lineal", alias = "linear")]
    Linear,
    /// Advances with the segment fraction smoothed (published v1 value `suave`).
    #[serde(rename = "suave", alias = "smooth")]
    Smooth,
}
impl CameraPathSampling {
    /// Stable name of the policy, for reports (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            CameraPathSampling::Linear => "lineal",
            CameraPathSampling::Smooth => "suave",
        }
    }
    /// Fraction of the segment traveled at local fraction `s` (0..=1).
    fn shape(self, s: f32) -> f32 {
        match self {
            CameraPathSampling::Linear => s,
            CameraPathSampling::Smooth => smooth(s),
        }
    }
}

/// One key of a [`CameraPath`] (SAI-148): the eye and the target
/// the camera holds at normalized local time `u` of its shot
/// (`0` at the first local frame, `1` at the last — the same `u`
/// [`camera_at_with_path`] receives). Both points are required
/// at every key: a key without a target is rejected, so a moving
/// target never silently falls back to the origin or to an actor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraPathKey {
    /// Normalized local time of the shot, in `[0, 1]`.
    pub u: f32,
    /// Camera position in meters at `u`.
    pub eye: [f32; 3],
    /// Point the camera looks at, in meters, at `u`.
    pub target: [f32; 3],
}

/// Bounded local-time path of eye and target for one shot
/// (SAI-148): the keyed form of [`CameraMode::Path`], declared on
/// the rehearsal shot camera. The keys tile the shot's local
/// time without gaps — the first key sits at `u = 0` and the last
/// at `u = 1`, in strictly increasing order — and
/// [`CameraPath::sample`] interpolates eye and target between
/// neighbouring keys under the declared [`CameraPathSampling`].
/// Sampling is a pure function of `u`: seeking the same instant
/// in any order returns the same eye and target, anchors never
/// move, and the world clock of the shot (SAI-114) is untouched,
/// so the camera keeps moving while a declared hold freezes the
/// world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraPath {
    /// How segments advance; by default linear. Always written
    /// when the path is serialized: the policy is part of the
    /// declaration, not of the sampler.
    #[serde(default)]
    pub sampling: CameraPathSampling,
    /// Keys in strictly increasing `u` order, from `0` to `1`.
    #[serde(rename = "keys", alias = "claves")]
    pub keys: Vec<CameraPathKey>,
}

/// Cap of keys per camera path (SAI-148): the same bound as a
/// trajectory's keys. The 84-key Orbe reference fits; a path
/// over the cap is rejected before any frame is drawn.
pub const MAX_CAMERA_PATH_KEYS: usize = 256;

impl CameraPath {
    /// Validates the declared keys against `path` (the datum
    /// prefix, e.g. `camaras[0].path`): non-empty and within
    /// [`MAX_CAMERA_PATH_KEYS`], every `u` finite in `[0, 1]`
    /// and strictly increasing (a repeated `u` is an ambiguous
    /// knot, rejected with [`CONTRADICTORY_KEY`]), the first key
    /// at `u = 0` and the last at `u = 1` (no gap at either
    /// end), and every eye/target finite with the eye off its
    /// target (a singular key is rejected here instead of
    /// degenerating the camera base at draw time).
    pub fn validate(&self, path: &str) -> Result<(), SceneError> {
        if self.keys.is_empty() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The camera path declares no keys",
                format!("{path}.keys"),
            ));
        }
        if self.keys.len() > MAX_CAMERA_PATH_KEYS {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                format!(
                    "The camera path declares {} keys; the maximum is {MAX_CAMERA_PATH_KEYS}",
                    self.keys.len()
                ),
                format!("{path}.keys"),
            ));
        }
        let last = self.keys.len() - 1;
        if self.keys[0].u != 0.0 {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera path must start at local time 0: a gap before the first key",
                format!("{path}.keys[0].u"),
            ));
        }
        if self.keys[last].u != 1.0 {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera path must end at local time 1: a gap after the last key",
                format!("{path}.keys[{last}].u"),
            ));
        }
        let mut previous: Option<f32> = None;
        for (j, key) in self.keys.iter().enumerate() {
            if !key.u.is_finite() || !(0.0..=1.0).contains(&key.u) {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "The camera path key time must be a finite number in [0, 1]",
                    format!("{path}.keys[{j}].u"),
                ));
            }
            if let Some(before) = previous {
                if key.u == before {
                    return Err(SceneError::with_path(
                        CONTRADICTORY_KEY,
                        format!("Two camera path keys share local time {}", key.u),
                        format!("{path}.keys[{j}].u"),
                    ));
                }
                if key.u < before {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Camera path keys must be in strictly increasing local time",
                        format!("{path}.keys[{j}].u"),
                    ));
                }
            }
            previous = Some(key.u);
            for (datum, point) in [("eye", key.eye), ("target", key.target)] {
                if !point.iter().all(|v| v.is_finite()) {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "The camera path key point is not a finite number",
                        format!("{path}.keys[{j}].{datum}"),
                    ));
                }
            }
            let eye = Vec3::from_array(key.eye);
            let target = Vec3::from_array(key.target);
            if (target - eye).length_squared() < 1.0e-12 {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "The camera path key looks at its own viewpoint",
                    format!("{path}.keys[{j}].target"),
                ));
            }
        }
        Ok(())
    }

    /// `(eye, target)` at normalized local time `u` in `[0, 1]`,
    /// interpolated between the neighbouring keys under the
    /// declared sampling policy and exact at the keys. Pure
    /// function of `u`: random access and reverse seeks return
    /// identical points. The path is validated on every call
    /// (at most [`MAX_CAMERA_PATH_KEYS`] keys), as
    /// [`OrbitSpec::eye_at`] does.
    pub fn sample(&self, u: f32) -> Result<(Vec3, Vec3), SceneError> {
        if !u.is_finite() || !(0.0..=1.0).contains(&u) {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                "The camera instant goes from 0 to 1",
            ));
        }
        self.validate("camera.path")?;
        let next = self.keys.partition_point(|key| key.u <= u);
        if next == 0 {
            let key = &self.keys[0];
            return Ok((Vec3::from_array(key.eye), Vec3::from_array(key.target)));
        }
        if next == self.keys.len() {
            let key = self.keys.last().expect("validated non-empty");
            return Ok((Vec3::from_array(key.eye), Vec3::from_array(key.target)));
        }
        let from = &self.keys[next - 1];
        let to = &self.keys[next];
        let s = self.sampling.shape((u - from.u) / (to.u - from.u));
        let eye = Vec3::from_array(from.eye).lerp(Vec3::from_array(to.eye), s);
        let target = Vec3::from_array(from.target).lerp(Vec3::from_array(to.target), s);
        Ok((eye, target))
    }
}

/// Easing of an [`AuthoredOrbit`] window (SAI-149): how the
/// window fraction advances the azimuth. Only the smoothed form
/// is admitted in v2.1 — the same `u²(3−2u)` advance
/// [`OrbitSpec::params_at`] applies with [`smooth`], rest at both
/// window ends — so the declared easing and the resolver advance
/// can never disagree. Declared on the orbit itself, never left
/// to the sampler.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthoredOrbitEasing {
    /// Advances with the window fraction smoothed (published v1 value `suave`).
    #[default]
    #[serde(rename = "suave", alias = "smooth")]
    Smooth,
}
impl AuthoredOrbitEasing {
    /// Stable name of the easing, for reports (published v1 value).
    pub fn name(self) -> &'static str {
        match self {
            AuthoredOrbitEasing::Smooth => "suave",
        }
    }
}

/// Authored orbit of one rehearsal shot (SAI-149): the shot
/// camera declares, in director units, a local-frame window
/// `[from, until)` over which the eye sweeps a signed
/// `yaw_deg` around its anchor at a declared horizontal
/// `radius` and vertical `height` above the anchor. The
/// declaration preserves what endpoint interpolation erases: the
/// caller selects direction and angular span explicitly, so
/// `yaw_deg = ±360` is a full revolution that returns to the
/// start position through opposite quarter-turn positions with
/// continuous orientation, while endpoint-only orbital shots
/// keep their shortest arc unchanged. Outside the window the
/// endpoints hold: before `from` the eye rests at the start
/// position, after `until` at the end position. Sampling is a
/// pure function of the local frame (shot progress), so the
/// camera keeps moving while a declared hold freezes the world,
/// and seeking the same frame in any order returns the same
/// camera. The anchor is the point `target`, or the
/// `target_actor` resolved at each instant when declared — a
/// moving actor carries the orbit with it. Conversion to the
/// typed [`OrbitSpec`] happens in Rust ([`AuthoredOrbit::spec`],
/// via [`OrbitSpec::arc`]); bounds are the existing orbit bounds
/// reported at the authored datums.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthoredOrbit {
    /// First local frame of the move (shot-relative): at `from`
    /// the eye sits at the start position (relative angle 0°).
    pub from: u32,
    /// Exclusive local frame after the move: at `until` the eye
    /// has swept the full `yaw_deg`; later local frames hold
    /// that end position.
    pub until: u32,
    /// Point the camera orbits, in meters. It rules unless
    /// `target_actor` is declared.
    pub target: [f32; 3],
    /// Target actor anchoring the orbit at each instant: an
    /// instance id anchors at that instance; an actor identity
    /// anchors at its first part (the `target_actor` reading of
    /// [`resolve_target`]). It prevails over `target` when
    /// declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_actor: Option<String>,
    /// Signed angular span of the move, in degrees: the sign is
    /// the direction of the sweep and the magnitude its extent,
    /// bounded to one full turn (`|yaw_deg| <= 360`).
    pub yaw_deg: f32,
    /// Horizontal distance from the anchor, in meters (`> 0`).
    /// The orbit's three-dimensional radius is
    /// `hypot(radius, height)`, bounded by
    /// [`OrbitSpec::MAX_RADIUS_METERS`].
    pub radius: Meter,
    /// Vertical offset of the eye above the anchor, in meters
    /// (signed): the elevation is `atan2(height, radius)`,
    /// bounded to ±85° by [`OrbitSpec::MAX_ELEVATION`] so the
    /// gaze is never parallel to `up`.
    pub height: Meter,
    /// How the window fraction advances; by default smoothed.
    /// Always written when the orbit is serialized: the easing
    /// is part of the declaration, not of the sampler.
    #[serde(default)]
    pub easing: AuthoredOrbitEasing,
}

impl AuthoredOrbit {
    /// Validates the declaration against `path` (the datum
    /// prefix, e.g. `camaras[0].orbit`): a non-empty window
    /// (`from < until`), finite target, yaw, radius and height,
    /// `radius > 0`, the span within one full turn, the derived
    /// elevation within ±85° and the derived three-dimensional
    /// radius within `(0, 1000]` — the existing
    /// [`OrbitSpec::validate`] bounds, reported at the authored
    /// datums (`yaw_deg`, `radius`, `height`). Membership of the
    /// window in its shot interval is the rehearsal's check,
    /// which owns the shot.
    pub fn validate(&self, path: &str) -> Result<(), SceneError> {
        let bad = |message: &str, datum: &str| {
            SceneError::with_path(INVALID_DIMENSION, message, format!("{path}.{datum}"))
        };
        if self.until <= self.from {
            return Err(bad(
                "The authored orbit window is empty or reversed: declare from < until in local frames",
                "until",
            ));
        }
        if !self.target.iter().all(|v| v.is_finite()) {
            return Err(bad(
                "The authored orbit target is not a finite number",
                "target",
            ));
        }
        if !self.yaw_deg.is_finite() {
            return Err(bad("The authored orbit yaw span must be finite", "yaw_deg"));
        }
        if self.yaw_deg.abs() > 360.0 {
            return Err(bad(
                "The authored orbit yaw span may not exceed one full turn",
                "yaw_deg",
            ));
        }
        if !self.radius.0.is_finite() || self.radius.0 <= 0.0 {
            return Err(bad(
                "The authored orbit radius must be a finite number greater than 0 meters",
                "radius",
            ));
        }
        if !self.height.0.is_finite() {
            return Err(bad(
                "The authored orbit height must be a finite number",
                "height",
            ));
        }
        if self.height.0.abs() / self.radius.0 > OrbitSpec::MAX_ELEVATION.0.tan() {
            return Err(bad(
                "The authored orbit elevation exceeds \u{00b1}85\u{00b0}: the stable-up bound",
                "height",
            ));
        }
        if self.radius.0.hypot(self.height.0) > OrbitSpec::MAX_RADIUS_METERS {
            return Err(bad(
                "The authored orbit radius must be a finite number in (0, 1000] meters",
                "radius",
            ));
        }
        self.spec().validate(path)
    }

    /// The typed [`OrbitSpec`] this declaration compiles to:
    /// azimuth 0 (the `up`-relative start every orbit shares),
    /// signed span `yaw_deg` through [`OrbitSpec::arc`],
    /// elevation `atan2(height, radius)` and three-dimensional
    /// radius `hypot(radius, height)`. Callers validate first
    /// ([`AuthoredOrbit::validate`]); the resolver re-validates
    /// the spec before sampling, as [`OrbitSpec::eye_at`] does.
    pub fn spec(&self) -> OrbitSpec {
        OrbitSpec::arc(
            Meter(self.radius.0.hypot(self.height.0)),
            Radian::ZERO,
            Radian(self.height.0.atan2(self.radius.0)),
            Radian(self.yaw_deg.to_radians()),
        )
    }

    /// Window progress at shot-relative `local_frame`: the
    /// fraction `(local − from) / (until − from)` clamped to
    /// `[0, 1]`, so frames before `from` hold the start position
    /// and frames at or after `until` hold the end position.
    /// Pure function of the local frame: random access and
    /// reverse seeks advance identically. An empty window
    /// (rejected by [`AuthoredOrbit::validate`]) reads as fully
    /// advanced rather than dividing by zero when sampled
    /// without validation.
    pub fn u_at(&self, local_frame: u32) -> f32 {
        if self.until <= self.from {
            return 1.0;
        }
        let span = (self.until - self.from) as f32;
        let advanced = local_frame.saturating_sub(self.from) as f32;
        (advanced / span).clamp(0.0, 1.0)
    }

    /// Anchor point at one resolved instant: the declared
    /// `target_actor` (instance id, or actor identity at its
    /// first part) when present, else the point `target` — the
    /// same reading [`resolve_target`] applies to a camera.
    pub fn anchor_at(&self, resolved: &[Resolved]) -> Result<Vec3, SceneError> {
        let carrier = Camera {
            eye: [0.0, 0.0, 0.0],
            eye_end: None,
            target: self.target,
            target_actor: self.target_actor.clone(),
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Fixed,
        };
        resolve_target(&carrier, resolved)
    }
}

/// Editable scene of modules and their beacons.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Assembly {
    /// Version of the scene schema.
    pub version: u8,
    /// Identifier of the scene.
    pub name: String,
    /// Joined road of the scene.
    pub road: Road,
    /// Preview camera.
    pub camera: Camera,
    /// Declared subject measured by the preview (SAI-108): an
    /// actor identity, or a legacy instance id naming that
    /// instance's actor. Measurement unions every part of the
    /// resolved actor; a single-part actor measures exactly
    /// that instance, as v1 did. See [`resolve_subject`].
    pub subject: String,
    /// Instances of the scene, in declaration order.
    pub instances: Vec<Instance>,
    /// Typed rig over the instances above (SAI-107): bones
    /// naming host instances, joints driving them and rigid
    /// attachments, exactly the SAI-085 declaration. Absent
    /// means the legacy translation-only scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<Rig>,
    /// Action clip driving `rig`, addressed by world-clock
    /// frame at the binding's rate (SAI-107). Never together
    /// with `motion_track`: one pose source owns the rig.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipBinding>,
    /// Sealed motion track replayed through `rig` (SAI-107):
    /// stored body affines addressed by world frame. Never
    /// together with `clip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_track: Option<MotionTrackDocument>,
}

/// Identifiers admitted in the scene.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Rig ownership of one instance's pose (SAI-139): a bone
/// host's local and an attachment instance's world are owned
/// by forward kinematics at resolution, so instance-local
/// edits cannot move them. The carried name identifies the
/// owning bone or attachment.
enum RigOwner<'a> {
    /// The instance hosts this bone.
    Bone(&'a str),
    /// The instance is bound by this attachment.
    Attachment(&'a str),
}

impl Assembly {
    /// Validates the scene: dimensions, identifiers, unions and subject.
    ///
    /// Each rejection signals the path of the datum causing it.
    pub fn validate(&self) -> Result<(), SceneError> {
        if self.version != 1 {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "Only version 1 of the scene is admitted",
                "version",
            ));
        }
        if !valid_id(&self.name) {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "Incorrect scene identifier",
                "name",
            ));
        }
        let [x0, x1] = self.road.x_limits;
        if !(x0.is_finite() && x1.is_finite() && x0 < x1) {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The road ends are not valid",
                "road.x_limits",
            ));
        }
        let [z0, z1] = self.road.z_limits;
        if !(z0.is_finite() && z1.is_finite() && z0 < z1) {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The road width ends are not valid",
                "road.z_limits",
            ));
        }
        if !self
            .camera
            .eye
            .iter()
            .chain(self.camera.target.iter())
            .all(|v| v.is_finite())
        {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera has no valid position",
                "camera.eye",
            ));
        }
        if !(1.0..=120.0).contains(&self.camera.fov_deg) {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The field of view is not valid",
                "camera.fov_deg",
            ));
        }
        if let Some(up) = self.camera.up
            && !up.iter().all(|v| v.is_finite())
        {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera vertical axis is not valid",
                "camera.up",
            ));
        }
        if let Some(fin) = self.camera.eye_end
            && !fin.iter().all(|v| v.is_finite())
        {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera final end is not valid",
                "camera.eye_end",
            ));
        }
        // Coherence of the declared mode (SAI-013): travelling and
        // tracking travel to eye_end; tracking looks at an actor.
        match self.camera.mode {
            CameraMode::Fixed => {
                if self.camera.eye_end.is_some() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "A fixed camera does not declare a final end",
                        "camera.eye_end",
                    ));
                }
            }
            CameraMode::Travelling => {
                if self.camera.eye_end.is_none() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Travelling needs a final end in eye_end",
                        "camera.eye_end",
                    ));
                }
            }
            CameraMode::Orbital => {
                if self.camera.eye_end.is_none() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Orbital needs a final end in eye_end (the orbit's end endpoint around the anchor)",
                        "camera.eye_end",
                    ));
                }
            }
            CameraMode::Path => {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "A path camera is declared on the rehearsal shot camera, \
                     not on the scene preview camera",
                    "camera.mode",
                ));
            }
            CameraMode::Tracking => {
                if self.camera.eye_end.is_none() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Tracking needs a final end in eye_end",
                        "camera.eye_end",
                    ));
                }
                if self.camera.target_actor.is_none() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Tracking needs a target actor in target_actor",
                        "camera.target_actor",
                    ));
                }
            }
        }
        if self.instances.is_empty() || self.instances.len() > 64 {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "A scene carries between 1 and 64 instances",
                "instances",
            ));
        }
        let mut ids: BTreeMap<&str, usize> = BTreeMap::new();
        let mut part_claims: BTreeMap<(String, String), usize> = BTreeMap::new();
        for (i, inst) in self.instances.iter().enumerate() {
            if !valid_id(&inst.id) {
                return Err(SceneError::with_path(
                    INVALID_SCENE,
                    "Incorrect instance identifier",
                    format!("instances[{i}].id"),
                ));
            }
            if ids.insert(&inst.id, i).is_some() {
                return Err(SceneError::with_path(
                    DUPLICATE_ID,
                    format!("The identifier {} is repeated", inst.id),
                    format!("instances[{i}].id"),
                ));
            }
            self.validate_dimensions(i, inst)?;
            if let Some(trajectory) = &inst.trajectory {
                trajectory.validate(i, &inst.id)?;
            }
            for (k, v) in inst.position.iter().enumerate() {
                if !v.is_finite() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "The position is not a finite number",
                        format!("instances[{i}].position[{k}]"),
                    ));
                }
            }
            // Hierarchical transform and semantic identity
            // (SAI-070): bounded, finite, uniquely owned parts.
            if let Some(transform) = &inst.transform {
                transform.validate(i)?;
            }
            transforms::validate_identity(
                i,
                inst.actor.as_deref(),
                inst.part.as_deref(),
                inst.representation.as_deref(),
            )?;
            let actor = transforms::effective_actor(&inst.id, inst.actor.as_deref());
            transforms::check_part_ownership(&mut part_claims, i, &actor, inst.part.as_deref())?;
        }
        for (i, inst) in self.instances.iter().enumerate() {
            if let Some(p) = &inst.parent
                && !ids.contains_key(p.as_str())
            {
                return Err(SceneError::with_path(
                    MISSING_PARENT,
                    format!("The parent {p} does not exist in the scene"),
                    format!("instances[{i}].parent"),
                ));
            }
        }
        if let Some((cycle, closing)) = self.cycle() {
            return Err(SceneError::with_path(
                PARENT_CYCLE,
                format!("The unions form a cycle: {}", cycle.join(" -> ")),
                format!("instances[{closing}].parent"),
            ));
        }
        // Hierarchy depth (SAI-070): the chain itself rejected
        // past the cap, after cycles are already excluded.
        let parents: Vec<Option<&str>> = self
            .instances
            .iter()
            .map(|inst| inst.parent.as_deref())
            .collect();
        transforms::check_hierarchy_depth(&ids, &parents)?;
        // Declared subject (SAI-108): an instance id or an actor
        // identity (the effective actor of some instance) names
        // a resolvable subject; anything else could never be
        // observed and is rejected here instead of judging later.
        let subject_known = self.instances.iter().any(|inst| {
            inst.id == self.subject
                || transforms::effective_actor(&inst.id, inst.actor.as_deref()) == self.subject
        });
        if !subject_known {
            return Err(SceneError::with_path(
                UNKNOWN_INSTANCE,
                format!(
                    "The scene does not declare the subject {} as an instance or actor",
                    self.subject
                ),
                "subject",
            ));
        }
        // Actor target (SAI-013): the named actor must exist.
        if let Some(actor) = &self.camera.target_actor {
            if !valid_id(actor) {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "The target actor is not a valid identifier",
                    "camera.target_actor",
                ));
            }
            // Point anchor (SAI-108): an instance id anchors at
            // that instance; an actor identity anchors at its
            // first part. Either reading must resolve.
            let target_known = ids.contains_key(actor.as_str())
                || self.instances.iter().any(|inst| {
                    transforms::effective_actor(&inst.id, inst.actor.as_deref()) == *actor
                });
            if !target_known {
                return Err(SceneError::with_path(
                    UNKNOWN_INSTANCE,
                    format!("The scene does not declare the target actor {actor}"),
                    "camera.target_actor",
                ));
            }
        }
        // Articulation (SAI-107): rig, pose source and the
        // ownership rules they impose on bone hosts. Checked
        // before any pose is certified below, whose reserves
        // assume a validated rig.
        self.validate_articulation()?;
        // The camera cannot be inside a solid volume: signaled
        // before certifying any shot, at both declared ends.
        let resolved = resolve(self);
        let mut extremos: Vec<(Vec3, &str)> =
            vec![(Vec3::from_array(self.camera.eye), "camera.eye")];
        if let Some(fin) = self.camera.eye_end {
            extremos.push((Vec3::from_array(fin), "camera.eye_end"));
        }
        for (eye, ruta) in &extremos {
            if let Some(id) = camera_inside_solid(*eye, &resolved) {
                return Err(SceneError::with_path(
                    CAMERA_INSIDE_SOLID,
                    format!("The camera is inside {id}"),
                    *ruta,
                ));
            }
        }
        // With trajectories (SAI-012) key instants are also certifiable
        // poses: a moving piece cannot swallow the eye between the static pose
        // and its first declared frame.
        let mut frames: Vec<u32> = self
            .instances
            .iter()
            .filter_map(|inst| inst.trajectory.as_ref())
            .flat_map(|trajectory| trajectory.frames())
            .collect();
        // Articulated poses are certifiable instants too
        // (SAI-107): the clip ends and the track window ends.
        if let Some(binding) = &self.clip {
            let end = (binding.clip.duration * binding.frames_per_second).ceil() as u32;
            frames.push(0);
            frames.push(end);
        }
        if let Some(track) = &self.motion_track {
            let origin = track.0.header().world_origin;
            let last = origin
                .saturating_add(track.0.header().sample_count as u32)
                .saturating_sub(1);
            frames.push(origin);
            frames.push(last);
        }
        frames.sort_unstable();
        frames.dedup();
        // One preparation for the whole sweep (SAI-110): every key frame
        // below samples the same prepared keys.
        let prepared = PreparedTrajectories::prepare(self);
        for frame in frames {
            let resolved = resolve_core(self, Some(frame), None, Some(&prepared), false)
                .expect("no context, no abort");
            for (eye, ruta) in &extremos {
                if let Some(id) = camera_inside_solid(*eye, &resolved) {
                    return Err(SceneError::with_path(
                        CAMERA_INSIDE_SOLID,
                        format!("The camera is inside {id} at frame {frame}"),
                        *ruta,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Validates the articulated authoring (SAI-107): at most
    /// one pose source, a rig required to drive it, the rig
    /// cross-checked against this scene by SAI-085's own
    /// single-graph rules (stable codes preserved, paths
    /// under `rig.`), bone hosts free of competing local
    /// ownership (no trajectory, no rotation/scale transform
    /// — the rig owns those locals; a pivot stays, matched
    /// against the bone's by the rig check), attachment
    /// targets childless (their rig binding is their only
    /// placement, so a scene child under one would fold from
    /// a pose the resolver never publishes), and the pose
    /// source itself validated (clip against the rig, track
    /// seal plus body coverage by bone or instance id).
    fn validate_articulation(&self) -> Result<(), SceneError> {
        if self.clip.is_some() && self.motion_track.is_some() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The scene declares both a clip and a motion track; one pose source owns the rig",
                "motion_track",
            ));
        }
        if self.clip.is_some() && self.rig.is_none() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The clip drives a rig the scene does not declare",
                "clip",
            ));
        }
        if self.motion_track.is_some() && self.rig.is_none() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The motion track replays through a rig the scene does not declare",
                "motion_track",
            ));
        }
        let Some(rig) = &self.rig else {
            return Ok(());
        };
        if rig.bones.is_empty() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The declared rig has no bones",
                "rig.bones",
            ));
        }
        rig.validate_against(self).map_err(|error| {
            SceneError::with_path(
                error.code,
                error.message.clone(),
                format!("rig.{}", error.path.as_deref().unwrap_or("bones")),
            )
        })?;
        for bone in &rig.bones {
            let Some(i) = self
                .instances
                .iter()
                .position(|inst| inst.id == bone.instance)
            else {
                continue;
            };
            let host = &self.instances[i];
            if host.trajectory.is_some() {
                return Err(SceneError::with_path(
                    INVALID_SCENE,
                    format!(
                        "Bone host {id} declares a trajectory; the rig owns its motion",
                        id = host.id
                    ),
                    format!("instances[{i}].trajectory"),
                ));
            }
            if let Some(transform) = &host.transform {
                if transform.rotation.is_some() {
                    return Err(SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "Bone host {id} declares a transform rotation; the rig owns its rotation",
                            id = host.id
                        ),
                        format!("instances[{i}].transform.rotation"),
                    ));
                }
                if let Some(scale) = transform.scale
                    && scale != [1.0, 1.0, 1.0]
                {
                    return Err(SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "Bone host {id} declares a transform scale; forward kinematics carries no scale",
                            id = host.id
                        ),
                        format!("instances[{i}].transform.scale"),
                    ));
                }
            }
        }
        for attachment in &rig.attachments {
            if let Some(child) = self
                .instances
                .iter()
                .position(|inst| inst.parent.as_deref() == Some(attachment.instance.as_str()))
            {
                return Err(SceneError::with_path(
                    INVALID_SCENE,
                    format!(
                        "Instance {id} hangs from attachment target {}; \
                         the rig binding must be its only placement",
                        attachment.instance,
                        id = self.instances[child].id
                    ),
                    format!("instances[{child}].parent"),
                ));
            }
        }
        if let Some(binding) = &self.clip {
            let fps = binding.frames_per_second;
            if !fps.is_finite() || fps <= 0.0 || fps > MAX_FRAMES_PER_SECOND {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    format!(
                        "The clip rate must be a finite number in (0, {MAX_FRAMES_PER_SECOND}] frames per second"
                    ),
                    "clip.frames_per_second",
                ));
            }
            let remap = |error: crate::motion::clip::ClipError| {
                SceneError::with_path(
                    error.code,
                    error.message.clone(),
                    format!("clip.{}", error.path.as_deref().unwrap_or("clip")),
                )
            };
            binding.clip.validate().map_err(remap)?;
            binding.clip.validate_against(rig).map_err(remap)?;
        }
        if let Some(track) = &self.motion_track {
            let track = &track.0;
            track.validate().map_err(|error| {
                SceneError::with_path(
                    error.code,
                    error.message.clone(),
                    format!("motion_track.{}", error.path.as_deref().unwrap_or("header")),
                )
            })?;
            let stored = |id: &str, instance: &str| {
                track
                    .header()
                    .body_ids
                    .iter()
                    .any(|b| b == id || b == instance)
            };
            for bone in &rig.bones {
                if !stored(bone.id.as_str(), &bone.instance) {
                    return Err(SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "The motion track stores no body for bone {} (host {})",
                            bone.id, bone.instance
                        ),
                        "motion_track.header.body_ids",
                    ));
                }
            }
            for attachment in &rig.attachments {
                if !stored(attachment.id.as_str(), &attachment.instance) {
                    return Err(SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "The motion track stores no body for attachment {} (instance {})",
                            attachment.id, attachment.instance
                        ),
                        "motion_track.header.body_ids",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Rig ownership of instance `id` (SAI-139): the bone
    /// hosting it, or the attachment binding it, when a
    /// declared rig owns its pose; `None` for free instances
    /// (and when no rig is declared). These are exactly the
    /// instances whose locals or worlds
    /// [`articulation_overrides`] replaces at resolution, so
    /// an edit to their declared `position` could never take
    /// effect.
    fn rig_owner(&self, id: &str) -> Option<RigOwner<'_>> {
        let rig = self.rig.as_ref()?;
        if let Some(bone) = rig.bones.iter().find(|bone| bone.instance == id) {
            return Some(RigOwner::Bone(bone.id.as_str()));
        }
        rig.attachments
            .iter()
            .find(|attachment| attachment.instance == id)
            .map(|attachment| RigOwner::Attachment(attachment.id.as_str()))
    }

    /// Validates the measures of an instance according to its shape.
    fn validate_dimensions(&self, i: usize, inst: &Instance) -> Result<(), SceneError> {
        match inst.form {
            Form::Box => {
                let Some(size) = inst.size else {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "The box does not declare its sides",
                        format!("instances[{i}].size"),
                    ));
                };
                for (k, v) in size.iter().enumerate() {
                    if !(v.is_finite() && *v > 0.0) {
                        return Err(SceneError::with_path(
                            INVALID_DIMENSION,
                            "The box side is not a valid measure",
                            format!("instances[{i}].size[{k}]"),
                        ));
                    }
                }
                if inst.radius.is_some() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "A box does not declare a radius",
                        format!("instances[{i}].radius"),
                    ));
                }
            }
            Form::Sphere => {
                let Some(radius) = inst.radius else {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "The sphere does not declare its radius",
                        format!("instances[{i}].radius"),
                    ));
                };
                if !(radius.is_finite() && radius > 0.0) {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "The sphere radius is not a valid measure",
                        format!("instances[{i}].radius"),
                    ));
                }
                if inst.size.is_some() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "A sphere does not declare sides",
                        format!("instances[{i}].size"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Smallest union cycle and position of the union closing it.
    ///
    /// The cycle is normalized so the same error always exits with the same
    /// path, regardless of instance declaration order.
    fn cycle(&self) -> Option<(Vec<String>, usize)> {
        let index: BTreeMap<&str, usize> = self
            .instances
            .iter()
            .enumerate()
            .map(|(i, inst)| (inst.id.as_str(), i))
            .collect();
        let mut better: Option<(Vec<String>, usize)> = None;
        for inicio in 0..self.instances.len() {
            let mut camino: Vec<&str> = Vec::new();
            let mut vistos: BTreeMap<&str, usize> = BTreeMap::new();
            let mut actual = inicio;
            let encontrado = loop {
                let inst = &self.instances[actual];
                camino.push(inst.id.as_str());
                let Some(parent) = &inst.parent else {
                    break None;
                };
                if let Some(&pos) = vistos.get(parent.as_str()) {
                    break Some(camino[pos..].to_vec());
                }
                vistos.insert(inst.id.as_str(), camino.len() - 1);
                actual = index[parent.as_str()];
            };
            let Some(cycle) = encontrado else {
                continue;
            };
            // Rotation starts at the smallest identifier: the same cycle
            // always produces the same path.
            let menor = cycle
                .iter()
                .enumerate()
                .min_by_key(|(_, id)| **id)
                .map(|(k, _)| k)
                .unwrap_or(0);
            let rotada: Vec<String> = (0..cycle.len())
                .map(|k| cycle[(menor + k) % cycle.len()].to_string())
                .collect();
            let closing = index[cycle[(menor + cycle.len() - 1) % cycle.len()]];
            let best_cycle = better.as_ref().map(|(c, _)| c.clone());
            if best_cycle.as_ref().is_none_or(|c| rotada < *c) {
                better = Some((rotada, closing));
            }
        }
        better
    }
}

/// Resolved instance: its shape and world position.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// Identifier of the instance.
    pub id: String,
    /// Shape of the piece.
    pub form: Form,
    /// Box sides in meters.
    pub size: Option<[f32; 3]>,
    /// Sphere radius in meters.
    pub radius: Option<f32>,
    /// Local position of the instance: static from [`resolve`] or sampled
    /// at the frame of [`resolve_at`] (SAI-012).
    pub local: Vec3,
    /// Position of the instance in the world: the image of its
    /// origin under the composed world affine (SAI-070). For a
    /// translation-only node this is the v1 parent sum.
    pub world: Vec3,
    /// Parent of the union, if any.
    pub parent: Option<String>,
    /// Linear part of the composed world affine (rotation with
    /// scale, SAI-070). Identity for every legacy node.
    pub world_linear: glam::Mat3,
    /// Semantic actor identity (SAI-070): the declared `actor`,
    /// or this instance's id when none is declared.
    pub actor: String,
    /// Declared part name within the actor, if any (SAI-070).
    pub part: Option<String>,
    /// Declared representation label, if any (SAI-070).
    pub representation: Option<String>,
}
impl Resolved {
    /// Bounding box of the piece in the world.
    ///
    /// Computed from the eight transformed corners, so a rotated
    /// or scaled piece bounds its true extent; with an identity
    /// linear part this is exactly the v1 axis-aligned box.
    pub fn bounds(&self) -> Bounds {
        let half = match self.form {
            Form::Box => Vec3::from_array(self.size.expect("box with sides")) * 0.5,
            Form::Sphere => Vec3::splat(self.radius.expect("sphere with radius")),
        };
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for sx in [-1.0, 1.0] {
            for sy in [-1.0, 1.0] {
                for sz in [-1.0, 1.0] {
                    let corner = self.world
                        + self.world_linear * Vec3::new(sx * half.x, sy * half.y, sz * half.z);
                    min = min.min(corner);
                    max = max.max(corner);
                }
            }
        }
        Bounds {
            min: min.to_array(),
            max: max.to_array(),
        }
    }

    /// Composed world affine of this instance (SAI-070).
    pub fn world_affine(&self) -> Affine3 {
        Affine3 {
            linear: self.world_linear,
            translation: self.world,
        }
    }
}

/// Pose digest of a resolved scene (SAI-145): Blake3, hex, over a
/// domain separator and the canonical per-instance pose fields in
/// resolver order — stable instance id, local and world translations
/// and the world linear part as raw `f32` bits, then parent, actor
/// and part, each length-prefixed so field boundaries can never be
/// smeared across values. Shape, size and camera are deliberately
/// excluded: the digest names the pose only, so a camera edit (or a
/// representation swap that keeps ids and transforms) preserves it,
/// while any transform, pivot-composed world or identity change
/// rotates it. Two poses sampled through any resolver entry point
/// (`resolve`, `resolve_at`, a [`PreparedScene`]) digest equal
/// exactly when every hashed field is bit-identical.
pub fn pose_digest(resolved: &[Resolved]) -> String {
    fn tagged(hasher: &mut blake3::Hasher, tag: u8, bytes: &[u8]) {
        hasher.update(&[tag]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    fn vec3(hasher: &mut blake3::Hasher, tag: u8, v: glam::Vec3) {
        for component in v.to_array() {
            tagged(hasher, tag, &component.to_bits().to_le_bytes());
        }
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera.pose.v1\0");
    hasher.update(&(resolved.len() as u64).to_le_bytes());
    for r in resolved {
        tagged(&mut hasher, b'i', r.id.as_bytes());
        vec3(&mut hasher, b'l', r.local);
        vec3(&mut hasher, b'w', r.world);
        for component in r.world_linear.to_cols_array() {
            tagged(&mut hasher, b'm', &component.to_bits().to_le_bytes());
        }
        match &r.parent {
            Some(p) => tagged(&mut hasher, b'p', p.as_bytes()),
            None => {
                hasher.update(b"P");
            }
        }
        tagged(&mut hasher, b'a', r.actor.as_bytes());
        match &r.part {
            Some(p) => tagged(&mut hasher, b't', p.as_bytes()),
            None => {
                hasher.update(b"T");
            }
        }
    }
    hasher.finalize().to_hex().to_string()
}

/// Bounding box of a piece.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Bounds {
    /// Minimum corner in meters.
    pub min: [f32; 3],
    /// Maximum corner in meters.
    pub max: [f32; 3],
}

/// Resolves the scene: each instance gets its world position.
///
/// Local position adds to the parent's, so the union is kept and beacons
/// follow their platform. This is the static v1 pose: it uses `position`
/// as is, also in scenes with trajectories, and it is `resolve_at` at any
/// frame when no instance declares one. An articulated scene
/// (SAI-107) resolves its rig rest pose instead — neutral joints,
/// attachments bound — which validation keeps equal to the
/// `position` fold (see [`articulation_overrides`]).
/// ninguna instancia declara una.
pub fn resolve(scene: &Assembly) -> Vec<Resolved> {
    resolve_with(scene, None)
}

/// Resolves the scene under a shared operation context
/// (SAI-048/070): one budget unit charged per instance, checked
/// before that instance is composed, so an aborted operation
/// publishes no partial pose set. Cancelling or exhausting the
/// budget returns the operation's stable code in a
/// [`SceneError`]; the plain [`resolve`] entry point delegates
/// here with no context, unchanged.
pub fn resolve_with_context(
    scene: &Assembly,
    ctx: &crate::operation::OperationContext,
) -> Result<Vec<Resolved>, SceneError> {
    resolve_core(scene, None, Some(ctx), None, false)
}

/// Resolves the scene at a world-clock frame (SAI-012).
///
/// Each instance with trajectory occupies its interpolated position at that
/// frame ([`Instance::position_at`]) and the rest, their `position`; the
/// parent-child sum is redone on each call. The function is pure: it stores
/// and accumulates nothing between calls, so sampling shots in any order
/// —isolated, sequential or reordered— produces the same poses, and the
/// result feeds [`camera_at`] and [`draw_with`] equally. The frame is the
/// montage's integer index, not the camera's `u`.
pub fn resolve_at(scene: &Assembly, frame: u32) -> Vec<Resolved> {
    resolve_with(scene, Some(frame))
}

/// [`resolve_at`] under a shared operation context (SAI-070);
/// see [`resolve_with_context`] for the charging contract.
pub fn resolve_at_with_context(
    scene: &Assembly,
    frame: u32,
    ctx: &crate::operation::OperationContext,
) -> Result<Vec<Resolved>, SceneError> {
    resolve_core(scene, Some(frame), Some(ctx), None, false)
}

/// Common core of [`resolve`] and [`resolve_at`]. The plain
/// entry points delegate with no context: the core can then
/// only fail on a context abort, which cannot happen, so the
/// `expect` names that invariant rather than hiding a path.
fn resolve_with(scene: &Assembly, frame: Option<u32>) -> Vec<Resolved> {
    resolve_core(scene, frame, None, None, false).expect("no context, no abort")
}

/// Folds local affines down each parent chain (SAI-070). The
/// walk is iterative and bounded: it stops at a root, at an
/// already-computed ancestor, at a repeated node (a cycle in an
/// unvalidated scene — the repeated node becomes the root, the
/// deterministic reserve [`transforms`] documents) or after
/// [`transforms::MAX_HIERARCHY_DEPTH`] levels. Validated scenes
/// never take the reserve paths; [`Assembly::validate`] rejects
/// cycles and over-deep chains first.
fn resolve_core(
    scene: &Assembly,
    frame: Option<u32>,
    ctx: Option<&crate::operation::OperationContext>,
    prepared_arg: Option<&PreparedTrajectories<'_>>,
    strict_articulation: bool,
) -> Result<Vec<Resolved>, SceneError> {
    // Trajectories are prepared once per resolution (SAI-110) and shared
    // by every sample below: the locals fold and the published `local`
    // of each resolved instance. A caller sampling many frames passes
    // its own preparation (see [`PreparedScene`]); the static pose
    // (`frame` absent) never samples, so it prepares nothing.
    let prepared_owned = match (frame, prepared_arg) {
        (Some(_), None) => Some(PreparedTrajectories::prepare(scene)),
        _ => None,
    };
    let prepared = if frame.is_none() {
        None
    } else {
        prepared_arg.or(prepared_owned.as_ref())
    };
    let index: BTreeMap<&str, usize> = scene
        .instances
        .iter()
        .enumerate()
        .map(|(i, inst)| (inst.id.as_str(), i))
        .collect();
    let mut locals: Vec<Affine3> = scene
        .instances
        .iter()
        .enumerate()
        .map(|(index, inst)| {
            inst.transform
                .unwrap_or_default()
                .affine(local_at(inst, index, frame, prepared))
        })
        .collect();
    // Articulated scenes (SAI-107): bone-host locals come
    // from the pose source (clip FK or track replay) ahead
    // of the same fold; attachment instances are scene roots
    // whose worlds the fold cannot produce, so they are
    // overridden after it. An unvalidated articulation that
    // cannot be evaluated falls back to the legacy locals
    // above — validation is the gate, as with cycles.
    let articulation = if strict_articulation {
        articulation_overrides_checked(scene, frame)?
    } else {
        articulation_overrides(scene, frame)
    };
    if let Some((articulated_locals, _)) = &articulation {
        for (index, local) in articulated_locals {
            locals[*index] = *local;
        }
    }
    let mut worlds: Vec<Option<Affine3>> = vec![None; scene.instances.len()];
    for start in 0..scene.instances.len() {
        transforms::charge_node(ctx)?;
        if worlds[start].is_some() {
            continue;
        }
        // Walk from `start` up to the top of its chain,
        // collecting the not-yet-computed nodes on the way.
        let mut path: Vec<usize> = Vec::new();
        let mut current = start;
        loop {
            if worlds[current].is_some() || path.contains(&current) {
                break;
            }
            if path.len() > transforms::MAX_HIERARCHY_DEPTH {
                break;
            }
            path.push(current);
            match &scene.instances[current].parent {
                Some(p) => match index.get(p.as_str()) {
                    Some(&next) => current = next,
                    None => break,
                },
                None => break,
            }
        }
        // Fold so every parent is computed before its child:
        // top-down along the path, or — on a cycle, where the
        // walk stopped at a repeated node — the cycle segment
        // first (its repeated head becomes the root, its closing
        // edge ignored) and then the tail that led into it, each
        // node still composed onto its own parent's world.
        let cycle_at = path.iter().position(|&n| n == current);
        let order: Vec<usize> = match cycle_at {
            Some(at) if worlds[current].is_none() => path[at..]
                .iter()
                .chain(path[..at].iter().rev())
                .copied()
                .collect(),
            _ => path.iter().rev().copied().collect(),
        };
        for &node in &order {
            let parent_world = scene.instances[node]
                .parent
                .as_ref()
                .and_then(|p| index.get(p.as_str()))
                .and_then(|&pi| worlds[pi]);
            let world = parent_world
                .unwrap_or_else(Affine3::identity)
                .compose(&locals[node]);
            worlds[node] = Some(world);
        }
    }
    if let Some((_, attachment_worlds)) = &articulation {
        for (index, world) in attachment_worlds {
            worlds[*index] = Some(*world);
        }
    }
    let mut resolved = Vec::with_capacity(scene.instances.len());
    for (i, inst) in scene.instances.iter().enumerate() {
        let world = worlds[i].expect("every chain folded");
        resolved.push(Resolved {
            id: inst.id.clone(),
            form: inst.form,
            size: inst.size,
            radius: inst.radius,
            local: local_at(inst, i, frame, prepared),
            world: world.translation,
            parent: inst.parent.clone(),
            world_linear: world.linear,
            actor: transforms::effective_actor(&inst.id, inst.actor.as_deref()),
            part: inst.part.clone(),
            representation: inst.representation.clone(),
        });
    }
    Ok(resolved)
}

/// Inverse of a rigid affine (`R·p + t ↦ R⁻¹·(q − t)`):
/// FK and track worlds carry rotations only, so the
/// sanitized linear inverse is exact up to float rounding.
fn inverse_affine(affine: &Affine3) -> Affine3 {
    let linear = affine.inverse_linear();
    Affine3 {
        linear,
        translation: -(linear * affine.translation),
    }
}

/// Pose-source locals and attachment worlds of an
/// articulated scene at `frame` (SAI-107), keyed by scene
/// instance index. Returns `None` for scenes without a rig
/// and for articulations that cannot be evaluated (invalid
/// clip, invalid rig, track missing a body): the resolver's
/// documented reserve then folds the legacy locals, exactly
/// as it does for cycles in unvalidated scenes, and
/// [`Assembly::validate`] remains the gate that rejects
/// such scenes before any pose is certified.
///
/// Source worlds are SAI-085 FK worlds (clip sample at
/// `frame / frames_per_second`, or the rest pose for the
/// static [`resolve`] and for rigs declaring no source) or
/// stored track affines (addressed by bone/attachment id,
/// then by instance id; frames outside the stored window
/// hold the end samples). A bone's FK local is recovered
/// from the source worlds — `placement ∘ world` at a rig
/// root, `world(parent)⁻¹ ∘ world(bone)` below it — where
/// `placement` is the clip root offset composed exactly
/// once (identity for track replay, whose worlds are
/// already placed, and for the rest pose). Folding those
/// locals through the scene parent chain reproduces the
/// source worlds under the placement, so descendants,
/// measurement and rendering all read the one fold.
/// Articulation overrides keyed by scene instance index:
/// `(bone-host locals, attachment worlds)` replacing the legacy
/// fold at resolution (SAI-107/145).
type ArticulationOverrides = (BTreeMap<usize, Affine3>, BTreeMap<usize, Affine3>);

fn articulation_overrides(scene: &Assembly, frame: Option<u32>) -> Option<ArticulationOverrides> {
    // Legacy reserve (SAI-107): an articulation that cannot be
    // evaluated folds the legacy locals; `Assembly::validate` is
    // the gate. The checked sibling below keeps every failure
    // attributable for consumers that query poses directly
    // (SAI-145).
    articulation_overrides_checked(scene, frame).ok().flatten()
}

/// Strict articulation evaluation (SAI-145): `Ok(None)` exactly
/// where the legacy resolver needs no override (no rig, no bones),
/// `Ok(Some(_))` for an evaluated pose source — including the
/// legitimate rest pose of a rig with no clip and no track — and
/// `Err` with the evaluator's stable code (clip, rig or track)
/// whenever a declared pose source or channel cannot be applied:
/// wrong-kind or fixed-joint pose values (unsupported deformation
/// channels), an invalid clip, a track missing a body, or a bone
/// naming an unknown instance. Nothing here substitutes a rest
/// pose for a failed evaluation.
fn articulation_overrides_checked(
    scene: &Assembly,
    frame: Option<u32>,
) -> Result<Option<ArticulationOverrides>, SceneError> {
    fn carry(code: &'static str, message: String, path: Option<String>) -> SceneError {
        SceneError {
            code,
            message,
            path,
        }
    }
    let Some(rig) = scene.rig.as_ref() else {
        return Ok(None);
    };
    if rig.bones.is_empty() {
        return Ok(None);
    }
    let instance_index: BTreeMap<&str, usize> = scene
        .instances
        .iter()
        .enumerate()
        .map(|(i, inst)| (inst.id.as_str(), i))
        .collect();
    let mut bone_worlds: BTreeMap<String, Affine3> = BTreeMap::new();
    let mut attachment_worlds: BTreeMap<String, Affine3> = BTreeMap::new();
    let placement: Affine3;
    if let (Some(track), Some(f)) = (&scene.motion_track, frame) {
        let track = &track.0;
        let count = track.header().sample_count;
        if count == 0 || track.samples().is_empty() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The motion track stores no samples for the rig to replay",
                "motion_track.header.sample_count",
            ));
        }
        let origin = track.header().world_origin;
        let index = u64::from(f.saturating_sub(origin)).min(count - 1);
        let stored = track
            .sample_exact(index)
            .map_err(|e| carry(e.code, e.message, e.path))?;
        placement = Affine3::identity();
        for bone in &rig.bones {
            let world = stored
                .affine_of(bone.id.as_str())
                .or_else(|| stored.affine_of(&bone.instance))
                .ok_or_else(|| {
                    SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "The motion track stores no body for bone {} (instance {})",
                            bone.id.as_str(),
                            bone.instance
                        ),
                        "motion_track.header.body_ids",
                    )
                })?;
            bone_worlds.insert(bone.id.as_str().to_string(), world);
        }
        for attachment in &rig.attachments {
            let world = stored
                .affine_of(attachment.id.as_str())
                .or_else(|| stored.affine_of(&attachment.instance))
                .ok_or_else(|| {
                    SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "The motion track stores no body for attachment {} (instance {})",
                            attachment.id.as_str(),
                            attachment.instance
                        ),
                        "motion_track.header.body_ids",
                    )
                })?;
            attachment_worlds.insert(attachment.instance.clone(), world);
        }
    } else {
        let (pose, root) = match (&scene.clip, frame) {
            (Some(binding), Some(f)) => {
                let seconds = f64::from(f) / f64::from(binding.frames_per_second);
                let sample = binding
                    .clip
                    .sample_for_rig(rig, seconds)
                    .map_err(|e| carry(e.code, e.message, e.path))?;
                let root = sample.root_local_affine();
                (sample.pose, root)
            }
            _ => (Pose::rest(), Affine3::identity()),
        };
        let world = rig
            .evaluate(&pose)
            .map_err(|e| carry(e.code, e.message, e.path))?;
        placement = root;
        for bone_world in &world.bones {
            bone_worlds.insert(bone_world.bone.as_str().to_string(), bone_world.world);
        }
        for attachment_world in &world.attachments {
            attachment_worlds.insert(attachment_world.instance.clone(), attachment_world.world);
        }
    }
    let mut locals: BTreeMap<usize, Affine3> = BTreeMap::new();
    for bone in &rig.bones {
        let index = *instance_index.get(bone.instance.as_str()).ok_or_else(|| {
            SceneError::with_path(
                UNKNOWN_INSTANCE,
                format!(
                    "Rig bone {} names unknown instance {}",
                    bone.id.as_str(),
                    bone.instance
                ),
                "rig.bones",
            )
        })?;
        let world = *bone_worlds.get(bone.id.as_str()).ok_or_else(|| {
            SceneError::with_path(
                INVALID_SCENE,
                format!(
                    "The pose source stores no world for bone {}",
                    bone.id.as_str()
                ),
                "rig.bones",
            )
        })?;
        let local = match &bone.parent {
            None => placement.compose(&world),
            Some(parent) => {
                let parent_world = bone_worlds.get(parent.as_str()).copied().ok_or_else(|| {
                    SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "The pose source stores no world for parent bone {parent} of bone {}",
                            bone.id.as_str()
                        ),
                        "rig.bones",
                    )
                })?;
                inverse_affine(&parent_world).compose(&world)
            }
        };
        locals.insert(index, local);
    }
    let mut worlds: BTreeMap<usize, Affine3> = BTreeMap::new();
    for (instance, world) in &attachment_worlds {
        let index = *instance_index.get(instance.as_str()).ok_or_else(|| {
            SceneError::with_path(
                UNKNOWN_INSTANCE,
                format!("Rig attachment names unknown instance {instance}"),
                "rig.attachments",
            )
        })?;
        worlds.insert(index, placement.compose(world));
    }
    Ok(Some((locals, worlds)))
}

/// Effective local position: sampled if there is a frame, static if not.
/// Sampling goes through the preparation built by [`resolve_core`]
/// (SAI-110); without one, the instance's single-shot sampling applies.
fn local_at(
    inst: &Instance,
    index: usize,
    frame: Option<u32>,
    prepared: Option<&PreparedTrajectories<'_>>,
) -> Vec3 {
    match (frame, prepared) {
        (Some(f), Some(prepared)) => prepared.local_at(index, inst, f),
        (Some(f), None) => inst.position_at(f),
        (None, _) => Vec3::from_array(inst.position),
    }
}

/// Vertical effectively used when building the base (SAI-013).
///
/// The declared one rules; if parallel to the gaze (the singular orientation
/// of an overhead coinciding with the chosen vertical) the documented reserve
/// applies, in this order: `−Z` then `+X`. A unit axis cannot be parallel to
/// two world axes, so the reserve always resolves; using it is not an error,
/// but the report signals it with [`Self::name`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalReserve {
    /// The declared vertical (or default Y axis) serves.
    Declared,
    /// First reserve: the world's `−Z` axis. Looking at `−Y` (overhead) it leaves
    /// `+X` rightward and `−Z` upward, as script S09 asks.
    ReserveNegZ,
    /// Second reserve: the world's `+X` axis, when the gaze is `Z`.
    ReservePlusX,
}
impl VerticalReserve {
    /// Stable name of the used vertical, for the report (published v1 values).
    pub fn name(self) -> &'static str {
        match self {
            VerticalReserve::Declared => "declarada",
            VerticalReserve::ReserveNegZ => "reserva:-Z",
            VerticalReserve::ReservePlusX => "reserva:+X",
        }
    }
}

/// Camera base with its field of view resolved.
#[derive(Clone, Copy, Debug)]
pub struct ResolvedCamera {
    /// Camera position.
    pub eye: Vec3,
    /// Direction it looks toward.
    pub forward: Vec3,
    /// Horizontal axis of the camera.
    pub right: Vec3,
    /// Vertical axis of the camera.
    pub up: Vec3,
    /// Tangent of half the vertical field of view.
    pub k: f32,
    /// Used vertical: declared or applied reserve (SAI-013).
    pub vertical: VerticalReserve,
}
impl ResolvedCamera {
    /// Builds the camera base and checks it is not degenerate.
    ///
    /// Point target: uses declared `eye` and `target`. For actor target and
    /// interpolated movement, the surface is [`camera_at`].
    /// Singular orientation (vertical parallel to gaze) is not rejected:
    /// the [`VerticalReserve`] reserve applies and stays signaled in `vertical`
    /// and in the report.
    pub fn new(c: &Camera) -> Result<ResolvedCamera, SceneError> {
        if !(1.0..=120.0).contains(&c.fov_deg) {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The field of view is not valid",
                "camera.fov_deg",
            ));
        }
        let eye = Vec3::from_array(c.eye);
        let target = Vec3::from_array(c.target);
        let toward = target - eye;
        if !toward.is_finite() || toward.length_squared() < 1.0e-12 {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera looks at its own viewpoint",
                "camera.target",
            ));
        }
        let forward = toward.normalize();
        let declared = c.up.map(Vec3::from_array).filter(|u| {
            u.x.is_finite() && u.y.is_finite() && u.z.is_finite() && u.length_squared() >= 1.0e-12
        });
        let Some((right, vertical)) = bases(forward, declared) else {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera vertical axis does not serve for this view",
                "camera.up",
            ));
        };
        let right = right.normalize();
        let up = right.cross(forward);
        Ok(ResolvedCamera {
            eye,
            forward,
            right,
            up,
            k: (c.fov_deg.to_radians() * 0.5).tan(),
            vertical,
        })
    }
    /// Direction of the ray leaving through a pixel.
    pub fn ray(&self, x: usize, y: usize) -> Vec3 {
        let sx = (2 * x + 1) as f32 / W as f32 - 1.0;
        let sy = 1.0 - (2 * y + 1) as f32 / H as f32;
        let right = self.right * self.k * W as f32 / H as f32;
        let up = self.up * self.k;
        (self.forward + sx * right + sy * up).normalize()
    }
    /// Projects a world point to the image plane, in pixels.
    fn project(&self, punto: Vec3) -> Option<(f32, f32)> {
        let v = punto - self.eye;
        let z = v.dot(self.forward);
        if z <= 0.0 {
            return None;
        }
        let sx = v.dot(self.right) / (z * self.k * W as f32 / H as f32);
        let sy = v.dot(self.up) / (z * self.k);
        Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
    }
}

/// Orthonormal orbit basis `(up, d0, d1)` (SAI-076): `up` is the
/// declared vertical (world Y if none usable), `d0` the projection
/// of world `+Z` perpendicular to `up` (`+X` when `up` is parallel
/// to `Z`), and `d1 = up × d0`. Pure and deterministic, so every
/// orbit frame agrees on where azimuth zero points.
fn orbit_basis(up_declared: Option<Vec3>) -> (Vec3, Vec3, Vec3) {
    let up = up_declared
        .filter(|u| u.is_finite() && u.length_squared() >= 1.0e-12)
        .map_or(Vec3::Y, |u| u.normalize());
    let projected = |axis: Vec3| axis - up * axis.dot(up);
    let mut d0 = projected(Vec3::Z);
    if d0.length_squared() < 1.0e-9 {
        d0 = projected(Vec3::X);
    }
    let d0 = d0.normalize();
    let d1 = up.cross(d0);
    (up, d0, d1)
}

/// Signed side of an eye relative to a declared axis line (SAI-076):
/// the sign of `dot(axis_dir × (eye − line_point), up)`. The seam
/// with the axis-of-action discipline: an orbit resolver never
/// rejects crossing the axis silently — callers compare
/// `axis_side` across a cut (a sign change means the camera crossed
/// to the other side) and hand the pair to the existing cut
/// assessment (`planner::assess_cut`, the film continuity rule),
/// which judges whether the crossing is declared or a conflict.
/// Zero means the eye is on the axis line itself.
pub fn axis_side(eye: Vec3, line_point: Vec3, line_dir: Vec3, up: Vec3) -> f32 {
    let up = up.normalize_or_zero();
    line_dir.cross(eye - line_point).dot(up)
}

/// Horizontal axis of the base and used vertical, or `None` if no axis serves.
///
/// Documented order: declared vertical (world Y axis if none declared),
/// the `−Z` reserve and the `+X` reserve ([`VerticalReserve`]).
fn bases(forward: Vec3, declared: Option<Vec3>) -> Option<(Vec3, VerticalReserve)> {
    for (eje, vertical) in [
        (declared.unwrap_or(Vec3::Y), VerticalReserve::Declared),
        (Vec3::NEG_Z, VerticalReserve::ReserveNegZ),
        (Vec3::X, VerticalReserve::ReservePlusX),
    ] {
        let right = forward.cross(eje);
        if right.length_squared() >= 1.0e-9 {
            return Some((right, vertical));
        }
    }
    None
}

/// Smoothing of the path, the same as v1 plane: `u²(3−2u)`.
fn smooth(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// Resolved camera target: declared actor or point (SAI-013).
///
/// Point-anchor reading (SAI-108): an instance id anchors at
/// that instance exactly as v1 did; an actor identity with no
/// instance of that id anchors at the actor's first part
/// ([`transforms::actor_world`]). A missing anchor is signaled
/// before certifying, with its path.
pub fn resolve_target(camera: &Camera, resolved: &[Resolved]) -> Result<Vec3, SceneError> {
    match &camera.target_actor {
        Some(actor) => resolved
            .iter()
            .find(|r| &r.id == actor)
            .or_else(|| transforms::actor_world(resolved, actor))
            .map(|r| r.world)
            .ok_or_else(|| {
                SceneError::with_path(
                    UNKNOWN_INSTANCE,
                    format!("The scene does not declare the target actor {actor}"),
                    "camera.target_actor",
                )
            }),
        None => Ok(Vec3::from_array(camera.target)),
    }
}

/// Solid instance strictly containing the point, if any (SAI-013).
///
/// In a box the strict interior of its bounds rules; in a sphere, distance
/// to center less than radius. On the surface nothing is signaled:
/// an eye resting on a face is not inside the volume.
pub fn camera_inside_solid(eye: Vec3, resolved: &[Resolved]) -> Option<String> {
    resolved
        .iter()
        .find(|r| {
            // Local-space test (SAI-070): the eye mapped through
            // the inverse world affine. With an identity linear
            // part this is exactly the v1 bounds/distance test.
            let local = r.world_affine().inverse_linear() * (eye - r.world);
            match r.form {
                Form::Box => {
                    let half = Vec3::from_array(r.size.expect("box with sides")) * 0.5;
                    local.x.abs() < half.x && local.y.abs() < half.y && local.z.abs() < half.z
                }
                Form::Sphere => local.length() < r.radius.expect("sphere with radius"),
            }
        })
        .map(|r| r.id.clone())
}

/// Orbital rehearsal camera at instant `u` (SAI-076).
///
/// Composes with the existing rig surface: the anchor is the base
/// camera's target (point `target`, or the `target_actor` resolved
/// at this instant — a frozen actor fixture holds it still while
/// the camera moves, a moving actor carries the orbit with it),
/// `fov_deg` and `up` come from the base camera, and the result
/// passes the same inside-solid and [`ResolvedCamera::new`] checks
/// as [`camera_at`]. The base camera's `eye`/`eye_end`/`mode` do
/// not participate: the typed [`OrbitSpec`] rules. In
/// [`CameraMode::Orbital`] documents, [`camera_at`] derives that
/// spec from `eye`/`eye_end` via [`OrbitSpec::from_endpoints`] and
/// reaches this same resolver. Declared axis/framing constraints
/// are not judged here — see [`axis_side`] for the seam.
pub fn camera_at_orbit(
    orbit: &OrbitSpec,
    camera: &Camera,
    resolved: &[Resolved],
    u: f32,
) -> Result<ResolvedCamera, SceneError> {
    if !u.is_finite() || !(0.0..=1.0).contains(&u) {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "The camera instant goes from 0 to 1",
        ));
    }
    orbit.validate("camera.orbit")?;
    let target = resolve_target(camera, resolved)?;
    let eye = orbit.eye_at(target, camera.up.map(Vec3::from_array), u)?;
    if let Some(id) = camera_inside_solid(eye, resolved) {
        return Err(SceneError::with_path(
            CAMERA_INSIDE_SOLID,
            format!("The camera is inside {id}"),
            "camera.eye",
        ));
    }
    if (target - eye).length_squared() < 1.0e-12 {
        let ruta = if camera.target_actor.is_some() {
            "camera.target_actor"
        } else {
            "camera.target"
        };
        return Err(SceneError::with_path(
            INVALID_DIMENSION,
            "The camera looks at its own viewpoint",
            ruta,
        ));
    }
    ResolvedCamera::new(&Camera {
        eye: eye.to_array(),
        eye_end: None,
        target: target.to_array(),
        target_actor: None,
        fov_deg: camera.fov_deg,
        up: camera.up,
        mode: CameraMode::Fixed,
    })
}

/// Authored-orbit rehearsal camera at shot-relative
/// `local_frame` (SAI-149).
///
/// The shot camera's [`AuthoredOrbit`] rules: the window
/// fraction ([`AuthoredOrbit::u_at`], endpoints held outside the
/// move) advances the compiled [`OrbitSpec`] around the anchor
/// resolved at this instant (declared point, or `target_actor`
/// instance/actor part), `fov_deg` and `up` come from the base
/// camera, and the result passes the same inside-solid and
/// [`ResolvedCamera::new`] checks as [`camera_at_orbit`], which
/// this resolver reuses through the compiled spec. The base
/// camera's `eye`/`eye_end`/`mode` do not participate beyond
/// coherence: an endpoint pair cannot reproduce a declared full
/// turn, because endpoints only name positions and the
/// endpoint reading takes the shortest arc between them.
/// Sampling is a pure function of the local frame: the camera
/// keeps moving while the world clock holds a declared freeze,
/// and seeking the same frame in any order returns the same
/// camera.
pub fn camera_at_authored_orbit(
    orbit: &AuthoredOrbit,
    camera: &Camera,
    resolved: &[Resolved],
    local_frame: u32,
) -> Result<ResolvedCamera, SceneError> {
    orbit.validate("camera.orbit")?;
    let target = orbit.anchor_at(resolved)?;
    let spec = orbit.spec();
    let eye = spec.eye_at(
        target,
        camera.up.map(Vec3::from_array),
        orbit.u_at(local_frame),
    )?;
    if let Some(id) = camera_inside_solid(eye, resolved) {
        return Err(SceneError::with_path(
            CAMERA_INSIDE_SOLID,
            format!("The camera is inside {id}"),
            "camera.orbit",
        ));
    }
    if (target - eye).length_squared() < 1.0e-12 {
        let ruta = if orbit.target_actor.is_some() {
            "camera.orbit.target_actor"
        } else {
            "camera.orbit.target"
        };
        return Err(SceneError::with_path(
            INVALID_DIMENSION,
            "The camera looks at its own viewpoint",
            ruta,
        ));
    }
    ResolvedCamera::new(&Camera {
        eye: eye.to_array(),
        eye_end: None,
        target: target.to_array(),
        target_actor: None,
        fov_deg: camera.fov_deg,
        up: camera.up,
        mode: CameraMode::Fixed,
    })
}

/// Rehearsal camera at instant `u` of its path (SAI-013).
///
/// Director surface: position (`eye` and, if mode travels, `eye_end`),
/// actor target (`target_actor`) or point target (`target`),
/// vertical reference (`up`, with the [`ResolvedCamera::new`] reserve),
/// field of view (`fov_deg`) and mode (`mode`: fixed, travelling or
/// tracking; published v1 values). `u` goes 0 to 1: in fixed the eye does not move; in travelling
/// the eye interpolates with v1 smoothing and target unchanged; in
/// tracking the eye interpolates equally and target is the actor at each
/// instant. The function is pure: it touches neither resolved instances nor scene,
/// so changing camera never changes the world nor another take.
pub fn camera_at(
    camera: &Camera,
    resolved: &[Resolved],
    u: f32,
) -> Result<ResolvedCamera, SceneError> {
    if !u.is_finite() || !(0.0..=1.0).contains(&u) {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "The camera instant goes from 0 to 1",
        ));
    }
    if camera.mode == CameraMode::Tracking && camera.target_actor.is_none() {
        return Err(SceneError::with_path(
            INVALID_DIMENSION,
            "Tracking needs a target actor in target_actor",
            "camera.target_actor",
        ));
    }
    let target = resolve_target(camera, resolved)?;
    let inicio = Vec3::from_array(camera.eye);
    let eye = match camera.mode {
        CameraMode::Fixed => {
            if camera.eye_end.is_some() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "A fixed camera does not declare a final end",
                    "camera.eye_end",
                ));
            }
            inicio
        }
        CameraMode::Orbital => {
            // SAI-076: eye/eye_end are the orbit endpoints relative
            // to the anchor resolved at this instant; deriving the
            // spec per call keeps a moving anchor carrying the
            // orbit while `u` stays a pure function of the instant.
            let Some(fin) = camera.eye_end else {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "Orbital needs a final end in eye_end; an authored orbit on the \
                     shot camera is sampled with camera_at_authored_orbit",
                    "camera.eye_end",
                ));
            };
            let spec = OrbitSpec::from_endpoints(
                inicio,
                Vec3::from_array(fin),
                target,
                camera.up.map(Vec3::from_array),
            )?;
            spec.eye_at(target, camera.up.map(Vec3::from_array), u)?
        }
        CameraMode::Travelling | CameraMode::Tracking => {
            let Some(fin) = camera.eye_end else {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "This mode needs a final end in eye_end",
                    "camera.eye_end",
                ));
            };
            inicio.lerp(Vec3::from_array(fin), smooth(u))
        }
        CameraMode::Path => {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "Path mode declares its eye and target keys on the shot \
                 camera; sample it with camera_at_with_path",
                "camera.path",
            ));
        }
    };
    if let Some(id) = camera_inside_solid(eye, resolved) {
        return Err(SceneError::with_path(
            CAMERA_INSIDE_SOLID,
            format!("The camera is inside {id}"),
            "camera.eye",
        ));
    }
    if (target - eye).length_squared() < 1.0e-12 {
        let ruta = if camera.target_actor.is_some() {
            "camera.target_actor"
        } else {
            "camera.target"
        };
        return Err(SceneError::with_path(
            INVALID_DIMENSION,
            "The camera looks at its own viewpoint",
            ruta,
        ));
    }
    ResolvedCamera::new(&Camera {
        eye: eye.to_array(),
        eye_end: None,
        target: target.to_array(),
        target_actor: None,
        fov_deg: camera.fov_deg,
        up: camera.up,
        mode: CameraMode::Fixed,
    })
}

/// Keyframed rehearsal camera at instant `u` of its shot (SAI-148).
///
/// The shot camera's [`CameraPath`] rules: eye and target come
/// from the keys at `u` (see [`CameraPath::sample`]), `fov_deg`
/// and `up` come from the base camera, and the result passes the
/// same inside-solid and [`ResolvedCamera::new`] checks as
/// [`camera_at`]. The base camera's `eye`/`eye_end`/`mode` do not
/// participate: an endpoint pair cannot reproduce a radius that
/// moves inward and outward, and a key target is always the
/// declared point at that key — never the origin and never an
/// actor fallback. The resolved scene is consulted only by the
/// inside-solid check, so seeking the same `u` in any order
/// returns the same camera while the world pose stays sampled
/// on the shot's own clock.
pub fn camera_at_with_path(
    camera: &Camera,
    path: &CameraPath,
    resolved: &[Resolved],
    u: f32,
) -> Result<ResolvedCamera, SceneError> {
    if !u.is_finite() || !(0.0..=1.0).contains(&u) {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "The camera instant goes from 0 to 1",
        ));
    }
    let (eye, target) = path.sample(u)?;
    if let Some(id) = camera_inside_solid(eye, resolved) {
        return Err(SceneError::with_path(
            CAMERA_INSIDE_SOLID,
            format!("The camera is inside {id}"),
            "camera.path",
        ));
    }
    if (target - eye).length_squared() < 1.0e-12 {
        return Err(SceneError::with_path(
            INVALID_DIMENSION,
            "The camera looks at its own viewpoint",
            "camera.path",
        ));
    }
    ResolvedCamera::new(&Camera {
        eye: eye.to_array(),
        eye_end: None,
        target: target.to_array(),
        target_actor: None,
        fov_deg: camera.fov_deg,
        up: camera.up,
        mode: CameraMode::Fixed,
    })
}

/// Impact of a ray with an opaque piece: distance and face normal.
///
/// With an identity world linear part this is the v1 code path,
/// bit for bit. A rotated/scaled piece (SAI-070) casts the ray
/// into local space through the inverse affine — the ray
/// parameter `t` is affine-invariant — and maps the local
/// normal back with the inverse-transpose, so a scaled sphere
/// correctly reports an ellipsoid hit.
fn impact(r: &Resolved, o: Vec3, d: Vec3) -> Option<(f32, Vec3)> {
    if r.world_linear == glam::Mat3::IDENTITY {
        return match r.form {
            Form::Box => {
                let half = Vec3::from_array(r.size.expect("box with sides")) * 0.5;
                hit_box(o, d, r.world - half, r.world + half)
            }
            Form::Sphere => {
                let radius = r.radius.expect("sphere with radius");
                let oc = r.world - o;
                let b = d.dot(oc);
                let disc = b * b - (oc.length_squared() - radius * radius);
                (disc >= 0.0 && b > 0.0).then(|| {
                    let t = b - disc.sqrt();
                    (t, (o + d * t - r.world).normalize())
                })
            }
        };
    }
    let inverse = r.world_affine().inverse_linear();
    let local_o = inverse * (o - r.world);
    let local_d = inverse * d;
    let (t, local_normal) = match r.form {
        Form::Box => {
            let half = Vec3::from_array(r.size.expect("box with sides")) * 0.5;
            hit_box(local_o, local_d, -half, half)?
        }
        Form::Sphere => {
            let radius = r.radius.expect("sphere with radius");
            let a = local_d.length_squared();
            let b = 2.0 * local_o.dot(local_d);
            let c = local_o.length_squared() - radius * radius;
            let disc = b * b - 4.0 * a * c;
            if !(disc >= 0.0 && a > 0.0) {
                return None;
            }
            let t = (-b - disc.sqrt()) / (2.0 * a);
            if t.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                return None;
            }
            (t, (local_o + local_d * t) / radius)
        }
    };
    let normal = (inverse.transpose() * local_normal).normalize();
    Some((t, normal))
}

/// Impact of a ray with a box: distance and entered face normal.
///
/// The entry axis is the last the ray crosses: from it comes the
/// normal, which decides the face color.
fn hit_box(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<(f32, Vec3)> {
    let inv = d.signum() / d.abs().max(Vec3::splat(1e-12));
    let a = (lo - o) * inv;
    let b = (hi - o) * inv;
    let entry = a.min(b);
    let output = a.max(b);
    let near = entry.max_element();
    let far = output.min_element();
    if !(far >= near && near > 0.) {
        return None;
    }
    let normal = if entry.x >= entry.y && entry.x >= entry.z {
        Vec3::X * if d.x > 0. { -1. } else { 1. }
    } else if entry.y >= entry.z {
        Vec3::Y * if d.y > 0. { -1. } else { 1. }
    } else {
        Vec3::Z * if d.z > 0. { -1. } else { 1. }
    };
    Some((near, normal))
}

/// Chooses the nearest impact; on tie, the smallest identifier.
///
/// This is the one shared winner-selection rule for a single ray
/// (SAI-140): the drawing path (`draw_with_parts`), the union
/// measure in `transforms` and the rehearsal center probe
/// (`rehearsal::cut_sample`) all fold their hits through here, so
/// measured visibility and drawn visibility pick the same piece.
/// Hits whose depths differ by at most `TIE_TOLERANCE` count as
/// coincident and resolve by identifier order; a hit closer by
/// more than the tolerance wins regardless of identifier.
/// Comparison does not depend on instance order: two pieces at the
/// same distance always resolve equally, in either declaration
/// order. Selecting one ray's winner proves nothing about
/// whole-frame coverage — that remains the pixel union counted
/// while drawing.
fn better(actual: Option<(f32, usize)>, t: f32, i: usize, ids: &[String]) -> Option<(f32, usize)> {
    match actual {
        None => Some((t, i)),
        Some((best_t, best_i)) => {
            if t < best_t - TIE_TOLERANCE
                || ((t - best_t).abs() <= TIE_TOLERANCE && ids[i] < ids[best_i])
            {
                Some((t, i))
            } else {
                actual
            }
        }
    }
}

/// Declared subject resolved to its actor parts (SAI-108):
/// the `Resolved` step of the epistemology chain (see the
/// module docs). Resolving declares which renderable parts a
/// measurement will union; it proves nothing about visibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubjectResolution {
    /// Declared subject, as written (`Assembly.subject`).
    pub declared: String,
    /// Semantic actor measured: every part listed carries it.
    pub actor: String,
    /// Whether the measure unions several parts, so it differs
    /// from measuring a single instance. A one-part actor —
    /// every legacy scene — is `false` and measures exactly
    /// that instance.
    pub actor_level: bool,
    /// Instance identifiers of the actor's parts, in
    /// resolution order.
    pub parts: Vec<String>,
}

/// Indices of the resolved parts a declared subject measures.
///
/// An exact actor match wins; otherwise a declared instance
/// expands to every part of its actor. `None`-equivalent
/// (empty) when neither matches — the draw then observes no
/// subject, exactly as an unknown instance did in v1.
fn subject_part_indices(resolved: &[Resolved], subject: &str) -> Vec<usize> {
    let actor_parts: Vec<usize> = resolved
        .iter()
        .enumerate()
        .filter(|(_, r)| r.actor == subject)
        .map(|(i, _)| i)
        .collect();
    if !actor_parts.is_empty() {
        return actor_parts;
    }
    resolved
        .iter()
        .position(|r| r.id == subject)
        .map(|index| {
            let actor = &resolved[index].actor;
            resolved
                .iter()
                .enumerate()
                .filter(|(_, r)| &r.actor == actor)
                .map(|(i, _)| i)
                .collect()
        })
        .unwrap_or_default()
}

/// Resolves a declared subject to the actor parts it measures
/// (SAI-108): actor identity first, then a legacy instance id
/// expanding to its actor. `None` when the subject names no
/// instance and no actor of the resolved scene.
pub fn resolve_subject(resolved: &[Resolved], subject: &str) -> Option<SubjectResolution> {
    let indices = subject_part_indices(resolved, subject);
    if indices.is_empty() {
        return None;
    }
    Some(SubjectResolution {
        declared: subject.to_string(),
        actor: resolved[indices[0]].actor.clone(),
        actor_level: indices.len() > 1,
        parts: indices.iter().map(|&i| resolved[i].id.clone()).collect(),
    })
}

/// Documented anchor of a declared subject (SAI-120): the world
/// position of the first part of its [`resolve_subject`]
/// resolution — the same point an actor identity anchors a
/// camera target at ([`transforms::actor_world`]). A
/// single-part (legacy) subject anchors exactly at its one
/// instance, as v1 did. `None` exactly when [`resolve_subject`]
/// is `None`: no center exists to project, and callers report
/// that as missing evidence rather than inventing a point.
pub fn subject_anchor(resolved: &[Resolved], subject: &str) -> Option<Vec3> {
    let indices = subject_part_indices(resolved, subject);
    indices.first().map(|&i| resolved[i].world)
}

/// Measurement of the subject in the preview: the union of the
/// resolved actor's parts (SAI-108), counted once per pixel.
/// `subject` keeps the declared string; `occluded_by` names a
/// covering *instance* outside the subject actor — a sibling
/// part can never cover its own actor's measure.
#[derive(Clone, Debug, Serialize)]
pub struct Measurement {
    /// Declared subject measured, as written.
    pub subject: String,
    /// Geometric state of the subject in view.
    pub diagnostic: Diagnostic,
    /// Subject pixels inside the view (union of parts).
    pub isolated_px: u32,
    /// Subject pixels that are seen.
    pub visible_px: u32,
    /// Subject pixels that stay covered.
    pub occluded_px: u32,
    /// Whether any subject pixel touches the view edge.
    pub clipped: bool,
    /// Instance covering the subject, if any covers it.
    pub occluded_by: Option<String>,
    /// Depth of the nearest covered point, in centimeters.
    pub depth_cm: Option<u32>,
    /// Whether the subject is seen whole and uncropped in the
    /// static preview (scene/base camera at the sampled pose).
    /// This is static visibility only (SAI-206): in rehearsal mode
    /// it no longer absorbs the required-cut verdict, and the pixel
    /// counts above come from that static preview draw alone —
    /// never from the rehearsal's shot cameras.
    pub passed: bool,
}
impl Measurement {
    /// A measurement is measured evidence: pixels were observed
    /// and counted; no SAI-077 verdict has judged them yet.
    pub fn provenance(&self) -> Provenance {
        Provenance::Measured
    }
}

/// Legibility of the lenses in the preview (SAI-016 AC2): how much the
/// beacon image is distinguished from its environment. It is an artistic
/// judgment on already measured pixels; it does not enter the occlusion rule.
#[derive(Clone, Debug, Serialize)]
pub struct Legibility {
    /// Pixels whose nearest surface is a sphere (beacon).
    #[serde(rename = "lente_px", alias = "lens_px")]
    pub lens_px: u32,
    /// Mean color of the lenses, RGB 0..255.
    #[serde(rename = "lente_rgb", alias = "lens_rgb")]
    pub lens_rgb: [f32; 3],
    /// Mean color of the rest of the image, RGB 0..255.
    #[serde(rename = "entorno_rgb", alias = "environment_rgb")]
    pub environment_rgb: [f32; 3],
    /// Distance between both mean colors: as fog grows, it falls.
    #[serde(rename = "contraste", alias = "contrast")]
    pub contrast: f32,
    /// Whether the take was marked for legibility review.
    #[serde(rename = "marcada", alias = "marked")]
    pub marked: bool,
}

/// Draws the preview and measures the subject, with no appearance effects.
///
/// A single pass serves both: image and measure come from the same impact,
/// as in the Puerto plane.
// No-effects wrapper kept for existing callers and tests.
#[allow(dead_code)]
pub fn draw(
    resolved: &[Resolved],
    camera: &ResolvedCamera,
    road: &Road,
    subject: &str,
) -> (Vec<u8>, Measurement) {
    let (image, measure, _) = draw_with(
        resolved,
        camera,
        road,
        subject,
        &Appearance::no_effects(),
        false,
    );
    (image, measure)
}

/// Draws the preview with no appearance effects, measuring one
/// exact instance (SAI-108 compatibility path): sibling parts
/// of its actor count as occluders. [`draw`] is the actor-level
/// reading used for `Assembly.subject`.
pub fn draw_instance(
    resolved: &[Resolved],
    camera: &ResolvedCamera,
    road: &Road,
    instance: &str,
) -> (Vec<u8>, Measurement) {
    let (image, measure, _) = draw_with_instance(
        resolved,
        camera,
        road,
        instance,
        &Appearance::no_effects(),
        false,
    );
    (image, measure)
}

/// Draws the preview with an appearance and measures the subject.
///
/// The declared subject resolves through [`resolve_subject`]
/// (SAI-108): an actor identity, or a legacy instance id naming
/// its actor, measures the union of the actor's parts — the
/// same mask-collapse semantics as
/// [`transforms::measure_group`]. A single-part actor therefore
/// produces exactly the v1 measurement. Parts of the subject
/// actor never occlude it; `occluded_by` names only covering
/// instances outside the actor.
///
/// Geometry is traversed once and appearance only recolors the result
/// (render::grade, simplified water and sphere amber), so coverage,
/// diagnosis and trajectory are identical in neutral and blue night
/// on the same frame. The legibility mark paints a frame after
/// measuring contrast and does not touch the geometric measure.
pub fn draw_with(
    resolved: &[Resolved],
    camera: &ResolvedCamera,
    road: &Road,
    subject: &str,
    ap: &Appearance,
    legibility_mark: bool,
) -> (Vec<u8>, Measurement, Legibility) {
    let parts = subject_part_indices(resolved, subject);
    draw_with_parts(resolved, camera, road, subject, &parts, ap, legibility_mark)
}

/// Draws the preview with an appearance, measuring one exact
/// instance (SAI-108): the pre-SAI-108 per-instance reading,
/// kept for callers that mean a single renderable part. An
/// unknown instance id observes no subject, as in v1.
pub fn draw_with_instance(
    resolved: &[Resolved],
    camera: &ResolvedCamera,
    road: &Road,
    instance: &str,
    ap: &Appearance,
    legibility_mark: bool,
) -> (Vec<u8>, Measurement, Legibility) {
    let parts: Vec<usize> = resolved
        .iter()
        .position(|r| r.id == instance)
        .into_iter()
        .collect();
    draw_with_parts(
        resolved,
        camera,
        road,
        instance,
        &parts,
        ap,
        legibility_mark,
    )
}

/// Shared single pass behind [`draw_with`] and
/// [`draw_with_instance`]: `subject_parts` selects the resolved
/// indices whose union mask is the measured subject.
fn draw_with_parts(
    resolved: &[Resolved],
    camera: &ResolvedCamera,
    road: &Road,
    subject: &str,
    subject_parts: &[usize],
    ap: &Appearance,
    legibility_mark: bool,
) -> (Vec<u8>, Measurement, Legibility) {
    let subject_set: BTreeSet<usize> = subject_parts.iter().copied().collect();
    let halos: Vec<(f32, f32, f32)> = resolved
        .iter()
        .filter(|r| r.form == Form::Sphere)
        .filter_map(|r| {
            let (x, y) = camera.project(r.world)?;
            let radius = r.radius?;
            let z = (r.world - camera.eye).dot(camera.forward);
            Some((x, y, (radius / z) / camera.k * 0.5 * H as f32))
        })
        .collect();
    let mut image = Vec::with_capacity(W * H * 3);
    let mut lens_mask: Vec<bool> = Vec::with_capacity(W * H);
    let mut isolated = 0u32;
    let mut visible = 0u32;
    let mut clipped = false;
    let mut tapados: BTreeMap<&str, (u32, f32)> = BTreeMap::new();
    let ids: Vec<String> = resolved.iter().map(|r| r.id.clone()).collect();
    for y in 0..H {
        for x in 0..W {
            let d = camera.ray(x, y);
            let mut first_hit: Option<(f32, usize)> = None;
            let mut otro: Option<(f32, usize)> = None;
            let mut sujeto_t: Option<f32> = None;
            for (i, r) in resolved.iter().enumerate() {
                let Some((t, _)) = impact(r, camera.eye, d) else {
                    continue;
                };
                if subject_set.contains(&i) {
                    sujeto_t = Some(t);
                } else {
                    otro = better(otro, t, i, &ids);
                }
                first_hit = better(first_hit, t, i, &ids);
            }
            if sujeto_t.is_some() {
                isolated += 1;
                if x == 0 || y == 0 || x == W - 1 || y == H - 1 {
                    clipped = true;
                }
                if first_hit.is_some_and(|(_, i)| subject_set.contains(&i)) {
                    visible += 1;
                } else if let Some((t, i)) = otro {
                    let entry = tapados
                        .entry(resolved[i].id.as_str())
                        .or_insert((0, f32::INFINITY));
                    entry.0 += 1;
                    entry.1 = entry.1.min(t);
                }
            }
            lens_mask.push(
                first_hit
                    .map(|(_, i)| resolved[i].form == Form::Sphere)
                    .unwrap_or(false),
            );
            let ground_hit = ground_hit(camera.eye, d, road);
            let (mut c, depth, water_point) = match (first_hit, ground_hit) {
                (Some((t, i)), Some((ts, _, _, _))) if t <= ts + TIE_TOLERANCE => (
                    shade(&resolved[i], d, normal(&resolved[i], camera.eye, d), ap),
                    t,
                    None,
                ),
                (Some((t, i)), None) => (
                    shade(&resolved[i], d, normal(&resolved[i], camera.eye, d), ap),
                    t,
                    None,
                ),
                (_, Some((ts, color, is_water, punto))) => {
                    (color, ts, if is_water { punto } else { None })
                }
                (None, None) => (background(), 120.0, None),
            };
            if let Some(p) = water_point.filter(|_| ap.simple_water) {
                c = simplified_water(p, ap);
            }
            for (hx, hy, hr) in &halos {
                let dist = ((x as f32 + 0.5 - hx).powi(2) + (y as f32 + 0.5 - hy).powi(2)).sqrt();
                let reach = (hr * 2.0).max(3.0);
                if dist < reach {
                    let brillo = (1.0 - dist / reach).powi(2);
                    c += ap.amber_vec() * brillo * 0.5;
                }
            }
            let c = grade(c, depth, ap);
            image.extend_from_slice(
                &c.clamp(Vec3::ZERO, Vec3::splat(255.))
                    .to_array()
                    .map(|s| s.round() as u8),
            );
        }
    }
    let diagnostic = if isolated == 0 {
        Diagnostic::NoSubject
    } else if visible == 0 {
        Diagnostic::Covered
    } else if clipped {
        Diagnostic::Clipped
    } else if visible < isolated {
        Diagnostic::Partial
    } else {
        Diagnostic::Clear
    };
    let mut dominant: Option<(&str, u32, f32)> = None;
    for (id, (px, depth)) in &tapados {
        let best_px = match dominant {
            None => true,
            Some((_, best_px, best_depth)) => {
                *px > best_px || (*px == best_px && *depth < best_depth)
            }
        };
        if best_px {
            dominant = Some((id, *px, *depth));
        }
    }
    let (occluded_by, depth_cm) = match dominant {
        Some((id, _, depth)) => (Some(id.to_string()), Some((100.0 * depth).round() as u32)),
        None => (None, None),
    };
    let passed = isolated > 0 && visible == isolated && !clipped;
    let measure = Measurement {
        subject: subject.to_string(),
        diagnostic,
        isolated_px: isolated,
        visible_px: visible,
        occluded_px: isolated - visible,
        clipped,
        occluded_by,
        depth_cm,
        passed,
    };
    let legibility = measure_legibility(&image, &lens_mask, legibility_mark);
    if legibility_mark {
        paint_legibility_frame(&mut image);
    }
    (image, measure, legibility)
}

/// Contrast between lenses and their environment on the already graded image.
fn measure_legibility(image: &[u8], lens_mask: &[bool], marked: bool) -> Legibility {
    let (mut lens_n, mut lens_sum) = (0u32, [0f32; 3]);
    let (mut environment_n, mut environment_sum) = (0u32, [0f32; 3]);
    for (k, es_lente) in lens_mask.iter().enumerate() {
        let i = k * 3;
        if i + 2 >= image.len() {
            continue;
        }
        let px = [image[i] as f32, image[i + 1] as f32, image[i + 2] as f32];
        if *es_lente {
            lens_n += 1;
            for c in 0..3 {
                lens_sum[c] += px[c];
            }
        } else {
            environment_n += 1;
            for c in 0..3 {
                environment_sum[c] += px[c];
            }
        }
    }
    let media = |suma: [f32; 3], n: u32| {
        if n > 0 {
            [suma[0] / n as f32, suma[1] / n as f32, suma[2] / n as f32]
        } else {
            [0.0; 3]
        }
    };
    let lens_rgb = media(lens_sum, lens_n);
    let environment_rgb = media(environment_sum, environment_n);
    let contrast = if lens_n > 0 && environment_n > 0 {
        (0..3)
            .map(|c| (lens_rgb[c] - environment_rgb[c]).powi(2))
            .sum::<f32>()
            .sqrt()
    } else {
        0.0
    };
    Legibility {
        lens_px: lens_n,
        lens_rgb,
        environment_rgb,
        contrast,
        marked,
    }
}

/// Two-pixel magenta frame: visible mark of the take, placed after
/// measuring; it participates in neither coverage nor occlusion.
fn paint_legibility_frame(image: &mut [u8]) {
    for y in 0..H {
        for x in 0..W {
            if x < 2 || y < 2 || x >= W - 2 || y >= H - 2 {
                let i = (y * W + x) * 3;
                if i + 2 < image.len() {
                    image[i] = 255;
                    image[i + 1] = 0;
                    image[i + 2] = 255;
                }
            }
        }
    }
}

/// Impact with the ground: joined road at level 0 and water below.
/// Returns depth, color, whether it is water and the impact point.
fn ground_hit(o: Vec3, d: Vec3, road: &Road) -> Option<(f32, Vec3, bool, Option<Vec3>)> {
    if d.y >= -1.0e-6 {
        return None;
    }
    let mut better: Option<(f32, Vec3, bool, Option<Vec3>)> = None;
    let t_agua = (o.y - WATER_Y) / -d.y;
    if t_agua > 0.0 {
        better = Some((t_agua, vec3(11., 26., 46.), true, Some(o + d * t_agua)));
    }
    let t_calzada = o.y / -d.y;
    if t_calzada > 0.0 {
        let p = o + d * t_calzada;
        let [x0, x1] = road.x_limits;
        let [z0, z1] = road.z_limits;
        if (x0..=x1).contains(&p.x) && (z0..=z1).contains(&p.z) {
            better = Some((t_calzada, vec3(78., 84., 92.), false, Some(p)));
        }
    }
    better
}

/// Normal of the face receiving the impact.
fn normal(r: &Resolved, o: Vec3, d: Vec3) -> Vec3 {
    impact(r, o, d).map(|(_, n)| n).unwrap_or(Vec3::Y)
}

/// Color of an impacted piece, with scene light.
fn shade(r: &Resolved, d: Vec3, normal: Vec3, ap: &Appearance) -> Vec3 {
    let luz = vec3(0.25, 0.9, 0.35).normalize();
    let base = match r.form {
        Form::Box => vec3(96., 104., 112.),
        Form::Sphere => ap.amber_vec(),
    };
    let difuso = 0.30 + 0.70 * normal.dot(luz).max(0.0);
    let mut color = base * difuso;
    if r.form == Form::Sphere {
        let mitad = (luz - d).normalize();
        color += Vec3::splat(120.) * normal.dot(mitad).max(0.0).powi(24);
    }
    if ap.view == AppearanceView::WetNight && r.form == Form::Box {
        // Wet gloss (SAI-170): the portable substitution for
        // the descriptor's low roughness — a tight highlight
        // on dry-shaded boxes, disclosed in the look
        // resolution. It measures no reflection.
        let mitad = (luz - d).normalize();
        color += Vec3::splat(90.) * normal.dot(mitad).max(0.0).powi(24);
    }
    color
}

/// Sky background color, when the ray hits nothing.
fn background() -> Vec3 {
    vec3(6., 10., 20.)
}

/// Scene count.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Counts {
    /// Instances declared in the scene.
    pub instances: usize,
    /// Box-shaped instances.
    pub boxes: usize,
    /// Sphere-shaped instances.
    pub spheres: usize,
    /// Distinct shapes in the scene.
    pub shapes: usize,
    /// Parent-child unions.
    pub unions: usize,
}

/// Groups instances by shape: counting distinguishes instances even when
/// they share shape.
pub fn shapes(resolved: &[Resolved]) -> Vec<ShapeReport> {
    let mut shapes: Vec<ShapeReport> = Vec::new();
    for r in resolved {
        match shapes
            .iter_mut()
            .find(|s| s.form == r.form && s.size == r.size && s.radius == r.radius)
        {
            Some(s) => {
                s.instances += 1;
                s.ids.push(r.id.clone());
            }
            None => shapes.push(ShapeReport {
                form: r.form,
                size: r.size,
                radius: r.radius,
                instances: 1,
                ids: vec![r.id.clone()],
            }),
        }
    }
    shapes
}

/// Count of instances sharing shape.
#[derive(Clone, Debug, Serialize)]
pub struct ShapeReport {
    /// Shared shape.
    pub form: Form,
    /// Box sides, if the shape is a box.
    pub size: Option<[f32; 3]>,
    /// Sphere radius, if the shape is a sphere.
    pub radius: Option<f32>,
    /// Instances sharing that shape.
    pub instances: usize,
    /// Identifiers of those instances.
    pub ids: Vec<String>,
}

/// Report of a resolved instance.
#[derive(Clone, Debug, Serialize)]
pub struct InstanceReport {
    /// Identifier of the instance.
    pub id: String,
    /// Shape of the piece.
    pub form: Form,
    /// Box sides in meters.
    pub size: Option<[f32; 3]>,
    /// Sphere radius in meters.
    pub radius: Option<f32>,
    /// Local position of the instance.
    pub local: [f32; 3],
    /// World position of the instance.
    pub world: [f32; 3],
    /// Parent of the union, if any.
    pub parent: Option<String>,
    /// Bounding box of the piece in the world.
    pub bounds: Bounds,
}

/// Report of the joined road.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct RoadReport {
    /// Road ends in meters over X.
    pub x_limits: [f32; 2],
    /// Road ends in meters over Z.
    pub z_limits: [f32; 2],
    /// Length of the joined road, in meters.
    pub span_m: f32,
}

/// Report of the preview camera.
#[derive(Clone, Debug, Serialize)]
pub struct CameraReport {
    /// Camera position at u = 0.
    pub eye: [f32; 3],
    /// Final end of the eye, if the mode travels.
    pub eye_end: Option<[f32; 3]>,
    /// Point the camera looks at when target is by point.
    pub target: [f32; 3],
    /// Target actor, if target is by actor.
    pub target_actor: Option<String>,
    /// Declared movement: fixed, travelling or tracking (published v1 values).
    #[serde(rename = "modo", alias = "mode")]
    pub mode: String,
    /// Vertical field of view in degrees.
    pub fov_deg: f32,
    /// Declared vertical of the camera, if any.
    #[serde(rename = "up_declarada", alias = "declared_up")]
    pub declared_up: Option<[f32; 3]>,
    /// Resolved vertical of the base at u = 0.
    #[serde(rename = "up_resuelta", alias = "resolved_up")]
    pub resolved_up: [f32; 3],
    /// Used vertical: declared or applied reserve (SAI-013).
    #[serde(rename = "vertical_reserva", alias = "reserve_vertical")]
    pub reserve_vertical: String,
}

/// Displacement applied to a piece.
#[derive(Clone, Debug, Serialize)]
pub struct MoveReport {
    /// Identifier of the displaced piece.
    pub id: String,
    /// Displacement in meters, over [x, y, z].
    pub delta: [f32; 3],
}

/// Appearance applied to the preview (SAI-016).
#[derive(Clone, Debug, Serialize)]
pub struct AppearanceReport {
    /// Chosen view: `neutra` or `noche-azul` (published v1 values).
    #[serde(rename = "vista", alias = "view")]
    pub view: String,
    /// Seed of the effect.
    #[serde(rename = "semilla", alias = "seed")]
    pub seed: u64,
    /// Instant of the effect, in seconds.
    #[serde(rename = "instante", alias = "instant")]
    pub instant: f32,
    /// Applied fog density, 0..=1.
    #[serde(rename = "niebla", alias = "fog")]
    pub fog: f32,
    /// Applied amber color, RGB 0..=255.
    #[serde(rename = "ambar", alias = "amber")]
    pub amber: [f32; 3],
    /// Whether water was drawn simplified.
    #[serde(rename = "agua_simple", alias = "simple_water")]
    pub simple_water: bool,
    /// Whether the take was marked for legibility review.
    #[serde(rename = "legibilidad_marcada", alias = "legibility_marked")]
    pub legibility_marked: bool,
}

/// Exit policy of the `modules` command (SAI-206), stated once:
///
/// - still-only mode (no rehearsal): the exit verdict is the static
///   visibility verdict alone;
/// - movie mode (`--rehearsal`): the exit verdict is the required
///   cut continuity verdict alone. Static visibility is still
///   measured and reported, but moving only the scene (base) camera
///   cannot change the exit code of an identical movie; a reversed
///   required cut fails with both cut frame numbers in
///   `ensayo.warnings` and `ensayo.cuts`.
///
/// Encoding or input failures never reach this verdict: they exit 1
/// with a structured error and publish nothing.
pub fn exit_verdict(static_visibility_passed: bool, required_cut_passed: Option<bool>) -> bool {
    required_cut_passed.unwrap_or(static_visibility_passed)
}

/// Report of the preview of an editable scene.
///
/// Three verdicts keep their own truth (SAI-206):
/// `static_visibility_passed` (also `measurement.passed`) judges the
/// static preview through the scene (base) camera;
/// `required_cut_passed` judges only required cut continuity through
/// the shot cameras; `film_coverage` states which frames were
/// measured and which were encoded but unobserved. `exit_passed`
/// combines them by the explicit policy of [`exit_verdict`] and is
/// the only field `main` maps to the process exit code.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Identifier of the scene.
    pub name: String,
    /// Version of the scene schema.
    pub version: u8,
    /// Joined road of the scene.
    pub road: RoadReport,
    /// Preview camera.
    pub camera: CameraReport,
    /// Scene count.
    pub counts: Counts,
    /// Scene shapes with their instances.
    pub shapes: Vec<ShapeReport>,
    /// Resolved instances.
    pub instances: Vec<InstanceReport>,
    /// Measurement of the subject in the preview.
    pub measurement: Measurement,
    /// Static visibility verdict (SAI-206): identical to
    /// `measurement.passed`, named as its own reading. Pixel counts
    /// in `measurement` come from the static preview draw (scene/
    /// base camera at the static pose); pixel counts inside
    /// `ensayo.cuts[].samples` come from the shot-camera draws.
    pub static_visibility_passed: bool,
    /// Required cut continuity verdict (SAI-206): `Some` only in
    /// movie mode, identical to `ensayo.required_cut_passed`;
    /// absent (not run) in still-only mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_cut_passed: Option<bool>,
    /// Film coverage (SAI-206): `Some` only in movie mode, identical
    /// to `ensayo.film_coverage`; absent (not run) in still-only mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub film_coverage: Option<rehearsal::FilmCoverage>,
    /// Exit verdict under [`exit_verdict`]: static visibility in
    /// still-only mode, required cut continuity in movie mode.
    /// Migration (SAI-206): pre-SAI-206 movie-mode consumers read
    /// `measurement.passed`, which then mixed static visibility with
    /// the cut verdict; read this field (or `required_cut_passed`)
    /// instead. Still-only consumers are unaffected:
    /// `exit_passed == measurement.passed` there, as before.
    pub exit_passed: bool,
    /// Applied displacement, if there was one.
    pub move_applied: Option<MoveReport>,
    /// Sampled world-clock frame (SAI-012); `None` is the static v1 pose,
    /// and without trajectories both coincide.
    #[serde(rename = "fotograma", alias = "frame")]
    pub frame: Option<u32>,
    /// Path of the written preview.
    pub preview: Option<String>,
    /// Appearance applied to this preview.
    pub appearance: AppearanceReport,
    /// Legibility of the lenses in this preview.
    pub legibility: Legibility,
    /// Rehearsal generated when `--ensayo` was requested (SAI-014; published flag); absent in the
    /// usual preview. In that mode `measurement` stays the static
    /// preview's own geometric measure (SAI-206): its counts come
    /// from the base-camera draw and its `passed` judges static
    /// visibility alone, while continuity detail goes in
    /// `ensayo.cortes` and `ensayo.avisos` (published v1 fields) and
    /// the exit signal is `exit_passed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "ensayo", alias = "rehearsal")]
    pub rehearsal: Option<rehearsal::RehearsalReport>,
}

/// Arguments of the `modules` command.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Path of the editable scene.
    pub scene: String,
    /// Path of the preview written.
    pub preview: Option<String>,
    /// Identifier of the piece displaced. Rig-owned instances
    /// (bone hosts, attachment instances) are refused with
    /// [`RIG_OWNED_MOVE`] instead (SAI-139).
    pub move_id: Option<String>,
    /// Displacement in meters, over [x, y, z].
    pub move_delta: [f32; 3],
    /// Appearance of the preview; by default, no effects.
    pub appearance: Appearance,
    /// Mark the take for legibility review.
    pub legibility: bool,
    /// World-clock frame to sample (SAI-012); without it the static v1 pose is used.
    pub frame: Option<u32>,
    /// Destination of the full rehearsal MP4 (SAI-014); with it the scene is
    /// a rehearsal document and is not combined with `--preview`, `--move` or
    /// `--fotograma` (published flags).
    pub rehearsal: Option<String>,
}

/// Parses the arguments of the `modules` command.
///
/// `SCENE [--preview PATH] [--move ID=DX,DY,DZ] [--view neutral|blue-night|wet-night]`
/// `[--look dusk|wet-night] [--fog 0..1] [--amber R,G,B] [--seed N]`
/// `[--instant S] [--simple-water] [--legibility] [--frame N]`
/// `[--rehearsal DEST.mp4]`. Legacy Spanish flags remain as aliases (see CLI). Without appearance options the view is
/// the usual neutral no-effects one. Night view preposes fog 0.35 and
/// simplified water unless others are explicitly requested. `--look`
/// (SAI-170) applies a named look descriptor from `crate::look`:
/// `wet-night` preposes its portable form (fog 0.55, simplified
/// water) and `dusk` the neutral no-effects grade; an explicit
/// `--fog` still wins over either default. `--frame`
/// (SAI-012) samples trajectories at that world-clock frame
/// and is not combined with `--move`, which displaces the static pose
/// of a free instance and refuses rig-owned ones (SAI-139). `--rehearsal`
/// (SAI-014) reads a rehearsal document instead of a scene, encodes the
/// full MP4 with its manifest and is not combined with `--preview`, `--move`
/// or `--frame`.
pub fn parse(args: &[String]) -> Result<Options, SceneError> {
    let mut scene: Option<String> = None;
    let mut preview: Option<String> = None;
    let mut move_id: Option<String> = None;
    let mut move_delta = [0.0; 3];
    let mut appearance = Appearance::no_effects();
    let mut look_name: Option<String> = None;
    let mut explicit_fog = false;
    let mut explicit_water = false;
    let mut legibility = false;
    let mut frame: Option<u32> = None;
    let mut rehearsal: Option<String> = None;
    let mut rest = args.iter();
    // Value of a `--name VALUE` or `--name=VALUE` option.
    macro_rules! value_of {
        ($name:literal, $inline:expr) => {
            match $inline {
                Some(v) => v.to_string(),
                None => rest
                    .next()
                    .ok_or_else(|| {
                        SceneError::without_path(
                            INVALID_ARGUMENT,
                            concat!("Missing the value of ", $name),
                        )
                    })?
                    .clone(),
            }
        };
    }
    while let Some(arg) = rest.next() {
        if arg == "--preview" || arg.starts_with("--preview=") {
            let inline = arg.strip_prefix("--preview=");
            preview = Some(value_of!("--preview", inline));
        } else if arg == "--move" || arg.starts_with("--move=") {
            let inline = arg.strip_prefix("--move=");
            let value = value_of!("--move", inline);
            let (id, delta) = parse_displacement(&value)?;
            move_id = Some(id);
            move_delta = delta;
        } else if arg == "--vista"
            || arg == "--view"
            || arg.starts_with("--vista=")
            || arg.starts_with("--view=")
        {
            let inline = arg
                .strip_prefix("--vista=")
                .or_else(|| arg.strip_prefix("--view="));
            let value = value_of!("--vista", inline);
            appearance.view = match value.as_str() {
                "neutra" | "neutral" => AppearanceView::Neutral,
                "noche-azul" | "noche_azul" | "noche" | "blue-night" => AppearanceView::BlueNight,
                "wet-night" => AppearanceView::WetNight,
                other => {
                    return Err(SceneError::without_path(
                        INVALID_ARGUMENT,
                        format!(
                            "The view {other} does not exist: use neutra, noche-azul or wet-night"
                        ),
                    ));
                }
            };
        } else if arg == "--look" || arg.starts_with("--look=") {
            let inline = arg.strip_prefix("--look=");
            look_name = Some(value_of!("--look", inline));
        } else if arg == "--niebla"
            || arg == "--fog"
            || arg.starts_with("--niebla=")
            || arg.starts_with("--fog=")
        {
            let inline = arg
                .strip_prefix("--niebla=")
                .or_else(|| arg.strip_prefix("--fog="));
            let value = value_of!("--niebla", inline);
            appearance.fog = value.trim().parse::<f32>().map_err(|_| {
                SceneError::without_path(
                    INVALID_ARGUMENT,
                    format!("The fog density {value} is not a number between 0 and 1"),
                )
            })?;
            explicit_fog = true;
        } else if arg == "--ambar"
            || arg == "--amber"
            || arg.starts_with("--ambar=")
            || arg.starts_with("--amber=")
        {
            let inline = arg
                .strip_prefix("--ambar=")
                .or_else(|| arg.strip_prefix("--amber="));
            let value = value_of!("--ambar", inline);
            appearance.amber = parse_amber(&value)?;
        } else if arg == "--semilla"
            || arg == "--seed"
            || arg.starts_with("--semilla=")
            || arg.starts_with("--seed=")
        {
            let inline = arg
                .strip_prefix("--semilla=")
                .or_else(|| arg.strip_prefix("--seed="));
            let value = value_of!("--semilla", inline);
            appearance.seed = value.trim().parse::<u64>().map_err(|_| {
                SceneError::without_path(
                    INVALID_ARGUMENT,
                    format!("The seed {value} is not an integer greater than or equal to 0"),
                )
            })?;
        } else if arg == "--instante"
            || arg == "--instant"
            || arg.starts_with("--instante=")
            || arg.starts_with("--instant=")
        {
            let inline = arg
                .strip_prefix("--instante=")
                .or_else(|| arg.strip_prefix("--instant="));
            let value = value_of!("--instante", inline);
            appearance.instant = value.trim().parse::<f32>().map_err(|_| {
                SceneError::without_path(
                    INVALID_ARGUMENT,
                    format!("The instant {value} is not a valid number of seconds"),
                )
            })?;
        } else if arg == "--agua-simple" || arg == "--simple-water" {
            appearance.simple_water = true;
            explicit_water = true;
        } else if arg == "--legibilidad" || arg == "--legibility" {
            legibility = true;
        } else if arg == "--fotograma"
            || arg == "--frame"
            || arg.starts_with("--fotograma=")
            || arg.starts_with("--frame=")
        {
            let inline = arg
                .strip_prefix("--fotograma=")
                .or_else(|| arg.strip_prefix("--frame="));
            let value = value_of!("--fotograma", inline);
            frame = Some(value.trim().parse::<u32>().map_err(|_| {
                SceneError::without_path(
                    INVALID_ARGUMENT,
                    format!("The frame {value} is not an integer greater than or equal to 0"),
                )
            })?);
        } else if arg == "--ensayo"
            || arg == "--rehearsal"
            || arg.starts_with("--ensayo=")
            || arg.starts_with("--rehearsal=")
        {
            let inline = arg
                .strip_prefix("--ensayo=")
                .or_else(|| arg.strip_prefix("--rehearsal="));
            rehearsal = Some(value_of!("--ensayo", inline));
        } else if scene.is_none() {
            scene = Some(arg.clone());
        } else {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                "Surplus arguments. Try saiakera help",
            ));
        }
    }
    if let Some(name) = &look_name {
        // Named look (SAI-170): the descriptor's portable
        // defaults. Explicit --fog/--simple-water still win.
        match name.as_str() {
            "wet-night" => {
                appearance.view = AppearanceView::WetNight;
                if !explicit_fog {
                    appearance.fog = 0.55;
                }
                if !explicit_water {
                    appearance.simple_water = true;
                }
            }
            "dusk" => {
                appearance.view = AppearanceView::Neutral;
                if !explicit_fog {
                    appearance.fog = 0.0;
                }
            }
            other => {
                return Err(SceneError::without_path(
                    INVALID_ARGUMENT,
                    format!("The look {other} does not exist: use dusk or wet-night"),
                ));
            }
        }
    }
    if appearance.view == AppearanceView::BlueNight {
        if !explicit_fog {
            appearance.fog = 0.35;
        }
        if !explicit_water {
            appearance.simple_water = true;
        }
    }
    if appearance.view == AppearanceView::WetNight && look_name.is_none() {
        if !explicit_fog {
            appearance.fog = 0.55;
        }
        if !explicit_water {
            appearance.simple_water = true;
        }
    }
    appearance
        .validate()
        .map_err(|cause| SceneError::without_path(INVALID_ARGUMENT, cause))?;
    if frame.is_some() && move_id.is_some() {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "--fotograma and --move are not combined: the frame already fixes the pose",
        ));
    }
    if rehearsal.is_some() && (preview.is_some() || move_id.is_some() || frame.is_some()) {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "--ensayo is not combined with --preview, --move or --fotograma: \
             the rehearsal already fixes destination, poses and full path",
        ));
    }
    let scene =
        scene.ok_or_else(|| SceneError::without_path(INVALID_ARGUMENT, "Missing the scene"))?;
    Ok(Options {
        scene,
        preview,
        move_id,
        move_delta,
        appearance,
        legibility,
        frame,
        rehearsal,
    })
}

/// Reads amber color as `R,G,B`, each channel 0..=255.
fn parse_amber(text: &str) -> Result<[f32; 3], SceneError> {
    let partes: Vec<&str> = text.split(',').collect();
    if partes.len() != 3 {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "The amber color is written R,G,B, each channel between 0 and 255",
        ));
    }
    let mut amber = [0.0; 3];
    for (k, part) in partes.iter().enumerate() {
        let value = part.trim().parse::<f32>().map_err(|_| {
            SceneError::without_path(
                INVALID_ARGUMENT,
                format!("The amber channel {part} is not a number between 0 and 255"),
            )
        })?;
        if !value.is_finite() || !(0.0..=255.0).contains(&value) {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                format!("The amber channel {part} leaves the RGB domain 0..=255"),
            ));
        }
        amber[k] = value;
    }
    Ok(amber)
}

/// Reads a displacement written as `ID=DX,DY,DZ`, in meters.
fn parse_displacement(text: &str) -> Result<(String, [f32; 3]), SceneError> {
    let (id, medidas) = text.split_once('=').ok_or_else(|| {
        SceneError::without_path(
            INVALID_ARGUMENT,
            "The displacement is written ID=DX,DY,DZ, in meters",
        )
    })?;
    if !valid_id(id) {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "The displacement does not name an instance",
        ));
    }
    let partes: Vec<&str> = medidas.split(',').collect();
    if partes.len() != 3 {
        return Err(SceneError::without_path(
            INVALID_ARGUMENT,
            "The displacement carries three measures: DX,DY,DZ",
        ));
    }
    let mut delta = [0.0; 3];
    for (k, part) in partes.iter().enumerate() {
        let value = part.trim().parse::<f32>().map_err(|_| {
            SceneError::without_path(
                INVALID_ARGUMENT,
                format!("The displacement {part} is not a number in meters"),
            )
        })?;
        if !value.is_finite() {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                "The displacement is not a finite number",
            ));
        }
        delta[k] = value;
    }
    Ok((id.to_string(), delta))
}

/// Reads the scene, resolves it, writes the preview and returns the report.
///
/// With `--rehearsal` (SAI-014) the path is a rehearsal document: it encodes the
/// full MP4 with its manifest and the rest of the report describes the
/// embedded scene at its static pose, as always. The static preview
/// verdict, the required-cut verdict and film coverage stay
/// independent (SAI-206, [`exit_verdict`]): the base camera behind
/// the static preview cannot move the movie verdict, and the exit
/// signal is `Report::exit_passed` alone. A `--move` naming a
/// rig-owned instance (bone host or attachment instance, SAI-139)
/// fails with [`RIG_OWNED_MOVE`] before anything is displaced or
/// written.
pub fn run(opts: &Options) -> Result<Report, SceneError> {
    let (mut scene, rehearsal_report) = match &opts.rehearsal {
        Some(destino) => {
            let raw = fs::read(&opts.scene).map_err(|e| {
                SceneError::without_path(INVALID_SCENE, format!("Cannot read {}: {e}", opts.scene))
            })?;
            let doc: rehearsal::Rehearsal = serde_json::from_slice(&raw).map_err(|e| {
                SceneError::without_path(
                    INVALID_SCENE,
                    format!("The rehearsal document does not meet the contract: {e}"),
                )
            })?;
            let informe = rehearsal::generate(&doc, destino, &opts.appearance)?;
            (doc.scene, Some(informe))
        }
        None => {
            let raw = fs::read(&opts.scene).map_err(|e| {
                SceneError::without_path(INVALID_SCENE, format!("Cannot read {}: {e}", opts.scene))
            })?;
            let scene: Assembly = serde_json::from_slice(&raw).map_err(|e| {
                SceneError::without_path(
                    INVALID_SCENE,
                    format!("The scene does not meet the contract: {e}"),
                )
            })?;
            (scene, None)
        }
    };
    scene.validate()?;
    let move_applied = match &opts.move_id {
        None => None,
        Some(id) => {
            let index = scene
                .instances
                .iter()
                .position(|inst| &inst.id == id)
                .ok_or_else(|| {
                    SceneError::with_path(
                        UNKNOWN_INSTANCE,
                        format!("The scene does not declare {id}"),
                        "instances",
                    )
                })?;
            // Rig-owned poses are refused before any edit is
            // claimed (SAI-139): resolution replaces a bone
            // host's local and an attachment instance's world
            // from the pose source, so displacing the declared
            // position would report success for a move that
            // never lands.
            if let Some(owner) = scene.rig_owner(id) {
                let message = match owner {
                    RigOwner::Bone(bone) => format!(
                        "Instance {id} is hosted by rig bone {bone}; forward kinematics \
                         owns its pose, so --move would have no effect: edit the clip, \
                         motion track or bone rest frame instead"
                    ),
                    RigOwner::Attachment(attachment) => format!(
                        "Instance {id} is bound by rig attachment {attachment}; the rig \
                         owns its pose, so --move would have no effect: edit the \
                         attachment binding or the pose source instead"
                    ),
                };
                return Err(SceneError::with_path(
                    RIG_OWNED_MOVE,
                    message,
                    format!("instances[{index}].position"),
                ));
            }
            for (k, d) in opts.move_delta.iter().enumerate() {
                scene.instances[index].position[k] += d;
            }
            Some(MoveReport {
                id: id.clone(),
                delta: opts.move_delta,
            })
        }
    };
    // With --frame the pose comes from the world clock (SAI-012); without it,
    // the usual static v1 pose.
    let resolved = match opts.frame {
        Some(frame) => resolve_at(&scene, frame),
        None => resolve(&scene),
    };
    // The preview is sampled at u = 0, as always: for a fixed camera
    // it is its only position and travelling its declared initial end.
    let camera = camera_at(&scene.camera, &resolved, 0.0)?;
    let (image, measurement, legibility) = draw_with(
        &resolved,
        &camera,
        &scene.road,
        &scene.subject,
        &opts.appearance,
        opts.legibility,
    );
    // SAI-206: each verdict keeps its own truth. `measurement.passed`
    // stays the static preview's verdict (base camera, static pose)
    // in every mode; the rehearsal's required-cut verdict lives in
    // `ensayo` and reaches the exit code only through `exit_passed`
    // below. Detail goes in `ensayo.cortes` and `ensayo.avisos`
    // (published v1 fields).
    let static_visibility_passed = measurement.passed;
    let required_cut_passed = rehearsal_report
        .as_ref()
        .map(|informe| informe.required_cut_passed);
    let exit_passed = exit_verdict(static_visibility_passed, required_cut_passed);
    let preview = match &opts.preview {
        None => None,
        Some(path) => {
            let mut buffer = Vec::new();
            Encoder::new(&mut buffer, 88)
                .encode(&image, W as u16, H as u16, ColorType::Rgb)
                .map_err(|e: EncodingError| {
                    SceneError::without_path(
                        INVALID_SCENE,
                        format!("Cannot encode the preview: {e}"),
                    )
                })?;
            // No partials or overwriting (SAI-040): the preview is published
            // via `crate::publish` —before, a direct `fs::write` truncated an
            // existing destination—.
            crate::publish::publish_bytes(std::path::Path::new(path), &buffer).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    SceneError::without_path(
                        assembly::DESTINATION_EXISTS,
                        format!("The destination already exists and is not touched: {path}"),
                    )
                } else {
                    SceneError::without_path(INVALID_SCENE, format!("Cannot write {path}: {e}"))
                }
            })?;
            Some(path.clone())
        }
    };
    let shapes = shapes(&resolved);
    let counts = Counts {
        instances: resolved.len(),
        boxes: resolved.iter().filter(|r| r.form == Form::Box).count(),
        spheres: resolved.iter().filter(|r| r.form == Form::Sphere).count(),
        shapes: shapes.len(),
        unions: resolved.iter().filter(|r| r.parent.is_some()).count(),
    };
    let instances: Vec<InstanceReport> = resolved
        .iter()
        .map(|r| InstanceReport {
            id: r.id.clone(),
            form: r.form,
            size: r.size,
            radius: r.radius,
            local: r.local.to_array(),
            world: r.world.to_array(),
            parent: r.parent.clone(),
            bounds: r.bounds(),
        })
        .collect();
    Ok(Report {
        schema: SCHEMA,
        name: scene.name.clone(),
        version: scene.version,
        road: RoadReport {
            x_limits: scene.road.x_limits,
            z_limits: scene.road.z_limits,
            span_m: scene.road.x_limits[1] - scene.road.x_limits[0],
        },
        camera: CameraReport {
            eye: scene.camera.eye,
            eye_end: scene.camera.eye_end,
            target: scene.camera.target,
            target_actor: scene.camera.target_actor.clone(),
            mode: scene.camera.mode.name().to_string(),
            fov_deg: scene.camera.fov_deg,
            declared_up: scene.camera.up,
            resolved_up: camera.up.to_array(),
            reserve_vertical: camera.vertical.name().to_string(),
        },
        counts,
        shapes,
        instances,
        measurement,
        static_visibility_passed,
        required_cut_passed,
        film_coverage: rehearsal_report
            .as_ref()
            .map(|informe| informe.film_coverage.clone()),
        exit_passed,
        move_applied,
        frame: opts.frame,
        preview,
        appearance: AppearanceReport {
            view: opts.appearance.view.name().to_string(),
            seed: opts.appearance.seed,
            instant: opts.appearance.instant,
            fog: opts.appearance.fog,
            amber: opts.appearance.amber,
            simple_water: opts.appearance.simple_water,
            legibility_marked: opts.legibility,
        },
        legibility,
        rehearsal: rehearsal_report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example editable scene: three modules and their three lenses.
    fn scene() -> Assembly {
        serde_json::from_str(include_str!("../examples/modulos.json")).unwrap()
    }

    /// Resolved instance by its identifier.
    fn resuelta<'a>(resolved: &'a [Resolved], id: &str) -> &'a Resolved {
        resolved
            .iter()
            .find(|r| r.id == id)
            .expect("the instance is resolved")
    }

    /// SAI-011 AC1: the preview places the three modules and their lenses per the
    /// script, and the joined road goes from -9 to 9 meters.
    #[test]
    fn scene_places_the_three_modules_and_their_lenses() {
        let e = scene();
        e.validate().unwrap();
        assert_eq!(e.road.x_limits, [-9.0, 9.0]);
        assert_eq!(e.road.z_limits, [-1.5, 1.5]);
        let resolved = resolve(&e);
        // The three stretches measure 6 x 0.6 x 3 meters and are joined.
        for (id, x) in [("M1", -6.0), ("M2", 0.0), ("M3", 6.0)] {
            let m = resuelta(&resolved, id);
            assert_eq!(m.form, Form::Box);
            assert_eq!(m.size, Some([6.0, 0.6, 3.0]));
            assert!((m.world.x - x).abs() < 1e-6);
            assert!((m.world.y + 0.3).abs() < 1e-6);
            assert!(m.world.z.abs() < 1e-6);
            assert!((m.bounds().min[0] - (x - 3.0)).abs() < 1e-6);
            assert!((m.bounds().max[0] - (x + 3.0)).abs() < 1e-6);
        }
        // The joined road starts and ends at the stretches' edges.
        assert!((resuelta(&resolved, "M1").bounds().min[0] + 9.0).abs() < 1e-6);
        assert!((resuelta(&resolved, "M3").bounds().max[0] - 9.0).abs() < 1e-6);
        // Each lens lives over its platform, at y = 1 and z = 1.25.
        for (lente, modulo, x) in [("L1", "M1", -6.0), ("L2", "M2", 0.0), ("L3", "M3", 6.0)] {
            let l = resuelta(&resolved, lente);
            assert_eq!(l.form, Form::Sphere);
            assert_eq!(l.radius, Some(0.11));
            assert_eq!(l.parent.as_deref(), Some(modulo));
            assert!((l.world.x - x).abs() < 1e-6);
            assert!((l.world.y - 1.0).abs() < 1e-5);
            assert!((l.world.z - 1.25).abs() < 1e-6);
        }
    }

    /// SAI-011 AC2: moving M1 moves L1 equally, L2 and L3 do not move and
    /// no identifier changes.
    #[test]
    fn moving_one_platform_moves_its_lens_only() {
        let e = scene();
        let antes = resolve(&e);
        let mut movida = e.clone();
        let index = movida
            .instances
            .iter()
            .position(|i| i.id == "M1")
            .expect("M1 exists");
        movida.instances[index].position[2] -= 2.0;
        let despues = resolve(&movida);
        // L1 follows its platform with the same displacement.
        let delta = despues
            .iter()
            .zip(antes.iter())
            .map(|(d, a)| d.world - a.world)
            .collect::<Vec<_>>();
        assert!((delta[0].z + 2.0).abs() < 1e-6);
        assert!((delta[3].z + 2.0).abs() < 1e-6);
        assert!(delta[3].x.abs() < 1e-6 && delta[3].y.abs() < 1e-6);
        // L2 and L3 do not move.
        assert!(delta[4].length() < 1e-6);
        assert!(delta[5].length() < 1e-6);
        // Identifiers do not change.
        let antes_ids: Vec<&str> = antes.iter().map(|r| r.id.as_str()).collect();
        let despues_ids: Vec<&str> = despues.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(antes_ids, despues_ids);
    }

    /// SAI-011 AC2: counting distinguishes instances even when sharing shape.
    #[test]
    fn counting_distinguishes_instances_sharing_shape() {
        let e = scene();
        let resolved = resolve(&e);
        let grupos = shapes(&resolved);
        // Two shapes, six instances.
        assert_eq!(grupos.len(), 2);
        assert_eq!(resolved.len(), 6);
        let caja = grupos
            .iter()
            .find(|s| s.form == Form::Box)
            .expect("the three stretches share shape");
        assert_eq!(caja.size, Some([6.0, 0.6, 3.0]));
        assert_eq!(caja.instances, 3);
        assert_eq!(caja.ids, vec!["M1", "M2", "M3"]);
        let lentes = grupos
            .iter()
            .find(|s| s.form == Form::Sphere)
            .expect("the three lenses share shape");
        assert_eq!(lentes.radius, Some(0.11));
        assert_eq!(lentes.instances, 3);
    }

    /// SAI-011 AC3: a cycle, two equal identifiers, an invalid dimension
    /// and a missing parent are rejected with the datum's path.
    #[test]
    fn invalid_data_rejected_with_its_path() {
        let e = scene();
        e.validate().unwrap();

        // A union cycle: M1 declared child of L1, which already has it.
        let mut cycle = e.clone();
        let i = cycle
            .instances
            .iter()
            .position(|i| i.id == "M1")
            .expect("M1 exists");
        cycle.instances[i].parent = Some("L1".into());
        let err = cycle.validate().unwrap_err();
        assert_eq!(err.code, PARENT_CYCLE);
        assert_eq!(err.path.as_deref(), Some("instances[0].parent"));
        assert!(err.message.contains("L1"), "{}", err.message);

        // Two equal identifiers.
        let mut repeated = e.clone();
        let j = repeated
            .instances
            .iter()
            .position(|i| i.id == "L2")
            .expect("L2 exists");
        repeated.instances[j].id = "L1".into();
        let err = repeated.validate().unwrap_err();
        assert_eq!(err.code, DUPLICATE_ID);
        assert_eq!(err.path.as_deref(), Some("instances[4].id"));

        // An invalid dimension.
        let mut measure = e.clone();
        let k = measure
            .instances
            .iter()
            .position(|i| i.id == "M1")
            .expect("M1 exists");
        measure.instances[k].size = Some([6.0, 0.0, 3.0]);
        let err = measure.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("instances[0].size[1]"));

        // A missing parent.
        let mut orphan = e.clone();
        let l = orphan
            .instances
            .iter()
            .position(|i| i.id == "L3")
            .expect("L3 exists");
        orphan.instances[l].parent = Some("M9".into());
        let err = orphan.validate().unwrap_err();
        assert_eq!(err.code, MISSING_PARENT);
        assert_eq!(err.path.as_deref(), Some("instances[5].parent"));
    }

    /// SAI-011 AC3: a covered subject keeps its identity even if instance
    /// input order changes.
    #[test]
    fn un_sujeto_tapado_conserva_su_identidad_independientemente_del_orden() {
        let mut e = scene();
        // Water-level view: the western module covers the central one.
        e.camera = Camera {
            eye: [-20.0, -0.2, 0.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 30.0,
            up: None,
            mode: CameraMode::Fixed,
        };
        e.subject = "M2".into();
        e.validate().unwrap();
        let camera = ResolvedCamera::new(&e.camera).unwrap();
        let (_, measure) = draw(&resolve(&e), &camera, &e.road, &e.subject);
        assert_eq!(measure.diagnostic, Diagnostic::Covered);
        assert!(measure.isolated_px > 0);
        assert_eq!(measure.visible_px, 0);
        assert_eq!(measure.occluded_by.as_deref(), Some("M1"));
        assert!(!measure.passed);
        // The same world written backwards gives the same subject and same blocker.
        let mut reversed = e.clone();
        reversed.instances.reverse();
        let (_, other) = draw(
            &resolve(&reversed),
            &camera,
            &reversed.road,
            &reversed.subject,
        );
        assert_eq!(other.diagnostic, measure.diagnostic);
        assert_eq!(other.isolated_px, measure.isolated_px);
        assert_eq!(other.visible_px, measure.visible_px);
        assert_eq!(other.occluded_by, measure.occluded_by);
        assert_eq!(other.depth_cm, measure.depth_cm);
    }

    /// SAI-140 tie fixture piece: a 2 m box at `position`, optionally
    /// one part of `actor`.
    fn tie_box(id: &str, actor: Option<&str>, part: Option<&str>, position: [f32; 3]) -> Instance {
        Instance {
            id: id.to_string(),
            form: Form::Box,
            size: Some([2.0, 2.0, 2.0]),
            radius: None,
            position,
            parent: None,
            trajectory: None,
            transform: None,
            actor: actor.map(str::to_string),
            part: part.map(str::to_string),
            representation: None,
        }
    }

    /// SAI-140 tie scene: frontal camera at z = 8 looking at the
    /// origin, subject `hero`, pieces in the given declaration order.
    fn tie_scene(instances: Vec<Instance>) -> Assembly {
        Assembly {
            version: 1,
            name: "sai140-tie".to_string(),
            road: Road {
                x_limits: [-9.0, 9.0],
                z_limits: [-1.5, 1.5],
            },
            camera: Camera {
                eye: [0.0, 0.0, 8.0],
                eye_end: None,
                target: [0.0, 0.0, 0.0],
                target_actor: None,
                fov_deg: 38.0,
                up: None,
                mode: CameraMode::Fixed,
            },
            subject: "hero".to_string(),
            instances,
            rig: None,
            clip: None,
            motion_track: None,
        }
    }

    /// SAI-140 AC1/AC2 (single shared ray): the winner selector
    /// `better` — the one the drawing path folds through — resolves
    /// equal and near-equal depths by identifier order, never by
    /// listing order, while a depth advantage beyond
    /// `TIE_TOLERANCE` wins regardless of identifier. A ray that
    /// misses every piece (background) has no winner.
    #[test]
    fn sai140_better_tie_uses_identifier_order_in_both_orders() {
        fn winner(order: [&str; 2], depths: [f32; 2]) -> String {
            let ids: Vec<String> = order.iter().map(|s| s.to_string()).collect();
            let mut best: Option<(f32, usize)> = None;
            for (i, depth) in depths.iter().enumerate() {
                best = better(best, *depth, i, &ids);
            }
            ids[best.expect("a candidate always wins").1].clone()
        }
        // (depth of "aa", depth of "zz", expected winner).
        for (aa, zz, expected) in [
            (5.0, 5.0, "aa"),     // exact tie: smallest identifier
            (5.0, 4.0, "zz"),     // strictly closer wins, larger id or not
            (5.0, 4.99995, "aa"), // near-equal, "zz" closer by 5e-5: identifier decides
            (5.00005, 5.0, "aa"), // near-equal, "aa" farther by 5e-5: identifier decides
            (5.0, 4.9998, "zz"),  // beyond tolerance (2e-4): closer wins
        ] {
            assert_eq!(
                winner(["aa", "zz"], [aa, zz]),
                expected,
                "aa={aa} zz={zz} listed aa first"
            );
            assert_eq!(
                winner(["zz", "aa"], [zz, aa]),
                expected,
                "aa={aa} zz={zz} listed zz first"
            );
        }
        // Background: a ray missing every piece has no winner.
        let scene = tie_scene(vec![tie_box("aa", None, None, [0.0, 0.0, 0.0])]);
        let resolved = resolve(&scene);
        let ids: Vec<String> = resolved.iter().map(|r| r.id.clone()).collect();
        let mut best: Option<(f32, usize)> = None;
        for (i, r) in resolved.iter().enumerate() {
            if let Some((t, _)) = impact(r, Vec3::new(0.0, 0.0, 8.0), Vec3::Y) {
                best = better(best, t, i, &ids);
            }
        }
        assert_eq!(best, None);
    }

    /// SAI-140 AC1 (drawing path): coincident actor and occluder
    /// boxes resolve to the smallest identifier in both declaration
    /// orders — the occluder when its id is smaller, the actor when
    /// its id is.
    #[test]
    fn sai140_draw_coincident_tie_is_stable_in_both_orders() {
        for (actor_id, blocker_id, blocker_wins) in [
            ("zz_actor", "aa_blocker", true),
            ("aa_actor", "zz_blocker", false),
        ] {
            let mut outcomes = Vec::new();
            for reversed in [false, true] {
                let mut instances = vec![
                    tie_box(actor_id, Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box(blocker_id, None, None, [0.0, 0.0, 0.0]),
                ];
                if reversed {
                    instances.reverse();
                }
                let scene = tie_scene(instances);
                scene.validate().unwrap();
                let resolved = resolve(&scene);
                let camera = ResolvedCamera::new(&scene.camera).unwrap();
                let (_, measure) = draw(&resolved, &camera, &scene.road, &scene.subject);
                assert!(measure.isolated_px > 0, "{actor_id} seen in isolation");
                if blocker_wins {
                    assert_eq!(measure.visible_px, 0);
                    assert_eq!(measure.occluded_by.as_deref(), Some(blocker_id));
                    assert_eq!(measure.diagnostic, Diagnostic::Covered);
                } else {
                    assert_eq!(measure.visible_px, measure.isolated_px);
                    assert_eq!(measure.occluded_by, None);
                    assert_eq!(measure.diagnostic, Diagnostic::Clear);
                }
                outcomes.push((
                    measure.visible_px,
                    measure.isolated_px,
                    measure.occluded_by.clone(),
                ));
            }
            assert_eq!(
                outcomes[0], outcomes[1],
                "declaration order must not change the drawing winner"
            );
        }
    }

    /// The preview produces an encodable image.
    #[test]
    fn preview_encodes_as_image() {
        let e = scene();
        let camera = ResolvedCamera::new(&e.camera).unwrap();
        let (image, measure) = draw(&resolve(&e), &camera, &e.road, &e.subject);
        assert_eq!(image.len(), W * H * 3);
        let mut buffer = Vec::new();
        Encoder::new(&mut buffer, 88)
            .encode(&image, W as u16, H as u16, ColorType::Rgb)
            .unwrap();
        assert_eq!(&buffer[..2], &[0xff, 0xd8]);
        // The overhead lens is seen whole.
        assert!(measure.isolated_px > 0);
        assert_eq!(measure.visible_px, measure.isolated_px);
        assert_eq!(measure.diagnostic, Diagnostic::Clear);
        assert!(measure.passed);
    }

    /// The repository example meets the contract and the command reads it.
    #[test]
    fn command_reads_the_example_scene() {
        let opts = parse(&["examples/modulos.json".into()]).unwrap();
        assert_eq!(opts.scene, "examples/modulos.json");
        let informe = run(&opts).unwrap();
        assert_eq!(informe.schema, SCHEMA);
        assert_eq!(informe.counts.instances, 6);
        assert_eq!(informe.counts.boxes, 3);
        assert_eq!(informe.counts.spheres, 3);
        assert_eq!(informe.counts.shapes, 2);
        assert_eq!(informe.counts.unions, 3);
        assert_eq!(informe.road.x_limits, [-9.0, 9.0]);
        assert_eq!(informe.road.span_m, 18.0);
        assert!(informe.measurement.passed);
    }

    /// SAI-206 mini rehearsal document as JSON: two 4-frame shots,
    /// required direction, subject crossing +X (same geometry as the
    /// rehearsal module's fixture).
    fn sai206_mini_doc() -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "name": "mini",
            "escena": {
                "version": 1,
                "name": "mini-escena",
                "road": { "x_limits": [-9, 9], "z_limits": [-1.5, 1.5] },
                "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
                "subject": "carro",
                "instances": [
                    { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                    { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                      "trayectoria": { "claves": [
                        { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                        { "fotograma": 7, "posicion": [3.5, 0, 0] }
                      ] } }
                ]
            },
            "pelicula": {
                "version": 1, "film": "mini", "fps": 24, "subject": "probe",
                "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
                "shots": [
                    { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "A", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "B", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ],
            "muestras": [3, 4]
        })
    }

    /// Runs `modules::run` in movie mode over `doc` into `dir/name.mp4`.
    fn sai206_run_movie(dir: &std::path::Path, name: &str, doc: &serde_json::Value) -> Report {
        let source = dir.join(format!("{name}.json"));
        std::fs::write(&source, serde_json::to_string(doc).unwrap()).unwrap();
        let destination = dir.join(format!("{name}.mp4"));
        let opts = Options {
            scene: source.to_string_lossy().into_owned(),
            preview: None,
            move_id: None,
            move_delta: [0.0, 0.0, 0.0],
            appearance: Appearance::no_effects(),
            legibility: false,
            frame: None,
            rehearsal: Some(destination.to_string_lossy().into_owned()),
        };
        run(&opts).unwrap()
    }

    /// SAI-206 AC1/AC2/AC3: static visibility, required cut
    /// continuity and film coverage keep independent truths. In
    /// movie mode the exit verdict ignores base-camera-only changes
    /// (identical movie bytes, same exit) and a reversed required
    /// cut fails naming F3→F4; the still-only path is preserved.
    /// Routed by `lane direct` (`modules::tests::`, scripts/gates.sh).
    #[test]
    fn sai206_exit_policy_and_base_camera_independence() {
        // Explicit exit policy, pure.
        assert!(exit_verdict(true, None));
        assert!(!exit_verdict(false, None));
        assert!(exit_verdict(false, Some(true)));
        assert!(!exit_verdict(true, Some(false)));

        // Still-only path preserved: no rehearsal readings, the exit
        // verdict is the static visibility verdict.
        let still = run(&parse(&["examples/modulos.json".into()]).unwrap()).unwrap();
        assert!(still.rehearsal.is_none());
        assert_eq!(still.required_cut_passed, None);
        assert_eq!(still.film_coverage, None);
        assert_eq!(still.static_visibility_passed, still.measurement.passed);
        assert_eq!(still.exit_passed, still.measurement.passed);

        let ffmpeg = std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ffmpeg {
            eprintln!("ffmpeg absent: movie-mode cases skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("sai206-modules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Matching movie, passing required cut, base camera shows the subject.
        let ok = sai206_run_movie(&dir, "ok", &sai206_mini_doc());
        assert!(ok.static_visibility_passed && ok.measurement.passed);
        assert_eq!(ok.required_cut_passed, Some(true));
        assert!(ok.exit_passed);
        let coverage = ok.film_coverage.clone().expect("movie coverage");
        assert_eq!((coverage.total_frames, coverage.encoded_frames), (8, 8));
        assert_eq!(coverage.measured_frames, 4);
        assert_eq!(
            coverage.sampled_ranges,
            vec![rehearsal::FrameRange { start: 2, end: 6 }]
        );
        assert_eq!(
            coverage.unobserved_ranges,
            vec![
                rehearsal::FrameRange { start: 0, end: 2 },
                rehearsal::FrameRange { start: 6, end: 8 },
            ]
        );
        let ok_bytes = std::fs::read(dir.join("ok.mp4")).unwrap();

        // Same document, only the base (scene) camera moved to look
        // away from the subject: static visibility fails, the movie
        // is byte-identical and the exit verdict does not move.
        let mut away = sai206_mini_doc();
        away["escena"]["camera"] = serde_json::json!({
            "eye": [0, 1, 8], "target": [0, 1, 40], "fov_deg": 38, "up": [0, 1, 0]
        });
        let moved = sai206_run_movie(&dir, "away", &away);
        assert!(!moved.static_visibility_passed);
        assert!(!moved.measurement.passed);
        assert_eq!(moved.measurement.isolated_px, 0);
        assert_eq!(moved.required_cut_passed, Some(true));
        assert!(
            moved.exit_passed,
            "base-only change must not move movie exit"
        );
        assert_eq!(
            std::fs::read(dir.join("away.mp4")).unwrap(),
            ok_bytes,
            "identical movie bytes under a base-only camera change"
        );

        // Negative control: invert only the second shot camera. The
        // required cut reverses and fails with both frame numbers,
        // while static visibility keeps its own (passing) truth.
        let mut inverted = sai206_mini_doc();
        inverted["camaras"][1]["camera"]["eye"] = serde_json::json!([0, 1, -8]);
        let failed = sai206_run_movie(&dir, "inverted", &inverted);
        assert!(failed.static_visibility_passed && failed.measurement.passed);
        assert_eq!(failed.required_cut_passed, Some(false));
        assert!(!failed.exit_passed);
        let ensayo = failed.rehearsal.as_ref().expect("movie report");
        assert_eq!(ensayo.cuts[0].frame_before_cut, Some(3));
        assert_eq!(ensayo.cuts[0].frame_after_cut, Some(4));
        assert_eq!(ensayo.warnings.len(), 1);
        assert!(
            ensayo.warnings[0].contains("F3→F4"),
            "{}",
            ensayo.warnings[0]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Command arguments are parsed and errors are readable.
    #[test]
    fn arguments_are_parsed() {
        let o = parse(&[
            "examples/modulos.json".into(),
            "--preview".into(),
            "/tmp/preview.jpg".into(),
        ])
        .unwrap();
        assert_eq!(o.preview.as_deref(), Some("/tmp/preview.jpg"));
        assert_eq!(o.move_id, None);
        let o = parse(&["examples/modulos.json".into(), "--move=M1=0,0,-2".into()]).unwrap();
        assert_eq!(o.move_id.as_deref(), Some("M1"));
        assert_eq!(o.move_delta, [0.0, 0.0, -2.0]);
        assert!(parse(&[]).is_err());
        assert!(parse(&["a".into(), "--move".into(), "M1".into()]).is_err());
        assert!(parse(&["a".into(), "--move=M1=0".into()]).is_err());
        assert!(parse(&["a".into(), "--move=M1=0,0,x".into()]).is_err());
    }

    /// Geometric measure comparable field by field across appearances.
    fn same_measure(a: &Measurement, b: &Measurement) {
        assert_eq!(a.subject, b.subject);
        assert_eq!(a.diagnostic, b.diagnostic);
        assert_eq!(a.isolated_px, b.isolated_px);
        assert_eq!(a.visible_px, b.visible_px);
        assert_eq!(a.occluded_px, b.occluded_px);
        assert_eq!(a.clipped, b.clipped);
        assert_eq!(a.occluded_by, b.occluded_by);
        assert_eq!(a.depth_cm, b.depth_cm);
        assert_eq!(a.passed, b.passed);
    }

    /// SAI-016 AC1: neutral and blue night on the same frame keep
    /// coverage, diagnosis and IDs; only light changes.
    #[test]
    fn night_keeps_coverage_and_measure() {
        let e = scene();
        let camera = ResolvedCamera::new(&e.camera).unwrap();
        let resolved = resolve(&e);
        let (neutral_img, neutral_meas) = draw(&resolved, &camera, &e.road, &e.subject);
        let night = Appearance::night(9, 4.0, 0.35);
        let (night_img, night_meas, _) =
            draw_with(&resolved, &camera, &e.road, &e.subject, &night, false);
        same_measure(&neutral_meas, &night_meas);
        assert_ne!(neutral_img, night_img);
        // Trajectory also does not depend on light: moving at night measures
        // equally to moving neutral through the full command.
        let base = parse(&["examples/modulos.json".into(), "--move=M1=0,0,-2".into()]).unwrap();
        let nocturna = parse(&[
            "examples/modulos.json".into(),
            "--move=M1=0,0,-2".into(),
            "--vista=noche-azul".into(),
            "--semilla=9".into(),
            "--instante=4".into(),
        ])
        .unwrap();
        let inf_base = run(&base).unwrap();
        let night_report = run(&nocturna).unwrap();
        same_measure(&inf_base.measurement, &night_report.measurement);
        let ids_base: Vec<&str> = inf_base.instances.iter().map(|i| i.id.as_str()).collect();
        let night_ids: Vec<&str> = night_report
            .instances
            .iter()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(ids_base, night_ids);
        assert_eq!(night_report.appearance.view, "noche-azul");
        assert_eq!(inf_base.appearance.view, "neutra");
    }

    /// SAI-016 AC2: fog lowers lens contrast and the review mark does not
    /// alter the occlusion rule.
    #[test]
    fn fog_lowers_contrast_and_mark_does_not_touch_measure() {
        let e = scene();
        let camera = ResolvedCamera::new(&e.camera).unwrap();
        let resolved = resolve(&e);
        let clara = draw_with(
            &resolved,
            &camera,
            &e.road,
            &e.subject,
            &Appearance::night(5, 2.0, 0.0),
            false,
        );
        let espesa = draw_with(
            &resolved,
            &camera,
            &e.road,
            &e.subject,
            &Appearance::night(5, 2.0, 0.85),
            false,
        );
        assert!(clara.2.lens_px > 0);
        assert_eq!(espesa.2.lens_px, clara.2.lens_px);
        assert!(
            espesa.2.contrast < clara.2.contrast,
            "niebla 0.85: {} debe contrastar menos que sin niebla: {}",
            espesa.2.contrast,
            clara.2.contrast
        );
        same_measure(&clara.1, &espesa.1);
        // Mark for review: same verdict and same measured contrast.
        let marked = draw_with(
            &resolved,
            &camera,
            &e.road,
            &e.subject,
            &Appearance::night(5, 2.0, 0.85),
            true,
        );
        same_measure(&espesa.1, &marked.1);
        assert_eq!(marked.2.contrast, espesa.2.contrast);
        assert!(marked.2.marked);
        assert_ne!(marked.0, espesa.0);
    }

    /// SAI-016 AC3: same seed and instant reproduce the image; with no
    /// effects the current preview is recovered; out of domain is
    /// rejected in the arguments.
    #[test]
    fn appearance_is_deterministic_and_domain_validates() {
        let e = scene();
        let camera = ResolvedCamera::new(&e.camera).unwrap();
        let resolved = resolve(&e);
        let ap = Appearance::night(11, 8.25, 0.5);
        let (a, _, _) = draw_with(&resolved, &camera, &e.road, &e.subject, &ap, false);
        let (b, _, _) = draw_with(&resolved, &camera, &e.road, &e.subject, &ap, false);
        assert_eq!(a, b);
        let other = Appearance::night(12, 8.25, 0.5);
        let (c, _, _) = draw_with(&resolved, &camera, &e.road, &e.subject, &other, false);
        assert_ne!(a, c);
        let (sin, _) = draw(&resolved, &camera, &e.road, &e.subject);
        let (con, _, _) = draw_with(
            &resolved,
            &camera,
            &e.road,
            &e.subject,
            &Appearance::no_effects(),
            false,
        );
        assert_eq!(sin, con);
        for invalid in [
            "--niebla=1.5",
            "--niebla=-0.1",
            "--niebla=abc",
            "--ambar=300,0,0",
            "--ambar=1,2",
            "--instante=-1",
            "--semilla=-1",
            "--vista=rococo",
        ] {
            assert!(
                parse(&["examples/modulos.json".into(), invalid.into()]).is_err(),
                "should have been rejected {invalid}"
            );
        }
        let o = parse(&[
            "examples/modulos.json".into(),
            "--vista".into(),
            "noche-azul".into(),
            "--niebla=0.2".into(),
            "--ambar=10,20,30".into(),
            "--semilla=3".into(),
            "--instante=1.5".into(),
            "--legibilidad".into(),
        ])
        .unwrap();
        assert_eq!(o.appearance.view, AppearanceView::BlueNight);
        assert_eq!(o.appearance.fog, 0.2);
        assert_eq!(o.appearance.amber, [10.0, 20.0, 30.0]);
        assert_eq!(o.appearance.seed, 3);
        assert_eq!(o.appearance.instant, 1.5);
        assert!(o.appearance.simple_water);
        assert!(o.legibility);
    }

    /// SAI-013 AC1: in the reference overhead (script S09) −Z is up
    /// and +X rightward; the 18 m stretch with both shores fits inside a
    /// 30 m width, measured over the example's projection.
    #[test]
    fn overhead_leaves_minus_z_up_and_x_rightward() {
        let e = scene();
        let camera = ResolvedCamera::new(&e.camera).unwrap();
        assert_eq!(camera.vertical, VerticalReserve::Declared);
        assert!((camera.forward - Vec3::NEG_Y).length() < 1e-6);
        assert!((camera.right - Vec3::X).length() < 1e-6);
        assert!((camera.up - Vec3::NEG_Z).length() < 1e-6);
        // The road's four corners fall inside the frame.
        for (x, z) in [(-9.0, -1.5), (9.0, -1.5), (-9.0, 1.5), (9.0, 1.5)] {
            let (px, py) = camera.project(vec3(x, 0.0, z)).expect("delante");
            assert!((0.0..W as f32).contains(&px), "x={x}: {px}");
            assert!((0.0..H as f32).contains(&py), "z={z}: {py}");
        }
        let (px_east, _) = camera.project(vec3(9.0, 0.0, 0.0)).unwrap();
        let (px_west, _) = camera.project(vec3(-9.0, 0.0, 0.0)).unwrap();
        assert!((px_east - 464.4).abs() < 1.0, "{px_east}");
        assert!((px_west - 111.6).abs() < 1.0, "{px_west}");
        let (_, py_north) = camera.project(vec3(0.0, 0.0, -1.5)).unwrap();
        let (_, py_sur) = camera.project(vec3(0.0, 0.0, 1.5)).unwrap();
        assert!((py_north - 132.6).abs() < 1.0, "{py_north}");
        assert!(py_north < H as f32 * 0.5 && py_sur > H as f32 * 0.5);
        // Visible width at road level: more than the stretch, less than 30 m.
        let ancho = 2.0 * 24.0 * camera.k * W as f32 / H as f32;
        assert!(ancho > 18.0 && ancho < 30.0, "{ancho}");
    }

    /// SAI-013 AC2: travelling and tracking of the same actor sample the
    /// ends and center without changing the subject pose.
    #[test]
    fn travelling_y_seguimiento_muestran_extremos_y_centro_sin_tocar_la_pose() {
        // The JSON declaration arrives with v1-compatible defaults.
        let declared: Camera = serde_json::from_str(
            r#"{"eye":[-10,4,12],"eye_end":[10,4,12],"target":[0,1,0],"target_actor":"L2","modo":"seguimiento"}"#,
        )
        .unwrap();
        assert_eq!(declared.mode, CameraMode::Tracking);
        assert_eq!(declared.fov_deg, 38.0);

        let e = scene();
        let resolved = resolve(&e);
        let pose = |rs: &[Resolved]| {
            rs.iter()
                .map(|r| {
                    let b = r.bounds();
                    (r.id.clone(), r.world.to_array(), b.min, b.max)
                })
                .collect::<Vec<_>>()
        };
        let antes = pose(&resolved);
        let actor = resolved.iter().find(|r| r.id == "L2").unwrap().world;
        let base = Camera {
            eye: [-10.0, 4.0, 12.0],
            eye_end: Some([10.0, 4.0, 12.0]),
            target: [0.0, 1.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Travelling,
        };
        // Travelling: the eye goes end to end through the center; the
        // point target does not change.
        let mut ojos = Vec::new();
        for u in [0.0f32, 0.5, 1.0] {
            let c = camera_at(&base, &resolved, u).unwrap();
            let target = vec3(0.0, 1.0, 0.0);
            assert!(
                ((target - c.eye).normalize() - c.forward).length() < 1e-5,
                "u={u}"
            );
            ojos.push(c.eye);
        }
        assert_eq!(ojos[0], vec3(-10.0, 4.0, 12.0));
        assert_eq!(ojos[1], vec3(0.0, 4.0, 12.0));
        assert_eq!(ojos[2], vec3(10.0, 4.0, 12.0));
        // Tracking: the same ends, always looking at the actor.
        let seguimiento = Camera {
            target_actor: Some("L2".into()),
            mode: CameraMode::Tracking,
            ..base.clone()
        };
        let mut scene_right = e.clone();
        scene_right.camera = seguimiento.clone();
        scene_right.validate().unwrap();
        let mut eyes_right = Vec::new();
        for u in [0.0f32, 0.5, 1.0] {
            let c = camera_at(&seguimiento, &resolved, u).unwrap();
            assert_eq!(resolve_target(&seguimiento, &resolved).unwrap(), actor);
            assert!(((actor - c.eye).normalize() - c.forward).length() < 1e-5);
            eyes_right.push(c.eye);
        }
        assert_eq!(eyes_right[0], ojos[0]);
        assert_eq!(eyes_right[1], ojos[1]);
        assert_eq!(eyes_right[2], ojos[2]);
        // Outside 0..=1 nothing is sampled.
        assert_eq!(
            camera_at(&base, &resolved, 1.5).unwrap_err().code,
            INVALID_ARGUMENT
        );
        // The world pose is the same before and after rehearsing cameras.
        assert_eq!(pose(&resolve(&e)), antes);
        assert_eq!(pose(&resolved), antes);
    }

    /// SAI-013 AC2: singular orientation applies the documented reserve
    /// and signals it, instead of degenerating silently.
    #[test]
    fn singular_orientation_applies_and_signals_reserve() {
        let cenital = |up: Option<[f32; 3]>| Camera {
            eye: [0.0, 24.0, 0.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up,
            mode: CameraMode::Fixed,
        };
        // Declared vertical parallel to overhead gaze: −Z reserve,
        // the same base as with the script vertical.
        let c = ResolvedCamera::new(&cenital(Some([0.0, 1.0, 0.0]))).unwrap();
        assert_eq!(c.vertical, VerticalReserve::ReserveNegZ);
        assert_eq!(c.vertical.name(), "reserva:-Z");
        assert!((c.right - Vec3::X).length() < 1e-6);
        assert!((c.up - Vec3::NEG_Z).length() < 1e-6);
        // Undeclared, Y axis rules, also parallel: the same reserve.
        let c = ResolvedCamera::new(&cenital(None)).unwrap();
        assert_eq!(c.vertical, VerticalReserve::ReserveNegZ);
        // Looking at −Z with −Z vertical moves to the second reserve, +X.
        let frontal = Camera {
            eye: [0.0, 0.0, 10.0],
            up: Some([0.0, 0.0, -1.0]),
            ..cenital(None)
        };
        let c = ResolvedCamera::new(&frontal).unwrap();
        assert_eq!(c.vertical, VerticalReserve::ReservePlusX);
        assert!((c.right - Vec3::NEG_Y).length() < 1e-6);
        assert!((c.up - Vec3::X).length() < 1e-6);
        assert!(c.right.dot(c.forward).abs() < 1e-6 && c.up.dot(c.forward).abs() < 1e-6);
    }

    /// SAI-013 AC3: invalid field of view, missing target and camera
    /// inside a solid are signaled before certifying the shot.
    #[test]
    fn fov_target_and_solid_signaled_before_certifying() {
        let e = scene();
        for fov in [0.0, 121.0, f32::NAN] {
            let mut invalid = e.clone();
            invalid.camera.fov_deg = fov;
            let err = invalid.validate().unwrap_err();
            assert_eq!(err.code, INVALID_DIMENSION, "fov {fov}");
            assert_eq!(err.path.as_deref(), Some("camera.fov_deg"));
            assert_eq!(
                ResolvedCamera::new(&invalid.camera).unwrap_err().code,
                INVALID_DIMENSION
            );
        }
        // Actor target that does not exist.
        let mut no_actor = e.clone();
        no_actor.camera.target_actor = Some("NOPE".into());
        let err = no_actor.validate().unwrap_err();
        assert_eq!(err.code, UNKNOWN_INSTANCE);
        assert_eq!(err.path.as_deref(), Some("camera.target_actor"));
        let resolved = resolve(&e);
        let err = camera_at(&no_actor.camera, &resolved, 0.0).unwrap_err();
        assert_eq!(err.code, UNKNOWN_INSTANCE);
        assert_eq!(err.path.as_deref(), Some("camera.target_actor"));
        // Eye over the point target.
        let mut to_target = e.clone();
        to_target.camera.target = to_target.camera.eye;
        let err = ResolvedCamera::new(&to_target.camera).unwrap_err();
        assert_eq!(err.path.as_deref(), Some("camera.target"));
        // Tracking without actor.
        let mut no_tracking = e.clone();
        no_tracking.camera.mode = CameraMode::Tracking;
        no_tracking.camera.eye_end = Some([4.0, 24.0, 0.0]);
        assert_eq!(
            no_tracking.validate().unwrap_err().path.as_deref(),
            Some("camera.target_actor")
        );
        // Camera inside a box and inside a sphere.
        let mut inside = e.clone();
        inside.camera.eye = [0.0, -0.3, 0.0];
        inside.camera.target = [0.0, 0.0, 10.0];
        let err = inside.validate().unwrap_err();
        assert_eq!(err.code, CAMERA_INSIDE_SOLID);
        assert_eq!(err.path.as_deref(), Some("camera.eye"));
        assert!(err.message.contains("M2"), "{}", err.message);
        assert_eq!(
            camera_at(&inside.camera, &resolved, 0.0).unwrap_err().code,
            CAMERA_INSIDE_SOLID
        );
        let mut in_sphere = e.clone();
        in_sphere.camera.eye = [-6.0, 1.0, 1.25];
        let err = in_sphere.validate().unwrap_err();
        assert_eq!(err.code, CAMERA_INSIDE_SOLID);
        assert!(err.message.contains("L1"), "{}", err.message);
        // The final end is also checked.
        let mut end_inside = e.clone();
        end_inside.camera.mode = CameraMode::Travelling;
        end_inside.camera.eye_end = Some([0.0, -0.3, 0.0]);
        let err = end_inside.validate().unwrap_err();
        assert_eq!(err.code, CAMERA_INSIDE_SOLID);
        assert_eq!(err.path.as_deref(), Some("camera.eye_end"));
        // On the surface it is not inside: not signaled.
        let mut on_face = e.clone();
        on_face.camera.eye = [3.0, -0.3, 0.0];
        on_face.camera.target = [0.0, 0.0, 10.0];
        on_face.validate().unwrap();
    }

    /// SAI-013 AC3: changing camera does not alter another take nor the world.
    #[test]
    fn changing_camera_does_not_alter_another_take() {
        let e = scene();
        let resolved = resolve(&e);
        let camara_a = ResolvedCamera::new(&e.camera).unwrap();
        let (_, antes) = draw(&resolved, &camara_a, &e.road, &e.subject);
        let poses_antes: Vec<[f32; 3]> = resolved.iter().map(|r| r.world.to_array()).collect();
        // Rehearse another camera at its three instants and resolve again.
        let other = Camera {
            eye: [-10.0, 4.0, 12.0],
            eye_end: Some([10.0, 4.0, 12.0]),
            target: [0.0, 1.0, 0.0],
            target_actor: Some("L2".into()),
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Tracking,
        };
        for u in [0.0f32, 0.5, 1.0] {
            let _ = camera_at(&other, &resolved, u).unwrap();
        }
        let resueltas2 = resolve(&e);
        assert_eq!(
            resueltas2
                .iter()
                .map(|r| r.world.to_array())
                .collect::<Vec<_>>(),
            poses_antes
        );
        let (_, despues) = draw(&resueltas2, &camara_a, &e.road, &e.subject);
        same_measure(&antes, &despues);
        assert_eq!(camara_a.eye, Vec3::new(0.0, 24.0, 0.0));
    }

    /// El paso scene with trajectories: the fixture derived from the
    /// script beats and actors (convergence F144→F576, latch F648→F720
    /// and cart march F720→F920).
    fn step_scene() -> Assembly {
        serde_json::from_str(include_str!("../examples/paso-trayectorias.json")).unwrap()
    }

    /// World position of an instance at a world frame.
    fn en(scene: &Assembly, frame: u32, id: &str) -> Vec3 {
        let resolved = resolve_at(scene, frame);
        resuelta(&resolved, id).world
    }

    /// SAI-012 AC1: from F144 modules converge, at F576 their three
    /// centers reach z = 0 with each light keeping its module's displacement,
    /// and the latch closes first time at F720
    /// (declared closing tolerance: 1 mm over the closed center).
    #[test]
    fn modules_converge_and_latch_closes_at_f720() {
        let e = step_scene();
        e.validate().unwrap();
        // Still at initial positions until starting at F144.
        for f in [0, 143, 144] {
            assert!((en(&e, f, "M1").z - 9.0).abs() < 1e-6, "M1 F{f}");
            assert!((en(&e, f, "M2").z + 9.0).abs() < 1e-6, "M2 F{f}");
            assert!((en(&e, f, "M3").z - 12.0).abs() < 1e-6, "M3 F{f}");
        }
        // Still converging at F575 and together at F576, over the road.
        assert!(en(&e, 575, "M1").z > 0.0 && en(&e, 575, "M1").z < 0.01);
        for (id, x) in [("M1", -6.0), ("M2", 0.0), ("M3", 6.0)] {
            let centro = en(&e, 576, id);
            assert!(centro.z.abs() < 1e-6, "{id} F576 z={}", centro.z);
            assert!((centro.x - x).abs() < 1e-6 && (centro.y + 0.3).abs() < 1e-6);
            assert!(en(&e, 959, id).z.abs() < 1e-6, "{id} permanece");
        }
        // Each light keeps exactly its module's displacement.
        for f in [0, 144, 360, 575, 576, 720, 959] {
            for (lente, modulo) in [("L1", "M1"), ("L2", "M2"), ("L3", "M3")] {
                let desplazamiento_luz = en(&e, f, lente) - en(&e, 0, lente);
                let desplazamiento_modulo = en(&e, f, modulo) - en(&e, 0, modulo);
                assert!(
                    (desplazamiento_luz - desplazamiento_modulo).length() < 1e-6,
                    "{lente} no sigue a {modulo} en F{f}"
                );
            }
        }
        // The latch (closed center x = -9.05) closes first time at F720.
        let cerrado = -9.05f32;
        let first_hit = (0..=959).find(|&f| (en(&e, f, "seguro").x - cerrado).abs() <= 1e-3);
        assert_eq!(first_hit, Some(720));
        assert!((en(&e, 720, "seguro").x - cerrado).abs() < 1e-6);
        assert!(
            (en(&e, 719, "seguro").x - cerrado).abs() > 1e-3,
            "F719 still open: x={}",
            en(&e, 719, "seguro").x
        );
    }

    /// SAI-012 AC2: the cart center is worth −0.625/−0.5/−0.375 m at
    /// F815/F816/F817 (±1 mm) and stays at x = 11 from F920 to F959. The
    /// acceleration and braking midpoints confirm the beats' uniform acceleration,
    /// not a linear chord between keys.
    #[test]
    fn cart_crosses_at_three_meters_per_second_and_stops_at_x_11() {
        let e = step_scene();
        e.validate().unwrap();
        let x = |f: u32| en(&e, f, "carro").x;
        // Script beats, exact at their keys.
        for (f, esperado) in [
            (720, -11.0),
            (744, -9.5),
            (816, -0.5),
            (888, 8.5),
            (896, 9.5),
            (920, 11.0),
        ] {
            assert!(
                (x(f) - esperado).abs() < 1e-6,
                "F{f}: {} != {esperado}",
                x(f)
            );
        }
        // Cut S11/S12 at constant speed: 3 m/s = 0.125 m/frame.
        for (f, esperado) in [(815, -0.625), (816, -0.5), (817, -0.375)] {
            assert!(
                (x(f) - esperado).abs() < 1e-3,
                "F{f}: {} fuera de ±1 mm de {esperado}",
                x(f)
            );
        }
        // Uniform acceleration F720→F744 (u²) and uniform braking
        // F896→F920 (2u−u²): at the midpoint already at 25% / 75%.
        assert!((x(732) + 10.625).abs() < 1e-4, "F732: {}", x(732));
        assert!((x(908) - 10.625).abs() < 1e-4, "F908: {}", x(908));
        // Stopped at the east shore until the last frame.
        for f in 920..=959 {
            let centro = en(&e, f, "carro");
            assert!((centro.x - 11.0).abs() < 1e-6, "F{f}: {}", centro.x);
            assert!(centro.y.abs() < 1e-6 && centro.z.abs() < 1e-6, "F{f}");
        }
        // The sampled pose feeds the tracking camera (SAI-013) without
        // changing clock: at F816 it looks at the cart at x = −0.5.
        let seguimiento = Camera {
            eye: [-10.0, 4.0, 12.0],
            eye_end: Some([10.0, 4.0, 12.0]),
            target: [0.0, 0.0, 0.0],
            target_actor: Some("carro".into()),
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Tracking,
        };
        let resolved = resolve_at(&e, 816);
        let camera = camera_at(&seguimiento, &resolved, 0.0).unwrap();
        let target = en(&e, 816, "carro");
        assert!(((target - camera.eye).normalize() - camera.forward).length() < 1e-5);
    }

    /// SAI-012 AC3: isolated sampling (scene freshly read per call),
    /// sequential and reordered keep poses and orientation
    /// (here: shape and bounds, since the model only translates) within the
    /// declared 1e-6 m tolerance; without trajectories, `resolve_at`
    /// coincides with v1 `resolve` at any frame.
    #[test]
    fn sampling_is_pure_isolated_sequential_and_reordered() {
        let e = step_scene();
        e.validate().unwrap();
        let frames = [
            0u32, 144, 360, 576, 648, 720, 732, 815, 816, 817, 888, 908, 920, 959,
        ];
        let poses = |rs: &[Resolved]| {
            rs.iter()
                .map(|r| r.world.to_array())
                .collect::<Vec<[f32; 3]>>()
        };
        // Isolated: each frame reads from a freshly loaded scene.
        let aislado: Vec<Vec<[f32; 3]>> = frames
            .iter()
            .map(|&f| poses(&resolve_at(&step_scene(), f)))
            .collect();
        // Sequential: the same scene, frame by frame.
        let secuencial: Vec<Vec<[f32; 3]>> =
            frames.iter().map(|&f| poses(&resolve_at(&e, f))).collect();
        assert_eq!(aislado, secuencial);
        // Reordered: descending and with interleaved repeats; each
        // reading must repeat its frame's isolated pose.
        let por_fotograma: BTreeMap<u32, &Vec<[f32; 3]>> =
            frames.iter().copied().zip(aislado.iter()).collect();
        let mut reorden: Vec<u32> = frames.to_vec();
        reorden.reverse();
        reorden.extend([816, 0, 816, 576]);
        for f in reorden {
            let leida = poses(&resolve_at(&e, f));
            assert_eq!(&leida, por_fotograma[&f], "F{f} reordenado");
            // And within declared tolerance, component by component.
            for (a, b) in leida
                .iter()
                .flatten()
                .zip(por_fotograma[&f].iter().flatten())
            {
                assert!((a - b).abs() <= 1e-6, "F{f}: {a} vs {b}");
            }
        }
        // Rigidity: shape and bound size do not change when translating.
        let base = resolve(&e);
        for &f in &frames {
            for (r, b) in resolve_at(&e, f).iter().zip(base.iter()) {
                assert_eq!(r.id, b.id);
                assert_eq!((r.form, r.size, r.radius), (b.form, b.size, b.radius));
                let size = r.bounds();
                let base_side = b.bounds();
                for k in 0..3 {
                    assert!(
                        ((size.max[k] - size.min[k]) - (base_side.max[k] - base_side.min[k])).abs()
                            < 1e-6,
                        "F{f} {} cota {k}",
                        r.id
                    );
                }
            }
        }
        // Without trajectories (v1 example), sampling never moves anything.
        let plana = scene();
        let estatica = poses(&resolve(&plana));
        for f in [0, 576, 816, 959] {
            assert_eq!(
                poses(&resolve_at(&plana, f)),
                estatica,
                "F{f} sin trayectorias"
            );
        }
    }

    /// SAI-012 AC3: two contradictory keys for a position at the same
    /// instant are rejected with cause and path; an identical duplicate
    /// is merged without moving anything. The command samples with `--frame`.
    #[test]
    fn two_contradictory_keys_rejected_and_command_samples() {
        // Contradictory position at F576 for M1.
        let mut invalid = step_scene();
        let keys = &mut invalid.instances[0]
            .trajectory
            .as_mut()
            .expect("M1 lleva trayectoria")
            .keys;
        let ruta = format!("instances[0].trayectoria.claves[{}].fotograma", keys.len());
        keys.push(Key {
            frame: 576,
            position: [-6.0, -0.3, 5.0],
            interpolation: Interp::Linear,
        });
        let err = invalid.validate().unwrap_err();
        assert_eq!(err.code, CONTRADICTORY_KEY);
        assert_eq!(err.path.as_deref(), Some(ruta.as_str()));
        assert!(
            err.message.contains("M1") && err.message.contains("576"),
            "{}",
            err.message
        );
        // Same position with another interpolation also contradicts:
        // interpolation decides the next stretch.
        let mut other = step_scene();
        let keys = &mut other.instances[0]
            .trajectory
            .as_mut()
            .expect("M1 lleva trayectoria")
            .keys;
        let duplicada = keys[2].clone();
        keys.push(Key {
            interpolation: Interp::Accelerates,
            ..duplicada
        });
        assert_eq!(other.validate().unwrap_err().code, CONTRADICTORY_KEY);
        // Identical duplicate: valid, and sampling unchanged.
        let mut duplicate = step_scene();
        let antes = en(&duplicate, 576, "M1");
        duplicate.instances[0]
            .trajectory
            .as_mut()
            .expect("M1 lleva trayectoria")
            .keys
            .push(Key {
                frame: 576,
                position: [-6.0, -0.3, 0.0],
                interpolation: Interp::Linear,
            });
        duplicate.validate().unwrap();
        assert_eq!(en(&duplicate, 576, "M1"), antes);
        // Empty trajectory and non-finite key, with their path.
        let mut empty = step_scene();
        empty.instances[0].trajectory.as_mut().unwrap().keys.clear();
        let err = empty.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert_eq!(err.path.as_deref(), Some("instances[0].trayectoria.claves"));
        let mut non_finite = step_scene();
        non_finite.instances[0].trajectory.as_mut().unwrap().keys[1].position[1] = f32::NAN;
        let err = non_finite.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(
            err.path.as_deref(),
            Some("instances[0].trayectoria.claves[1].posicion[1]")
        );

        // The command: --frame fixes the report pose on the world clock;
        // without it the static pose rules (the cart at origin).
        let opts = parse(&[
            "examples/paso-trayectorias.json".into(),
            "--fotograma=816".into(),
        ])
        .unwrap();
        assert_eq!(opts.frame, Some(816));
        let informe = run(&opts).unwrap();
        assert_eq!(informe.frame, Some(816));
        assert_eq!(informe.counts.instances, 8);
        assert_eq!(informe.counts.boxes, 5);
        assert_eq!(informe.counts.spheres, 3);
        assert_eq!(informe.counts.shapes, 4);
        assert_eq!(informe.counts.unions, 3);
        let carro = informe
            .instances
            .iter()
            .find(|i| i.id == "carro")
            .expect("the cart is in the report");
        assert!((carro.world[0] + 0.5).abs() < 1e-6, "{}", carro.world[0]);
        assert!(carro.world[1].abs() < 1e-6 && carro.world[2].abs() < 1e-6);
        let estatica = parse(&["examples/paso-trayectorias.json".into()]).unwrap();
        let informe = run(&estatica).unwrap();
        assert_eq!(informe.frame, None);
        let carro = informe
            .instances
            .iter()
            .find(|i| i.id == "carro")
            .expect("the cart is in the report");
        assert!((carro.world[0] + 11.0).abs() < 1e-6, "{}", carro.world[0]);
        // Option domain and non-combination with --move.
        for bad_option in ["--fotograma=-1", "--fotograma=816.5", "--fotograma=x"] {
            assert!(
                parse(&["examples/paso-trayectorias.json".into(), bad_option.into()]).is_err(),
                "should have been rejected {bad_option}"
            );
        }
        assert!(
            parse(&[
                "examples/paso-trayectorias.json".into(),
                "--fotograma=816".into(),
                "--move=M1=0,0,1".into(),
            ])
            .is_err()
        );
    }

    /// SAI-012: key declaration order also does not change sampling, and
    /// outside the declared interval the piece stays at the first or last key.
    #[test]
    fn unordered_keys_sample_equal_and_ends_hold() {
        let mut unordered = step_scene();
        for inst in &mut unordered.instances {
            if let Some(trajectory) = &mut inst.trajectory {
                trajectory.keys.reverse();
            }
        }
        unordered.validate().unwrap();
        let ordenada = step_scene();
        for f in [0, 144, 360, 576, 720, 816, 920, 959] {
            for id in ["M1", "M2", "M3", "seguro", "carro"] {
                assert_eq!(en(&unordered, f, id), en(&ordenada, f, id), "F{f} {id}");
            }
        }
        // Clamp at the ends of a minimal trajectory.
        let trajectory = Trajectory {
            keys: vec![
                Key {
                    frame: 100,
                    position: [0.0, 0.0, 0.0],
                    interpolation: Interp::Smooth,
                },
                Key {
                    frame: 200,
                    position: [10.0, 0.0, -4.0],
                    interpolation: Interp::Linear,
                },
            ],
        };
        assert_eq!(trajectory.position_at(0), Vec3::ZERO);
        assert_eq!(trajectory.position_at(100), Vec3::ZERO);
        // Smooth midpoint: shape(0.5) = 0.5 on both axes.
        assert!((trajectory.position_at(150) - vec3(5.0, 0.0, -2.0)).length() < 1e-6);
        assert_eq!(trajectory.position_at(200), vec3(10.0, 0.0, -4.0));
        assert_eq!(trajectory.position_at(u32::MAX), vec3(10.0, 0.0, -4.0));
    }

    /// SAI-110 reference sampling, written from the documented legacy
    /// semantics (stable sort by frame, first identical duplicate wins,
    /// contradictory keys retained in declared order, ends clamped):
    /// the oracle prepared and single-shot sampling must both match.
    fn reference_position(keys: &[Key], frame: u32) -> Vec3 {
        let mut order: Vec<usize> = (0..keys.len()).collect();
        order.sort_by_key(|&i| keys[i].frame);
        let mut deduped: Vec<&Key> = Vec::new();
        for &i in &order {
            let key = &keys[i];
            let duplicate = deduped.last().is_some_and(|prev: &&Key| {
                prev.frame == key.frame
                    && prev.position == key.position
                    && prev.interpolation == key.interpolation
            });
            if !duplicate {
                deduped.push(key);
            }
        }
        let Some(first) = deduped.first() else {
            return Vec3::ZERO;
        };
        if frame <= first.frame {
            return Vec3::from_array(first.position);
        }
        for pair in deduped.windows(2) {
            let (from, to) = (&pair[0], &pair[1]);
            if frame <= to.frame {
                let u = (frame - from.frame) as f32 / (to.frame - from.frame) as f32;
                return Vec3::from_array(from.position)
                    .lerp(Vec3::from_array(to.position), from.interpolation.shape(u));
            }
        }
        Vec3::from_array(deduped.last().expect("has keys").position)
    }

    /// SAI-110: preparation reproduces the legacy per-call normalization
    /// exactly, frame by frame, for empty, single, unsorted, duplicated,
    /// contradictory and every interpolation shape.
    #[test]
    fn sai110_prepared_sampling_matches_legacy_semantics() {
        fn key(frame: u32, position: [f32; 3], interpolation: Interp) -> Key {
            Key {
                frame,
                position,
                interpolation,
            }
        }
        let cases: Vec<Vec<Key>> = vec![
            vec![],
            vec![key(10, [1.0, 2.0, 3.0], Interp::Smooth)],
            vec![
                key(100, [0.0, 0.0, 0.0], Interp::Smooth),
                key(200, [10.0, 0.0, -4.0], Interp::Linear),
            ],
            vec![
                key(200, [10.0, 0.0, -4.0], Interp::Linear),
                key(100, [0.0, 0.0, 0.0], Interp::Smooth),
            ],
            // Identical duplicates, declared out of order.
            vec![
                key(20, [2.0, 0.0, 0.0], Interp::Linear),
                key(10, [1.0, 0.0, 0.0], Interp::Smooth),
                key(10, [1.0, 0.0, 0.0], Interp::Smooth),
                key(0, [0.0, 0.0, 0.0], Interp::Linear),
                key(20, [2.0, 0.0, 0.0], Interp::Linear),
            ],
            // Contradictory position at frame 10 (validation rejects it;
            // unvalidated sampling keeps the legacy outcome).
            vec![
                key(0, [0.0, 0.0, 0.0], Interp::Linear),
                key(10, [10.0, 0.0, 0.0], Interp::Smooth),
                key(10, [20.0, 0.0, 0.0], Interp::Accelerates),
                key(20, [30.0, 0.0, 0.0], Interp::Linear),
            ],
            // Contradictory interpolation at frame 10.
            vec![
                key(0, [0.0, 0.0, 0.0], Interp::Linear),
                key(10, [10.0, 0.0, 0.0], Interp::Linear),
                key(10, [10.0, 0.0, 0.0], Interp::Brakes),
                key(20, [30.0, 0.0, 0.0], Interp::Linear),
            ],
            // Every shape, declared shuffled.
            vec![
                key(150, [15.0, 0.0, 0.0], Interp::Brakes),
                key(0, [0.0, 0.0, 0.0], Interp::Linear),
                key(200, [20.0, 0.0, 0.0], Interp::Linear),
                key(50, [5.0, 0.0, 0.0], Interp::Smooth),
                key(100, [10.0, 0.0, 0.0], Interp::Accelerates),
            ],
        ];
        let frames: Vec<u32> = (0..=210).chain([u32::MAX - 1, u32::MAX]).collect();
        for keys in &cases {
            let trajectory = Trajectory { keys: keys.clone() };
            let prepared = PreparedTrajectory::prepare(&trajectory);
            assert!(
                prepared.keys().windows(2).all(|w| w[0].frame <= w[1].frame),
                "prepared keys sorted: {keys:?}"
            );
            assert!(
                prepared.keys().windows(2).all(|w| {
                    !(w[0].frame == w[1].frame
                        && w[0].position == w[1].position
                        && w[0].interpolation == w[1].interpolation)
                }),
                "prepared keys deduplicated: {keys:?}"
            );
            for &frame in &frames {
                let expected = reference_position(keys, frame);
                assert_eq!(
                    trajectory.position_at(frame),
                    expected,
                    "legacy frame {frame} keys {keys:?}"
                );
                assert_eq!(
                    prepared.position_at(frame),
                    expected,
                    "prepared frame {frame} keys {keys:?}"
                );
            }
        }
    }

    /// SAI-110: a prepared scene resolves exactly like the stateless
    /// sampling, including reversed keys, identical duplicates and the
    /// empty-trajectory reserve; contradictory keys stay rejected.
    #[test]
    fn sai110_prepared_scene_matches_resolve_at() {
        fn assert_same_resolved(actual: &[Resolved], expected: &[Resolved], frame: u32) {
            assert_eq!(actual.len(), expected.len(), "frame {frame}");
            for (a, e) in actual.iter().zip(expected) {
                assert_eq!(a.id, e.id, "frame {frame}");
                assert_eq!(a.local, e.local, "local frame {frame} {}", e.id);
                assert_eq!(a.world, e.world, "world frame {frame} {}", e.id);
                assert_eq!(
                    a.world_linear, e.world_linear,
                    "linear frame {frame} {}",
                    e.id
                );
            }
        }
        let mut scene = step_scene();
        for inst in &mut scene.instances {
            if let Some(trajectory) = &mut inst.trajectory {
                trajectory.keys.reverse();
                let duplicate = trajectory.keys[0].clone();
                trajectory.keys.push(duplicate);
            }
        }
        scene.validate().unwrap();
        let prepared = PreparedScene::new(&scene);
        assert!(std::ptr::eq(prepared.scene(), &scene));
        for frame in [0, 144, 360, 576, 720, 816, 920, 959, u32::MAX] {
            assert_same_resolved(
                &prepared.resolve_at(frame),
                &resolve_at(&scene, frame),
                frame,
            );
        }
        let m1 = prepared.trajectory(0).expect("M1 trajectory prepared");
        assert!(m1.keys().windows(2).all(|w| w[0].frame <= w[1].frame));
        let libre = scene
            .instances
            .iter()
            .position(|inst| inst.trajectory.is_none())
            .expect("a trajectory-free instance");
        assert!(prepared.trajectory(libre).is_none());
        // Empty trajectory: preparation keeps the static reserve.
        let mut empty = step_scene();
        empty.instances[0].trajectory.as_mut().unwrap().keys.clear();
        let prepared_empty = PreparedScene::new(&empty);
        assert!(prepared_empty.trajectory(0).is_none());
        assert_same_resolved(
            &prepared_empty.resolve_at(576),
            &resolve_at(&empty, 576),
            576,
        );
        // Validation still rejects contradictory keys outright.
        let mut contradictory = step_scene();
        let mut clashing = contradictory.instances[0].trajectory.as_mut().unwrap().keys[1].clone();
        clashing.position[0] += 1.0;
        contradictory.instances[0]
            .trajectory
            .as_mut()
            .unwrap()
            .keys
            .push(clashing);
        assert_eq!(
            contradictory.validate().unwrap_err().code,
            CONTRADICTORY_KEY
        );
    }

    /// SAI-124: range sampling validates the definition once per
    /// range call and still matches random-access sampling point
    /// by point, while per-sample charging and invalid-input
    /// rejection keep their exact semantics.
    #[test]
    fn sai124_clip_range_matches_random_access_and_charges_per_sample() {
        use crate::geometry::Radian;
        use crate::motion::clip::{INVALID_CLIP, Keyframe, LoopMode, RootMotionPolicy};
        use crate::operation::{OPERATION_BUDGET_EXCEEDED, OperationContext};

        let clip = ClipDef::new(
            "sai124-range",
            1.0,
            LoopMode::Loop,
            RootMotionPolicy::External,
            vec![
                Keyframe::new(0.0, Pose::rest()),
                Keyframe::new(1.0, Pose::rest().with_angle("j1", Radian(1.0))),
            ],
        );
        let range = clip
            .sample_range_with_context(0.0, 1.0, 0.25, &OperationContext::unlimited())
            .unwrap();
        assert_eq!(range.len(), 5);
        for (k, sample) in range.iter().enumerate() {
            assert_eq!(
                sample,
                &clip.sample(k as f64 * 0.25).unwrap(),
                "range point {k} differs from random access"
            );
        }
        // Two keyframes charge 3 units per sample: 5 samples fit
        // exactly in 15 and abort with 14, before publishing.
        assert!(
            clip.sample_range_with_context(0.0, 1.0, 0.25, &OperationContext::new(15))
                .is_ok()
        );
        let err = clip
            .sample_range_with_context(0.0, 1.0, 0.25, &OperationContext::new(14))
            .unwrap_err();
        assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
        // An invalid definition is rejected by the single upfront
        // validation, before any charging happens.
        let mut invalid = clip.clone();
        invalid.duration = f32::NAN;
        let err = invalid
            .sample_range_with_context(0.0, 1.0, 0.25, &OperationContext::new(0))
            .unwrap_err();
        assert_eq!(err.code, INVALID_CLIP);
    }

    // ---- SAI-076: orbital camera ----

    fn orbit_camera() -> Camera {
        Camera {
            eye: [0.0, 0.0, 0.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Orbital,
        }
    }

    fn assert_vec_near(actual: Vec3, expected: Vec3) {
        assert!(
            (actual - expected).length() < 1.0e-5,
            "{actual:?} != {expected:?}"
        );
    }

    #[test]
    fn sai076_orbit_known_answers() {
        let anchor = Vec3::ZERO;
        // Azimuth 0 is +Z under the default Y up, elevation 0.
        let spec = OrbitSpec::new(Meter(2.0), Radian::ZERO, Radian::ZERO);
        assert_vec_near(spec.eye_at(anchor, None, 0.0).unwrap(), vec3(0.0, 0.0, 2.0));
        assert_vec_near(spec.eye_at(anchor, None, 1.0).unwrap(), vec3(0.0, 0.0, 2.0));
        // A quarter turn to azimuth 90° passes +X at u=1 and 45° at
        // the smoothed midpoint u=0.5.
        let mut quarter = spec;
        quarter.azimuth_end = Some(Radian::from_degrees(90.0));
        assert_vec_near(
            quarter.eye_at(anchor, None, 1.0).unwrap(),
            vec3(2.0, 0.0, 0.0),
        );
        let mid = quarter.eye_at(anchor, None, 0.5).unwrap();
        assert_vec_near(
            mid,
            vec3(std::f32::consts::SQRT_2, 0.0, std::f32::consts::SQRT_2),
        );
        // Deterministic: the same instant resolves bit-equal.
        assert_eq!(quarter.eye_at(anchor, None, 0.5).unwrap(), mid);
        // Elevation 30° at the end lifts the eye onto the cone.
        let mut rising = spec;
        rising.elevation_end = Some(Radian::from_degrees(30.0));
        assert_vec_near(
            rising.eye_at(anchor, None, 1.0).unwrap(),
            vec3(0.0, 1.0, 3.0f32.sqrt()),
        );
        // Radius end stretches the orbit.
        let mut stretching = spec;
        stretching.radius_end = Some(Meter(4.0));
        assert_vec_near(
            stretching.eye_at(anchor, None, 1.0).unwrap(),
            vec3(0.0, 0.0, 4.0),
        );
        // The resolved camera keeps the declared up stable: at
        // azimuth 90° the gaze is -X and the up axis stays +Y (no
        // reserve needed inside the elevation bound).
        let resolved = camera_at_orbit(&quarter, &orbit_camera(), &[], 1.0).unwrap();
        assert_vec_near(resolved.eye, vec3(2.0, 0.0, 0.0));
        assert_vec_near(resolved.forward, vec3(-1.0, 0.0, 0.0));
        assert_vec_near(resolved.up, Vec3::Y);
        assert_eq!(resolved.vertical.name(), "declarada");
    }

    #[test]
    fn sai076_orbit_bounds_rejected() {
        let cases = [
            OrbitSpec::new(Meter(0.0), Radian::ZERO, Radian::ZERO),
            OrbitSpec::new(Meter(1001.0), Radian::ZERO, Radian::ZERO),
            OrbitSpec::new(Meter(f32::NAN), Radian::ZERO, Radian::ZERO),
            OrbitSpec::new(Meter(2.0), Radian::ZERO, Radian::from_degrees(90.0)),
            OrbitSpec {
                radius: Meter(2.0),
                radius_end: None,
                azimuth: Radian::ZERO,
                azimuth_end: Some(Radian(std::f32::consts::TAU * 2.0)),
                elevation: Radian::ZERO,
                elevation_end: None,
            },
        ];
        for spec in cases {
            let err = spec.validate("camera.orbit").unwrap_err();
            assert_eq!(err.code, INVALID_DIMENSION, "{err:?}");
            assert!(
                err.path.as_deref().unwrap().starts_with("camera.orbit."),
                "{err:?}"
            );
        }
        let ok = OrbitSpec::new(Meter(1000.0), Radian::ZERO, Radian::from_degrees(84.0));
        ok.validate("camera.orbit").unwrap();
        let err = ok.eye_at(Vec3::ZERO, None, 1.5).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT);
    }

    #[test]
    fn sai076_orbit_frozen_actor_moving_camera_fixture() {
        let e = scene();
        let resolved = resolve(&e);
        let anchor = resuelta(&resolved, "M2").world;
        let mut camera = orbit_camera();
        camera.target_actor = Some("M2".into());
        let mut spec = OrbitSpec::new(Meter(9.5), Radian::ZERO, Radian::ZERO);
        spec.azimuth_end = Some(Radian::from_degrees(180.0));
        for u in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let cam = camera_at_orbit(&spec, &camera, &resolved, u).unwrap();
            // The actor never moved; only the camera did.
            assert_vec_near(resuelta(&resolved, "M2").world, anchor);
            assert!(((cam.eye - anchor).length() - 9.5).abs() < 1.0e-5, "u={u}");
        }
        let first = camera_at_orbit(&spec, &camera, &resolved, 0.0).unwrap();
        assert_vec_near(first.eye, anchor + vec3(0.0, 0.0, 9.5));
        let last = camera_at_orbit(&spec, &camera, &resolved, 1.0).unwrap();
        assert_vec_near(last.eye, anchor + vec3(0.0, 0.0, -9.5));
        assert!((first.eye - last.eye).length() > 9.0);
    }

    #[test]
    fn sai076_orbit_mode_derives_from_endpoints() {
        let mut camera = orbit_camera();
        camera.eye = [0.0, 0.0, 2.0];
        camera.eye_end = Some([2.0, 0.0, 0.0]);
        assert_vec_near(
            camera_at(&camera, &[], 0.0).unwrap().eye,
            vec3(0.0, 0.0, 2.0),
        );
        assert_vec_near(
            camera_at(&camera, &[], 1.0).unwrap().eye,
            vec3(2.0, 0.0, 0.0),
        );
        assert_vec_near(
            camera_at(&camera, &[], 0.5).unwrap().eye,
            vec3(std::f32::consts::SQRT_2, 0.0, std::f32::consts::SQRT_2),
        );
        // An endpoint beyond the stable-up elevation bound is
        // rejected at its own path, never clamped.
        camera.eye = [0.0, 99.0, 0.01];
        let err = camera_at(&camera, &[], 0.0).unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("camera.eye"));
        // Declared mode coherence: orbital without eye_end.
        let mut e = scene();
        e.camera.mode = CameraMode::Orbital;
        e.camera.eye_end = None;
        let err = e.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("camera.eye_end"));
    }

    #[test]
    fn sai076_orbit_axis_crossing_is_visible_not_silent() {
        // Axis of action along X through the anchor, world Y up.
        let line_point = Vec3::ZERO;
        let line_dir = Vec3::X;
        let camera = orbit_camera();
        let mut spec = OrbitSpec::new(Meter(2.0), Radian::ZERO, Radian::ZERO);
        spec.azimuth_end = Some(Radian::from_degrees(180.0));
        let before = camera_at_orbit(&spec, &camera, &[], 0.0).unwrap();
        let after = camera_at_orbit(&spec, &camera, &[], 1.0).unwrap();
        let side_before = axis_side(before.eye, line_point, line_dir, Vec3::Y);
        let side_after = axis_side(after.eye, line_point, line_dir, Vec3::Y);
        assert!(side_before < 0.0, "{side_before}");
        assert!(side_after > 0.0, "{side_after}");
        // The resolver itself judged nothing: both instants
        // resolve, and the sign flip is the caller's evidence for
        // the existing cut assessment.
        assert_eq!(axis_side(line_point, line_point, line_dir, Vec3::Y), 0.0);
    }

    #[test]
    fn sai076_orbit_json_surface() {
        let camera: Camera = serde_json::from_str(
            r#"{"eye":[0,0,2],"eye_end":[2,0,0],"target":[0,0,0],"mode":"orbital"}"#,
        )
        .unwrap();
        assert_eq!(camera.mode, CameraMode::Orbital);
        assert_eq!(camera.mode.name(), "orbital");
        let spec: OrbitSpec =
            serde_json::from_str(r#"{"radius":2.5,"azimuth":1.5707963,"elevation":0.5}"#).unwrap();
        assert_eq!(spec.radius, Meter(2.5));
        assert_eq!(spec.azimuth_end, None);
    }

    /// Authored orbit declaration used by the SAI-149 tests:
    /// window [36, 84), signed full turn, radius 4 m, height
    /// 1.3 m over the point target at the origin.
    fn authored_orbit(yaw_deg: f32) -> AuthoredOrbit {
        AuthoredOrbit {
            from: 36,
            until: 84,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            yaw_deg,
            radius: Meter(4.0),
            height: Meter(1.3),
            easing: AuthoredOrbitEasing::Smooth,
        }
    }

    /// Local frame whose smoothed window fraction equals
    /// `fraction` (bisection on the monotonic v1 smoothing):
    /// the exact quarter-turn instant of a windowed move.
    fn local_at_fraction(orbit: &AuthoredOrbit, fraction: f32) -> f32 {
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if smooth(mid) < fraction {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        orbit.from as f32 + (orbit.until - orbit.from) as f32 * (lo + hi) / 2.0
    }

    #[test]
    fn sai149_authored_orbit_arc_known_answers() {
        let plus = authored_orbit(360.0);
        let minus = authored_orbit(-360.0);
        plus.validate("camera.orbit").unwrap();
        minus.validate("camera.orbit").unwrap();
        // Compilation: horizontal radius 4 m and height 1.3 m
        // become the three-dimensional radius and elevation of
        // the typed spec; the span is exact, never shortened.
        let spec = plus.spec();
        assert!((spec.radius.0 - 4.0f32.hypot(1.3)).abs() < 1.0e-6);
        assert!((spec.elevation.0 - 1.3f32.atan2(4.0)).abs() < 1.0e-6);
        assert_eq!(spec.azimuth, Radian::ZERO);
        assert!(
            (spec.azimuth_end.unwrap().0 - std::f32::consts::TAU).abs() < 1.0e-5,
            "{spec:?}"
        );
        let anchor = Vec3::ZERO;
        // Window ends hold: before `from` the start position,
        // at `until` (and beyond) the end position — for a full
        // turn the same point, reached from opposite sides.
        assert_vec_near(
            plus.spec().eye_at(anchor, None, plus.u_at(0)).unwrap(),
            vec3(0.0, 1.3, 4.0),
        );
        assert_vec_near(
            plus.spec().eye_at(anchor, None, plus.u_at(36)).unwrap(),
            vec3(0.0, 1.3, 4.0),
        );
        assert_vec_near(
            plus.spec().eye_at(anchor, None, plus.u_at(84)).unwrap(),
            vec3(0.0, 1.3, 4.0),
        );
        assert_vec_near(
            plus.spec().eye_at(anchor, None, plus.u_at(95)).unwrap(),
            vec3(0.0, 1.3, 4.0),
        );
        // Midpoint (F60 of [36, 84)): opposite side, both signs.
        assert_vec_near(
            plus.spec().eye_at(anchor, None, plus.u_at(60)).unwrap(),
            vec3(0.0, 1.3, -4.0),
        );
        assert_vec_near(
            minus.spec().eye_at(anchor, None, minus.u_at(60)).unwrap(),
            vec3(0.0, 1.3, -4.0),
        );
        // Quarter turns: +90° at +X and −90° at −X — opposite
        // positions for opposite declared directions.
        let azimuth_of = |eye: Vec3| eye.x.atan2(eye.z).to_degrees();
        let at = |orbit: &AuthoredOrbit, fraction: f32| {
            let u = (local_at_fraction(orbit, fraction) - orbit.from as f32)
                / (orbit.until - orbit.from) as f32;
            orbit.spec().eye_at(anchor, None, u).unwrap()
        };
        let plus_q = at(&plus, 0.25);
        let minus_q = at(&minus, 0.25);
        assert!((azimuth_of(plus_q) - 90.0).abs() < 0.05, "{plus_q:?}");
        assert!((azimuth_of(minus_q) + 90.0).abs() < 0.05, "{minus_q:?}");
        assert_vec_near(plus_q + minus_q, vec3(0.0, 2.6, 0.0));
        // Continuity: the unwrapped azimuth advances monotonically
        // with no jump and no axis flip over the whole turn.
        let mut previous = 0.0f32;
        let mut unwrapped = 0.0f32;
        for step in 0..=72 {
            let u = step as f32 / 72.0;
            let eye = plus.spec().eye_at(anchor, None, u).unwrap();
            let mut azimuth = azimuth_of(eye);
            while azimuth - previous > 180.0 {
                azimuth -= 360.0;
            }
            while azimuth - previous < -180.0 {
                azimuth += 360.0;
            }
            unwrapped = azimuth;
            assert!(
                (azimuth - previous).abs() < 45.0,
                "jump at u={u}: {previous} -> {azimuth}"
            );
            previous = azimuth;
        }
        assert!((unwrapped - 360.0).abs() < 0.05, "{unwrapped}");
        // Orientation never flips: the declared up stays the
        // used vertical at every quarter of the turn (its
        // projection normal to the tilted gaze still points
        // world +Y; a reserve would mean the axis flipped).
        let base = orbit_camera();
        for fraction in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let local = local_at_fraction(&plus, fraction).round() as u32;
            let resolved = camera_at_authored_orbit(&plus, &base, &[], local).unwrap();
            assert!(
                resolved.up.y > 0.9,
                "fraction {fraction}: {:?}",
                resolved.up
            );
            assert_eq!(resolved.vertical.name(), "declarada", "fraction {fraction}");
        }
        // The declared easing round-trips as its published value.
        let text = serde_json::to_string(&plus).unwrap();
        assert!(text.contains("\"yaw_deg\":360.0"), "{text}");
        assert!(text.contains("\"suave\""), "{text}");
        let again: AuthoredOrbit = serde_json::from_str(&text).unwrap();
        assert_eq!(again, plus);
    }

    #[test]
    fn sai149_authored_orbit_bounds_rejected() {
        let cases: Vec<(AuthoredOrbit, &str)> = vec![
            (authored_orbit(361.0), "camera.orbit.yaw_deg"),
            (authored_orbit(-361.0), "camera.orbit.yaw_deg"),
            (authored_orbit(f32::NAN), "camera.orbit.yaw_deg"),
            (
                AuthoredOrbit {
                    radius: Meter(0.0),
                    ..authored_orbit(90.0)
                },
                "camera.orbit.radius",
            ),
            (
                AuthoredOrbit {
                    radius: Meter(1001.0),
                    ..authored_orbit(90.0)
                },
                "camera.orbit.radius",
            ),
            (
                AuthoredOrbit {
                    height: Meter(100.0),
                    ..authored_orbit(90.0)
                },
                "camera.orbit.height",
            ),
            (
                AuthoredOrbit {
                    from: 84,
                    ..authored_orbit(90.0)
                },
                "camera.orbit.until",
            ),
        ];
        for (orbit, datum) in cases {
            let err = orbit.validate("camera.orbit").unwrap_err();
            assert_eq!(err.code, INVALID_DIMENSION, "{err:?}");
            assert_eq!(err.path.as_deref(), Some(datum), "{err:?}");
        }
        // Exactly one full turn stays admitted, and an 84°
        // elevation (inside the 85° stable-up bound) with it.
        authored_orbit(360.0).validate("camera.orbit").unwrap();
        authored_orbit(-360.0).validate("camera.orbit").unwrap();
        AuthoredOrbit {
            height: Meter(4.0 * 84.0f32.to_radians().tan()),
            ..authored_orbit(90.0)
        }
        .validate("camera.orbit")
        .unwrap();
        // Endpoint-only interpolation still takes the shortest
        // arc: coincident endpoints do not move (the contrast
        // the authored declaration exists to remove).
        let mut camera = orbit_camera();
        camera.eye = [0.0, 0.0, 2.0];
        camera.eye_end = Some([0.0, 0.0, 2.0]);
        assert_vec_near(
            camera_at(&camera, &[], 0.5).unwrap().eye,
            vec3(0.0, 0.0, 2.0),
        );
    }

    /// The SAI-107 articulated fixture: the standard walk
    /// clip over a twelve-bone walker rig (see
    /// `tests/fixtures/sai107/`).
    fn articulated_scene() -> Assembly {
        serde_json::from_str(include_str!("../tests/fixtures/sai107/walk-scene.json")).unwrap()
    }

    fn world_at(scene: &Assembly, frame: u32, id: &str) -> Vec3 {
        resolve_at(scene, frame)
            .iter()
            .find(|r| r.id == id)
            .expect("resolved")
            .world
    }

    #[test]
    fn sai107_legacy_scene_declares_no_articulation() {
        // Additive fields with serde defaults: a v1 document
        // parses with every field absent and serializes
        // without the new keys (published JSON unchanged).
        let e = scene();
        assert!(e.rig.is_none() && e.clip.is_none() && e.motion_track.is_none());
        let text = serde_json::to_string(&e).unwrap();
        for key in ["\"rig\"", "\"clip\"", "\"motion_track\""] {
            assert!(!text.contains(key), "legacy scene serialized {key}");
        }
    }

    #[test]
    fn sai107_articulated_scene_moves_continuously() {
        let e = articulated_scene();
        e.validate().unwrap();
        // One full walk loop (1.2 s at 30 fps): the legs swap
        // phase, the arms counter-swing and the lantern
        // follows the right forearm — driven by clip data,
        // sampled at any frame in any order.
        let shin_start = world_at(&e, 0, "i-shin-l");
        let shin_half = world_at(&e, 18, "i-shin-l");
        assert!(
            shin_start.z > 0.1 && shin_half.z < -0.1,
            "left shin travels {shin_start:?} -> {shin_half:?}"
        );
        let rig = e.rig.as_ref().unwrap();
        let base_resolved = resolve_at(&e, 0);
        let base: BTreeMap<&str, Vec3> = base_resolved
            .iter()
            .map(|r| (r.id.as_str(), r.world))
            .collect();
        let mut moving = 0usize;
        for bone in &rig.bones {
            let host = bone.instance.as_str();
            let travelled = (0..=36_u32)
                .step_by(3)
                .map(|f| (world_at(&e, f, host) - base[host]).length())
                .fold(0.0_f32, f32::max);
            if travelled > 1e-3 {
                moving += 1;
            }
        }
        assert!(
            moving >= 8,
            "at least eight bone hosts travel over one loop, got {moving}"
        );
        // Random access is pure: reordered sampling repeats
        // the sequential poses bit for bit.
        let reordered = world_at(&e, 36, "i-fore-r");
        let after = world_at(&e, 18, "i-fore-r");
        assert_eq!(reordered, world_at(&e, 36, "i-fore-r"));
        assert_eq!(after, world_at(&e, 18, "i-fore-r"));
        assert_ne!(reordered, after);
    }

    #[test]
    fn sai107_articulated_segments_keep_rest_lengths() {
        let e = articulated_scene();
        let rig = e.rig.as_ref().unwrap();
        for frame in [0, 9, 18, 27, 36] {
            let resolved = resolve_at(&e, frame);
            let by_id: BTreeMap<&str, &Resolved> =
                resolved.iter().map(|r| (r.id.as_str(), r)).collect();
            for bone in &rig.bones {
                let Some(parent) = &bone.parent else {
                    continue;
                };
                let parent_bone = rig
                    .bones
                    .iter()
                    .find(|b| b.id == *parent)
                    .expect("parent bone");
                let rest = Vec3::new(
                    bone.rest_translation[0].0,
                    bone.rest_translation[1].0,
                    bone.rest_translation[2].0,
                )
                .length();
                let posed = (by_id[bone.instance.as_str()].world
                    - by_id[parent_bone.instance.as_str()].world)
                    .length();
                assert!(
                    (posed - rest).abs() < 1e-4,
                    "frame {frame} bone {}: rest {rest}, posed {posed}",
                    bone.id
                );
            }
        }
    }

    #[test]
    fn sai107_static_resolve_is_the_fk_rest_pose() {
        let e = articulated_scene();
        e.validate().unwrap();
        let rig = e.rig.as_ref().unwrap();
        let fk = rig.evaluate(&Pose::rest()).unwrap();
        let resolved = resolve(&e);
        for bone_world in &fk.bones {
            let host = resolved
                .iter()
                .find(|r| r.id == bone_world.instance)
                .expect("host resolved");
            assert!(
                (host.world - bone_world.world.translation).length() < 1e-5,
                "host {} rest world differs from FK",
                bone_world.instance
            );
        }
        // The attachment is bound at rest too, not parked at
        // its static declaration.
        let lantern = fk.attachment("lantern").expect("attachment evaluated");
        let bound = resolved
            .iter()
            .find(|r| r.id == "i-lantern")
            .expect("lantern resolved");
        assert!((bound.world - lantern.world.translation).length() < 1e-5);
    }

    #[test]
    fn sai107_attachment_follows_its_bone_rigidly() {
        let e = articulated_scene();
        let reach = (world_at(&e, 0, "i-lantern") - world_at(&e, 0, "i-fore-r")).length();
        assert!((reach - 0.483_733_6_f32).abs() < 1e-4, "reach {reach}");
        for frame in [9, 18, 27, 36] {
            let posed =
                (world_at(&e, frame, "i-lantern") - world_at(&e, frame, "i-fore-r")).length();
            assert!(
                (posed - reach).abs() < 1e-4,
                "frame {frame}: lantern reach {posed} vs {reach}"
            );
        }
        assert!(
            (world_at(&e, 18, "i-lantern") - world_at(&e, 0, "i-lantern")).length() > 0.2,
            "the lantern travels with the swinging forearm"
        );
    }

    #[test]
    fn sai107_articulation_validation_rejections() {
        // Clip without a rig.
        let mut e = articulated_scene();
        e.rig = None;
        let err = e.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert_eq!(err.path.as_deref(), Some("clip"));
        // Bone host with a competing trajectory.
        let mut e = articulated_scene();
        let host = e
            .instances
            .iter_mut()
            .find(|inst| inst.id == "i-shin-l")
            .unwrap();
        host.trajectory = Some(Trajectory {
            keys: vec![Key {
                frame: 0,
                position: [0.0, -0.5, 0.0],
                interpolation: Interp::Linear,
            }],
        });
        let err = e.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert!(
            err.path
                .as_deref()
                .is_some_and(|p| p.ends_with(".trajectory")),
            "path was {:?}",
            err.path
        );
        // Bone host with its own rotation.
        let mut e = articulated_scene();
        let host = e
            .instances
            .iter_mut()
            .find(|inst| inst.id == "i-torso")
            .unwrap();
        host.transform = Some(LocalTransform {
            rotation: Some([0.0, 0.5, 0.0, 0.866_025_4]),
            scale: None,
            pivot: None,
        });
        let err = e.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert!(
            err.path
                .as_deref()
                .is_some_and(|p| p.ends_with(".transform.rotation")),
            "path was {:?}",
            err.path
        );
        // Non-positive clip rate.
        let mut e = articulated_scene();
        e.clip.as_mut().unwrap().frames_per_second = 0.0;
        let err = e.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("clip.frames_per_second"));
        // Rig rest disagreeing with the host position keeps
        // the rig's stable code under the `rig.` prefix.
        let mut e = articulated_scene();
        e.rig.as_mut().unwrap().bones[1].rest_translation[0].0 += 0.1;
        let err = e.validate().unwrap_err();
        assert_eq!(err.code, crate::motion::rig::INVALID_RIG);
        assert!(
            err.path
                .as_deref()
                .is_some_and(|p| p.starts_with("rig.bones")),
            "path was {:?}",
            err.path
        );
    }

    #[test]
    fn sai107_motion_track_replay_matches_clip_resolution() {
        use crate::motion::bake::{BakeLimits, DirectedBakeRequest, bake_directed};
        let mut e = articulated_scene();
        let binding = e.clip.take().expect("binding");
        let rig = e.rig.clone().expect("rig");
        let request =
            DirectedBakeRequest::new("sai107-test", rig, binding.clip.clone(), 1.0 / 30.0, 36);
        let track = bake_directed(&request, &BakeLimits::default()).unwrap();
        // Both pose sources at once is ambiguous ownership.
        let mut both = e.clone();
        both.clip = Some(binding.clone());
        both.motion_track = Some(MotionTrackDocument(track.clone()));
        let err = both.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert_eq!(err.path.as_deref(), Some("motion_track"));
        // Track replay resolves the same worlds as live clip
        // sampling at the stored instants, and holds the end
        // sample beyond the stored window.
        let mut replay = e;
        replay.motion_track = Some(MotionTrackDocument(track));
        replay.validate().unwrap();
        let live = articulated_scene();
        for frame in [0, 9, 18, 36] {
            for host in ["i-shin-l", "i-fore-r", "i-lantern"] {
                let difference =
                    (world_at(&replay, frame, host) - world_at(&live, frame, host)).length();
                assert!(
                    difference < 1e-4,
                    "frame {frame} {host}: track vs clip differ by {difference}"
                );
            }
        }
        assert_eq!(
            world_at(&replay, 999, "i-fore-r"),
            world_at(&replay, 36, "i-fore-r"),
            "beyond the window the last sample holds"
        );
    }

    /// SAI-139: `--move` on a rig-owned instance is refused with
    /// the pinned code instead of reporting a displacement that
    /// forward kinematics overwrites; free instances (the ground
    /// root and the non-host head descendant) still move, and an
    /// unknown identifier keeps its own diagnostic.
    #[test]
    fn sai139_move_refuses_rig_owned_instances() {
        let walk = "tests/fixtures/sai107/walk-scene.json";
        // Bone host (rig root): refused before success is claimed.
        let opts = parse(&[walk.into(), "--move=i-pelvis=1,0,0".into()]).unwrap();
        let err = run(&opts).unwrap_err();
        assert_eq!(err.code, RIG_OWNED_MOVE);
        assert_eq!(err.path.as_deref(), Some("instances[1].position"));
        assert!(
            err.message.contains("i-pelvis") && err.message.contains("pelvis"),
            "{}",
            err.message
        );
        // Attachment instance: same ownership, same refusal.
        let opts = parse(&[walk.into(), "--move=i-lantern=0,1,0".into()]).unwrap();
        let err = run(&opts).unwrap_err();
        assert_eq!(err.code, RIG_OWNED_MOVE);
        assert!(err.message.contains("lantern"), "{}", err.message);
        // Free root: the displacement lands in the resolved pose
        // and leaves the rig-owned pelvis untouched.
        let base = run(&parse(&[walk.into()]).unwrap()).unwrap();
        let moved = run(&parse(&[walk.into(), "--move=ground=1,0,0".into()]).unwrap()).unwrap();
        let world = |report: &Report, id: &str| {
            report
                .instances
                .iter()
                .find(|i| i.id == id)
                .expect("resolved")
                .world
        };
        assert_eq!(world(&moved, "ground")[0], world(&base, "ground")[0] + 1.0);
        assert_eq!(world(&moved, "i-pelvis"), world(&base, "i-pelvis"));
        assert_eq!(
            moved.move_applied.as_ref().expect("move reported").id,
            "ground"
        );
        // Non-host descendant of a bone host: its own local is
        // free, so the same edit lands.
        let moved = run(&parse(&[walk.into(), "--move=i-head=1,0,0".into()]).unwrap()).unwrap();
        assert_eq!(world(&moved, "i-head")[0], world(&base, "i-head")[0] + 1.0);
        // Unknown instance keeps precedence over ownership.
        let opts = parse(&[walk.into(), "--move=nope=1,0,0".into()]).unwrap();
        assert_eq!(run(&opts).unwrap_err().code, UNKNOWN_INSTANCE);
    }
}
