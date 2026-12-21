//! Bounded opaque indexed-mesh view (SAI-163): one native
//! (device-free) still of real mesh triangles, with matching
//! RGB, subject-ID, depth and normal observations, drawn
//! through the resolved camera of the modules path.
//!
//! This module is deliberately separate from the Puerto
//! primitive path ([`super::draw_with`], boxes and spheres by
//! ray impact): that path, its tie rule and its measurements
//! are unchanged, and mesh coverage is never mixed into them.
//! A caller binds a generated [`Mesh`] to a resolved instance
//! id; the instance supplies only the stable id and the
//! parent-composed world affine (SAI-070, sampled through
//! SAI-145 when it comes from a rehearsal), while the mesh
//! supplies the authoritative triangles. A primitive proxy
//! therefore cannot certify these triangles: the hole in a
//! frame mesh is drawn, occludes and is measured as drawn.
//!
//! Declared conventions of every returned frame:
//!
//! - Size is the modules target ([`crate::scene::W`] x
//!   [`crate::scene::H`]); `rgb` is row-major RGB8, `ids`,
//!   `depth_m` and `normals` are row-major per pixel, pixel
//!   centers at integer + 0.5 — exactly the
//!   [`ResolvedCamera::ray`] convention, so a world point
//!   projected with the camera axes lands on the pixel that
//!   sampled it.
//! - `ids[p] == 0` ([`BACKGROUND_ID`]) means no subject drew
//!   the pixel; any other value is the 1-based position of the
//!   subject in the caller's slice, named by
//!   [`MeshViewReport::subjects`]. Ids are stable for a given
//!   call shape; they never come from allocation order.
//! - `depth_m[p]` is the forward (view) distance in meters,
//!   `dot(point - eye, forward)`, perspective-correct across
//!   each triangle; it is [`f32::INFINITY`] exactly where the
//!   id is background and finite and positive elsewhere.
//! - `normals[p]` is the world-space geometric face normal
//!   from the mesh winding (unit length), or `[0, 0, 0]` on
//!   background. Both windings draw (no backface culling, as
//!   in the spike CPU reference); shading uses the same
//!   diffuse rule as [`super::draw_with`]'s primitive path.
//! - Occlusion ties follow the Puerto rule: hits within
//!   `TIE_TOLERANCE` meters resolve to the smaller instance
//!   id, regardless of slice order.
//! - Triangles crossing the eye plane are clipped against it
//!   ([`NEAR_EPSILON_METERS`]) in camera space before
//!   projection — never dropped whole and never wrapped —
//!   and the report counts clipped and fully-behind
//!   triangles per subject. Zero-area triangles are skipped
//!   and counted, never drawn with an invented normal.
//!
//! Budgets are enforced before any rasterization: vertex and
//! triangle counts per subject and in total, from
//! [`MeshViewLimits`], reject with the geometry budget codes
//! instead of allocating or clamping. A mesh that fails
//! validation (non-finite data, out-of-bounds indices, a
//! zero normal) is an explicit unsupported-surface error
//! naming the subject; no partial frame is published.
//!
//! The sample boundary is the single place a surface is
//! resolved: [`resolve_mesh_surfaces`] (and its sample form
//! over a [`ResolvedSample`](super::rehearsal::ResolvedSample))
//! binds each mesh to its instance exactly once — stable id,
//! declared winding, declared coordinate space and the
//! parent-composed world transform — and both drawing entry
//! points consume only that resolution. A subject declares
//! its evidence honestly ([`MeshViewEvidence`]): a generated
//! primitive mesh (source `box`, `sphere`, …) may draw as a
//! declared [`MeshViewEvidence::Proxy`] but is rejected when
//! marked [`MeshViewEvidence::Measured`]; only a caller-owned
//! indexed mesh (`indexed_mesh`) can carry the measured
//! claim, and the frame report restates the evidence of
//! every subject so coverage is never promoted silently.

use super::{Resolved, ResolvedCamera, TIE_TOLERANCE};
use crate::geometry::{Budget, GeometryError, Mesh, TOTAL_BUDGET_EXCEEDED};
use crate::scene::{H, W};
use glam::{Vec3, vec3};
use std::error::Error;
use std::fmt;

/// Subject id of a pixel no subject drew.
pub const BACKGROUND_ID: u32 = 0;
/// The mesh-view arguments themselves are not usable (empty
/// subject list, a zero limit, too many subjects).
pub const INVALID_MESH_VIEW: &str = "invalid_mesh_view";
/// Two subjects bind the same instance id.
pub const DUPLICATE_SUBJECT: &str = "duplicate_subject";
/// A subject names an instance the resolved scene lacks.
pub const UNKNOWN_SUBJECT: &str = "unknown_subject";
/// A subject mesh is not a drawable opaque surface (empty,
/// or data validation rejected it).
pub const UNSUPPORTED_SURFACE: &str = "unsupported_surface";
/// A generated primitive mesh was declared
/// [`MeshViewEvidence::Measured`]: a proxy cannot carry a
/// measured claim.
pub const PROXY_MARKED_MEASURED: &str = "proxy_marked_as_measured";
/// Eye-plane clipping distance in meters: triangles are
/// clipped to forward distance at least this far in front of
/// the eye, the numerical form of the resolved camera's
/// `z > 0` projection rule.
pub const NEAR_EPSILON_METERS: f32 = 1.0e-6;

/// Hard bounds enforced before rasterization. Defaults match
/// the generation [`Budget`] vocabulary, so a mesh the
/// generator admitted under the defaults also fits the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshViewLimits {
    /// Maximum vertices of one subject mesh.
    pub max_vertices_per_subject: u32,
    /// Maximum triangles of one subject mesh.
    pub max_triangles_per_subject: u32,
    /// Maximum triangles summed over all subjects.
    pub max_total_triangles: u32,
    /// Maximum subjects drawn in one frame. The buffers grow
    /// with subjects only through the caller's own meshes;
    /// this cap keeps an accidental unbounded slice explicit.
    pub max_subjects: usize,
}
impl Default for MeshViewLimits {
    fn default() -> Self {
        Self {
            max_vertices_per_subject: crate::geometry::DEFAULT_MAX_VERTICES,
            max_triangles_per_subject: crate::geometry::DEFAULT_MAX_TRIANGLES,
            max_total_triangles: crate::geometry::DEFAULT_MAX_TOTAL_TRIANGLES,
            max_subjects: 256,
        }
    }
}
impl MeshViewLimits {
    fn validate(&self) -> Result<(), MeshViewError> {
        for (field, value) in [
            ("max_vertices_per_subject", self.max_vertices_per_subject),
            ("max_triangles_per_subject", self.max_triangles_per_subject),
            ("max_total_triangles", self.max_total_triangles),
        ] {
            if value == 0 {
                return Err(MeshViewError::at(
                    INVALID_MESH_VIEW,
                    format!("the mesh-view limit {field} must be positive"),
                    format!("limits.{field}"),
                ));
            }
        }
        if self.max_subjects == 0 {
            return Err(MeshViewError::at(
                INVALID_MESH_VIEW,
                "the mesh-view limit max_subjects must be positive",
                "limits.max_subjects",
            ));
        }
        Ok(())
    }
    fn budget(&self) -> Budget {
        Budget {
            max_triangles: self.max_triangles_per_subject,
            max_vertices: self.max_vertices_per_subject,
            max_total_triangles: self.max_total_triangles,
        }
    }
}

/// Evidence a subject mesh claims for its triangles: the
/// surface itself was measured ([`MeshViewEvidence::Measured`],
/// only a caller-owned indexed mesh qualifies), or the mesh
/// is an admitted stand-in ([`MeshViewEvidence::Proxy`],
/// drawn and reported as a proxy, never promoted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshViewEvidence {
    /// The indexed surface as measured geometry.
    Measured,
    /// A stand-in surface, drawn without a measured claim.
    Proxy,
}
impl MeshViewEvidence {
    /// Stable wire name of the evidence claim.
    pub fn name(self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Proxy => "proxy",
        }
    }
}

/// Declared triangle winding of a resolved surface: counter-
/// clockwise seen from outside, the generated-mesh convention
/// (front faces outward, signed volume positive when closed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceWinding {
    /// Counter-clockwise from outside.
    CounterClockwiseFromOutside,
}
impl SurfaceWinding {
    /// Stable wire name of the winding declaration.
    pub fn name(self) -> &'static str {
        match self {
            Self::CounterClockwiseFromOutside => "counterclockwise_from_outside",
        }
    }
}

/// Declared coordinate space of mesh positions before the
/// world transform: instance-local meters, Y up, right-handed
/// — the space the declared conversation with
/// [`ResolvedCamera`](super::ResolvedCamera) already uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceCoordinateSpace {
    /// Instance-local positions in meters.
    InstanceLocalMeters,
}
impl SurfaceCoordinateSpace {
    /// Stable wire name of the coordinate space.
    pub fn name(self) -> &'static str {
        match self {
            Self::InstanceLocalMeters => "instance_local_meters",
        }
    }
}

/// One mesh bound to a resolved instance: the instance id is
/// the stable subject identity, `mesh` is the opaque triangle
/// surface in the instance's local frame, `evidence` is the
/// claim the caller makes for it, and `color_rgb` is its
/// declared base color (RGB 0..=255), shaded by the face
/// normal in the frame.
#[derive(Clone, Copy, Debug)]
pub struct MeshViewSubject<'a> {
    /// Stable resolved instance id this mesh is placed under.
    pub instance_id: &'a str,
    /// Generated mesh drawn under that instance's affine.
    pub mesh: &'a Mesh,
    /// Declared base color, RGB 0..=255 per channel.
    pub color_rgb: [u8; 3],
    /// Evidence claimed for these triangles.
    pub evidence: MeshViewEvidence,
}

/// One indexed surface resolved exactly once at the sample
/// boundary: mesh, declared winding and coordinate space,
/// honest evidence claim and the parent-composed world
/// transform (`world_linear`, `world_translation`) the
/// vertices are mapped through — once, in
/// [`ResolvedMeshSurface::apply_point`]. Drawing consumes
/// only this resolution; no entry point re-derives a binding.
#[derive(Clone, Copy, Debug)]
pub struct ResolvedMeshSurface<'a> {
    /// Stable resolved instance id of the subject.
    pub instance_id: &'a str,
    /// Mesh surface in instance-local meters.
    pub mesh: &'a Mesh,
    /// Declared base color, RGB 0..=255 per channel.
    pub color_rgb: [u8; 3],
    /// Evidence claimed for these triangles.
    pub evidence: MeshViewEvidence,
    /// Declared winding of the mesh triangles.
    pub winding: SurfaceWinding,
    /// Declared coordinate space of the mesh positions.
    pub coordinate_space: SurfaceCoordinateSpace,
    /// Linear part of the composed world affine.
    pub world_linear: glam::Mat3,
    /// Image of the instance origin under the world affine.
    pub world_translation: Vec3,
}
impl<'a> ResolvedMeshSurface<'a> {
    /// Maps one instance-local point to world space through
    /// the resolved transform — the single application every
    /// drawn vertex goes through.
    pub fn apply_point(&self, point: Vec3) -> Vec3 {
        self.world_linear * point + self.world_translation
    }
}

/// A mesh-view rejection with a stable code, message and path
/// of the failing datum, in the shape of the modules errors.
#[derive(Clone, Debug)]
pub struct MeshViewError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `subjects[1].mesh`.
    pub path: Option<String>,
}
impl MeshViewError {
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
    /// A geometry validation rejection under a subject mesh:
    /// the geometry code and message survive, the path gains
    /// the subject that carried the mesh.
    fn from_geometry(err: GeometryError, path: String) -> Self {
        Self {
            code: err.code,
            message: err.message,
            path: Some(match err.path {
                Some(inner) => format!("{path}.{inner}"),
                None => path,
            }),
        }
    }
}
impl fmt::Display for MeshViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for MeshViewError {}
impl serde::Serialize for MeshViewError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(serde::Serialize)]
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

/// Per-subject evidence of one mesh-view frame: what was
/// offered, what was drawn, and what was clipped or skipped
/// — each count explicit, never folded into the pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubjectReport {
    /// Stable instance id of the subject.
    pub instance_id: String,
    /// Render id its pixels carry (`ids` value).
    pub render_id: u32,
    /// Pixels whose winning subject is this one.
    pub pixels: u32,
    /// Triangles offered by the mesh.
    pub triangles: u32,
    /// Triangles partly behind the eye plane and clipped to
    /// their in-front portion (drawn, as clipped).
    pub near_clipped_triangles: u32,
    /// Triangles wholly behind the eye plane (not drawn).
    pub triangles_behind_near: u32,
    /// Zero-area triangles skipped without a normal.
    pub degenerate_triangles: u32,
    /// Evidence claimed for this subject's triangles.
    pub evidence: MeshViewEvidence,
    /// Declared winding of this subject's triangles.
    pub winding: SurfaceWinding,
    /// Declared coordinate space of this subject's positions.
    pub coordinate_space: SurfaceCoordinateSpace,
}

/// The explicit accounting of a [`MeshViewFrame`], in the
/// caller's subject order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshViewReport {
    /// One entry per subject, in input order.
    pub subjects: Vec<SubjectReport>,
}
impl MeshViewReport {
    /// Report of one subject by its stable instance id.
    pub fn subject(&self, instance_id: &str) -> Option<&SubjectReport> {
        self.subjects.iter().find(|s| s.instance_id == instance_id)
    }
    /// Total triangles clipped at the eye plane.
    pub fn near_clipped_triangles(&self) -> u32 {
        self.subjects.iter().map(|s| s.near_clipped_triangles).sum()
    }
}

/// One native mesh-view still: matching RGB, subject-ID,
/// depth and normal observations of the same triangles
/// through the same camera (see the module conventions).
#[derive(Clone, Debug)]
pub struct MeshViewFrame {
    /// Image width in pixels ([`crate::scene::W`]).
    pub width: usize,
    /// Image height in pixels ([`crate::scene::H`]).
    pub height: usize,
    /// Row-major RGB8, `width * height * 3` bytes.
    pub rgb: Vec<u8>,
    /// Row-major subject ids, `width * height` entries.
    pub ids: Vec<u32>,
    /// Row-major forward depth in meters; infinity on
    /// background.
    pub depth_m: Vec<f32>,
    /// Row-major world face normals; zero on background.
    pub normals: Vec<[f32; 3]>,
    /// Per-subject accounting of what was drawn.
    pub report: MeshViewReport,
}
impl MeshViewFrame {
    fn index(&self, x: usize, y: usize) -> Option<usize> {
        (x < self.width && y < self.height).then(|| y * self.width + x)
    }
    /// Subject id at `(x, y)`, `None` outside the frame.
    pub fn id_at(&self, x: usize, y: usize) -> Option<u32> {
        self.index(x, y).map(|p| self.ids[p])
    }
    /// Forward depth in meters at `(x, y)`, `None` outside.
    pub fn depth_at(&self, x: usize, y: usize) -> Option<f32> {
        self.index(x, y).map(|p| self.depth_m[p])
    }
    /// World face normal at `(x, y)`, `None` outside.
    pub fn normal_at(&self, x: usize, y: usize) -> Option<[f32; 3]> {
        self.index(x, y).map(|p| self.normals[p])
    }
    /// RGB color at `(x, y)`, `None` outside.
    pub fn rgb_at(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        self.index(x, y)
            .map(|p| [self.rgb[p * 3], self.rgb[p * 3 + 1], self.rgb[p * 3 + 2]])
    }
}

/// Resolves each subject mesh against `resolved` exactly
/// once: stable instance id, declared winding
/// ([`SurfaceWinding::CounterClockwiseFromOutside`], the
/// generated-mesh convention), declared coordinate space
/// ([`SurfaceCoordinateSpace::InstanceLocalMeters`]) and the
/// parent-composed world transform, with every budget,
/// binding and evidence rejection applied before any drawing.
///
/// This is the single sample-boundary resolution both drawing
/// entry points consume; calling it directly lets a consumer
/// re-project the same resolved surfaces (for example the
/// asymmetric fixture under a parent rotation) without
/// re-binding or re-ordering anything. A subject marked
/// [`MeshViewEvidence::Measured`] whose mesh did not come
/// from a caller-owned indexed mesh is rejected here
/// ([`PROXY_MARKED_MEASURED`]): a proxy may draw, honestly
/// declared, but never as measured geometry.
pub fn resolve_mesh_surfaces<'a>(
    resolved: &[Resolved],
    subjects: &[MeshViewSubject<'a>],
    limits: &MeshViewLimits,
) -> Result<Vec<ResolvedMeshSurface<'a>>, MeshViewError> {
    limits.validate()?;
    if subjects.is_empty() {
        return Err(MeshViewError::without_path(
            INVALID_MESH_VIEW,
            "a mesh view draws at least one subject mesh",
        ));
    }
    if subjects.len() > limits.max_subjects {
        return Err(MeshViewError::at(
            INVALID_MESH_VIEW,
            format!(
                "the mesh view declares {} subjects and the limit allows {}",
                subjects.len(),
                limits.max_subjects
            ),
            "subjects",
        ));
    }
    // Stable-id lookup by BTreeMap: binding never depends on
    // declaration or hash order.
    let placed: std::collections::BTreeMap<&str, &Resolved> =
        resolved.iter().map(|r| (r.id.as_str(), r)).collect();
    let budget = limits.budget();
    let mut total_triangles: u64 = 0;
    let mut surfaces: Vec<ResolvedMeshSurface<'a>> = Vec::with_capacity(subjects.len());
    for (i, subject) in subjects.iter().enumerate() {
        let path = format!("subjects[{i}]");
        if subjects[..i]
            .iter()
            .any(|earlier| earlier.instance_id == subject.instance_id)
        {
            return Err(MeshViewError::at(
                DUPLICATE_SUBJECT,
                format!("the instance {} is bound twice", subject.instance_id),
                format!("{path}.instance_id"),
            ));
        }
        let Some(entry) = placed.get(subject.instance_id) else {
            return Err(MeshViewError::at(
                UNKNOWN_SUBJECT,
                format!(
                    "the resolved scene does not declare the instance {}",
                    subject.instance_id
                ),
                format!("{path}.instance_id"),
            ));
        };
        subject
            .mesh
            .validate(&budget)
            .map_err(|e| MeshViewError::from_geometry(e, format!("{path}.mesh")))?;
        if subject.mesh.vertices.is_empty() || subject.mesh.triangles() == 0 {
            return Err(MeshViewError::at(
                UNSUPPORTED_SURFACE,
                format!(
                    "the mesh of {} declares no drawable triangle",
                    subject.instance_id
                ),
                format!("{path}.mesh"),
            ));
        }
        if subject.evidence == MeshViewEvidence::Measured && subject.mesh.source != "indexed_mesh" {
            return Err(MeshViewError::at(
                PROXY_MARKED_MEASURED,
                format!(
                    "the mesh of {} comes from a `{}` primitive and cannot be marked measured; declare it Proxy or bind an indexed mesh",
                    subject.instance_id, subject.mesh.source
                ),
                format!("{path}.evidence"),
            ));
        }
        total_triangles = total_triangles
            .saturating_add(u64::try_from(subject.mesh.triangles()).unwrap_or(u64::MAX));
        let affine = entry.world_affine();
        surfaces.push(ResolvedMeshSurface {
            instance_id: subject.instance_id,
            mesh: subject.mesh,
            color_rgb: subject.color_rgb,
            evidence: subject.evidence,
            winding: SurfaceWinding::CounterClockwiseFromOutside,
            coordinate_space: SurfaceCoordinateSpace::InstanceLocalMeters,
            world_linear: affine.linear,
            world_translation: affine.translation,
        });
    }
    if total_triangles > u64::from(limits.max_total_triangles) {
        return Err(MeshViewError::at(
            TOTAL_BUDGET_EXCEEDED,
            format!(
                "the subjects need {total_triangles} triangles and the limit allows {}",
                limits.max_total_triangles
            ),
            "subjects",
        ));
    }
    Ok(surfaces)
}

/// [`resolve_mesh_surfaces`] over a resolved rehearsal sample
/// (SAI-145): the sample's own resolved scene, so the exposed
/// surfaces carry exactly the sampled transforms.
pub fn resolve_mesh_surfaces_sample<'a>(
    sample: &super::rehearsal::ResolvedSample,
    subjects: &[MeshViewSubject<'a>],
    limits: &MeshViewLimits,
) -> Result<Vec<ResolvedMeshSurface<'a>>, MeshViewError> {
    resolve_mesh_surfaces(&sample.resolved, subjects, limits)
}

/// Draws `subjects` as opaque indexed meshes under the
/// parent-composed affines of `resolved`, resolved once by
/// [`resolve_mesh_surfaces`], through `camera`, and returns
/// the matching RGB/ID/depth/normal still.
///
/// The resolved instance each subject names contributes its
/// stable id and world affine only; its primitive form, size
/// and radius play no part — the mesh is the geometry. The
/// same inputs always produce byte-identical buffers: subjects
/// and triangles are visited in declaration order, occlusion
/// ties resolve by instance id, and nothing reads a clock,
/// a device or a map's iteration order.
pub fn render_mesh_view(
    resolved: &[Resolved],
    camera: &ResolvedCamera,
    subjects: &[MeshViewSubject<'_>],
    limits: &MeshViewLimits,
) -> Result<MeshViewFrame, MeshViewError> {
    let surfaces = resolve_mesh_surfaces(resolved, subjects, limits)?;
    let mut frame = MeshViewFrame {
        width: W,
        height: H,
        rgb: Vec::with_capacity(W * H * 3),
        ids: vec![BACKGROUND_ID; W * H],
        depth_m: vec![f32::INFINITY; W * H],
        normals: vec![[0.0, 0.0, 0.0]; W * H],
        report: MeshViewReport {
            subjects: surfaces
                .iter()
                .enumerate()
                .map(|(i, s)| SubjectReport {
                    instance_id: s.instance_id.to_string(),
                    render_id: u32::try_from(i + 1).unwrap_or(u32::MAX),
                    pixels: 0,
                    triangles: u32::try_from(s.mesh.triangles()).unwrap_or(u32::MAX),
                    near_clipped_triangles: 0,
                    triangles_behind_near: 0,
                    degenerate_triangles: 0,
                    evidence: s.evidence,
                    winding: s.winding,
                    coordinate_space: s.coordinate_space,
                })
                .collect(),
        },
    };
    // Declared background, same value the primitive path uses.
    let bg = super::background();
    for _ in 0..(W * H) {
        frame
            .rgb
            .extend_from_slice(&bg.to_array().map(|v| v.round() as u8));
    }
    for (i, surface) in surfaces.iter().enumerate() {
        draw_subject(&mut frame, camera, surface, i)
            .map_err(|e| MeshViewError::from_geometry(e, format!("subjects[{i}].mesh")))?;
    }
    for &id in &frame.ids {
        if id != BACKGROUND_ID
            && let Some(entry) = frame
                .report
                .subjects
                .get_mut(usize::try_from(id - 1).unwrap_or(usize::MAX))
        {
            entry.pixels += 1;
        }
    }
    Ok(frame)
}

/// [`render_mesh_view`] over a resolved rehearsal sample
/// (SAI-145): the sample's own resolved scene and effective
/// camera, so pose inspection and mesh drawing can never
/// diverge on transform or camera.
pub fn render_mesh_view_sample(
    sample: &super::rehearsal::ResolvedSample,
    subjects: &[MeshViewSubject<'_>],
    limits: &MeshViewLimits,
) -> Result<MeshViewFrame, MeshViewError> {
    render_mesh_view(&sample.resolved, &sample.resolved_camera, subjects, limits)
}

/// A vertex in camera space: right/up components and the
/// forward distance `cz` the eye plane clips against.
#[derive(Clone, Copy, Debug)]
struct CamVert {
    cx: f32,
    cy: f32,
    cz: f32,
}
impl CamVert {
    /// Continuous pixel coordinates, pixel centers at
    /// integer + 0.5: the inverse of
    /// [`ResolvedCamera::ray`] sampling.
    fn project(&self, camera: &ResolvedCamera) -> [f32; 2] {
        let aspect = W as f32 / H as f32;
        let sx = self.cx / (self.cz * camera.k * aspect);
        let sy = self.cy / (self.cz * camera.k);
        [(sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32]
    }
}

/// One subject drawn: world transform, winding face normal,
/// eye-plane clipping, then scan conversion per fan triangle.
/// A non-finite placed vertex is a geometry rejection (the
/// caller discards the whole frame); zero-area triangles are
/// counted in the report and skipped.
fn draw_subject(
    frame: &mut MeshViewFrame,
    camera: &ResolvedCamera,
    surface: &ResolvedMeshSurface<'_>,
    subject_index: usize,
) -> Result<(), GeometryError> {
    let render_id = frame.report.subjects[subject_index].render_id;
    // World placement once per vertex, finite-checked openly.
    let mut world: Vec<Vec3> = Vec::with_capacity(surface.mesh.vertices.len());
    for (i, vertex) in surface.mesh.vertices.iter().enumerate() {
        let p = surface.apply_point(Vec3::from_array(vertex.position));
        if !p.is_finite() {
            return Err(GeometryError::at(
                crate::geometry::DEGENERATE_GEOMETRY,
                format!("vertex {i} places to a non-finite world point"),
                format!("vertices[{i}].position"),
            ));
        }
        world.push(p);
    }
    let light = vec3(0.25, 0.9, 0.35).normalize();
    for tri in surface.mesh.indices.as_chunks::<3>().0 {
        let (a, b, c) = (
            world[tri[0] as usize],
            world[tri[1] as usize],
            world[tri[2] as usize],
        );
        let cross = (b - a).cross(c - a);
        let len_sq = cross.length_squared();
        let report = &mut frame.report.subjects[subject_index];
        if !len_sq.is_finite() || len_sq == 0.0 {
            report.degenerate_triangles += 1;
            continue;
        }
        let normal = (cross / len_sq.sqrt()).to_array();
        let normal_v = Vec3::from_array(normal);
        // Camera space, then clip against the eye plane:
        // behind-near vertices never reach projection, and a
        // straddling triangle loses only its behind part.
        let cam = |p: Vec3| {
            let v = p - camera.eye;
            CamVert {
                cx: v.dot(camera.right),
                cy: v.dot(camera.up),
                cz: v.dot(camera.forward),
            }
        };
        let verts = [cam(a), cam(b), cam(c)];
        let behind = verts.iter().filter(|v| v.cz < NEAR_EPSILON_METERS).count();
        if behind == 3 {
            report.triangles_behind_near += 1;
            continue;
        }
        if behind > 0 {
            report.near_clipped_triangles += 1;
        }
        let polygon = clip_eye_plane(verts);
        if polygon.len() < 3 {
            continue;
        }
        let diffuse = 0.30 + 0.70 * normal_v.dot(light).max(0.0);
        let shaded = surface
            .color_rgb
            .map(|v| (f32::from(v) * diffuse).clamp(0.0, 255.0).round() as u8);
        let projected: Vec<[f32; 2]> = polygon.iter().map(|v| v.project(camera)).collect();
        for fan in 1..polygon.len() - 1 {
            let corners = [
                (projected[0], polygon[0].cz),
                (projected[fan], polygon[fan].cz),
                (projected[fan + 1], polygon[fan + 1].cz),
            ];
            rasterize(
                frame,
                corners,
                render_id,
                surface.instance_id,
                normal,
                shaded,
            );
        }
    }
    Ok(())
}

/// Sutherland–Hodgman clip of a camera-space triangle
/// against `cz >= NEAR_EPSILON_METERS`. Edge interpolation is
/// linear in camera space, which is affine in world space,
/// so clipped vertices lie on the original triangle.
fn clip_eye_plane(triangle: [CamVert; 3]) -> Vec<CamVert> {
    let mut polygon: Vec<CamVert> = triangle.to_vec();
    let mut next: Vec<CamVert> = Vec::with_capacity(6);
    for i in 0..polygon.len() {
        let current = polygon[i];
        let previous = polygon[(i + polygon.len() - 1) % polygon.len()];
        let current_in = current.cz >= NEAR_EPSILON_METERS;
        let previous_in = previous.cz >= NEAR_EPSILON_METERS;
        if current_in != previous_in {
            let span = current.cz - previous.cz;
            let t = if span == 0.0 {
                0.0
            } else {
                (NEAR_EPSILON_METERS - previous.cz) / span
            };
            next.push(CamVert {
                cx: previous.cx + (current.cx - previous.cx) * t,
                cy: previous.cy + (current.cy - previous.cy) * t,
                cz: NEAR_EPSILON_METERS,
            });
        }
        if current_in {
            next.push(current);
        }
    }
    std::mem::swap(&mut polygon, &mut next);
    polygon
}

/// Scan-converts one projected fan triangle at pixel centers
/// with perspective-correct forward depth, applying the
/// Puerto tie rule against whatever already won the pixel.
#[allow(clippy::too_many_arguments)]
fn rasterize(
    frame: &mut MeshViewFrame,
    corners: [([f32; 2], f32); 3],
    render_id: u32,
    instance_id: &str,
    normal: [f32; 3],
    shaded: [u8; 3],
) {
    let (pa, za) = corners[0];
    let (pb, zb) = corners[1];
    let (pc, zc) = corners[2];
    if ![pa, pb, pc].iter().all(|p| p.iter().all(|v| v.is_finite()))
        || ![za, zb, zc].iter().all(|z| z.is_finite() && *z > 0.0)
    {
        return;
    }
    let x0 = (pa[0].min(pb[0]).min(pc[0]).floor() as i64).clamp(0, W as i64 - 1);
    let x1 = (pa[0].max(pb[0]).max(pc[0]).ceil() as i64).clamp(0, W as i64 - 1);
    let y0 = (pa[1].min(pb[1]).min(pc[1]).floor() as i64).clamp(0, H as i64 - 1);
    let y1 = (pa[1].max(pb[1]).max(pc[1]).ceil() as i64).clamp(0, H as i64 - 1);
    let denom = (pb[1] - pc[1]) * (pa[0] - pc[0]) + (pc[0] - pb[0]) * (pa[1] - pc[1]);
    if denom == 0.0 || !denom.is_finite() {
        return;
    }
    let inv = [1.0 / za, 1.0 / zb, 1.0 / zc];
    for y in y0..=y1 {
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let wa = ((pb[1] - pc[1]) * (px - pc[0]) + (pc[0] - pb[0]) * (py - pc[1])) / denom;
            let wb = ((pc[1] - pa[1]) * (px - pc[0]) + (pa[0] - pc[0]) * (py - pc[1])) / denom;
            let wc = 1.0 - wa - wb;
            if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                continue;
            }
            let iz = wa * inv[0] + wb * inv[1] + wc * inv[2];
            if iz.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                continue;
            }
            let z = 1.0 / iz;
            let idx = (y as usize) * frame.width + x as usize;
            let best = frame.depth_m[idx];
            let wins = z < best - TIE_TOLERANCE
                || (best.is_finite()
                    && (z - best).abs() <= TIE_TOLERANCE
                    && frame.ids[idx] != BACKGROUND_ID
                    && frame.ids[idx] as usize - 1 < frame.report.subjects.len()
                    && instance_id
                        < frame.report.subjects[frame.ids[idx] as usize - 1]
                            .instance_id
                            .as_str());
            if wins || !best.is_finite() {
                // `best` infinite means background: the strict
                // test already passed through `z < INF - tol`;
                // the explicit arm keeps the intent readable.
                frame.depth_m[idx] = z;
                frame.ids[idx] = render_id;
                frame.normals[idx] = normal;
                frame.rgb[idx * 3] = shaded[0];
                frame.rgb[idx * 3 + 1] = shaded[1];
                frame.rgb[idx * 3 + 2] = shaded[2];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::inspect::{SurfaceExpectation, inspect_part};
    use crate::geometry::meshgen::generate;
    use crate::geometry::{MeshData, MeshId, ShapeDescriptor, Vertex};
    use crate::modules::rehearsal::{PreparedRehearsal, Rehearsal};
    use crate::modules::{Assembly, Camera, CameraMode, Form, Instance, LocalTransform, Road};
    use crate::scene::Meter;
    use crate::scene::{H as SceneH, W as SceneW};

    /// The prebuilt asymmetric frame: outer 2.4 x 2.4 m, 0.12 m
    /// thick, with a 1.0 x 0.8 m opening offset toward +x/+y
    /// (hole x in [-0.25, 0.75], y in [-0.35, 0.45]). Closed
    /// ring solid: front/back rings plus outer and inner
    /// walls, wound outward.
    fn frame_mesh() -> Mesh {
        let outer = [(-1.2f32, -1.2f32), (1.2, -1.2), (1.2, 1.2), (-1.2, 1.2)];
        let hole = [
            (-0.25f32, -0.35f32),
            (0.75, -0.35),
            (0.75, 0.45),
            (-0.25, 0.45),
        ];
        let hz = 0.06f32;
        let mut vertices = Vec::with_capacity(16);
        for &(x, y) in &outer {
            vertices.push([Meter(x), Meter(y), Meter(hz)]);
        }
        for &(x, y) in &hole {
            vertices.push([Meter(x), Meter(y), Meter(hz)]);
        }
        for &(x, y) in &outer {
            vertices.push([Meter(x), Meter(y), Meter(-hz)]);
        }
        for &(x, y) in &hole {
            vertices.push([Meter(x), Meter(y), Meter(-hz)]);
        }
        let (of, oh, ob, hb) = (0u32, 4u32, 8u32, 12u32);
        let mut indices = Vec::with_capacity(96);
        let mut quad = |a: u32, b: u32, c: u32, d: u32| {
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        };
        for i in 0..4u32 {
            let n = (i + 1) % 4;
            quad(of + n, oh + n, oh + i, of + i);
            quad(ob + i, hb + i, hb + n, ob + n);
            quad(of + i, ob + i, ob + n, of + n);
            quad(oh + i, oh + n, hb + n, hb + i);
        }
        generate(
            &ShapeDescriptor::IndexedMesh(MeshData { vertices, indices }),
            &Budget::default(),
        )
        .unwrap()
    }

    fn marker_mesh() -> Mesh {
        generate(
            &ShapeDescriptor::Sphere {
                radius: Meter(0.45),
                segments: 24,
                rings: 16,
            },
            &Budget::default(),
        )
        .unwrap()
    }

    fn instance(
        id: &str,
        form: Form,
        size: Option<[f32; 3]>,
        radius: Option<f32>,
        position: [f32; 3],
        parent: Option<&str>,
        rotation_y_deg: Option<f32>,
    ) -> Instance {
        Instance {
            id: id.to_string(),
            form,
            size,
            radius,
            position,
            parent: parent.map(str::to_string),
            trajectory: None,
            transform: rotation_y_deg.map(|deg| {
                let half = deg.to_radians() * 0.5;
                LocalTransform {
                    rotation: Some([0.0, half.sin(), 0.0, half.cos()]),
                    ..LocalTransform::default()
                }
            }),
            actor: None,
            part: None,
            representation: None,
        }
    }

    /// Marker center on the eye ray through the hole center
    /// (local (0.25, 0.05, 0) under the rig rotation), at the
    /// world plane z = -1.6, so the opening frames it exactly.
    fn marker_behind_hole(rotation_y_deg: f32) -> Vec3 {
        let th = rotation_y_deg.to_radians();
        let hole_center = Vec3::new(0.25 * th.cos(), 0.05, -0.25 * th.sin());
        let eye = Vec3::new(0.0, 0.0, 6.0);
        let t = (eye.z + 1.6) / (eye.z - hole_center.z);
        eye + (hole_center - eye) * t
    }

    /// Rig (rotated parent) -> frame (mesh subject) and a
    /// root marker behind the opening, resolved through the
    /// canonical resolver with a fixed camera at eye z = 6.
    fn fixture(rotation_y_deg: f32) -> (Vec<Resolved>, ResolvedCamera) {
        let marker = marker_behind_hole(rotation_y_deg);
        let assembly = Assembly {
            version: 1,
            name: "meshview-fixture".to_string(),
            road: Road {
                x_limits: [-9.0, 9.0],
                z_limits: [-1.5, 1.5],
            },
            camera: Camera {
                eye: [0.0, 0.0, 6.0],
                eye_end: None,
                target: [0.0, 0.0, 0.0],
                target_actor: None,
                fov_deg: 38.0,
                up: Some([0.0, 1.0, 0.0]),
                mode: CameraMode::Fixed,
            },
            subject: "marker".to_string(),
            instances: vec![
                instance(
                    "rig",
                    Form::Box,
                    Some([0.1, 0.1, 0.1]),
                    None,
                    [0.0, 0.0, 0.0],
                    None,
                    Some(rotation_y_deg),
                ),
                instance(
                    "frame",
                    Form::Box,
                    Some([2.4, 2.4, 0.12]),
                    None,
                    [0.0, 0.0, 0.0],
                    Some("rig"),
                    None,
                ),
                instance(
                    "marker",
                    Form::Sphere,
                    None,
                    Some(0.45),
                    marker.to_array(),
                    None,
                    None,
                ),
            ],
            rig: None,
            clip: None,
            motion_track: None,
        };
        assembly.validate().unwrap();
        let resolved = crate::modules::resolve_at(&assembly, 0);
        let camera = ResolvedCamera::new(&assembly.camera).unwrap();
        (resolved, camera)
    }

    /// Pixel containing a world point under the camera axes:
    /// the inverse of [`ResolvedCamera::ray`] sampling.
    fn pixel_of(camera: &ResolvedCamera, point: Vec3) -> (usize, usize) {
        let v = point - camera.eye;
        let z = v.dot(camera.forward);
        assert!(z > 0.0, "probe point must be in front of the eye");
        let sx = v.dot(camera.right) / (z * camera.k * SceneW as f32 / SceneH as f32);
        let sy = v.dot(camera.up) / (z * camera.k);
        let px = (sx + 1.0) * 0.5 * SceneW as f32;
        let py = (1.0 - sy) * 0.5 * SceneH as f32;
        (
            (px.floor() as usize).min(SceneW - 1),
            (py.floor() as usize).min(SceneH - 1),
        )
    }

    fn hand_mesh(id: &str, positions: [[f32; 3]; 3]) -> Mesh {
        Mesh {
            id: MeshId::new(id),
            source: "test",
            vertices: positions
                .iter()
                .map(|p| Vertex {
                    position: *p,
                    normal: [0.0, 0.0, 1.0],
                })
                .collect(),
            indices: vec![0, 1, 2],
        }
    }

    /// SAI-163 AC1/AC2: a real opening in an asymmetric frame
    /// mesh, rotated by its parent, shows the marker behind
    /// it — and only there. Known probes inside the opening,
    /// on the frame bar and outside both agree in ID, depth,
    /// normal and RGB; the frame mesh is a closed solid of
    /// the declared volume (SAI-162 inspection).
    #[test]
    fn opening_shows_the_marker_under_the_rotated_parent() {
        let rotation = 25.0f32;
        let (resolved, camera) = fixture(rotation);
        let frame_entry = resolved.iter().find(|r| r.id == "frame").unwrap();
        let th = rotation.to_radians();
        let rotated_z = frame_entry.world_linear * Vec3::Z;
        assert!(
            (rotated_z - Vec3::new(th.sin(), 0.0, th.cos())).length() < 1.0e-6,
            "the parent rotation composes into the frame affine: {rotated_z}"
        );
        let frame = frame_mesh();
        let marker = marker_mesh();
        let inspection = inspect_part(
            &frame,
            "frame",
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [Meter(0.0), Meter(0.0), Meter(0.0)],
            SurfaceExpectation::ClosedSolid,
            &Budget::default(),
        )
        .unwrap();
        assert!(inspection.admissible, "findings: {:?}", inspection.findings);
        let volume = inspection.volume_m3.expect("closed solid volume");
        assert!(
            (volume - (2.4 * 2.4 - 1.0 * 0.8) * 0.12).abs() < 1.0e-4,
            "frame ring volume {volume}"
        );
        let subjects = [
            MeshViewSubject {
                instance_id: "frame",
                mesh: &frame,
                color_rgb: [200, 180, 160],
                evidence: MeshViewEvidence::Measured,
            },
            MeshViewSubject {
                instance_id: "marker",
                mesh: &marker,
                color_rgb: [230, 90, 40],
                evidence: MeshViewEvidence::Proxy,
            },
        ];
        let limits = MeshViewLimits::default();
        let drawn = render_mesh_view(&resolved, &camera, &subjects, &limits).unwrap();
        let frame_id = drawn.report.subject("frame").unwrap().render_id;
        let marker_id = drawn.report.subject("marker").unwrap().render_id;
        assert_eq!((frame_id, marker_id), (1, 2));
        assert_eq!(drawn.report.subject("frame").unwrap().triangles, 32);
        assert!(drawn.report.subject("frame").unwrap().pixels > 0);
        assert!(drawn.report.subject("marker").unwrap().pixels > 0);
        // Inside the opening (hole center through the rig
        // rotation): the marker wins, far behind the frame.
        let hole_center = frame_entry
            .world_affine()
            .apply_point(Vec3::new(0.25, 0.05, 0.0));
        let (hx, hy) = pixel_of(&camera, hole_center);
        assert_eq!(drawn.id_at(hx, hy), Some(marker_id), "through the opening");
        let marker_normal = Vec3::from_array(drawn.normal_at(hx, hy).unwrap());
        assert!((marker_normal.length() - 1.0).abs() < 1.0e-3);
        assert!(
            marker_normal.z > 0.7,
            "marker face toward camera: {marker_normal}"
        );
        // On the top bar front face: the frame wins, its
        // normal is the rig-rotated +Z, its depth is the
        // forward distance of that exact world point.
        let bar_point = frame_entry
            .world_affine()
            .apply_point(Vec3::new(0.0, 0.825, 0.06));
        let (bx, by) = pixel_of(&camera, bar_point);
        assert_eq!(drawn.id_at(bx, by), Some(frame_id), "on the frame bar");
        let bar_normal = Vec3::from_array(drawn.normal_at(bx, by).unwrap());
        assert!(
            (bar_normal - Vec3::new(th.sin(), 0.0, th.cos())).length() < 2.0e-3,
            "rotated front normal {bar_normal}"
        );
        let bar_depth = (bar_point - camera.eye).dot(camera.forward);
        assert!(
            (drawn.depth_at(bx, by).unwrap() - bar_depth).abs() < 0.02,
            "bar depth {} vs {bar_depth}",
            drawn.depth_at(bx, by).unwrap()
        );
        let hole_depth = drawn.depth_at(hx, hy).unwrap();
        assert!(
            hole_depth > bar_depth + 0.8,
            "marker {hole_depth} behind frame {bar_depth}"
        );
        assert_ne!(drawn.rgb_at(bx, by), drawn.rgb_at(hx, hy));
        // A grid shrunk inside the opening never sees the
        // frame: marker or background only.
        let mut saw_marker = false;
        for gx in [-0.1f32, 0.1, 0.3, 0.5] {
            for gy in [-0.2f32, 0.0, 0.2] {
                let p = frame_entry
                    .world_affine()
                    .apply_point(Vec3::new(gx, gy, 0.06));
                let (x, y) = pixel_of(&camera, p);
                let id = drawn.id_at(x, y).unwrap();
                assert_ne!(id, frame_id, "opening interior at ({gx}, {gy})");
                assert!(id == BACKGROUND_ID || id == marker_id);
                saw_marker |= id == marker_id;
            }
        }
        assert!(saw_marker, "the marker fills part of the opening view");
        // Outside both subjects: declared background triple.
        let (ox, oy) = pixel_of(&camera, Vec3::new(2.5, 2.0, 0.0));
        assert_eq!(drawn.id_at(ox, oy), Some(BACKGROUND_ID));
        assert_eq!(drawn.depth_at(ox, oy), Some(f32::INFINITY));
        assert_eq!(drawn.normal_at(ox, oy), Some([0.0, 0.0, 0.0]));
        // Same inputs, byte-identical still.
        let again = render_mesh_view(&resolved, &camera, &subjects, &limits).unwrap();
        assert_eq!(again.rgb, drawn.rgb);
        assert_eq!(again.ids, drawn.ids);
        assert_eq!(
            again
                .depth_m
                .iter()
                .map(|d| d.to_bits())
                .collect::<Vec<_>>(),
            drawn
                .depth_m
                .iter()
                .map(|d| d.to_bits())
                .collect::<Vec<_>>()
        );
    }

    /// SAI-163 AC2: a triangle straddling the eye plane is
    /// clipped to its in-front part and still drawn (the
    /// spike rasterizer would drop it whole); a wholly
    /// behind triangle draws nothing. Both are counted.
    #[test]
    fn near_plane_crossing_is_clipped_not_dropped() {
        let (resolved, camera) = fixture(0.0);
        let straddle = hand_mesh(
            "straddle",
            [[-3.0, -3.0, 5.0], [3.0, -3.0, 7.5], [0.0, 3.0, 5.0]],
        );
        let behind = hand_mesh(
            "behind",
            [[-1.0, -1.0, 8.0], [1.0, -1.0, 8.0], [0.0, 1.0, 8.0]],
        );
        let subjects = [
            MeshViewSubject {
                instance_id: "frame",
                mesh: &straddle,
                color_rgb: [180, 200, 220],
                evidence: MeshViewEvidence::Proxy,
            },
            MeshViewSubject {
                instance_id: "marker",
                mesh: &behind,
                color_rgb: [230, 90, 40],
                evidence: MeshViewEvidence::Proxy,
            },
        ];
        let drawn =
            render_mesh_view(&resolved, &camera, &subjects, &MeshViewLimits::default()).unwrap();
        let wall = drawn.report.subject("frame").unwrap();
        assert_eq!(wall.near_clipped_triangles, 1);
        assert_eq!(wall.triangles_behind_near, 0);
        assert!(wall.pixels > 0, "the clipped front part draws");
        let back = drawn.report.subject("marker").unwrap();
        assert_eq!(back.triangles_behind_near, 1);
        assert_eq!(back.pixels, 0);
        // Barycentric probe on the view axis inside the
        // clipped triangle: 0.25A + 0.25B + 0.5C = (0, 0, 5.625),
        // in front of the eye plane (forward distance 0.375 m).
        let probe = Vec3::new(0.0, 0.0, 5.625);
        let (x, y) = pixel_of(&camera, probe);
        assert_eq!(drawn.id_at(x, y), Some(wall.render_id));
        assert!(drawn.depth_at(x, y).unwrap().is_finite());
        assert!(drawn.depth_at(x, y).unwrap() > 0.0);
        for (id, depth) in drawn.ids.iter().zip(&drawn.depth_m) {
            assert!(*id != BACKGROUND_ID || depth.is_infinite());
            assert!(*id == BACKGROUND_ID || (depth.is_finite() && *depth > 0.0));
        }
    }

    /// SAI-163 AC3: budgets reject before drawing, unknown
    /// and duplicated bindings are named, unsupported data
    /// is an explicit error, and a degenerate triangle is
    /// skipped with its count in the report.
    #[test]
    fn limits_and_unsupported_surfaces_are_explicit() {
        let (resolved, camera) = fixture(0.0);
        let frame = frame_mesh();
        let marker = marker_mesh();
        let subjects = [MeshViewSubject {
            instance_id: "frame",
            mesh: &frame,
            color_rgb: [200, 180, 160],
            evidence: MeshViewEvidence::Measured,
        }];
        let tiny = MeshViewLimits {
            max_triangles_per_subject: 1,
            ..MeshViewLimits::default()
        };
        assert_eq!(
            render_mesh_view(&resolved, &camera, &subjects, &tiny)
                .unwrap_err()
                .code,
            "triangle_budget_exceeded"
        );
        let total = MeshViewLimits {
            max_total_triangles: 10,
            ..MeshViewLimits::default()
        };
        let both = [
            MeshViewSubject {
                instance_id: "frame",
                mesh: &frame,
                color_rgb: [200, 180, 160],
                evidence: MeshViewEvidence::Measured,
            },
            MeshViewSubject {
                instance_id: "marker",
                mesh: &marker,
                color_rgb: [230, 90, 40],
                evidence: MeshViewEvidence::Proxy,
            },
        ];
        assert_eq!(
            render_mesh_view(&resolved, &camera, &both, &total)
                .unwrap_err()
                .code,
            TOTAL_BUDGET_EXCEEDED
        );
        let unknown = [MeshViewSubject {
            instance_id: "nope",
            mesh: &frame,
            color_rgb: [1, 2, 3],
            evidence: MeshViewEvidence::Proxy,
        }];
        assert_eq!(
            render_mesh_view(&resolved, &camera, &unknown, &MeshViewLimits::default())
                .unwrap_err()
                .code,
            UNKNOWN_SUBJECT
        );
        let duplicate = [subjects[0], subjects[0]];
        assert_eq!(
            render_mesh_view(&resolved, &camera, &duplicate, &MeshViewLimits::default())
                .unwrap_err()
                .code,
            DUPLICATE_SUBJECT
        );
        assert_eq!(
            render_mesh_view(&resolved, &camera, &[], &MeshViewLimits::default())
                .unwrap_err()
                .code,
            INVALID_MESH_VIEW
        );
        let no_subjects = MeshViewLimits {
            max_subjects: 0,
            ..MeshViewLimits::default()
        };
        assert_eq!(
            render_mesh_view(&resolved, &camera, &subjects, &no_subjects)
                .unwrap_err()
                .code,
            INVALID_MESH_VIEW
        );
        let mut broken = marker.clone();
        broken.vertices[0].position[0] = f32::INFINITY;
        let broken_subject = [MeshViewSubject {
            instance_id: "marker",
            mesh: &broken,
            color_rgb: [230, 90, 40],
            evidence: MeshViewEvidence::Proxy,
        }];
        assert_eq!(
            render_mesh_view(
                &resolved,
                &camera,
                &broken_subject,
                &MeshViewLimits::default()
            )
            .unwrap_err()
            .code,
            crate::geometry::DEGENERATE_GEOMETRY
        );
        // Two real triangles plus one collinear (zero-area)
        // triangle with distinct indices: drawn, counted.
        let quad = Mesh {
            id: MeshId::new("quad"),
            source: "test",
            vertices: [
                [-0.2, -0.1, 4.0],
                [0.2, -0.1, 4.0],
                [0.2, 0.1, 4.0],
                [-0.2, 0.1, 4.0],
                [0.0, -0.1, 4.0],
            ]
            .iter()
            .map(|p| Vertex {
                position: *p,
                normal: [0.0, 0.0, 1.0],
            })
            .collect(),
            indices: vec![0, 1, 2, 0, 2, 3, 0, 4, 1],
        };
        let quad_subject = [MeshViewSubject {
            instance_id: "frame",
            mesh: &quad,
            color_rgb: [180, 200, 220],
            evidence: MeshViewEvidence::Proxy,
        }];
        let drawn = render_mesh_view(
            &resolved,
            &camera,
            &quad_subject,
            &MeshViewLimits::default(),
        )
        .unwrap();
        assert_eq!(
            drawn.report.subject("frame").unwrap().degenerate_triangles,
            1
        );
        assert!(drawn.report.subject("frame").unwrap().pixels > 0);
    }

    /// The SAI-145 sample entry draws through the sample's
    /// own resolved scene and camera, agreeing pixel for
    /// pixel with the core entry on the same fields.
    #[test]
    fn sample_entry_reuses_the_resolved_sample() {
        let doc: Rehearsal =
            serde_json::from_str(include_str!("../../examples/orbe-ensayo.json")).unwrap();
        let sampler = PreparedRehearsal::new(&doc);
        let sample = sampler.sample(0).unwrap();
        let first_id = sample.resolved[0].id.clone();
        let marker = marker_mesh();
        let subjects = [MeshViewSubject {
            instance_id: &first_id,
            mesh: &marker,
            color_rgb: [230, 90, 40],
            evidence: MeshViewEvidence::Proxy,
        }];
        let limits = MeshViewLimits::default();
        let via_sample = render_mesh_view_sample(&sample, &subjects, &limits).unwrap();
        let via_core = render_mesh_view(
            &sample.resolved,
            &sample.resolved_camera,
            &subjects,
            &limits,
        )
        .unwrap();
        assert_eq!(via_sample.ids, via_core.ids);
        assert_eq!(via_sample.rgb, via_core.rgb);
        assert_eq!(via_sample.report.subject(&first_id).unwrap().render_id, 1);
    }

    /// Additional criterion (Orbe Visual expansion): the
    /// resolved surface is exposed once — id, winding,
    /// coordinate space, evidence and world transform — and
    /// a primitive proxy marked as measured is rejected,
    /// while the same mesh declared as a proxy draws.
    #[test]
    fn resolved_surface_is_exposed_once_and_proxy_cannot_claim_measured() {
        let (resolved, _camera) = fixture(25.0);
        let frame = frame_mesh();
        let marker = marker_mesh();
        let limits = MeshViewLimits::default();
        let subjects = [
            MeshViewSubject {
                instance_id: "frame",
                mesh: &frame,
                color_rgb: [200, 180, 160],
                evidence: MeshViewEvidence::Measured,
            },
            MeshViewSubject {
                instance_id: "marker",
                mesh: &marker,
                color_rgb: [230, 90, 40],
                evidence: MeshViewEvidence::Proxy,
            },
        ];
        let surfaces = resolve_mesh_surfaces(&resolved, &subjects, &limits).unwrap();
        assert_eq!(surfaces.len(), 2);
        let frame_surface = &surfaces[0];
        assert_eq!(frame_surface.instance_id, "frame");
        assert_eq!(
            frame_surface.winding,
            SurfaceWinding::CounterClockwiseFromOutside
        );
        assert_eq!(
            frame_surface.winding.name(),
            "counterclockwise_from_outside"
        );
        assert_eq!(
            frame_surface.coordinate_space,
            SurfaceCoordinateSpace::InstanceLocalMeters
        );
        assert_eq!(
            frame_surface.coordinate_space.name(),
            "instance_local_meters"
        );
        assert_eq!(frame_surface.evidence.name(), "measured");
        assert_eq!(surfaces[1].evidence, MeshViewEvidence::Proxy);
        let entry = resolved.iter().find(|r| r.id == "frame").unwrap();
        assert_eq!(frame_surface.world_linear, entry.world_linear);
        assert_eq!(frame_surface.world_translation, entry.world);
        // One application of the exposed transform lands the
        // hole center where the resolver's affine puts it.
        let local = Vec3::new(0.25, 0.05, 0.0);
        let via_surface = frame_surface.apply_point(local);
        let via_resolved = entry.world_affine().apply_point(local);
        assert!(
            (via_surface - via_resolved).length() < 1.0e-7,
            "{via_surface} vs {via_resolved}"
        );
        // A generated sphere primitive marked measured: rejected.
        let lying = [MeshViewSubject {
            instance_id: "marker",
            mesh: &marker,
            color_rgb: [230, 90, 40],
            evidence: MeshViewEvidence::Measured,
        }];
        let err = resolve_mesh_surfaces(&resolved, &lying, &limits).unwrap_err();
        assert_eq!(err.code, PROXY_MARKED_MEASURED);
        assert_eq!(err.path.as_deref(), Some("subjects[0].evidence"));
        // The same mesh honestly declared draws and reports proxy.
        let honest = [MeshViewSubject {
            evidence: MeshViewEvidence::Proxy,
            ..lying[0]
        }];
        assert!(resolve_mesh_surfaces(&resolved, &honest, &limits).is_ok());
        let drawn = render_mesh_view(&resolved, &_camera, &honest, &limits).unwrap();
        assert_eq!(
            drawn.report.subject("marker").unwrap().evidence,
            MeshViewEvidence::Proxy
        );
        assert_eq!(
            drawn.report.subject("marker").unwrap().winding,
            SurfaceWinding::CounterClockwiseFromOutside
        );
    }

    /// Additional criterion (Orbe Visual expansion): the
    /// asymmetric fixture re-projects through the sample
    /// boundary (SAI-145) and the hole marker is compared on
    /// a parent rotation — the probe pixel and the frame
    /// normal move with the sampled transform, the marker
    /// stays visible through the opening in both poses.
    #[test]
    fn asymmetric_fixture_reprojects_through_the_sample_on_parent_rotation() {
        let base: Rehearsal =
            serde_json::from_str(include_str!("../../examples/meshview-ensayo.json")).unwrap();
        let frame = frame_mesh();
        let marker = marker_mesh();
        let limits = MeshViewLimits::default();
        let probe_at = |rotation_y_deg: f32| {
            let mut doc = base.clone();
            if rotation_y_deg != 0.0 {
                let rig = doc
                    .scene
                    .instances
                    .iter_mut()
                    .find(|i| i.id == "rig")
                    .expect("fixture rig");
                let half = rotation_y_deg.to_radians() * 0.5;
                rig.transform = Some(LocalTransform {
                    rotation: Some([0.0, half.sin(), 0.0, half.cos()]),
                    ..LocalTransform::default()
                });
            }
            doc.validate().unwrap();
            let sampler = PreparedRehearsal::new(&doc);
            let sample = sampler.sample(0).unwrap();
            let subjects = [
                MeshViewSubject {
                    instance_id: "frame",
                    mesh: &frame,
                    color_rgb: [200, 180, 160],
                    evidence: MeshViewEvidence::Measured,
                },
                MeshViewSubject {
                    instance_id: "marker",
                    mesh: &marker,
                    color_rgb: [230, 90, 40],
                    evidence: MeshViewEvidence::Proxy,
                },
            ];
            // The exposed surfaces carry the sampled transforms.
            let surfaces = resolve_mesh_surfaces_sample(&sample, &subjects, &limits).unwrap();
            let frame_surface = &surfaces[0];
            let sample_frame = sample.transform("frame").expect("sampled frame");
            assert_eq!(frame_surface.world_linear, sample_frame.world_linear);
            assert_eq!(frame_surface.world_translation, sample_frame.world);
            let drawn = render_mesh_view_sample(&sample, &subjects, &limits).unwrap();
            assert!(drawn.report.subject("frame").unwrap().pixels > 0);
            assert!(drawn.report.subject("marker").unwrap().pixels > 0);
            assert_eq!(
                drawn.report.subject("frame").unwrap().evidence,
                MeshViewEvidence::Measured
            );
            let hole_center = frame_surface.apply_point(Vec3::new(0.25, 0.05, 0.0));
            let pixel = pixel_of(&sample.resolved_camera, hole_center);
            let marker_id = drawn.report.subject("marker").unwrap().render_id;
            assert_eq!(
                drawn.id_at(pixel.0, pixel.1),
                Some(marker_id),
                "marker through the opening at rotation {rotation_y_deg}"
            );
            let bar_point = frame_surface.apply_point(Vec3::new(0.0, 0.825, 0.06));
            let (bx, by) = pixel_of(&sample.resolved_camera, bar_point);
            let frame_id = drawn.report.subject("frame").unwrap().render_id;
            assert_eq!(drawn.id_at(bx, by), Some(frame_id));
            let th = rotation_y_deg.to_radians();
            let normal = Vec3::from_array(drawn.normal_at(bx, by).unwrap());
            assert!(
                (normal - Vec3::new(th.sin(), 0.0, th.cos())).length() < 2.0e-3,
                "rotation {rotation_y_deg}: normal {normal}"
            );
            pixel
        };
        let flat_pixel = probe_at(0.0);
        let rotated_pixel = probe_at(25.0);
        assert_ne!(
            flat_pixel, rotated_pixel,
            "the parent rotation moves the opening probe"
        );
    }
}
