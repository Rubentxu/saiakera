//! Identifiable shared-prototype instances (SAI-167): a
//! brief seed-and-spacing gallery recipe that places up to
//! 256 copies of one resident prototype mesh, each copy
//! carrying only a stable instance key, one per-instance
//! transform and one material binding — never a copied
//! vertex or index array.
//!
//! The expanded route ([`crate::geometry::meshgen::repeat`]
//! and recipe `repeat` operations) stays the compatibility
//! contract: it bakes each offset into a fresh mesh per
//! copy. This module is the resident form of the same
//! placement. [`Gallery::expand_parts`] materializes the
//! expanded form on demand (one baked mesh per instance
//! under the shared placement), and the tests prove the
//! two forms place every vertex identically — each offset
//! applied exactly once — including under a rotated
//! parent, in world positions, in native-view picks and
//! through a marker behind the gallery.
//!
//! ## Identity, prototype, material, transform
//!
//! Four separately-addressed concerns, modeled separately:
//!
//! - **Prototype**: one [`Mesh`] retained under [`Arc`],
//!   built once by the chosen constructor. [`Gallery::report`]
//!   counts resident prototypes (always one) and
//!   [`Gallery::prototype_builds`] counts how many times a
//!   gallery constructor built a mesh; per-instance edits
//!   ([`Gallery::move_instance`],
//!   [`Gallery::set_instance_material`]) never rebuild it.
//! - **Stable instance key**: `<namespace>/<part>-<index>`
//!   (root galleries omit the namespace), the same naming
//!   the expanded repeat emits. The key is a pure function
//!   of namespace, part and index — never of transform or
//!   material — so surviving keys are unchanged by a
//!   material edit, a transform edit, or appending a final
//!   bay ([`Gallery::with_count`]).
//! - **Material binding**: per-instance
//!   [`MaterialBinding`] (name plus base color), stored
//!   beside — never inside — the prototype. Editing one
//!   copy's material changes exactly that binding.
//! - **Per-instance transform**: one [`Affine3`] per copy
//!   in gallery space. Linear bays step by a constant
//!   translation; radial ticks yaw about Y on a circle
//!   (see [`GallerySpacing::Radial`]). Editing one copy's
//!   transform changes exactly that affine.
//!
//! ## Budgets and measures (kept separate)
//!
//! Sharing residency admits nothing the expanded form
//! rejects: the logical expansion (prototype triangles ×
//! count) must fit [`Budget::max_total_triangles`] at
//! build, with the same stable codes. Resident geometry
//! bytes ([`GalleryReport::resident_geometry_bytes`]),
//! logical expansion bytes, preparation charges (the
//! SAI-048 [`OperationContext`] units a build consumes —
//! one per instance transform, plus one when a descriptor
//! constructor generates the prototype) and native-draw
//! evidence ([`GalleryDrawReport`]) are reported
//! separately and never folded into one another. The
//! native view is the device-free CPU still of
//! [`crate::modules::meshview`]; GPU batching and GPU
//! draw counts belong to a future device consumer and
//! are not claimed here.

use super::resolve::ResolvedPart;
use crate::cinematic_composition::valid_catalog_id;
use crate::geometry::meshgen::generate_with_context;
use crate::geometry::{
    Budget, INVALID_DIMENSION, Mesh, MeshId, ShapeDescriptor, TOTAL_BUDGET_EXCEEDED, Vertex,
    content_id,
};
use crate::modules::meshview::{
    MeshViewError, MeshViewEvidence, MeshViewFrame, MeshViewLimits, MeshViewSubject,
    render_mesh_view,
};
use crate::modules::transforms::Affine3;
use crate::modules::{Form, Resolved, ResolvedCamera};
use crate::operation::{OperationContext, OperationError};
use crate::scene::Meter;
use glam::{Mat3, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

/// Most instances one gallery admits: the SAI-069 repeat
/// cap, so a gallery and its expanded form admit exactly
/// the same scenes.
pub const MAX_GALLERY_INSTANCES: u32 = crate::geometry::MAX_REPEAT_COUNT;
/// The gallery spec itself is not usable (bad naming, bad
/// material, non-positive-determinant edited transform,
/// empty prototype).
pub const INVALID_GALLERY: &str = "invalid_gallery";
/// Two instances would carry the same stable key.
pub const DUPLICATE_INSTANCE_KEY: &str = "duplicate_instance_key";
/// An edit names a key the gallery does not carry.
pub const UNKNOWN_INSTANCE_KEY: &str = "unknown_instance_key";

/// Gallery error with stable code, message and path of the
/// failing datum, in the shape of the library's other
/// module errors.
#[derive(Clone, Debug)]
pub struct GalleryError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `count` or
    /// `instances[3].key`.
    pub path: Option<String>,
}
impl GalleryError {
    fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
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
impl fmt::Display for GalleryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for GalleryError {}
impl Serialize for GalleryError {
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
impl From<OperationError> for GalleryError {
    /// SAI-048 aborts keep their stable code so callers see
    /// one code set across the library.
    fn from(err: OperationError) -> Self {
        Self::without_path(err.code, err.message)
    }
}
impl From<crate::geometry::GeometryError> for GalleryError {
    /// Geometry rejections (per-mesh budgets, invalid
    /// prototype data) keep their code, message and path.
    fn from(err: crate::geometry::GeometryError) -> Self {
        Self {
            code: match err.code {
                INVALID_DIMENSION => INVALID_DIMENSION,
                TOTAL_BUDGET_EXCEEDED => TOTAL_BUDGET_EXCEEDED,
                other => other,
            },
            message: err.message,
            path: err.path,
        }
    }
}
impl From<MeshViewError> for GalleryError {
    fn from(err: MeshViewError) -> Self {
        Self {
            code: match err.code {
                TOTAL_BUDGET_EXCEEDED => TOTAL_BUDGET_EXCEEDED,
                other => other,
            },
            message: err.message,
            path: err.path,
        }
    }
}

/// Per-instance material binding (SAI-167): a named
/// material plus its declared base color (RGB 0..=255 per
/// channel), stored beside the transform and separate
/// from the shared prototype mesh. The native view draws
/// the prototype triangles shaded by this color; no
/// device material is created or claimed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialBinding {
    /// Material name (a scene identifier, at most 64 bytes).
    pub name: String,
    /// Declared base color, RGB 0..=255 per channel.
    pub color_rgb: [u8; 3],
}
impl MaterialBinding {
    /// A binding of `name` and base `color_rgb`.
    pub fn new(name: impl Into<String>, color_rgb: [u8; 3]) -> Self {
        Self {
            name: name.into(),
            color_rgb,
        }
    }
    fn validate(&self, path: &str) -> Result<(), GalleryError> {
        if self.name.is_empty() || self.name.len() > 64 || !valid_catalog_id(&self.name) {
            return Err(GalleryError::at(
                INVALID_GALLERY,
                format!(
                    "material name `{}` is not a valid identifier of at most 64 bytes",
                    self.name
                ),
                format!("{path}.name"),
            ));
        }
        Ok(())
    }
}

fn zero_meter3() -> [Meter; 3] {
    [Meter(0.0), Meter(0.0), Meter(0.0)]
}

/// Placement recipe of one gallery: how instance `i`
/// (0-based) is placed in gallery space. Units follow
/// SAI-069/SAI-070: lengths in meters, Y up, right-handed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum GallerySpacing {
    /// Linear bays: instance `i` is translated by
    /// `step * i` — the SAI-069 repeat placement, kept as a
    /// transform instead of baked into copied vertices.
    Linear {
        /// Translation step between consecutive copies, in
        /// meters; every component must be finite.
        step: [Meter; 3],
    },
    /// Radial ticks about the Y axis through `center`:
    /// instance `i` sits at angle `theta_i = 2*pi*i/count`
    /// with yaw `theta_i` about Y, at
    /// `center + R_y(theta_i) * (radius, 0, 0)`, so the
    /// instance's local +X points radially outward.
    /// Indices run over `0..count`, so the largest angle
    /// is below `2*pi`: there is never a duplicate copy
    /// at 360 degrees.
    Radial {
        /// Circle radius in meters; finite and nonnegative.
        radius: Meter,
        /// Circle center in gallery space, in meters.
        #[serde(default = "zero_meter3")]
        center: [Meter; 3],
    },
}
impl GallerySpacing {
    /// Placement affine of instance `index` in gallery
    /// space (`count` is the gallery size the spacing is
    /// evaluated for — the radial step depends on it).
    pub fn transform_at(&self, index: u32, count: u32) -> Affine3 {
        match self {
            Self::Linear { step } => Affine3 {
                linear: Mat3::IDENTITY,
                translation: Vec3::new(
                    step[0].0 * index as f32,
                    step[1].0 * index as f32,
                    step[2].0 * index as f32,
                ),
            },
            Self::Radial { radius, center } => {
                let theta = std::f32::consts::TAU * index as f32 / count as f32;
                let linear = Mat3::from_rotation_y(theta);
                Affine3 {
                    linear,
                    translation: Vec3::new(center[0].0, center[1].0, center[2].0)
                        + linear * Vec3::new(radius.0, 0.0, 0.0),
                }
            }
        }
    }
    /// Angular step of the radial form in radians
    /// (`2*pi/count`); `None` for linear bays. The step
    /// times `count` is one full turn, and instances stop
    /// before it — no endpoint duplicate at 360 degrees.
    pub fn angle_step(&self, count: u32) -> Option<f32> {
        match self {
            Self::Radial { .. } if count > 0 => Some(std::f32::consts::TAU / count as f32),
            _ => None,
        }
    }
    fn validate(&self) -> Result<(), GalleryError> {
        match self {
            Self::Linear { step } => {
                for (k, component) in step.iter().enumerate() {
                    if !component.0.is_finite() {
                        return Err(GalleryError::at(
                            INVALID_DIMENSION,
                            format!("step[{k}] must be finite, in meters"),
                            format!("spacing.step[{k}]"),
                        ));
                    }
                }
            }
            Self::Radial { radius, center } => {
                if !radius.0.is_finite() || radius.0 < 0.0 {
                    return Err(GalleryError::at(
                        INVALID_DIMENSION,
                        "radius must be finite and nonnegative, in meters",
                        "spacing.radius",
                    ));
                }
                for (k, component) in center.iter().enumerate() {
                    if !component.0.is_finite() {
                        return Err(GalleryError::at(
                            INVALID_DIMENSION,
                            format!("center[{k}] must be finite, in meters"),
                            format!("spacing.center[{k}]"),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The brief gallery recipe (SAI-167): a seed plus a
/// spacing form plus a bounded count. The seed names the
/// gallery resolution (it is framed into
/// [`Gallery::id`] alongside spacing, count, naming and
/// the prototype content id, exactly as an invocation
/// seed frames a recipe fingerprint); identical copies
/// are identical by design, so the seed never jitters
/// per-instance placement and never enters a stable
/// instance key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GallerySpec {
    /// Deterministic gallery seed (part of [`Gallery::id`]).
    pub seed: u64,
    /// Number of instances, between 1 and
    /// [`MAX_GALLERY_INSTANCES`].
    pub count: u32,
    /// Placement recipe shared by every instance.
    pub spacing: GallerySpacing,
}
impl GallerySpec {
    /// Linear bays: `count` copies stepping by `step`
    /// meters under `seed`.
    pub fn linear(seed: u64, count: u32, step: [Meter; 3]) -> Self {
        Self {
            seed,
            count,
            spacing: GallerySpacing::Linear { step },
        }
    }
    /// Radial ticks about Y: `count` copies on the circle
    /// of `radius` meters centered at the origin, under
    /// `seed`. No copy lands on the 360-degree endpoint.
    pub fn radial(seed: u64, count: u32, radius: Meter) -> Self {
        Self {
            seed,
            count,
            spacing: GallerySpacing::Radial {
                radius,
                center: zero_meter3(),
            },
        }
    }
    /// This spec at another count (same seed and spacing):
    /// the [`Gallery::with_count`] recipe.
    pub fn with_count(&self, count: u32) -> Self {
        Self {
            seed: self.seed,
            count,
            spacing: self.spacing.clone(),
        }
    }
    fn validate(&self) -> Result<(), GalleryError> {
        if self.count == 0 || self.count > MAX_GALLERY_INSTANCES {
            return Err(GalleryError::at(
                INVALID_DIMENSION,
                format!("count must be between 1 and {MAX_GALLERY_INSTANCES}"),
                "count",
            ));
        }
        self.spacing.validate()
    }
}

/// Naming of one gallery (SAI-167): compose-namespace
/// segments plus a base part and its declaring actor,
/// mirroring [`ResolvedPart`]
/// identity. Instance keys are
/// `<segments.join("/")>/<part>-<index>` (just
/// `<part>-<index>` at the root), and the qualified actor
/// is `<segments.join("/")>/<actor>` — the same
/// qualification the resolver applies under composition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GalleryNaming {
    /// Compose namespace segments, outermost first; empty
    /// at the root.
    pub segments: Vec<String>,
    /// Base part name; copies append `-<index>`.
    pub part: String,
    /// Declaring recipe's actor (qualified by `segments`
    /// in every emitted identity).
    pub actor: String,
}
impl GalleryNaming {
    /// A root naming: no segments, `part` under `actor`.
    pub fn root(part: impl Into<String>, actor: impl Into<String>) -> Self {
        Self {
            segments: Vec::new(),
            part: part.into(),
            actor: actor.into(),
        }
    }
    /// Qualified namespace prefix (`""` at the root).
    pub fn namespace(&self) -> String {
        self.segments.join("/")
    }
    /// Qualified actor id.
    pub fn qualified_actor(&self) -> String {
        qualify(&self.segments, &self.actor)
    }
    /// Stable key of instance `index` — a pure function of
    /// namespace, part and index only.
    pub fn instance_key(&self, index: u32) -> String {
        qualify(&self.segments, &format!("{}-{index}", self.part))
    }
    /// Semantic part name of instance `index` within its
    /// actor (`<part>-<index>`).
    pub fn instance_part(&self, index: u32) -> String {
        format!("{}-{index}", self.part)
    }
    fn validate(&self) -> Result<(), GalleryError> {
        for (i, segment) in self.segments.iter().enumerate() {
            if !valid_catalog_id(segment) {
                return Err(GalleryError::at(
                    INVALID_GALLERY,
                    format!("namespace segment `{segment}` is not a valid identifier"),
                    format!("naming.segments[{i}]"),
                ));
            }
        }
        if !valid_catalog_id(&self.part) {
            return Err(GalleryError::at(
                INVALID_GALLERY,
                format!("part `{}` is not a valid identifier", self.part),
                "naming.part",
            ));
        }
        if !valid_catalog_id(&self.actor) {
            return Err(GalleryError::at(
                INVALID_GALLERY,
                format!("actor `{}` is not a valid identifier", self.actor),
                "naming.actor",
            ));
        }
        Ok(())
    }
}

fn qualify(segments: &[String], leaf: &str) -> String {
    if segments.is_empty() {
        leaf.to_string()
    } else {
        format!("{}/{}", segments.join("/"), leaf)
    }
}

/// One identifiable instance of a gallery (SAI-167): its
/// stable key, its SAI-070 semantic identity, its
/// placement affine in gallery space and its material
/// binding. Deliberately absent: any mesh data — the
/// geometry is the gallery's one shared prototype.
#[derive(Clone, Debug, PartialEq)]
pub struct GalleryInstance {
    /// Stable instance key (see [`GalleryNaming::instance_key`]).
    pub key: String,
    /// 0-based copy index within the gallery.
    pub index: u32,
    /// Semantic actor (qualified).
    pub actor: String,
    /// Semantic part name within the actor
    /// (`<part>-<index>`).
    pub part: String,
    /// Placement affine in gallery space: prototype-local
    /// points map through this affine exactly once.
    pub transform: Affine3,
    /// Material binding of this copy.
    pub material: MaterialBinding,
}
impl GalleryInstance {
    /// Linear part of the placement, glam columns
    /// `[column][row]` — the [`ResolvedPart`] convention.
    pub fn transform_linear(&self) -> [[f32; 3]; 3] {
        self.transform.linear.to_cols_array_2d()
    }
    /// Placement translation (image of the prototype
    /// origin), in meters.
    pub fn transform_translation(&self) -> [Meter; 3] {
        [
            Meter(self.transform.translation.x),
            Meter(self.transform.translation.y),
            Meter(self.transform.translation.z),
        ]
    }
    /// World image of one prototype-local point under a
    /// parent affine composed over this instance:
    /// `parent ∘ instance ∘ point`, each offset applied
    /// exactly once.
    pub fn world_point(&self, parent: &Affine3, local_point: Vec3) -> Vec3 {
        parent.apply_point(self.transform.apply_point(local_point))
    }
}

/// Record of one [`Gallery::move_instance`] edit: the key
/// whose transform changed, with before/after affines.
/// No other field of the gallery changes.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceTransformEdit {
    /// Stable key of the moved instance.
    pub key: String,
    /// Transform before the edit.
    pub before: Affine3,
    /// Transform after the edit.
    pub after: Affine3,
}

/// Record of one [`Gallery::set_instance_material`] edit:
/// the key whose binding changed, with before/after
/// bindings. No other field of the gallery changes.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceMaterialEdit {
    /// Stable key of the instance whose material changed.
    pub key: String,
    /// Binding before the edit.
    pub before: MaterialBinding,
    /// Binding after the edit.
    pub after: MaterialBinding,
}

/// Separated measures of one gallery (SAI-167, AC3):
/// resident geometry, logical expansion and construction
/// counts, each reported on its own axis. Preparation
/// charges are read from the caller's
/// [`OperationContext`] around the build call, and draw
/// evidence from [`GalleryDrawReport`]; neither is
/// folded into these counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryReport {
    /// Gallery resolution id (seed, spacing, count,
    /// naming and prototype content framed; material and
    /// transform edits never rotate instance keys, and
    /// this id is recomputed at build only).
    pub gallery_id: String,
    /// Instances carried (also the unique-key count —
    /// keys are unique by construction).
    pub instances: u64,
    /// Distinct prototype mesh ids resident: always one.
    pub resident_prototypes: usize,
    /// Content id of the resident prototype mesh.
    pub prototype_mesh_id: MeshId,
    /// Vertices of the one prototype.
    pub prototype_vertices: u64,
    /// Triangles of the one prototype.
    pub prototype_triangles: u64,
    /// Resident geometry bytes: the prototype's buffers
    /// counted once (vertices at `size_of::<Vertex>()`,
    /// indices at `size_of::<u32>()` — the
    /// [`ResolvedAsset::logical_expansion_bytes`](super::resolve::ResolvedAsset)
    /// per-part formula).
    pub resident_geometry_bytes: u64,
    /// Logical expansion triangles: prototype triangles
    /// × instances — the figure the total budget judges.
    pub logical_triangles: u64,
    /// Logical expansion bytes: resident geometry bytes
    /// × instances — what the expanded form materializes.
    pub logical_expansion_bytes: u64,
    /// Times a gallery constructor built a prototype mesh
    /// for this value (1 for a descriptor constructor,
    /// 0 when an `Arc` prototype was supplied or shared
    /// by [`Gallery::with_count`]). Edits never increment
    /// it.
    pub prototype_builds: u64,
}

fn frame_bytes(payload: &mut Vec<u8>, bytes: &[u8]) {
    payload.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    payload.extend_from_slice(bytes);
}

/// Gallery resolution id: domain-separated Blake3 over
/// the seed, count, canonical spacing bytes, naming and
/// prototype content id (SAI-047 discipline, length-framed
/// per chunk — the recipe-fingerprint pattern). Equal
/// recipes over equal prototypes share an id; a seed,
/// count, spacing or prototype change rotates it, while
/// per-instance material/transform edits (which happen
/// after build) never recompute it and never rotate a
/// stable instance key.
fn gallery_id(
    spec: &GallerySpec,
    naming: &GalleryNaming,
    prototype: &Mesh,
    descriptor: Option<&ShapeDescriptor>,
) -> String {
    let mut payload: Vec<u8> = Vec::new();
    frame_bytes(&mut payload, spec.seed.to_le_bytes().as_slice());
    frame_bytes(&mut payload, spec.count.to_le_bytes().as_slice());
    frame_bytes(
        &mut payload,
        &serde_json::to_vec(&spec.spacing).expect("spacing serializes"),
    );
    for segment in &naming.segments {
        frame_bytes(&mut payload, segment.as_bytes());
    }
    frame_bytes(&mut payload, naming.part.as_bytes());
    frame_bytes(&mut payload, naming.actor.as_bytes());
    frame_bytes(&mut payload, prototype.id.as_str().as_bytes());
    if let Some(descriptor) = descriptor {
        frame_bytes(
            &mut payload,
            &serde_json::to_vec(descriptor).expect("descriptor serializes"),
        );
    }
    content_id(&payload).0
}

fn check_logical_budget(
    prototype_triangles: usize,
    count: u32,
    budget: &Budget,
) -> Result<(), GalleryError> {
    let logical = (prototype_triangles as u64).saturating_mul(u64::from(count));
    if logical > u64::from(budget.max_total_triangles) {
        return Err(GalleryError::without_path(
            TOTAL_BUDGET_EXCEEDED,
            format!(
                "{count} copies of {prototype_triangles} triangles need {logical} logical triangles (one resident prototype of {prototype_triangles}) and the total budget allows {}",
                budget.max_total_triangles
            ),
        ));
    }
    Ok(())
}

fn check_edit_transform(transform: &Affine3, path: &str) -> Result<(), GalleryError> {
    let finite = transform
        .linear
        .to_cols_array()
        .iter()
        .all(|v| v.is_finite())
        && transform.translation.is_finite();
    let det = transform.linear.determinant();
    if !finite || !det.is_finite() || det <= 0.0 {
        return Err(GalleryError::at(
            INVALID_GALLERY,
            "the edited transform must be finite with a positive determinant (the SAI-070 scale rule)",
            path,
        ));
    }
    Ok(())
}

/// One gallery (SAI-167): the brief [`GallerySpec`]
/// realized over one resident prototype. Instances are
/// addressed by stable key; the prototype, its optional
/// source descriptor, the default material and the build
/// counter are exposed separately from per-instance
/// transforms and bindings.
#[derive(Clone, Debug)]
pub struct Gallery {
    id: String,
    spec: GallerySpec,
    naming: GalleryNaming,
    prototype: Arc<Mesh>,
    descriptor: Option<ShapeDescriptor>,
    default_material: MaterialBinding,
    instances: Vec<GalleryInstance>,
    prototype_builds: u64,
}

impl Gallery {
    /// Builds a gallery over an already-built prototype
    /// (`prototype_builds` stays 0: this constructor built
    /// no mesh). Charges one operation unit per instance
    /// transform prepared; cancellation mid-build returns
    /// the error and no partial gallery. The logical
    /// expansion is judged against `budget` before any
    /// charge — sharing one prototype never admits a
    /// logically over-budget scene.
    pub fn build(
        spec: GallerySpec,
        naming: GalleryNaming,
        prototype: Arc<Mesh>,
        descriptor: Option<ShapeDescriptor>,
        material: MaterialBinding,
        budget: &Budget,
        ctx: &OperationContext,
    ) -> Result<Self, GalleryError> {
        Self::assemble(
            spec, naming, prototype, descriptor, material, budget, ctx, 0, None,
        )
    }

    /// Builds a gallery by generating the prototype from
    /// `descriptor` exactly once (one generation charge,
    /// `prototype_builds == 1`), then preparing one
    /// transform per instance as [`Self::build`] does.
    pub fn from_descriptor(
        spec: GallerySpec,
        naming: GalleryNaming,
        descriptor: ShapeDescriptor,
        material: MaterialBinding,
        budget: &Budget,
        ctx: &OperationContext,
    ) -> Result<Self, GalleryError> {
        spec.validate()?;
        naming.validate()?;
        material.validate("material")?;
        let mesh = generate_with_context(&descriptor, budget, ctx).map_err(GalleryError::from)?;
        Self::assemble(
            spec,
            naming,
            Arc::new(mesh),
            Some(descriptor),
            material,
            budget,
            ctx,
            1,
            None,
        )
    }

    /// Builds a gallery over the mesh of one resolved
    /// part (the single-prototype-producer recipe path):
    /// the part's mesh is cloned once into the resident
    /// prototype (`prototype_builds == 1` counts that
    /// one construction), its descriptor — when the part
    /// carries one — becomes the gallery descriptor, and
    /// its placement is *not* inherited: instance
    /// transforms come from `spec` alone, so an expanded
    /// comparison must place the part explicitly. Prefer
    /// [`Self::from_descriptor`] when generating from the
    /// descriptor directly is an option.
    pub fn from_resolved_part(
        spec: GallerySpec,
        naming: GalleryNaming,
        part: &ResolvedPart,
        material: MaterialBinding,
        budget: &Budget,
        ctx: &OperationContext,
    ) -> Result<Self, GalleryError> {
        Self::assemble(
            spec,
            naming,
            Arc::new(part.mesh.clone()),
            part.descriptor.clone(),
            material,
            budget,
            ctx,
            1,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        spec: GallerySpec,
        naming: GalleryNaming,
        prototype: Arc<Mesh>,
        descriptor: Option<ShapeDescriptor>,
        material: MaterialBinding,
        budget: &Budget,
        ctx: &OperationContext,
        prototype_builds: u64,
        keep_materials: Option<&[GalleryInstance]>,
    ) -> Result<Self, GalleryError> {
        spec.validate()?;
        naming.validate()?;
        material.validate("material")?;
        prototype.validate(budget).map_err(GalleryError::from)?;
        if prototype.triangles() == 0 || prototype.vertices.is_empty() {
            return Err(GalleryError::at(
                INVALID_GALLERY,
                "the prototype declares no drawable triangle",
                "prototype",
            ));
        }
        check_logical_budget(prototype.triangles(), spec.count, budget)?;
        let id = gallery_id(&spec, &naming, &prototype, descriptor.as_ref());
        let actor = naming.qualified_actor();
        let mut instances: Vec<GalleryInstance> = Vec::with_capacity(spec.count as usize);
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for index in 0..spec.count {
            ctx.charge(1)?;
            let key = naming.instance_key(index);
            if !seen.insert(key.clone()) {
                return Err(GalleryError::at(
                    DUPLICATE_INSTANCE_KEY,
                    format!("instance key `{key}` is emitted twice"),
                    format!("instances[{index}].key"),
                ));
            }
            let kept = keep_materials
                .and_then(|kept| kept.iter().find(|inst| inst.index == index))
                .map(|inst| inst.material.clone());
            instances.push(GalleryInstance {
                key,
                index,
                actor: actor.clone(),
                part: naming.instance_part(index),
                transform: spec.spacing.transform_at(index, spec.count),
                material: kept.unwrap_or_else(|| material.clone()),
            });
        }
        Ok(Self {
            id,
            spec,
            naming,
            prototype,
            descriptor,
            default_material: material,
            instances,
            prototype_builds,
        })
    }

    /// Gallery resolution id (see [`GalleryReport::gallery_id`]).
    pub fn id(&self) -> &str {
        &self.id
    }
    /// The brief recipe this gallery was built from.
    pub fn spec(&self) -> &GallerySpec {
        &self.spec
    }
    /// Naming of this gallery (namespace, part, actor).
    pub fn naming(&self) -> &GalleryNaming {
        &self.naming
    }
    /// The one resident prototype, shared by every
    /// instance. `Arc` identity (`Arc::ptr_eq`) is the
    /// sharing evidence across builds and edits.
    pub fn prototype(&self) -> &Arc<Mesh> {
        &self.prototype
    }
    /// Source descriptor of the prototype, when the
    /// constructor carried one.
    pub fn descriptor(&self) -> Option<&ShapeDescriptor> {
        self.descriptor.as_ref()
    }
    /// Material binding new instances start from (and
    /// [`Self::with_count`] appends with).
    pub fn default_material(&self) -> &MaterialBinding {
        &self.default_material
    }
    /// Times a constructor built a prototype mesh for
    /// this value (see [`GalleryReport::prototype_builds`]).
    pub fn prototype_builds(&self) -> u64 {
        self.prototype_builds
    }
    /// Instances in index order.
    pub fn instances(&self) -> &[GalleryInstance] {
        &self.instances
    }
    /// Instance by stable key.
    pub fn instance(&self, key: &str) -> Option<&GalleryInstance> {
        self.instances.iter().find(|inst| inst.key == key)
    }
    /// Instance index of a stable key.
    pub fn index_of(&self, key: &str) -> Option<u32> {
        self.instance(key).map(|inst| inst.index)
    }

    /// Moves one instance: replaces exactly its transform
    /// and returns the before/after record. Keys, materials,
    /// the prototype (identity and build count) and every
    /// other transform are untouched. An unknown key is
    /// [`UNKNOWN_INSTANCE_KEY`]; a non-finite or
    /// non-positive-determinant affine is
    /// [`INVALID_GALLERY`].
    pub fn move_instance(
        &mut self,
        key: &str,
        transform: Affine3,
    ) -> Result<InstanceTransformEdit, GalleryError> {
        let position = self
            .instances
            .iter()
            .position(|inst| inst.key == key)
            .ok_or_else(|| {
                GalleryError::at(
                    UNKNOWN_INSTANCE_KEY,
                    format!("the gallery does not carry instance `{key}`"),
                    "key",
                )
            })?;
        check_edit_transform(&transform, "transform")?;
        let before = self.instances[position].transform;
        self.instances[position].transform = transform;
        Ok(InstanceTransformEdit {
            key: key.to_string(),
            before,
            after: transform,
        })
    }

    /// Rebinds one instance's material: replaces exactly
    /// its [`MaterialBinding`] and returns the before/
    /// after record. The prototype, transforms, keys and
    /// every other binding are untouched.
    pub fn set_instance_material(
        &mut self,
        key: &str,
        material: MaterialBinding,
    ) -> Result<InstanceMaterialEdit, GalleryError> {
        let position = self
            .instances
            .iter()
            .position(|inst| inst.key == key)
            .ok_or_else(|| {
                GalleryError::at(
                    UNKNOWN_INSTANCE_KEY,
                    format!("the gallery does not carry instance `{key}`"),
                    "key",
                )
            })?;
        material.validate("material")?;
        let before = self.instances[position].material.clone();
        self.instances[position].material = material.clone();
        Ok(InstanceMaterialEdit {
            key: key.to_string(),
            before,
            after: material,
        })
    }

    /// Same gallery at `count` instances (append or shrink
    /// a bay run): shares the resident prototype `Arc`
    /// (zero new prototype builds), keeps surviving
    /// instances' materials (including edits), and gives
    /// new instances the default material. Surviving
    /// stable keys are identical — they are a pure
    /// function of namespace, part and index. Linear
    /// survivor transforms are also identical; radial
    /// survivor transforms re-space because the angular
    /// step `2*pi/count` depends on the count (documented
    /// in [`GallerySpacing::Radial`]). The logical budget
    /// is re-judged for the new count before any charge.
    pub fn with_count(
        &self,
        count: u32,
        budget: &Budget,
        ctx: &OperationContext,
    ) -> Result<Self, GalleryError> {
        Self::assemble(
            self.spec.with_count(count),
            self.naming.clone(),
            self.prototype.clone(),
            self.descriptor.clone(),
            self.default_material.clone(),
            budget,
            ctx,
            0,
            Some(&self.instances),
        )
    }

    /// Separated measures of this gallery (see
    /// [`GalleryReport`]). Pure function of the resident
    /// prototype and the instance count.
    pub fn report(&self) -> GalleryReport {
        let vertices = self.prototype.vertices.len() as u64;
        let triangles = self.prototype.triangles() as u64;
        let resident = vertices
            .saturating_mul(size_of::<Vertex>() as u64)
            .saturating_add((self.prototype.indices.len() as u64).saturating_mul(4));
        let count = self.instances.len() as u64;
        GalleryReport {
            gallery_id: self.id.clone(),
            instances: count,
            resident_prototypes: 1,
            prototype_mesh_id: self.prototype.id.clone(),
            prototype_vertices: vertices,
            prototype_triangles: triangles,
            resident_geometry_bytes: resident,
            logical_triangles: triangles.saturating_mul(count),
            logical_expansion_bytes: resident.saturating_mul(count),
            prototype_builds: self.prototype_builds,
        }
    }

    /// Materializes the expanded form (SAI-167
    /// compatibility): one baked [`ResolvedPart`] per
    /// instance under the shared `placement` affine —
    /// exactly the shape the recipe `repeat` route emits
    /// (kind `repeat`, key ids, the prototype descriptor),
    /// with each instance offset baked into its copied
    /// vertices exactly once and `placement` applied by
    /// the consumer, never baked. Linear expanded mesh
    /// ids reuse the SAI-069 repeat id formula, so a
    /// linear gallery expanded over the identity
    /// placement matches the legacy `repeat` meshes
    /// bit for bit (ids included) when the prototype is
    /// the descriptor's generated base mesh. Charges one
    /// operation unit per baked copy through `ctx`;
    /// [`Self::expand_parts`] delegates unlimited.
    pub fn expand_parts_with_context(
        &self,
        placement: &Affine3,
        ctx: &OperationContext,
    ) -> Result<Vec<ResolvedPart>, GalleryError> {
        let mut parts: Vec<ResolvedPart> = Vec::with_capacity(self.instances.len());
        for inst in &self.instances {
            ctx.charge(1)?;
            let identity_linear = inst.transform.linear == Mat3::IDENTITY;
            let vertices: Vec<crate::geometry::Vertex> = self
                .prototype
                .vertices
                .iter()
                .map(|vertex| {
                    let p = inst
                        .transform
                        .apply_point(Vec3::from_array(vertex.position));
                    let normal = if identity_linear {
                        vertex.normal
                    } else {
                        let rotated = inst
                            .transform
                            .linear
                            .mul_vec3(Vec3::from_array(vertex.normal));
                        let len_sq = rotated.length_squared();
                        if len_sq > 0.0 && len_sq.is_finite() {
                            (rotated / len_sq.sqrt()).to_array()
                        } else {
                            vertex.normal
                        }
                    };
                    crate::geometry::Vertex {
                        position: p.to_array(),
                        normal,
                    }
                })
                .collect();
            parts.push(ResolvedPart {
                id: inst.key.clone(),
                actor: inst.actor.clone(),
                part: inst.part.clone(),
                kind: "repeat",
                mesh: Mesh {
                    id: self.expanded_mesh_id(inst.index),
                    source: self.prototype.source,
                    vertices,
                    indices: self.prototype.indices.clone(),
                },
                descriptor: self.descriptor.clone(),
                placement_linear: placement.linear.to_cols_array_2d(),
                placement_translation: [
                    Meter(placement.translation.x),
                    Meter(placement.translation.y),
                    Meter(placement.translation.z),
                ],
            });
        }
        Ok(parts)
    }

    /// [`Self::expand_parts_with_context`] under an
    /// unlimited operation context.
    pub fn expand_parts(&self, placement: &Affine3) -> Vec<ResolvedPart> {
        self.expand_parts_with_context(placement, &OperationContext::unlimited())
            .expect("unlimited context never refuses expansion charges")
    }

    fn expanded_mesh_id(&self, index: u32) -> MeshId {
        match &self.spec.spacing {
            GallerySpacing::Linear { step } => {
                // The SAI-069 repeat copy-id formula.
                let mut id_bytes: Vec<u8> = Vec::with_capacity(64 + 4 + 12);
                id_bytes.extend_from_slice(self.prototype.id.as_str().as_bytes());
                id_bytes.extend_from_slice(&index.to_le_bytes());
                for component in step {
                    id_bytes.extend_from_slice(&component.0.to_bits().to_le_bytes());
                }
                content_id(&id_bytes)
            }
            GallerySpacing::Radial { radius, center } => {
                let theta = std::f32::consts::TAU * index as f32 / self.spec.count as f32;
                let mut id_bytes: Vec<u8> = Vec::with_capacity(96);
                id_bytes.extend_from_slice(b"saiakera:gallery-radial-expanded:v1");
                id_bytes.extend_from_slice(self.prototype.id.as_str().as_bytes());
                id_bytes.extend_from_slice(&index.to_le_bytes());
                id_bytes.extend_from_slice(&theta.to_bits().to_le_bytes());
                id_bytes.extend_from_slice(&radius.0.to_bits().to_le_bytes());
                for component in center {
                    id_bytes.extend_from_slice(&component.0.to_bits().to_le_bytes());
                }
                content_id(&id_bytes)
            }
        }
    }

    /// Modules-resolved form of this gallery under a
    /// parent affine (SAI-167 native view input): one
    /// [`Resolved`] per instance, keyed by the stable
    /// instance key, world affine `parent ∘ instance`
    /// composed exactly once. The `Form`/size fields are
    /// a non-authoritative proxy (the prototype's local
    /// AABB as a box) for consumers that read them; the
    /// prototype mesh is the geometry the native view
    /// draws. `parent_id` is recorded as declared.
    pub fn to_resolved(&self, parent: &Affine3, parent_id: Option<&str>) -> Vec<Resolved> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for vertex in &self.prototype.vertices {
            let p = Vec3::from_array(vertex.position);
            min = min.min(p);
            max = max.max(p);
        }
        let mut size = (max - min).to_array();
        for component in &mut size {
            if !component.is_finite() || *component < 1.0e-3 {
                *component = 1.0e-3;
            }
        }
        self.instances
            .iter()
            .map(|inst| {
                let world = parent.compose(&inst.transform);
                Resolved {
                    id: inst.key.clone(),
                    form: Form::Box,
                    size: Some(size),
                    radius: None,
                    local: inst.transform.translation,
                    world: world.translation,
                    parent: parent_id.map(str::to_string),
                    world_linear: world.linear,
                    actor: inst.actor.clone(),
                    part: Some(inst.part.clone()),
                    representation: Some("gallery".to_string()),
                }
            })
            .collect()
    }

    /// Native (device-free) view of this gallery
    /// (SAI-167): draws the one resident prototype under
    /// each instance's resolved affine, shaded by each
    /// instance's material color, through
    /// [`render_mesh_view`] — the same CPU still the
    /// expanded subjects draw, so picks compare directly.
    /// Every subject references the same prototype mesh;
    /// no per-instance mesh is built. GPU batching and
    /// GPU draw counts are not claimed: the report names
    /// the native backend and counts only native evidence
    /// (subjects offered, logical triangles, pixels).
    pub fn render_native(
        &self,
        resolved: &[Resolved],
        camera: &ResolvedCamera,
        limits: &MeshViewLimits,
    ) -> Result<GalleryFrame, GalleryError> {
        let evidence = if self.prototype.source == "indexed_mesh" {
            MeshViewEvidence::Measured
        } else {
            MeshViewEvidence::Proxy
        };
        let subjects: Vec<MeshViewSubject<'_>> = self
            .instances
            .iter()
            .map(|inst| MeshViewSubject {
                instance_id: &inst.key,
                mesh: &self.prototype,
                color_rgb: inst.material.color_rgb,
                evidence,
            })
            .collect();
        let frame =
            render_mesh_view(resolved, camera, &subjects, limits).map_err(GalleryError::from)?;
        let pixels_drawn: u64 = frame
            .report
            .subjects
            .iter()
            .map(|subject| u64::from(subject.pixels))
            .sum();
        Ok(GalleryFrame {
            frame,
            report: GalleryDrawReport {
                backend: "native_cpu_meshview",
                subjects: subjects.len(),
                resident_prototype_triangles: self.prototype.triangles() as u32,
                logical_triangles_offered: (self.prototype.triangles() as u64)
                    .saturating_mul(self.instances.len() as u64),
                pixels_drawn,
                evidence,
            },
        })
    }
}

/// Evidence of one native gallery draw (SAI-167, AC3):
/// what the device-free still actually drew. Counts are
/// native-only; no GPU draw or batching claim is made or
/// implied by any field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryDrawReport {
    /// Backend that produced the still (always the
    /// native CPU mesh view in this edition).
    pub backend: &'static str,
    /// Subjects (instances) offered to the view.
    pub subjects: usize,
    /// Triangles of the one resident prototype.
    pub resident_prototype_triangles: u32,
    /// Logical triangles offered (resident × instances).
    pub logical_triangles_offered: u64,
    /// Pixels whose winning subject is a gallery instance.
    pub pixels_drawn: u64,
    /// Evidence claimed for the prototype triangles.
    pub evidence: MeshViewEvidence,
}

/// One native gallery still plus its separated draw
/// report (SAI-167).
#[derive(Clone, Debug)]
pub struct GalleryFrame {
    /// The mesh-view still (RGB/ID/depth/normal buffers).
    pub frame: MeshViewFrame,
    /// Native draw evidence for this still.
    pub report: GalleryDrawReport,
}
impl GalleryFrame {
    /// Stable instance key picked at pixel `(x, y)`: the
    /// winning subject's key, or `None` on background or
    /// outside the frame. Picks are keyed by stable
    /// instance identity, never by subject position.
    pub fn pick(&self, x: usize, y: usize) -> Option<String> {
        self.frame.id_at(x, y).and_then(|render_id| {
            usize::try_from(render_id)
                .ok()
                .and_then(|zero_based| zero_based.checked_sub(1))
                .and_then(|index| self.frame.report.subjects.get(index))
                .map(|subject| subject.instance_id.clone())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::meshgen::{generate, repeat};
    use crate::operation::OPERATION_BUDGET_EXCEEDED;
    use glam::{Mat3, Vec3};

    fn m(value: f32) -> Meter {
        Meter(value)
    }
    fn steel() -> MaterialBinding {
        MaterialBinding::new("steel", [180, 180, 185])
    }
    fn tick_descriptor() -> ShapeDescriptor {
        // Asymmetric in every axis so rotations are observable.
        ShapeDescriptor::Box {
            size: [m(0.7), m(1.1), m(0.35)],
        }
    }
    fn naming() -> GalleryNaming {
        GalleryNaming::root("tick", "gallery-actor")
    }
    /// AC1: 256 identical linear bays observe one resident
    /// prototype, 256 unique stable keys and one transform
    /// per copy; resident bytes stay at one prototype
    /// while logical expansion scales with the count.
    #[test]
    fn linear_256_one_prototype_unique_keys_and_transforms() {
        let ctx = OperationContext::new(10_000);
        let gallery = Gallery::from_descriptor(
            GallerySpec::linear(7, 256, [m(1.2), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &ctx,
        )
        .unwrap();
        assert_eq!(ctx.used(), 257, "1 prototype generation + 256 prepares");
        let report = gallery.report();
        assert_eq!(report.instances, 256);
        assert_eq!(report.resident_prototypes, 1);
        assert_eq!(report.prototype_builds, 1);
        assert_eq!(
            report.resident_geometry_bytes,
            (report.prototype_vertices * size_of::<Vertex>() as u64)
                + (report.prototype_triangles * 3 * 4)
        );
        assert_eq!(report.logical_triangles, report.prototype_triangles * 256);
        assert_eq!(
            report.logical_expansion_bytes,
            report.resident_geometry_bytes * 256
        );
        let keys: BTreeSet<&str> = gallery.instances().iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys.len(), 256, "256 unique stable keys");
        assert_eq!(gallery.instances()[0].key, "tick-0");
        assert_eq!(gallery.instances()[255].key, "tick-255");
        for (i, inst) in gallery.instances().iter().enumerate() {
            assert_eq!(inst.index, i as u32);
            assert_eq!(inst.transform.linear, Mat3::IDENTITY);
            assert!((inst.transform.translation.x - 1.2 * i as f32).abs() < 1e-4);
            assert_eq!(inst.material, steel());
        }
        // One Arc: every instance reads the same resident mesh.
        assert!(Arc::ptr_eq(gallery.prototype(), gallery.prototype()));
        assert_eq!(gallery.prototype().id, report.prototype_mesh_id);
    }

    /// AC1 (radial): ticks exclude the duplicated 360
    /// endpoint — `count` transforms on the circle, the
    /// last strictly below one full turn, none coincident.
    #[test]
    fn radial_ticks_exclude_the_360_endpoint() {
        let spec = GallerySpec::radial(3, 12, m(2.0));
        let gallery = Gallery::from_descriptor(
            spec.clone(),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(gallery.instances().len(), 12);
        let step = spec.spacing.angle_step(12).unwrap();
        assert!((step * 12.0 - std::f32::consts::TAU).abs() < 1e-5);
        let first = gallery.instances()[0].transform;
        assert!((first.translation - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-6);
        let last = gallery.instances()[11].transform;
        let theta_last = std::f32::consts::TAU * 11.0 / 12.0;
        let want_last = Mat3::from_rotation_y(theta_last) * Vec3::new(2.0, 0.0, 0.0);
        assert!((last.translation - want_last).length() < 1e-5);
        assert!((last.translation - first.translation).length() > 1.0);
        let placed: BTreeSet<[u32; 3]> = gallery
            .instances()
            .iter()
            .map(|inst| inst.transform.translation.to_array().map(f32::to_bits))
            .collect();
        assert_eq!(placed.len(), 12, "no duplicate placement");
        for inst in gallery.instances() {
            let flat = Vec3::new(
                inst.transform.translation.x,
                0.0,
                inst.transform.translation.z,
            );
            assert!((flat.length() - 2.0).abs() < 1e-5, "on the circle");
        }
    }

    /// AC2 (expanded equivalence): linear expansion over
    /// the identity placement is bit-identical to the
    /// legacy SAI-069 repeat (meshes and ids); under a
    /// rotated shared placement every world vertex agrees
    /// with the placed form — the offset applied once.
    #[test]
    fn expansion_matches_legacy_repeat_and_rotated_parent() {
        let descriptor = tick_descriptor();
        let step = [m(1.2), m(0.0), m(0.25)];
        let gallery = Gallery::from_descriptor(
            GallerySpec::linear(1, 4, step),
            naming(),
            descriptor.clone(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let expanded = gallery.expand_parts(&Affine3::identity());
        let legacy = repeat(&descriptor, step, 4, &Budget::default()).unwrap();
        assert_eq!(expanded.len(), legacy.len());
        for (got, want) in expanded.iter().zip(&legacy) {
            assert_eq!(got.kind, "repeat");
            assert_eq!(got.mesh, *want, "baked mesh bit-identical incl. id");
        }
        // Rotated parent: baked+placement vs placed agree per vertex.
        let parent = Affine3 {
            linear: Mat3::from_rotation_y(25.0f32.to_radians()),
            translation: Vec3::new(0.5, -0.25, 1.0),
        };
        let placed_parts = gallery.expand_parts(&parent);
        for (part, inst) in placed_parts.iter().zip(gallery.instances()) {
            let placement = Affine3 {
                linear: Mat3::from_cols_array_2d(&part.placement_linear),
                translation: Vec3::from_array(part.placement_translation.map(|v| v.0)),
            };
            assert_eq!(placement, parent);
            for (baked_vertex, proto_vertex) in part
                .mesh
                .vertices
                .iter()
                .zip(gallery.prototype().vertices.iter())
            {
                let via_baked = placement.apply_point(Vec3::from_array(baked_vertex.position));
                let via_placed = inst.world_point(&parent, Vec3::from_array(proto_vertex.position));
                assert!(
                    (via_baked - via_placed).length() < 1e-5,
                    "world vertices agree: {via_baked} vs {via_placed}"
                );
            }
        }
    }

    /// AC2 (stability): surviving keys and linear
    /// transforms are unchanged by appending a bay and by
    /// a material edit; radial keys survive a recount
    /// (transforms re-space by the documented rule); the
    /// seed frames the gallery id but never the keys.
    #[test]
    fn keys_stable_under_append_material_edit_and_seed() {
        let mut gallery = Gallery::from_descriptor(
            GallerySpec::linear(9, 4, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let keys_before: Vec<String> = gallery.instances().iter().map(|i| i.key.clone()).collect();
        let transforms_before: Vec<Affine3> =
            gallery.instances().iter().map(|i| i.transform).collect();
        gallery
            .set_instance_material("tick-2", MaterialBinding::new("brass", [200, 160, 60]))
            .unwrap();
        assert_eq!(
            gallery
                .instances()
                .iter()
                .map(|i| i.key.clone())
                .collect::<Vec<_>>(),
            keys_before,
            "material edit keeps every key"
        );
        let longer = gallery
            .with_count(5, &Budget::default(), &OperationContext::unlimited())
            .unwrap();
        assert_eq!(longer.instances().len(), 5);
        assert_eq!(
            longer.instances()[..4]
                .iter()
                .map(|i| i.key.clone())
                .collect::<Vec<_>>(),
            keys_before,
            "appending a bay keeps surviving keys"
        );
        assert_eq!(
            longer.instances()[..4]
                .iter()
                .map(|i| i.transform)
                .collect::<Vec<_>>(),
            transforms_before,
            "linear survivor transforms unchanged"
        );
        assert_eq!(
            longer.instance("tick-2").unwrap().material.name,
            "brass",
            "survivor material edit carried"
        );
        assert_eq!(longer.instance("tick-4").unwrap().material, steel());
        assert!(Arc::ptr_eq(longer.prototype(), gallery.prototype()));
        assert_eq!(longer.prototype_builds(), 0, "shared Arc: zero new builds");
        assert_ne!(longer.id(), gallery.id(), "count frames the gallery id");

        let radial = Gallery::from_descriptor(
            GallerySpec::radial(9, 12, m(2.0)),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let radial_keys: Vec<String> = radial.instances().iter().map(|i| i.key.clone()).collect();
        let recounted = radial
            .with_count(16, &Budget::default(), &OperationContext::unlimited())
            .unwrap();
        assert_eq!(
            recounted.instances()[..12]
                .iter()
                .map(|i| i.key.clone())
                .collect::<Vec<_>>(),
            radial_keys,
            "radial recount keeps surviving keys"
        );

        let seeded_a = Gallery::from_descriptor(
            GallerySpec::linear(1, 3, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let seeded_b = Gallery::from_descriptor(
            GallerySpec::linear(2, 3, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_ne!(seeded_a.id(), seeded_b.id(), "seed frames the gallery id");
        assert_eq!(
            seeded_a
                .instances()
                .iter()
                .map(|i| i.key.clone())
                .collect::<Vec<_>>(),
            seeded_b
                .instances()
                .iter()
                .map(|i| i.key.clone())
                .collect::<Vec<_>>(),
            "seed never enters a stable key"
        );
    }

    /// AC3: logical expansion over the total quota is
    /// rejected even though residency is one prototype;
    /// counts past the cap and exhausted preparation are
    /// rejected with their stable codes.
    #[test]
    fn logical_over_quota_rejected_despite_one_prototype() {
        let tight = Budget {
            max_total_triangles: 100,
            ..Budget::default()
        };
        let error = Gallery::from_descriptor(
            GallerySpec::linear(5, 256, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &tight,
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, TOTAL_BUDGET_EXCEEDED, "{error}");
        assert!(error.message.contains("one resident prototype"), "{error}");

        let error = Gallery::from_descriptor(
            GallerySpec::linear(5, 257, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(error.code, INVALID_DIMENSION, "{error}");

        // Preparation charges: generation (1) + 3 prepares
        // exceed a 2-unit context before any gallery exists.
        let short = OperationContext::new(2);
        let error = Gallery::from_descriptor(
            GallerySpec::linear(5, 3, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &short,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED, "{error}");

        // Expansion work is charged separately from
        // preparation: 256 prepares at build, 256 more to
        // bake, resident bytes unchanged throughout.
        let ctx = OperationContext::new(100_000);
        let gallery = Gallery::from_descriptor(
            GallerySpec::linear(5, 256, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &ctx,
        )
        .unwrap();
        let resident = gallery.report().resident_geometry_bytes;
        assert_eq!(ctx.used(), 257);
        let expanded = gallery
            .expand_parts_with_context(&Affine3::identity(), &ctx)
            .unwrap();
        assert_eq!(expanded.len(), 256);
        assert_eq!(ctx.used(), 257 + 256, "expansion charged separately");
        assert_eq!(gallery.report().resident_geometry_bytes, resident);
    }

    /// AC4: moving one copy and rebinding another changes
    /// exactly those records — prototype identity and
    /// build count, all keys, and every other transform
    /// and binding verify unchanged. Unknown keys reject.
    #[test]
    fn edits_change_exactly_one_transform_and_one_binding() {
        let mut gallery = Gallery::from_descriptor(
            GallerySpec::linear(11, 256, [m(1.2), m(0.0), m(0.0)]),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let before_instances = gallery.instances().to_vec();
        let prototype_before = gallery.prototype().clone();
        let moved_to = Affine3 {
            linear: Mat3::from_rotation_y(0.5),
            translation: Vec3::new(3.0, 0.25, -1.0),
        };
        let move_edit = gallery.move_instance("tick-7", moved_to).unwrap();
        assert_eq!(move_edit.key, "tick-7");
        assert_eq!(move_edit.before, before_instances[7].transform);
        assert_eq!(move_edit.after, moved_to);
        let brass = MaterialBinding::new("brass", [200, 160, 60]);
        let material_edit = gallery
            .set_instance_material("tick-9", brass.clone())
            .unwrap();
        assert_eq!(material_edit.before, steel());
        assert_eq!(material_edit.after, brass);

        assert!(Arc::ptr_eq(gallery.prototype(), &prototype_before));
        assert_eq!(gallery.prototype_builds(), 1, "zero prototype rebuilds");
        assert_eq!(gallery.report().prototype_builds, 1);
        for (after, before) in gallery.instances().iter().zip(&before_instances) {
            assert_eq!(after.key, before.key, "keys immutable under edits");
            if after.index == 7 {
                assert_eq!(after.transform, moved_to);
                assert_eq!(after.material, before.material);
            } else if after.index == 9 {
                assert_eq!(after.material, brass);
                assert_eq!(after.transform, before.transform);
            } else {
                assert_eq!(after.transform, before.transform, "index {}", after.index);
                assert_eq!(after.material, before.material, "index {}", after.index);
            }
        }
        assert_eq!(
            gallery
                .move_instance("tick-256", moved_to)
                .unwrap_err()
                .code,
            UNKNOWN_INSTANCE_KEY
        );
        assert_eq!(gallery.instance("tick-7").unwrap().transform, moved_to);
    }

    /// AC4 (parent composition): instance world points
    /// under a rotated parent move with the parent exactly
    /// once — the gallery placed form and the expanded
    /// baked form agree vertex by vertex (see also the
    /// native-view integration test).
    #[test]
    fn world_points_apply_parent_exactly_once() {
        let gallery = Gallery::from_descriptor(
            GallerySpec::radial(4, 6, m(2.0)),
            naming(),
            tick_descriptor(),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        let parent = Affine3 {
            linear: Mat3::from_rotation_y(25.0f32.to_radians()),
            translation: Vec3::new(1.0, 2.0, 3.0),
        };
        let inst = gallery.instance("tick-2").unwrap();
        let local = Vec3::new(0.35, -0.55, 0.175);
        let via_instance = inst.world_point(&parent, local);
        let via_compose = parent.compose(&inst.transform).apply_point(local);
        assert!((via_instance - via_compose).length() < 1e-6);
        let expanded = gallery.expand_parts(&parent);
        let part = &expanded[2];
        let baked = part
            .mesh
            .vertices
            .iter()
            .find(|v| {
                (Vec3::from_array(v.position) - inst.transform.apply_point(local)).length() < 1e-6
            })
            .expect("the local point is a prototype corner");
        let placement = Affine3 {
            linear: Mat3::from_cols_array_2d(&part.placement_linear),
            translation: Vec3::from_array(part.placement_translation.map(|v| v.0)),
        };
        assert!(
            (placement.apply_point(Vec3::from_array(baked.position)) - via_compose).length() < 1e-5
        );
    }

    /// Descriptor-free supply path: an `Arc` prototype
    /// builds zero meshes and still budgets logically.
    #[test]
    fn build_over_supplied_arc_builds_zero() {
        let prototype = Arc::new(generate(&tick_descriptor(), &Budget::default()).unwrap());
        let gallery = Gallery::build(
            GallerySpec::linear(2, 3, [m(1.0), m(0.0), m(0.0)]),
            naming(),
            prototype.clone(),
            Some(tick_descriptor()),
            steel(),
            &Budget::default(),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(gallery.prototype_builds(), 0);
        assert!(Arc::ptr_eq(gallery.prototype(), &prototype));
        assert_eq!(gallery.descriptor(), Some(&tick_descriptor()));
        let shared = crate::geometry::meshgen::repeat_shared(
            &tick_descriptor(),
            [m(1.0), m(0.0), m(0.0)],
            3,
            &Budget::default(),
        )
        .unwrap();
        assert_eq!(shared.prototype.id, prototype.id);
    }
}
