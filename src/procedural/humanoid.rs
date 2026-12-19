//! Procedural humanoid generator and articulated wardrobe
//! (SAI-073).
//!
//! A [`HumanoidSpec`] — total height, typed proportion fractions,
//! facing yaw, hair style, wardrobe switches, palette and seed —
//! is validated, laid out in meters, and turned into one
//! invocation of each standard recipe in `standard/characters/`
//! (SAI-071): the body recipe resolves to rigid geometry and
//! semantic parts in root space, and the wardrobe recipes
//! (coat, hat, boots, hair) resolve in their host bone's frame.
//! Resolution is deterministic: equal specs yield equal
//! fingerprints, byte-identical meshes and equal assemblies on
//! every run, charged per mesh to the shared SAI-048 context
//! through the SAI-071 entry points.
//!
//! The generator then builds the canonical scene ([`Assembly`])
//! and the typed rig ([`Rig`]) over it from the same layout:
//! sixteen bones (pelvis-rooted spine, arms and legs) whose rest
//! translations and pivots are the host instances' `position`
//! and SAI-070 pivot by construction, named revolute/spherical
//! joints with anatomical limits, and rigid attachments binding
//! the face features and every wardrobe piece to its bone frame,
//! so wardrobe follows forward kinematics exactly (SAI-085).
//! Every bone geometry is authored centered on its segment
//! center; its pivot is the proximal joint point in geometry
//! space, so hands rotate about the wrist, feet about the ankle
//! and the head about the neck joint — the usable-pivot rule of
//! the task. Parts overlap slightly at the joints: rigid
//! articulated parts, no skinning, no photorealism claim.
//!
//! Conventions: right-handed, Y up, origin at the ground center
//! under the pelvis. The character faces +Z (face features at
//! positive Z, hair back at negative Z); the character's left
//! is at +X and right at −X. Lengths are meters ([`Meter`]),
//! the facing yaw is radians ([`Radian`]). Semantic identity is
//! the spec's actor for every part — body, wardrobe and both
//! representations share the same `(actor, part)` set, which is
//! the semantic-LOD groundwork: [`generate`] emits the
//! articulated representation with its rig, [`generate_proxy`]
//! the same parts labelled `proxy` without one. Bounds are
//! reported in character-local space (before the facing yaw is
//! applied at the root; [`GeneratedCharacter::root_world`]
//! carries that placement into rig evaluation).

use super::catalog::RecipeCatalog;
use super::resolve::{ResolvedAsset, ResolvedPart};
use super::schema::{Invocation, ParamValue, ProceduralError};
use crate::geometry::{Budget, Radian};
use crate::modules::transforms::{Affine3, LocalTransform};
use crate::modules::{Assembly, Camera, CameraMode, Form, Instance, Road};
use crate::motion::rig::{Attachment, Bone, Joint, JointKind, Rig};
use crate::operation::OperationContext;
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};

/// Catalog id of the body recipe (`standard/characters/humanoid.json`).
pub const HUMANOID_RECIPE: &str = "humanoid";
/// Catalog id of the coat wardrobe recipe.
pub const COAT_RECIPE: &str = "wardrobe-coat";
/// Catalog id of the hat wardrobe recipe.
pub const HAT_RECIPE: &str = "wardrobe-hat";
/// Catalog id of the boots wardrobe recipe.
pub const BOOTS_RECIPE: &str = "wardrobe-boots";
/// Catalog id of the hair recipe.
pub const HAIR_RECIPE: &str = "hair";

/// A humanoid parameter is outside its typed range: height,
/// actor identifier, a proportion fraction, the facing yaw or a
/// palette component.
pub const INVALID_HUMANOID_PARAMETER: &str = "invalid_humanoid_parameter";
/// Proportion fractions are individually in range but jointly
/// impossible: the vertical fractions do not sum to one, or a
/// cross-width invariant (shoulders/hips/head/chest, leg
/// clearance, hands above ground) is violated.
pub const INVALID_PROPORTIONS: &str = "invalid_proportions";

/// Smallest accepted total height, in meters.
pub const MIN_HEIGHT: f32 = 0.60;
/// Largest accepted total height, in meters.
pub const MAX_HEIGHT: f32 = 2.60;
/// Tolerance of the vertical-fraction sum to one.
const SUM_TOLERANCE: f32 = 0.001;

/// Direction the character faces in character-local space
/// (`+Z`): face features sit at positive Z, the hair back and
/// coat hem flare at negative Z.
pub const FACE_DIRECTION: [f32; 3] = [0.0, 0.0, 1.0];

/// Hair style of a generated character. Geometry is the shared
/// hair recipe; the style selects the back-panel length the
/// generator passes to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HairStyle {
    /// No hair geometry and no attachments.
    None,
    /// Cap plus a short back panel.
    #[default]
    Short,
    /// Cap plus a long back panel reaching the shoulders.
    Long,
}

impl HairStyle {
    /// Back-panel length as a fraction of the head height.
    pub fn back_fraction(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Short => 0.35,
            Self::Long => 2.4,
        }
    }
}

/// Palette roles of one character, as linear RGB triples with
/// components in `[0, 1]`. The palette is generator-level
/// identity data: SAI-069 meshes carry no color, so it never
/// rotates a geometry fingerprint, but it is part of what
/// distinguishes two characters kept under one actor namespace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Skin tone.
    pub skin: [f32; 3],
    /// Hair color.
    pub hair: [f32; 3],
    /// Coat color.
    pub coat: [f32; 3],
    /// Trouser color (the pelvis/leg garment role).
    pub trousers: [f32; 3],
    /// Boots color.
    pub boots: [f32; 3],
    /// Hat color.
    pub hat: [f32; 3],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            skin: [0.72, 0.55, 0.42],
            hair: [0.25, 0.18, 0.12],
            coat: [0.30, 0.32, 0.38],
            trousers: [0.22, 0.24, 0.30],
            boots: [0.16, 0.12, 0.09],
            hat: [0.20, 0.20, 0.22],
        }
    }
}

/// Body proportions of the stylized humanoid, as fractions of
/// the total height. The eight vertical fractions (ankle
/// through head) must sum to one — the crown then lands exactly
/// at the spec height — and every fraction must lie in its
/// documented range; cross-width invariants are checked by the
/// generator (see [`INVALID_PROPORTIONS`]). The default set is
/// the reference adult the standard recipes carry as defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Proportions {
    /// Ankle joint height (foot thickness): `[0.025, 0.060]`.
    pub ankle: f32,
    /// Shin length, ankle to knee: `[0.180, 0.300]`.
    pub shin: f32,
    /// Thigh length, knee to hip joint: `[0.180, 0.300]`.
    pub thigh: f32,
    /// Hip joint to pelvis origin drop: `[0.000, 0.040]`.
    pub hip_drop: f32,
    /// Pelvis origin to waist (spine base): `[0.020, 0.070]`.
    pub pelvis_waist: f32,
    /// Torso length, waist to neck base: `[0.220, 0.320]`.
    pub torso: f32,
    /// Neck length, neck base to head joint: `[0.020, 0.060]`.
    pub neck: f32,
    /// Head height, head joint to crown: `[0.090, 0.150]`.
    pub head: f32,
    /// Upper-arm length, shoulder to elbow: `[0.120, 0.220]`.
    pub upper_arm: f32,
    /// Forearm length, elbow to wrist: `[0.110, 0.200]`.
    pub forearm: f32,
    /// Hand length, wrist to fingertips: `[0.070, 0.130]`.
    pub hand: f32,
    /// Shoulder joint drop below the neck base: `[0.000, 0.060]`.
    pub shoulder_drop: f32,
    /// Total shoulder width, deltoid to deltoid: `[0.170, 0.340]`.
    pub shoulder_w: f32,
    /// Hip joint spacing (hip center to hip center): `[0.100, 0.260]`.
    pub hip_w: f32,
    /// Chest width: `[0.140, 0.280]`.
    pub torso_w: f32,
    /// Chest depth, front to back: `[0.090, 0.190]`.
    pub torso_d: f32,
    /// Head width: `[0.070, 0.120]`.
    pub head_w: f32,
    /// Head depth: `[0.080, 0.130]`.
    pub head_d: f32,
    /// Thigh capsule radius: `[0.030, 0.060]`.
    pub thigh_r: f32,
    /// Shin capsule radius: `[0.022, 0.050]`.
    pub shin_r: f32,
    /// Upper-arm capsule radius: `[0.020, 0.045]`.
    pub upper_arm_r: f32,
    /// Forearm capsule radius: `[0.018, 0.040]`.
    pub forearm_r: f32,
    /// Neck radius: `[0.014, 0.030]`.
    pub neck_r: f32,
    /// Hand width: `[0.035, 0.060]`.
    pub hand_w: f32,
    /// Hand thickness: `[0.010, 0.024]`.
    pub hand_t: f32,
    /// Foot width: `[0.040, 0.065]`.
    pub foot_w: f32,
    /// Foot length, heel to toe: `[0.110, 0.180]`.
    pub foot_len: f32,
}

impl Default for Proportions {
    fn default() -> Self {
        Self {
            ankle: 0.040,
            shin: 0.240,
            thigh: 0.245,
            hip_drop: 0.015,
            pelvis_waist: 0.040,
            torso: 0.270,
            neck: 0.035,
            head: 0.115,
            upper_arm: 0.165,
            forearm: 0.150,
            hand: 0.095,
            shoulder_drop: 0.020,
            shoulder_w: 0.260,
            hip_w: 0.170,
            torso_w: 0.200,
            torso_d: 0.130,
            head_w: 0.095,
            head_d: 0.105,
            thigh_r: 0.045,
            shin_r: 0.034,
            upper_arm_r: 0.032,
            forearm_r: 0.027,
            neck_r: 0.021,
            hand_w: 0.045,
            hand_t: 0.016,
            foot_w: 0.050,
            foot_len: 0.145,
        }
    }
}

/// Typed input of one character generation: stable actor
/// identity, total height, proportions, facing, hair and
/// wardrobe switches, palette and deterministic seed. Build
/// with [`HumanoidSpec::new`] or a preset, adjust fields, then
/// pass to [`generate`] / [`generate_proxy`]; every field is
/// validated before any geometry is built.
#[derive(Clone, Debug, PartialEq)]
pub struct HumanoidSpec {
    /// Semantic actor of every generated part (a scene
    /// identifier, at most 32 bytes so composed instance ids
    /// stay within the 48-byte scene rule).
    pub actor: String,
    /// Total height, ground to crown, in meters.
    pub height: Meter,
    /// Proportion fractions of the height.
    pub proportions: Proportions,
    /// Facing yaw about Y, in radians: `0` faces +Z.
    pub facing_yaw: Radian,
    /// Hair style (geometry and attachments).
    pub hair: HairStyle,
    /// Attach the coat wardrobe to the torso bone.
    pub coat: bool,
    /// Attach the hat wardrobe to the head bone.
    pub hat: bool,
    /// Attach boots to both foot bones.
    pub boots: bool,
    /// Palette roles of the character.
    pub palette: Palette,
    /// Deterministic variation seed (part of every fingerprint).
    pub seed: u64,
}

impl HumanoidSpec {
    /// A reference adult: default proportions and palette,
    /// short hair, no wardrobe, facing +Z, seed 0.
    pub fn new(actor: impl Into<String>, height: Meter) -> Self {
        Self {
            actor: actor.into(),
            height,
            proportions: Proportions::default(),
            facing_yaw: Radian::ZERO,
            hair: HairStyle::Short,
            coat: false,
            hat: false,
            boots: false,
            palette: Palette::default(),
            seed: 0,
        }
    }

    /// Preset harbor worker: tall and broad-shouldered, rust
    /// coat and boots, short hair.
    pub fn harbor_worker() -> Self {
        let mut spec = Self::new("harbor-worker", Meter(1.78));
        spec.proportions.shoulder_w = 0.280;
        spec.proportions.upper_arm_r = 0.036;
        spec.coat = true;
        spec.boots = true;
        spec.palette = Palette {
            skin: [0.62, 0.44, 0.34],
            hair: [0.16, 0.12, 0.10],
            coat: [0.45, 0.22, 0.12],
            trousers: [0.20, 0.22, 0.28],
            boots: [0.12, 0.09, 0.07],
            hat: [0.30, 0.30, 0.30],
        };
        spec.seed = 11;
        spec
    }

    /// Preset cartographer: shorter and narrower, long hair,
    /// navy hat and boots, turned by a 30-degree facing yaw.
    pub fn cartographer() -> Self {
        let mut spec = Self::new("cartographer", Meter(1.62));
        spec.proportions.head_w = 0.100;
        spec.proportions.torso_w = 0.185;
        spec.hair = HairStyle::Long;
        spec.hat = true;
        spec.boots = true;
        spec.facing_yaw = Radian(std::f32::consts::FRAC_PI_6);
        spec.palette = Palette {
            skin: [0.78, 0.60, 0.48],
            hair: [0.35, 0.22, 0.12],
            coat: [0.30, 0.32, 0.38],
            trousers: [0.32, 0.28, 0.22],
            boots: [0.25, 0.16, 0.10],
            hat: [0.16, 0.20, 0.30],
        };
        spec.seed = 23;
        spec
    }
}

/// Axis-aligned bounds of one generated character in
/// character-local space (origin at the ground center, +Z
/// front, before the facing yaw): the front/side/back extents
/// evidence of the task, computed from the resolved part
/// meshes under their placements.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterBounds {
    /// Smallest corner, in meters: `[min_x, min_y, min_z]`.
    pub min: [f32; 3],
    /// Largest corner, in meters: `[max_x, max_y, max_z]`.
    pub max: [f32; 3],
}

impl CharacterBounds {
    /// X extent (side to side), in meters.
    pub fn width_x(&self) -> f32 {
        self.max[0] - self.min[0]
    }
    /// Y extent (ground to crown, plus hat or hair), in meters.
    pub fn height(&self) -> f32 {
        self.max[1] - self.min[1]
    }
    /// Z extent (back to front), in meters.
    pub fn depth_z(&self) -> f32 {
        self.max[2] - self.min[2]
    }
}

/// One generated character: the spec echo, the resolved body
/// and wardrobe assets, the canonical scene and typed rig built
/// from the same layout, character-local bounds and the palette
/// record. For the proxy representation the rig is empty and
/// every instance carries the `proxy` label instead of
/// `articulated`; geometry, identity and bounds are unchanged.
#[derive(Clone, Debug)]
pub struct GeneratedCharacter {
    /// Semantic actor shared by every part.
    pub actor: String,
    /// Representation label of the instances: `articulated`
    /// or `proxy`.
    pub representation: String,
    /// Echo of the generating spec (palette included).
    pub spec: HumanoidSpec,
    /// Resolved body asset (root space).
    pub body: ResolvedAsset,
    /// Resolved wardrobe assets in attachment order (coat,
    /// hat, boots, hair — only the enabled ones).
    pub wardrobe: Vec<ResolvedAsset>,
    /// Canonical scene: bone-host instances in the parent
    /// chain, face and wardrobe instances as roots bound by
    /// the rig attachments.
    pub assembly: Assembly,
    /// Typed rig over the assembly (empty for the proxy).
    pub rig: Rig,
    /// Character-local bounds of every part.
    pub bounds: CharacterBounds,
}

impl GeneratedCharacter {
    /// Root placement of the pelvis into the world: the host
    /// instance's local affine (position, facing yaw, pivot),
    /// ready to pass as `root_world` to rig evaluation.
    pub fn root_world(&self) -> Affine3 {
        let pelvis = format!("{}-pelvis", self.actor);
        let host = self
            .assembly
            .instances
            .iter()
            .find(|inst| inst.id == pelvis)
            .expect("the pelvis host always exists");
        let transform = host.transform.unwrap_or_default();
        transform.affine(Vec3::from_array(host.position))
    }

    /// Resolved part by stable part name, searching the body
    /// asset first and then the wardrobe assets.
    pub fn part(&self, part: &str) -> Option<&ResolvedPart> {
        self.body.parts.iter().find(|p| p.part == part).or_else(|| {
            self.wardrobe
                .iter()
                .flat_map(|asset| asset.parts.iter())
                .find(|p| p.part == part)
        })
    }
}

/// The embedded standard catalog: the five recipes of
/// `standard/characters/`, parsed through the bounded reader
/// and registered under their catalog ids. Parsing happens on
/// every call (no shared mutable state); the bytes are
/// compile-time embeds of the on-disk recipe files.
pub fn standard_catalog() -> Result<RecipeCatalog, ProceduralError> {
    let mut catalog = RecipeCatalog::new();
    for (id, bytes) in [
        (
            HUMANOID_RECIPE,
            include_str!("../../standard/characters/humanoid.json"),
        ),
        (
            COAT_RECIPE,
            include_str!("../../standard/characters/wardrobe-coat.json"),
        ),
        (
            HAT_RECIPE,
            include_str!("../../standard/characters/wardrobe-hat.json"),
        ),
        (
            BOOTS_RECIPE,
            include_str!("../../standard/characters/wardrobe-boots.json"),
        ),
        (
            HAIR_RECIPE,
            include_str!("../../standard/characters/hair.json"),
        ),
    ] {
        let definition = super::schema::RecipeDef::parse(bytes.as_bytes())?;
        catalog.register(id, definition)?;
    }
    Ok(catalog)
}

fn invalid_parameter(message: impl Into<String>, path: impl Into<String>) -> ProceduralError {
    ProceduralError::at(INVALID_HUMANOID_PARAMETER, message, path)
}

fn invalid_proportions(message: impl Into<String>, path: impl Into<String>) -> ProceduralError {
    ProceduralError::at(INVALID_PROPORTIONS, message, path)
}

/// Validates one spec before any geometry is built: actor and
/// composed-id shape, height range, every proportion fraction
/// finite and in range, the vertical sum and cross-width
/// invariants, finite yaw and palette components in `[0, 1]`.
fn validate_spec(spec: &HumanoidSpec) -> Result<Layout, ProceduralError> {
    if !crate::cinematic_composition::valid_catalog_id(&spec.actor) || spec.actor.len() > 32 {
        return Err(invalid_parameter(
            format!(
                "actor `{}` is not a scene identifier of at most 32 bytes",
                spec.actor
            ),
            "actor",
        ));
    }
    let height = spec.height.0;
    if !height.is_finite() || !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
        return Err(invalid_parameter(
            format!(
                "height must be a finite length in meters between {MIN_HEIGHT} and {MAX_HEIGHT}"
            ),
            "height",
        ));
    }
    if !spec.facing_yaw.0.is_finite() {
        return Err(invalid_parameter(
            "the facing yaw is not a finite angle in radians",
            "facing_yaw",
        ));
    }
    for (role, color) in [
        ("skin", spec.palette.skin),
        ("hair", spec.palette.hair),
        ("coat", spec.palette.coat),
        ("trousers", spec.palette.trousers),
        ("boots", spec.palette.boots),
        ("hat", spec.palette.hat),
    ] {
        for (k, component) in color.iter().enumerate() {
            if !component.is_finite() || !(0.0..=1.0).contains(component) {
                return Err(invalid_parameter(
                    format!("palette {role} component {k} must be a finite number in [0, 1]"),
                    format!("palette.{role}[{k}]"),
                ));
            }
        }
    }
    let p = &spec.proportions;
    let ranges: [(&str, f32, f32, f32); 27] = [
        ("ankle", p.ankle, 0.025, 0.060),
        ("shin", p.shin, 0.180, 0.300),
        ("thigh", p.thigh, 0.180, 0.300),
        ("hip_drop", p.hip_drop, 0.0, 0.040),
        ("pelvis_waist", p.pelvis_waist, 0.020, 0.070),
        ("torso", p.torso, 0.220, 0.320),
        ("neck", p.neck, 0.020, 0.060),
        ("head", p.head, 0.090, 0.150),
        ("upper_arm", p.upper_arm, 0.120, 0.220),
        ("forearm", p.forearm, 0.110, 0.200),
        ("hand", p.hand, 0.070, 0.130),
        ("shoulder_drop", p.shoulder_drop, 0.0, 0.060),
        ("shoulder_w", p.shoulder_w, 0.170, 0.340),
        ("hip_w", p.hip_w, 0.100, 0.260),
        ("torso_w", p.torso_w, 0.140, 0.280),
        ("torso_d", p.torso_d, 0.090, 0.190),
        ("head_w", p.head_w, 0.070, 0.120),
        ("head_d", p.head_d, 0.080, 0.130),
        ("thigh_r", p.thigh_r, 0.030, 0.060),
        ("shin_r", p.shin_r, 0.022, 0.050),
        ("upper_arm_r", p.upper_arm_r, 0.020, 0.045),
        ("forearm_r", p.forearm_r, 0.018, 0.040),
        ("neck_r", p.neck_r, 0.014, 0.030),
        ("hand_w", p.hand_w, 0.035, 0.060),
        ("hand_t", p.hand_t, 0.010, 0.024),
        ("foot_w", p.foot_w, 0.040, 0.065),
        ("foot_len", p.foot_len, 0.110, 0.180),
    ];
    for (name, value, min, max) in ranges {
        if !value.is_finite() || !(min..=max).contains(&value) {
            return Err(invalid_parameter(
                format!("proportion `{name}` must be a finite fraction between {min} and {max}"),
                format!("proportions.{name}"),
            ));
        }
    }
    let vertical =
        p.ankle + p.shin + p.thigh + p.hip_drop + p.pelvis_waist + p.torso + p.neck + p.head;
    if (vertical - 1.0).abs() > SUM_TOLERANCE {
        return Err(invalid_proportions(
            format!("the vertical proportion fractions sum to {vertical}, not 1"),
            "proportions",
        ));
    }
    if p.shoulder_w < p.hip_w {
        return Err(invalid_proportions(
            "the shoulder width must be at least the hip width",
            "proportions.shoulder_w",
        ));
    }
    if p.head_w >= p.shoulder_w {
        return Err(invalid_proportions(
            "the head width must be narrower than the shoulder width",
            "proportions.head_w",
        ));
    }
    if p.torso_w > p.shoulder_w {
        return Err(invalid_proportions(
            "the chest width must not exceed the shoulder width",
            "proportions.torso_w",
        ));
    }
    if p.hip_w / 2.0 <= p.thigh_r {
        return Err(invalid_proportions(
            "the hip joint spacing must clear the thigh radius on each side",
            "proportions.hip_w",
        ));
    }
    let layout = Layout::compute(spec);
    if layout.fingertip_y <= 0.01 {
        return Err(invalid_proportions(
            "the arm proportions would put the fingertips at or below the ground",
            "proportions.upper_arm",
        ));
    }
    Ok(layout)
}

/// Absolute-meter layout of one spec in character-local root
/// space, computed with the exact arithmetic the standard
/// recipe defaults were authored from (reference adult at
/// 1.75 m). Every recipe invocation parameter and every bone
/// rest frame derives from this one computation, so geometry,
/// scene and rig cannot drift apart; generation re-checks the
/// resolved body placements against it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    /// Total height in meters.
    height: f32,
    /// Ankle joint height (foot thickness).
    ankle_h: f32,
    /// Shin length.
    shin_len: f32,
    /// Thigh length.
    thigh_len: f32,
    /// Hip drop below the pelvis origin.
    hip_drop: f32,
    /// Pelvis origin to waist.
    pelvis_waist: f32,
    /// Torso length.
    torso_len: f32,
    /// Neck length.
    neck_len: f32,
    /// Head height.
    head_h: f32,
    /// Upper-arm length.
    upper_len: f32,
    /// Forearm length.
    fore_len: f32,
    /// Hand length.
    hand_len: f32,
    /// Pelvis geometry center height.
    pelvis_cy: f32,
    /// Waist (spine base) height.
    waist_y: f32,
    /// Neck base height.
    neckbase_y: f32,
    /// Head joint height.
    headjoint_y: f32,
    /// Hip joint height.
    hipjoint_y: f32,
    /// Knee height.
    knee_y: f32,
    /// Shoulder joint height.
    shoulder_y: f32,
    /// Shoulder joint |x| (left is +X).
    shoulder_x: f32,
    /// Hip joint |x|.
    hip_x: f32,
    /// Elbow height.
    elbow_y: f32,
    /// Wrist height.
    wrist_y: f32,
    /// Fingertip height (hands above ground invariant).
    fingertip_y: f32,
    /// Foot center forward offset (toe direction +Z).
    foot_cz: f32,
    /// Torso half width.
    torso_rx: f32,
    /// Torso half depth.
    torso_rz: f32,
    /// Head half width.
    head_rx: f32,
    /// Head half height.
    head_ry: f32,
    /// Head half depth.
    head_rz: f32,
    /// Shin radius.
    shin_r: f32,
}

impl Layout {
    fn compute(spec: &HumanoidSpec) -> Self {
        let h = spec.height.0;
        let p = &spec.proportions;
        let m = |fraction: f32| fraction * h;
        let ankle_h = m(p.ankle);
        let shin_len = m(p.shin);
        let thigh_len = m(p.thigh);
        let hip_drop = m(p.hip_drop);
        let pelvis_waist = m(p.pelvis_waist);
        let torso_len = m(p.torso);
        let neck_len = m(p.neck);
        let head_h = m(p.head);
        let upper_len = m(p.upper_arm);
        let fore_len = m(p.forearm);
        let hand_len = m(p.hand);
        let ankle_y = ankle_h;
        let knee_y = ankle_y + shin_len;
        let hipjoint_y = knee_y + thigh_len;
        let pelvis_y = hipjoint_y + hip_drop;
        let waist_y = pelvis_y + pelvis_waist;
        let neckbase_y = waist_y + torso_len;
        let headjoint_y = neckbase_y + neck_len;
        let shoulder_y = neckbase_y - m(p.shoulder_drop);
        let elbow_y = shoulder_y - upper_len;
        let wrist_y = elbow_y - fore_len;
        let foot_len = m(p.foot_len);
        Self {
            height: h,
            ankle_h,
            shin_len,
            thigh_len,
            hip_drop,
            pelvis_waist,
            torso_len,
            neck_len,
            head_h,
            upper_len,
            fore_len,
            hand_len,
            pelvis_cy: (hipjoint_y + waist_y) / 2.0,
            waist_y,
            neckbase_y,
            headjoint_y,
            hipjoint_y,
            knee_y,
            shoulder_y,
            shoulder_x: m(p.shoulder_w) / 2.0 - m(p.upper_arm_r),
            hip_x: m(p.hip_w) / 2.0,
            elbow_y,
            wrist_y,
            fingertip_y: wrist_y - hand_len,
            foot_cz: foot_len * 0.28,
            torso_rx: m(p.torso_w) / 2.0,
            torso_rz: m(p.torso_d) / 2.0,
            head_rx: m(p.head_w) / 2.0,
            head_ry: head_h / 2.0,
            head_rz: m(p.head_d) / 2.0,
            shin_r: m(p.shin_r),
        }
    }

    /// Torso geometry center height.
    fn torso_cy(&self) -> f32 {
        (self.waist_y + self.neckbase_y) / 2.0
    }
    /// Neck geometry center height.
    fn neck_cy(&self) -> f32 {
        (self.neckbase_y + self.headjoint_y) / 2.0
    }
    /// Head geometry center height.
    fn head_cy(&self) -> f32 {
        self.headjoint_y + self.head_h / 2.0
    }
    /// Capsule cylinder mid-section for a segment of total
    /// `length` and radius `radius` (floored, never negative).
    fn mid(length: f32, radius: f32) -> f32 {
        (length - 2.0 * radius).max(0.001)
    }
}

fn invocation(spec: &HumanoidSpec, params: &[(&str, f32)]) -> Invocation {
    let mut invocation = Invocation {
        seed: spec.seed,
        ..Invocation::default()
    };
    for (name, value) in params {
        invocation
            .parameters
            .insert((*name).to_string(), ParamValue::Length(Meter(*value)));
    }
    invocation
}

/// Body invocation: every size and root-space center offset of
/// `humanoid.json`, in absolute meters (left side at +X).
fn body_invocation(spec: &HumanoidSpec, l: &Layout) -> Invocation {
    let p = &spec.proportions;
    let h = l.height;
    let m = |fraction: f32| fraction * h;
    let eye_x = l.head_rx * 0.42;
    let nose_d = l.head_rz * 0.38;
    let nose_z = l.head_rz * 0.92;
    let nose_y = l.head_cy() - l.head_h * 0.06;
    let params: &[(&str, f32)] = &[
        ("pelvis_rx", l.hip_x + m(p.thigh_r) * 0.55),
        ("pelvis_ry", (l.hip_drop + l.pelvis_waist) / 2.0),
        ("pelvis_rz", l.torso_rz * 0.84),
        ("pelvis_y", l.pelvis_cy),
        ("torso_rx", l.torso_rx),
        ("torso_ry", l.torso_len / 2.0),
        ("torso_rz", l.torso_rz),
        ("torso_y", l.torso_cy()),
        ("neck_r", m(p.neck_r)),
        ("neck_h", l.neck_len + m(p.neck_r) * 1.6),
        ("neck_y", l.neck_cy()),
        ("head_rx", l.head_rx),
        ("head_ry", l.head_ry),
        ("head_rz", l.head_rz),
        ("head_y", l.head_cy()),
        ("nose_w", l.head_rx * 0.36),
        ("nose_h", l.head_h * 0.20),
        ("nose_d", nose_d),
        ("nose_y", nose_y),
        ("nose_z", nose_z),
        ("eye_r", (l.head_rx * 0.11).max(0.008)),
        ("eye_lx", eye_x),
        ("eye_rx", -eye_x),
        ("eye_y", l.head_cy() + l.head_ry * 0.10),
        ("eye_z", l.head_rz * 0.80),
        ("upper_arm_r", m(p.upper_arm_r)),
        ("upper_arm_mid", Layout::mid(l.upper_len, m(p.upper_arm_r))),
        ("upper_arm_lx", l.shoulder_x),
        ("upper_arm_rx", -l.shoulder_x),
        ("upper_arm_cy", (l.shoulder_y + l.elbow_y) / 2.0),
        ("forearm_r", m(p.forearm_r)),
        ("forearm_mid", Layout::mid(l.fore_len, m(p.forearm_r))),
        ("forearm_lx", l.shoulder_x),
        ("forearm_rx", -l.shoulder_x),
        ("forearm_cy", (l.elbow_y + l.wrist_y) / 2.0),
        ("hand_w", m(p.hand_w)),
        ("hand_len", l.hand_len),
        ("hand_t", m(p.hand_t)),
        ("hand_lx", l.shoulder_x),
        ("hand_rx", -l.shoulder_x),
        ("hand_cy", l.wrist_y - l.hand_len / 2.0),
        ("thigh_r", m(p.thigh_r)),
        ("thigh_mid", Layout::mid(l.thigh_len, m(p.thigh_r))),
        ("thigh_lx", l.hip_x),
        ("thigh_rx", -l.hip_x),
        ("thigh_cy", (l.hipjoint_y + l.knee_y) / 2.0),
        ("shin_r", l.shin_r),
        ("shin_mid", Layout::mid(l.shin_len, l.shin_r)),
        ("shin_lx", l.hip_x),
        ("shin_rx", -l.hip_x),
        ("shin_cy", (l.knee_y + l.ankle_h) / 2.0),
        ("foot_w", m(p.foot_w)),
        ("foot_h", l.ankle_h),
        ("foot_len", m(p.foot_len)),
        ("foot_lx", l.hip_x),
        ("foot_rx", -l.hip_x),
        ("foot_cy", l.ankle_h / 2.0),
        ("foot_cz", l.foot_cz),
        ("crown_y", l.head_cy() + l.head_ry),
        ("face_z", nose_z + nose_d / 2.0),
        ("wrist_y", l.wrist_y),
        ("toe_z", l.foot_cz + m(p.foot_len) / 2.0),
    ];
    invocation(spec, params)
}

/// Coat invocation in the torso bone frame (origin at torso
/// center): rounded-profile half extents with margin over the
/// chest, hem below the waist over the pelvis, collar at top.
fn coat_invocation(spec: &HumanoidSpec, l: &Layout) -> Invocation {
    let pw = l.torso_rx + 0.018;
    let pd = l.torso_rz + 0.018;
    let iw = pw * 0.62;
    let id = pd * 0.62;
    let up = l.torso_len / 2.0 * 0.96;
    let down = l.torso_len / 2.0 + l.pelvis_waist * 0.55;
    let collar_h = 0.07_f32;
    let params: &[(&str, f32)] = &[
        ("coat_pw", pw),
        ("coat_pd", pd),
        ("coat_iw", iw),
        ("coat_id", id),
        ("coat_pwn", -pw),
        ("coat_iwn", -iw),
        ("coat_pdn", -pd),
        ("coat_idn", -id),
        ("coat_depth", up + down),
        ("coat_y0", -down),
        ("collar_r", l.torso_rx.max(l.torso_rz) * 0.62),
        ("collar_h", collar_h),
        ("collar_y", up - collar_h / 2.0 + 0.01),
    ];
    invocation(spec, params)
}

/// Hat invocation in the head bone frame (origin at head
/// center): brim and crown sized from the head radii.
fn hat_invocation(spec: &HumanoidSpec, l: &Layout) -> Invocation {
    let widest = l.head_rx.max(l.head_rz);
    let brim_t = 0.012_f32;
    let brim_y = l.head_ry * 0.52;
    let crown_h = l.head_ry * 0.85;
    let crown_y = brim_y + brim_t / 2.0 + crown_h / 2.0;
    let params: &[(&str, f32)] = &[
        ("hat_brim_r", widest * 1.55),
        ("hat_brim_t", brim_t),
        ("hat_brim_y", brim_y),
        ("hat_crown_r", widest * 1.14),
        ("hat_crown_h", crown_h),
        ("hat_crown_y", crown_y),
        ("hat_top_y", crown_y + crown_h / 2.0),
    ];
    invocation(spec, params)
}

/// Boots invocation in the foot bone frame (origin at foot
/// center): shaft over the ankle axis, foot box over the foot.
fn boots_invocation(spec: &HumanoidSpec, l: &Layout) -> Invocation {
    let p = &spec.proportions;
    let h = l.height;
    let foot_len = p.foot_len * h;
    let shaft_h = l.shin_len * 0.30 + 0.02;
    let bootfoot_len = foot_len * 1.06;
    let params: &[(&str, f32)] = &[
        ("boot_r", l.shin_r * 1.28),
        ("boot_shaft_h", shaft_h),
        ("boot_shaft_cy", l.ankle_h / 2.0 + shaft_h / 2.0 - 0.015),
        ("boot_shaft_cz", -l.foot_cz),
        ("bootfoot_w", p.foot_w * h * 1.18),
        ("bootfoot_h", l.ankle_h * 0.92),
        ("bootfoot_len", bootfoot_len),
        ("bootfoot_cy", -0.004),
        ("bootfoot_cz", 0.004),
        ("boot_toe_z", 0.004 + bootfoot_len / 2.0),
    ];
    invocation(spec, params)
}

fn from_rig(error: crate::motion::rig::RigError) -> ProceduralError {
    ProceduralError {
        code: error.code,
        message: error.message,
        path: error.path,
    }
}

fn from_scene(error: crate::modules::SceneError) -> ProceduralError {
    ProceduralError {
        code: error.code,
        message: error.message,
        path: error.path,
    }
}

fn meters3(values: [f32; 3]) -> [Meter; 3] {
    [Meter(values[0]), Meter(values[1]), Meter(values[2])]
}

fn revolute(axis: [f32; 3], min: f32, max: f32) -> JointKind {
    JointKind::Revolute {
        axis,
        min: Radian(min),
        max: Radian(max),
    }
}

fn spherical(swing_max: f32, twist: f32) -> JointKind {
    JointKind::Spherical {
        twist_axis: [0.0, 1.0, 0.0],
        swing_max: Radian(swing_max),
        twist_min: Radian(-twist),
        twist_max: Radian(twist),
    }
}

/// One bone of the humanoid table: rest geometry center and
/// proximal joint in character-local root space, plus its
/// named driving joint (absent for the root).
#[derive(Clone, Copy, Debug)]
struct BoneSpec {
    name: &'static str,
    parent: Option<&'static str>,
    center: [f32; 3],
    joint: [f32; 3],
    joint_name: Option<&'static str>,
    kind: Option<JointKind>,
}

impl BoneSpec {
    /// Rest translation in the parent frame: the geometry
    /// origin image (the center itself for the root).
    fn rest_translation(&self, parent_center: [f32; 3]) -> [f32; 3] {
        [
            self.center[0] - parent_center[0],
            self.center[1] - parent_center[1],
            self.center[2] - parent_center[2],
        ]
    }
    /// Proximal joint pivot in geometry space.
    fn pivot(&self) -> [f32; 3] {
        [
            self.joint[0] - self.center[0],
            self.joint[1] - self.center[1],
            self.joint[2] - self.center[2],
        ]
    }
}

/// The sixteen-bone table of the stylized humanoid: pelvis
/// root, spine (torso, neck, head), two arms and two legs.
/// Left is +X, right is −X; joint limits admit the rest pose
/// (zero) for every joint.
fn bone_table(l: &Layout) -> Vec<BoneSpec> {
    let mut bones = vec![
        BoneSpec {
            name: "pelvis",
            parent: None,
            center: [0.0, l.pelvis_cy, 0.0],
            joint: [0.0, l.pelvis_cy, 0.0],
            joint_name: None,
            kind: None,
        },
        BoneSpec {
            name: "torso",
            parent: Some("pelvis"),
            center: [0.0, l.torso_cy(), 0.0],
            joint: [0.0, l.waist_y, 0.0],
            joint_name: Some("waist"),
            kind: Some(revolute([1.0, 0.0, 0.0], -0.45, 0.45)),
        },
        BoneSpec {
            name: "neck",
            parent: Some("torso"),
            center: [0.0, l.neck_cy(), 0.0],
            joint: [0.0, l.neckbase_y, 0.0],
            joint_name: Some("neck"),
            kind: Some(spherical(0.65, 1.3)),
        },
        BoneSpec {
            name: "head",
            parent: Some("neck"),
            center: [0.0, l.head_cy(), 0.0],
            joint: [0.0, l.headjoint_y, 0.0],
            joint_name: Some("head-turn"),
            kind: Some(revolute([0.0, 1.0, 0.0], -1.4, 1.4)),
        },
    ];
    for (side, sign) in [('l', 1.0_f32), ('r', -1.0_f32)] {
        let sx = sign * l.shoulder_x;
        let hx = sign * l.hip_x;
        bones.push(BoneSpec {
            name: match side {
                'l' => "upper-arm-l",
                _ => "upper-arm-r",
            },
            parent: Some("torso"),
            center: [sx, (l.shoulder_y + l.elbow_y) / 2.0, 0.0],
            joint: [sx, l.shoulder_y, 0.0],
            joint_name: match side {
                'l' => Some("shoulder-l"),
                _ => Some("shoulder-r"),
            },
            kind: Some(spherical(2.7, 1.7)),
        });
        bones.push(BoneSpec {
            name: match side {
                'l' => "forearm-l",
                _ => "forearm-r",
            },
            parent: Some(match side {
                'l' => "upper-arm-l",
                _ => "upper-arm-r",
            }),
            center: [sx, (l.elbow_y + l.wrist_y) / 2.0, 0.0],
            joint: [sx, l.elbow_y, 0.0],
            joint_name: match side {
                'l' => Some("elbow-l"),
                _ => Some("elbow-r"),
            },
            kind: Some(revolute([1.0, 0.0, 0.0], -2.4, 0.0)),
        });
        bones.push(BoneSpec {
            name: match side {
                'l' => "hand-l",
                _ => "hand-r",
            },
            parent: Some(match side {
                'l' => "forearm-l",
                _ => "forearm-r",
            }),
            center: [sx, l.wrist_y - l.hand_len / 2.0, 0.0],
            joint: [sx, l.wrist_y, 0.0],
            joint_name: match side {
                'l' => Some("wrist-l"),
                _ => Some("wrist-r"),
            },
            kind: Some(spherical(1.2, 1.2)),
        });
        bones.push(BoneSpec {
            name: match side {
                'l' => "thigh-l",
                _ => "thigh-r",
            },
            parent: Some("pelvis"),
            center: [hx, (l.hipjoint_y + l.knee_y) / 2.0, 0.0],
            joint: [hx, l.hipjoint_y, 0.0],
            joint_name: match side {
                'l' => Some("hip-l"),
                _ => Some("hip-r"),
            },
            kind: Some(spherical(1.9, 0.8)),
        });
        bones.push(BoneSpec {
            name: match side {
                'l' => "shin-l",
                _ => "shin-r",
            },
            parent: Some(match side {
                'l' => "thigh-l",
                _ => "thigh-r",
            }),
            center: [hx, (l.knee_y + l.ankle_h) / 2.0, 0.0],
            joint: [hx, l.knee_y, 0.0],
            joint_name: match side {
                'l' => Some("knee-l"),
                _ => Some("knee-r"),
            },
            kind: Some(revolute([1.0, 0.0, 0.0], 0.0, 2.5)),
        });
        bones.push(BoneSpec {
            name: match side {
                'l' => "foot-l",
                _ => "foot-r",
            },
            parent: Some(match side {
                'l' => "shin-l",
                _ => "shin-r",
            }),
            center: [hx, l.ankle_h / 2.0, l.foot_cz],
            joint: [hx, l.ankle_h, 0.0],
            joint_name: match side {
                'l' => Some("ankle-l"),
                _ => Some("ankle-r"),
            },
            kind: Some(revolute([1.0, 0.0, 0.0], -0.85, 0.85)),
        });
    }
    bones
}

/// Hair invocation in the head bone frame: cap over the skull
/// and a back panel whose length follows the style.
fn hair_invocation(spec: &HumanoidSpec, l: &Layout) -> Invocation {
    let back_len = l.head_h * spec.hair.back_fraction();
    let params: &[(&str, f32)] = &[
        ("hair_cap_rx", l.head_rx * 1.09),
        ("hair_cap_ry", l.head_ry * 1.07),
        ("hair_cap_rz", l.head_rz * 1.09),
        ("hair_cap_cy", l.head_ry * 0.16),
        ("hair_cap_cz", -l.head_rz * 0.10),
        ("hair_back_w", l.head_rx * 1.72),
        ("hair_back_len", back_len),
        ("hair_back_t", l.head_rz * 0.52),
        ("hair_back_cy", l.head_ry * 0.75 - back_len / 2.0),
        ("hair_back_cz", -l.head_rz * 0.92),
    ];
    invocation(spec, params)
}

/// One rigid attachment of the generator: an instance part
/// bound to a bone frame at a fixed translation. `asset` is
/// the index into the wardrobe assets (`None` for body parts
/// such as the face features) and `asset_part` the resolved
/// part name inside it.
#[derive(Clone, Debug)]
struct AttachSpec {
    instance_part: String,
    asset_part: String,
    asset: Option<usize>,
    bone: &'static str,
    translation: [f32; 3],
}

fn placement_values(part: &ResolvedPart) -> [f32; 3] {
    [
        part.placement_translation[0].0,
        part.placement_translation[1].0,
        part.placement_translation[2].0,
    ]
}

/// Geometry-space extents of a resolved part mesh, floored so
/// the proxy box always has positive sides.
fn mesh_extents(part: &ResolvedPart) -> [f32; 3] {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in &part.mesh.vertices {
        for axis in 0..3 {
            min[axis] = min[axis].min(vertex.position[axis]);
            max[axis] = max[axis].max(vertex.position[axis]);
        }
    }
    [
        (max[0] - min[0]).max(0.001),
        (max[1] - min[1]).max(0.001),
        (max[2] - min[2]).max(0.001),
    ]
}

/// Axis-aligned bounds of a resolved part under its placement,
/// shifted by `extra` (the host bone center for wardrobe).
fn part_aabb(part: &ResolvedPart, extra: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let linear = Mat3::from_cols_array_2d(&part.placement_linear);
    let origin = Vec3::from_array(placement_values(part)) + Vec3::from_array(extra);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in &part.mesh.vertices {
        let world = linear * Vec3::from_array(vertex.position) + origin;
        for axis in 0..3 {
            let value = [world.x, world.y, world.z][axis];
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
        }
    }
    (min, max)
}

/// Fails when a wardrobe placement is not a pure translation:
/// rig attachments are rigid (identity scale), so a scaled or
/// rotated wardrobe recipe part could not follow its bone
/// exactly and generation refuses it instead of approximating.
fn check_rigid_placement(part: &ResolvedPart) -> Result<(), ProceduralError> {
    let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for (actual_column, ideal_column) in part.placement_linear.iter().zip(identity.iter()) {
        for (actual, ideal) in actual_column.iter().zip(ideal_column.iter()) {
            if (actual - ideal).abs() > 1.0e-6 {
                return Err(invalid_parameter(
                    format!(
                        "wardrobe part `{}` placement is not a rigid translation; \
                         rig attachments cannot represent it",
                        part.part
                    ),
                    format!("parts.{}", part.part),
                ));
            }
        }
    }
    Ok(())
}

fn find_part<'a>(asset: &'a ResolvedAsset, part: &str) -> &'a ResolvedPart {
    asset
        .parts
        .iter()
        .find(|candidate| candidate.part == part)
        .expect("generator-internal part lookup")
}

/// Generates the articulated representation of `spec`: body
/// and wardrobe resolved from the standard recipes, bound to
/// the canonical scene and typed rig, validated end to end
/// (scene validation and rig-against-scene cross-checks run
/// before the character is returned).
pub fn generate(
    spec: &HumanoidSpec,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<GeneratedCharacter, ProceduralError> {
    generate_repr(spec, budget, ctx, "articulated")
}

/// Generates the proxy representation of `spec`: the same
/// resolved geometry, bounds and `(actor, part)` identity as
/// [`generate`], with every instance labelled `proxy` and no
/// rig — the semantic-LOD counterpart of the articulated
/// character.
pub fn generate_proxy(
    spec: &HumanoidSpec,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<GeneratedCharacter, ProceduralError> {
    generate_repr(spec, budget, ctx, "proxy")
}

fn generate_repr(
    spec: &HumanoidSpec,
    budget: &Budget,
    ctx: &OperationContext,
    representation: &str,
) -> Result<GeneratedCharacter, ProceduralError> {
    let layout = validate_spec(spec)?;
    let catalog = standard_catalog()?;
    let body = catalog.resolve_with_context(
        HUMANOID_RECIPE,
        &body_invocation(spec, &layout),
        budget,
        ctx,
    )?;
    let bones = bone_table(&layout);
    // Drift guard: every bone part must land exactly on its
    // layout center, or the recipe and the rig disagree.
    for bone in &bones {
        let placed = placement_values(find_part(&body, bone.name));
        for (actual, expected) in placed.iter().zip(bone.center.iter()) {
            if (actual - expected).abs() > 1.0e-4 {
                return Err(invalid_parameter(
                    format!(
                        "resolved part `{}` placement drifted from the humanoid layout",
                        bone.name
                    ),
                    format!("parts.{}", bone.name),
                ));
            }
        }
    }
    let head_center = [0.0, layout.head_cy(), 0.0];
    let mut face_specs = Vec::new();
    for part_name in ["nose", "eye-l", "eye-r"] {
        let placed = placement_values(find_part(&body, part_name));
        face_specs.push(AttachSpec {
            instance_part: part_name.to_string(),
            asset_part: part_name.to_string(),
            asset: None,
            bone: "head",
            translation: [
                placed[0] - head_center[0],
                placed[1] - head_center[1],
                placed[2] - head_center[2],
            ],
        });
    }
    let mut wardrobe: Vec<ResolvedAsset> = Vec::new();
    let mut wardrobe_specs: Vec<AttachSpec> = Vec::new();
    let mut attach_asset = |recipe: &str,
                            inv: Invocation,
                            bone_of: &dyn Fn(&str) -> Vec<(&'static str, String)>|
     -> Result<(), ProceduralError> {
        let asset = catalog.resolve_with_context(recipe, &inv, budget, ctx)?;
        for part in &asset.parts {
            check_rigid_placement(part)?;
        }
        let index = wardrobe.len();
        for part in &asset.parts {
            for (bone, instance_part) in bone_of(&part.part) {
                wardrobe_specs.push(AttachSpec {
                    instance_part,
                    asset_part: part.part.clone(),
                    asset: Some(index),
                    bone,
                    translation: placement_values(part),
                });
            }
        }
        wardrobe.push(asset);
        Ok(())
    };
    if spec.coat {
        attach_asset(COAT_RECIPE, coat_invocation(spec, &layout), &|part| {
            vec![("torso", part.to_string())]
        })?;
    }
    if spec.hat {
        attach_asset(HAT_RECIPE, hat_invocation(spec, &layout), &|part| {
            vec![("head", part.to_string())]
        })?;
    }
    if spec.boots {
        attach_asset(BOOTS_RECIPE, boots_invocation(spec, &layout), &|part| {
            let suffix = part.strip_prefix("boot-").unwrap_or(part);
            vec![
                ("foot-l", format!("boot-l-{suffix}")),
                ("foot-r", format!("boot-r-{suffix}")),
            ]
        })?;
    }
    if spec.hair != HairStyle::None {
        attach_asset(HAIR_RECIPE, hair_invocation(spec, &layout), &|part| {
            vec![("head", part.to_string())]
        })?;
    }
    let assembly = build_assembly(
        spec,
        &layout,
        &bones,
        &face_specs,
        &wardrobe_specs,
        &body,
        &wardrobe,
        representation,
    );
    assembly.validate().map_err(from_scene)?;
    let rig = if representation == "articulated" {
        let rig = build_rig(spec, &bones, &face_specs, &wardrobe_specs);
        rig.validate_against(&assembly).map_err(from_rig)?;
        rig
    } else {
        Rig::default()
    };
    let bounds = compute_bounds(&bones, &wardrobe_specs, &body, &wardrobe);
    Ok(GeneratedCharacter {
        actor: spec.actor.clone(),
        representation: representation.to_string(),
        spec: spec.clone(),
        body,
        wardrobe,
        assembly,
        rig,
        bounds,
    })
}

fn bone_center(bones: &[BoneSpec], name: &str) -> [f32; 3] {
    bones
        .iter()
        .find(|bone| bone.name == name)
        .expect("generator-internal bone lookup")
        .center
}

fn instance_id(actor: &str, part: &str) -> String {
    format!("{actor}-{part}")
}

#[allow(clippy::too_many_arguments)]
fn build_assembly(
    spec: &HumanoidSpec,
    layout: &Layout,
    bones: &[BoneSpec],
    face_specs: &[AttachSpec],
    wardrobe_specs: &[AttachSpec],
    body: &ResolvedAsset,
    wardrobe: &[ResolvedAsset],
    representation: &str,
) -> Assembly {
    let actor = spec.actor.as_str();
    let mut instances: Vec<Instance> = Vec::new();
    for bone in bones {
        let parent_center = match bone.parent {
            Some(parent) => bone_center(bones, parent),
            None => [0.0, 0.0, 0.0],
        };
        let pivot = bone.pivot();
        let pivot_zero = pivot.iter().all(|v| *v == 0.0);
        let rotation = if bone.parent.is_none() && spec.facing_yaw.0 != 0.0 {
            let quat = Quat::from_rotation_y(spec.facing_yaw.0);
            Some([quat.x, quat.y, quat.z, quat.w])
        } else {
            None
        };
        let transform = if rotation.is_none() && pivot_zero {
            None
        } else {
            Some(LocalTransform {
                rotation,
                scale: None,
                pivot: if pivot_zero {
                    None
                } else {
                    Some(meters3(pivot))
                },
            })
        };
        instances.push(Instance {
            id: instance_id(actor, bone.name),
            form: Form::Box,
            size: Some(mesh_extents(find_part(body, bone.name))),
            radius: None,
            position: bone.rest_translation(parent_center),
            parent: bone.parent.map(|parent| instance_id(actor, parent)),
            trajectory: None,
            transform,
            actor: Some(actor.to_string()),
            part: Some(bone.name.to_string()),
            representation: Some(representation.to_string()),
        });
    }
    let attached = |specs: &[AttachSpec], instances: &mut Vec<Instance>| {
        for attach in specs {
            let part = match attach.asset {
                Some(index) => find_part(&wardrobe[index], &attach.asset_part),
                None => find_part(body, &attach.asset_part),
            };
            instances.push(Instance {
                id: instance_id(actor, &attach.instance_part),
                form: Form::Box,
                size: Some(mesh_extents(part)),
                radius: None,
                position: [0.0, 0.0, 0.0],
                parent: None,
                trajectory: None,
                transform: None,
                actor: Some(actor.to_string()),
                part: Some(attach.instance_part.clone()),
                representation: Some(representation.to_string()),
            });
        }
    };
    attached(face_specs, &mut instances);
    attached(wardrobe_specs, &mut instances);
    Assembly {
        version: 1,
        name: format!("{actor}-character"),
        road: Road {
            x_limits: [-6.0, 6.0],
            z_limits: [-6.0, 6.0],
        },
        camera: Camera {
            eye: [0.0, layout.height * 0.9, 4.0],
            eye_end: None,
            target: [0.0, layout.height * 0.55, 0.0],
            target_actor: None,
            fov_deg: 40.0,
            up: None,
            mode: CameraMode::Fixed,
        },
        subject: instance_id(actor, "pelvis"),
        instances,
        rig: None,
        clip: None,
        motion_track: None,
    }
}

fn build_rig(
    spec: &HumanoidSpec,
    bones: &[BoneSpec],
    face_specs: &[AttachSpec],
    wardrobe_specs: &[AttachSpec],
) -> Rig {
    let actor = spec.actor.as_str();
    let mut rig_bones = Vec::new();
    let mut joints = Vec::new();
    for bone in bones {
        let parent_center = match bone.parent {
            Some(parent) => bone_center(bones, parent),
            None => [0.0, 0.0, 0.0],
        };
        rig_bones.push(Bone {
            id: bone.name.into(),
            instance: instance_id(actor, bone.name),
            parent: bone.parent.map(Into::into),
            rest_translation: meters3(bone.rest_translation(parent_center)),
            pivot: meters3(bone.pivot()),
            actor: Some(actor.to_string()),
            part: Some(bone.name.to_string()),
        });
        if let (Some(parent), Some(joint_name), Some(kind)) =
            (bone.parent, bone.joint_name, bone.kind)
        {
            joints.push(Joint {
                id: joint_name.into(),
                parent_bone: parent.into(),
                child_bone: bone.name.into(),
                kind,
            });
        }
    }
    let mut attachments = Vec::new();
    for attach in face_specs.iter().chain(wardrobe_specs.iter()) {
        attachments.push(Attachment::new(
            format!("attach-{}", attach.instance_part),
            attach.bone,
            instance_id(actor, &attach.instance_part),
            meters3(attach.translation),
        ));
    }
    Rig {
        bones: rig_bones,
        joints,
        attachments,
    }
}

fn compute_bounds(
    bones: &[BoneSpec],
    wardrobe_specs: &[AttachSpec],
    body: &ResolvedAsset,
    wardrobe: &[ResolvedAsset],
) -> CharacterBounds {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut extend = |part: &ResolvedPart, extra: [f32; 3]| {
        let (part_min, part_max) = part_aabb(part, extra);
        for axis in 0..3 {
            min[axis] = min[axis].min(part_min[axis]);
            max[axis] = max[axis].max(part_max[axis]);
        }
    };
    for part in &body.parts {
        extend(part, [0.0, 0.0, 0.0]);
    }
    for attach in wardrobe_specs {
        let Some(index) = attach.asset else {
            continue;
        };
        let center = bone_center(bones, attach.bone);
        extend(find_part(&wardrobe[index], &attach.asset_part), center);
    }
    CharacterBounds { min, max }
}
