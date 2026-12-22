//! Four-layer procedural parallax landscape (SAI-185):
//! a seeded 2.5D recipe that moves a camera pan
//! through named layers at fixed depth factors,
//! keeps an anchored subject readable, and maps one
//! flat illustration plate to a declared plane
//! inside a bounded viewing cone — over the
//! portable vector pipeline of SAI-179, read-only.
//!
//! The four layers are `sky` (0.1), `mountains`
//! (0.3), `vegetation` (0.6) and `foreground`
//! (1.2): the factor is the depth modifier. A pan
//! of `+60` design pixels shifts them by `-6`,
//! `-18`, `-36` and `-72` design pixels before any
//! viewport scaling (AC1, exact arithmetic, and
//! reversing the pan recovers the original
//! coordinates). Layer strips are centred on the
//! design canvas; coverage is *strip* coverage of
//! the visible design rect — it says the strip
//! spans the frame, never that painted pixels fill
//! it. Gaps outside the supported crop are
//! reported, not hidden (AC2).
//!
//! The anchored subject (`walker`) rides the
//! vegetation plane: its foot anchor is a point in
//! that layer's local space plus a frame track
//! offset, so pan and frame move it coherently and
//! its identity never changes. The declared
//! occlusion order is sky, mountains, vegetation,
//! subject, foreground, then screen-space labels.
//! Screen labels are positioned by fraction of the
//! visible rect and stay fixed under every pan
//! (AC2). Readability is a reported measurement
//! (anchor inside the visible rect and foreground
//! occlusion share within the declared bound),
//! never an assumed pass.
//!
//! The flat plate (AC3) is one illustration asset
//! mapped to a declared plane with an explicit
//! `scale_px_per_unit` and an allowed viewing
//! cone (yaw/pitch bounds). Projection inside the
//! cone is orthographic foreshortening of that
//! plane; a view outside the cone is refused
//! with its nearest bound. This module never
//! claims unseen sides or volumetric depth from
//! the flat asset: every plate report carries
//! `flat_plane_only` with both claims false.
//! Tilemaps are out of scope and absent.
//!
//! Seeds are per layer. [`ParallaxPlan::reseed_layer`]
//! regenerates exactly one layer and clones the
//! other three generated layers untouched, with a
//! reuse report counting both (AC4). A
//! [`FramingReport`] is returned before any
//! preview: it generates nothing and encodes
//! nothing. Sampling a plan is a pure function
//! of the request, so a selected frame and a
//! reverse seek agree without regenerating the
//! environment (AC4). Camera and authored asset
//! ids are kept: pan limits, layer ids, subject
//! id, label ids and the plate asset id are
//! recipe data, stable across seeds and views.
//!
//! This module is additive over SAI-179/SAI-183:
//! it reuses [`crate::vector::Affine2`],
//! [`crate::vector::CanvasSize`] and
//! [`crate::vector::VectorClock`] read-only and
//! changes no line of `src/vector.rs`.

use crate::film::{ActorId, TimeFraction};
use crate::vector::{Affine2, CanvasSize, Paint, PathCmd, PathDef, VectorClock, VectorRecipe};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

/// Identifier of the parallax recipe schema.
pub const SCHEMA: &str = "saiakera.parallax.v1";
/// Reviewed recipe id under which discovery and MCP
/// publish this landscape (SAI-156/183/184 pattern).
pub const RECIPE_ID: &str = "parallax-landscape";
/// Installed descriptor this recipe binds to.
pub const DESCRIPTOR_ID: &str = "parallax";
/// Stable code: the recipe document does not meet
/// the contract (layers, factors, subject, plate).
pub const INVALID_PARALLAX_RECIPE: &str = "invalid_parallax_recipe";
/// Stable code: a pan is non-finite or outside the
/// declared pan limits; the refusal names the
/// nearest bound (AC1 negative control).
pub const INVALID_PAN: &str = "invalid_pan";
/// Stable code: a plate view lies outside the
/// declared viewing cone; the refusal names the
/// nearest bound and claims no unseen side (AC3).
pub const VIEW_OUTSIDE_CONE: &str = "view_outside_cone";
/// Stable code: a layer reference names no
/// declared parallax layer.
pub const UNKNOWN_LAYER: &str = "unknown_layer";
/// Stable code: a layer, label, subject-track or
/// plate identifier is repeated or missing.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// Stable code: the requested frame is outside
/// the recipe clock.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Stable code: the viewport is empty or over the
/// shared canvas budget.
pub const INVALID_VIEWPORT: &str = "invalid_viewport";
/// Back layer id and its fixed depth factor.
pub const SKY_LAYER: &str = "sky";
/// Back layer id and its fixed depth factor.
pub const SKY_FACTOR: f64 = 0.1;
/// Second layer id and its fixed depth factor.
pub const MOUNTAINS_LAYER: &str = "mountains";
/// Second layer id and its fixed depth factor.
pub const MOUNTAINS_FACTOR: f64 = 0.3;
/// Third layer id and its fixed depth factor;
/// the plane the anchored subject rides.
pub const VEGETATION_LAYER: &str = "vegetation";
/// Third layer id and its fixed depth factor.
pub const VEGETATION_FACTOR: f64 = 0.6;
/// Front layer id and its fixed depth factor.
pub const FOREGROUND_LAYER: &str = "foreground";
/// Front layer id and its fixed depth factor.
pub const FOREGROUND_FACTOR: f64 = 1.2;
/// The four required layers and factors, in
/// declared draw order (AC1). Validation pins
/// every factor to this table.
pub const REQUIRED_LAYERS: [(&str, f64); 4] = [
    (SKY_LAYER, SKY_FACTOR),
    (MOUNTAINS_LAYER, MOUNTAINS_FACTOR),
    (VEGETATION_LAYER, VEGETATION_FACTOR),
    (FOREGROUND_LAYER, FOREGROUND_FACTOR),
];
/// Declared depth claim of every report: four
/// flat layers at fixed factors, no 3D world.
pub const DEPTH_CLAIM: &str = "flat_layers_only";
/// Declared depth claim of the flat plate (AC3):
/// one plane, no unseen sides, no volume.
pub const PLATE_DEPTH_CLAIM: &str = "flat_plane_only";
/// Budget of generated elements in one layer.
pub const MAX_ELEMENTS_PER_LAYER: usize = 256;
/// Budget of screen-space labels in one recipe.
pub const MAX_SCREEN_LABELS: usize = 32;
/// Budget of subject track keys in one recipe.
pub const MAX_SUBJECT_KEYS: usize = 256;
/// Budget of either canvas/viewport dimension.
pub const MAX_CANVAS_PX: u32 = crate::vector::MAX_CANVAS_PX;
/// Budget of frames in one recipe clock (shared).
pub const MAX_FRAMES: u32 = crate::vector::MAX_FRAMES;
/// Installed design canvas in pixels (16:9).
pub const INSTALLED_CANVAS: CanvasSize = CanvasSize {
    width_px: 960,
    height_px: 540,
};
/// Installed anchored subject id (authored asset
/// id, kept across seeds, pans and views).
pub const INSTALLED_SUBJECT_ID: &str = "walker";
/// Installed flat plate asset id (authored asset
/// id, kept across seeds, pans and views).
pub const INSTALLED_PLATE_ASSET: &str = "backdrop-plate";
/// Installed screen label ids.
pub const INSTALLED_LABEL_TITLE: &str = "title";
/// Installed screen label ids.
pub const INSTALLED_LABEL_NOTE: &str = "subject-note";

/// Refusal of a parallax recipe, plan, framing or
/// evaluation operation, with the exact field path
/// and a bounded repair suggestion.
#[derive(Clone, Debug, Serialize)]
pub struct ParallaxError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub field: Option<String>,
    /// Bounded next step the caller may safely take:
    /// the nearest permitted bound or the known ids.
    pub next_action: Option<String>,
}

impl ParallaxError {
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
}

impl fmt::Display for ParallaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{} at {field}: {}", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for ParallaxError {}

fn failure(
    code: &'static str,
    field: impl Into<String>,
    message: impl Into<String>,
    next_action: impl Into<String>,
) -> ParallaxError {
    ParallaxError::at(code, message, field, next_action)
}

fn finite_pair(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

/// One named parallax layer strip in design
/// pixels. The strip is centred on the design
/// canvas at pan zero; its factor is the depth
/// modifier validation pins to [`REQUIRED_LAYERS`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerDef {
    /// Layer id (`sky`, `mountains`, `vegetation`,
    /// `foreground`); authored and kept (AC1).
    pub id: String,
    /// Depth factor: design pixels of shift per
    /// pixel of pan, negated (0.1/0.3/0.6/1.2).
    pub factor: f64,
    /// Strip width in design pixels at factor 1.
    pub width_px: f64,
    /// Strip height in design pixels at factor 1.
    pub height_px: f64,
    /// Occlusion key: layers draw in ascending
    /// order; the subject rides its plane layer.
    pub draw_order: u32,
}

/// Per-layer generation seeds. A change scoped to
/// one seed regenerates only that layer (AC4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerSeeds {
    pub sky: u64,
    pub mountains: u64,
    pub vegetation: u64,
    pub foreground: u64,
}

impl LayerSeeds {
    /// Seed of one required layer, when declared.
    pub fn get(&self, layer_id: &str) -> Option<u64> {
        match layer_id {
            SKY_LAYER => Some(self.sky),
            MOUNTAINS_LAYER => Some(self.mountains),
            VEGETATION_LAYER => Some(self.vegetation),
            FOREGROUND_LAYER => Some(self.foreground),
            _ => None,
        }
    }
    /// Sets one required layer's seed in place.
    pub fn set(&mut self, layer_id: &str, seed: u64) -> bool {
        match layer_id {
            SKY_LAYER => self.sky = seed,
            MOUNTAINS_LAYER => self.mountains = seed,
            VEGETATION_LAYER => self.vegetation = seed,
            FOREGROUND_LAYER => self.foreground = seed,
            _ => return false,
        }
        true
    }
}

/// One key of the anchored subject's frame track:
/// an offset in design pixels from its layer-local
/// anchor, sampled by linear interpolation.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubjectKey {
    /// Clock frame of the key, inside the clock.
    pub frame: u32,
    /// Offset from the subject anchor, design px.
    pub offset_px: [f64; 2],
}

/// The anchored subject: a foot anchor in its
/// plane layer's local space, a size, a bounded
/// frame track, and the largest foreground
/// occlusion share at which it still reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubjectDef {
    /// Subject id (`walker`); authored and kept
    /// across seeds, pans and aspect ratios.
    pub id: String,
    /// Plane layer the anchor rides (`vegetation`
    /// installed): pan shifts the subject with
    /// exactly that layer's factor.
    pub plane_layer_id: String,
    /// Foot anchor in plane-layer local pixels.
    pub anchor_local_px: [f64; 2],
    /// Subject width/height in design pixels;
    /// the anchor is the bottom-centre (feet).
    pub size_px: [f64; 2],
    /// Largest foreground overlap area share of
    /// the subject bbox at which it still reads.
    pub max_occlusion_fraction: f64,
    /// Frame track in strictly increasing order.
    pub track: Vec<SubjectKey>,
}

/// One screen-space label: positioned by fraction
/// of the visible rect, so no pan or frame ever
/// moves it (AC2). `size_px` is its declared box
/// in design pixels, carried for the compositor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenLabelDef {
    /// Label id (`title`, ...); unique and kept.
    pub id: String,
    /// Label text (bounded, never program text).
    pub text: String,
    /// Position as `[fx, fy]` fractions of the
    /// visible rect, each in `[0, 1]`.
    pub position_fraction: [f64; 2],
    /// Declared label box in design pixels.
    pub size_px: [f64; 2],
}

/// A viewing direction for the flat plate, in
/// degrees: yaw about the vertical axis and pitch
/// about the horizontal axis, relative to the
/// plate's front. Zero is face-on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlateView {
    pub yaw_deg: f64,
    pub pitch_deg: f64,
}

/// The flat illustration plate (AC3): one asset
/// mapped to a declared plane inside one layer,
/// at an explicit scale, inside an allowed cone.
/// The plane carries no back side and no volume.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlatPlateDef {
    /// Illustration asset id (`backdrop-plate`);
    /// authored and kept. Flat only: no unseen
    /// sides or volumetric depth are claimed.
    pub asset_id: String,
    /// Layer the plane is declared in.
    pub layer_id: String,
    /// Plane centre in that layer's local pixels.
    pub center_local_px: [f64; 2],
    /// Explicit scale: design pixels per
    /// illustration unit along both plane axes.
    pub scale_px_per_unit: f64,
    /// Largest permitted |yaw| in degrees, in
    /// `(0, 90)`; views beyond it are refused.
    pub allowed_yaw_deg: f64,
    /// Largest permitted |pitch| in degrees, in
    /// `(0, 90)`; views beyond it are refused.
    pub allowed_pitch_deg: f64,
}

/// The typed parallax landscape recipe document:
/// canvas and shared clock, the supported crop,
/// pan limits, the four layers with per-layer
/// seeds, the anchored subject, screen labels
/// and the flat plate declaration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParallaxRecipe {
    /// Schema identifier; must equal [`SCHEMA`].
    pub schema: String,
    /// Recipe identifier (stable across revisions).
    pub id: String,
    /// Recipe version. Recipes are immutable values
    /// and validation is pure, so a rejected
    /// revision never mutates the previous one.
    pub version: u32,
    /// Design canvas; design pixels are canvas
    /// pixels at scale 1 (before viewport scaling).
    pub canvas: CanvasSize,
    /// Shared film clock at the output rate.
    pub clock: VectorClock,
    /// Semantics kept for parity callers: the
    /// anchored subject is a performer. Its id
    /// travels as [`SubjectDef::id`]; this field
    /// must hold that same authored subject id.
    pub subject_actor_id: ActorId,
    /// Largest visible design width the crop
    /// supports (960 installed, the 16:9 design
    /// width). Wider viewports are not refused:
    /// their strip gaps are reported (AC2).
    pub supported_visible_width_px: f64,
    /// Smallest permitted pan per axis, design px.
    pub pan_min_px: [f64; 2],
    /// Largest permitted pan per axis, design px.
    /// Pan zero must lie inside both bounds.
    pub pan_max_px: [f64; 2],
    /// The four declared layers, in draw order.
    pub layers: Vec<LayerDef>,
    /// Per-layer generation seeds (AC4).
    pub seeds: LayerSeeds,
    pub subject: SubjectDef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screen_labels: Vec<ScreenLabelDef>,
    pub flat_plate: FlatPlateDef,
}

fn required_factor(layer_id: &str) -> Option<f64> {
    REQUIRED_LAYERS
        .iter()
        .find(|(id, _)| *id == layer_id)
        .map(|(_, factor)| *factor)
}

/// Collects every attributable refusal of a
/// recipe in field order. An empty vec means the
/// recipe validates.
fn collect_failures(recipe: &ParallaxRecipe) -> Vec<ParallaxError> {
    let mut failures: Vec<ParallaxError> = Vec::new();
    let push = |failures: &mut Vec<ParallaxError>, error: ParallaxError| failures.push(error);
    if recipe.schema != SCHEMA {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "schema",
                format!("schema '{}' is not '{SCHEMA}'", recipe.schema),
                format!("set schema to '{SCHEMA}'"),
            ),
        );
    }
    if recipe.canvas.width_px == 0
        || recipe.canvas.height_px == 0
        || recipe.canvas.width_px > MAX_CANVAS_PX
        || recipe.canvas.height_px > MAX_CANVAS_PX
    {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "canvas",
                format!(
                    "canvas {}x{} is empty or over the {MAX_CANVAS_PX}px budget",
                    recipe.canvas.width_px, recipe.canvas.height_px
                ),
                "set canvas to positive pixels within the budget",
            ),
        );
    }
    let rate: crate::film::FrameRate = recipe.clock.frame_rate;
    if rate.numerator == 0 || rate.denominator == 0 {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "clock.frame_rate",
                format!(
                    "frame rate {}/{} is not positive",
                    rate.numerator, rate.denominator
                ),
                "declare a positive shared film frame rate",
            ),
        );
    }
    if recipe.clock.frames == 0 || recipe.clock.frames > MAX_FRAMES {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "clock.frames",
                format!(
                    "clock declares {} frames, budget is 1..={MAX_FRAMES}",
                    recipe.clock.frames
                ),
                "declare a positive frame count within the budget",
            ),
        );
    }
    if !recipe.supported_visible_width_px.is_finite()
        || recipe.supported_visible_width_px <= 0.0
        || recipe.supported_visible_width_px > f64::from(MAX_CANVAS_PX)
    {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "supported_visible_width_px",
                format!(
                    "supported visible width {} is not in (0, {MAX_CANVAS_PX}]",
                    recipe.supported_visible_width_px
                ),
                "declare the supported crop width in positive design pixels",
            ),
        );
    }
    for axis in 0..2 {
        let (lo, hi) = (recipe.pan_min_px[axis], recipe.pan_max_px[axis]);
        if !lo.is_finite() || !hi.is_finite() || !(lo < 0.0 && 0.0 < hi) {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("pan_min_px/pan_max_px[{axis}]"),
                    format!("pan limits [{lo}, {hi}] must be finite and bracket zero"),
                    "declare pan_min_px < 0 < pan_max_px per axis in design pixels",
                ),
            );
        }
    }
    // Layers: exactly the four required ids with
    // their pinned factors, in draw order (AC1).
    if recipe.layers.len() != REQUIRED_LAYERS.len() {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "layers",
                format!(
                    "recipe declares {} layers; exactly the four named layers are required (sky, mountains, vegetation, foreground)",
                    recipe.layers.len()
                ),
                "declare sky (0.1), mountains (0.3), vegetation (0.6) and foreground (1.2)",
            ),
        );
    }
    let mut seen_layers: BTreeSet<&str> = BTreeSet::new();
    for (i, layer) in recipe.layers.iter().enumerate() {
        if !seen_layers.insert(layer.id.as_str()) {
            push(
                &mut failures,
                failure(
                    DUPLICATE_ID,
                    format!("layers[{i}].id"),
                    format!("layer id '{}' is repeated", layer.id),
                    "keep one strip per layer id; ids are authored and kept",
                ),
            );
            continue;
        }
        match required_factor(&layer.id) {
            None => push(
                &mut failures,
                failure(
                    UNKNOWN_LAYER,
                    format!("layers[{i}].id"),
                    format!("layer '{}' is not a declared parallax layer", layer.id),
                    "name one of sky, mountains, vegetation, foreground",
                ),
            ),
            Some(expected) => {
                if !layer.factor.is_finite() || (layer.factor - expected).abs() > 1e-9 {
                    push(
                        &mut failures,
                        failure(
                            INVALID_PARALLAX_RECIPE,
                            format!("layers[{i}].factor"),
                            format!(
                                "layer '{}' factor {} is not its declared depth factor {expected}",
                                layer.id, layer.factor
                            ),
                            format!("set layer '{}' factor to {expected}", layer.id),
                        ),
                    );
                }
            }
        }
        if !layer.width_px.is_finite()
            || !layer.height_px.is_finite()
            || layer.width_px <= 0.0
            || layer.height_px <= 0.0
            || layer.width_px > f64::from(MAX_CANVAS_PX)
            || layer.height_px > f64::from(MAX_CANVAS_PX)
        {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("layers[{i}]"),
                    format!(
                        "layer '{}' strip {}x{} px is not positive within the {MAX_CANVAS_PX}px budget",
                        layer.id, layer.width_px, layer.height_px
                    ),
                    "size every strip in positive finite design pixels",
                ),
            );
        }
    }
    let mut by_order: Vec<&LayerDef> = recipe.layers.iter().collect();
    by_order.sort_by_key(|layer| layer.draw_order);
    let order_ids: Vec<&str> = by_order.iter().map(|layer| layer.id.as_str()).collect();
    let expected_order: Vec<&str> = REQUIRED_LAYERS.iter().map(|(id, _)| *id).collect();
    if recipe.layers.len() == REQUIRED_LAYERS.len() && order_ids != expected_order {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "layers",
                format!(
                    "draw order {order_ids:?} is not the declared occlusion order {expected_order:?}"
                ),
                "order the strips sky < mountains < vegetation < foreground by draw_order",
            ),
        );
    }
    if by_order
        .windows(2)
        .any(|pair| pair[0].draw_order == pair[1].draw_order)
    {
        push(
            &mut failures,
            failure(
                DUPLICATE_ID,
                "layers",
                "two layers share a draw_order; occlusion order would be ambiguous",
                "give every layer a distinct draw_order",
            ),
        );
    }
    // Subject (AC2): plane, anchor, size, track.
    let subject = &recipe.subject;
    let actor_text: &String = recipe.subject_actor_id.as_ref();
    if subject.id.is_empty() || subject.id != *actor_text {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "subject.id",
                format!(
                    "subject id '{}' must equal the authored subject_actor_id '{}' (kept across shots)",
                    subject.id, recipe.subject_actor_id
                ),
                format!(
                    "name the subject '{}' in both places; asset ids never change with seed or pan",
                    recipe.subject_actor_id
                ),
            ),
        );
    }
    let plane = recipe
        .layers
        .iter()
        .find(|l| l.id == subject.plane_layer_id);
    match plane {
        None => push(
            &mut failures,
            failure(
                UNKNOWN_LAYER,
                "subject.plane_layer_id",
                format!(
                    "subject rides unknown plane layer '{}'",
                    subject.plane_layer_id
                ),
                "ride one declared layer (vegetation installed)",
            ),
        ),
        Some(plane) => {
            let a = subject.anchor_local_px;
            if !finite_pair(a)
                || a[0] < 0.0
                || a[1] < 0.0
                || a[0] > plane.width_px
                || a[1] > plane.height_px
            {
                push(
                    &mut failures,
                    failure(
                        INVALID_PARALLAX_RECIPE,
                        "subject.anchor_local_px",
                        format!(
                            "subject anchor {a:?} is not finite inside plane layer '{}' ({}x{} px)",
                            plane.id, plane.width_px, plane.height_px
                        ),
                        "place the foot anchor inside the plane strip in local pixels",
                    ),
                );
            }
        }
    }
    if !finite_pair(subject.size_px)
        || subject.size_px[0] <= 0.0
        || subject.size_px[1] <= 0.0
        || subject.size_px[0] > f64::from(MAX_CANVAS_PX)
        || subject.size_px[1] > f64::from(MAX_CANVAS_PX)
    {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "subject.size_px",
                format!(
                    "subject size {:?} is not positive and finite",
                    subject.size_px
                ),
                "declare a positive finite subject size in design pixels",
            ),
        );
    }
    if !subject.max_occlusion_fraction.is_finite()
        || !(0.0..=1.0).contains(&subject.max_occlusion_fraction)
    {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "subject.max_occlusion_fraction",
                format!(
                    "readability bound {} is outside [0, 1]",
                    subject.max_occlusion_fraction
                ),
                "declare the foreground occlusion bound within [0, 1]",
            ),
        );
    }
    if subject.track.is_empty() || subject.track.len() > MAX_SUBJECT_KEYS {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "subject.track",
                format!(
                    "subject track declares {} keys, budget is 1..={MAX_SUBJECT_KEYS}",
                    subject.track.len()
                ),
                "key the subject track within the declared budget",
            ),
        );
    }
    let mut previous_frame: Option<u32> = None;
    for (i, key) in subject.track.iter().enumerate() {
        if !finite_pair(key.offset_px) {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("subject.track[{i}].offset_px"),
                    "subject track offset is not finite",
                    "set finite design-pixel offsets for every key",
                ),
            );
        }
        if recipe.clock.frames > 0 && key.frame >= recipe.clock.frames {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("subject.track[{i}].frame"),
                    format!(
                        "subject key frame {} is outside the {}-frame clock",
                        key.frame, recipe.clock.frames
                    ),
                    "key the track inside the recipe clock",
                ),
            );
        }
        if previous_frame.is_some_and(|prev| key.frame <= prev) {
            push(
                &mut failures,
                failure(
                    DUPLICATE_ID,
                    format!("subject.track[{i}].frame"),
                    "subject track frames must strictly increase",
                    "key each frame once, in increasing order",
                ),
            );
        }
        previous_frame = Some(key.frame);
    }
    // Screen labels (AC2): unique ids, bounded text.
    if recipe.screen_labels.len() > MAX_SCREEN_LABELS {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "screen_labels",
                format!(
                    "recipe declares {} screen labels, budget is {MAX_SCREEN_LABELS}",
                    recipe.screen_labels.len()
                ),
                "stay within the declared label budget",
            ),
        );
    }
    let mut seen_labels: BTreeSet<&str> = BTreeSet::new();
    for (i, label) in recipe.screen_labels.iter().enumerate() {
        if !seen_labels.insert(label.id.as_str()) {
            push(
                &mut failures,
                failure(
                    DUPLICATE_ID,
                    format!("screen_labels[{i}].id"),
                    format!("label id '{}' is repeated", label.id),
                    "keep one screen label per id",
                ),
            );
        }
        if label.text.is_empty() || label.text.chars().count() > 64 {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("screen_labels[{i}].text"),
                    "label text must hold 1..=64 characters",
                    "declare short bounded label text",
                ),
            );
        }
        let f = label.position_fraction;
        if !finite_pair(f) || !(0.0..=1.0).contains(&f[0]) || !(0.0..=1.0).contains(&f[1]) {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("screen_labels[{i}].position_fraction"),
                    format!(
                        "label '{}' fraction {f:?} is not finite inside [0, 1]",
                        label.id
                    ),
                    "position screen labels by fractions of the visible rect",
                ),
            );
        }
        if !finite_pair(label.size_px) || label.size_px[0] <= 0.0 || label.size_px[1] <= 0.0 {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("screen_labels[{i}].size_px"),
                    format!(
                        "label '{}' size {:?} is not positive and finite",
                        label.id, label.size_px
                    ),
                    "declare a positive finite label box in design pixels",
                ),
            );
        }
    }
    // Flat plate (AC3): declared plane, explicit
    // scale, a cone strictly inside the front
    // hemisphere — never a back side or a volume.
    let plate = &recipe.flat_plate;
    if plate.asset_id.is_empty() {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "flat_plate.asset_id",
                "flat plate asset id is empty",
                "name the authored flat illustration asset; its id is kept",
            ),
        );
    }
    match recipe.layers.iter().find(|l| l.id == plate.layer_id) {
        None => push(
            &mut failures,
            failure(
                UNKNOWN_LAYER,
                "flat_plate.layer_id",
                format!(
                    "flat plate is declared in unknown layer '{}'",
                    plate.layer_id
                ),
                "declare the plate plane in one declared layer",
            ),
        ),
        Some(layer) => {
            let c = plate.center_local_px;
            if !finite_pair(c)
                || c[0] < 0.0
                || c[1] < 0.0
                || c[0] > layer.width_px
                || c[1] > layer.height_px
            {
                push(
                    &mut failures,
                    failure(
                        INVALID_PARALLAX_RECIPE,
                        "flat_plate.center_local_px",
                        format!(
                            "plate centre {c:?} is not finite inside layer '{}' ({}x{} px)",
                            layer.id, layer.width_px, layer.height_px
                        ),
                        "place the plate centre inside its declared layer in local pixels",
                    ),
                );
            }
        }
    }
    if !plate.scale_px_per_unit.is_finite()
        || plate.scale_px_per_unit <= 0.0
        || plate.scale_px_per_unit > 1000.0
    {
        push(
            &mut failures,
            failure(
                INVALID_PARALLAX_RECIPE,
                "flat_plate.scale_px_per_unit",
                format!(
                    "plate scale {} px/unit is not in (0, 1000]",
                    plate.scale_px_per_unit
                ),
                "declare the explicit plane scale in positive finite px per unit",
            ),
        );
    }
    for (name, bound) in [
        ("allowed_yaw_deg", plate.allowed_yaw_deg),
        ("allowed_pitch_deg", plate.allowed_pitch_deg),
    ] {
        if !bound.is_finite() || bound <= 0.0 || bound >= 90.0 {
            push(
                &mut failures,
                failure(
                    INVALID_PARALLAX_RECIPE,
                    format!("flat_plate.{name}"),
                    format!(
                        "plate cone bound {name}={bound} is not in (0, 90): a flat asset declares no side or edge-on view"
                    ),
                    " bound the cone inside the front hemisphere, in (0, 90) degrees".trim_start(),
                ),
            );
        }
    }
    failures
}

impl ParallaxRecipe {
    /// Validates the recipe, returning the first
    /// refusal with its stable code, exact field
    /// and bounded repair. Pure: a rejected recipe
    /// never mutates a previously accepted one.
    pub fn validate(&self) -> Result<(), ParallaxError> {
        match collect_failures(self).into_iter().next() {
            None => Ok(()),
            Some(error) => Err(error),
        }
    }

    /// Declared layer by id, when present.
    pub fn layer(&self, layer_id: &str) -> Option<&LayerDef> {
        self.layers.iter().find(|layer| layer.id == layer_id)
    }

    /// Seed of one declared layer.
    pub fn seed_for(&self, layer_id: &str) -> Option<u64> {
        if self.layer(layer_id).is_some() {
            self.seeds.get(layer_id)
        } else {
            None
        }
    }

    /// Returns the recipe with exactly one
    /// layer's seed replaced (version bumped, this
    /// recipe untouched) — the scoped change of
    /// AC4. Unknown layers refuse by name.
    pub fn with_layer_seed(&self, layer_id: &str, seed: u64) -> Result<Self, ParallaxError> {
        if self.layer(layer_id).is_none() || self.seeds.get(layer_id).is_none() {
            return Err(failure(
                UNKNOWN_LAYER,
                "layer_id",
                format!("no declared parallax layer named '{layer_id}'"),
                format!(
                    "reseed one declared layer ({})",
                    REQUIRED_LAYERS
                        .iter()
                        .map(|(id, _)| *id)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        let mut revised = self.clone();
        revised.version += 1;
        revised.seeds.set(layer_id, seed);
        Ok(revised)
    }

    /// The vegetation-scoped seed change of AC4:
    /// only `seeds.vegetation` moves; sky,
    /// mountains and foreground seeds (and every
    /// authored id) are reused bit-for-bit.
    pub fn with_vegetation_seed(&self, seed: u64) -> Self {
        let mut revised = self.clone();
        revised.version += 1;
        revised.seeds.vegetation = seed;
        revised
    }

    /// Design width in pixels (canvas at scale 1).
    pub fn design_width_px(&self) -> f64 {
        f64::from(self.canvas.width_px)
    }
    /// Design height in pixels (canvas at scale 1).
    pub fn design_height_px(&self) -> f64 {
        f64::from(self.canvas.height_px)
    }
    /// Strip origin in design pixels at pan zero:
    /// every strip is centred on the design canvas.
    pub fn layer_origin(&self, layer: &LayerDef) -> [f64; 2] {
        [
            (self.design_width_px() - layer.width_px) / 2.0,
            (self.design_height_px() - layer.height_px) / 2.0,
        ]
    }
}

/// Revision fingerprint of a recipe document
/// (Blake3 of its canonical JSON), the same
/// discipline as SAI-183/184.
pub fn descriptor_revision(recipe: &ParallaxRecipe) -> String {
    let canonical = serde_json::to_string(recipe).unwrap_or_default();
    blake3::hash(canonical.as_bytes()).to_hex().to_string()
}

/// One generated element of a layer: a stable id,
/// a kind, its anchor in layer-local pixels (the
/// base centre for trees/rocks, the centre for
/// sun/clouds, the ridge point for mountains)
/// and its declared size in design pixels.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerElement {
    pub id: String,
    pub kind: String,
    pub anchor_local_px: [f64; 2],
    pub size_px: [f64; 2],
}

/// One generated layer: its seed, its elements
/// in generation order, and the fingerprint of
/// exactly that generated content (AC4 reuse is
/// proven by comparing fingerprints).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GeneratedLayer {
    pub layer_id: String,
    pub seed: u64,
    pub elements: Vec<LayerElement>,
    pub fingerprint: String,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rand01(state: &mut u64) -> f64 {
    (splitmix64(state) >> 11) as f64 / (1u64 << 53) as f64
}

fn jitter(state: &mut u64, amplitude: f64) -> f64 {
    (rand01(state) * 2.0 - 1.0) * amplitude
}

const LAYER_TAGS: [(&str, u64); 4] = [
    (SKY_LAYER, 0x5A17_0001),
    (MOUNTAINS_LAYER, 0x5A17_0002),
    (VEGETATION_LAYER, 0x5A17_0003),
    (FOREGROUND_LAYER, 0x5A17_0004),
];

/// Ground fractions of the strip height where
/// vegetation bases and foreground rocks sit,
/// matching the installed subject foot line.
const VEGETATION_GROUND_FRACTION: f64 = 0.8365;
const FOREGROUND_BASE_FRACTION: f64 = 0.847;

fn generate_layer(layer: &LayerDef, seed: u64) -> GeneratedLayer {
    let tag = LAYER_TAGS
        .iter()
        .find(|(id, _)| *id == layer.id)
        .map(|(_, tag)| *tag)
        .unwrap_or(0);
    let mut state = seed ^ tag;
    let (w, h) = (layer.width_px, layer.height_px);
    let mut elements: Vec<LayerElement> = Vec::new();
    let push = |elements: &mut Vec<LayerElement>,
                id: String,
                kind: &str,
                anchor: [f64; 2],
                size: [f64; 2]| {
        elements.push(LayerElement {
            id,
            kind: kind.to_string(),
            anchor_local_px: anchor,
            size_px: size,
        });
    };
    match layer.id.as_str() {
        SKY_LAYER => {
            push(
                &mut elements,
                "sky-sun".to_string(),
                "sun",
                [
                    0.68 * w + jitter(&mut state, 40.0),
                    0.24 * h + jitter(&mut state, 20.0),
                ],
                [56.0, 56.0],
            );
            for i in 0..3usize {
                push(
                    &mut elements,
                    format!("sky-cloud-{i:02}"),
                    "cloud",
                    [
                        (0.16 + 0.26 * i as f64) * w + jitter(&mut state, 50.0),
                        (0.15 + 0.06 * (i % 2) as f64) * h + jitter(&mut state, 16.0),
                    ],
                    [120.0 + 30.0 * i as f64, 28.0],
                );
            }
        }
        MOUNTAINS_LAYER => {
            let n = ((w / 90.0) as usize).clamp(5, 64);
            for i in 0..n {
                let x = if n == 1 {
                    w / 2.0
                } else {
                    i as f64 * w / (n - 1) as f64
                };
                let edge = i == 0 || i + 1 == n;
                let y = if edge {
                    0.66 * h + jitter(&mut state, 0.02 * h)
                } else {
                    0.57 * h + jitter(&mut state, 0.10 * h)
                };
                push(
                    &mut elements,
                    format!("mountains-ridge-{i:02}"),
                    "ridge_point",
                    [x, y],
                    [w / (n.max(2) - 1) as f64, 0.34 * h],
                );
            }
        }
        VEGETATION_LAYER => {
            let n = ((w / 110.0) as usize).clamp(3, 64);
            let spacing = (w - 80.0) / n as f64;
            let base_y = VEGETATION_GROUND_FRACTION * h;
            for i in 0..n {
                let x = 40.0 + (i as f64 + 0.5) * spacing + jitter(&mut state, spacing * 0.28);
                let height = 90.0 + rand01(&mut state) * 75.0;
                let canopy_w = 48.0 + rand01(&mut state) * 36.0;
                push(
                    &mut elements,
                    format!("vegetation-tree-{i:02}"),
                    "tree",
                    [x, base_y],
                    [canopy_w, height],
                );
            }
        }
        FOREGROUND_LAYER => {
            let n = ((w / 150.0) as usize).clamp(3, 64);
            let spacing = (w - 80.0) / n as f64;
            let base_y = FOREGROUND_BASE_FRACTION * h;
            for i in 0..n {
                let x = 40.0 + (i as f64 + 0.5) * spacing + jitter(&mut state, spacing * 0.28);
                let rock_w = 64.0 + rand01(&mut state) * 72.0;
                let rock_h = 30.0 + rand01(&mut state) * 26.0;
                push(
                    &mut elements,
                    format!("foreground-rock-{i:02}"),
                    "rock",
                    [x, base_y],
                    [rock_w, rock_h],
                );
            }
        }
        _ => {}
    }
    debug_assert!(elements.len() <= MAX_ELEMENTS_PER_LAYER);
    let fingerprint_input = serde_json::json!({
        "layer_id": layer.id,
        "seed": seed,
        "elements": elements,
    });
    let fingerprint = blake3::hash(fingerprint_input.to_string().as_bytes())
        .to_hex()
        .to_string();
    GeneratedLayer {
        layer_id: layer.id.clone(),
        seed,
        elements,
        fingerprint,
    }
}

/// Account of one scoped reseed (AC4): exactly
/// the reseeded layer is regenerated; every
/// other layer's generated content is reused.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReuseReport {
    pub layer_id: String,
    pub new_seed: u64,
    /// Layers regenerated by this call: exactly one.
    pub regenerated_layers: Vec<String>,
    /// Layers cloned untouched from the old plan.
    pub reused_layers: Vec<String>,
    pub elements_regenerated: usize,
    pub elements_reused: usize,
    /// Layer generations performed by this call.
    pub generations: u32,
    pub old_fingerprint: String,
    pub new_fingerprint: String,
}

/// One evaluation request: a clock frame (subject
/// track), a pan in design pixels, a viewport in
/// render pixels, and a plate viewing direction.
/// All displacements are computed in design
/// pixels first; the viewport only scales.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvaluationRequest {
    pub frame: u32,
    pub pan_px: [f64; 2],
    pub viewport: CanvasSize,
    #[serde(default, skip_serializing_if = "is_face_on")]
    pub plate_view: PlateView,
}

fn is_face_on(view: &PlateView) -> bool {
    view.yaw_deg == 0.0 && view.pitch_deg == 0.0
}

impl Default for EvaluationRequest {
    /// First-check defaults: frame 0, no pan, the
    /// installed 16:9 viewport, face-on plate.
    fn default() -> Self {
        Self {
            frame: 0,
            pan_px: [0.0, 0.0],
            viewport: INSTALLED_CANVAS,
            plate_view: PlateView::default(),
        }
    }
}

impl EvaluationRequest {
    /// Request at one frame and pan on the
    /// installed viewport, face-on plate.
    pub fn new(frame: u32, pan_px: [f64; 2]) -> Self {
        Self {
            frame,
            pan_px,
            ..Default::default()
        }
    }
    /// Builder: set the viewport (render pixels).
    pub fn with_viewport(mut self, viewport: CanvasSize) -> Self {
        self.viewport = viewport;
        self
    }
    /// Builder: set the plate viewing direction.
    pub fn with_plate_view(mut self, plate_view: PlateView) -> Self {
        self.plate_view = plate_view;
        self
    }
}

/// Work counters of one evaluation or framing
/// call, declared exactly: sampling a plan
/// regenerates nothing and encodes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParallaxCounters {
    pub layers: usize,
    pub elements: usize,
    /// Pure samples read by this call: one.
    pub samples_read: u32,
    /// Layers generated by this call: zero when
    /// sampling or framing an existing plan.
    pub layers_generated: u32,
    /// Cumulative layer generations of the plan
    /// (4 after [`plan`], +1 per scoped reseed).
    pub environment_generations: u32,
    /// Encoded images: always zero.
    pub encodings: u32,
}

/// One generated element projected to design
/// pixels at the requested pan (before any
/// viewport scaling, AC1).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ElementSample {
    pub element_id: String,
    pub kind: String,
    pub anchor_local_px: [f64; 2],
    pub anchor_design_px: [f64; 2],
    pub size_px: [f64; 2],
}

/// One layer at the requested pan: its exact
/// shift (`-factor * pan`), its design interval,
/// its strip gaps against the visible rect, and
/// its projected elements.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerSample {
    pub layer_id: String,
    pub factor: f64,
    pub draw_order: u32,
    pub shift_px: [f64; 2],
    /// Strip interval `[min, max]` in design px.
    pub interval_design_px: [[f64; 2]; 2],
    /// True when no strip gap meets the visible rect.
    pub covers_viewport: bool,
    pub gap_left_px: f64,
    pub gap_right_px: f64,
    pub gap_top_px: f64,
    pub gap_bottom_px: f64,
    pub fingerprint: String,
    pub elements: Vec<ElementSample>,
}

/// The anchored subject at the requested frame
/// and pan, with its measured readability.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SubjectSample {
    pub subject_id: String,
    pub plane_layer_id: String,
    /// Foot anchor in plane-layer local pixels.
    pub anchor_local_px: [f64; 2],
    /// Frame-track offset at this frame, design px.
    pub frame_offset_px: [f64; 2],
    /// Projected foot anchor in design pixels.
    pub position_design_px: [f64; 2],
    /// Projected anchor in viewport pixels:
    /// `(design - visible_min) * viewport_scale`.
    pub position_viewport_px: [f64; 2],
    /// Subject bbox `[min, max]` in design pixels.
    pub bbox_design_px: [[f64; 2]; 2],
    /// Foot anchor inside the visible design rect.
    pub inside_visible: bool,
    /// Foreground overlap area share of the bbox.
    pub foreground_occlusion_fraction: f64,
    /// Vegetation overlap area share of the bbox.
    pub vegetation_occlusion_fraction: f64,
    /// Anchor inside and foreground share within
    /// the declared readability bound.
    pub readable: bool,
}

/// One screen-space label projected for this
/// viewport. Its design position depends only on
/// its fraction and the visible rect — never on
/// pan or frame (AC2).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LabelSample {
    pub label_id: String,
    pub text: String,
    pub position_fraction: [f64; 2],
    pub position_design_px: [f64; 2],
}

/// The flat plate as evaluated: declared scale
/// and cone, the accepted view, and the honest
/// claim fields — always [`PLATE_DEPTH_CLAIM`]
/// with both volumetric claims false (AC3).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlateSample {
    pub asset_id: String,
    pub layer_id: String,
    pub scale_px_per_unit: f64,
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub allowed_yaw_deg: f64,
    pub allowed_pitch_deg: f64,
    pub depth_claim: String,
    pub unseen_sides_claimed: bool,
    pub volumetric_depth_claimed: bool,
}

/// Bounded result of one evaluation: four layer
/// samples in draw order, the anchored subject,
/// fixed screen labels, the plate declaration,
/// the occlusion order and exact counters. No
/// image bytes travel; a consumer that wants
/// pixels hands this to [`to_vector_recipe`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ParallaxReport {
    pub schema: String,
    pub recipe_id: String,
    pub version: u32,
    pub frame: u32,
    pub time: TimeFraction,
    pub pan_px: [f64; 2],
    pub viewport: CanvasSize,
    /// Height-anchored viewport scaling:
    /// `viewport_height / design_height`.
    pub viewport_scale: f64,
    /// Visible design rect `[min, max]`, centred
    /// on the design canvas.
    pub visible_design_rect: [[f64; 2]; 2],
    pub layers: Vec<LayerSample>,
    pub subject: SubjectSample,
    pub screen_labels: Vec<LabelSample>,
    pub plate: PlateSample,
    /// Declared occlusion order (back to front):
    /// layers, the subject after its plane layer,
    /// then screen labels as `label:<id>`.
    pub occlusion_order: Vec<String>,
    pub depth_claim: String,
    pub counters: ParallaxCounters,
}

/// One layer row of a [`FramingReport`]: lean
/// coverage facts only — no element anchors, so
/// the framing answer stays bounded (AC4).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerFraming {
    pub layer_id: String,
    pub factor: f64,
    pub shift_px: [f64; 2],
    pub covers_viewport: bool,
    pub gap_left_px: f64,
    pub gap_right_px: f64,
    pub gap_top_px: f64,
    pub gap_bottom_px: f64,
    pub element_count: usize,
    pub fingerprint: String,
}

/// One strip gap outside the supported crop, in
/// design pixels (AC2): reported, never hidden.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GapEntry {
    pub layer_id: String,
    pub side: String,
    pub gap_px: f64,
}

/// Bounded framing verdict returned before any
/// preview (AC4): per-layer coverage at this pan
/// and viewport, gaps outside the supported
/// crop, the subject's measured readability, the
/// occlusion order and counters proving that
/// framing generated and encoded nothing.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FramingReport {
    pub schema: String,
    pub recipe_id: String,
    pub revision: String,
    pub pan_px: [f64; 2],
    pub viewport: CanvasSize,
    pub viewport_scale: f64,
    pub visible_design_rect: [[f64; 2]; 2],
    pub supported_visible_width_px: f64,
    /// Visible design width beyond the supported
    /// crop (the part of the frame no strip was
    /// sized to cover).
    pub outside_supported_crop: bool,
    pub layers: Vec<LayerFraming>,
    pub gaps_outside_supported_crop: Vec<GapEntry>,
    pub subject_id: String,
    pub subject_position_design_px: [f64; 2],
    pub subject_inside_visible: bool,
    pub subject_readable: bool,
    pub subject_foreground_occlusion_fraction: f64,
    pub occlusion_order: Vec<String>,
    pub depth_claim: String,
    pub counters: ParallaxCounters,
}

/// Result of projecting one flat-plate point
/// (AC3): the design-pixel point after the
/// declared scale and cone foreshortening, with
/// the honest flat claim fields.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlateProjection {
    pub asset_id: String,
    pub point_units: [f64; 2],
    pub point_design_px: [f64; 2],
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub depth_claim: String,
    pub unseen_sides_claimed: bool,
    pub volumetric_depth_claimed: bool,
}

/// A validated, generated landscape: the recipe
/// plus one generated layer per declared strip.
/// Planning generates each layer once; sampling
/// and framing are pure reads that generate
/// nothing (AC4).
#[derive(Clone, Debug)]
pub struct ParallaxPlan {
    recipe: ParallaxRecipe,
    layers: Vec<GeneratedLayer>,
    generation_count: u32,
}

/// Plans a recipe: validation, then one seeded
/// generation per layer (four generations).
pub fn plan(recipe: &ParallaxRecipe) -> Result<ParallaxPlan, ParallaxError> {
    recipe.validate()?;
    let mut ordered: Vec<&LayerDef> = recipe.layers.iter().collect();
    ordered.sort_by_key(|layer| layer.draw_order);
    let layers = ordered
        .iter()
        .map(|layer| {
            generate_layer(
                layer,
                recipe
                    .seed_for(&layer.id)
                    .expect("validated layer has a seed"),
            )
        })
        .collect();
    Ok(ParallaxPlan {
        recipe: recipe.clone(),
        layers,
        generation_count: REQUIRED_LAYERS.len() as u32,
    })
}

fn check_pan(recipe: &ParallaxRecipe, pan_px: [f64; 2]) -> Result<(), ParallaxError> {
    for (axis, &value) in pan_px.iter().enumerate() {
        let (lo, hi) = (recipe.pan_min_px[axis], recipe.pan_max_px[axis]);
        let name = if axis == 0 { "pan_x_px" } else { "pan_y_px" };
        if !value.is_finite() || value < lo || value > hi {
            let clamped = if value.is_finite() {
                value.clamp(lo, hi)
            } else if value > 0.0 {
                hi
            } else {
                lo
            };
            return Err(failure(
                INVALID_PAN,
                name,
                format!("pan {name}={value} is outside the declared limits [{lo}, {hi}] design px"),
                format!(
                    "clamp {name} to {clamped} (nearest bound in [{lo}, {hi}]); layer shifts stay -factor * pan"
                ),
            ));
        }
    }
    Ok(())
}

fn check_viewport(viewport: CanvasSize) -> Result<(), ParallaxError> {
    if viewport.width_px == 0
        || viewport.height_px == 0
        || viewport.width_px > MAX_CANVAS_PX
        || viewport.height_px > MAX_CANVAS_PX
    {
        return Err(failure(
            INVALID_VIEWPORT,
            "viewport",
            format!(
                "viewport {}x{} is empty or over the {MAX_CANVAS_PX}px budget",
                viewport.width_px, viewport.height_px
            ),
            format!("declare a viewport within 1..={MAX_CANVAS_PX} px per side"),
        ));
    }
    Ok(())
}

fn check_frame(recipe: &ParallaxRecipe, frame: u32) -> Result<(), ParallaxError> {
    if frame >= recipe.clock.frames {
        return Err(failure(
            FRAME_OUT_OF_RANGE,
            "frame",
            format!(
                "frame {frame} is outside the {}-frame recipe clock",
                recipe.clock.frames
            ),
            format!("sample a frame in 0..{}", recipe.clock.frames),
        ));
    }
    Ok(())
}

fn check_cone(recipe: &ParallaxRecipe, view: PlateView) -> Result<(), ParallaxError> {
    let plate = &recipe.flat_plate;
    for (name, value, bound) in [
        ("plate_yaw_deg", view.yaw_deg, plate.allowed_yaw_deg),
        ("plate_pitch_deg", view.pitch_deg, plate.allowed_pitch_deg),
    ] {
        if !value.is_finite() || value.abs() > bound {
            let clamped = if value.is_finite() {
                value.clamp(-bound, bound)
            } else if value > 0.0 {
                bound
            } else {
                -bound
            };
            return Err(failure(
                VIEW_OUTSIDE_CONE,
                name,
                format!(
                    "view {name}={value} deg is outside the declared cone ±{bound} deg for flat plate '{}': the asset is one plane and declares no unseen sides or volumetric depth",
                    plate.asset_id
                ),
                format!(
                    "clamp {name} to {clamped} (nearest bound in [-{bound}, {bound}]) and keep the flat front view"
                ),
            ));
        }
    }
    Ok(())
}

fn shift_of(layer: &LayerDef, pan_px: [f64; 2]) -> [f64; 2] {
    [-layer.factor * pan_px[0], -layer.factor * pan_px[1]]
}

/// Visible design rect for a viewport: scaling is
/// height-anchored (`scale = vh / design_h`), so
/// the visible height is always the design height
/// and the visible width follows the aspect. The
/// rect is centred on the design canvas.
fn visible_rect(recipe: &ParallaxRecipe, viewport: CanvasSize) -> ([[f64; 2]; 2], f64) {
    let scale = f64::from(viewport.height_px) / recipe.design_height_px();
    let visible_w = f64::from(viewport.width_px) / scale;
    let visible_h = recipe.design_height_px();
    let min = [
        (recipe.design_width_px() - visible_w) / 2.0,
        (recipe.design_height_px() - visible_h) / 2.0,
    ];
    ([min, [min[0] + visible_w, min[1] + visible_h]], scale)
}

struct Coverage {
    shift: [f64; 2],
    interval: [[f64; 2]; 2],
    gap_left: f64,
    gap_right: f64,
    gap_top: f64,
    gap_bottom: f64,
    covers: bool,
}

fn coverage(
    recipe: &ParallaxRecipe,
    layer: &LayerDef,
    pan_px: [f64; 2],
    visible: [[f64; 2]; 2],
) -> Coverage {
    let origin = recipe.layer_origin(layer);
    let shift = shift_of(layer, pan_px);
    let min = [origin[0] + shift[0], origin[1] + shift[1]];
    let max = [min[0] + layer.width_px, min[1] + layer.height_px];
    let gap_left = (min[0] - visible[0][0]).max(0.0);
    let gap_right = (visible[1][0] - max[0]).max(0.0);
    let gap_top = (min[1] - visible[0][1]).max(0.0);
    let gap_bottom = (visible[1][1] - max[1]).max(0.0);
    let covers = gap_left <= 1e-9 && gap_right <= 1e-9 && gap_top <= 1e-9 && gap_bottom <= 1e-9;
    Coverage {
        shift,
        interval: [min, max],
        gap_left,
        gap_right,
        gap_top,
        gap_bottom,
        covers,
    }
}

/// Subject track offset at one frame: linear
/// interpolation between keys, clamped outside.
fn subject_offset(subject: &SubjectDef, frame: u32) -> [f64; 2] {
    let keys = &subject.track;
    if frame <= keys[0].frame {
        return keys[0].offset_px;
    }
    if frame >= keys[keys.len() - 1].frame {
        return keys[keys.len() - 1].offset_px;
    }
    for pair in keys.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if frame >= a.frame && frame <= b.frame {
            let span = (b.frame - a.frame) as f64;
            let t = (frame - a.frame) as f64 / span;
            return [
                a.offset_px[0] + (b.offset_px[0] - a.offset_px[0]) * t,
                a.offset_px[1] + (b.offset_px[1] - a.offset_px[1]) * t,
            ];
        }
    }
    unreachable!("validated keys are strictly increasing and bracket the frame")
}

fn bbox_of(anchor_design: [f64; 2], size_px: [f64; 2]) -> [[f64; 2]; 2] {
    [
        [
            anchor_design[0] - size_px[0] / 2.0,
            anchor_design[1] - size_px[1],
        ],
        [anchor_design[0] + size_px[0] / 2.0, anchor_design[1]],
    ]
}

/// Overlap area share of the subject bbox covered
/// by base-centred elements (trees/rocks) of one
/// layer sample. Pure declared geometry: the
/// share is capped at 1 and elements outside the
/// bbox contribute zero.
fn overlap_share(subject_bbox: [[f64; 2]; 2], layer: &LayerSample) -> f64 {
    let width = subject_bbox[1][0] - subject_bbox[0][0];
    let height = subject_bbox[1][1] - subject_bbox[0][1];
    let area = width * height;
    if area <= 0.0 {
        return 0.0;
    }
    let mut covered = 0.0;
    for element in &layer.elements {
        if !matches!(element.kind.as_str(), "tree" | "rock") {
            continue;
        }
        let ex0 = element.anchor_design_px[0] - element.size_px[0] / 2.0;
        let ex1 = element.anchor_design_px[0] + element.size_px[0] / 2.0;
        let ey0 = element.anchor_design_px[1] - element.size_px[1];
        let ey1 = element.anchor_design_px[1];
        let ox = (ex1.min(subject_bbox[1][0]) - ex0.max(subject_bbox[0][0])).max(0.0);
        let oy = (ey1.min(subject_bbox[1][1]) - ey0.max(subject_bbox[0][1])).max(0.0);
        covered += ox * oy;
    }
    (covered / area).min(1.0)
}

impl ParallaxPlan {
    /// The validated recipe this plan generated.
    pub fn recipe(&self) -> &ParallaxRecipe {
        &self.recipe
    }

    /// Generated layers in draw order.
    pub fn layers(&self) -> &[GeneratedLayer] {
        &self.layers
    }

    /// Generated layer by id, when present.
    pub fn layer(&self, layer_id: &str) -> Option<&GeneratedLayer> {
        self.layers.iter().find(|layer| layer.layer_id == layer_id)
    }

    /// Cumulative layer generations of this plan
    /// value: 4 from [`plan`], +1 per scoped
    /// reseed. Sampling and framing never move it.
    pub fn generation_count(&self) -> u32 {
        self.generation_count
    }

    /// Total generated elements over all layers.
    pub fn element_count(&self) -> usize {
        self.layers.iter().map(|layer| layer.elements.len()).sum()
    }

    /// Declared occlusion order (AC2): layers in
    /// draw order, the subject immediately after
    /// its plane layer, then screen labels.
    pub fn occlusion_order(&self) -> Vec<String> {
        let mut order: Vec<String> = Vec::new();
        let mut defs: Vec<&LayerDef> = self.recipe.layers.iter().collect();
        defs.sort_by_key(|layer| layer.draw_order);
        for layer in defs {
            order.push(layer.id.clone());
            if layer.id == self.recipe.subject.plane_layer_id {
                order.push(self.recipe.subject.id.clone());
            }
        }
        for label in &self.recipe.screen_labels {
            order.push(format!("label:{}", label.id));
        }
        order
    }

    /// Projects one flat-plate point (AC3) at a
    /// pan and view. Inside the cone the plane is
    /// foreshortened orthographically:
    /// `x * cos(yaw)`, `y * cos(pitch)` at the
    /// declared `scale_px_per_unit`. Outside the
    /// cone the view is refused — the flat asset
    /// declares no unseen side to show instead.
    pub fn project_plate_point(
        &self,
        point_units: [f64; 2],
        pan_px: [f64; 2],
        view: PlateView,
    ) -> Result<PlateProjection, ParallaxError> {
        check_pan(&self.recipe, pan_px)?;
        check_cone(&self.recipe, view)?;
        if !finite_pair(point_units) {
            return Err(failure(
                INVALID_PARALLAX_RECIPE,
                "point_units",
                "plate point is not finite",
                "project finite illustration units",
            ));
        }
        let plate = &self.recipe.flat_plate;
        let layer = self
            .recipe
            .layer(&plate.layer_id)
            .expect("validated plate layer exists");
        let origin = self.recipe.layer_origin(layer);
        let shift = shift_of(layer, pan_px);
        let centre = [
            origin[0] + shift[0] + plate.center_local_px[0],
            origin[1] + shift[1] + plate.center_local_px[1],
        ];
        let yaw = view.yaw_deg.to_radians().cos();
        let pitch = view.pitch_deg.to_radians().cos();
        let point = [
            centre[0] + point_units[0] * plate.scale_px_per_unit * yaw,
            centre[1] + point_units[1] * plate.scale_px_per_unit * pitch,
        ];
        Ok(PlateProjection {
            asset_id: plate.asset_id.clone(),
            point_units,
            point_design_px: point,
            yaw_deg: view.yaw_deg,
            pitch_deg: view.pitch_deg,
            depth_claim: PLATE_DEPTH_CLAIM.to_string(),
            unseen_sides_claimed: false,
            volumetric_depth_claimed: false,
        })
    }

    fn sample_layers(&self, pan_px: [f64; 2], visible: [[f64; 2]; 2]) -> Vec<LayerSample> {
        let mut defs: Vec<&LayerDef> = self.recipe.layers.iter().collect();
        defs.sort_by_key(|layer| layer.draw_order);
        defs.iter()
            .map(|layer| {
                let generated = self.layer(&layer.id).expect("planned layer exists");
                let cov = coverage(&self.recipe, layer, pan_px, visible);
                let origin = self.recipe.layer_origin(layer);
                LayerSample {
                    layer_id: layer.id.clone(),
                    factor: layer.factor,
                    draw_order: layer.draw_order,
                    shift_px: cov.shift,
                    interval_design_px: cov.interval,
                    covers_viewport: cov.covers,
                    gap_left_px: cov.gap_left,
                    gap_right_px: cov.gap_right,
                    gap_top_px: cov.gap_top,
                    gap_bottom_px: cov.gap_bottom,
                    fingerprint: generated.fingerprint.clone(),
                    elements: generated
                        .elements
                        .iter()
                        .map(|element| ElementSample {
                            element_id: element.id.clone(),
                            kind: element.kind.clone(),
                            anchor_local_px: element.anchor_local_px,
                            anchor_design_px: [
                                origin[0] + cov.shift[0] + element.anchor_local_px[0],
                                origin[1] + cov.shift[1] + element.anchor_local_px[1],
                            ],
                            size_px: element.size_px,
                        })
                        .collect(),
                }
            })
            .collect()
    }

    fn subject_sample(
        &self,
        frame: u32,
        pan_px: [f64; 2],
        visible: [[f64; 2]; 2],
        scale: f64,
        layers: &[LayerSample],
    ) -> SubjectSample {
        let subject = &self.recipe.subject;
        let plane = self
            .recipe
            .layer(&subject.plane_layer_id)
            .expect("validated plane layer exists");
        let origin = self.recipe.layer_origin(plane);
        let shift = shift_of(plane, pan_px);
        let offset = subject_offset(subject, frame);
        let position = [
            origin[0] + shift[0] + subject.anchor_local_px[0] + offset[0],
            origin[1] + shift[1] + subject.anchor_local_px[1] + offset[1],
        ];
        let bbox = bbox_of(position, subject.size_px);
        let foreground = layers
            .iter()
            .find(|layer| layer.layer_id == FOREGROUND_LAYER)
            .map(|layer| overlap_share(bbox, layer))
            .unwrap_or(0.0);
        let vegetation = layers
            .iter()
            .find(|layer| layer.layer_id == VEGETATION_LAYER)
            .map(|layer| overlap_share(bbox, layer))
            .unwrap_or(0.0);
        let inside = position[0] >= visible[0][0]
            && position[0] <= visible[1][0]
            && position[1] >= visible[0][1]
            && position[1] <= visible[1][1];
        SubjectSample {
            subject_id: subject.id.clone(),
            plane_layer_id: subject.plane_layer_id.clone(),
            anchor_local_px: subject.anchor_local_px,
            frame_offset_px: offset,
            position_design_px: position,
            position_viewport_px: [
                (position[0] - visible[0][0]) * scale,
                (position[1] - visible[0][1]) * scale,
            ],
            bbox_design_px: bbox,
            inside_visible: inside,
            vegetation_occlusion_fraction: vegetation,
            foreground_occlusion_fraction: foreground,
            readable: inside && foreground <= subject.max_occlusion_fraction,
        }
    }

    fn label_samples(&self, visible: [[f64; 2]; 2]) -> Vec<LabelSample> {
        let visible_w = visible[1][0] - visible[0][0];
        let visible_h = visible[1][1] - visible[0][1];
        self.recipe
            .screen_labels
            .iter()
            .map(|label| LabelSample {
                label_id: label.id.clone(),
                text: label.text.clone(),
                position_fraction: label.position_fraction,
                position_design_px: [
                    visible[0][0] + label.position_fraction[0] * visible_w,
                    visible[0][1] + label.position_fraction[1] * visible_h,
                ],
            })
            .collect()
    }

    fn plate_sample(&self, view: PlateView) -> PlateSample {
        let plate = &self.recipe.flat_plate;
        PlateSample {
            asset_id: plate.asset_id.clone(),
            layer_id: plate.layer_id.clone(),
            scale_px_per_unit: plate.scale_px_per_unit,
            yaw_deg: view.yaw_deg,
            pitch_deg: view.pitch_deg,
            allowed_yaw_deg: plate.allowed_yaw_deg,
            allowed_pitch_deg: plate.allowed_pitch_deg,
            depth_claim: PLATE_DEPTH_CLAIM.to_string(),
            unseen_sides_claimed: false,
            volumetric_depth_claimed: false,
        }
    }

    fn counters(&self, layers_generated: u32) -> ParallaxCounters {
        ParallaxCounters {
            layers: self.layers.len(),
            elements: self.element_count(),
            samples_read: 1,
            layers_generated,
            environment_generations: self.generation_count,
            encodings: 0,
        }
    }

    /// Evaluates one request by pure projection
    /// (AC1/AC2/AC3): the same request answers
    /// identically in any seek order and
    /// regenerates nothing. A pan outside the
    /// declared limits or a plate view outside
    /// the cone refuses before any sample.
    pub fn evaluate(&self, request: &EvaluationRequest) -> Result<ParallaxReport, ParallaxError> {
        check_frame(&self.recipe, request.frame)?;
        check_pan(&self.recipe, request.pan_px)?;
        check_viewport(request.viewport)?;
        check_cone(&self.recipe, request.plate_view)?;
        let (visible, scale) = visible_rect(&self.recipe, request.viewport);
        let layers = self.sample_layers(request.pan_px, visible);
        let subject = self.subject_sample(request.frame, request.pan_px, visible, scale, &layers);
        Ok(ParallaxReport {
            schema: SCHEMA.to_string(),
            recipe_id: self.recipe.id.clone(),
            version: self.recipe.version,
            frame: request.frame,
            time: self.recipe.clock.time_at(request.frame),
            pan_px: request.pan_px,
            viewport: request.viewport,
            viewport_scale: scale,
            visible_design_rect: visible,
            layers,
            subject,
            screen_labels: self.label_samples(visible),
            plate: self.plate_sample(request.plate_view),
            occlusion_order: self.occlusion_order(),
            depth_claim: DEPTH_CLAIM.to_string(),
            counters: self.counters(0),
        })
    }

    /// Bounded framing verdict before any preview
    /// (AC4/AC2): coverage and gaps at this pan
    /// and viewport, subject readability, and
    /// counters proving nothing was generated or
    /// encoded. Gaps are listed for every side a
    /// strip fails to span — inside the supported
    /// crop they are defects to report, outside
    /// it they are the declared crop boundary.
    pub fn framing_report(
        &self,
        request: &EvaluationRequest,
    ) -> Result<FramingReport, ParallaxError> {
        check_frame(&self.recipe, request.frame)?;
        check_pan(&self.recipe, request.pan_px)?;
        check_viewport(request.viewport)?;
        check_cone(&self.recipe, request.plate_view)?;
        let (visible, scale) = visible_rect(&self.recipe, request.viewport);
        let samples = self.sample_layers(request.pan_px, visible);
        let subject = self.subject_sample(request.frame, request.pan_px, visible, scale, &samples);
        let visible_w = visible[1][0] - visible[0][0];
        let mut gaps: Vec<GapEntry> = Vec::new();
        let layers: Vec<LayerFraming> = samples
            .iter()
            .map(|sample| {
                for (side, gap) in [
                    ("left", sample.gap_left_px),
                    ("right", sample.gap_right_px),
                    ("top", sample.gap_top_px),
                    ("bottom", sample.gap_bottom_px),
                ] {
                    if gap > 1e-9 {
                        gaps.push(GapEntry {
                            layer_id: sample.layer_id.clone(),
                            side: side.to_string(),
                            gap_px: gap,
                        });
                    }
                }
                LayerFraming {
                    layer_id: sample.layer_id.clone(),
                    factor: sample.factor,
                    shift_px: sample.shift_px,
                    covers_viewport: sample.covers_viewport,
                    gap_left_px: sample.gap_left_px,
                    gap_right_px: sample.gap_right_px,
                    gap_top_px: sample.gap_top_px,
                    gap_bottom_px: sample.gap_bottom_px,
                    element_count: sample.elements.len(),
                    fingerprint: sample.fingerprint.clone(),
                }
            })
            .collect();
        Ok(FramingReport {
            schema: SCHEMA.to_string(),
            recipe_id: self.recipe.id.clone(),
            revision: descriptor_revision(&self.recipe),
            pan_px: request.pan_px,
            viewport: request.viewport,
            viewport_scale: scale,
            visible_design_rect: visible,
            supported_visible_width_px: self.recipe.supported_visible_width_px,
            outside_supported_crop: visible_w > self.recipe.supported_visible_width_px + 1e-9,
            layers,
            gaps_outside_supported_crop: gaps,
            subject_id: subject.subject_id.clone(),
            subject_position_design_px: subject.position_design_px,
            subject_inside_visible: subject.inside_visible,
            subject_readable: subject.readable,
            subject_foreground_occlusion_fraction: subject.foreground_occlusion_fraction,
            occlusion_order: self.occlusion_order(),
            depth_claim: DEPTH_CLAIM.to_string(),
            counters: self.counters(0),
        })
    }

    /// Reseeds exactly one layer (AC4): the
    /// returned plan clones the other generated
    /// layers untouched (same elements, same
    /// fingerprints) and regenerates only the
    /// named layer from the new seed. This plan
    /// is unchanged.
    pub fn reseed_layer(
        &self,
        layer_id: &str,
        seed: u64,
    ) -> Result<(ParallaxPlan, ReuseReport), ParallaxError> {
        let Some(def) = self.recipe.layer(layer_id) else {
            return Err(failure(
                UNKNOWN_LAYER,
                "layer_id",
                format!("no declared parallax layer named '{layer_id}'"),
                format!(
                    "reseed one declared layer ({})",
                    REQUIRED_LAYERS
                        .iter()
                        .map(|(id, _)| *id)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        };
        let new_recipe = self.recipe.with_layer_seed(layer_id, seed)?;
        let old = self.layer(layer_id).expect("planned layer exists").clone();
        let regenerated = generate_layer(def, seed);
        let mut layers: Vec<GeneratedLayer> = Vec::with_capacity(self.layers.len());
        let mut reused_layers: Vec<String> = Vec::new();
        let mut elements_reused = 0usize;
        for layer in &self.layers {
            if layer.layer_id == layer_id {
                layers.push(regenerated.clone());
            } else {
                reused_layers.push(layer.layer_id.clone());
                elements_reused += layer.elements.len();
                layers.push(layer.clone());
            }
        }
        let report = ReuseReport {
            layer_id: layer_id.to_string(),
            new_seed: seed,
            regenerated_layers: vec![layer_id.to_string()],
            reused_layers,
            elements_regenerated: regenerated.elements.len(),
            elements_reused,
            generations: 1,
            old_fingerprint: old.fingerprint.clone(),
            new_fingerprint: regenerated.fingerprint.clone(),
        };
        Ok((
            ParallaxPlan {
                recipe: new_recipe,
                layers,
                generation_count: self.generation_count + 1,
            },
            report,
        ))
    }
}

/// Evaluates one request against a plan (the
/// free-function door, like SAI-183).
pub fn evaluate_parallax(
    plan: &ParallaxPlan,
    request: &EvaluationRequest,
) -> Result<ParallaxReport, ParallaxError> {
    plan.evaluate(request)
}

fn path_of(commands: Vec<PathCmd>) -> PathDef {
    PathDef { commands }
}

fn rect_path(min: [f64; 2], max: [f64; 2]) -> PathDef {
    path_of(vec![
        PathCmd::MoveTo { to: min },
        PathCmd::LineTo {
            to: [max[0], min[1]],
        },
        PathCmd::LineTo { to: max },
        PathCmd::LineTo {
            to: [min[0], max[1]],
        },
        PathCmd::Close,
    ])
}

fn ellipse_path(center: [f64; 2], radii: [f64; 2]) -> PathDef {
    let (cx, cy) = (center[0], center[1]);
    let [rx, ry] = radii;
    let kx = rx * 0.5523;
    let ky = ry * 0.5523;
    path_of(vec![
        PathCmd::MoveTo { to: [cx + rx, cy] },
        PathCmd::QuadTo {
            control: [cx + rx, cy + ky],
            to: [cx + kx, cy + ry],
        },
        PathCmd::QuadTo {
            control: [cx, cy + ry],
            to: [cx - kx, cy + ry],
        },
        PathCmd::QuadTo {
            control: [cx - rx, cy + ky],
            to: [cx - rx, cy],
        },
        PathCmd::QuadTo {
            control: [cx - rx, cy - ky],
            to: [cx - kx, cy - ry],
        },
        PathCmd::QuadTo {
            control: [cx, cy - ry],
            to: [cx + kx, cy - ry],
        },
        PathCmd::QuadTo {
            control: [cx + rx, cy - ky],
            to: [cx + rx, cy],
        },
        PathCmd::Close,
    ])
}

const SKY_COLOR: [u8; 4] = [126, 178, 226, 255];
const SUN_COLOR: [u8; 4] = [250, 214, 110, 255];
const CLOUD_COLOR: [u8; 4] = [245, 248, 255, 220];
const MOUNTAIN_COLOR: [u8; 4] = [74, 92, 124, 255];
const GROUND_COLOR: [u8; 4] = [52, 96, 64, 255];
const TREE_COLOR: [u8; 4] = [34, 78, 48, 255];
const FOREGROUND_GROUND_COLOR: [u8; 4] = [36, 44, 40, 255];
const ROCK_COLOR: [u8; 4] = [96, 88, 76, 255];
const SUBJECT_COLOR: [u8; 4] = [178, 64, 44, 255];

fn solid(color: [u8; 4]) -> Option<Paint> {
    Some(Paint::Solid { color })
}

fn field_path(sample: &LayerSample) -> PathDef {
    let min = sample.interval_design_px[0];
    let max = sample.interval_design_px[1];
    match sample.layer_id.as_str() {
        MOUNTAINS_LAYER => {
            let mut commands = vec![PathCmd::MoveTo {
                to: [min[0], max[1]],
            }];
            for element in &sample.elements {
                // Ridge points are generated left to right.
                commands.push(PathCmd::LineTo {
                    to: element.anchor_design_px,
                });
            }
            commands.push(PathCmd::LineTo {
                to: [max[0], max[1]],
            });
            commands.push(PathCmd::Close);
            path_of(commands)
        }
        VEGETATION_LAYER | FOREGROUND_LAYER => {
            let ground_y = sample
                .elements
                .first()
                .map(|element| element.anchor_design_px[1])
                .unwrap_or(max[1]);
            rect_path([min[0], ground_y], max)
        }
        _ => rect_path(min, max),
    }
}

fn field_fill(layer_id: &str) -> Option<Paint> {
    match layer_id {
        MOUNTAINS_LAYER => solid(MOUNTAIN_COLOR),
        VEGETATION_LAYER => solid(GROUND_COLOR),
        FOREGROUND_LAYER => solid(FOREGROUND_GROUND_COLOR),
        _ => solid(SKY_COLOR),
    }
}

fn element_path(element: &ElementSample) -> PathDef {
    let (w, h) = (element.size_px[0], element.size_px[1]);
    match element.kind.as_str() {
        "sun" => ellipse_path([0.0, 0.0], [w / 2.0, h / 2.0]),
        "cloud" => ellipse_path([0.0, 0.0], [w / 2.0, h / 2.0]),
        "tree" => path_of(vec![
            PathCmd::MoveTo { to: [-4.0, 0.0] },
            PathCmd::LineTo { to: [4.0, 0.0] },
            PathCmd::LineTo {
                to: [3.0, -0.45 * h],
            },
            PathCmd::LineTo {
                to: [-3.0, -0.45 * h],
            },
            PathCmd::Close,
            PathCmd::MoveTo {
                to: [-w / 2.0, -0.40 * h],
            },
            PathCmd::LineTo {
                to: [w / 2.0, -0.40 * h],
            },
            PathCmd::LineTo { to: [0.0, -h] },
            PathCmd::Close,
        ]),
        "rock" => path_of(vec![
            PathCmd::MoveTo {
                to: [-w / 2.0, 0.0],
            },
            PathCmd::LineTo {
                to: [-0.22 * w, -h],
            },
            PathCmd::LineTo {
                to: [0.28 * w, -0.78 * h],
            },
            PathCmd::LineTo { to: [w / 2.0, 0.0] },
            PathCmd::Close,
        ]),
        _ => rect_path([-w / 2.0, -h / 2.0], [w / 2.0, h / 2.0]),
    }
}

fn element_fill(kind: &str) -> Option<Paint> {
    match kind {
        "sun" => solid(SUN_COLOR),
        "cloud" => solid(CLOUD_COLOR),
        "tree" => solid(TREE_COLOR),
        "rock" => solid(ROCK_COLOR),
        _ => None,
    }
}

/// Hands one evaluation to the SAI-179 portable
/// vector pipeline without touching it: one
/// field layer per strip, one path layer per
/// shaped element, and the anchored subject
/// after its plane layer — the declared
/// occlusion order. Screen labels are HUD data
/// in the report, not raster layers here: no
/// font is invented for them. The caller plans
/// and renders with [`crate::vector::plan`]
/// and, behind `vector-render`, the headless
/// rasterizer.
pub fn to_vector_recipe(plan: &ParallaxPlan, report: &ParallaxReport) -> VectorRecipe {
    use crate::vector::{LayerDef, NodeRef};
    let recipe = plan.recipe();
    let mut layers: Vec<LayerDef> = Vec::new();
    let mut root: Vec<NodeRef> = Vec::new();
    let push_layer = |layers: &mut Vec<LayerDef>, root: &mut Vec<NodeRef>, layer: LayerDef| {
        let id = match &layer {
            LayerDef::Path { id, .. } => id.clone(),
            LayerDef::Ellipse { id, .. } => id.clone(),
            LayerDef::Caption { id, .. } => id.clone(),
        };
        layers.push(layer);
        root.push(NodeRef::Layer { id });
    };
    for sample in &report.layers {
        push_layer(
            &mut layers,
            &mut root,
            LayerDef::Path {
                id: sample.layer_id.clone(),
                transform: Affine2::IDENTITY,
                path: field_path(sample),
                morph: None,
                fill: field_fill(&sample.layer_id),
                stroke: None,
                clip: None,
            },
        );
        for element in &sample.elements {
            if element.kind == "ridge_point" {
                // Ridge points are the field polygon's joints.
                continue;
            }
            push_layer(
                &mut layers,
                &mut root,
                LayerDef::Path {
                    id: element.element_id.clone(),
                    transform: Affine2::translate(
                        element.anchor_design_px[0],
                        element.anchor_design_px[1],
                    ),
                    path: element_path(element),
                    morph: None,
                    fill: element_fill(&element.kind),
                    stroke: None,
                    clip: None,
                },
            );
        }
        if sample.layer_id == recipe.subject.plane_layer_id {
            let (w, h) = (
                report.subject.bbox_design_px[1][0] - report.subject.bbox_design_px[0][0],
                report.subject.bbox_design_px[1][1] - report.subject.bbox_design_px[0][1],
            );
            let body = path_of(vec![
                PathCmd::MoveTo {
                    to: [-w / 2.0, 0.0],
                },
                PathCmd::LineTo {
                    to: [-w / 2.0, -0.72 * h],
                },
                PathCmd::QuadTo {
                    control: [-w / 2.0, -h],
                    to: [0.0, -h],
                },
                PathCmd::QuadTo {
                    control: [w / 2.0, -h],
                    to: [w / 2.0, -0.72 * h],
                },
                PathCmd::LineTo { to: [w / 2.0, 0.0] },
                PathCmd::Close,
            ]);
            push_layer(
                &mut layers,
                &mut root,
                LayerDef::Path {
                    id: report.subject.subject_id.clone(),
                    transform: Affine2::translate(
                        report.subject.position_design_px[0],
                        report.subject.position_design_px[1],
                    ),
                    path: body,
                    morph: None,
                    fill: solid(SUBJECT_COLOR),
                    stroke: None,
                    clip: None,
                },
            );
        }
    }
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

/// The installed first-check landscape (AC1):
/// 960x540 design canvas at 24/1 over 48 frames,
/// pan limits ±180 x ±45 design px, strips sized
/// to span the supported 960px crop at both pan
/// limits for the 16:9 and 4:3 aspects, seeds
/// 11/22/33/44, the `walker` subject anchored at
/// design [480, 500] on the vegetation plane,
/// two screen labels, and the `backdrop-plate`
/// plane (scale 2 px/unit, cone ±18° yaw /
/// ±12° pitch) declared in the mountains layer.
pub fn installed_recipe() -> ParallaxRecipe {
    let layer = |id: &str, factor: f64, width_px: f64, height_px: f64, draw_order: u32| LayerDef {
        id: id.to_string(),
        factor,
        width_px,
        height_px,
        draw_order,
    };
    ParallaxRecipe {
        schema: SCHEMA.to_string(),
        id: "four-layer-landscape".to_string(),
        version: 1,
        canvas: INSTALLED_CANVAS,
        clock: VectorClock {
            frame_rate: crate::film::FrameRate {
                numerator: 24,
                denominator: 1,
            },
            frames: 48,
        },
        subject_actor_id: ActorId::from(INSTALLED_SUBJECT_ID),
        supported_visible_width_px: 960.0,
        pan_min_px: [-180.0, -45.0],
        pan_max_px: [180.0, 45.0],
        layers: vec![
            layer(SKY_LAYER, SKY_FACTOR, 1100.0, 600.0, 0),
            layer(MOUNTAINS_LAYER, MOUNTAINS_FACTOR, 1180.0, 630.0, 1),
            layer(VEGETATION_LAYER, VEGETATION_FACTOR, 1280.0, 684.0, 2),
            layer(FOREGROUND_LAYER, FOREGROUND_FACTOR, 1480.0, 792.0, 3),
        ],
        seeds: LayerSeeds {
            sky: 11,
            mountains: 22,
            vegetation: 33,
            foreground: 44,
        },
        subject: SubjectDef {
            id: INSTALLED_SUBJECT_ID.to_string(),
            plane_layer_id: VEGETATION_LAYER.to_string(),
            // Vegetation origin is [-160, -72]; this
            // local anchor lands at design [480, 500].
            anchor_local_px: [640.0, 572.0],
            size_px: [48.0, 96.0],
            max_occlusion_fraction: 0.5,
            track: vec![
                SubjectKey {
                    frame: 0,
                    offset_px: [0.0, 0.0],
                },
                SubjectKey {
                    frame: 24,
                    offset_px: [40.0, -4.0],
                },
                SubjectKey {
                    frame: 47,
                    offset_px: [80.0, 0.0],
                },
            ],
        },
        screen_labels: vec![
            ScreenLabelDef {
                id: INSTALLED_LABEL_TITLE.to_string(),
                text: "Parallax landscape".to_string(),
                position_fraction: [0.04, 0.06],
                size_px: [220.0, 30.0],
            },
            ScreenLabelDef {
                id: INSTALLED_LABEL_NOTE.to_string(),
                text: "walker anchored".to_string(),
                position_fraction: [0.80, 0.90],
                size_px: [170.0, 26.0],
            },
        ],
        flat_plate: FlatPlateDef {
            asset_id: INSTALLED_PLATE_ASSET.to_string(),
            // Mountains origin is [-110, -45]; this
            // local centre lands at design [480, 300].
            center_local_px: [590.0, 345.0],
            layer_id: MOUNTAINS_LAYER.to_string(),
            scale_px_per_unit: 2.0,
            allowed_yaw_deg: 18.0,
            allowed_pitch_deg: 12.0,
        },
    }
}

/// Revision of the installed canonical
/// descriptor (the seeded landscape above).
pub fn source_revision() -> String {
    descriptor_revision(&installed_recipe())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned() -> ParallaxPlan {
        plan(&installed_recipe()).expect("installed recipe plans")
    }

    #[test]
    fn first_check_pan_sixty_shifts_layers_exactly_and_reverses() {
        let planned = planned();
        let base = planned
            .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
            .unwrap();
        let panned = planned
            .evaluate(&EvaluationRequest::new(0, [60.0, 0.0]))
            .unwrap();
        let expected = [-6.0, -18.0, -36.0, -72.0];
        for (sample, want) in panned.layers.iter().zip(expected) {
            assert!(
                (sample.shift_px[0] - want).abs() <= 0.5,
                "{} shift {} vs {want}",
                sample.layer_id,
                sample.shift_px[0]
            );
            for (a, b) in sample.elements.iter().zip(
                &base
                    .layers
                    .iter()
                    .find(|l| l.layer_id == sample.layer_id)
                    .unwrap()
                    .elements,
            ) {
                assert_eq!(a.anchor_local_px, b.anchor_local_px);
                assert!(((a.anchor_design_px[0] - b.anchor_design_px[0]) - want).abs() <= 0.5);
            }
        }
        let back = planned
            .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
            .unwrap();
        assert_eq!(back, base, "reversed pan recovers the original report");
    }

    #[test]
    fn scoped_reseed_regenerates_only_vegetation() {
        let planned = planned();
        let (reseeded, report) = planned.reseed_layer(VEGETATION_LAYER, 99).unwrap();
        assert_eq!(report.regenerated_layers, [VEGETATION_LAYER]);
        assert_eq!(report.reused_layers.len(), 3);
        assert_eq!(report.generations, 1);
        assert_eq!(reseeded.generation_count(), planned.generation_count() + 1);
        for id in [SKY_LAYER, MOUNTAINS_LAYER, FOREGROUND_LAYER] {
            assert_eq!(
                reseeded.layer(id).unwrap(),
                planned.layer(id).unwrap(),
                "{id} reused untouched"
            );
        }
        assert_ne!(
            reseeded.layer(VEGETATION_LAYER).unwrap().fingerprint,
            planned.layer(VEGETATION_LAYER).unwrap().fingerprint
        );
        assert_eq!(planned.generation_count(), 4, "original plan untouched");
    }

    #[test]
    fn cone_rejects_outside_view_without_claiming_sides() {
        let planned = planned();
        let ok = planned
            .project_plate_point([10.0, 5.0], [0.0, 0.0], PlateView::default())
            .unwrap();
        assert_eq!(ok.point_design_px, [500.0, 310.0]);
        assert!(!ok.unseen_sides_claimed && !ok.volumetric_depth_claimed);
        let err = planned
            .project_plate_point(
                [10.0, 5.0],
                [0.0, 0.0],
                PlateView {
                    yaw_deg: 30.0,
                    pitch_deg: 0.0,
                },
            )
            .unwrap_err();
        assert_eq!(err.code, VIEW_OUTSIDE_CONE);
        assert!(err.next_action.unwrap().contains("18"));
    }

    #[test]
    fn framing_reports_wide_gaps_and_generates_nothing() {
        let planned = planned();
        let request = EvaluationRequest::new(0, [180.0, 0.0]).with_viewport(CanvasSize {
            width_px: 1260,
            height_px: 540,
        });
        let framing = planned.framing_report(&request).unwrap();
        assert!(framing.outside_supported_crop);
        assert!(
            framing
                .gaps_outside_supported_crop
                .iter()
                .any(|gap| gap.layer_id == SKY_LAYER && gap.side == "right" && gap.gap_px > 0.0),
            "{:?}",
            framing.gaps_outside_supported_crop
        );
        assert_eq!(framing.counters.layers_generated, 0);
        assert_eq!(framing.counters.encodings, 0);
        assert_eq!(planned.generation_count(), 4);
    }
}
