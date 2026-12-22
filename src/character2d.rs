//! Reusable 2D character pose (SAI-183): one original
//! layered biped with local pivots, bounded pose tracks,
//! stable draw order and replaceable expression slots,
//! over the portable vector pipeline of SAI-179.
//!
//! A [`CharacterRecipe`] is bounded declarative data: an
//! actor identity ([`crate::film::ActorId`]), a canvas and
//! a film clock reused from [`crate::vector`] /
//! [`crate::film`] (never duplicated), part geometry in
//! part-local pixels whose origin is the part's proximal
//! pivot, joints with typed planar angle limits, semantic
//! hand anchors, expression data and keyframed beats.
//! Nothing here simulates cloth, solves in 3D or runs an
//! external runtime; the declared viewpoint is the planar
//! `front` only, and no measured 3D contact is ever
//! inferred from a planar pose (AC3).
//!
//! Sampling is a pure function of the recipe and the
//! frame integer, exactly like the SAI-070 resolver and
//! the SAI-179 vector plan: forward kinematics composes
//! `world(child) = world(parent) ∘ translate(offset) ∘
//! rotate(angle)` down the parent chain, so the same
//! frame answers identically in any seek order (AC2).
//! The root transform carries actor position, the beat
//! root offset/rotation and the uniform actor scale, so
//! the same actor and hand-anchor identities reuse in a
//! second shot at a different scale (AC3) — only the
//! projected points move, never the ids.
//!
//! Hand anchors reuse the SAI-169 semantic vocabulary:
//! `leftHand` and `rightHand` name the anchor points
//! riding the `hand-l` / `hand-r` parts (the planar
//! counterparts of the evade-fall descriptor's
//! `leftHand`/`rightHand` → `fore-l`/`fore-r` mapping).
//! Swapping an expression replaces only the eye and
//! mouth slot geometry ([`ExpressionDef`]); limb, torso
//! and head keys and both hand anchors stay unchanged
//! (AC2). Posing is one whole-character call per beat
//! or expression — there is no per-joint call surface
//! for a model to drive (AC4); a domain refusal returns
//! the compact per-part failure list and requests
//! exactly one corrected still by reference, with zero
//! encoded images, and a [`CharacterSession`] undo
//! restores the previous appearance of the original
//! actor exactly.

use crate::film::{ActorId, TimeFraction};
use crate::vector::{
    Affine2, CanvasSize, Paint, PathCmd, PathDef, StrokeDef, VectorClock, VectorRecipe,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

/// Identifier of the character recipe schema.
pub const SCHEMA: &str = "saiakera.character2d.v1";
/// Reviewed recipe id under which discovery and MCP
/// publish this character (SAI-156/181 pattern).
pub const RECIPE_ID: &str = "pose-2d-character";
/// Installed descriptor this recipe binds to.
pub const DESCRIPTOR_ID: &str = "character2d";
/// Stable code: the recipe document does not meet the
/// contract (schema, scale, canvas, clock, slots).
pub const INVALID_CHARACTER_RECIPE: &str = "invalid_character_recipe";
/// Stable code: a part-parent chain cycles.
pub const CYCLIC_PARENT: &str = "cyclic_parent";
/// Stable code: a joint reference cannot be mapped to a
/// declared part (or the reverse).
pub const UNMAPPED_JOINT: &str = "unmapped_joint";
/// Stable code: a beat angle lies outside its typed
/// joint limit; the refusal names the nearest bound.
pub const ANGLE_OUT_OF_RANGE: &str = "angle_out_of_range";
/// Stable code: the viewpoint is not the planar `front`
/// this character is authored in.
pub const UNSUPPORTED_VIEWPOINT: &str = "unsupported_viewpoint";
/// Stable code: a part reference names no declared part.
pub const UNKNOWN_PART: &str = "unknown_part";
/// Stable code: an expression id is not declared.
pub const UNKNOWN_EXPRESSION: &str = "unknown_expression";
/// Stable code: a beat name is not declared.
pub const UNKNOWN_BEAT: &str = "unknown_beat";
/// Stable code: a part, joint, expression or beat
/// identifier is repeated.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// Stable code: the requested frame is outside the
/// recipe clock.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Stable code: no earlier appearance stands to undo.
pub const NOTHING_TO_UNDO: &str = "nothing_to_undo";
/// The only viewpoint a planar character is authored
/// in; anything else is refused, never approximated.
pub const SUPPORTED_VIEWPOINT: &str = "front";
/// Semantic hand-anchor ids (SAI-169 vocabulary).
pub const LEFT_HAND_ANCHOR: &str = "leftHand";
/// Semantic hand-anchor ids (SAI-169 vocabulary).
pub const RIGHT_HAND_ANCHOR: &str = "rightHand";
/// Face slot part ids an expression may replace.
pub const EYE_LEFT_PART: &str = "eye-l";
/// Face slot part ids an expression may replace.
pub const EYE_RIGHT_PART: &str = "eye-r";
/// Face slot part ids an expression may replace.
pub const MOUTH_PART: &str = "mouth";
/// Budget of parts in one recipe.
pub const MAX_PARTS: usize = 64;
/// Budget of joints in one recipe.
pub const MAX_JOINTS: usize = 32;
/// Budget of beats in one recipe.
pub const MAX_BEATS: usize = 64;
/// Budget of expressions in one recipe.
pub const MAX_EXPRESSIONS: usize = 16;
/// Budget of frame samples one evaluation may key.
pub const MAX_FRAMES: u32 = crate::vector::MAX_FRAMES;
/// Declared contact claim: a planar pose measures no
/// 3D contact, so the honest value is always this.
pub const CONTACT_CLAIM: &str = "not_inferred_3d";

/// Refusal of a character recipe, pose or expression
/// operation, with a bounded repair suggestion.
#[derive(Clone, Debug, Serialize)]
pub struct CharacterError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub field: Option<String>,
    /// Bounded next step the caller may safely take:
    /// the nearest permitted value or the known ids.
    pub next_action: Option<String>,
}

impl CharacterError {
    fn at(
        code: &'static str,
        message: impl Into<String>,
        field: impl Into<String>,
        next_action: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            field: Some(field.into()),
            next_action: Some(next_action.into()),
        }
    }
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: None,
            next_action: None,
        }
    }
}

impl fmt::Display for CharacterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{} at {field}: {}", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for CharacterError {}

/// One articulated joint: the planar revolute driving a
/// child part about its own proximal pivot. Angles are
/// degrees in output space (y down); the rest angle is
/// zero and every beat angle must lie inside
/// `[min_deg, max_deg]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JointDef {
    /// Semantic joint id (`neck`, `shoulder-l`, ...),
    /// the vocabulary beats and refusals speak.
    pub id: String,
    /// Parent part id the child hangs from.
    pub parent: String,
    /// Child part id this joint rotates.
    pub child: String,
    /// Smallest permitted angle, degrees.
    pub min_deg: f64,
    /// Largest permitted angle, degrees.
    pub max_deg: f64,
}

/// One layered body part. Geometry is part-local pixels
/// with the origin at the part's proximal pivot, so a
/// limb rotates about the joint it hangs from and a
/// child part's pivot sits at `offset_in_parent` in this
/// part's space (the SAI-070 pivot rule, planar).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartDef {
    /// Part id (`torso`, `head`, `upper-arm-l`, ...).
    pub id: String,
    /// Parent part id; `None` only for the single root.
    pub parent: Option<String>,
    /// Driving joint id; `None` for the root and for
    /// fixed face slots that ride their parent rigidly.
    pub joint: Option<String>,
    /// Pivot offset from the parent pivot, in parent
    /// part-local pixels at actor scale 1.
    pub offset_in_parent: [f64; 2],
    /// Part-local geometry, origin at the proximal
    /// pivot. For face slots this is the default
    /// expression's geometry; an expression swap
    /// replaces it per evaluation.
    pub geometry: PathDef,
    /// Flat or gradient fill, in part-local pixels.
    pub fill: Option<Paint>,
    /// Optional stroke (line-style eyes and mouths).
    pub stroke: Option<StrokeDef>,
    /// Occlusion key: parts draw in ascending order,
    /// declaration order breaking ties. The order is
    /// part of the recipe, so it cannot drift between
    /// frames, seeks or expression swaps (AC2).
    pub draw_order: u32,
}

/// One semantic hand anchor (SAI-169 vocabulary): an id
/// (`leftHand` / `rightHand`) bound to a part and a
/// part-local point, stable by identity across poses,
/// expressions and shots. Only its projection moves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HandAnchorDef {
    /// Part the anchor rides (a hand part).
    pub part: String,
    /// Anchor point in that part's local pixels.
    pub at: [f64; 2],
}

/// Replaceable expression data (AC1/AC2): the geometry
/// carried by the eye and mouth slots. Swapping an
/// expression replaces exactly these three paths; every
/// limb, torso and head key is untouched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpressionDef {
    /// Expression id (`neutral`, `smile`, ...).
    pub id: String,
    /// Left eye slot geometry, slot-local pixels.
    pub eye_left: PathDef,
    /// Right eye slot geometry, slot-local pixels.
    pub eye_right: PathDef,
    /// Mouth slot geometry, slot-local pixels.
    pub mouth: PathDef,
}

/// One keyframed beat of the pose track: a whole-body
/// pose at one clock frame. Angles absent from a beat
/// rest at zero; sampling linearly interpolates angles
/// and the root motion between neighbouring beats and
/// clamps outside their span. An expression named here
/// applies from this beat until a later beat replaces
/// it, unless the caller selects an expression for the
/// whole evaluation (which wins — the swap contract).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PoseBeat {
    /// Beat name (`neutral`, `anticipated`, `evasive`).
    pub name: String,
    /// Clock frame of the key.
    pub frame: u32,
    /// Joint angles in degrees, keyed by joint id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub angles: BTreeMap<String, f64>,
    /// Extra actor-root translation in canvas pixels.
    #[serde(default, skip_serializing_if = "is_zero_pair")]
    pub root_offset: [f64; 2],
    /// Actor-root rotation in degrees about the root
    /// pivot (a lean), on top of the actor transform.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub root_rotation_deg: f64,
    /// Expression this beat carries, when it sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}
fn is_zero_pair(value: &[f64; 2]) -> bool {
    value[0] == 0.0 && value[1] == 0.0
}

/// One part-attributable refusal inside a
/// [`PoseFailure`] (AC4): which part, which stable code,
/// the exact field, and the bounded repair.
#[derive(Clone, Debug, Serialize)]
pub struct PartFailure {
    /// Part the failure belongs to, when one part is
    /// responsible (`None` for recipe-level refusals).
    pub part_id: Option<String>,
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Document path of the offending datum.
    pub field: Option<String>,
    /// Human-readable explanation.
    pub message: String,
    /// Bounded repair suggestion.
    pub next_action: Option<String>,
}

/// The single corrected-still request a failure carries
/// (AC4): a reference only — no image is encoded or
/// attached, and exactly one is ever requested.
#[derive(Clone, Debug, Serialize)]
pub struct CorrectionRequest {
    /// Bounded still reference naming actor, frame and
    /// the recipe digest it corrects.
    pub reference: String,
    /// Frame the corrected still must show.
    pub frame: u32,
    /// Failed parts the still must correct.
    pub parts: Vec<String>,
    /// Encoded images in this request: always zero.
    pub encodings: u32,
}

/// Compact per-part failure of one pose evaluation
/// (AC4): every attributable refusal at once, plus
/// exactly one corrected-still request by reference.
#[derive(Clone, Debug, Serialize)]
pub struct PoseFailure {
    pub schema: String,
    pub recipe_id: String,
    /// Declared actor identity, even on failure.
    pub actor_id: String,
    pub frame: u32,
    /// Per-part (or recipe-level) refusals, in field
    /// order; never empty in a failure.
    pub failures: Vec<PartFailure>,
    /// Exactly one corrected-still request.
    pub corrected_still_requests: Vec<CorrectionRequest>,
    /// Encoded images: always zero.
    pub encodings: u32,
}

/// Work counters of one evaluation, declared exactly
/// (AC4/DoD honesty: poses encode nothing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CharacterCounters {
    pub parts: usize,
    pub joints: usize,
    pub beats: usize,
    pub expressions: usize,
    /// Forward-kinematics samples read: one.
    pub samples_read: u32,
    /// Encoded images: always zero.
    pub encodings: u32,
}

/// One part of a sampled pose: its world transform, the
/// projected pivot, the driving angle and the resolved
/// geometry (expression geometry for face slots).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartPose {
    pub part_id: String,
    pub parent: Option<String>,
    pub joint: Option<String>,
    /// Driving-joint angle at this frame, degrees
    /// (zero for the root and rigid face slots).
    pub angle_deg: f64,
    /// Pivot offset in the parent, part-local pixels.
    pub offset_in_parent: [f64; 2],
    /// World affine mapping part-local pixels to canvas
    /// pixels (the SAI-179 `Affine2`).
    pub world: Affine2,
    /// Projected proximal pivot in canvas pixels.
    pub pivot_world: [f64; 2],
    /// Resolved part-local geometry at this evaluation.
    pub geometry: PathDef,
    pub fill: Option<Paint>,
    pub stroke: Option<StrokeDef>,
    pub draw_order: u32,
}

/// One projected semantic hand anchor at a frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnchorPose {
    /// Semantic anchor id (`leftHand` / `rightHand`).
    pub anchor_id: String,
    /// Part the anchor rides.
    pub part_id: String,
    /// Anchor point in part-local pixels.
    pub at_local: [f64; 2],
    /// Projected anchor in canvas pixels.
    pub world: [f64; 2],
}

/// Bounded result of one whole-character pose
/// evaluation: parts in stable draw order, projected
/// pivots and hand anchors, the resolved beat and
/// expression, and the honest contact claim. No image
/// bytes travel; a consumer that wants pixels hands
/// this to [`to_vector_recipe`] and the SAI-179
/// pipeline.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CharacterReport {
    pub schema: String,
    pub recipe_id: String,
    pub version: u32,
    pub actor_id: String,
    pub viewpoint: String,
    pub canvas: CanvasSize,
    pub actor_scale: f64,
    /// Sampled clock frame.
    pub frame: u32,
    /// Exact film-clock instant of the frame.
    pub time: TimeFraction,
    /// Beat governing this frame (the latest key at or
    /// before it, clamped to the first key).
    pub beat: String,
    /// Expression carried by this evaluation.
    pub expression: String,
    /// Parts in draw order.
    pub parts: Vec<PartPose>,
    /// Part ids in draw order (the occlusion key).
    pub draw_order: Vec<String>,
    /// Projected semantic hand anchors, by anchor id.
    pub hand_anchors: Vec<AnchorPose>,
    /// Always [`CONTACT_CLAIM`]: planar poses measure
    /// no 3D contact and none is inferred.
    pub contact: String,
    pub counters: CharacterCounters,
}

/// The typed 2D character recipe document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CharacterRecipe {
    /// Schema identifier; must equal [`SCHEMA`].
    pub schema: String,
    /// Recipe identifier (stable across revisions).
    pub id: String,
    /// Recipe version. Recipes are immutable values and
    /// validation is pure, so a rejected revision never
    /// mutates the previous one.
    pub version: u32,
    /// Semantic actor identity (SAI-070 `actor`): the
    /// same id in a second shot names the same performer
    /// even at a different scale (AC3).
    pub actor_id: ActorId,
    /// Planar viewpoint; must equal [`SUPPORTED_VIEWPOINT`].
    pub viewpoint: String,
    pub canvas: CanvasSize,
    pub clock: VectorClock,
    /// Uniform actor scale over canvas pixels; finite and
    /// positive. Shot scale lives here, never in the
    /// actor or anchor ids.
    pub actor_scale: f64,
    /// Actor root position (the torso pivot) in canvas
    /// pixels before beat root motion.
    pub actor_position: [f64; 2],
    pub parts: Vec<PartDef>,
    pub joints: Vec<JointDef>,
    /// Semantic hand anchors by id; `leftHand` and
    /// `rightHand` (SAI-169) are required.
    pub hand_anchors: BTreeMap<String, HandAnchorDef>,
    pub expressions: Vec<ExpressionDef>,
    /// Expression used when neither the caller nor the
    /// active beat selects one.
    pub default_expression: String,
    pub beats: Vec<PoseBeat>,
}

fn actor_text(actor: &ActorId) -> String {
    let text: &String = actor.as_ref();
    text.clone()
}

fn finite_pair(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn path_points_finite(path: &PathDef) -> bool {
    path.commands.iter().all(|cmd| match cmd {
        PathCmd::MoveTo { to } | PathCmd::LineTo { to } => finite_pair(*to),
        PathCmd::QuadTo { control, to } => finite_pair(*control) && finite_pair(*to),
        PathCmd::CubicTo {
            control1,
            control2,
            to,
        } => finite_pair(*control1) && finite_pair(*control2) && finite_pair(*to),
        PathCmd::Close => true,
    })
}

fn failure(
    part_id: Option<String>,
    code: &'static str,
    field: impl Into<String>,
    message: impl Into<String>,
    next_action: impl Into<String>,
) -> PartFailure {
    PartFailure {
        part_id,
        code,
        field: Some(field.into()),
        message: message.into(),
        next_action: Some(next_action.into()),
    }
}

/// Collects every attributable refusal of a recipe in
/// field order (AC3/AC4): unmapped joints, cyclic
/// parents, out-of-range angles and unsupported
/// viewpoints each carry their bounded repair. An
/// empty vec means the recipe validates.
fn collect_failures(recipe: &CharacterRecipe) -> Vec<PartFailure> {
    let mut failures: Vec<PartFailure> = Vec::new();
    let recipe_level = |code: &'static str,
                        field: &str,
                        message: String,
                        next: String,
                        failures: &mut Vec<PartFailure>| {
        failures.push(failure(None, code, field, message, next));
    };
    if recipe.schema != SCHEMA {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "schema",
            format!("schema '{}' is not '{SCHEMA}'", recipe.schema),
            format!("set schema to '{SCHEMA}'"),
            &mut failures,
        );
    }
    if recipe.viewpoint != SUPPORTED_VIEWPOINT {
        recipe_level(
            UNSUPPORTED_VIEWPOINT,
            "viewpoint",
            format!(
                "viewpoint '{}' is not supported by a planar character",
                recipe.viewpoint
            ),
            format!(
                "use viewpoint \"{SUPPORTED_VIEWPOINT}\"; this recipe authors no orbit or 3D viewpoint and infers no measured 3D contact"
            ),
            &mut failures,
        );
    }
    if !recipe.actor_scale.is_finite() || recipe.actor_scale <= 0.0 {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "actor_scale",
            format!("actor scale {} is not positive and finite", recipe.actor_scale),
            "set actor_scale to a positive finite shot scale (anchor and actor ids do not change with scale)".to_string(),
            &mut failures,
        );
    }
    if !finite_pair(recipe.actor_position) {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "actor_position",
            "actor position is not finite".to_string(),
            "set actor_position to finite canvas pixels".to_string(),
            &mut failures,
        );
    }
    if recipe.canvas.width_px == 0
        || recipe.canvas.height_px == 0
        || recipe.canvas.width_px > crate::vector::MAX_CANVAS_PX
        || recipe.canvas.height_px > crate::vector::MAX_CANVAS_PX
    {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "canvas",
            format!(
                "canvas {}x{} is empty or over the {}px budget",
                recipe.canvas.width_px,
                recipe.canvas.height_px,
                crate::vector::MAX_CANVAS_PX
            ),
            "set canvas to positive pixels within the budget".to_string(),
            &mut failures,
        );
    }
    if recipe.clock.frames == 0 || recipe.clock.frames > MAX_FRAMES {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "clock.frames",
            format!(
                "clock declares {} frames, budget is 1..={MAX_FRAMES}",
                recipe.clock.frames
            ),
            "declare a positive frame count within the budget".to_string(),
            &mut failures,
        );
    }
    if recipe.parts.len() > MAX_PARTS
        || recipe.joints.len() > MAX_JOINTS
        || recipe.beats.len() > MAX_BEATS
        || recipe.expressions.len() > MAX_EXPRESSIONS
    {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "parts",
            format!(
                "recipe declares {} parts, {} joints, {} beats, {} expressions (budgets {MAX_PARTS}/{MAX_JOINTS}/{MAX_BEATS}/{MAX_EXPRESSIONS})",
                recipe.parts.len(),
                recipe.joints.len(),
                recipe.beats.len(),
                recipe.expressions.len()
            ),
            "split the character or raise nothing: stay within the declared budgets".to_string(),
            &mut failures,
        );
        return failures;
    }

    let part_ids: HashSet<&str> = recipe.parts.iter().map(|p| p.id.as_str()).collect();
    let joint_ids: HashSet<&str> = recipe.joints.iter().map(|j| j.id.as_str()).collect();
    let known_joints = recipe
        .joints
        .iter()
        .map(|j| j.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let known_parts = recipe
        .parts
        .iter()
        .map(|p| p.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");

    let mut seen: HashSet<&str> = HashSet::new();
    for (i, part) in recipe.parts.iter().enumerate() {
        if !seen.insert(part.id.as_str()) {
            failures.push(failure(
                Some(part.id.clone()),
                DUPLICATE_ID,
                format!("parts[{i}].id"),
                format!("part id '{}' is repeated", part.id),
                "keep one part per id; ids name slots, not instances".to_string(),
            ));
        }
        if !finite_pair(part.offset_in_parent) || !path_points_finite(&part.geometry) {
            failures.push(failure(
                Some(part.id.clone()),
                INVALID_CHARACTER_RECIPE,
                format!("parts[{i}]"),
                format!(
                    "part '{}' has a non-finite offset or geometry point",
                    part.id
                ),
                "set finite part-local pixels for the offset and geometry".to_string(),
            ));
        }
        if let Some(parent) = &part.parent
            && !part_ids.contains(parent.as_str())
        {
            failures.push(failure(
                Some(part.id.clone()),
                UNKNOWN_PART,
                format!("parts[{i}].parent"),
                format!("part '{}' hangs from unknown parent '{parent}'", part.id),
                format!("name a declared parent part ({known_parts}) or make this the root"),
            ));
        }
        if let Some(joint) = &part.joint
            && !joint_ids.contains(joint.as_str())
        {
            failures.push(failure(
                Some(part.id.clone()),
                UNMAPPED_JOINT,
                format!("parts[{i}].joint"),
                format!("part '{}' is driven by unmapped joint '{joint}'", part.id),
                format!("declare joint '{joint}' with its parent and child, or clear the mapping; known joints: {known_joints}"),
            ));
        }
    }
    let roots = recipe.parts.iter().filter(|p| p.parent.is_none()).count();
    if roots != 1 {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "parts",
            format!("recipe declares {roots} root parts, exactly one torso root is required"),
            "give every non-root part a parent and leave the torso parentless".to_string(),
            &mut failures,
        );
    }
    for slot in [EYE_LEFT_PART, EYE_RIGHT_PART, MOUTH_PART] {
        if !part_ids.contains(slot) {
            failures.push(failure(
                Some(slot.to_string()),
                UNKNOWN_PART,
                "parts",
                format!("face slot '{slot}' is missing; expressions have nowhere to land"),
                format!("declare the '{slot}' slot under the head part ({known_parts})"),
            ));
        }
    }

    let mut seen_joints: HashSet<&str> = HashSet::new();
    for (i, joint) in recipe.joints.iter().enumerate() {
        if !seen_joints.insert(joint.id.as_str()) {
            failures.push(failure(
                Some(joint.child.clone()),
                DUPLICATE_ID,
                format!("joints[{i}].id"),
                format!("joint id '{}' is repeated", joint.id),
                "keep one joint per id".to_string(),
            ));
        }
        if !joint.min_deg.is_finite()
            || !joint.max_deg.is_finite()
            || joint.min_deg >= joint.max_deg
        {
            failures.push(failure(
                Some(joint.child.clone()),
                INVALID_CHARACTER_RECIPE,
                format!("joints[{i}]"),
                format!(
                    "joint '{}' limits [{}, {}] are not a finite increasing range",
                    joint.id, joint.min_deg, joint.max_deg
                ),
                "set finite min_deg < max_deg around the rest angle 0".to_string(),
            ));
            continue;
        }
        if !part_ids.contains(joint.parent.as_str()) || !part_ids.contains(joint.child.as_str()) {
            failures.push(failure(
                Some(joint.child.clone()),
                UNMAPPED_JOINT,
                format!("joints[{i}]"),
                format!(
                    "joint '{}' maps '{}' -> '{}' but a side is not a declared part",
                    joint.id, joint.parent, joint.child
                ),
                format!("map both sides to declared parts ({known_parts})"),
            ));
            continue;
        }
        let child = recipe.parts.iter().find(|p| p.id == joint.child).unwrap();
        if child.parent.as_deref() != Some(joint.parent.as_str())
            || child.joint.as_deref() != Some(joint.id.as_str())
        {
            failures.push(failure(
                Some(joint.child.clone()),
                UNMAPPED_JOINT,
                format!("joints[{i}]"),
                format!(
                    "joint '{}' claims '{}' -> '{}' but the part declares parent {:?} and joint {:?}",
                    joint.id, joint.parent, joint.child, child.parent, child.joint
                ),
                format!(
                    "align part '{}' (parent '{}', joint '{}') with the joint, or fix the joint",
                    joint.child, joint.parent, joint.id
                ),
            ));
        }
    }

    // Cyclic parents: grey-node detection over the
    // parent edges, one failure per cycle member.
    let parent_of: HashMap<&str, Option<&str>> = recipe
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.parent.as_deref()))
        .collect();
    let mut state: HashMap<&str, u8> = HashMap::new();
    let mut members: BTreeSet<String> = BTreeSet::new();
    for part in &recipe.parts {
        let mut stack: Vec<&str> = Vec::new();
        let mut cursor: Option<&str> = Some(part.id.as_str());
        while let Some(node) = cursor {
            if state.get(node).copied().unwrap_or(0) == 1 {
                if let Some(start) = stack.iter().position(|n| *n == node) {
                    for member in &stack[start..] {
                        members.insert((*member).to_string());
                    }
                }
                break;
            }
            if state.get(node).copied().unwrap_or(0) == 2 {
                break;
            }
            state.insert(node, 1);
            stack.push(node);
            cursor = parent_of.get(node).copied().flatten();
            if !part_ids.contains(node) {
                break;
            }
        }
        for node in stack {
            state.insert(node, 2);
        }
    }
    for member in &members {
        failures.push(failure(
            Some(member.clone()),
            CYCLIC_PARENT,
            "parts",
            format!("part '{member}' sits on a cyclic parent chain and never reaches the root"),
            "break the cycle so every part reaches the single torso root".to_string(),
        ));
    }

    for anchor_id in [LEFT_HAND_ANCHOR, RIGHT_HAND_ANCHOR] {
        match recipe.hand_anchors.get(anchor_id) {
            None => recipe_level(
                INVALID_CHARACTER_RECIPE,
                "hand_anchors",
                format!("semantic hand anchor '{anchor_id}' (SAI-169 vocabulary) is not declared"),
                format!("declare '{anchor_id}' on its hand part; known parts: {known_parts}"),
                &mut failures,
            ),
            Some(anchor) => {
                if !part_ids.contains(anchor.part.as_str()) {
                    failures.push(failure(
                        Some(anchor.part.clone()),
                        UNKNOWN_PART,
                        format!("hand_anchors.{anchor_id}.part"),
                        format!("anchor '{anchor_id}' rides unknown part '{}'", anchor.part),
                        format!("name a declared hand part ({known_parts})"),
                    ));
                }
                if !finite_pair(anchor.at) {
                    failures.push(failure(
                        Some(anchor.part.clone()),
                        INVALID_CHARACTER_RECIPE,
                        format!("hand_anchors.{anchor_id}.at"),
                        format!("anchor '{anchor_id}' point is not finite"),
                        "set finite part-local pixels for the anchor point".to_string(),
                    ));
                }
            }
        }
    }

    let expression_ids: HashSet<&str> = recipe.expressions.iter().map(|e| e.id.as_str()).collect();
    let known_expressions = recipe
        .expressions
        .iter()
        .map(|e| e.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut seen_expressions: HashSet<&str> = HashSet::new();
    for (i, expression) in recipe.expressions.iter().enumerate() {
        if !seen_expressions.insert(expression.id.as_str()) {
            failures.push(failure(
                None,
                DUPLICATE_ID,
                format!("expressions[{i}].id"),
                format!("expression id '{}' is repeated", expression.id),
                "keep one expression per id".to_string(),
            ));
        }
        for (name, path) in [
            ("eye_left", &expression.eye_left),
            ("eye_right", &expression.eye_right),
            ("mouth", &expression.mouth),
        ] {
            if !path_points_finite(path) {
                failures.push(failure(
                    None,
                    INVALID_CHARACTER_RECIPE,
                    format!("expressions[{i}].{name}"),
                    format!(
                        "expression '{}' {name} geometry is not finite",
                        expression.id
                    ),
                    "set finite slot-local pixels for every expression path".to_string(),
                ));
            }
        }
    }
    if !expression_ids.contains(recipe.default_expression.as_str()) {
        failures.push(failure(
            Some(MOUTH_PART.to_string()),
            UNKNOWN_EXPRESSION,
            "default_expression",
            format!(
                "default expression '{}' is not declared",
                recipe.default_expression
            ),
            format!("name a declared expression ({known_expressions})"),
        ));
    }

    let joint_by_id: HashMap<&str, &JointDef> =
        recipe.joints.iter().map(|j| (j.id.as_str(), j)).collect();
    let mut seen_beats: HashSet<&str> = HashSet::new();
    let mut seen_frames: HashSet<u32> = HashSet::new();
    for (i, beat) in recipe.beats.iter().enumerate() {
        if !seen_beats.insert(beat.name.as_str()) {
            failures.push(failure(
                None,
                DUPLICATE_ID,
                format!("beats[{i}].name"),
                format!("beat name '{}' is repeated", beat.name),
                "keep one beat per name".to_string(),
            ));
        }
        if !seen_frames.insert(beat.frame) {
            failures.push(failure(
                None,
                DUPLICATE_ID,
                format!("beats[{i}].frame"),
                format!("beat '{}' repeats frame {}", beat.name, beat.frame),
                "key each beat at its own clock frame".to_string(),
            ));
        }
        if beat.frame >= recipe.clock.frames && recipe.clock.frames > 0 {
            failures.push(failure(
                None,
                INVALID_CHARACTER_RECIPE,
                format!("beats[{i}].frame"),
                format!(
                    "beat '{}' keys frame {} outside the {}-frame clock",
                    beat.name, beat.frame, recipe.clock.frames
                ),
                "key beats inside the recipe clock".to_string(),
            ));
        }
        if !finite_pair(beat.root_offset) || !beat.root_rotation_deg.is_finite() {
            failures.push(failure(
                None,
                INVALID_CHARACTER_RECIPE,
                format!("beats[{i}]"),
                format!("beat '{}' root motion is not finite", beat.name),
                "set finite root offset and rotation".to_string(),
            ));
        }
        if let Some(expression) = &beat.expression
            && !expression_ids.contains(expression.as_str())
        {
            failures.push(failure(
                Some(MOUTH_PART.to_string()),
                UNKNOWN_EXPRESSION,
                format!("beats[{i}].expression"),
                format!(
                    "beat '{}' carries undeclared expression '{expression}'",
                    beat.name
                ),
                format!("name a declared expression ({known_expressions})"),
            ));
        }
        for (joint_id, angle) in &beat.angles {
            match joint_by_id.get(joint_id.as_str()) {
                None => failures.push(failure(
                    None,
                    UNMAPPED_JOINT,
                    format!("beats[{i}].angles.{joint_id}"),
                    format!("beat '{}' keys unmapped joint '{joint_id}'", beat.name),
                    format!("key only declared joints ({known_joints})"),
                )),
                Some(joint) => {
                    if !angle.is_finite() || *angle < joint.min_deg || *angle > joint.max_deg {
                        let clamped = angle.clamp(joint.min_deg, joint.max_deg);
                        failures.push(failure(
                            Some(joint.child.clone()),
                            ANGLE_OUT_OF_RANGE,
                            format!("beats[{i}].angles.{joint_id}"),
                            format!(
                                "beat '{}' sets joint '{joint_id}' to {angle} deg outside [{}, {}]",
                                beat.name, joint.min_deg, joint.max_deg
                            ),
                            format!(
                                "clamp '{joint_id}' to {} deg (nearest bound in [{}, {}])",
                                clamped, joint.min_deg, joint.max_deg
                            ),
                        ));
                    }
                }
            }
        }
    }
    if recipe.beats.is_empty() {
        recipe_level(
            INVALID_CHARACTER_RECIPE,
            "beats",
            "recipe declares no beats; a pose track needs at least the neutral key".to_string(),
            "key a neutral beat at frame 0".to_string(),
            &mut failures,
        );
    }
    failures
}

impl CharacterRecipe {
    /// Validates the recipe, returning the first refusal
    /// with its stable code, exact field and bounded
    /// repair. Pure: a rejected recipe never mutates a
    /// previously accepted one.
    pub fn validate(&self) -> Result<(), CharacterError> {
        match collect_failures(self).into_iter().next() {
            None => Ok(()),
            Some(f) => Err(CharacterError {
                code: f.code,
                message: f.message,
                field: f.field,
                next_action: f.next_action,
            }),
        }
    }

    /// Whole-character pose evaluation at one frame: a
    /// single call poses every joint from the beat track
    /// (there is no per-joint call surface, AC4). An
    /// explicit `expression` selection wins over the
    /// beat-carried expression and the recipe default.
    pub fn evaluate(
        &self,
        frame: u32,
        expression: Option<&str>,
    ) -> Result<CharacterReport, Box<PoseFailure>> {
        evaluate_character(self, frame, expression)
    }
}

fn pose_failure(recipe: &CharacterRecipe, frame: u32, failures: Vec<PartFailure>) -> PoseFailure {
    let mut parts: Vec<String> = Vec::new();
    for failure in &failures {
        if let Some(part) = &failure.part_id
            && !parts.contains(part)
        {
            parts.push(part.clone());
        }
    }
    let canonical = serde_json::to_string(recipe).unwrap_or_default();
    let digest = blake3::hash(canonical.as_bytes());
    let reference = format!(
        "sai-character2d-corrected-still/v1:{}:{frame}:{}",
        actor_text(&recipe.actor_id),
        &digest.to_hex()[..16]
    );
    PoseFailure {
        schema: SCHEMA.to_string(),
        recipe_id: recipe.id.clone(),
        actor_id: actor_text(&recipe.actor_id),
        frame,
        failures,
        corrected_still_requests: vec![CorrectionRequest {
            reference,
            frame,
            parts,
            encodings: 0,
        }],
        encodings: 0,
    }
}

fn rotate_deg(deg: f64) -> Affine2 {
    let (sin, cos) = deg.to_radians().sin_cos();
    Affine2 {
        a: cos,
        b: sin,
        c: -sin,
        d: cos,
        e: 0.0,
        f: 0.0,
    }
}

fn scale_uniform(s: f64) -> Affine2 {
    Affine2 {
        a: s,
        b: 0.0,
        c: 0.0,
        d: s,
        e: 0.0,
        f: 0.0,
    }
}

/// Interpolated beat state at one frame: angles merged
/// over the union of neighbouring keys (absent = rest
/// 0), root motion lerped, expression = the last beat
/// at or before the frame that carries one.
struct BeatState {
    beat: String,
    angles: BTreeMap<String, f64>,
    root_offset: [f64; 2],
    root_rotation_deg: f64,
    expression: Option<String>,
}

fn beat_state(recipe: &CharacterRecipe, frame: u32) -> BeatState {
    let mut beats: Vec<&PoseBeat> = recipe.beats.iter().collect();
    beats.sort_by_key(|b| b.frame);
    let prev = beats.iter().rev().find(|b| b.frame <= frame).copied();
    let next = beats.iter().find(|b| b.frame > frame).copied();
    let (from, to, t) = match (prev, next) {
        (Some(p), Some(n)) => {
            let span = (n.frame - p.frame) as f64;
            let t = if span > 0.0 {
                (frame - p.frame) as f64 / span
            } else {
                0.0
            };
            (p, n, t.clamp(0.0, 1.0))
        }
        (Some(p), None) => (p, p, 0.0),
        (None, Some(n)) => (n, n, 0.0),
        (None, None) => unreachable!("validation requires at least one beat"),
    };
    let mut angles: BTreeMap<String, f64> = BTreeMap::new();
    for joint in &recipe.joints {
        let a = from.angles.get(&joint.id).copied().unwrap_or(0.0);
        let b = to.angles.get(&joint.id).copied().unwrap_or(0.0);
        angles.insert(joint.id.clone(), a + (b - a) * t);
    }
    let lerp_pair = |p: [f64; 2], q: [f64; 2]| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
    let expression = beats
        .iter()
        .filter(|b| b.frame <= frame)
        .filter_map(|b| b.expression.as_deref())
        .next_back()
        .or_else(|| beats.first().and_then(|first| first.expression.as_deref()))
        .map(str::to_string);
    BeatState {
        beat: from.name.clone(),
        angles,
        root_offset: lerp_pair(from.root_offset, to.root_offset),
        root_rotation_deg: from.root_rotation_deg
            + (to.root_rotation_deg - from.root_rotation_deg) * t,
        expression,
    }
}

/// Evaluates one frame of a character recipe by pure
/// forward kinematics. Domain refusals return the
/// compact per-part [`PoseFailure`] with exactly one
/// corrected-still request (AC4); success returns the
/// bounded [`CharacterReport`] with zero encodings.
pub fn evaluate_character(
    recipe: &CharacterRecipe,
    frame: u32,
    expression_override: Option<&str>,
) -> Result<CharacterReport, Box<PoseFailure>> {
    let mut failures = collect_failures(recipe);
    if frame >= recipe.clock.frames {
        failures.push(failure(
            None,
            FRAME_OUT_OF_RANGE,
            "frame",
            format!(
                "frame {frame} is outside the {}-frame recipe clock",
                recipe.clock.frames
            ),
            format!("sample a frame in 0..{}", recipe.clock.frames),
        ));
    }
    if let Some(expression) = expression_override
        && !recipe.expressions.iter().any(|e| e.id == expression)
    {
        let known = recipe
            .expressions
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        for slot in [EYE_LEFT_PART, EYE_RIGHT_PART, MOUTH_PART] {
            failures.push(failure(
                Some(slot.to_string()),
                UNKNOWN_EXPRESSION,
                "expression",
                format!("expression '{expression}' is not declared"),
                format!("name a declared expression ({known})"),
            ));
        }
    }
    if !failures.is_empty() {
        return Err(Box::new(pose_failure(recipe, frame, failures)));
    }

    let state = beat_state(recipe, frame);
    let expression_id = expression_override
        .map(str::to_string)
        .or_else(|| state.expression.clone())
        .unwrap_or_else(|| recipe.default_expression.clone());
    let expression_def = recipe
        .expressions
        .iter()
        .find(|e| e.id == expression_id)
        .expect("validated expression exists");

    let root = recipe
        .parts
        .iter()
        .find(|p| p.parent.is_none())
        .expect("validated single root");
    let root_world = Affine2::translate(
        recipe.actor_position[0] + state.root_offset[0],
        recipe.actor_position[1] + state.root_offset[1],
    )
    .compose(rotate_deg(state.root_rotation_deg))
    .compose(scale_uniform(recipe.actor_scale));

    let mut children: HashMap<&str, Vec<&PartDef>> = HashMap::new();
    for part in &recipe.parts {
        if let Some(parent) = &part.parent {
            children.entry(parent.as_str()).or_default().push(part);
        }
    }
    let mut world_of: HashMap<String, Affine2> = HashMap::new();
    let mut angle_of: HashMap<String, f64> = HashMap::new();
    world_of.insert(root.id.clone(), root_world);
    angle_of.insert(root.id.clone(), 0.0);
    let mut queue: Vec<&PartDef> = children.get(root.id.as_str()).cloned().unwrap_or_default();
    let mut cursor = 0;
    while cursor < queue.len() {
        let part = queue[cursor];
        cursor += 1;
        let parent = part.parent.as_ref().expect("non-root queued part");
        let parent_world = world_of[parent.as_str()];
        let angle = part
            .joint
            .as_ref()
            .and_then(|j| state.angles.get(j).copied())
            .unwrap_or(0.0);
        let world = parent_world
            .compose(Affine2::translate(
                part.offset_in_parent[0],
                part.offset_in_parent[1],
            ))
            .compose(rotate_deg(angle));
        world_of.insert(part.id.clone(), world);
        angle_of.insert(part.id.clone(), angle);
        if let Some(kids) = children.get(part.id.as_str()) {
            queue.extend(kids.iter().copied());
        }
    }

    let mut parts: Vec<PartPose> = recipe
        .parts
        .iter()
        .map(|part| {
            let world = world_of[&part.id];
            let geometry = match part.id.as_str() {
                EYE_LEFT_PART => expression_def.eye_left.clone(),
                EYE_RIGHT_PART => expression_def.eye_right.clone(),
                MOUTH_PART => expression_def.mouth.clone(),
                _ => part.geometry.clone(),
            };
            PartPose {
                part_id: part.id.clone(),
                parent: part.parent.clone(),
                joint: part.joint.clone(),
                angle_deg: angle_of[&part.id],
                offset_in_parent: part.offset_in_parent,
                world,
                pivot_world: world.apply([0.0, 0.0]),
                geometry,
                fill: part.fill.clone(),
                stroke: part.stroke,
                draw_order: part.draw_order,
            }
        })
        .collect();
    parts.sort_by_key(|p| p.draw_order);
    let draw_order: Vec<String> = parts.iter().map(|p| p.part_id.clone()).collect();
    let hand_anchors: Vec<AnchorPose> = recipe
        .hand_anchors
        .iter()
        .map(|(anchor_id, anchor)| AnchorPose {
            anchor_id: anchor_id.clone(),
            part_id: anchor.part.clone(),
            at_local: anchor.at,
            world: world_of[&anchor.part].apply(anchor.at),
        })
        .collect();

    Ok(CharacterReport {
        schema: SCHEMA.to_string(),
        recipe_id: recipe.id.clone(),
        version: recipe.version,
        actor_id: actor_text(&recipe.actor_id),
        viewpoint: recipe.viewpoint.clone(),
        canvas: recipe.canvas,
        actor_scale: recipe.actor_scale,
        frame,
        time: recipe.clock.time_at(frame),
        beat: state.beat,
        expression: expression_id,
        parts,
        draw_order,
        hand_anchors,
        contact: CONTACT_CLAIM.to_string(),
        counters: CharacterCounters {
            parts: recipe.parts.len(),
            joints: recipe.joints.len(),
            beats: recipe.beats.len(),
            expressions: recipe.expressions.len(),
            samples_read: 1,
            encodings: 0,
        },
    })
}

/// Hands a sampled pose to the SAI-179 portable vector
/// pipeline without touching it: one path layer per
/// part in draw order, the part world transform as the
/// layer transform and the resolved (expression-aware)
/// geometry as the path. The caller plans/renders the
/// result with [`crate::vector::plan`] and, behind the
/// `vector-render` feature, the headless rasterizer.
pub fn to_vector_recipe(recipe: &CharacterRecipe, report: &CharacterReport) -> VectorRecipe {
    use crate::vector::{LayerDef, NodeRef};
    let layers: Vec<LayerDef> = report
        .parts
        .iter()
        .map(|part| LayerDef::Path {
            id: part.part_id.clone(),
            transform: part.world,
            path: part.geometry.clone(),
            morph: None,
            fill: part.fill.clone(),
            stroke: part.stroke,
            clip: None,
        })
        .collect();
    let root: Vec<NodeRef> = report
        .draw_order
        .iter()
        .map(|id| NodeRef::Layer { id: id.clone() })
        .collect();
    VectorRecipe {
        schema: crate::vector::SCHEMA.to_string(),
        id: format!("{}-f{}", recipe.id, report.frame),
        version: recipe.version,
        canvas: recipe.canvas,
        clock: recipe.clock,
        limits: Default::default(),
        fonts: Vec::new(),
        groups: Vec::new(),
        layers,
        root,
    }
}

/// Current appearance of a [`CharacterSession`]: the
/// original actor plus the selected expression/beat
/// labels (sampled resolution may differ per frame —
/// the beat track governs frames, this labels intent).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Appearance {
    pub actor_id: String,
    pub expression: String,
    pub beat: Option<String>,
}

/// Stateful posing session over one immutable recipe
/// (AC4): one whole-character call per beat or
/// expression swap — no per-joint surface — with undo
/// restoring the previous appearance of the original
/// actor exactly. The actor identity never changes in
/// a session; that stability is the reuse contract.
#[derive(Clone, Debug)]
pub struct CharacterSession {
    recipe: CharacterRecipe,
    expression: Option<String>,
    beat: Option<String>,
    history: Vec<(Option<String>, Option<String>)>,
}

impl CharacterSession {
    /// Opens a session on a validated recipe.
    pub fn new(recipe: CharacterRecipe) -> Result<Self, CharacterError> {
        recipe.validate()?;
        Ok(Self {
            recipe,
            expression: None,
            beat: None,
            history: Vec::new(),
        })
    }

    /// The immutable recipe this session poses.
    pub fn recipe(&self) -> &CharacterRecipe {
        &self.recipe
    }

    /// Current appearance labels.
    pub fn appearance(&self) -> Appearance {
        Appearance {
            actor_id: actor_text(&self.recipe.actor_id),
            expression: self
                .expression
                .clone()
                .unwrap_or_else(|| self.recipe.default_expression.clone()),
            beat: self.beat.clone(),
        }
    }

    /// Replaces the expression for the whole session
    /// (one call; face slots only). Unknown ids refuse
    /// with the declared list and change nothing.
    pub fn set_expression(&mut self, expression: &str) -> Result<Appearance, CharacterError> {
        if !self.recipe.expressions.iter().any(|e| e.id == expression) {
            let known = self
                .recipe
                .expressions
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(CharacterError::at(
                UNKNOWN_EXPRESSION,
                format!("expression '{expression}' is not declared"),
                "expression",
                format!("name a declared expression ({known})"),
            ));
        }
        if self.expression.as_deref() != Some(expression) {
            self.history
                .push((self.expression.clone(), self.beat.clone()));
            self.expression = Some(expression.to_string());
        }
        Ok(self.appearance())
    }

    /// Poses one named beat in one call: samples the
    /// whole character at the beat's key frame under
    /// the session expression selection. Unknown beats
    /// refuse and change nothing.
    pub fn pose_beat(&mut self, beat: &str) -> Result<CharacterReport, Box<PoseFailure>> {
        let Some(key) = self.recipe.beats.iter().find(|b| b.name == beat) else {
            return Err(Box::new(pose_failure(
                &self.recipe,
                0,
                vec![failure(
                    None,
                    UNKNOWN_BEAT,
                    "beat",
                    format!("beat '{beat}' is not declared"),
                    format!(
                        "name a declared beat ({})",
                        self.recipe
                            .beats
                            .iter()
                            .map(|b| b.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )],
            )));
        };
        if self.beat.as_deref() != Some(beat) {
            self.history
                .push((self.expression.clone(), self.beat.clone()));
            self.beat = Some(beat.to_string());
        }
        self.sample(key.frame)
    }

    /// Reads one frame under the session's expression
    /// selection (pure: any seek order, no state change).
    pub fn sample(&self, frame: u32) -> Result<CharacterReport, Box<PoseFailure>> {
        evaluate_character(&self.recipe, frame, self.expression.as_deref())
    }

    /// Restores the previous appearance (expression and
    /// beat labels) of the original actor exactly.
    pub fn undo(&mut self) -> Result<Appearance, CharacterError> {
        match self.history.pop() {
            Some((expression, beat)) => {
                self.expression = expression;
                self.beat = beat;
                Ok(self.appearance())
            }
            None => Err(CharacterError::plain(
                NOTHING_TO_UNDO,
                "no earlier appearance stands to undo",
            )),
        }
    }
}

/// Revision fingerprint of a recipe document (Blake3 of
/// its canonical JSON), for stale checks at recipe
/// doors: the same discipline as the concept sheet's
/// source revision.
pub fn descriptor_revision(recipe: &CharacterRecipe) -> String {
    let canonical = serde_json::to_string(recipe).unwrap_or_default();
    blake3::hash(canonical.as_bytes()).to_hex().to_string()
}

/// Actor identity of the installed character.
pub const INSTALLED_ACTOR: &str = "Mira";
/// Installed staging: torso pivot in canvas pixels.
pub const INSTALLED_POSITION: [f64; 2] = [320.0, 262.0];
/// Installed staging canvas in pixels.
pub const INSTALLED_CANVAS: CanvasSize = CanvasSize {
    width_px: 640,
    height_px: 420,
};

fn path_of(commands: Vec<PathCmd>) -> PathDef {
    PathDef { commands }
}

/// Rounded limb hanging from its pivot (0,0) down +Y.
fn capsule(width: f64, len: f64) -> PathDef {
    let w = width / 2.0;
    path_of(vec![
        PathCmd::MoveTo { to: [-w, 5.0] },
        PathCmd::LineTo {
            to: [-w, len - 5.0],
        },
        PathCmd::QuadTo {
            control: [-w, len],
            to: [0.0, len],
        },
        PathCmd::QuadTo {
            control: [w, len],
            to: [w, len - 5.0],
        },
        PathCmd::LineTo { to: [w, 5.0] },
        PathCmd::QuadTo {
            control: [w, 0.0],
            to: [0.0, 0.0],
        },
        PathCmd::QuadTo {
            control: [-w, 0.0],
            to: [-w, 5.0],
        },
        PathCmd::Close,
    ])
}

/// Closed circle-ish path centred `center` with radius.
fn circle(center: [f64; 2], radius: f64) -> PathDef {
    let k = radius * 0.5523;
    let (cx, cy) = (center[0], center[1]);
    path_of(vec![
        PathCmd::MoveTo {
            to: [cx + radius, cy],
        },
        PathCmd::CubicTo {
            control1: [cx + radius, cy + k],
            control2: [cx + k, cy + radius],
            to: [cx, cy + radius],
        },
        PathCmd::CubicTo {
            control1: [cx - k, cy + radius],
            control2: [cx - radius, cy + k],
            to: [cx - radius, cy],
        },
        PathCmd::CubicTo {
            control1: [cx - radius, cy - k],
            control2: [cx - k, cy - radius],
            to: [cx, cy - radius],
        },
        PathCmd::CubicTo {
            control1: [cx + k, cy - radius],
            control2: [cx + radius, cy - k],
            to: [cx + radius, cy],
        },
        PathCmd::Close,
    ])
}

fn eye_almond(open: bool) -> PathDef {
    if open {
        path_of(vec![
            PathCmd::MoveTo { to: [-5.5, 1.5] },
            PathCmd::QuadTo {
                control: [0.0, -5.0],
                to: [5.5, 1.5],
            },
        ])
    } else {
        path_of(vec![
            PathCmd::MoveTo { to: [-5.5, 0.0] },
            PathCmd::QuadTo {
                control: [0.0, -4.5],
                to: [5.5, 0.0],
            },
            PathCmd::QuadTo {
                control: [0.0, 4.5],
                to: [-5.5, 0.0],
            },
            PathCmd::Close,
        ])
    }
}

fn mouth_neutral() -> PathDef {
    path_of(vec![
        PathCmd::MoveTo { to: [-7.0, 0.0] },
        PathCmd::QuadTo {
            control: [0.0, 3.5],
            to: [7.0, 0.0],
        },
        PathCmd::QuadTo {
            control: [0.0, -1.5],
            to: [-7.0, 0.0],
        },
        PathCmd::Close,
    ])
}

fn mouth_smile() -> PathDef {
    path_of(vec![
        PathCmd::MoveTo { to: [-8.0, -2.0] },
        PathCmd::QuadTo {
            control: [0.0, 7.0],
            to: [8.0, -2.0],
        },
    ])
}

const INK: [u8; 4] = [32, 36, 48, 255];
const SKIN: [u8; 4] = [232, 180, 140, 255];
const TOP: [u8; 4] = [38, 84, 124, 255];
const TROUSERS: [u8; 4] = [52, 58, 72, 255];
const SHOES: [u8; 4] = [28, 28, 34, 255];

/// The installed original character at one shot staging
/// (scale, root position, canvas). The same builder at
/// scale 1 / [`INSTALLED_POSITION`] / [`INSTALLED_CANVAS`]
/// is the canonical descriptor [`source_revision`] pins;
/// a second shot clones it with new staging only — actor
/// and hand-anchor ids are untouched (AC3).
pub fn installed_recipe(
    actor_scale: f64,
    actor_position: [f64; 2],
    canvas: CanvasSize,
) -> CharacterRecipe {
    let solid = |color: [u8; 4]| Some(Paint::Solid { color });
    let part = |id: &str,
                parent: Option<&str>,
                joint: Option<&str>,
                offset: [f64; 2],
                geometry: PathDef,
                fill: Option<Paint>,
                stroke: Option<StrokeDef>,
                draw_order: u32| PartDef {
        id: id.to_string(),
        parent: parent.map(str::to_string),
        joint: joint.map(str::to_string),
        offset_in_parent: offset,
        geometry,
        fill,
        stroke,
        draw_order,
    };
    let torso = path_of(vec![
        PathCmd::MoveTo { to: [-26.0, -6.0] },
        PathCmd::LineTo { to: [-27.0, -68.0] },
        PathCmd::QuadTo {
            control: [-27.0, -80.0],
            to: [-14.0, -81.0],
        },
        PathCmd::LineTo { to: [14.0, -81.0] },
        PathCmd::QuadTo {
            control: [27.0, -80.0],
            to: [27.0, -68.0],
        },
        PathCmd::LineTo { to: [26.0, -6.0] },
        PathCmd::QuadTo {
            control: [26.0, 4.0],
            to: [12.0, 5.0],
        },
        PathCmd::LineTo { to: [-12.0, 5.0] },
        PathCmd::QuadTo {
            control: [-26.0, 4.0],
            to: [-26.0, -6.0],
        },
        PathCmd::Close,
    ]);
    let foot = |mirror: f64| {
        path_of(vec![
            PathCmd::MoveTo { to: [-7.0, -5.0] },
            PathCmd::LineTo {
                to: [20.0 * mirror, -4.0],
            },
            PathCmd::QuadTo {
                control: [27.0 * mirror, -2.0],
                to: [27.0 * mirror, 3.0],
            },
            PathCmd::LineTo {
                to: [26.0 * mirror, 8.0],
            },
            PathCmd::QuadTo {
                control: [24.0 * mirror, 11.0],
                to: [16.0 * mirror, 11.0],
            },
            PathCmd::LineTo { to: [-6.0, 10.0] },
            PathCmd::QuadTo {
                control: [-9.0, 4.0],
                to: [-7.0, -5.0],
            },
            PathCmd::Close,
        ])
    };
    let mouth_stroke = Some(StrokeDef {
        width_px: 2.5,
        color: INK,
    });
    let neutral = ExpressionDef {
        id: "neutral".to_string(),
        eye_left: eye_almond(false),
        eye_right: eye_almond(false),
        mouth: mouth_neutral(),
    };
    let parts = vec![
        part(
            "thigh-r",
            Some("torso"),
            Some("hip-r"),
            [-15.0, 4.0],
            capsule(21.0, 68.0),
            solid(TROUSERS),
            None,
            0,
        ),
        part(
            "shin-r",
            Some("thigh-r"),
            Some("knee-r"),
            [0.0, 68.0],
            capsule(17.0, 62.0),
            solid(TROUSERS),
            None,
            1,
        ),
        part(
            "foot-r",
            Some("shin-r"),
            Some("ankle-r"),
            [0.0, 62.0],
            foot(-1.0),
            solid(SHOES),
            None,
            2,
        ),
        part(
            "upper-arm-r",
            Some("torso"),
            Some("shoulder-r"),
            [-30.0, -68.0],
            capsule(17.0, 56.0),
            solid(TOP),
            None,
            3,
        ),
        part(
            "forearm-r",
            Some("upper-arm-r"),
            Some("elbow-r"),
            [0.0, 56.0],
            capsule(14.0, 50.0),
            solid(SKIN),
            None,
            4,
        ),
        part(
            "hand-r",
            Some("forearm-r"),
            Some("wrist-r"),
            [0.0, 50.0],
            capsule(15.0, 20.0),
            solid(SKIN),
            None,
            5,
        ),
        part("torso", None, None, [0.0, 0.0], torso, solid(TOP), None, 6),
        part(
            "head",
            Some("torso"),
            Some("neck"),
            [0.0, -80.0],
            circle([0.0, -32.0], 28.0),
            solid(SKIN),
            None,
            7,
        ),
        part(
            "eye-r",
            Some("head"),
            None,
            [-10.0, -36.0],
            neutral.eye_right.clone(),
            solid(INK),
            None,
            8,
        ),
        part(
            "eye-l",
            Some("head"),
            None,
            [10.0, -36.0],
            neutral.eye_left.clone(),
            solid(INK),
            None,
            9,
        ),
        part(
            "mouth",
            Some("head"),
            None,
            [0.0, -17.0],
            neutral.mouth.clone(),
            None,
            mouth_stroke,
            10,
        ),
        part(
            "thigh-l",
            Some("torso"),
            Some("hip-l"),
            [15.0, 4.0],
            capsule(21.0, 68.0),
            solid(TROUSERS),
            None,
            11,
        ),
        part(
            "shin-l",
            Some("thigh-l"),
            Some("knee-l"),
            [0.0, 68.0],
            capsule(17.0, 62.0),
            solid(TROUSERS),
            None,
            12,
        ),
        part(
            "foot-l",
            Some("shin-l"),
            Some("ankle-l"),
            [0.0, 62.0],
            foot(1.0),
            solid(SHOES),
            None,
            13,
        ),
        part(
            "upper-arm-l",
            Some("torso"),
            Some("shoulder-l"),
            [30.0, -68.0],
            capsule(17.0, 56.0),
            solid(TOP),
            None,
            14,
        ),
        part(
            "forearm-l",
            Some("upper-arm-l"),
            Some("elbow-l"),
            [0.0, 56.0],
            capsule(14.0, 50.0),
            solid(SKIN),
            None,
            15,
        ),
        part(
            "hand-l",
            Some("forearm-l"),
            Some("wrist-l"),
            [0.0, 50.0],
            capsule(15.0, 20.0),
            solid(SKIN),
            None,
            16,
        ),
    ];
    let joint = |id: &str, parent: &str, child: &str, min_deg: f64, max_deg: f64| JointDef {
        id: id.to_string(),
        parent: parent.to_string(),
        child: child.to_string(),
        min_deg,
        max_deg,
    };
    let joints = vec![
        joint("neck", "torso", "head", -25.0, 25.0),
        joint("shoulder-l", "torso", "upper-arm-l", -175.0, 175.0),
        joint("elbow-l", "upper-arm-l", "forearm-l", -140.0, 140.0),
        joint("wrist-l", "forearm-l", "hand-l", -60.0, 60.0),
        joint("shoulder-r", "torso", "upper-arm-r", -175.0, 175.0),
        joint("elbow-r", "upper-arm-r", "forearm-r", -140.0, 140.0),
        joint("wrist-r", "forearm-r", "hand-r", -60.0, 60.0),
        joint("hip-l", "torso", "thigh-l", -120.0, 120.0),
        joint("knee-l", "thigh-l", "shin-l", -140.0, 140.0),
        joint("ankle-l", "shin-l", "foot-l", -45.0, 45.0),
        joint("hip-r", "torso", "thigh-r", -120.0, 120.0),
        joint("knee-r", "thigh-r", "shin-r", -140.0, 140.0),
        joint("ankle-r", "shin-r", "foot-r", -45.0, 45.0),
    ];
    let angles = |pairs: &[(&str, f64)]| -> BTreeMap<String, f64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    };
    let beats = vec![
        PoseBeat {
            name: "neutral".to_string(),
            frame: 0,
            angles: BTreeMap::new(),
            root_offset: [0.0, 0.0],
            root_rotation_deg: 0.0,
            expression: Some("neutral".to_string()),
        },
        PoseBeat {
            name: "anticipated".to_string(),
            frame: 16,
            angles: angles(&[
                ("hip-l", -16.0),
                ("hip-r", -16.0),
                ("knee-l", 26.0),
                ("knee-r", 26.0),
                ("ankle-l", -10.0),
                ("ankle-r", -10.0),
                ("shoulder-l", 14.0),
                ("shoulder-r", 14.0),
                ("elbow-l", 22.0),
                ("elbow-r", 22.0),
                ("neck", -6.0),
            ]),
            root_offset: [0.0, 10.0],
            root_rotation_deg: 3.0,
            expression: None,
        },
        PoseBeat {
            name: "evasive".to_string(),
            frame: 32,
            angles: angles(&[
                ("hip-l", -28.0),
                ("knee-l", 42.0),
                ("ankle-l", -14.0),
                ("hip-r", 18.0),
                ("knee-r", 30.0),
                ("ankle-r", -8.0),
                ("shoulder-l", -72.0),
                ("elbow-l", 38.0),
                ("wrist-l", 12.0),
                ("shoulder-r", 58.0),
                ("elbow-r", 48.0),
                ("wrist-r", -10.0),
                ("neck", 12.0),
            ]),
            root_offset: [-36.0, 8.0],
            root_rotation_deg: -13.0,
            expression: Some("surprised".to_string()),
        },
    ];
    let expressions = vec![
        neutral,
        ExpressionDef {
            id: "smile".to_string(),
            eye_left: eye_almond(true),
            eye_right: eye_almond(true),
            mouth: mouth_smile(),
        },
        ExpressionDef {
            id: "surprised".to_string(),
            eye_left: circle([0.0, 0.0], 4.5),
            eye_right: circle([0.0, 0.0], 4.5),
            mouth: circle([0.0, 0.0], 5.0),
        },
    ];
    let mut hand_anchors: BTreeMap<String, HandAnchorDef> = BTreeMap::new();
    hand_anchors.insert(
        LEFT_HAND_ANCHOR.to_string(),
        HandAnchorDef {
            part: "hand-l".to_string(),
            at: [0.0, 16.0],
        },
    );
    hand_anchors.insert(
        RIGHT_HAND_ANCHOR.to_string(),
        HandAnchorDef {
            part: "hand-r".to_string(),
            at: [0.0, 16.0],
        },
    );
    CharacterRecipe {
        schema: SCHEMA.to_string(),
        id: "mira-character".to_string(),
        version: 1,
        actor_id: ActorId::from(INSTALLED_ACTOR),
        viewpoint: SUPPORTED_VIEWPOINT.to_string(),
        canvas,
        clock: VectorClock {
            frame_rate: crate::film::FrameRate {
                numerator: 24,
                denominator: 1,
            },
            frames: 48,
        },
        actor_scale,
        actor_position,
        parts,
        joints,
        hand_anchors,
        expressions,
        default_expression: "neutral".to_string(),
        beats,
    }
}

/// Revision of the installed canonical character
/// descriptor (scale 1 at the installed staging).
pub fn source_revision() -> String {
    descriptor_revision(&installed_recipe(1.0, INSTALLED_POSITION, INSTALLED_CANVAS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed() -> CharacterRecipe {
        installed_recipe(1.0, INSTALLED_POSITION, INSTALLED_CANVAS)
    }

    fn anchor<'a>(report: &'a CharacterReport, id: &str) -> &'a AnchorPose {
        report
            .hand_anchors
            .iter()
            .find(|a| a.anchor_id == id)
            .expect("anchor present")
    }

    #[test]
    fn installed_recipe_validates_and_poses_three_beats() {
        let recipe = installed();
        recipe.validate().expect("installed recipe validates");
        assert_eq!(recipe.parts.len(), 17);
        assert_eq!(recipe.joints.len(), 13);
        let neutral = recipe.evaluate(0, None).unwrap();
        assert_eq!(neutral.beat, "neutral");
        assert_eq!(neutral.expression, "neutral");
        assert_eq!(neutral.contact, CONTACT_CLAIM);
        assert_eq!(neutral.counters.encodings, 0);
        assert_eq!(
            neutral
                .hand_anchors
                .iter()
                .map(|a| a.anchor_id.as_str())
                .collect::<Vec<_>>(),
            [LEFT_HAND_ANCHOR, RIGHT_HAND_ANCHOR]
        );
        let anticipated = recipe.evaluate(16, None).unwrap();
        assert_eq!(anticipated.beat, "anticipated");
        let evasive = recipe.evaluate(32, None).unwrap();
        assert_eq!(evasive.beat, "evasive");
        assert_eq!(evasive.expression, "surprised");
        for id in [LEFT_HAND_ANCHOR, RIGHT_HAND_ANCHOR] {
            let a = anchor(&neutral, id).world;
            let b = anchor(&evasive, id).world;
            let moved = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
            assert!(moved > 5.0, "{id} moved {moved}px in the evasive beat");
        }
    }

    #[test]
    fn expression_swap_leaves_limbs_and_hand_anchors_unchanged() {
        let recipe = installed();
        let surprised = recipe.evaluate(32, None).unwrap();
        let neutral = recipe.evaluate(32, Some("neutral")).unwrap();
        assert_eq!(surprised.expression, "surprised");
        assert_eq!(neutral.expression, "neutral");
        assert_eq!(surprised.hand_anchors, neutral.hand_anchors);
        assert_eq!(surprised.draw_order, neutral.draw_order);
        for (a, b) in surprised.parts.iter().zip(&neutral.parts) {
            assert_eq!(a.part_id, b.part_id);
            if [EYE_LEFT_PART, EYE_RIGHT_PART, MOUTH_PART].contains(&a.part_id.as_str()) {
                assert_ne!(a.geometry, b.geometry, "face slot {} swaps", a.part_id);
            } else {
                assert_eq!(a.world, b.world, "limb/body key {} unchanged", a.part_id);
                assert_eq!(a.angle_deg, b.angle_deg);
                assert_eq!(a.geometry, b.geometry);
            }
        }
    }

    #[test]
    fn domain_refusals_name_their_repair() {
        let mut bad = installed();
        bad.viewpoint = "orbit".to_string();
        let err = bad.validate().unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_VIEWPOINT);
        assert!(err.next_action.unwrap().contains(SUPPORTED_VIEWPOINT));

        let mut bad = installed();
        bad.beats[0].angles.insert("toe-l".to_string(), 10.0);
        let err = bad.validate().unwrap_err();
        assert_eq!(err.code, UNMAPPED_JOINT);

        let mut bad = installed();
        bad.beats[2].angles.insert("elbow-l".to_string(), 999.0);
        let err = bad.validate().unwrap_err();
        assert_eq!(err.code, ANGLE_OUT_OF_RANGE);
        assert!(err.next_action.unwrap().contains("140"));

        let mut bad = installed();
        bad.parts
            .iter_mut()
            .find(|p| p.id == "head")
            .unwrap()
            .parent = Some("eye-l".to_string());
        let failure = bad.evaluate(0, None).unwrap_err();
        assert!(
            failure.failures.iter().any(|f| f.code == CYCLIC_PARENT),
            "cyclic parent named: {:?}",
            failure.failures
        );
    }

    #[test]
    fn failure_is_per_part_with_exactly_one_corrected_still() {
        let mut bad = installed();
        bad.beats[0].angles.insert("elbow-l".to_string(), 999.0);
        bad.beats[0].angles.insert("toe-l".to_string(), 5.0);
        let failure = bad.evaluate(0, None).unwrap_err();
        assert_eq!(failure.encodings, 0);
        assert_eq!(failure.corrected_still_requests.len(), 1);
        let request = &failure.corrected_still_requests[0];
        assert_eq!(request.encodings, 0);
        assert!(
            request
                .reference
                .starts_with("sai-character2d-corrected-still/v1:Mira:0:")
        );
        assert!(request.parts.contains(&"forearm-l".to_string()));
        assert!(
            failure
                .failures
                .iter()
                .any(|f| f.code == ANGLE_OUT_OF_RANGE && f.part_id.as_deref() == Some("forearm-l"))
        );
        assert!(failure.failures.iter().any(|f| f.code == UNMAPPED_JOINT));
        // The rejected revision never blocks the previous one.
        assert!(installed().validate().is_ok());
    }

    #[test]
    fn session_undo_restores_previous_appearance() {
        let recipe = installed();
        let mut session = CharacterSession::new(recipe.clone()).unwrap();
        let initial = session.sample(32).unwrap();
        session.set_expression("smile").unwrap();
        let posed = session.pose_beat("evasive").unwrap();
        assert_eq!(
            posed.expression, "smile",
            "session selection wins over beat"
        );
        let undone = session.undo().unwrap();
        assert_eq!(undone.expression, "smile");
        assert_eq!(undone.beat, None);
        let undone = session.undo().unwrap();
        assert_eq!(undone.expression, "neutral");
        assert_eq!(undone.actor_id, INSTALLED_ACTOR);
        assert_eq!(session.sample(32).unwrap(), initial);
        let err = session.undo().unwrap_err();
        assert_eq!(err.code, NOTHING_TO_UNDO);
        let err = session.set_expression("grumpy").unwrap_err();
        assert_eq!(err.code, UNKNOWN_EXPRESSION);
    }

    #[test]
    fn sampling_is_seek_order_independent() {
        let recipe = installed();
        let forward: Vec<_> = [0u32, 23, 47]
            .iter()
            .map(|f| recipe.evaluate(*f, None).unwrap())
            .collect();
        let mut reverse: Vec<_> = [47u32, 23, 0]
            .iter()
            .map(|f| recipe.evaluate(*f, None).unwrap())
            .collect();
        reverse.reverse();
        assert_eq!(forward, reverse);
    }
}
