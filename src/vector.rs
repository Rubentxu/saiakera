//! Typed vector title-card recipes and portable planning
//! (SAI-179).
//!
//! A [`VectorRecipe`] is bounded declarative data — a title
//! card as code: a canvas and a film clock (reused from
//! [`crate::film`], so identity and timing are never duplicated),
//! a registry of groups and layers, and a root draw order. A
//! layer is a clipped Bézier [`PathDef`](LayerDef::Path) with a
//! gradient fill and stroke (optionally morphing between two
//! fixed-topology paths), an [`Ellipse`](LayerDef::Ellipse), or
//! a tracked [`Caption`](LayerDef::Caption) whose text may be
//! overridden over declared frame windows — changing only the
//! caption over `[12, 16)` is the SAI-179 reuse contract.
//!
//! [`plan`] is the portable half: a pure function of the recipe
//! and a [`TextMeasurer`] that resolves group references
//! (rejecting cycles), composes parent transforms, flattens
//! paths under a declared subdivision budget, shapes every
//! caption placement and estimates the render cost. It draws
//! nothing and starts no device: this module references no
//! graphical crate, so the default build stays independent of
//! them.
//!
//! [`sample`](VectorPlan::sample) reads one frame of the plan
//! as a pure function of its index — the same frame answers
//! identically in any seek order — and
//! [`VectorPlan::diff`] accounts what a recipe change actually
//! touches: affected frames and outputs, reused layers and
//! glyphs, and zero new world simulation steps (a vector plan
//! steps no world).
//!
//! Rendering lives behind the optional `vector-render`
//! feature in [`render`]: one headless CPU rasterizer
//! (`vello_cpu`, the CPU sibling of the preferred Vello bridge)
//! drawing through the same plan boundary. The preferred
//! `bevy_vello` bridge was not resolvable from the local
//! registry cache in this environment (see the module docs of
//! [`render`]), so the fallback is the single justified
//! implementation; the recipe boundary never requires two
//! vector APIs.

use crate::film::{FrameRate, TimeFraction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Identifier of the vector-recipe schema.
pub const SCHEMA: &str = "saiakera.vector.v1";
/// The recipe document does not meet the contract.
pub const INVALID_VECTOR_RECIPE: &str = "invalid_vector_recipe";
/// A group (transitively) contains itself.
pub const CYCLIC_GROUP: &str = "cyclic_group";
/// A morph pair does not share one fixed topology.
pub const INCOMPATIBLE_TOPOLOGY: &str = "incompatible_topology";
/// A path needs more flattening subdivisions than the budget.
pub const SUBDIVISION_LIMIT_EXCEEDED: &str = "subdivision_limit_exceeded";
/// A referenced font is not available to the measurer.
pub const MISSING_FONT: &str = "missing_font";
/// A character has no glyph in the declared font.
pub const MISSING_GLYPH: &str = "missing_glyph";
/// A layer or group identifier is repeated.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// A node, group or font reference does not exist.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// The requested frame is outside the recipe clock.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// No rendering device is available (feature off, or the
/// declared device refused): the portable plan above still
/// stands — this names the device slot, never the recipe.
pub const DEVICE_UNAVAILABLE: &str = "device_unavailable";
/// Budget of layers in one recipe.
pub const MAX_LAYERS: usize = 256;
/// Budget of groups in one recipe.
pub const MAX_GROUPS: usize = 64;
/// Budget of commands in one path.
pub const MAX_PATH_COMMANDS: usize = 4096;
/// Budget of characters in one caption text.
pub const MAX_TEXT_CHARS: usize = 1024;
/// Budget of frames in one recipe clock.
pub const MAX_FRAMES: u32 = 100_000;
/// Budget of either canvas dimension, in pixels.
pub const MAX_CANVAS_PX: u32 = 8192;
/// Budget of gradient stops in one paint.
pub const MAX_GRADIENT_STOPS: usize = 16;

/// A typed failure with a stable code and the exact offending
/// field path (for example `layers[1].morph.to`), so a caller
/// can point at the datum instead of guessing.
#[derive(Debug, Clone)]
pub struct VectorError {
    /// Stable machine-readable code (see the `*_` constants).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the offending datum inside the recipe, when one
    /// datum is responsible.
    pub field: Option<String>,
}

impl VectorError {
    fn new(code: &'static str, message: impl Into<String>, field: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: Some(field.into()),
        }
    }
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: None,
        }
    }
}

impl std::fmt::Display for VectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{} at {field}: {}", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for VectorError {}

/// A 2D affine transform `[a c e; b d f]`: `x' = a*x + c*y + e`,
/// `y' = b*x + d*y + f`, in output pixels (y down). Deliberately
/// not `glam`/`kurbo`: the portable layer owns its arithmetic so
/// planning never depends on a graphical or math crate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Affine2 {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine2 {
    /// The identity transform.
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    /// Translation by `(dx, dy)`.
    pub const fn translate(dx: f64, dy: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: dx,
            f: dy,
        }
    }
    /// Composition: `self ∘ other` applies `other` first.
    pub fn compose(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }
    /// Maps one point.
    pub fn apply(self, p: [f64; 2]) -> [f64; 2] {
        [
            self.a * p[0] + self.c * p[1] + self.e,
            self.b * p[0] + self.d * p[1] + self.f,
        ]
    }
    /// Largest singular value (the worst-case length scale):
    /// the stroke expansion uses it, declared as an estimate.
    pub fn max_scale(self) -> f64 {
        let n1 = (self.a * self.a + self.b * self.b).sqrt();
        let n2 = (self.c * self.c + self.d * self.d).sqrt();
        n1.max(n2)
    }
    /// The inverse, when the transform is not degenerate.
    pub fn inverse(self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let ia = self.d / det;
        let ib = -self.b / det;
        let ic = -self.c / det;
        let id = self.a / det;
        Some(Self {
            a: ia,
            b: ib,
            c: ic,
            d: id,
            e: -(ia * self.e + ic * self.f),
            f: -(ib * self.e + id * self.f),
        })
    }
    fn check_finite(self, field: &str) -> Result<Self, VectorError> {
        for v in [self.a, self.b, self.c, self.d, self.e, self.f] {
            if !v.is_finite() {
                return Err(VectorError::new(
                    INVALID_VECTOR_RECIPE,
                    "transform component is not finite",
                    field,
                ));
            }
        }
        Ok(self)
    }
}

/// Output canvas size in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasSize {
    pub width_px: u32,
    pub height_px: u32,
}

/// The recipe clock: the shared film [`FrameRate`] plus the
/// frame count `[0, frames)`. A 2 s title at 24 fps is
/// `frames: 48` at `24/1` — frames `0..47`, sampled in the
/// first check at F0, F23 and F47.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorClock {
    pub frame_rate: FrameRate,
    pub frames: u32,
}

impl VectorClock {
    /// Exact instant at the start of montage `frame`, as the
    /// shared film fraction (no float is ever accumulated).
    pub fn time_at(self, frame: u32) -> TimeFraction {
        self.frame_rate.time_at(u64::from(frame))
    }
}

/// One Bézier path command. Points are layer-local output
/// pixels (y down).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathCmd {
    /// Begin a subpath at `to`.
    MoveTo { to: [f64; 2] },
    /// Straight segment to `to`.
    LineTo { to: [f64; 2] },
    /// Quadratic Bézier through `control` to `to`.
    QuadTo { control: [f64; 2], to: [f64; 2] },
    /// Cubic Bézier through both controls to `to`.
    CubicTo {
        control1: [f64; 2],
        control2: [f64; 2],
        to: [f64; 2],
    },
    /// Close the current subpath.
    Close,
}

impl PathCmd {
    /// The fixed-topology signature of one command: its kind
    /// only. Two paths interpolate iff their signatures match.
    fn signature(self) -> &'static str {
        match self {
            PathCmd::MoveTo { .. } => "move_to",
            PathCmd::LineTo { .. } => "line_to",
            PathCmd::QuadTo { .. } => "quad_to",
            PathCmd::CubicTo { .. } => "cubic_to",
            PathCmd::Close => "close",
        }
    }
    fn points(self) -> Vec<[f64; 2]> {
        match self {
            PathCmd::MoveTo { to } | PathCmd::LineTo { to } => vec![to],
            PathCmd::QuadTo { control, to } => vec![control, to],
            PathCmd::CubicTo {
                control1,
                control2,
                to,
            } => vec![control1, control2, to],
            PathCmd::Close => vec![],
        }
    }
    fn lerp(self, other: Self, t: f64) -> Self {
        let mix = |p: [f64; 2], q: [f64; 2]| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
        match (self, other) {
            (PathCmd::MoveTo { to }, PathCmd::MoveTo { to: o }) => {
                PathCmd::MoveTo { to: mix(to, o) }
            }
            (PathCmd::LineTo { to }, PathCmd::LineTo { to: o }) => {
                PathCmd::LineTo { to: mix(to, o) }
            }
            (PathCmd::QuadTo { control, to }, PathCmd::QuadTo { control: oc, to: o }) => {
                PathCmd::QuadTo {
                    control: mix(control, oc),
                    to: mix(to, o),
                }
            }
            (
                PathCmd::CubicTo {
                    control1,
                    control2,
                    to,
                },
                PathCmd::CubicTo {
                    control1: o1,
                    control2: o2,
                    to: o,
                },
            ) => PathCmd::CubicTo {
                control1: mix(control1, o1),
                control2: mix(control2, o2),
                to: mix(to, o),
            },
            (PathCmd::Close, PathCmd::Close) => PathCmd::Close,
            _ => unreachable!("signature checked by caller"),
        }
    }
}

/// A Bézier path: commands in layer-local pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathDef {
    pub commands: Vec<PathCmd>,
}

impl PathDef {
    /// The topology signature: one kind tag per command.
    pub fn signature(&self) -> Vec<&'static str> {
        self.commands.iter().map(|c| c.signature()).collect()
    }
    fn check_finite(&self, field: &str) -> Result<(), VectorError> {
        if self.commands.len() > MAX_PATH_COMMANDS {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "path declares {} commands, budget is {MAX_PATH_COMMANDS}",
                    self.commands.len()
                ),
                field,
            ));
        }
        match self.commands.first() {
            Some(PathCmd::MoveTo { .. }) => {}
            _ => {
                return Err(VectorError::new(
                    INVALID_VECTOR_RECIPE,
                    "path must start with move_to",
                    format!("{field}.commands[0]"),
                ));
            }
        }
        for (i, cmd) in self.commands.iter().enumerate() {
            for p in cmd.points() {
                if !p[0].is_finite() || !p[1].is_finite() {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        "path point is not finite",
                        format!("{field}.commands[{i}]"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Linear interpolation of a fixed-topology path pair at
/// `t ∈ [0, 1]`: every point moves on its own straight segment.
/// Incompatible topology is rejected with
/// [`INCOMPATIBLE_TOPOLOGY`] at `field` — the pair is never
/// approximated by resampling one side onto the other.
pub fn interpolate_path(
    from: &PathDef,
    to: &PathDef,
    t: f64,
    field: &str,
) -> Result<PathDef, VectorError> {
    if !t.is_finite() || !(0.0..=1.0).contains(&t) {
        return Err(VectorError::new(
            INVALID_VECTOR_RECIPE,
            format!("interpolation parameter {t} is outside [0, 1]"),
            field,
        ));
    }
    if from.signature() != to.signature() {
        return Err(VectorError::new(
            INCOMPATIBLE_TOPOLOGY,
            "morph pair does not share one fixed topology (command kinds differ)",
            field,
        ));
    }
    Ok(PathDef {
        commands: from
            .commands
            .iter()
            .zip(&to.commands)
            .map(|(a, b)| a.lerp(*b, t))
            .collect(),
    })
}

/// One gradient color stop: `offset` in `[0, 1]` along the
/// gradient axis, `color` straight RGBA bytes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GradientStop {
    pub offset: f64,
    pub color: [u8; 4],
}

/// A fill paint, in layer-local coordinates. Endpoints are
/// declared where the paint is consumed (the path layer), so
/// a parent transform carries the gradient with its layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Paint {
    /// One flat RGBA color.
    Solid { color: [u8; 4] },
    /// Linear gradient between `from` and `to`.
    LinearGradient {
        from: [f64; 2],
        to: [f64; 2],
        stops: Vec<GradientStop>,
    },
    /// Radial gradient around `center`.
    RadialGradient {
        center: [f64; 2],
        radius_px: f64,
        stops: Vec<GradientStop>,
    },
}

impl Paint {
    fn check(&self, field: &str) -> Result<(), VectorError> {
        let stops = match self {
            Paint::Solid { .. } => return Ok(()),
            Paint::LinearGradient { from, to, stops } => {
                for (name, p) in [("from", *from), ("to", *to)] {
                    if !p[0].is_finite() || !p[1].is_finite() {
                        return Err(VectorError::new(
                            INVALID_VECTOR_RECIPE,
                            format!("gradient {name} is not finite"),
                            format!("{field}.{name}"),
                        ));
                    }
                }
                stops
            }
            Paint::RadialGradient {
                center,
                radius_px,
                stops,
            } => {
                if !center[0].is_finite() || !center[1].is_finite() {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        "gradient center is not finite",
                        format!("{field}.center"),
                    ));
                }
                if !radius_px.is_finite() || *radius_px <= 0.0 {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        format!("gradient radius {radius_px} is not positive"),
                        format!("{field}.radius_px"),
                    ));
                }
                stops
            }
        };
        if stops.len() < 2 || stops.len() > MAX_GRADIENT_STOPS {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "gradient declares {} stops, budget is 2..={MAX_GRADIENT_STOPS}",
                    stops.len()
                ),
                format!("{field}.stops"),
            ));
        }
        let mut prev = f64::NEG_INFINITY;
        for (i, stop) in stops.iter().enumerate() {
            if !stop.offset.is_finite() || !(0.0..=1.0).contains(&stop.offset) {
                return Err(VectorError::new(
                    INVALID_VECTOR_RECIPE,
                    format!("stop offset {} is outside [0, 1]", stop.offset),
                    format!("{field}.stops[{i}].offset"),
                ));
            }
            if stop.offset <= prev {
                return Err(VectorError::new(
                    INVALID_VECTOR_RECIPE,
                    "stop offsets must be strictly increasing",
                    format!("{field}.stops[{i}].offset"),
                ));
            }
            prev = stop.offset;
        }
        Ok(())
    }
}

/// A stroke: width in layer-local pixels and a flat color.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrokeDef {
    pub width_px: f64,
    pub color: [u8; 4],
}

impl StrokeDef {
    fn check(self, field: &str) -> Result<Self, VectorError> {
        if !self.width_px.is_finite() || self.width_px <= 0.0 {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!("stroke width {} is not positive", self.width_px),
                format!("{field}.width_px"),
            ));
        }
        Ok(self)
    }
}

/// A morph of a path layer between its declared `path` and
/// `to`, over the frame window `[start_frame, end_frame)`.
/// At frame `f` the path is the fixed-topology interpolation
/// at `t = (f - start) / (end - 1 - start)` clamped to `[0,1]`
/// (a one-frame window is constantly the `to` path).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MorphDef {
    pub to: PathDef,
    pub start_frame: u32,
    pub end_frame: u32,
}

/// Caption horizontal alignment of the text run about its
/// baseline anchor.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CaptionAlign {
    /// The run starts at the anchor.
    #[default]
    Start,
    /// The run is centered on the anchor.
    Center,
    /// The run ends at the anchor.
    End,
}

/// A caption text replacement over one frame window
/// `[start_frame, end_frame)`: the AC4 local edit. Windows
/// of one caption must not overlap and must lie inside the
/// recipe clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextOverride {
    pub start_frame: u32,
    pub end_frame: u32,
    pub text: String,
}

/// One drawable layer. Ids are unique across the recipe's
/// layers; `transform` is layer-local (group transforms
/// compose above it during planning).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LayerDef {
    /// Bézier path with gradient-or-solid fill, stroke and an
    /// optional clip path and morph.
    Path {
        id: String,
        transform: Affine2,
        path: PathDef,
        morph: Option<MorphDef>,
        fill: Option<Paint>,
        stroke: Option<StrokeDef>,
        clip: Option<PathDef>,
    },
    /// Ellipse (`radii` are the semi-axes; `rotation_deg`
    /// turns the ellipse in layer space).
    Ellipse {
        id: String,
        transform: Affine2,
        center: [f64; 2],
        radii: [f64; 2],
        rotation_deg: f64,
        fill: Option<Paint>,
        stroke: Option<StrokeDef>,
    },
    /// Tracked caption: glyphs advance by their font advance
    /// plus `tracking_px` between consecutive glyphs. `anchor`
    /// is the baseline origin in layer space; the exposed
    /// baseline is that origin carried to world space.
    Caption {
        id: String,
        transform: Affine2,
        anchor: [f64; 2],
        align: CaptionAlign,
        text: String,
        font_id: String,
        size_px: f64,
        tracking_px: f64,
        fill: Paint,
        overrides: Vec<TextOverride>,
    },
}

impl LayerDef {
    /// The layer identifier.
    pub fn id(&self) -> &str {
        match self {
            LayerDef::Path { id, .. }
            | LayerDef::Ellipse { id, .. }
            | LayerDef::Caption { id, .. } => id,
        }
    }
    fn transform(&self) -> Affine2 {
        match self {
            LayerDef::Path { transform, .. }
            | LayerDef::Ellipse { transform, .. }
            | LayerDef::Caption { transform, .. } => *transform,
        }
    }
}

/// A reference to a registry entry, in draw order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeRef {
    /// A layer by id.
    Layer { id: String },
    /// A group by id (expanded inline at its position).
    Group { id: String },
}

/// A named group: a transform and optional clip applied to
/// every descendant, plus its children in draw order.
/// Groups may nest; a group that transitively contains
/// itself is a [`CYCLIC_GROUP`] rejection at the closing
/// reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupDef {
    pub id: String,
    pub transform: Affine2,
    pub clip: Option<PathDef>,
    pub children: Vec<NodeRef>,
}

/// One declared font. The recipe names fonts; bytes are
/// supplied by the caller (a licensed fixture in tests), so
/// the portable layer never reads the filesystem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontDecl {
    pub id: String,
}

/// Flattening budgets declared by the recipe: curves are
/// subdivided until flat within `flatten_tolerance_px`, and
/// needing more than `max_subdivision_depth` halvings is a
/// [`SUBDIVISION_LIMIT_EXCEEDED`] rejection — raised during
/// validation/planning, before any output surface exists.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorLimits {
    pub max_subdivision_depth: u32,
    pub flatten_tolerance_px: f64,
}

impl Default for VectorLimits {
    fn default() -> Self {
        Self {
            max_subdivision_depth: 16,
            flatten_tolerance_px: 0.25,
        }
    }
}

/// The typed vector title-card recipe document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VectorRecipe {
    /// Schema identifier; must equal [`SCHEMA`].
    pub schema: String,
    /// Recipe identifier (stable across revisions).
    pub id: String,
    /// Recipe version. A rejected revision never mutates the
    /// previous version: recipes are immutable values and
    /// [`validate`](Self::validate) is pure, so the previous
    /// version keeps planning while a bad revision is fixed.
    pub version: u32,
    pub canvas: CanvasSize,
    pub clock: VectorClock,
    pub limits: VectorLimits,
    pub fonts: Vec<FontDecl>,
    pub groups: Vec<GroupDef>,
    pub layers: Vec<LayerDef>,
    /// Top-level draw order.
    pub root: Vec<NodeRef>,
}

/// One straight flattened segment, layer-local pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub from: [f64; 2],
    pub to: [f64; 2],
}

fn mid(p: [f64; 2], q: [f64; 2]) -> [f64; 2] {
    [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5]
}

fn dist_point_line(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = (dx * dx + dy * dy).sqrt();
    if len == 0.0 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
}

fn flatten_quad(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    tol: f64,
    depth_left: u32,
    out: &mut Vec<Segment>,
) -> Result<(), ()> {
    if dist_point_line(p1, p0, p2) <= tol || depth_left == 0 {
        if depth_left == 0 && dist_point_line(p1, p0, p2) > tol {
            return Err(());
        }
        out.push(Segment { from: p0, to: p2 });
        return Ok(());
    }
    let m01 = mid(p0, p1);
    let m12 = mid(p1, p2);
    let m = mid(m01, m12);
    flatten_quad(p0, m01, m, tol, depth_left - 1, out)?;
    flatten_quad(m, m12, p2, tol, depth_left - 1, out)
}

fn flatten_cubic(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    tol: f64,
    depth_left: u32,
    out: &mut Vec<Segment>,
) -> Result<(), ()> {
    let flat = dist_point_line(p1, p0, p3) <= tol && dist_point_line(p2, p0, p3) <= tol;
    if flat || depth_left == 0 {
        if depth_left == 0 && !flat {
            return Err(());
        }
        out.push(Segment { from: p0, to: p3 });
        return Ok(());
    }
    let m01 = mid(p0, p1);
    let m12 = mid(p1, p2);
    let m23 = mid(p2, p3);
    let m012 = mid(m01, m12);
    let m123 = mid(m12, m23);
    let m = mid(m012, m123);
    flatten_cubic(p0, m01, m012, m, tol, depth_left - 1, out)?;
    flatten_cubic(m, m123, m23, p3, tol, depth_left - 1, out)
}

/// Bounded flattening of one path into straight segments at
/// `tolerance_px`: adaptive de Casteljau subdivision that
/// refuses ([`SUBDIVISION_LIMIT_EXCEEDED`] at `field`) rather
/// than recursing past `max_depth`. This is the subdivision
/// probe validation runs before any surface can exist.
pub fn flatten_path(
    path: &PathDef,
    tolerance_px: f64,
    max_depth: u32,
    field: &str,
) -> Result<Vec<Segment>, VectorError> {
    let over = |max_depth: u32| {
        VectorError::new(
            SUBDIVISION_LIMIT_EXCEEDED,
            format!("path needs more than {max_depth} subdivision levels at this tolerance"),
            field,
        )
    };
    let mut out: Vec<Segment> = Vec::new();
    let mut cur: [f64; 2] = [0.0, 0.0];
    let mut start: [f64; 2] = [0.0, 0.0];
    for cmd in &path.commands {
        match *cmd {
            PathCmd::MoveTo { to } => {
                cur = to;
                start = to;
            }
            PathCmd::LineTo { to } => {
                out.push(Segment { from: cur, to });
                cur = to;
            }
            PathCmd::QuadTo { control, to } => {
                flatten_quad(cur, control, to, tolerance_px, max_depth, &mut out)
                    .map_err(|()| over(max_depth))?;
                cur = to;
            }
            PathCmd::CubicTo {
                control1,
                control2,
                to,
            } => {
                flatten_cubic(
                    cur,
                    control1,
                    control2,
                    to,
                    tolerance_px,
                    max_depth,
                    &mut out,
                )
                .map_err(|()| over(max_depth))?;
                cur = to;
            }
            PathCmd::Close => {
                if cur != start {
                    out.push(Segment {
                        from: cur,
                        to: start,
                    });
                }
                cur = start;
            }
        }
    }
    Ok(out)
}

fn ellipse_segments(center: [f64; 2], radii: [f64; 2], rotation_deg: f64) -> Vec<Segment> {
    let theta = rotation_deg.to_radians();
    let (sin, cos) = theta.sin_cos();
    let point = |t: f64| -> [f64; 2] {
        let (s, c) = t.sin_cos();
        let (x, y) = (radii[0] * c, radii[1] * s);
        [center[0] + x * cos - y * sin, center[1] + x * sin + y * cos]
    };
    let steps = 72usize;
    let mut out = Vec::with_capacity(steps);
    let mut prev = point(0.0);
    for i in 1..=steps {
        let p = point(2.0 * std::f64::consts::PI * i as f64 / steps as f64);
        out.push(Segment { from: prev, to: p });
        prev = p;
    }
    out
}

/// Axis-aligned bounds in output pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub x_min: f64,
    pub y_min: f64,
    pub x_max: f64,
    pub y_max: f64,
}

impl Bounds {
    fn from_points(points: &[[f64; 2]], expand: f64) -> Self {
        let mut b = Self {
            x_min: f64::INFINITY,
            y_min: f64::INFINITY,
            x_max: f64::NEG_INFINITY,
            y_max: f64::NEG_INFINITY,
        };
        for p in points {
            b.x_min = b.x_min.min(p[0]);
            b.y_min = b.y_min.min(p[1]);
            b.x_max = b.x_max.max(p[0]);
            b.y_max = b.y_max.max(p[1]);
        }
        if !b.x_min.is_finite() {
            b = Self {
                x_min: 0.0,
                y_min: 0.0,
                x_max: 0.0,
                y_max: 0.0,
            };
        }
        Self {
            x_min: b.x_min - expand,
            y_min: b.y_min - expand,
            x_max: b.x_max + expand,
            y_max: b.y_max + expand,
        }
    }
}

/// Text measurement supplied by the caller: the portable
/// planner shapes captions through this trait and never
/// touches font bytes itself. Returning `None` names the
/// failure precisely — no font (`font_metrics`) or no glyph
/// for a character (`glyph`) — before any surface exists.
pub trait TextMeasurer {
    /// Ascent/descent above/below the baseline, in pixels at
    /// `size_px`, for `font_id`.
    fn font_metrics(&self, font_id: &str, size_px: f64) -> Option<FontMetrics>;
    /// Glyph id and advance width in pixels for one character.
    fn glyph(&self, font_id: &str, ch: char, size_px: f64) -> Option<GlyphMetric>;
}

/// Global metrics of one font at one size, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FontMetrics {
    /// Distance from the baseline up to the alignment top.
    pub ascent_px: f64,
    /// Distance from the baseline down to the alignment bottom.
    pub descent_px: f64,
}

/// One glyph's horizontal metric at one size, in pixels.
/// Advances stay exact `f64` pixels through the plan; only a
/// rasterizer may round them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlyphMetric {
    pub glyph_id: u32,
    pub advance_px: f64,
}

impl VectorRecipe {
    /// Pure validation of the whole document: schema, clock
    /// and canvas budgets, registry uniqueness, reference
    /// resolution, group acyclicity, per-layer field checks,
    /// morph topology and the bounded-subdivision probe.
    /// Font *availability* is not decidable here (the recipe
    /// names fonts; bytes live with the caller) — [`plan`]
    /// rejects a missing font at the referencing caption,
    /// still before any output surface exists.
    pub fn validate(&self) -> Result<(), VectorError> {
        if self.schema != SCHEMA {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!("schema {:?} is not {SCHEMA:?}", self.schema),
                "schema",
            ));
        }
        if self.id.is_empty() {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                "recipe id is empty",
                "id",
            ));
        }
        for (name, px) in [
            ("canvas.width_px", self.canvas.width_px),
            ("canvas.height_px", self.canvas.height_px),
        ] {
            if px == 0 || px > MAX_CANVAS_PX {
                return Err(VectorError::new(
                    INVALID_VECTOR_RECIPE,
                    format!("canvas dimension {px} is outside 1..={MAX_CANVAS_PX}"),
                    name,
                ));
            }
        }
        let rate = self.clock.frame_rate;
        if rate.numerator == 0
            || rate.denominator == 0
            || rate.numerator > crate::film::MAX_RATE_COMPONENT
            || rate.denominator > crate::film::MAX_RATE_COMPONENT
        {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "frame rate {}/{} is not a bounded rational",
                    rate.numerator, rate.denominator
                ),
                "clock.frame_rate",
            ));
        }
        if self.clock.frames == 0 || self.clock.frames > MAX_FRAMES {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "frame count {} is outside 1..={MAX_FRAMES}",
                    self.clock.frames
                ),
                "clock.frames",
            ));
        }
        if !self.limits.flatten_tolerance_px.is_finite() || self.limits.flatten_tolerance_px <= 0.0
        {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                "flatten tolerance is not positive",
                "limits.flatten_tolerance_px",
            ));
        }
        if self.layers.len() > MAX_LAYERS {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "recipe declares {} layers, budget is {MAX_LAYERS}",
                    self.layers.len()
                ),
                "layers",
            ));
        }
        if self.groups.len() > MAX_GROUPS {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "recipe declares {} groups, budget is {MAX_GROUPS}",
                    self.groups.len()
                ),
                "groups",
            ));
        }
        // Registries: uniqueness within each namespace.
        let mut font_ids: HashSet<&str> = HashSet::new();
        for (i, font) in self.fonts.iter().enumerate() {
            if font.id.is_empty() || !font_ids.insert(font.id.as_str()) {
                return Err(VectorError::new(
                    DUPLICATE_ID,
                    format!("font id {:?} is empty or repeated", font.id),
                    format!("fonts[{i}].id"),
                ));
            }
        }
        let mut group_index: HashMap<&str, usize> = HashMap::new();
        for (i, group) in self.groups.iter().enumerate() {
            if group.id.is_empty() || group_index.contains_key(group.id.as_str()) {
                return Err(VectorError::new(
                    DUPLICATE_ID,
                    format!("group id {:?} is empty or repeated", group.id),
                    format!("groups[{i}].id"),
                ));
            }
            group_index.insert(group.id.as_str(), i);
        }
        let mut layer_index: HashMap<&str, usize> = HashMap::new();
        for (i, layer) in self.layers.iter().enumerate() {
            if layer.id().is_empty() || layer_index.contains_key(layer.id()) {
                return Err(VectorError::new(
                    DUPLICATE_ID,
                    format!("layer id {:?} is empty or repeated", layer.id()),
                    format!("layers[{i}].id"),
                ));
            }
            layer_index.insert(layer.id(), i);
        }
        // Per-layer field checks (paths carry their index).
        for (i, layer) in self.layers.iter().enumerate() {
            self.validate_layer(i, layer, &font_ids)?;
        }
        for (i, group) in self.groups.iter().enumerate() {
            group
                .transform
                .check_finite(&format!("groups[{i}].transform"))?;
            if let Some(clip) = &group.clip {
                let field = format!("groups[{i}].clip");
                clip.check_finite(&field)?;
                flatten_path(
                    clip,
                    self.limits.flatten_tolerance_px,
                    self.limits.max_subdivision_depth,
                    &field,
                )?;
            }
        }
        // Reference resolution + cycle check over the group graph.
        self.check_refs(&group_index, &layer_index)?;
        let mut state: HashMap<&str, u8> = HashMap::new();
        for group in &self.groups {
            self.visit_group(&group.id, &group_index, &mut state)?;
        }
        Ok(())
    }

    fn validate_layer(
        &self,
        i: usize,
        layer: &LayerDef,
        font_ids: &HashSet<&str>,
    ) -> Result<(), VectorError> {
        let base = format!("layers[{i}]");
        layer
            .transform()
            .check_finite(&format!("{base}.transform"))?;
        let (tol, depth) = (
            self.limits.flatten_tolerance_px,
            self.limits.max_subdivision_depth,
        );
        match layer {
            LayerDef::Path {
                path,
                morph,
                fill,
                stroke,
                clip,
                ..
            } => {
                let field = format!("{base}.path");
                path.check_finite(&field)?;
                flatten_path(path, tol, depth, &field)?;
                if let Some(morph) = morph {
                    let mfield = format!("{base}.morph");
                    self.check_window(morph.start_frame, morph.end_frame, &mfield)?;
                    morph.to.check_finite(&format!("{mfield}.to"))?;
                    flatten_path(&morph.to, tol, depth, &format!("{mfield}.to"))?;
                    // Fixed-topology check at both ends of the window.
                    interpolate_path(path, &morph.to, 0.0, &format!("{mfield}.to"))?;
                    interpolate_path(path, &morph.to, 1.0, &format!("{mfield}.to"))?;
                }
                if let Some(fill) = fill {
                    fill.check(&format!("{base}.fill"))?;
                }
                if let Some(stroke) = stroke {
                    stroke.check(&format!("{base}.stroke"))?;
                }
                if let Some(clip) = clip {
                    let field = format!("{base}.clip");
                    clip.check_finite(&field)?;
                    flatten_path(clip, tol, depth, &field)?;
                }
            }
            LayerDef::Ellipse {
                center,
                radii,
                rotation_deg,
                fill,
                stroke,
                ..
            } => {
                for (name, p) in [("center", *center), ("radii", *radii)] {
                    if !p[0].is_finite() || !p[1].is_finite() {
                        return Err(VectorError::new(
                            INVALID_VECTOR_RECIPE,
                            format!("ellipse {name} is not finite"),
                            format!("{base}.{name}"),
                        ));
                    }
                }
                if radii[0] <= 0.0 || radii[1] <= 0.0 {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        "ellipse radii must be positive",
                        format!("{base}.radii"),
                    ));
                }
                if !rotation_deg.is_finite() {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        "ellipse rotation is not finite",
                        format!("{base}.rotation_deg"),
                    ));
                }
                if let Some(fill) = fill {
                    fill.check(&format!("{base}.fill"))?;
                }
                if let Some(stroke) = stroke {
                    stroke.check(&format!("{base}.stroke"))?;
                }
            }
            LayerDef::Caption {
                anchor,
                text,
                font_id,
                size_px,
                tracking_px,
                fill,
                overrides,
                ..
            } => {
                if !anchor[0].is_finite() || !anchor[1].is_finite() {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        "caption anchor is not finite",
                        format!("{base}.anchor"),
                    ));
                }
                if !font_ids.contains(font_id.as_str()) {
                    return Err(VectorError::new(
                        UNKNOWN_REFERENCE,
                        format!("font {font_id:?} is not declared in fonts"),
                        format!("{base}.font_id"),
                    ));
                }
                if !size_px.is_finite() || *size_px <= 0.0 {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        format!("caption size {size_px} is not positive"),
                        format!("{base}.size_px"),
                    ));
                }
                if !tracking_px.is_finite() {
                    return Err(VectorError::new(
                        INVALID_VECTOR_RECIPE,
                        "caption tracking is not finite",
                        format!("{base}.tracking_px"),
                    ));
                }
                fill.check(&format!("{base}.fill"))?;
                let check_text = |text: &str, field: String| -> Result<(), VectorError> {
                    if text.chars().count() > MAX_TEXT_CHARS {
                        return Err(VectorError::new(
                            INVALID_VECTOR_RECIPE,
                            format!("caption text exceeds {MAX_TEXT_CHARS} characters"),
                            field,
                        ));
                    }
                    Ok(())
                };
                check_text(text, format!("{base}.text"))?;
                let mut windows: Vec<(u32, u32)> = Vec::new();
                for (j, over) in overrides.iter().enumerate() {
                    let ofield = format!("{base}.overrides[{j}]");
                    self.check_window(over.start_frame, over.end_frame, &ofield)?;
                    check_text(&over.text, format!("{ofield}.text"))?;
                    windows.push((over.start_frame, over.end_frame));
                }
                windows.sort();
                for w in windows.windows(2) {
                    if w[1].0 < w[0].1 {
                        return Err(VectorError::new(
                            INVALID_VECTOR_RECIPE,
                            "caption override windows overlap",
                            format!("{base}.overrides"),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn check_window(&self, start: u32, end: u32, field: &str) -> Result<(), VectorError> {
        if start >= end || end > self.clock.frames {
            return Err(VectorError::new(
                INVALID_VECTOR_RECIPE,
                format!(
                    "window [{start}, {end}) is empty or outside the clock [0, {})",
                    self.clock.frames
                ),
                field,
            ));
        }
        Ok(())
    }

    /// Shallow reference resolution over `root` and every
    /// group's children — deliberately non-recursive, so a
    /// cyclic group graph reaches the cycle check below
    /// instead of recursing forever here.
    fn check_refs(
        &self,
        group_index: &HashMap<&str, usize>,
        layer_index: &HashMap<&str, usize>,
    ) -> Result<(), VectorError> {
        let mut lists: Vec<(String, &Vec<NodeRef>)> = vec![("root".into(), &self.root)];
        for (gi, group) in self.groups.iter().enumerate() {
            lists.push((format!("groups[{gi}].children"), &group.children));
        }
        for (field, refs) in lists {
            for (j, node) in refs.iter().enumerate() {
                let nfield = format!("{field}[{j}]");
                match node {
                    NodeRef::Layer { id } => {
                        if !layer_index.contains_key(id.as_str()) {
                            return Err(VectorError::new(
                                UNKNOWN_REFERENCE,
                                format!("layer {id:?} is not declared"),
                                format!("{nfield}.id"),
                            ));
                        }
                    }
                    NodeRef::Group { id } => {
                        if !group_index.contains_key(id.as_str()) {
                            return Err(VectorError::new(
                                UNKNOWN_REFERENCE,
                                format!("group {id:?} is not declared"),
                                format!("{nfield}.id"),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn visit_group<'a>(
        &'a self,
        id: &'a str,
        group_index: &HashMap<&'a str, usize>,
        state: &mut HashMap<&'a str, u8>,
    ) -> Result<(), VectorError> {
        match state.get(id).copied().unwrap_or(0) {
            2 => return Ok(()),
            1 => {
                return Err(VectorError::new(
                    CYCLIC_GROUP,
                    format!("group {id:?} contains itself"),
                    format!("groups[{}].children", group_index[id]),
                ));
            }
            _ => {}
        }
        state.insert(id, 1);
        let gi = group_index[id];
        for (j, child) in self.groups[gi].children.iter().enumerate() {
            if let NodeRef::Group { id: child_id } = child {
                if state.get(child_id.as_str()).copied().unwrap_or(0) == 1 {
                    return Err(VectorError::new(
                        CYCLIC_GROUP,
                        format!("group {child_id:?} closes a cycle through group {id:?}"),
                        format!("groups[{gi}].children[{j}]"),
                    ));
                }
                self.visit_group(child_id, group_index, state)?;
            }
        }
        state.insert(id, 2);
        Ok(())
    }
}

/// One shaped glyph placement in caption layer-local pixels:
/// the pen position before this glyph and its advance.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GlyphPlacement {
    pub glyph_id: u32,
    /// Pen x offset from the run start (layer-local).
    pub x_px: f64,
    pub advance_px: f64,
}

/// Identity of one reusable glyph: font, glyph and size.
/// The diff reports these so callers can keep atlas entries
/// for reused glyphs instead of reshaping them.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct GlyphKey {
    pub font_id: String,
    pub glyph_id: u32,
    /// `size_px.to_bits()` — exact, no float equality games.
    pub size_bits: u64,
}

/// What one frame of a plan draws, fully resolved: composed
/// world transform, layer-local flattened geometry, clips
/// already carried into layer space, and world bounds.
/// Equality of two `FrameLayer`s is the reuse test.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FrameLayerKind {
    /// Flattened path geometry (morph applied at the frame).
    Path {
        segments: Vec<Segment>,
        fill: Option<Paint>,
        stroke: Option<StrokeDef>,
    },
    /// Ellipse geometry plus its exact parameters (a renderer
    /// may draw the true curve; bounds come from `segments`).
    Ellipse {
        segments: Vec<Segment>,
        center: [f64; 2],
        radii: [f64; 2],
        rotation_deg: f64,
        fill: Option<Paint>,
        stroke: Option<StrokeDef>,
        /// Projected anchor: the ellipse centre in world
        /// pixels. The render check bounds its on-screen
        /// error to one output pixel.
        anchor_world: [f64; 2],
    },
    /// Shaped caption run at this frame.
    Caption {
        /// Baseline anchor in layer-local pixels (before the
        /// alignment offset, which `glyphs.x_px` already carries).
        anchor_local: [f64; 2],
        glyphs: Vec<GlyphPlacement>,
        /// World position of the run's baseline origin (pen
        /// start after alignment) and of the point past the
        /// last glyph on the same baseline.
        baseline_origin: [f64; 2],
        baseline_end: [f64; 2],
        fill: Paint,
        font_id: String,
        size_px: f64,
    },
}

/// One resolved layer of one frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FrameLayer {
    pub id: String,
    /// Composed world transform (groups ∘ layer).
    pub transform: Affine2,
    /// World bounds, expanded by half the stroke width in
    /// world scale when stroked (declared estimate).
    pub bounds: Bounds,
    /// Clip polygons in layer-local coordinates, outermost
    /// first; a renderer pushes them in order.
    pub clips: Vec<Vec<Segment>>,
    pub kind: FrameLayerKind,
}

/// One sampled frame of a plan: a pure function of its index.
// Serialize-only, like the film clock-range reading it mirrors:
// `time` is the shared `TimeFraction`, which intentionally has
// no deserialization or JSON Schema (a reading is an output).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FramePlan {
    pub frame: u32,
    /// Exact start instant of the frame on the shared clock.
    pub time: TimeFraction,
    /// Layers in draw order.
    pub layers: Vec<FrameLayer>,
}

/// Deterministic cost estimate computed at plan time. Every
/// figure is arithmetic over declared data (never measured
/// timing): `estimated_bytes` is `total_pixels * 4` for an
/// RGBA8 surface per frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CostEstimate {
    pub frames: u32,
    pub pixels_per_frame: u64,
    pub total_pixels: u64,
    pub layer_count: u32,
    /// Largest per-frame flattened segment count (morph ends
    /// evaluated, ellipse tessellation included).
    pub max_segments_per_frame: u64,
    /// Largest per-frame shaped glyph count.
    pub max_glyphs_per_frame: u64,
    pub estimated_bytes: u64,
}

/// What changed between two plans of one recipe, and what a
/// renderer can therefore reuse unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReuseReport {
    /// Frames whose resolved layers differ (or that exist in
    /// only one plan), in order.
    pub affected_frames: Vec<u32>,
    /// Number of affected outputs: one per affected frame.
    pub affected_outputs: u32,
    /// Layers identical in every compared frame, in draw order.
    pub reused_layer_ids: Vec<String>,
    /// Glyphs shaped by both plans.
    pub reused_glyphs: Vec<GlyphKey>,
    /// Glyphs shaped only by the other plan.
    pub added_glyphs: Vec<GlyphKey>,
    /// Glyphs shaped only by this plan.
    pub removed_glyphs: Vec<GlyphKey>,
    /// World simulation steps the change required. A vector
    /// plan steps no world, so this is structurally zero —
    /// reported, never omitted, so "zero" is evidence.
    pub new_world_simulation_steps: u64,
    pub frames_compared: u32,
}

#[derive(Debug)]
struct ShapedText {
    glyphs: Vec<GlyphPlacement>,
    total_width_px: f64,
    ascent_px: f64,
    descent_px: f64,
}

#[derive(Debug)]
enum ResolvedKind {
    Path {
        path: PathDef,
        morph: Option<MorphDef>,
        fill: Option<Paint>,
        stroke: Option<StrokeDef>,
    },
    Ellipse {
        segments: Vec<Segment>,
        center: [f64; 2],
        radii: [f64; 2],
        rotation_deg: f64,
        fill: Option<Paint>,
        stroke: Option<StrokeDef>,
    },
    Caption {
        anchor: [f64; 2],
        align: CaptionAlign,
        fill: Paint,
        font_id: String,
        size_px: f64,
        base: ShapedText,
        overrides: Vec<(u32, u32, ShapedText)>,
    },
}

#[derive(Debug)]
struct ResolvedEntry {
    id: String,
    recipe_index: usize,
    world: Affine2,
    /// Clips pre-carried into layer-local space.
    clips_local: Vec<Vec<Segment>>,
    kind: ResolvedKind,
}

/// A portable, device-free plan of one recipe. Everything a
/// renderer needs is in [`sample`](Self::sample); everything a
/// caller needs to reason about cost, identity and reuse is
/// in the public fields and [`diff`](Self::diff).
#[derive(Debug)]
pub struct VectorPlan {
    pub recipe_id: String,
    pub version: u32,
    pub canvas: CanvasSize,
    pub clock: VectorClock,
    /// Layer ids in draw order (reachable layers only).
    pub layer_ids: Vec<String>,
    pub cost: CostEstimate,
    limits: VectorLimits,
    entries: Vec<ResolvedEntry>,
}

fn shape_text(
    measurer: &dyn TextMeasurer,
    font_id: &str,
    size_px: f64,
    tracking_px: f64,
    text: &str,
    font_field: &str,
    text_field: &str,
) -> Result<ShapedText, VectorError> {
    let metrics = measurer.font_metrics(font_id, size_px).ok_or_else(|| {
        VectorError::new(
            MISSING_FONT,
            format!("font {font_id:?} is not available to the measurer"),
            font_field,
        )
    })?;
    let mut glyphs = Vec::new();
    let mut x = 0.0_f64;
    for ch in text.chars() {
        let g = measurer.glyph(font_id, ch, size_px).ok_or_else(|| {
            VectorError::new(
                MISSING_GLYPH,
                format!("character {ch:?} has no glyph in font {font_id:?}"),
                text_field,
            )
        })?;
        glyphs.push(GlyphPlacement {
            glyph_id: g.glyph_id,
            x_px: x,
            advance_px: g.advance_px,
        });
        x += g.advance_px + tracking_px;
    }
    // Tracking separates glyphs; it does not trail the run.
    let total = glyphs.last().map_or(0.0, |g| g.x_px + g.advance_px);
    Ok(ShapedText {
        glyphs,
        total_width_px: total,
        ascent_px: metrics.ascent_px,
        descent_px: metrics.descent_px,
    })
}

/// Builds the portable plan of `recipe` through `measurer`.
/// Pure: validates, resolves the group tree, composes parent
/// transforms, shapes every caption text (base and overrides)
/// and estimates cost — drawing nothing, allocating no output
/// surface and starting no device. Missing font/glyph,
/// subdivision overflow and degenerate clip transforms are
/// rejected here, at their exact field.
pub fn plan(recipe: &VectorRecipe, measurer: &dyn TextMeasurer) -> Result<VectorPlan, VectorError> {
    recipe.validate()?;
    let group_index: HashMap<&str, usize> = recipe
        .groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.as_str(), i))
        .collect();
    let layer_index: HashMap<&str, usize> = recipe
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| (l.id(), i))
        .collect();
    let mut entries: Vec<ResolvedEntry> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut clips_stack: Vec<(Affine2, Vec<Segment>)> = Vec::new();
    // The traversal state (indexes, clip stack, output, seen
    // set) is the walk's context; bundling it would hide the
    // recursion contract it documents.
    #[allow(clippy::too_many_arguments)]
    fn walk<'a>(
        recipe: &'a VectorRecipe,
        measurer: &dyn TextMeasurer,
        group_index: &HashMap<&'a str, usize>,
        layer_index: &HashMap<&'a str, usize>,
        refs: &'a [NodeRef],
        parent_world: Affine2,
        clips_stack: &mut Vec<(Affine2, Vec<Segment>)>,
        entries: &mut Vec<ResolvedEntry>,
        seen: &mut HashSet<&'a str>,
    ) -> Result<(), VectorError> {
        for node in refs {
            match node {
                NodeRef::Group { id } => {
                    let group = &recipe.groups[group_index[id.as_str()]];
                    let world = parent_world.compose(group.transform);
                    let pushed = if let Some(clip) = &group.clip {
                        let gi = group_index[id.as_str()];
                        let segs = flatten_path(
                            clip,
                            recipe.limits.flatten_tolerance_px,
                            recipe.limits.max_subdivision_depth,
                            &format!("groups[{gi}].clip"),
                        )?;
                        clips_stack.push((world, segs));
                        true
                    } else {
                        false
                    };
                    walk(
                        recipe,
                        measurer,
                        group_index,
                        layer_index,
                        &group.children,
                        world,
                        clips_stack,
                        entries,
                        seen,
                    )?;
                    if pushed {
                        clips_stack.pop();
                    }
                }
                NodeRef::Layer { id } => {
                    if !seen.insert(id.as_str()) {
                        return Err(VectorError::new(
                            DUPLICATE_ID,
                            format!("layer {id:?} is reachable twice in the draw tree"),
                            "root",
                        ));
                    }
                    let li = layer_index[id.as_str()];
                    let layer = &recipe.layers[li];
                    let world = parent_world.compose(layer.transform());
                    // Carry every active clip into layer space.
                    let inv = world.inverse();
                    let mut clips_local: Vec<Vec<Segment>> = Vec::new();
                    for (clip_world, segs) in clips_stack.iter() {
                        match inv {
                            Some(inv) => {
                                let m = inv.compose(*clip_world);
                                clips_local.push(
                                    segs.iter()
                                        .map(|s| Segment {
                                            from: m.apply(s.from),
                                            to: m.apply(s.to),
                                        })
                                        .collect(),
                                );
                            }
                            None => {
                                return Err(VectorError::new(
                                    INVALID_VECTOR_RECIPE,
                                    "layer transform is degenerate and cannot carry its clips",
                                    format!("layers[{li}].transform"),
                                ));
                            }
                        }
                    }
                    // The layer's own clip is declared in layer
                    // space already, so it appends innermost.
                    if let LayerDef::Path {
                        clip: Some(clip), ..
                    } = layer
                    {
                        let segs = flatten_path(
                            clip,
                            recipe.limits.flatten_tolerance_px,
                            recipe.limits.max_subdivision_depth,
                            &format!("layers[{li}].clip"),
                        )?;
                        clips_local.push(segs);
                    }
                    let kind = resolve_kind(recipe, measurer, layer, li)?;
                    entries.push(ResolvedEntry {
                        id: id.clone(),
                        recipe_index: li,
                        world,
                        clips_local,
                        kind,
                    });
                }
            }
        }
        Ok(())
    }
    walk(
        recipe,
        measurer,
        &group_index,
        &layer_index,
        &recipe.root,
        Affine2::IDENTITY,
        &mut clips_stack,
        &mut entries,
        &mut seen,
    )?;
    // Cost: analytic over declared data (morph ends included).
    let mut max_segments: u64 = 0;
    let mut max_glyphs: u64 = 0;
    for entry in &entries {
        match &entry.kind {
            ResolvedKind::Path { path, morph, .. } => {
                let f0 = flatten_path(
                    path,
                    recipe.limits.flatten_tolerance_px,
                    recipe.limits.max_subdivision_depth,
                    "path",
                )?;
                let mut n = f0.len() as u64;
                if let Some(m) = morph {
                    let f1 = flatten_path(
                        &m.to,
                        recipe.limits.flatten_tolerance_px,
                        recipe.limits.max_subdivision_depth,
                        "morph.to",
                    )?;
                    n = n.max(f1.len() as u64);
                }
                max_segments += n;
            }
            ResolvedKind::Ellipse { segments, .. } => {
                max_segments += segments.len() as u64;
            }
            ResolvedKind::Caption {
                base, overrides, ..
            } => {
                let mut n = base.glyphs.len() as u64;
                for (_, _, s) in overrides {
                    n = n.max(s.glyphs.len() as u64);
                }
                max_glyphs += n;
            }
        }
    }
    let pixels_per_frame = u64::from(recipe.canvas.width_px) * u64::from(recipe.canvas.height_px);
    let total_pixels = pixels_per_frame * u64::from(recipe.clock.frames);
    Ok(VectorPlan {
        recipe_id: recipe.id.clone(),
        version: recipe.version,
        canvas: recipe.canvas,
        clock: recipe.clock,
        layer_ids: entries.iter().map(|e| e.id.clone()).collect(),
        cost: CostEstimate {
            frames: recipe.clock.frames,
            pixels_per_frame,
            total_pixels,
            layer_count: entries.len() as u32,
            max_segments_per_frame: max_segments,
            max_glyphs_per_frame: max_glyphs,
            estimated_bytes: total_pixels * 4,
        },
        limits: recipe.limits,
        entries,
    })
}

fn resolve_kind(
    recipe: &VectorRecipe,
    measurer: &dyn TextMeasurer,
    layer: &LayerDef,
    li: usize,
) -> Result<ResolvedKind, VectorError> {
    let base = format!("layers[{li}]");
    match layer {
        LayerDef::Path {
            path,
            morph,
            fill,
            stroke,
            ..
        } => Ok(ResolvedKind::Path {
            path: path.clone(),
            morph: morph.clone(),
            fill: fill.clone(),
            stroke: *stroke,
        }),
        LayerDef::Ellipse {
            center,
            radii,
            rotation_deg,
            fill,
            stroke,
            ..
        } => Ok(ResolvedKind::Ellipse {
            segments: ellipse_segments(*center, *radii, *rotation_deg),
            center: *center,
            radii: *radii,
            rotation_deg: *rotation_deg,
            fill: fill.clone(),
            stroke: *stroke,
        }),
        LayerDef::Caption {
            anchor,
            align,
            text,
            font_id,
            size_px,
            tracking_px,
            fill,
            overrides,
            ..
        } => {
            let font_field = format!("{base}.font_id");
            let base_shaped = shape_text(
                measurer,
                font_id,
                *size_px,
                *tracking_px,
                text,
                &font_field,
                &format!("{base}.text"),
            )?;
            let mut shaped_overrides = Vec::new();
            for (j, over) in overrides.iter().enumerate() {
                let s = shape_text(
                    measurer,
                    font_id,
                    *size_px,
                    *tracking_px,
                    &over.text,
                    &font_field,
                    &format!("{base}.overrides[{j}].text"),
                )?;
                shaped_overrides.push((over.start_frame, over.end_frame, s));
            }
            let _ = recipe;
            Ok(ResolvedKind::Caption {
                anchor: *anchor,
                align: *align,
                fill: fill.clone(),
                font_id: font_id.clone(),
                size_px: *size_px,
                base: base_shaped,
                overrides: shaped_overrides,
            })
        }
    }
}

fn morph_t(morph: &MorphDef, frame: u32) -> f64 {
    if frame < morph.start_frame {
        0.0
    } else if frame + 1 >= morph.end_frame || morph.end_frame - morph.start_frame <= 1 {
        1.0
    } else {
        (frame - morph.start_frame) as f64 / (morph.end_frame - 1 - morph.start_frame) as f64
    }
}

fn world_bounds(world: Affine2, local_segments: &[Segment], stroke: Option<StrokeDef>) -> Bounds {
    let expand = stroke.map_or(0.0, |s| s.width_px * 0.5) * world.max_scale();
    let mut points: Vec<[f64; 2]> = Vec::with_capacity(local_segments.len() * 2);
    for seg in local_segments {
        points.push(world.apply(seg.from));
        points.push(world.apply(seg.to));
    }
    Bounds::from_points(&points, expand)
}

impl VectorPlan {
    /// Samples one frame: morphs applied, caption overrides
    /// resolved for the frame, bounds and baselines in world
    /// pixels. A pure function of `frame` — seeking backwards
    /// and forwards answers identically, because nothing is
    /// accumulated and no playback state exists.
    pub fn sample(&self, frame: u32) -> Result<FramePlan, VectorError> {
        if frame >= self.clock.frames {
            return Err(VectorError::new(
                FRAME_OUT_OF_RANGE,
                format!("frame {frame} is outside [0, {})", self.clock.frames),
                "frame",
            ));
        }
        let mut layers = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let kind = match &entry.kind {
                ResolvedKind::Path {
                    path,
                    morph,
                    fill,
                    stroke,
                } => {
                    let current = match morph {
                        Some(m) => interpolate_path(
                            path,
                            &m.to,
                            morph_t(m, frame),
                            &format!("layers[{}].morph.to", entry.recipe_index),
                        )?,
                        None => path.clone(),
                    };
                    let segments = flatten_path(
                        &current,
                        self.limits.flatten_tolerance_px,
                        self.limits.max_subdivision_depth,
                        &format!("layers[{}].path", entry.recipe_index),
                    )?;
                    FrameLayerKind::Path {
                        segments,
                        fill: fill.clone(),
                        stroke: *stroke,
                    }
                }
                ResolvedKind::Ellipse {
                    segments,
                    center,
                    radii,
                    rotation_deg,
                    fill,
                    stroke,
                } => FrameLayerKind::Ellipse {
                    segments: segments.clone(),
                    center: *center,
                    radii: *radii,
                    rotation_deg: *rotation_deg,
                    fill: fill.clone(),
                    stroke: *stroke,
                    anchor_world: entry.world.apply(*center),
                },
                ResolvedKind::Caption {
                    anchor,
                    align,
                    fill,
                    font_id,
                    size_px,
                    base,
                    overrides,
                    ..
                } => {
                    let shaped: &ShapedText = overrides
                        .iter()
                        .find(|(start, end, _)| frame >= *start && frame < *end)
                        .map_or(base, |(_, _, s)| s);
                    let offset = match align {
                        CaptionAlign::Start => 0.0,
                        CaptionAlign::Center => -shaped.total_width_px * 0.5,
                        CaptionAlign::End => -shaped.total_width_px,
                    };
                    let baseline_origin = entry.world.apply([anchor[0] + offset, anchor[1]]);
                    let baseline_end = entry
                        .world
                        .apply([anchor[0] + offset + shaped.total_width_px, anchor[1]]);
                    let mut glyphs = shaped.glyphs.clone();
                    for g in &mut glyphs {
                        g.x_px += offset;
                    }
                    FrameLayerKind::Caption {
                        anchor_local: *anchor,
                        glyphs,
                        baseline_origin,
                        baseline_end,
                        fill: fill.clone(),
                        font_id: font_id.clone(),
                        size_px: *size_px,
                    }
                }
            };
            let bounds = match (&entry.kind, &kind) {
                (
                    _,
                    FrameLayerKind::Path {
                        segments, stroke, ..
                    },
                )
                | (
                    _,
                    FrameLayerKind::Ellipse {
                        segments, stroke, ..
                    },
                ) => world_bounds(entry.world, segments, *stroke),
                (
                    ResolvedKind::Caption {
                        anchor,
                        align,
                        base,
                        overrides,
                        ..
                    },
                    FrameLayerKind::Caption { .. },
                ) => {
                    let shaped: &ShapedText = overrides
                        .iter()
                        .find(|(start, end, _)| frame >= *start && frame < *end)
                        .map_or(base, |(_, _, s)| s);
                    let offset = match align {
                        CaptionAlign::Start => 0.0,
                        CaptionAlign::Center => -shaped.total_width_px * 0.5,
                        CaptionAlign::End => -shaped.total_width_px,
                    };
                    let x0 = anchor[0] + offset;
                    let x1 = x0 + shaped.total_width_px;
                    let corners = [
                        entry.world.apply([x0, anchor[1] - shaped.ascent_px]),
                        entry.world.apply([x1, anchor[1] - shaped.ascent_px]),
                        entry.world.apply([x0, anchor[1] + shaped.descent_px]),
                        entry.world.apply([x1, anchor[1] + shaped.descent_px]),
                    ];
                    Bounds::from_points(&corners, 0.0)
                }
                _ => Bounds {
                    x_min: 0.0,
                    y_min: 0.0,
                    x_max: 0.0,
                    y_max: 0.0,
                },
            };
            layers.push(FrameLayer {
                id: entry.id.clone(),
                transform: entry.world,
                bounds,
                clips: entry.clips_local.clone(),
                kind,
            });
        }
        Ok(FramePlan {
            frame,
            time: self.clock.time_at(frame),
            layers,
        })
    }

    /// Accounts a revision: which frames and layers changed,
    /// which glyphs are reused, and the (structural) zero new
    /// world simulation steps. Both plans must share canvas
    /// and frame rate; frame counts may differ (the tail is
    /// affected). Comparing samples is exact: a layer counts
    /// as reused only if it is identical in every compared
    /// frame.
    pub fn diff(&self, other: &VectorPlan) -> Result<ReuseReport, VectorError> {
        if self.canvas != other.canvas {
            return Err(VectorError::plain(
                INVALID_VECTOR_RECIPE,
                "plans declare different canvases and cannot be diffed",
            )
            .with_field("canvas"));
        }
        if self.clock.frame_rate != other.clock.frame_rate {
            return Err(VectorError::plain(
                INVALID_VECTOR_RECIPE,
                "plans declare different frame rates and cannot be diffed",
            )
            .with_field("clock.frame_rate"));
        }
        let compared = self.clock.frames.min(other.clock.frames);
        let total = self.clock.frames.max(other.clock.frames);
        let mut affected: Vec<u32> = Vec::new();
        let mut reused: BTreeSet<String> = self
            .layer_ids
            .iter()
            .filter(|id| other.layer_ids.contains(id))
            .cloned()
            .collect();
        let mut glyphs_self: BTreeSet<GlyphKey> = BTreeSet::new();
        let mut glyphs_other: BTreeSet<GlyphKey> = BTreeSet::new();
        let collect = |plan: &VectorPlan, set: &mut BTreeSet<GlyphKey>| {
            for entry in &plan.entries {
                if let ResolvedKind::Caption {
                    font_id,
                    size_px,
                    base,
                    overrides,
                    ..
                } = &entry.kind
                {
                    let key = |g: &GlyphPlacement| GlyphKey {
                        font_id: font_id.clone(),
                        glyph_id: g.glyph_id,
                        size_bits: size_px.to_bits(),
                    };
                    for g in &base.glyphs {
                        set.insert(key(g));
                    }
                    for (_, _, s) in overrides {
                        for g in &s.glyphs {
                            set.insert(key(g));
                        }
                    }
                }
            }
        };
        collect(self, &mut glyphs_self);
        collect(other, &mut glyphs_other);
        for frame in 0..total {
            if frame >= compared {
                affected.push(frame);
                continue;
            }
            let a = self.sample(frame)?;
            let b = other.sample(frame)?;
            if a.layers != b.layers {
                affected.push(frame);
                let by_id_b: HashMap<&str, &FrameLayer> =
                    b.layers.iter().map(|l| (l.id.as_str(), l)).collect();
                for la in &a.layers {
                    match by_id_b.get(la.id.as_str()) {
                        Some(lb) if *lb == la => {}
                        _ => {
                            reused.remove(&la.id);
                        }
                    }
                }
            }
        }
        let reused_glyphs: Vec<GlyphKey> =
            glyphs_self.intersection(&glyphs_other).cloned().collect();
        let added_glyphs: Vec<GlyphKey> = glyphs_other.difference(&glyphs_self).cloned().collect();
        let removed_glyphs: Vec<GlyphKey> =
            glyphs_self.difference(&glyphs_other).cloned().collect();
        Ok(ReuseReport {
            affected_outputs: affected.len() as u32,
            affected_frames: affected,
            reused_layer_ids: self
                .layer_ids
                .iter()
                .filter(|id| reused.contains(*id))
                .cloned()
                .collect(),
            reused_glyphs,
            added_glyphs,
            removed_glyphs,
            new_world_simulation_steps: 0,
            frames_compared: compared,
        })
    }
}

impl VectorError {
    fn with_field(mut self, field: &str) -> Self {
        self.field = Some(field.to_string());
        self
    }
}

/// Declared rendering-device capability, without starting one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceInfo {
    /// Stable device identifier (`vello-cpu` for the shipped
    /// headless backend).
    pub device_id: String,
    /// Backend kind (`cpu-rasterizer`).
    pub backend: String,
    pub available: bool,
}

/// Probes the declared device. Without the `vector-render`
/// feature there is no device to start: the probe fails with
/// [`DEVICE_UNAVAILABLE`] at field `device`, while portable
/// planning above keeps working — the missing-device
/// diagnostic the recipe boundary promises.
#[cfg(feature = "vector-render")]
pub fn probe_device() -> Result<DeviceInfo, VectorError> {
    Ok(render::probe())
}

/// Feature-off probe: always the missing-device diagnostic.
#[cfg(not(feature = "vector-render"))]
pub fn probe_device() -> Result<DeviceInfo, VectorError> {
    Err(VectorError::new(
        DEVICE_UNAVAILABLE,
        "no vector rendering device is compiled in (enable the `vector-render` feature); portable planning needs none",
        "device",
    ))
}

/// The optional headless rasterizer (feature `vector-render`).
#[cfg(feature = "vector-render")]
pub mod render;
