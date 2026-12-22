//! Drawing holds on twos and threes (SAI-184): an
//! indexed sprite/drawing exposure track over a bounded
//! local atlas, with an independent full-rate camera
//! track and an offline playback sample.
//!
//! The world/output clock never changes: a recipe reuses
//! the shared film clock ([`crate::vector::VectorClock`]
//! over [`crate::film::FrameRate`]) at the full output
//! rate, so a drawing hold perturbs neither cuts nor
//! narration timing. What changes is only which drawing
//! an output frame exposes: each declared
//! [`ExposureSpan`] owns its drawing for `hold_frames`
//! consecutive outputs (on twos: 2, on threes: 3), and
//! nothing else may change the drawing. The camera track
//! is sampled independently at every output frame, and
//! the continuous background offset derives from it, so
//! camera and background keep advancing while a drawing
//! is held (AC2).
//!
//! First check (AC1): twelve drawings on twos over
//! outputs F0..24, then eight drawings on threes over
//! F24..48 — output `F` in `[0, 24)` exposes drawing
//! `floor(F / 2)` and output `F` in `[24, 48)` exposes
//! drawing `12 + floor((F - 24) / 3)`: 20 unique
//! drawings, 48 ordered outputs at 24 fps, 48 camera
//! positions. Sampling is a pure function of the recipe
//! and the frame integer, exactly like the SAI-179
//! vector plan and the SAI-183 character pose, so
//! repeated and backward seeks coincide.
//!
//! The recipe also declares the SAI-184 demonstrators:
//! an anticipation drawing ([`DrawingRole::Anticipation`])
//! held immediately before the action, a pivot
//! squash-and-stretch ([`SquashDef`]) applied only while
//! its drawing is exposed and reversible through its
//! affine inverse, and a camera speed accent
//! ([`SpeedAccentDef`]) — a declared frame window where
//! the measured camera speed rises while drawings may
//! stay on threes (AC2). Only the declared exposure
//! owns a drawing change; the camera and background
//! advance on every output regardless (AC2).
//!
//! Preflight (AC3) runs inside [`plan`] before any
//! frame is published: missing atlas slices, invalid
//! slice dimensions, zero or overflowing exposition
//! durations and excessive decoded bytes refuse with
//! stable codes and exact field paths. The module
//! performs no input/output at all — the atlas is a
//! bounded local descriptor of ids and rectangles, ids
//! that look like remote references are refused, and
//! the counters record `remote_resources_opened: 0` and
//! `host_launches: 0`: there is no per-frame host launch
//! and nothing remote is ever opened (AC3/AC4).
//!
//! [`plan`] returns the run-length schedule and the
//! estimated work per drawing reference (AC4): unique
//! drawings decode once, composites are estimated per
//! output, and reuse is counted, never performed by a
//! host. Replacing one held drawing through
//! [`HoldPlan::replace_span`] revises the recipe as a
//! new value and [`HoldPlan::diff`] proves that exactly
//! the replaced span's outputs go stale (AC4).
//!
//! This module is additive over SAI-179/SAI-183: it
//! reuses [`crate::vector::Affine2`] and
//! [`crate::vector::VectorClock`] read-only and changes
//! no line of `src/vector.rs` or `src/character2d.rs`.

use crate::film::{FrameRate, TimeFraction};
use crate::vector::{Affine2, VectorClock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Identifier of the drawing-holds recipe schema.
pub const SCHEMA: &str = "saiakera.drawing-holds.v1";
/// Reviewed recipe id under which discovery and MCP
/// publish this exposure track (SAI-156/183 pattern).
pub const RECIPE_ID: &str = "hold-drawings";
/// Installed descriptor this recipe binds to.
pub const DESCRIPTOR_ID: &str = "drawing-holds";
/// Stable code: the recipe document does not meet the
/// contract (schema, clock, budgets).
pub const INVALID_DRAWING_HOLDS_RECIPE: &str = "invalid_drawing_holds_recipe";
/// Stable code: a drawing references an atlas slice
/// that is not declared (AC3 preflight).
pub const MISSING_ATLAS_SLICE: &str = "missing_atlas_slice";
/// Stable code: a slice dimension is zero, outside the
/// atlas, or overflowing (AC3 preflight).
pub const INVALID_SLICE_DIMENSIONS: &str = "invalid_slice_dimensions";
/// Stable code: an exposure span declares zero frames
/// (AC3 preflight).
pub const INVALID_EXPOSURE_DURATION: &str = "invalid_exposure_duration";
/// Stable code: exposition durations overflow the
/// recipe clock (AC3 preflight).
pub const EXPOSURE_OVERFLOW: &str = "exposure_overflow";
/// Stable code: exposition durations undershoot the
/// recipe clock, leaving outputs without a drawing.
pub const EXPOSURE_UNDERFLOW: &str = "exposure_underflow";
/// Stable code: decoded atlas bytes exceed the budget
/// (AC3 preflight).
pub const DECODED_BYTES_EXCEEDED: &str = "decoded_bytes_exceeded";
/// Stable code: an identifier looks like a remote
/// reference; the atlas is a bounded local descriptor
/// and nothing remote is ever opened (AC3).
pub const REMOTE_REFERENCE_NOT_ALLOWED: &str = "remote_reference_not_allowed";
/// Stable code: a span, squash or replacement names a
/// drawing that is not declared.
pub const UNKNOWN_DRAWING: &str = "unknown_drawing";
/// Stable code: a slice, drawing or span identifier is
/// repeated.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// Stable code: the camera track is empty, unordered,
/// out of clock, or its accent window is invalid.
pub const INVALID_CAMERA_TRACK: &str = "invalid_camera_track";
/// Stable code: a squash declaration is unknown,
/// duplicated, non-finite, degenerate or unbounded.
pub const INVALID_SQUASH: &str = "invalid_squash";
/// Stable code: the requested frame is outside the
/// recipe clock.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// Stable code: no exposure span carries that index.
pub const UNKNOWN_SPAN: &str = "unknown_span";
/// Budget of atlas slices in one recipe.
pub const MAX_SLICES: usize = 1024;
/// Budget of drawings in one recipe.
pub const MAX_DRAWINGS: usize = 1024;
/// Budget of exposure spans in one recipe.
pub const MAX_SPANS: usize = 4096;
/// Budget of camera keys in one recipe.
pub const MAX_CAMERA_KEYS: usize = 4096;
/// Budget of either atlas dimension, in pixels (the
/// SAI-179 canvas budget, reused read-only).
pub const MAX_ATLAS_PX: u32 = crate::vector::MAX_CANVAS_PX;
/// Decoded bytes of one atlas pixel (straight RGBA).
pub const DECODED_BYTES_PER_PIXEL: u64 = 4;
/// Budget of decoded atlas bytes over the unique
/// slices the exposition references (AC3): one
/// 8192x8192 slice alone (256 MiB decoded) exceeds it.
pub const MAX_DECODED_BYTES: u64 = 64 * 1024 * 1024;
/// Budget of frames in one recipe clock (shared).
pub const MAX_FRAMES: u32 = crate::vector::MAX_FRAMES;
/// Largest absolute squash scale component admitted;
/// zero is always refused (not reversible).
pub const MAX_SQUASH_SCALE: f64 = 16.0;

/// Refusal of a drawing-holds recipe, plan or sample
/// operation, with the exact field path and a bounded
/// repair suggestion.
#[derive(Clone, Debug, Serialize)]
pub struct HoldError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub field: Option<String>,
    /// Bounded next step the caller may safely take.
    pub next_action: Option<String>,
}

impl HoldError {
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

impl fmt::Display for HoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{} at {field}: {}", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for HoldError {}

/// One rectangular slice of the local atlas, in atlas
/// pixels. The slice is geometry only: pixels are
/// decoded by a consumer under the preflight budgets,
/// never opened from a remote reference (AC3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SliceDef {
    /// Slice id (`slice-00`, ...); unique in the atlas.
    pub id: String,
    /// Rectangle origin and size in atlas pixels.
    pub x_px: u32,
    pub y_px: u32,
    pub width_px: u32,
    pub height_px: u32,
}

impl SliceDef {
    /// Decoded RGBA bytes of this slice, checked.
    pub fn decoded_bytes(&self) -> Option<u64> {
        u64::from(self.width_px)
            .checked_mul(u64::from(self.height_px))?
            .checked_mul(DECODED_BYTES_PER_PIXEL)
    }
    /// The rectangle as `[x, y, width, height]`.
    pub fn rect(&self) -> [u32; 4] {
        [self.x_px, self.y_px, self.width_px, self.height_px]
    }
}

/// The bounded local atlas descriptor: dimensions and
/// slice rectangles. It names no source, path or URL —
/// there is nothing to open, locally or remotely (AC3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AtlasDef {
    pub width_px: u32,
    pub height_px: u32,
    pub slices: Vec<SliceDef>,
}

/// Declared role of one drawing in the action. Only
/// the anticipation role is a drawing-level contract
/// in SAI-184: the drawing immediately before the
/// action, held on its declared span.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum DrawingRole {
    /// Ordinary action drawing.
    #[default]
    Standard,
    /// Anticipation drawing: gathers before the action
    /// it announces (AC2).
    Anticipation,
}

impl DrawingRole {
    /// Stable wire name of the role.
    pub fn as_str(&self) -> &'static str {
        match self {
            DrawingRole::Standard => "standard",
            DrawingRole::Anticipation => "anticipation",
        }
    }
}

/// One indexed drawing: an id bound to one atlas slice
/// and a declared role. Drawing identity is the id —
/// the slice it carves out of the atlas may be shared
/// only when the recipe declares so by reuse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawingDef {
    /// Drawing id (`drawing-00`, ...); unique.
    pub id: String,
    /// Atlas slice this drawing exposes.
    pub slice_id: String,
    /// Declared role; standard by default.
    #[serde(default, skip_serializing_if = "is_standard_role")]
    pub role: DrawingRole,
}

fn is_standard_role(role: &DrawingRole) -> bool {
    *role == DrawingRole::Standard
}

/// One exposition span: the run-length atom of the
/// schedule. Its drawing owns outputs
/// `[start, start + hold_frames)` and only this span
/// may change the exposed drawing (AC2). A hold of 2
/// is "on twos", a hold of 3 is "on threes".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposureSpan {
    /// Drawing exposed by this span.
    pub drawing_id: String,
    /// Output frames the drawing is held for; at
    /// least 1, and the spans tile the recipe clock.
    pub hold_frames: u32,
}

/// One camera key: a position in atlas/canvas pixels
/// at one output frame. The camera track samples at
/// the full output rate, independently of every hold.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraKey {
    /// Output frame of the key, inside the clock.
    pub frame: u32,
    /// Camera position in pixels at that frame.
    pub position_px: [f64; 2],
}

/// Declared speed-accent window `[start_frame,
/// end_frame)` (AC2): inside it the camera must speed
/// up while exposition holds may stay on threes. The
/// declaration owns the label; the sampled per-frame
/// speed is the measurement a consumer checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpeedAccentDef {
    pub start_frame: u32,
    pub end_frame: u32,
}

/// The independent camera track: keys, a background
/// parallax factor in `[0, 1]`, and an optional declared
/// speed-accent window. Background offset is the
/// camera position scaled by the parallax, sampled at
/// every output frame — a held drawing never freezes
/// the world behind it (AC2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraTrack {
    /// Keys in strictly increasing frame order.
    pub keys: Vec<CameraKey>,
    /// Background parallax: background offset per unit
    /// of camera travel, finite and within `[0, 1]`.
    pub background_parallax: f64,
    /// Declared speed-accent window, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_accent: Option<SpeedAccentDef>,
}

/// Pivot squash-and-stretch (AC2): while its drawing
/// is exposed, scale about `pivot_px` by `scale`
/// (`[sx, sy]`, both non-zero). The pivot stays fixed
/// under the transform — feet planted at the pivot do
/// not slide — and the affine is reversible: its
/// inverse restores every point exactly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SquashDef {
    /// Drawing the squash belongs to; at most one
    /// squash per drawing.
    pub drawing_id: String,
    /// Fixed pivot in slice-local pixels.
    pub pivot_px: [f64; 2],
    /// Scale components; finite, non-zero, bounded.
    pub scale: [f64; 2],
}

impl SquashDef {
    /// The squash affine: translate to the pivot,
    /// scale, translate back — `T(p) ∘ S ∘ T(-p)`.
    pub fn affine(&self) -> Affine2 {
        Affine2::translate(self.pivot_px[0], self.pivot_px[1])
            .compose(Affine2 {
                a: self.scale[0],
                b: 0.0,
                c: 0.0,
                d: self.scale[1],
                e: 0.0,
                f: 0.0,
            })
            .compose(Affine2::translate(-self.pivot_px[0], -self.pivot_px[1]))
    }
}

/// The typed drawing-holds recipe document: shared
/// clock, bounded local atlas, indexed drawings,
/// run-length exposition tiling the clock, optional
/// declared squash demonstrators, and the independent
/// camera track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawingHoldsRecipe {
    /// Schema identifier; must equal [`SCHEMA`].
    pub schema: String,
    /// Recipe identifier (stable across revisions).
    pub id: String,
    /// Recipe version. Recipes are immutable values
    /// and validation is pure, so a rejected revision
    /// never mutates a previously accepted one.
    pub version: u32,
    /// Shared film clock at the full output rate; the
    /// holds never replace it with a slower rate.
    pub clock: VectorClock,
    /// Bounded local atlas descriptor (AC3).
    pub atlas: AtlasDef,
    /// Indexed drawings bound to atlas slices.
    pub drawings: Vec<DrawingDef>,
    /// Run-length exposition tiling `[0, clock.frames)`.
    pub exposures: Vec<ExposureSpan>,
    /// Declared pivot squash demonstrators (AC2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub squash: Vec<SquashDef>,
    /// Independent full-rate camera track (AC2).
    pub camera: CameraTrack,
}

fn remote_like(id: &str) -> bool {
    id.contains("://")
}

fn check_remote(id: &str, field: String) -> Result<(), HoldError> {
    if remote_like(id) {
        return Err(HoldError::at(
            REMOTE_REFERENCE_NOT_ALLOWED,
            format!("identifier '{id}' looks like a remote reference"),
            field,
            "name drawings and slices with local ids; this module opens nothing remote (or local)",
        ));
    }
    Ok(())
}

fn finite_pair(p: [f64; 2]) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

/// AC3 preflight: validates the whole recipe before
/// any frame is published — schema and clock, atlas
/// slice presence and dimensions, exposition durations
/// (zero, overflow, checked accumulation), decoded-byte
/// budget over the referenced slices, camera track and
/// squash declarations. Pure: it opens nothing, reads
/// no file and contacts no remote resource; a refused
/// recipe leaves every previously accepted one intact.
pub fn preflight(recipe: &DrawingHoldsRecipe) -> Result<(), HoldError> {
    if recipe.schema != SCHEMA {
        return Err(HoldError::at(
            INVALID_DRAWING_HOLDS_RECIPE,
            format!("schema '{}' is not '{SCHEMA}'", recipe.schema),
            "schema",
            format!("publish the recipe under schema {SCHEMA}"),
        ));
    }
    let rate: FrameRate = recipe.clock.frame_rate;
    if rate.numerator == 0 || rate.denominator == 0 {
        return Err(HoldError::at(
            INVALID_DRAWING_HOLDS_RECIPE,
            format!(
                "frame rate {}/{} is not positive",
                rate.numerator, rate.denominator
            ),
            "clock.frame_rate",
            "declare a positive shared film frame rate (the holds never slow the clock)",
        ));
    }
    if recipe.clock.frames == 0 || recipe.clock.frames > MAX_FRAMES {
        return Err(HoldError::at(
            INVALID_DRAWING_HOLDS_RECIPE,
            format!(
                "clock declares {} frames, budget is 1..={MAX_FRAMES}",
                recipe.clock.frames
            ),
            "clock.frames",
            format!("declare between 1 and {MAX_FRAMES} output frames"),
        ));
    }
    // Atlas and slices (AC3).
    if recipe.atlas.width_px == 0
        || recipe.atlas.width_px > MAX_ATLAS_PX
        || recipe.atlas.height_px == 0
        || recipe.atlas.height_px > MAX_ATLAS_PX
    {
        return Err(HoldError::at(
            INVALID_SLICE_DIMENSIONS,
            format!(
                "atlas is {}x{} px, budget is 1..={MAX_ATLAS_PX} per side",
                recipe.atlas.width_px, recipe.atlas.height_px
            ),
            "atlas",
            format!("bound the atlas to 1..={MAX_ATLAS_PX} px per side"),
        ));
    }
    if recipe.atlas.slices.len() > MAX_SLICES {
        return Err(HoldError::at(
            INVALID_DRAWING_HOLDS_RECIPE,
            format!(
                "atlas declares {} slices, budget is {MAX_SLICES}",
                recipe.atlas.slices.len()
            ),
            "atlas.slices",
            format!("declare at most {MAX_SLICES} slices"),
        ));
    }
    let mut slice_ids: BTreeSet<&str> = BTreeSet::new();
    for (i, slice) in recipe.atlas.slices.iter().enumerate() {
        let base = format!("atlas.slices[{i}]");
        check_remote(&slice.id, format!("{base}.id"))?;
        if !slice_ids.insert(slice.id.as_str()) {
            return Err(HoldError::at(
                DUPLICATE_ID,
                format!("slice id '{}' is declared twice", slice.id),
                format!("{base}.id"),
                "give every atlas slice a unique id",
            ));
        }
        let bad_size = slice.width_px == 0 || slice.height_px == 0;
        let outside = slice
            .x_px
            .checked_add(slice.width_px)
            .is_none_or(|end| end > recipe.atlas.width_px)
            || slice
                .y_px
                .checked_add(slice.height_px)
                .is_none_or(|end| end > recipe.atlas.height_px);
        if bad_size || outside {
            return Err(HoldError::at(
                INVALID_SLICE_DIMENSIONS,
                format!(
                    "slice '{}' rect [{}, {}, {}, {}] is empty or outside the {}x{} atlas",
                    slice.id,
                    slice.x_px,
                    slice.y_px,
                    slice.width_px,
                    slice.height_px,
                    recipe.atlas.width_px,
                    recipe.atlas.height_px
                ),
                base,
                "place every slice with positive size inside the atlas",
            ));
        }
        if slice.decoded_bytes().is_none() {
            return Err(HoldError::at(
                DECODED_BYTES_EXCEEDED,
                format!("slice '{}' decoded size overflows the accounting", slice.id),
                base,
                "shrink the slice; decoded bytes are budgeted by preflight",
            ));
        }
    }
    // Drawings (AC3): presence of every referenced slice.
    if recipe.drawings.is_empty() || recipe.drawings.len() > MAX_DRAWINGS {
        return Err(HoldError::at(
            INVALID_DRAWING_HOLDS_RECIPE,
            format!(
                "recipe declares {} drawings, budget is 1..={MAX_DRAWINGS}",
                recipe.drawings.len()
            ),
            "drawings",
            format!("declare between 1 and {MAX_DRAWINGS} indexed drawings"),
        ));
    }
    let mut drawing_ids: BTreeSet<&str> = BTreeSet::new();
    for (i, drawing) in recipe.drawings.iter().enumerate() {
        let base = format!("drawings[{i}]");
        check_remote(&drawing.id, format!("{base}.id"))?;
        if !drawing_ids.insert(drawing.id.as_str()) {
            return Err(HoldError::at(
                DUPLICATE_ID,
                format!("drawing id '{}' is declared twice", drawing.id),
                format!("{base}.id"),
                "give every drawing a unique id",
            ));
        }
        if !slice_ids.contains(drawing.slice_id.as_str()) {
            return Err(HoldError::at(
                MISSING_ATLAS_SLICE,
                format!(
                    "drawing '{}' references atlas slice '{}', which is not declared",
                    drawing.id, drawing.slice_id
                ),
                format!("{base}.slice_id"),
                "declare the slice in the atlas or rebind the drawing to a declared slice",
            ));
        }
    }
    // Exposition tiling (AC3): zero, checked overflow,
    // exact cover of the output clock.
    if recipe.exposures.is_empty() || recipe.exposures.len() > MAX_SPANS {
        return Err(HoldError::at(
            INVALID_DRAWING_HOLDS_RECIPE,
            format!(
                "recipe declares {} exposure spans, budget is 1..={MAX_SPANS}",
                recipe.exposures.len()
            ),
            "exposures",
            format!("tile the clock with 1..={MAX_SPANS} spans"),
        ));
    }
    let mut total: u32 = 0;
    let mut exposed_drawings: BTreeSet<&str> = BTreeSet::new();
    for (i, span) in recipe.exposures.iter().enumerate() {
        let base = format!("exposures[{i}]");
        if span.hold_frames == 0 {
            return Err(HoldError::at(
                INVALID_EXPOSURE_DURATION,
                format!(
                    "span for drawing '{}' declares a zero-frame hold",
                    span.drawing_id
                ),
                format!("{base}.hold_frames"),
                "hold every exposed drawing for at least one output frame",
            ));
        }
        if !drawing_ids.contains(span.drawing_id.as_str()) {
            return Err(HoldError::at(
                UNKNOWN_DRAWING,
                format!(
                    "span references drawing '{}', which is not declared",
                    span.drawing_id
                ),
                format!("{base}.drawing_id"),
                "expose only declared drawings",
            ));
        }
        exposed_drawings.insert(span.drawing_id.as_str());
        match total.checked_add(span.hold_frames) {
            Some(next) => total = next,
            None => {
                return Err(HoldError::at(
                    EXPOSURE_OVERFLOW,
                    format!(
                        "exposition durations overflow at span {i} (cumulative {} + {})",
                        total, span.hold_frames
                    ),
                    format!("{base}.hold_frames"),
                    format!(
                        "keep the span sum within the {}-frame clock",
                        recipe.clock.frames
                    ),
                ));
            }
        }
    }
    if total > recipe.clock.frames {
        return Err(HoldError::at(
            EXPOSURE_OVERFLOW,
            format!(
                "exposition durations sum to {total} frames over the {}-frame clock",
                recipe.clock.frames
            ),
            "exposures",
            format!(
                "shorten the holds so the spans sum to exactly {} frames",
                recipe.clock.frames
            ),
        ));
    }
    if total < recipe.clock.frames {
        return Err(HoldError::at(
            EXPOSURE_UNDERFLOW,
            format!(
                "exposition durations sum to {total} frames, leaving {} outputs without a drawing",
                recipe.clock.frames - total
            ),
            "exposures",
            format!(
                "extend the holds so the spans sum to exactly {} frames",
                recipe.clock.frames
            ),
        ));
    }
    // Decoded-byte budget over the unique slices the
    // exposition actually references (AC3).
    let slice_by_id: BTreeMap<&str, &SliceDef> = recipe
        .atlas
        .slices
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    let drawing_by_id: BTreeMap<&str, &DrawingDef> =
        recipe.drawings.iter().map(|d| (d.id.as_str(), d)).collect();
    let mut referenced_slices: BTreeSet<&str> = BTreeSet::new();
    for drawing_id in &exposed_drawings {
        referenced_slices.insert(drawing_by_id[drawing_id].slice_id.as_str());
    }
    let mut decoded: u64 = 0;
    for slice_id in &referenced_slices {
        let bytes = slice_by_id[slice_id].decoded_bytes().unwrap_or(u64::MAX);
        match decoded.checked_add(bytes) {
            Some(next) => decoded = next,
            None => {
                return Err(HoldError::at(
                    DECODED_BYTES_EXCEEDED,
                    "decoded atlas bytes overflow the accounting".to_string(),
                    "atlas",
                    format!("keep decoded atlas bytes within {MAX_DECODED_BYTES}"),
                ));
            }
        }
        if decoded > MAX_DECODED_BYTES {
            return Err(HoldError::at(
                DECODED_BYTES_EXCEEDED,
                format!(
                    "referenced slices decode to at least {decoded} bytes, budget is {MAX_DECODED_BYTES}"
                ),
                "atlas",
                format!("shrink or drop slices so decoded bytes stay within {MAX_DECODED_BYTES}"),
            ));
        }
    }
    // Camera track (AC2/AC3): ordered keys inside the
    // clock, finite positions, bounded parallax, and a
    // valid accent window when declared.
    let camera = &recipe.camera;
    if camera.keys.is_empty() || camera.keys.len() > MAX_CAMERA_KEYS {
        return Err(HoldError::at(
            INVALID_CAMERA_TRACK,
            format!(
                "camera track declares {} keys, budget is 1..={MAX_CAMERA_KEYS}",
                camera.keys.len()
            ),
            "camera.keys",
            format!("key the camera at least once, at most {MAX_CAMERA_KEYS} keys"),
        ));
    }
    let mut previous: Option<u32> = None;
    for (i, key) in camera.keys.iter().enumerate() {
        let base = format!("camera.keys[{i}]");
        if key.frame >= recipe.clock.frames {
            return Err(HoldError::at(
                INVALID_CAMERA_TRACK,
                format!(
                    "camera key at frame {} is outside the {}-frame clock",
                    key.frame, recipe.clock.frames
                ),
                format!("{base}.frame"),
                format!("key the camera inside 0..{}", recipe.clock.frames),
            ));
        }
        if previous.is_some_and(|prev| key.frame <= prev) {
            return Err(HoldError::at(
                INVALID_CAMERA_TRACK,
                format!(
                    "camera key frames must strictly increase ({} after {})",
                    key.frame,
                    previous.unwrap()
                ),
                format!("{base}.frame"),
                "declare camera keys in strictly increasing frame order",
            ));
        }
        previous = Some(key.frame);
        if !finite_pair(key.position_px) {
            return Err(HoldError::at(
                INVALID_CAMERA_TRACK,
                "camera position is not finite".to_string(),
                format!("{base}.position_px"),
                "declare finite camera positions in pixels",
            ));
        }
    }
    if !camera.background_parallax.is_finite() || !(0.0..=1.0).contains(&camera.background_parallax)
    {
        return Err(HoldError::at(
            INVALID_CAMERA_TRACK,
            format!(
                "background parallax {} is outside [0, 1]",
                camera.background_parallax
            ),
            "camera.background_parallax",
            "keep the background parallax within [0, 1]",
        ));
    }
    if let Some(accent) = &camera.speed_accent {
        let valid =
            accent.start_frame < accent.end_frame && accent.end_frame <= recipe.clock.frames;
        if !valid {
            return Err(HoldError::at(
                INVALID_CAMERA_TRACK,
                format!(
                    "speed accent window [{}, {}) is empty or outside the {}-frame clock",
                    accent.start_frame, accent.end_frame, recipe.clock.frames
                ),
                "camera.speed_accent",
                format!(
                    "declare a non-empty accent window inside 0..{}",
                    recipe.clock.frames
                ),
            ));
        }
    }
    // Squash declarations (AC2): known drawing, one per
    // drawing, finite pivot, reversible bounded scale.
    let mut squashed: BTreeSet<&str> = BTreeSet::new();
    for (i, squash) in recipe.squash.iter().enumerate() {
        let base = format!("squash[{i}]");
        if !drawing_ids.contains(squash.drawing_id.as_str()) {
            return Err(HoldError::at(
                INVALID_SQUASH,
                format!(
                    "squash references drawing '{}', which is not declared",
                    squash.drawing_id
                ),
                format!("{base}.drawing_id"),
                "squash only declared drawings",
            ));
        }
        if !squashed.insert(squash.drawing_id.as_str()) {
            return Err(HoldError::at(
                INVALID_SQUASH,
                format!(
                    "drawing '{}' declares two squashes; at most one is reversible-declared",
                    squash.drawing_id
                ),
                format!("{base}.drawing_id"),
                "declare at most one squash per drawing",
            ));
        }
        if !finite_pair(squash.pivot_px) {
            return Err(HoldError::at(
                INVALID_SQUASH,
                "squash pivot is not finite".to_string(),
                format!("{base}.pivot_px"),
                "declare a finite pivot in slice-local pixels",
            ));
        }
        let scale_ok = finite_pair(squash.scale)
            && squash.scale[0] != 0.0
            && squash.scale[1] != 0.0
            && squash.scale[0].abs() <= MAX_SQUASH_SCALE
            && squash.scale[1].abs() <= MAX_SQUASH_SCALE;
        if !scale_ok {
            return Err(HoldError::at(
                INVALID_SQUASH,
                format!(
                    "squash scale [{}, {}] must be finite, non-zero and within {MAX_SQUASH_SCALE}",
                    squash.scale[0], squash.scale[1]
                ),
                format!("{base}.scale"),
                "declare a reversible (non-zero, bounded) squash scale",
            ));
        }
    }
    Ok(())
}

impl DrawingHoldsRecipe {
    /// Validates the recipe — the AC3 preflight —
    /// returning the first refusal with its stable
    /// code, exact field and bounded repair. Pure.
    pub fn validate(&self) -> Result<(), HoldError> {
        preflight(self)
    }
}

/// One run-length entry of the exposition schedule
/// (AC4): a span placed on the output clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScheduleEntry {
    /// Span index in declaration order.
    pub span_index: usize,
    /// Drawing exposed by this span.
    pub drawing_id: String,
    /// Ordinal of the drawing in `recipe.drawings`.
    pub drawing_index: usize,
    /// Atlas slice the drawing exposes.
    pub slice_id: String,
    /// Declared drawing role.
    pub role: DrawingRole,
    /// First output frame of the span.
    pub start_frame: u32,
    /// Outputs the drawing is held for (2 on twos,
    /// 3 on threes in the installed recipe).
    pub hold_frames: u32,
    /// First output frame after the span (exclusive).
    pub end_frame: u32,
}

/// Estimated work per drawing reference (AC4): unique
/// drawings decode once; every output composites once;
/// outputs beyond the first of each span are served by
/// the held drawing. Estimates only — the counters
/// record that no host launches per frame and nothing
/// is encoded or opened remotely.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DrawingWork {
    pub drawing_id: String,
    pub slice_id: String,
    /// Outputs exposing this drawing.
    pub outputs: u32,
    /// Decoded bytes of its slice, charged once.
    pub decoded_bytes: u64,
    /// Composites estimated for its outputs.
    pub composites: u32,
}

/// Whole-plan work estimate (AC4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkEstimate {
    /// Output frames in the clock.
    pub outputs: u32,
    /// Run-length spans tiling the clock.
    pub spans: usize,
    /// Distinct drawings exposed.
    pub unique_drawings: usize,
    /// Distinct slices referenced by exposed drawings.
    pub unique_slices: usize,
    /// Drawing decodes estimated: one per unique drawing.
    pub drawing_decodes: usize,
    /// Decoded bytes over the referenced unique slices.
    pub decoded_bytes: u64,
    /// Composites estimated: one per output.
    pub composites: u32,
    /// Outputs served by a held drawing (beyond the
    /// first output of each span).
    pub reused_outputs: u32,
    /// Per-reference work rows, in drawing order.
    pub per_drawing: Vec<DrawingWork>,
    /// Host launches: always zero — an offline sample
    /// launches nothing per frame (AC4).
    pub host_launches: u32,
    /// Encoded images: always zero.
    pub encodings: u32,
    /// Remote resources opened: always zero (AC3).
    pub remote_resources_opened: u32,
}

/// One sampled output frame: the exposed drawing, its
/// slice rectangle and declared exposure window, the
/// independent camera position and speed, the continuous
/// background offset, and the squash affine in force
/// (identity unless the exposed drawing declares one).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FrameSample {
    /// Sampled output frame.
    pub output_frame: u32,
    /// Exact shared-clock instant of the frame.
    pub time: TimeFraction,
    /// Exposed drawing id.
    pub drawing_id: String,
    /// Ordinal of the drawing in `recipe.drawings`.
    pub drawing_index: usize,
    /// Atlas slice exposed by the drawing.
    pub slice_id: String,
    /// Slice rectangle `[x, y, width, height]` in atlas px.
    pub slice_rect: [u32; 4],
    /// Declared role of the exposed drawing.
    pub role: DrawingRole,
    /// Span index owning this frame.
    pub span_index: usize,
    /// First output frame of the owning span.
    pub exposure_start_frame: u32,
    /// Outputs the drawing is held for in this span.
    pub exposure_hold_frames: u32,
    /// True when this frame lies in the declared
    /// camera speed-accent window.
    pub speed_accent: bool,
    /// Camera position at this output frame (full rate).
    pub camera_position_px: [f64; 2],
    /// Measured camera travel into this frame, px/frame
    /// (forward difference at frame 0).
    pub camera_speed_px_per_frame: f64,
    /// Continuous background offset: camera position
    /// scaled by the declared parallax.
    pub background_offset_px: [f64; 2],
    /// Squash affine in force: the declared pivot
    /// squash while its drawing is exposed, identity
    /// otherwise.
    pub squash: Affine2,
    /// Whether a declared squash is applied here.
    pub squash_applied: bool,
}

/// Report of replacing one exposed drawing (AC4): the
/// revised recipe is a new value; only the outputs
/// whose samples actually change are stale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReplacementReport {
    pub span_index: usize,
    pub previous_drawing_id: String,
    pub new_drawing_id: String,
    /// Output frames whose composite must be redone:
    /// exactly the replaced span's outputs when the
    /// drawing changes (AC4).
    pub stale_outputs: Vec<u32>,
    pub stale_count: u32,
    /// Outputs sampled identically by both plans.
    pub reused_outputs: u32,
}

/// Staleness account between two plans over the same
/// clock (AC4): stale outputs are those whose sampled
/// drawing, slice, squash, camera or background differ.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StaleReport {
    pub compared_outputs: u32,
    pub stale_outputs: Vec<u32>,
    pub stale_count: u32,
    pub reused_outputs: u32,
}

/// A validated, planned drawing-holds recipe: the
/// run-length schedule placed on the clock plus pure
/// per-frame sampling. Planning performs the AC3
/// preflight first — an invalid recipe yields no plan
/// and therefore publishes no frame.
#[derive(Clone, Debug)]
pub struct HoldPlan {
    recipe: DrawingHoldsRecipe,
    schedule: Vec<ScheduleEntry>,
    estimate: WorkEstimate,
}

/// Plans a recipe: AC3 preflight, then the run-length
/// schedule and the per-reference work estimate (AC4).
pub fn plan(recipe: &DrawingHoldsRecipe) -> Result<HoldPlan, HoldError> {
    preflight(recipe)?;
    let drawing_index: BTreeMap<&str, usize> = recipe
        .drawings
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let drawing_by_id: BTreeMap<&str, &DrawingDef> =
        recipe.drawings.iter().map(|d| (d.id.as_str(), d)).collect();
    let slice_by_id: BTreeMap<&str, &SliceDef> = recipe
        .atlas
        .slices
        .iter()
        .map(|s| (s.id.as_str(), s))
        .collect();
    let mut schedule: Vec<ScheduleEntry> = Vec::with_capacity(recipe.exposures.len());
    let mut start: u32 = 0;
    let mut outputs_by_drawing: BTreeMap<&str, u32> = BTreeMap::new();
    for (span_index, span) in recipe.exposures.iter().enumerate() {
        let drawing = drawing_by_id[span.drawing_id.as_str()];
        schedule.push(ScheduleEntry {
            span_index,
            drawing_id: span.drawing_id.clone(),
            drawing_index: drawing_index[span.drawing_id.as_str()],
            slice_id: drawing.slice_id.clone(),
            role: drawing.role,
            start_frame: start,
            hold_frames: span.hold_frames,
            end_frame: start + span.hold_frames,
        });
        *outputs_by_drawing
            .entry(span.drawing_id.as_str())
            .or_insert(0) += span.hold_frames;
        start += span.hold_frames;
    }
    let mut referenced_slices: BTreeSet<&str> = BTreeSet::new();
    let mut per_drawing: Vec<DrawingWork> = Vec::new();
    for drawing in &recipe.drawings {
        if let Some(outputs) = outputs_by_drawing.get(drawing.id.as_str()) {
            referenced_slices.insert(drawing.slice_id.as_str());
            per_drawing.push(DrawingWork {
                drawing_id: drawing.id.clone(),
                slice_id: drawing.slice_id.clone(),
                outputs: *outputs,
                decoded_bytes: slice_by_id[drawing.slice_id.as_str()]
                    .decoded_bytes()
                    .unwrap_or(0),
                composites: *outputs,
            });
        }
    }
    let decoded_bytes: u64 = referenced_slices
        .iter()
        .map(|id| slice_by_id[id].decoded_bytes().unwrap_or(0))
        .sum();
    let outputs = recipe.clock.frames;
    let estimate = WorkEstimate {
        outputs,
        spans: schedule.len(),
        unique_drawings: per_drawing.len(),
        unique_slices: referenced_slices.len(),
        drawing_decodes: per_drawing.len(),
        decoded_bytes,
        composites: outputs,
        reused_outputs: outputs - schedule.len() as u32,
        per_drawing,
        host_launches: 0,
        encodings: 0,
        remote_resources_opened: 0,
    };
    Ok(HoldPlan {
        recipe: recipe.clone(),
        schedule,
        estimate,
    })
}

fn camera_position_at(track: &CameraTrack, frame: u32) -> [f64; 2] {
    let keys = &track.keys;
    if frame <= keys[0].frame {
        return keys[0].position_px;
    }
    if frame >= keys[keys.len() - 1].frame {
        return keys[keys.len() - 1].position_px;
    }
    for pair in keys.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if frame >= a.frame && frame <= b.frame {
            let span = (b.frame - a.frame) as f64;
            let t = (frame - a.frame) as f64 / span;
            return [
                a.position_px[0] + (b.position_px[0] - a.position_px[0]) * t,
                a.position_px[1] + (b.position_px[1] - a.position_px[1]) * t,
            ];
        }
    }
    unreachable!("validated keys are strictly increasing and bracket the frame")
}

impl HoldPlan {
    /// The validated recipe this plan reads.
    pub fn recipe(&self) -> &DrawingHoldsRecipe {
        &self.recipe
    }

    /// The run-length exposition schedule (AC4).
    pub fn schedule(&self) -> &[ScheduleEntry] {
        &self.schedule
    }

    /// The per-reference work estimate (AC4).
    pub fn estimate(&self) -> &WorkEstimate {
        &self.estimate
    }

    /// Every camera position of the clock, in output
    /// order (AC1): one per output frame, sampled from
    /// the independent track at the full rate.
    pub fn camera_positions(&self) -> Vec<[f64; 2]> {
        (0..self.recipe.clock.frames)
            .map(|frame| camera_position_at(&self.recipe.camera, frame))
            .collect()
    }

    /// Pure per-frame sample (AC1/AC2): the same frame
    /// answers identically in any seek order, repeated
    /// or backward. The drawing changes only where the
    /// declared exposition says so; camera, background
    /// and speed are read from the independent track at
    /// this output frame.
    pub fn sample(&self, frame: u32) -> Result<FrameSample, HoldError> {
        let frames = self.recipe.clock.frames;
        if frame >= frames {
            return Err(HoldError::at(
                FRAME_OUT_OF_RANGE,
                format!("output frame {frame} is outside the {frames}-frame clock"),
                "frame",
                format!("sample an output frame in 0..{frames}"),
            ));
        }
        let entry = self
            .schedule
            .iter()
            .find(|e| frame >= e.start_frame && frame < e.end_frame)
            .expect("spans tile the clock (preflight)");
        let drawing = self
            .recipe
            .drawings
            .iter()
            .find(|d| d.id == entry.drawing_id)
            .expect("validated drawing exists");
        let slice = self
            .recipe
            .atlas
            .slices
            .iter()
            .find(|s| s.id == entry.slice_id)
            .expect("validated slice exists");
        let camera_position = camera_position_at(&self.recipe.camera, frame);
        let previous = if frame == 0 {
            camera_position_at(&self.recipe.camera, 1.min(frames - 1))
        } else {
            camera_position_at(&self.recipe.camera, frame - 1)
        };
        let (dx, dy) = if frame == 0 {
            (
                previous[0] - camera_position[0],
                previous[1] - camera_position[1],
            )
        } else {
            (
                camera_position[0] - previous[0],
                camera_position[1] - previous[1],
            )
        };
        let speed_accent = self
            .recipe
            .camera
            .speed_accent
            .is_some_and(|a| frame >= a.start_frame && frame < a.end_frame);
        let squash_def = self
            .recipe
            .squash
            .iter()
            .find(|s| s.drawing_id == entry.drawing_id);
        let parallax = self.recipe.camera.background_parallax;
        Ok(FrameSample {
            output_frame: frame,
            time: self.recipe.clock.time_at(frame),
            drawing_id: entry.drawing_id.clone(),
            drawing_index: entry.drawing_index,
            slice_id: entry.slice_id.clone(),
            slice_rect: slice.rect(),
            role: drawing.role,
            span_index: entry.span_index,
            exposure_start_frame: entry.start_frame,
            exposure_hold_frames: entry.hold_frames,
            speed_accent,
            camera_position_px: camera_position,
            camera_speed_px_per_frame: (dx * dx + dy * dy).sqrt(),
            background_offset_px: [camera_position[0] * parallax, camera_position[1] * parallax],
            squash: squash_def.map_or(Affine2::IDENTITY, SquashDef::affine),
            squash_applied: squash_def.is_some(),
        })
    }

    /// Accounts what a revision touches (AC4): outputs
    /// whose samples differ from `other` are stale;
    /// identical samples are reused. Both plans must
    /// share the clock.
    pub fn diff(&self, other: &HoldPlan) -> Result<StaleReport, HoldError> {
        if self.recipe.clock.frames != other.recipe.clock.frames
            || self.recipe.clock.frame_rate != other.recipe.clock.frame_rate
        {
            return Err(HoldError::plain(
                INVALID_DRAWING_HOLDS_RECIPE,
                "cannot diff plans over different clocks",
            ));
        }
        let mut stale_outputs: Vec<u32> = Vec::new();
        for frame in 0..self.recipe.clock.frames {
            if self.sample(frame)? != other.sample(frame)? {
                stale_outputs.push(frame);
            }
        }
        let stale_count = stale_outputs.len() as u32;
        Ok(StaleReport {
            compared_outputs: self.recipe.clock.frames,
            stale_outputs,
            stale_count,
            reused_outputs: self.recipe.clock.frames - stale_count,
        })
    }

    /// Replaces the drawing of one exposition span
    /// (AC4) and returns the revised recipe as a new
    /// value with its staleness report: when the drawing
    /// actually changes, exactly that span's outputs go
    /// stale — a held-on-threes drawing stales its three
    /// composites and no others. The original recipe
    /// and plan are untouched; no host is launched.
    pub fn replace_span(
        &self,
        span_index: usize,
        new_drawing_id: &str,
    ) -> Result<(DrawingHoldsRecipe, ReplacementReport), HoldError> {
        let entry = self.schedule.get(span_index).ok_or_else(|| {
            HoldError::at(
                UNKNOWN_SPAN,
                format!(
                    "span index {span_index} is outside the {}-span schedule",
                    self.schedule.len()
                ),
                "span_index",
                format!("replace a span in 0..{}", self.schedule.len()),
            )
        })?;
        if !self.recipe.drawings.iter().any(|d| d.id == new_drawing_id) {
            return Err(HoldError::at(
                UNKNOWN_DRAWING,
                format!("drawing '{new_drawing_id}' is not declared"),
                "new_drawing_id",
                "replace with a declared drawing id",
            ));
        }
        let mut revised = self.recipe.clone();
        revised.version += 1;
        revised.exposures[span_index].drawing_id = new_drawing_id.to_string();
        let revised_plan = plan(&revised)?;
        let stale = self.diff(&revised_plan)?;
        Ok((
            revised,
            ReplacementReport {
                span_index,
                previous_drawing_id: entry.drawing_id.clone(),
                new_drawing_id: new_drawing_id.to_string(),
                stale_outputs: stale.stale_outputs,
                stale_count: stale.stale_count,
                reused_outputs: stale.reused_outputs,
            },
        ))
    }
}

/// Revision fingerprint of a recipe document (Blake3 of
/// its canonical JSON), for stale checks at recipe
/// doors: the same discipline as SAI-183.
pub fn descriptor_revision(recipe: &DrawingHoldsRecipe) -> String {
    let canonical = serde_json::to_string(recipe).unwrap_or_default();
    blake3::hash(canonical.as_bytes()).to_hex().to_string()
}

/// The installed first-check recipe (AC1): twelve
/// drawings on twos over F0..24 (`floor(F/2)`), then
/// eight drawings on threes over F24..48
/// (`12 + floor((F-24)/3)`), at the full 24/1 output
/// rate. `drawing-11` is the declared anticipation
/// drawing, held on twos at F22..23 immediately before
/// the camera speed accent `[24, 30)`; `drawing-13`
/// carries the pivot squash-and-stretch demonstrator
/// (pivot `[64, 128]`, scale `[1.25, 0.7]`) over its
/// threes span F27..29. The camera keys run 2 px/frame,
/// accelerate to 14 px/frame inside the accent, and
/// settle back to 2 px/frame — 48 distinct positions.
pub fn installed_recipe() -> DrawingHoldsRecipe {
    let slice = |i: usize| SliceDef {
        id: format!("slice-{i:02}"),
        x_px: ((i % 5) * 128) as u32,
        y_px: ((i / 5) * 128) as u32,
        width_px: 128,
        height_px: 128,
    };
    let slices: Vec<SliceDef> = (0..20).map(slice).collect();
    let drawings: Vec<DrawingDef> = (0..20)
        .map(|i| DrawingDef {
            id: format!("drawing-{i:02}"),
            slice_id: format!("slice-{i:02}"),
            role: if i == 11 {
                DrawingRole::Anticipation
            } else {
                DrawingRole::Standard
            },
        })
        .collect();
    let mut exposures: Vec<ExposureSpan> = (0..12)
        .map(|i| ExposureSpan {
            drawing_id: format!("drawing-{i:02}"),
            hold_frames: 2,
        })
        .collect();
    exposures.extend((12..20).map(|i| ExposureSpan {
        drawing_id: format!("drawing-{i:02}"),
        hold_frames: 3,
    }));
    DrawingHoldsRecipe {
        schema: SCHEMA.to_string(),
        id: "twos-then-threes".to_string(),
        version: 1,
        clock: VectorClock {
            frame_rate: FrameRate {
                numerator: 24,
                denominator: 1,
            },
            frames: 48,
        },
        atlas: AtlasDef {
            width_px: 640,
            height_px: 512,
            slices,
        },
        drawings,
        exposures,
        squash: vec![SquashDef {
            drawing_id: "drawing-13".to_string(),
            pivot_px: [64.0, 128.0],
            scale: [1.25, 0.7],
        }],
        camera: CameraTrack {
            keys: vec![
                CameraKey {
                    frame: 0,
                    position_px: [0.0, 0.0],
                },
                CameraKey {
                    frame: 24,
                    position_px: [48.0, 0.0],
                },
                CameraKey {
                    frame: 30,
                    position_px: [132.0, 0.0],
                },
                CameraKey {
                    frame: 47,
                    position_px: [166.0, 0.0],
                },
            ],
            background_parallax: 0.5,
            speed_accent: Some(SpeedAccentDef {
                start_frame: 24,
                end_frame: 30,
            }),
        },
    }
}

/// Revision of the installed canonical descriptor.
pub fn source_revision() -> String {
    descriptor_revision(&installed_recipe())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned() -> HoldPlan {
        plan(&installed_recipe()).expect("installed recipe plans")
    }

    #[test]
    fn ac1_twos_then_threes_mapping_and_full_rate_outputs() {
        let recipe = installed_recipe();
        recipe.validate().expect("installed recipe validates");
        let plan = planned();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for frame in 0..48u32 {
            let sample = plan.sample(frame).unwrap();
            let want = if frame < 24 {
                frame / 2
            } else {
                12 + (frame - 24) / 3
            };
            assert_eq!(
                sample.drawing_index as u32, want,
                "F{frame} exposes drawing {want}"
            );
            assert_eq!(sample.output_frame, frame);
            seen.insert(sample.drawing_id.clone());
        }
        assert_eq!(seen.len(), 20, "20 unique drawings over 48 outputs");
        // The output clock never slowed: holds ride the
        // full 24 fps rate, exact fraction at F47.
        assert_eq!(plan.recipe().clock.frame_rate.numerator, 24);
        assert_eq!(plan.recipe().clock.frame_rate.denominator, 1);
        let last = plan.sample(47).unwrap();
        assert_eq!(last.time.numerator, 47);
        assert_eq!(last.time.denominator, 24);
        // 48 ordered outputs, 48 advancing camera positions.
        let positions = plan.camera_positions();
        assert_eq!(positions.len(), 48);
        for pair in positions.windows(2) {
            assert!(
                pair[1][0] > pair[0][0],
                "camera advances every output: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
        let mut distinct = positions.clone();
        distinct.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        distinct.dedup();
        assert_eq!(distinct.len(), 48);
    }

    #[test]
    fn ac1_repeated_and_backward_seeks_coincide() {
        let plan = planned();
        let forward: Vec<_> = (0..48).map(|f| plan.sample(f).unwrap()).collect();
        let mut backward: Vec<_> = (0..48).rev().map(|f| plan.sample(f).unwrap()).collect();
        backward.reverse();
        assert_eq!(forward, backward);
        assert_eq!(plan.sample(23).unwrap(), plan.sample(23).unwrap());
        assert_eq!(plan.sample(0).unwrap(), forward[0]);
        let err = plan.sample(48).unwrap_err();
        assert_eq!(err.code, FRAME_OUT_OF_RANGE);
    }

    #[test]
    fn ac2_only_the_exposure_owns_the_drawing_change() {
        let plan = planned();
        let mut change_frames: Vec<u32> = Vec::new();
        let mut previous = plan.sample(0).unwrap();
        for frame in 1..48u32 {
            let sample = plan.sample(frame).unwrap();
            if sample.drawing_id != previous.drawing_id {
                change_frames.push(frame);
            } else {
                // Held drawing: camera and continuous
                // background still advance (AC2).
                assert_ne!(
                    sample.camera_position_px, previous.camera_position_px,
                    "camera advances inside a hold at F{frame}"
                );
                assert_ne!(
                    sample.background_offset_px, previous.background_offset_px,
                    "background advances inside a hold at F{frame}"
                );
            }
            previous = sample;
        }
        let starts: Vec<u32> = plan
            .schedule()
            .iter()
            .skip(1)
            .map(|e| e.start_frame)
            .collect();
        assert_eq!(
            change_frames, starts,
            "drawing changes only at declared spans"
        );
    }

    #[test]
    fn ac2_anticipation_squash_pivot_and_speed_accent() {
        let plan = planned();
        // Anticipation drawing held on twos at F22..23.
        assert_eq!(plan.sample(21).unwrap().role, DrawingRole::Standard);
        for frame in [22u32, 23] {
            let sample = plan.sample(frame).unwrap();
            assert_eq!(sample.drawing_id, "drawing-11");
            assert_eq!(sample.role, DrawingRole::Anticipation);
            assert_eq!(sample.exposure_hold_frames, 2);
        }
        assert_eq!(plan.sample(24).unwrap().drawing_id, "drawing-12");
        // Pivot squash: only while drawing-13 is exposed
        // (F27..29), pivot fixed, affine reversible.
        let squash = plan.recipe().squash[0].clone();
        let affine = squash.affine();
        assert_eq!(affine.apply(squash.pivot_px), squash.pivot_px);
        let inverse = affine.inverse().expect("squash scale is non-zero");
        let round_trip = affine.compose(inverse);
        for (got, want) in [
            (round_trip.a, 1.0),
            (round_trip.b, 0.0),
            (round_trip.c, 0.0),
            (round_trip.d, 1.0),
            (round_trip.e, 0.0),
            (round_trip.f, 0.0),
        ] {
            assert!((got - want).abs() < 1e-9, "inverse restores identity");
        }
        let point = [10.0, 40.0];
        let restored = inverse.apply(affine.apply(point));
        assert!((restored[0] - point[0]).abs() < 1e-9);
        assert!((restored[1] - point[1]).abs() < 1e-9);
        for frame in [26u32, 30] {
            let sample = plan.sample(frame).unwrap();
            assert!(
                !sample.squash_applied,
                "no squash outside drawing-13 at F{frame}"
            );
            assert_eq!(sample.squash, Affine2::IDENTITY);
        }
        for frame in [27u32, 28, 29] {
            let sample = plan.sample(frame).unwrap();
            assert_eq!(sample.drawing_id, "drawing-13");
            assert!(sample.squash_applied);
            assert_eq!(sample.squash, affine);
        }
        // Speed accent: declared window [24, 30) measures
        // faster than the surrounding 2 px/frame travel,
        // while drawings stay on threes inside it.
        let slow = plan.sample(10).unwrap();
        let fast = plan.sample(25).unwrap();
        assert!(!slow.speed_accent);
        assert!(fast.speed_accent);
        assert_eq!(fast.drawing_id, "drawing-12", "still held on threes");
        assert!((slow.camera_speed_px_per_frame - 2.0).abs() < 1e-9);
        assert!(
            fast.camera_speed_px_per_frame > 5.0 * slow.camera_speed_px_per_frame,
            "accent speed {} vs slow {}",
            fast.camera_speed_px_per_frame,
            slow.camera_speed_px_per_frame
        );
        assert!((fast.camera_speed_px_per_frame - 14.0).abs() < 1e-9);
    }

    #[test]
    fn ac3_preflight_refuses_before_any_frame_is_published() {
        // Missing atlas slice.
        let mut bad = installed_recipe();
        bad.drawings[3].slice_id = "slice-absent".to_string();
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, MISSING_ATLAS_SLICE);
        assert_eq!(err.field.as_deref(), Some("drawings[3].slice_id"));

        // Invalid dimensions: zero size, then outside atlas.
        let mut bad = installed_recipe();
        bad.atlas.slices[0].width_px = 0;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, INVALID_SLICE_DIMENSIONS);
        assert_eq!(err.field.as_deref(), Some("atlas.slices[0]"));
        let mut bad = installed_recipe();
        bad.atlas.slices[19].x_px = 600;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, INVALID_SLICE_DIMENSIONS);

        // Zero exposure duration.
        let mut bad = installed_recipe();
        bad.exposures[0].hold_frames = 0;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, INVALID_EXPOSURE_DURATION);
        assert_eq!(err.field.as_deref(), Some("exposures[0].hold_frames"));

        // Overflowing exposition (sum over the clock, and
        // checked accumulation overflow).
        let mut bad = installed_recipe();
        bad.exposures[0].hold_frames = 3;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, EXPOSURE_OVERFLOW);
        let mut bad = installed_recipe();
        bad.exposures[0].hold_frames = u32::MAX;
        bad.exposures[1].hold_frames = u32::MAX;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, EXPOSURE_OVERFLOW);

        // Undershooting exposition leaves outputs undrawn.
        let mut bad = installed_recipe();
        bad.exposures[19].hold_frames = 2;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, EXPOSURE_UNDERFLOW);

        // Excessive decoded bytes: one 8192x8192 slice
        // decodes to 256 MiB, over the 64 MiB budget.
        let mut bad = installed_recipe();
        bad.atlas.width_px = 8192;
        bad.atlas.height_px = 8192;
        bad.atlas.slices[0].width_px = 8192;
        bad.atlas.slices[0].height_px = 8192;
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, DECODED_BYTES_EXCEEDED);

        // Remote-looking references never open anything:
        // preflight refuses the identifier itself.
        let mut bad = installed_recipe();
        bad.drawings[0].id = "https://example.invalid/drawing-00".to_string();
        bad.exposures[0].drawing_id = bad.drawings[0].id.clone();
        let err = plan(&bad).unwrap_err();
        assert_eq!(err.code, REMOTE_REFERENCE_NOT_ALLOWED);

        // Every refusal left the installed recipe intact.
        assert!(installed_recipe().validate().is_ok());
        assert!(planned().sample(0).is_ok());
    }

    #[test]
    fn ac4_schedule_run_length_and_work_per_reference() {
        let plan = planned();
        let schedule = plan.schedule();
        assert_eq!(schedule.len(), 20);
        for (i, entry) in schedule.iter().enumerate() {
            assert_eq!(entry.span_index, i);
            if i < 12 {
                assert_eq!(entry.hold_frames, 2, "span {i} on twos");
                assert_eq!(entry.start_frame, (2 * i) as u32);
            } else {
                assert_eq!(entry.hold_frames, 3, "span {i} on threes");
                assert_eq!(entry.start_frame, 24 + (3 * (i - 12)) as u32);
            }
            assert_eq!(entry.end_frame, entry.start_frame + entry.hold_frames);
        }
        let estimate = plan.estimate();
        assert_eq!(estimate.outputs, 48);
        assert_eq!(estimate.spans, 20);
        assert_eq!(estimate.unique_drawings, 20);
        assert_eq!(estimate.unique_slices, 20);
        assert_eq!(estimate.drawing_decodes, 20);
        assert_eq!(estimate.composites, 48);
        assert_eq!(estimate.reused_outputs, 28);
        assert_eq!(estimate.decoded_bytes, 20 * 128 * 128 * 4);
        assert_eq!(estimate.host_launches, 0);
        assert_eq!(estimate.encodings, 0);
        assert_eq!(estimate.remote_resources_opened, 0);
        let twos = estimate
            .per_drawing
            .iter()
            .find(|w| w.drawing_id == "drawing-00")
            .unwrap();
        assert_eq!((twos.outputs, twos.composites), (2, 2));
        let threes = estimate
            .per_drawing
            .iter()
            .find(|w| w.drawing_id == "drawing-19")
            .unwrap();
        assert_eq!((threes.outputs, threes.composites), (3, 3));
        assert_eq!(threes.decoded_bytes, 128 * 128 * 4);
    }

    #[test]
    fn ac4_replacing_a_threes_drawing_stales_only_its_three_outputs() {
        let plan = planned();
        // Span 13 is drawing-13 held on threes at F27..29.
        assert_eq!(plan.schedule()[13].start_frame, 27);
        assert_eq!(plan.schedule()[13].hold_frames, 3);
        let (revised, report) = plan.replace_span(13, "drawing-00").unwrap();
        assert_eq!(report.previous_drawing_id, "drawing-13");
        assert_eq!(report.new_drawing_id, "drawing-00");
        assert_eq!(report.stale_outputs, vec![27, 28, 29]);
        assert_eq!(report.stale_count, 3);
        assert_eq!(report.reused_outputs, 45);
        assert_eq!(revised.version, plan.recipe().version + 1);
        // The original plan is untouched; the revision
        // exposes the replacement exactly on F27..29.
        assert_eq!(plan.sample(28).unwrap().drawing_id, "drawing-13");
        let revised_plan = super::plan(&revised).unwrap();
        assert_eq!(revised_plan.sample(28).unwrap().drawing_id, "drawing-00");
        assert_eq!(revised_plan.sample(26).unwrap(), plan.sample(26).unwrap());
        assert_eq!(revised_plan.sample(30).unwrap(), plan.sample(30).unwrap());
        let stale = plan.diff(&revised_plan).unwrap();
        assert_eq!(stale.stale_outputs, vec![27, 28, 29]);
        assert_eq!(stale.reused_outputs, 45);
        // Negative controls.
        let err = plan.replace_span(20, "drawing-00").unwrap_err();
        assert_eq!(err.code, UNKNOWN_SPAN);
        let err = plan.replace_span(13, "drawing-absent").unwrap_err();
        assert_eq!(err.code, UNKNOWN_DRAWING);
    }

    #[test]
    fn installed_revision_is_stable_and_bounded() {
        let revision = source_revision();
        assert_eq!(revision.len(), 64);
        assert_eq!(revision, source_revision());
        assert_eq!(
            descriptor_revision(&installed_recipe()),
            revision,
            "the canonical descriptor pins one revision"
        );
    }
}
