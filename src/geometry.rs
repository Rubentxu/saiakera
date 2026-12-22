//! Procedural geometry descriptors and bounded mesh generation
//! (SAI-069).
//!
//! This module extends the existing geometry contract — it is not
//! a second scene model. The v1 shapes keep their wire meaning:
//! a box is the [`crate::scene::SubjectShape::Box`] box (sides in
//! meters) and a sphere is the [`crate::modules::Form::Sphere`]
//! sphere (radius in meters); both convert explicitly to and from
//! the v1 types (see the `TryFrom` impls and
//! [`ShapeDescriptor::to_modules`]). Around them this module adds
//! capsule, cylinder, cone, frustum, ellipsoid and a bounded
//! indexed mesh, plus the rod-between-points, extrusion and
//! repeat/mirror operations of [`meshgen`].
//!
//! Core descriptors are independent of any renderer: generation
//! produces plain [`Mesh`] data (positions and normals in meters,
//! `u32` indices) with a stable vertex/index order, so the same
//! descriptor always yields a byte-identical mesh. A future
//! adapter (SAI-072) may feed these meshes to a renderer; nothing
//! here depends on one. General CSG (union, intersection or
//! subtraction of solids) is explicitly out of scope for SAI-069:
//! no descriptor variant and no operation performs a boolean
//! combination, and no unsupported shape is ever silently replaced
//! by a box — it is rejected with [`UNSUPPORTED_SHAPE`].
//!
//! Units follow SAI-043: lengths are [`Meter`] (the world's unit,
//! reused from [`crate::scene`], not redeclared) and angles are
//! [`Radian`]; descriptor fields never carry bare `f32` lengths,
//! so a centimeter can never be read as a meter by type accident.
//! Mesh output positions and normals are plain `[f32; 3]` arrays
//! documented as meters and unit vectors: that is the renderer
//! facing ABI, not a descriptor.
//!
//! Conventions for every generated mesh: right-handed
//! coordinates, Y up, fronts counter-clockwise seen from outside
//! (so signed volume is positive for a closed solid), normals
//! outward and unit length, and shapes centered on the origin
//! unless the operation says otherwise (a rod spans its two
//! declared points; an extrusion rises from `y = 0` to its depth).
//!
//! Budgets are enforced before allocation: tessellation counts
//! are estimated analytically and rejected with a stable code
//! instead of building an oversized mesh. Generation also threads
//! the SAI-048 [`OperationContext`] seams (one charge per mesh,
//! cancellation checked at composite boundaries) through the
//! `*_with_context` entry points; the plain entry points delegate
//! with an unlimited context, like the rest of the library.
//! There is no randomness anywhere in this module: generation is
//! a pure function of the descriptor, so no seed field exists.
//!
//! SAI-162 adds [`inspect`]: read-only queries over a generated
//! mesh (local/world bounds with units and part ID, topology for
//! a declared closed solid or open surface, located findings
//! with repair hints, and volume only when its preconditions
//! hold). Inspection draws nothing, mutates nothing and emits
//! no warning; it keeps the generation/validation contract
//! above untouched.
//!
//! SAI-164 adds the [`ShapeDescriptor::Revolution`] descriptor:
//! a closed radial profile turned about Y (the generalized
//! sphere/capsule revolution), generating a hollow ring when
//! the profile keeps a positive radius and a capped solid when
//! it touches the axis, plus
//! [`bevelled_annulus_profile`], the limited-chamfer profile of
//! an annular dial. The built-in sphere and cylinder
//! tessellations are unchanged.
//!
//! SAI-165 adds the bounded path sweep of [`meshgen`]: a convex
//! profile carried along a polyline path with parallel-transport
//! frames (no flips at bends, inflections or near-vertical
//! tangents), explicit flat end caps on an open rail, and
//! support stations placed by travelled arc length
//! ([`meshgen::support_layout`]) whose end remainder is exposed.
//! The straight extrusion is unchanged.
//!
//! SAI-166 adds the through-hole mounting plate of [`meshgen`]
//! ([`meshgen::PlateWithHole`]): one circular hole cut clean
//! through a planar convex extrusion, with triangulated annular
//! caps (earcutr, ISC — see the evaluation in `meshgen`). The
//! scope is deliberately that single interior hole: general
//! solid booleans stay out of scope, a blind hole is an explicit
//! [`UNSUPPORTED_HOLE_CUT`] rejection, and tangency to the plate
//! edge is rejected below [`MIN_HOLE_CLEARANCE_M`]. The plain
//! convex extrusion path is unchanged.

pub mod inspect;
pub mod meshgen;

use crate::operation::OperationError;
use crate::scene::Meter;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Cow;
use std::error::Error;
use std::fmt;

// ---------------------------------------------------------------------
// Typed units (SAI-043 pattern). `Meter` already exists in
// `crate::scene`; the serde/JsonSchema impls live here so the
// descriptor module never needs a bare `f32` length and `scene.rs`
// stays untouched. `Radian` is the angle twin of `Meter`: no angle
// type existed yet, and SAI-043's rule (wrap, do not pass bare
// numbers) applies to angles the same way.
// ---------------------------------------------------------------------

impl Serialize for Meter {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f32(self.0)
    }
}
impl<'de> Deserialize<'de> for Meter {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        f32::deserialize(deserializer).map(Meter)
    }
}
impl JsonSchema for Meter {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Meter")
    }
    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        f32::json_schema(_generator)
    }
}

/// Angle in radians: the typed unit of every angular descriptor
/// field (SAI-069, following the SAI-043 wrapping rule). In JSON
/// it is a plain number of radians, like [`Meter`] is meters.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Radian(pub f32);
impl Radian {
    /// Zero angle.
    pub const ZERO: Self = Self(0.0);
    /// Angle of `degrees` degrees (the declared unit of v1 camera
    /// fields such as `fov_deg`), converted to radians.
    pub fn from_degrees(degrees: f32) -> Self {
        Self(degrees.to_radians())
    }
    /// This angle expressed in degrees.
    pub fn to_degrees(self) -> f32 {
        self.0.to_degrees()
    }
    /// Whether the angle is a finite number.
    pub fn is_finite(self) -> bool {
        self.0.is_finite()
    }
}
impl Serialize for Radian {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f32(self.0)
    }
}
impl<'de> Deserialize<'de> for Radian {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        f32::deserialize(deserializer).map(Radian)
    }
}
impl JsonSchema for Radian {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Radian")
    }
    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        f32::json_schema(_generator)
    }
}

// ---------------------------------------------------------------------
// Errors and budgets. `GeometryError` mirrors the library's other
// module errors (`modules::SceneError`, `operation::OperationError`):
// stable code, human message, optional datum path, serialized as
// `{"error": {"code", "message", "path"}}`.
// ---------------------------------------------------------------------

/// A dimension is missing, not finite or out of its valid range.
pub const INVALID_DIMENSION: &str = "invalid_dimension";
/// A tessellation count is outside its accepted range.
pub const INVALID_TESSELLATION: &str = "invalid_tessellation";
/// The shape kind is not a procedural descriptor this module can
/// generate; it is never silently replaced by another shape.
pub const UNSUPPORTED_SHAPE: &str = "unsupported_shape";
/// The mesh would exceed the triangle budget.
pub const TRIANGLE_BUDGET_EXCEEDED: &str = "triangle_budget_exceeded";
/// The mesh would exceed the vertex budget.
pub const VERTEX_BUDGET_EXCEEDED: &str = "vertex_budget_exceeded";
/// A composite (repeat) would exceed the total-triangle budget.
pub const TOTAL_BUDGET_EXCEEDED: &str = "total_triangle_budget_exceeded";
/// An index is out of bounds, repeated inside a triangle, or the
/// index count is not a multiple of three.
pub const INVALID_INDEX: &str = "invalid_index";
/// Degenerate input geometry: coincident points, a zero-area
/// profile, a vertex whose computed normal is zero, and kin.
pub const DEGENERATE_GEOMETRY: &str = "degenerate_geometry";
/// An extrusion profile is not a counter-clockwise convex polygon.
pub const INVALID_PROFILE: &str = "invalid_profile";
/// A declared hole cut this module does not support (a blind,
/// non-through hole): rejected, never approximated as through.
pub const UNSUPPORTED_HOLE_CUT: &str = "unsupported_hole_cut";

/// Geometry error with stable code, message and path of the datum.
#[derive(Debug, Clone)]
pub struct GeometryError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `radius` or `size[1]`.
    pub path: Option<String>,
}
impl GeometryError {
    /// Error at `path` (like `size[1]`).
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
    /// The shape `kind` is unsupported here; never a fallback box.
    pub fn unsupported_shape(kind: &str, detail: &str) -> Self {
        Self::new(
            UNSUPPORTED_SHAPE,
            format!("unsupported shape `{kind}`: {detail}"),
        )
    }
}
impl fmt::Display for GeometryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for GeometryError {}
impl Serialize for GeometryError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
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
impl From<OperationError> for GeometryError {
    /// SAI-048 aborts keep their stable code (`operation_cancelled`
    /// / `operation_budget_exceeded`) so callers see one code set.
    fn from(err: OperationError) -> Self {
        Self::new(err.code, err.message)
    }
}

/// Default tessellation around an axis (segments) of the shapes
/// that declare none in v1 documents.
pub const DEFAULT_SEGMENTS: u32 = 16;
/// Default polar divisions (rings) of spheres and capsules.
pub const DEFAULT_RINGS: u32 = 12;
/// Default hemisphere divisions of a capsule.
pub const DEFAULT_HEMISPHERE_RINGS: u32 = 8;
/// Smallest accepted segment count around an axis.
pub const MIN_SEGMENTS: u32 = 3;
/// Largest accepted segment count around an axis.
pub const MAX_SEGMENTS: u32 = 256;
/// Smallest accepted polar division count.
pub const MIN_RINGS: u32 = 2;
/// Largest accepted polar division count.
pub const MAX_RINGS: u32 = 256;
/// Largest accepted hemisphere division count of a capsule.
pub const MAX_HEMISPHERE_RINGS: u32 = 128;
/// Largest accepted repeat count of [`meshgen::repeat`].
pub const MAX_REPEAT_COUNT: u32 = 256;
/// Largest accepted extrusion profile point count.
pub const MAX_PROFILE_POINTS: usize = 256;
/// Largest accepted sweep path point count (SAI-165).
pub const MAX_PATH_POINTS: usize = 1024;
/// Largest accepted support count of one sweep layout.
pub const MAX_SUPPORTS: usize = 1024;
/// Declared tolerance, in meters, of the arc-length arithmetic
/// of a sweep support layout: station spacings are verified
/// against it (layout math runs in `f64` over the declared
/// `f32` points, so residuals stay far below it at meter
/// scales).
pub const SUPPORT_SPACING_TOLERANCE_M: f64 = 1e-4;
/// Smallest accepted ligament, in meters, between a through
/// hole and the plate profile edge (SAI-166): a hole whose
/// clearance to any edge is at or below this bound is a
/// tangency (or a crossing) and is rejected before building,
/// never merged into a coincident or sliver solid.
pub const MIN_HOLE_CLEARANCE_M: f64 = 1e-6;
/// Default per-mesh triangle budget.
pub const DEFAULT_MAX_TRIANGLES: u32 = 65_536;
/// Default per-mesh vertex budget.
pub const DEFAULT_MAX_VERTICES: u32 = 65_536;
/// Default total triangle budget of one composite operation.
pub const DEFAULT_MAX_TOTAL_TRIANGLES: u32 = 262_144;

/// Generation budgets of one mesh (and, for the total, of one
/// composite). Estimates are checked against these before any
/// vertex is allocated; exceeding one is an explicit error with
/// the budget's stable code, never a clamped tessellation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// Maximum triangles of a single generated mesh.
    pub max_triangles: u32,
    /// Maximum vertices of a single generated mesh.
    pub max_vertices: u32,
    /// Maximum triangles summed over one composite operation.
    pub max_total_triangles: u32,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            max_triangles: DEFAULT_MAX_TRIANGLES,
            max_vertices: DEFAULT_MAX_VERTICES,
            max_total_triangles: DEFAULT_MAX_TOTAL_TRIANGLES,
        }
    }
}
impl Budget {
    /// Rejects `(vertices, triangles)` estimates over this budget.
    pub fn check_estimate(&self, vertices: u32, triangles: u32) -> Result<(), GeometryError> {
        if triangles > self.max_triangles {
            return Err(GeometryError::new(
                TRIANGLE_BUDGET_EXCEEDED,
                format!(
                    "the mesh needs {triangles} triangles and the budget allows {}",
                    self.max_triangles
                ),
            ));
        }
        if vertices > self.max_vertices {
            return Err(GeometryError::new(
                VERTEX_BUDGET_EXCEEDED,
                format!(
                    "the mesh needs {vertices} vertices and the budget allows {}",
                    self.max_vertices
                ),
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// Generated mesh. `MeshId` follows the SAI-043 concept-id pattern
// (transparent over `String`) and the SAI-008 take rule: it is the
// Blake3 hex of the canonical descriptor bytes, so the same input
// names the same mesh everywhere and equal ids mean equal meshes.
// ---------------------------------------------------------------------

/// Deterministic identifier of a generated mesh: Blake3 (64 lower
/// hex) of the canonical JSON bytes of its descriptor — for a
/// composite copy, of its base id plus copy index and transform.
/// Same input, same id, same bytes: no allocation order, map
/// iteration or clock ever reaches an id.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeshId(pub String);
impl MeshId {
    /// Builds the identifier from any text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The text of the identifier.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for MeshId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Blake3 hex of `bytes`: the one content-hash rule of this module.
pub(crate) fn content_id(bytes: &[u8]) -> MeshId {
    MeshId(blake3::hash(bytes).to_hex().to_string())
}

/// One mesh vertex: position in meters and outward unit normal.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vertex {
    /// Position in meters, in the mesh's declared frame.
    pub position: [f32; 3],
    /// Outward unit-length normal (no NaN, no zero vector).
    pub normal: [f32; 3],
}

/// A generated mesh: ordered vertices, triangle indices and the
/// kind tag of the descriptor that produced it (`source` is
/// provenance for reports; it is never a fallback shape).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Mesh {
    /// Content-derived deterministic identifier.
    pub id: MeshId,
    /// Stable wire name of the generating descriptor kind.
    pub source: &'static str,
    /// Vertices in generation order (stable for equal inputs).
    pub vertices: Vec<Vertex>,
    /// Triangle corner indices, three per triangle,
    /// counter-clockwise seen from outside.
    pub indices: Vec<u32>,
}
impl Mesh {
    /// Triangle count (`indices.len() / 3` of a valid mesh).
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
    /// Canonical bytes of this mesh (id excluded): what
    /// "byte-identical for equal inputs" is tested against.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.vertices.len() * 24 + self.indices.len() * 4);
        for vertex in &self.vertices {
            for component in vertex.position.iter().chain(vertex.normal.iter()) {
                bytes.extend_from_slice(&component.to_bits().to_le_bytes());
            }
        }
        for index in &self.indices {
            bytes.extend_from_slice(&index.to_le_bytes());
        }
        bytes
    }
    /// Rejects non-finite positions or normals, zero normals,
    /// out-of-bounds or triangle-repeating indices, an index
    /// count that is not a multiple of three, and any over-budget
    /// count. Used on user meshes and before mirroring.
    pub fn validate(&self, budget: &Budget) -> Result<(), GeometryError> {
        if !self.indices.len().is_multiple_of(3) {
            return Err(GeometryError::at(
                INVALID_INDEX,
                format!(
                    "the index count {} is not a multiple of three",
                    self.indices.len()
                ),
                "indices",
            ));
        }
        budget.check_estimate(
            u32::try_from(self.vertices.len()).unwrap_or(u32::MAX),
            u32::try_from(self.triangles()).unwrap_or(u32::MAX),
        )?;
        for (i, vertex) in self.vertices.iter().enumerate() {
            if !vertex.position.iter().all(|v| v.is_finite()) {
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    format!("vertex {i} has a non-finite position"),
                    format!("vertices[{i}].position"),
                ));
            }
            let length_sq: f32 = vertex.normal.iter().map(|v| v * v).sum();
            if !length_sq.is_finite() || length_sq == 0.0 {
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    format!("vertex {i} has a zero or non-finite normal"),
                    format!("vertices[{i}].normal"),
                ));
            }
        }
        let count = self.vertices.len();
        for (t, tri) in self.indices.as_chunks::<3>().0.iter().enumerate() {
            let [a, b, c] = [tri[0], tri[1], tri[2]];
            if a == b || b == c || a == c {
                return Err(GeometryError::at(
                    INVALID_INDEX,
                    format!("triangle {t} repeats an index"),
                    format!("indices[{}]", t * 3),
                ));
            }
            for index in [a, b, c] {
                if usize::try_from(index).unwrap_or(usize::MAX) >= count {
                    return Err(GeometryError::at(
                        INVALID_INDEX,
                        format!("index {index} is out of bounds for {count} vertices"),
                        format!("indices[{}]", t * 3),
                    ));
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// Descriptors. Axes: Y up, centered on the origin; cylinder-like
// shapes run along Y from `-height/2` to `+height/2`. A capsule's
// `length` is its cylinder mid-section, so its total height is
// `length + 2 * radius`. Wire names are snake_case like the v1
// shapes; the box wire (`{"box": {"size": [...]}}`) is byte-equal
// to `scene::SubjectShape::Box` in v1 documents.
// ---------------------------------------------------------------------

fn default_segments() -> u32 {
    DEFAULT_SEGMENTS
}
fn default_rings() -> u32 {
    DEFAULT_RINGS
}
fn default_hemisphere_rings() -> u32 {
    DEFAULT_HEMISPHERE_RINGS
}

/// User-supplied bounded indexed mesh: positions in meters and
/// triangle indices. Generation validates finiteness, bounds and
/// budgets, then computes area-weighted smooth vertex normals in
/// index order (a vertex no non-degenerate triangle reaches is an
/// explicit `degenerate_geometry` error, never a guessed normal).
/// Winding is the caller's declaration and is preserved as given.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeshData {
    /// Vertex positions in meters.
    pub vertices: Vec<[Meter; 3]>,
    /// Triangle indices, three per triangle.
    pub indices: Vec<u32>,
}

/// Procedural shape descriptor (SAI-069). Renderer-independent:
/// [`meshgen::generate`] turns it into a [`Mesh`] deterministically.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShapeDescriptor {
    /// Opaque box — the v1 `scene::SubjectShape::Box` shape.
    Box {
        /// Box sides in [x, y, z], in meters; finite and positive.
        size: [Meter; 3],
    },
    /// Opaque sphere — the v1 `modules::Form::Sphere` shape.
    Sphere {
        /// Sphere radius in meters; finite and positive.
        radius: Meter,
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
        /// Polar divisions from pole to pole.
        #[serde(default = "default_rings")]
        rings: u32,
    },
    /// Capsule along Y: a cylinder of `length` (meters) capped by
    /// two hemispheres of `radius` (meters). Total height is
    /// `length + 2 * radius`; `length` may be zero (a sphere).
    Capsule {
        /// Hemisphere (and cylinder) radius in meters.
        radius: Meter,
        /// Cylinder mid-section length in meters (zero allowed).
        length: Meter,
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
        /// Polar divisions of each hemisphere.
        #[serde(default = "default_hemisphere_rings")]
        hemisphere_rings: u32,
    },
    /// Cylinder along Y with flat caps.
    Cylinder {
        /// Radius in meters; finite and positive.
        radius: Meter,
        /// Height along Y in meters; finite and positive.
        height: Meter,
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
    },
    /// Cone along Y: base radius at `-height/2`, apex at
    /// `+height/2`, one flat bottom cap and no top cap.
    Cone {
        /// Base radius in meters; finite and positive.
        radius: Meter,
        /// Height along Y in meters; finite and positive.
        height: Meter,
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
    },
    /// Frustum (truncated cone) along Y. A radius of exactly zero
    /// at an end makes that end an apex with no cap; at least one
    /// radius must be positive.
    Frustum {
        /// Radius at `-height/2`, in meters (zero allowed).
        radius_bottom: Meter,
        /// Radius at `+height/2`, in meters (zero allowed).
        radius_top: Meter,
        /// Height along Y in meters; finite and positive.
        height: Meter,
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
    },
    /// Ellipsoid centered on the origin with semi-axes `radii`.
    Ellipsoid {
        /// Semi-axes in [x, y, z], in meters; finite and positive.
        radii: [Meter; 3],
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
        /// Polar divisions from pole to pole.
        #[serde(default = "default_rings")]
        rings: u32,
    },
    /// Bounded indexed mesh supplied by the caller.
    IndexedMesh(MeshData),
    /// Closed radial profile turned about the Y axis (SAI-164):
    /// a hollow ring (torus-like) when every profile radius is
    /// positive, a capped solid of revolution when the profile
    /// touches the axis. The profile is a closed loop — the last
    /// segment joins the last point back to the first — turning
    /// into the single seam of the solid.
    Revolution {
        /// Profile points `[radius, y]` in meters, in declared
        /// order: counter-clockwise in the (radius, y) plane
        /// (positive shoelace area), simple (never crossing
        /// itself) and with nonnegative radius. A radius of
        /// exactly zero is an axis (pole) point.
        profile: Vec<[Meter; 2]>,
        /// Segments around the Y axis.
        #[serde(default = "default_segments")]
        segments: u32,
    },
}

fn positive(value: Meter, path: &str) -> Result<(), GeometryError> {
    if value.0.is_finite() && value.0 > 0.0 {
        Ok(())
    } else {
        Err(GeometryError::at(
            INVALID_DIMENSION,
            format!("{path} must be finite and positive, in meters"),
            path.to_string(),
        ))
    }
}
fn nonnegative(value: Meter, path: &str) -> Result<(), GeometryError> {
    if value.0.is_finite() && value.0 >= 0.0 {
        Ok(())
    } else {
        Err(GeometryError::at(
            INVALID_DIMENSION,
            format!("{path} must be finite and nonnegative, in meters"),
            path.to_string(),
        ))
    }
}
fn segments_ok(segments: u32) -> Result<(), GeometryError> {
    if (MIN_SEGMENTS..=MAX_SEGMENTS).contains(&segments) {
        Ok(())
    } else {
        Err(GeometryError::at(
            INVALID_TESSELLATION,
            format!("segments must be between {MIN_SEGMENTS} and {MAX_SEGMENTS}"),
            "segments",
        ))
    }
}
fn rings_ok(rings: u32, max: u32, path: &str) -> Result<(), GeometryError> {
    let min = if path == "hemisphere_rings" {
        1
    } else {
        MIN_RINGS
    };
    if (min..=max).contains(&rings) {
        Ok(())
    } else {
        Err(GeometryError::at(
            INVALID_TESSELLATION,
            format!("{path} must be between {min} and {max}"),
            path.to_string(),
        ))
    }
}

/// The v1 `modules` fields of a descriptor: form, box size in
/// meters and sphere radius in meters (exactly one dimension
/// field is set, matching [`crate::modules::Instance`]).
pub type ModulesProjection = (crate::modules::Form, Option<[f32; 3]>, Option<f32>);

impl ShapeDescriptor {
    /// Stable wire name of this descriptor kind (mesh `source`).
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Box { .. } => "box",
            Self::Sphere { .. } => "sphere",
            Self::Capsule { .. } => "capsule",
            Self::Cylinder { .. } => "cylinder",
            Self::Cone { .. } => "cone",
            Self::Frustum { .. } => "frustum",
            Self::Ellipsoid { .. } => "ellipsoid",
            Self::IndexedMesh(_) => "indexed_mesh",
            Self::Revolution { .. } => "revolution",
        }
    }

    /// Validates every dimension and tessellation count. This is
    /// structural only (no budget): [`meshgen::generate`] adds the
    /// analytic budget estimate before allocating anything.
    pub fn validate(&self) -> Result<(), GeometryError> {
        match self {
            Self::Box { size } => {
                for (i, side) in size.iter().enumerate() {
                    positive(*side, &format!("size[{i}]"))?;
                }
                Ok(())
            }
            Self::Sphere {
                radius,
                segments,
                rings,
            } => {
                positive(*radius, "radius")?;
                segments_ok(*segments)?;
                rings_ok(*rings, MAX_RINGS, "rings")
            }
            Self::Capsule {
                radius,
                length,
                segments,
                hemisphere_rings,
            } => {
                positive(*radius, "radius")?;
                nonnegative(*length, "length")?;
                segments_ok(*segments)?;
                rings_ok(*hemisphere_rings, MAX_HEMISPHERE_RINGS, "hemisphere_rings")
            }
            Self::Cylinder {
                radius,
                height,
                segments,
            } => {
                positive(*radius, "radius")?;
                positive(*height, "height")?;
                segments_ok(*segments)
            }
            Self::Cone {
                radius,
                height,
                segments,
            } => {
                positive(*radius, "radius")?;
                positive(*height, "height")?;
                segments_ok(*segments)
            }
            Self::Frustum {
                radius_bottom,
                radius_top,
                height,
                segments,
            } => {
                nonnegative(*radius_bottom, "radius_bottom")?;
                nonnegative(*radius_top, "radius_top")?;
                if radius_bottom.0 == 0.0 && radius_top.0 == 0.0 {
                    return Err(GeometryError::at(
                        INVALID_DIMENSION,
                        "at least one frustum radius must be positive",
                        "radius_top",
                    ));
                }
                positive(*height, "height")?;
                segments_ok(*segments)
            }
            Self::Ellipsoid {
                radii,
                segments,
                rings,
            } => {
                for (i, axis) in radii.iter().enumerate() {
                    positive(*axis, &format!("radii[{i}]"))?;
                }
                segments_ok(*segments)?;
                rings_ok(*rings, MAX_RINGS, "rings")
            }
            Self::IndexedMesh(data) => validate_mesh_data(data),
            Self::Revolution { profile, segments } => {
                validate_revolution_profile(profile)?;
                segments_ok(*segments)
            }
        }
    }

    /// The v1 `modules` projection of this descriptor: `(form,
    /// size, radius)`. Only box and sphere have one; every other
    /// kind is an explicit [`UNSUPPORTED_SHAPE`] error naming the
    /// kind — it is never projected to a box.
    pub fn to_modules(&self) -> Result<ModulesProjection, GeometryError> {
        match self {
            Self::Box { size } => Ok((
                crate::modules::Form::Box,
                Some([size[0].0, size[1].0, size[2].0]),
                None,
            )),
            Self::Sphere { radius, .. } => Ok((crate::modules::Form::Sphere, None, Some(radius.0))),
            Self::Capsule { .. }
            | Self::Cylinder { .. }
            | Self::Cone { .. }
            | Self::Frustum { .. }
            | Self::Ellipsoid { .. }
            | Self::IndexedMesh(_)
            | Self::Revolution { .. } => Err(GeometryError::unsupported_shape(
                self.kind_name(),
                "v1 module instances declare only box and sphere",
            )),
        }
    }

    /// Descriptor of a v1 [`crate::modules::Instance`]: a box from
    /// its `size`, a sphere (default tessellation) from its
    /// `radius`. The match is exhaustive over [`crate::modules::Form`]
    /// so a future v1 form cannot silently become a box here.
    pub fn from_modules_instance(
        instance: &crate::modules::Instance,
    ) -> Result<Self, GeometryError> {
        let descriptor = match instance.form {
            crate::modules::Form::Box => {
                let size = instance.size.ok_or_else(|| {
                    GeometryError::at(
                        INVALID_DIMENSION,
                        "a box instance must declare its size, in meters",
                        "size",
                    )
                })?;
                Self::Box {
                    size: [Meter(size[0]), Meter(size[1]), Meter(size[2])],
                }
            }
            crate::modules::Form::Sphere => {
                let radius = instance.radius.ok_or_else(|| {
                    GeometryError::at(
                        INVALID_DIMENSION,
                        "a sphere instance must declare its radius, in meters",
                        "radius",
                    )
                })?;
                Self::Sphere {
                    radius: Meter(radius),
                    segments: DEFAULT_SEGMENTS,
                    rings: DEFAULT_RINGS,
                }
            }
        };
        descriptor.validate()?;
        Ok(descriptor)
    }
}

fn validate_mesh_data(data: &MeshData) -> Result<(), GeometryError> {
    if data.vertices.is_empty() || data.indices.is_empty() {
        return Err(GeometryError::new(
            DEGENERATE_GEOMETRY,
            "an indexed mesh declares at least one vertex and one triangle",
        ));
    }
    if !data.indices.len().is_multiple_of(3) {
        return Err(GeometryError::at(
            INVALID_INDEX,
            format!(
                "the index count {} is not a multiple of three",
                data.indices.len()
            ),
            "indices",
        ));
    }
    for (i, vertex) in data.vertices.iter().enumerate() {
        for (k, component) in vertex.iter().enumerate() {
            if !component.0.is_finite() {
                return Err(GeometryError::at(
                    DEGENERATE_GEOMETRY,
                    format!("vertex {i} component {k} must be finite, in meters"),
                    format!("vertices[{i}][{k}]"),
                ));
            }
        }
    }
    let count = u32::try_from(data.vertices.len()).unwrap_or(u32::MAX);
    for (t, tri) in data.indices.as_chunks::<3>().0.iter().enumerate() {
        let [a, b, c] = [tri[0], tri[1], tri[2]];
        if a == b || b == c || a == c {
            return Err(GeometryError::at(
                INVALID_INDEX,
                format!("triangle {t} repeats an index"),
                format!("indices[{}]", t * 3),
            ));
        }
        for index in [a, b, c] {
            if index >= count {
                return Err(GeometryError::at(
                    INVALID_INDEX,
                    format!(
                        "index {index} is out of bounds for {} vertices",
                        data.vertices.len()
                    ),
                    format!("indices[{}]", t * 3),
                ));
            }
        }
    }
    Ok(())
}

/// Orientation cross product (b - a) x (c - a) in `f64`.
fn orient(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

/// Whether `p` lies on segment `ab`, endpoints included. Only
/// consulted for collinear triples, with exact `f64` arithmetic
/// over the declared `f32` values.
fn on_segment(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> bool {
    p.0 >= a.0.min(b.0) && p.0 <= a.0.max(b.0) && p.1 >= a.1.min(b.1) && p.1 <= a.1.max(b.1)
}

/// Whether segments `ab` and `cd` meet at any point, endpoints
/// included (a proper crossing, a touch, or an overlap).
fn segments_meet(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    let (o1, o2, o3, o4) = (
        orient(a, b, c),
        orient(a, b, d),
        orient(c, d, a),
        orient(c, d, b),
    );
    if o1 == 0.0 && on_segment(a, b, c) {
        return true;
    }
    if o2 == 0.0 && on_segment(a, b, d) {
        return true;
    }
    if o3 == 0.0 && on_segment(c, d, a) {
        return true;
    }
    if o4 == 0.0 && on_segment(c, d, b) {
        return true;
    }
    (o1 > 0.0) != (o2 > 0.0) && (o3 > 0.0) != (o4 > 0.0)
}

/// Validates one closed revolution profile (SAI-164) before any
/// expansion: bounded point count, finite points, nonnegative
/// radius, no coincident neighbours, positive (counter-clockwise)
/// area in the (radius, y) plane, and no self-intersection —
/// including the closing segment and any repeated point. Runs in
/// `f64` over the declared values so large coordinates cannot
/// overflow the tests.
fn validate_revolution_profile(profile: &[[Meter; 2]]) -> Result<(), GeometryError> {
    let n = profile.len();
    if !(3..=MAX_PROFILE_POINTS).contains(&n) {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            format!("the revolution profile needs between 3 and {MAX_PROFILE_POINTS} points"),
            "profile",
        ));
    }
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(n);
    for (i, point) in profile.iter().enumerate() {
        if !point[0].0.is_finite() || !point[1].0.is_finite() {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("profile point {i} must be finite, in meters"),
                format!("profile[{i}]"),
            ));
        }
        if point[0].0 < 0.0 {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!(
                    "profile point {i} has a negative radius ({} m); a turned profile stays on or after the axis",
                    point[0].0
                ),
                format!("profile[{i}][0]"),
            ));
        }
        points.push((f64::from(point[0].0), f64::from(point[1].0)));
    }
    let mut area2 = 0.0f64;
    for i in 0..n {
        let (r0, y0) = points[i];
        let (r1, y1) = points[(i + 1) % n];
        if r0 == r1 && y0 == y1 {
            return Err(GeometryError::at(
                INVALID_PROFILE,
                format!("profile points {i} and {} coincide", (i + 1) % n),
                format!("profile[{i}]"),
            ));
        }
        area2 += r0 * y1 - r1 * y0;
    }
    if !area2.is_finite() || area2 == 0.0 {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            "the revolution profile has zero area",
            "profile",
        ));
    }
    if area2 < 0.0 {
        return Err(GeometryError::at(
            INVALID_PROFILE,
            "the revolution profile must be counter-clockwise in the (radius, y) plane (positive shoelace area)",
            "profile",
        ));
    }
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        for j in (i + 1)..n {
            let c = points[j];
            let d = points[(j + 1) % n];
            let adjacent = j == i + 1 || (i == 0 && j == n - 1);
            if adjacent {
                // Adjacent segments share one endpoint; only a
                // backtrack past it (a zero-width spike) is a
                // defect: the far endpoint lying on the shared
                // segment beyond the shared point.
                let (shared, far, other) = if j == i + 1 { (b, d, a) } else { (a, c, d) };
                let backtrack = orient(shared, far, other) == 0.0
                    && (far.0 - shared.0) * (other.0 - shared.0)
                        + (far.1 - shared.1) * (other.1 - shared.1)
                        > 0.0
                    && on_segment(shared, far, other);
                if backtrack {
                    return Err(GeometryError::at(
                        INVALID_PROFILE,
                        format!(
                            "the revolution profile backtracks at point {} (a zero-width spike)",
                            (j + 1) % n
                        ),
                        format!("profile[{}]", (j + 1) % n),
                    ));
                }
            } else if segments_meet(a, b, c, d) {
                return Err(GeometryError::at(
                    INVALID_PROFILE,
                    format!("the revolution profile crosses itself between segments {i} and {j}"),
                    format!("profile[{j}]"),
                ));
            }
        }
    }
    Ok(())
}

/// Closed counter-clockwise profile `[radius, y]` of an annular
/// dial with a limited chamfer on every rim corner (SAI-164):
/// inner and outer radii and `thickness` in meters, centered on
/// `y = 0`. A zero `bevel` yields the plain four-corner annulus;
/// a positive bevel cuts each corner with a 45-degree segment of
/// leg `bevel` (meters). The bevel must be strictly smaller than
/// half the thickness and than half the radial width, or the
/// flat faces it cuts into would vanish — an impossible bevel is
/// an explicit [`INVALID_DIMENSION`] error naming the limit,
/// never a clamped profile. An inner radius of zero yields the
/// solid-disc profile (axis points at both ends); callers that
/// must keep a hollow centre pass a positive inner radius.
pub fn bevelled_annulus_profile(
    inner_radius: Meter,
    outer_radius: Meter,
    thickness: Meter,
    bevel: Meter,
) -> Result<Vec<[Meter; 2]>, GeometryError> {
    nonnegative(inner_radius, "inner_radius")?;
    positive(outer_radius, "outer_radius")?;
    positive(thickness, "thickness")?;
    nonnegative(bevel, "bevel")?;
    let (ri, ro, t, b) = (inner_radius.0, outer_radius.0, thickness.0, bevel.0);
    if ro <= ri {
        return Err(GeometryError::at(
            INVALID_DIMENSION,
            format!(
                "outer_radius ({ro} m) must be greater than inner_radius ({ri} m), or the dial has no rim width"
            ),
            "outer_radius",
        ));
    }
    if b > 0.0 {
        let half_t = t * 0.5;
        if b >= half_t {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                format!(
                    "bevel ({b} m) must be smaller than half the thickness ({half_t} m), or the side walls vanish"
                ),
                "bevel",
            ));
        }
        let half_width = (ro - ri) * 0.5;
        if b >= half_width {
            return Err(GeometryError::at(
                INVALID_DIMENSION,
                format!(
                    "bevel ({b} m) must be smaller than half the radial width ({half_width} m), or the flat faces vanish"
                ),
                "bevel",
            ));
        }
    }
    let ht = t * 0.5;
    let point = |radius: f32, y: f32| [Meter(radius), Meter(y)];
    Ok(if b == 0.0 {
        vec![point(ri, -ht), point(ro, -ht), point(ro, ht), point(ri, ht)]
    } else {
        vec![
            point(ri + b, -ht),
            point(ro - b, -ht),
            point(ro, -ht + b),
            point(ro, ht - b),
            point(ro - b, ht),
            point(ri + b, ht),
            point(ri, ht - b),
            point(ri, -ht + b),
        ]
    })
}

impl TryFrom<crate::scene::SubjectShape> for ShapeDescriptor {
    type Error = GeometryError;
    /// The v1 box converts as itself (same meters, same wire).
    /// A GLB subject has no procedural descriptor: refusing it
    /// here is the point — its `fallback_size` box is taken only
    /// when the caller builds [`ShapeDescriptor::Box`] explicitly.
    fn try_from(shape: crate::scene::SubjectShape) -> Result<Self, GeometryError> {
        match shape {
            crate::scene::SubjectShape::Box { size } => Ok(Self::Box {
                size: [Meter(size[0]), Meter(size[1]), Meter(size[2])],
            }),
            crate::scene::SubjectShape::Glb { .. } => Err(GeometryError::unsupported_shape(
                "glb",
                "a GLB subject is not a procedural descriptor; declare its fallback box explicitly as a box descriptor",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Meter as SceneMeter, SubjectShape};

    fn m(value: f32) -> Meter {
        Meter(value)
    }

    /// AC1 (v1 anchor): the geometry box reads the exact v1
    /// SubjectShape box JSON and writes it back number for number.
    #[test]
    fn box_v1_json_round_trips_through_subject_shape() {
        let v1 = r#"{"box":{"size":[2.4,1.4,1.6]}}"#;
        let shape: SubjectShape = serde_json::from_str(v1).unwrap();
        let descriptor = ShapeDescriptor::try_from(shape).unwrap();
        assert_eq!(
            descriptor,
            ShapeDescriptor::Box {
                size: [m(2.4), m(1.4), m(1.6)]
            }
        );
        assert_eq!(serde_json::to_string(&descriptor).unwrap(), v1);
        let back: SubjectShape =
            serde_json::from_str(&serde_json::to_string(&descriptor).unwrap()).unwrap();
        assert_eq!(
            back,
            SubjectShape::Box {
                size: [2.4, 1.4, 1.6]
            }
        );
    }

    /// AC1/AC2 (v1 anchor): a GLB subject is refused explicitly —
    /// never silently generated as its fallback box.
    #[test]
    fn glb_subject_is_refused_never_a_box() {
        let shape = SubjectShape::Glb {
            path: "carro.glb".to_string(),
            fallback_size: [2.4, 1.4, 1.6],
        };
        let err = ShapeDescriptor::try_from(shape).unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_SHAPE);
        assert!(err.message.contains("glb"), "{err}");
    }

    /// AC1 (v1 anchor): modules box/sphere instances convert with
    /// their meters intact; sphere tessellation defaults apply.
    #[test]
    fn modules_instances_convert_to_descriptors() {
        let instance: crate::modules::Instance = serde_json::from_str(
            r#"{"id":"caja","form":"box","size":[6,0.6,3],"position":[0,0,0]}"#,
        )
        .unwrap();
        let descriptor = ShapeDescriptor::from_modules_instance(&instance).unwrap();
        assert_eq!(
            descriptor,
            ShapeDescriptor::Box {
                size: [m(6.0), m(0.6), m(3.0)]
            }
        );
        let (form, size, radius) = descriptor.to_modules().unwrap();
        assert_eq!(form, crate::modules::Form::Box);
        assert_eq!(size, Some([6.0, 0.6, 3.0]));
        assert_eq!(radius, None);

        let sphere: crate::modules::Instance = serde_json::from_str(
            r#"{"id":"lentes","form":"sphere","radius":0.11,"position":[-3.2,2.3,0]}"#,
        )
        .unwrap();
        let descriptor = ShapeDescriptor::from_modules_instance(&sphere).unwrap();
        assert_eq!(
            descriptor,
            ShapeDescriptor::Sphere {
                radius: m(0.11),
                segments: DEFAULT_SEGMENTS,
                rings: DEFAULT_RINGS,
            }
        );
        let (form, size, radius) = descriptor.to_modules().unwrap();
        assert_eq!(form, crate::modules::Form::Sphere);
        assert_eq!(size, None);
        assert_eq!(radius, Some(0.11));
    }

    /// AC2: new kinds have no v1 modules projection and refuse
    /// explicitly instead of projecting to a box.
    #[test]
    fn new_kinds_refuse_modules_projection() {
        let capsule = ShapeDescriptor::Capsule {
            radius: m(0.5),
            length: m(1.0),
            segments: 16,
            hemisphere_rings: 8,
        };
        let err = capsule.to_modules().unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_SHAPE);
        assert!(err.message.contains("capsule"), "{err}");
    }

    /// AC2: wire names outside the contract (CSG included, which
    /// stays deferred) fail deserialization instead of defaulting
    /// to any shape.
    #[test]
    fn unknown_shape_names_fail_deserialization() {
        for wire in [
            r#"{"torus":{"radius":1.0}}"#,
            r#"{"csg":{"op":"union"}}"#,
            r#"{"box":{"size":[1.0,2.0]}}"#,
        ] {
            let err = serde_json::from_str::<ShapeDescriptor>(wire).unwrap_err();
            assert!(!err.to_string().is_empty(), "{wire}");
        }
    }

    /// AC1: sphere JSON without tessellation reads the defaults
    /// (the v1 sphere declared only a radius).
    #[test]
    fn sphere_without_tessellation_reads_defaults() {
        let descriptor: ShapeDescriptor =
            serde_json::from_str(r#"{"sphere":{"radius":0.5}}"#).unwrap();
        assert_eq!(
            descriptor,
            ShapeDescriptor::Sphere {
                radius: m(0.5),
                segments: DEFAULT_SEGMENTS,
                rings: DEFAULT_RINGS,
            }
        );
    }

    /// AC1: every new descriptor validates; bad dimensions and
    /// tessellations name their datum path and stable code.
    #[test]
    fn every_descriptor_validates_and_names_bad_data() {
        for descriptor in [
            ShapeDescriptor::Box {
                size: [m(1.0), m(2.0), m(3.0)],
            },
            ShapeDescriptor::Capsule {
                radius: m(0.5),
                length: m(0.0),
                segments: 16,
                hemisphere_rings: 1,
            },
            ShapeDescriptor::Cylinder {
                radius: m(0.5),
                height: m(2.0),
                segments: 3,
            },
            ShapeDescriptor::Cone {
                radius: m(0.5),
                height: m(2.0),
                segments: 16,
            },
            ShapeDescriptor::Frustum {
                radius_bottom: m(0.0),
                radius_top: m(0.5),
                height: m(2.0),
                segments: 16,
            },
            ShapeDescriptor::Ellipsoid {
                radii: [m(1.0), m(2.0), m(3.0)],
                segments: 16,
                rings: 2,
            },
        ] {
            descriptor.validate().unwrap();
        }
        let cases: [(ShapeDescriptor, &str, &str); 6] = [
            (
                ShapeDescriptor::Box {
                    size: [m(1.0), m(0.0), m(3.0)],
                },
                INVALID_DIMENSION,
                "size[1]",
            ),
            (
                ShapeDescriptor::Capsule {
                    radius: m(f32::NAN),
                    length: m(1.0),
                    segments: 16,
                    hemisphere_rings: 8,
                },
                INVALID_DIMENSION,
                "radius",
            ),
            (
                ShapeDescriptor::Cylinder {
                    radius: m(0.5),
                    height: m(2.0),
                    segments: 2,
                },
                INVALID_TESSELLATION,
                "segments",
            ),
            (
                ShapeDescriptor::Cone {
                    radius: m(0.5),
                    height: m(-1.0),
                    segments: 16,
                },
                INVALID_DIMENSION,
                "height",
            ),
            (
                ShapeDescriptor::Frustum {
                    radius_bottom: m(0.0),
                    radius_top: m(0.0),
                    height: m(1.0),
                    segments: 16,
                },
                INVALID_DIMENSION,
                "radius_top",
            ),
            (
                ShapeDescriptor::Ellipsoid {
                    radii: [m(1.0), m(2.0), m(3.0)],
                    segments: 16,
                    rings: 1,
                },
                INVALID_TESSELLATION,
                "rings",
            ),
        ];
        for (descriptor, code, path) in cases {
            let err = descriptor.validate().unwrap_err();
            assert_eq!(err.code, code, "{descriptor:?}");
            assert_eq!(err.path.as_deref(), Some(path), "{descriptor:?}");
        }
    }

    /// AC1 (units): Meter reuses the SAI-043 type as a plain JSON
    /// number; Radian converts from declared degrees like
    /// Centimeter converts from meters.
    #[test]
    fn typed_units_serialize_as_plain_numbers() {
        assert_eq!(serde_json::to_string(&m(2.5)).unwrap(), "2.5");
        let read: SceneMeter = serde_json::from_str("2").unwrap();
        assert_eq!(read, SceneMeter(2.0));
        let angle = Radian::from_degrees(180.0);
        assert!((angle.0 - core::f32::consts::PI).abs() < 1e-6);
        assert!((angle.to_degrees() - 180.0).abs() < 1e-4);
        assert_eq!(serde_json::to_string(&angle).unwrap(), "3.1415927");
        let read_back: Radian = serde_json::from_str("3.1415927").unwrap();
        assert!((read_back.0 - core::f32::consts::PI).abs() < 1e-6);
    }

    /// The error serializes with the library's module shape.
    #[test]
    fn geometry_error_serializes_with_stable_code() {
        let err = GeometryError::at(INVALID_DIMENSION, "must be positive", "radius");
        let value = serde_json::to_value(&err).unwrap();
        assert_eq!(value["error"]["code"], INVALID_DIMENSION);
        assert_eq!(value["error"]["path"], "radius");
    }
}
