//! Puerto v1 geometry. The same ray determines color and evidence.
//!
//! SAI-026: besides the v1 scene, this module declares the measurable
//! subject (`Subject`) that can substitute its box with a local GLB without
//! changing identity (see [`Subject`]).
use glam::{Quat, Vec3, vec3};

// `src/glb.rs` hangs from here so as not to touch `main.rs` wiring in
// this wave; integration will move it to the root `mod` when due.
#[path = "glb.rs"]
#[allow(dead_code)]
pub mod glb;
pub const W: usize = 576;
pub const H: usize = 324;
const R: f32 = 1.21;
const LO: Vec3 = vec3(-0.99, -0.1, 2.50);
const HI: Vec3 = vec3(0.99, 6.4, 3.35);

/// Opaque primitives of the shot. None carries its place in space wired:
/// each impact's distance along the ray decides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Pier,
    Drone,
}

impl Surface {
    /// Stable identifier in the report.
    pub fn id(self) -> &'static str {
        match self {
            Surface::Pier => "pier",
            Surface::Drone => "drone",
        }
    }
    /// Stable position to accumulate counts per primitive.
    pub fn index(self) -> usize {
        match self {
            Surface::Pier => 0,
            Surface::Drone => 1,
        }
    }
}

/// Arrangement of the shot's two opaque primitives, in meters.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Lower corner of the pillar.
    pub pier_lo: Vec3,
    /// Upper corner of the pillar.
    pub pier_hi: Vec3,
    /// Center of the sphere at rest.
    pub drone: Vec3,
    /// Radius of the sphere.
    pub radius: f32,
}

impl Layout {
    /// Puerto shot arrangement: the pillar cuts the line of sight.
    pub fn puerto() -> Self {
        Self {
            pier_lo: LO,
            pier_hi: HI,
            drone: vec3(0., 2.34, -2.),
            radius: R,
        }
    }
}

pub struct View {
    pub eye: Vec3,
    pub drone: Vec3,
    pub seconds: f32,
    layout: Layout,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
}
pub struct Sample {
    pub dir: Vec3,
    pub drone_t: Option<f32>,
    pub pier_t: Option<f32>,
}
impl Sample {
    /// Closest opaque primitive along the ray.
    /// Tie: the pillar always wins, explicitly and without exception.
    pub fn nearest(&self) -> Option<(Surface, f32)> {
        match (self.drone_t, self.pier_t) {
            (None, None) => None,
            (Some(d), None) => Some((Surface::Drone, d)),
            (None, Some(p)) => Some((Surface::Pier, p)),
            (Some(d), Some(p)) => Some(if p <= d {
                (Surface::Pier, p)
            } else {
                (Surface::Drone, d)
            }),
        }
    }
    /// Primitive covering the subject on this ray, if any covers it.
    pub fn occluder(&self) -> Option<(Surface, f32)> {
        match (self.nearest(), self.drone_t) {
            (Some((Surface::Drone, _)), _) => None,
            (Some((surface, t)), Some(_)) => Some((surface, t)),
            _ => None,
        }
    }
    /// The subject is the ray's closest object.
    pub fn visible(&self) -> bool {
        matches!(self.nearest(), Some((Surface::Drone, _)))
    }
}
/// Frame index accepted by the view. The v1 scene surface (`Brief`) stays
/// in `u16`; the assembly and the clock work in `u32` and share this
/// constructor without changing their calls.
pub trait FrameIndex {
    fn frame_index(self) -> u32;
}
impl FrameIndex for u16 {
    fn frame_index(self) -> u32 {
        u32::from(self)
    }
}
impl FrameIndex for u32 {
    fn frame_index(self) -> u32 {
        self
    }
}
impl FrameIndex for usize {
    fn frame_index(self) -> u32 {
        u32::try_from(self).unwrap_or(u32::MAX)
    }
}

/// Length in centimeters: the declared unit of the v1 camera
/// (`camera_end_cm`, `end_cm`) and of depth measured in the shot.
/// In v1 JSON it stays an integer number of centimeters; this wrapper is
/// the seam with the world's meters (see [`Meter`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Centimeter(pub u32);
impl Centimeter {
    /// Corresponding meters: `cm × 0.01`, the conversion the v1 view already
    /// applied to the camera travel.
    pub fn to_meters(self) -> f32 {
        self.0 as f32 * 0.01
    }
    /// Centimeters of some meters: rounds to the nearest whole centimeter and
    /// saturates at zero below (a declared length is not negative; the `f32` to
    /// `u32` cast already saturates at the ceiling).
    pub fn from_meters(meters: f32) -> Self {
        Self((meters * 100.0).round().max(0.0) as u32)
    }
}
impl From<u16> for Centimeter {
    fn from(cm: u16) -> Self {
        Self(u32::from(cm))
    }
}
impl From<Centimeter> for u32 {
    fn from(cm: Centimeter) -> Self {
        cm.0
    }
}

/// Length in meters: the world's unit (positions, sizes and the camera
/// travel already resolved to the view).
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Meter(pub f32);
impl Meter {
    /// Corresponding centimeters, rounded (see [`Centimeter::from_meters`]).
    /// [`Centimeter::from_meters`]).
    pub fn to_centimeters(self) -> Centimeter {
        Centimeter::from_meters(self.0)
    }
    /// Meters of some declared centimeters.
    pub fn from_centimeters(cm: Centimeter) -> Self {
        Self(cm.to_meters())
    }
}
impl From<Centimeter> for Meter {
    fn from(cm: Centimeter) -> Self {
        Self::from_centimeters(cm)
    }
}
impl From<Meter> for Centimeter {
    fn from(m: Meter) -> Self {
        m.to_centimeters()
    }
}
impl View {
    pub fn new(frame: u16, count: u16, fps: u16, end_cm: u16) -> Self {
        Self::with_layout(frame, count, fps, end_cm, Layout::puerto())
    }
    pub fn with_layout(
        frame: impl FrameIndex,
        count: impl FrameIndex,
        fps: u16,
        end_cm: u16,
        layout: Layout,
    ) -> Self {
        let frame = frame.frame_index();
        Self::build(
            frame,
            count.frame_index(),
            frame as f32 / fps as f32,
            end_cm,
            layout,
        )
    }
    /// View with the instant already resolved to the exact clock declared by
    /// the assembly: seconds arrive reduced from the frame fraction, without
    /// going through the v1 surface's whole rate.
    pub fn with_layout_clock(
        frame: u32,
        count: u32,
        seconds: f32,
        end_cm: u16,
        layout: Layout,
    ) -> Self {
        Self::build(frame, count, seconds, end_cm, layout)
    }
    fn build(frame: u32, count: u32, seconds: f32, end_cm: u16, layout: Layout) -> Self {
        let u = frame as f32 / count.saturating_sub(1) as f32;
        let x = Centimeter::from(end_cm).to_meters() * u * u * (3.0 - 2.0 * u);
        let eye = vec3(x, 2.0 + 0.55 * u, 8.0);
        let drone = layout.drone + vec3(0., 0.12 * (seconds * 2.7).sin(), 0.);
        let forward = (vec3(0., 2.32, -2.) - eye).normalize();
        let k = (19.0_f32.to_radians()).tan();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward) * k;
        Self {
            eye,
            drone,
            seconds,
            layout,
            forward,
            right: right * k * W as f32 / H as f32,
            up,
        }
    }
    /// Projection of a world point to frame pixels, with the same origin as
    /// [`View::sample`]: (0, 0) is the upper-left corner and the center falls at
    /// (W/2, H/2). Returns `None` if the point is behind the camera; outside the
    /// frame it returns coordinates outside [0, W) × [0, H), so the caller decides
    /// whether there is a sample.
    pub fn project(&self, point: Vec3) -> Option<(f32, f32)> {
        let v = point - self.eye;
        let depth = v.dot(self.forward);
        if depth <= 0.0 {
            return None;
        }
        let k = (19.0_f32.to_radians()).tan();
        let sx = v.dot(self.right.normalize()) / depth / (k * W as f32 / H as f32);
        let sy = v.dot(self.up.normalize()) / depth / k;
        Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
    }
    /// Opaque arrangement the view was built with: the same one [`View::sample`]
    /// uses to measure. Whoever colors an impact from this view derives the
    /// pillar bounds from here, without repeating [`Layout::puerto`]'s nor a custom
    /// arrangement's.
    pub fn layout(&self) -> Layout {
        self.layout
    }
    #[inline]
    pub fn sample(&self, x: usize, y: usize) -> Sample {
        let sx = (2 * x + 1) as f32 / W as f32 - 1.0;
        let sy = 1.0 - (2 * y + 1) as f32 / H as f32;
        let dir = (self.forward + sx * self.right + sy * self.up).normalize();
        let oc = self.drone - self.eye;
        let b = dir.dot(oc);
        let r = self.layout.radius;
        let disc = b * b - (oc.length_squared() - r * r);
        let drone_t = (disc >= 0.0 && b > 0.0).then(|| b - disc.sqrt());
        let pier_t = hit_box(self.eye, dir, self.layout.pier_lo, self.layout.pier_hi);
        Sample {
            dir,
            drone_t,
            pier_t,
        }
    }
}
#[inline]
pub fn hit_box(o: Vec3, d: Vec3, lo: Vec3, hi: Vec3) -> Option<f32> {
    // Rays parallel to an axis shift by a subpixel amount so as to avoid 0/0 if
    // the origin falls just on a face.
    let inv = d.signum() / d.abs().max(Vec3::splat(1e-12));
    let a = (lo - o) * inv;
    let b = (hi - o) * inv;
    let near = a.min(b).max_element();
    let far = a.max(b).min_element();
    (far >= near && near > 0.).then_some(near)
}

// ---------------------------------------------------------------------
// SAI-026: measurable subject with GLB substitution.
//
// A `Subject` is the unit measured as a single subject: identity, pose
// (position and XYZ Euler rotation in radians), anchor and shape. The
// shape can be the historical box or a self-contained local GLB whose
// envelope fits the fallback box `fallback_size`.
// ---------------------------------------------------------------------

/// Declared shape of a [`Subject`].
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum SubjectShape {
    /// Opaque box with sides in meters, like the historical mockup.
    Box {
        /// Box sides in [x, y, z], in meters.
        size: [f32; 3],
    },
    /// Self-contained local GLB resource substituting the box.
    Glb {
        /// Local path of the `.glb` (never a URI nor a download).
        path: String,
        /// Fallback box in meters: it is the simplified view and the physical size
        /// the GLB envelope keeps when substituting it (fit rule in
        /// [`Subject::measure_with_glb`]).
        fallback_size: [f32; 3],
    },
}

/// Point of the subject the declared pose anchors to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// The envelope center is at `position`.
    Center,
    /// The envelope base (XZ centered, minimum Y) is at `position`: the
    /// base anchor of the commission for the cart.
    #[default]
    Bottom,
}

/// View a subject is measured with. It is a measurement parameter, not a
/// declaration one: the same declaration —resource plus fallback box— is
/// recovered detailed or simplified without editing the script, and both share
/// pose (position, rotation and anchor are the subject's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SubjectView {
    /// The GLB resource as is, measured as a single subject.
    #[default]
    Detailed,
    /// The fallback box: the previous mockup, recoverable as is.
    Simplified,
}

impl SubjectView {
    /// Stable name of the view in reports and hashes.
    #[allow(dead_code)]
    pub fn name(self) -> &'static str {
        match self {
            SubjectView::Detailed => "detailed",
            SubjectView::Simplified => "simplified",
        }
    }
}

/// Measurable subject of the scene: identity, pose, anchor and shape.
///
/// Script declaration (JSON):
/// `{ "id": "carro", "shape": { "glb": { "path": "carro.glb",
/// "fallback_size": [2.4, 1.4, 1.6] } }, "position": [-11, 0, 0],
/// "rotation": [0, 0, 0], "anchor": "bottom" }`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub struct Subject {
    /// Stable identifier of the subject (does not change when substituting the box).
    pub id: String,
    /// Declared shape: box or GLB with its fallback box.
    pub shape: SubjectShape,
    /// Pose: position in meters of the anchor point.
    pub position: [f32; 3],
    /// Pose: XYZ Euler rotation in radians about the anchor point.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Anchor of the pose over the envelope.
    #[serde(default)]
    pub anchor: Anchor,
}

/// A primitive measured inside the subject, already in the world: evidence
/// that the detailed silhouette differs from the single box although pose and
/// outer envelope coincide.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
#[allow(dead_code)]
pub struct PrimitiveMeasure {
    /// Minimum corner of the primitive's bounding box, in the world.
    pub min: [f32; 3],
    /// Maximum corner, in the world.
    pub max: [f32; 3],
    /// Vertices of the primitive (8 in the simplified box).
    pub vertices: usize,
    /// Triangles of the primitive (12 in the simplified box).
    pub triangles: usize,
}

/// Measure of a subject in a view: a single subject, one hash.
///
/// The hash includes the resource content in the detailed view, so replacing
/// the bytes keeping the name invalidates it (AC2). The simplified view does not
/// depend on those bytes: its hash is the fallback box's.
/// es la de la caja de reserva.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[allow(dead_code)]
pub struct SubjectMeasure {
    /// Identifier of the measured subject.
    pub id: String,
    /// Measured view.
    pub view: &'static str,
    /// Applied anchor.
    pub anchor: Anchor,
    /// Applied pose: position of the anchor point, in meters.
    pub position: [f32; 3],
    /// Applied pose: XYZ Euler rotation in radians.
    pub rotation: [f32; 3],
    /// Minimum local envelope (before rotating), in meters.
    pub local_min: [f32; 3],
    /// Maximum local envelope.
    pub local_max: [f32; 3],
    /// World AABB enclosing the rotated envelope.
    pub world_min: [f32; 3],
    /// Maximum world AABB.
    pub world_max: [f32; 3],
    /// Footprint on the ground: [min_x, min_z] of the world AABB.
    pub footprint_min: [f32; 2],
    /// Footprint on the ground: [max_x, max_z] of the world AABB.
    pub footprint_max: [f32; 2],
    /// Eight corners of the oriented bounding box (OBB) in the world.
    pub obb_corners: [[f32; 3]; 8],
    /// Scale applied to the resource per axis in the detailed view
    /// (`[1, 1, 1]` in the simplified and in box subjects).
    pub scale: [f32; 3],
    /// Primitives measured inside the subject.
    pub primitives: Vec<PrimitiveMeasure>,
    /// Total vertices.
    pub vertices: usize,
    /// Total triangles.
    pub triangles: usize,
    /// Resource used, only in a GLB's detailed view: declared path plus blake3
    /// hash of the exact content.
    pub resource: Option<glb::ResourceRef>,
    /// Hash of the measure (see the type): changes with the content.
    pub fingerprint: String,
}

/// Corners of a local box `[min, max]` in a stable order.
#[allow(dead_code)]
fn box_corners(min: Vec3, max: Vec3) -> [Vec3; 8] {
    [
        vec3(min.x, min.y, min.z),
        vec3(max.x, min.y, min.z),
        vec3(max.x, max.y, min.z),
        vec3(min.x, max.y, min.z),
        vec3(min.x, min.y, max.z),
        vec3(max.x, min.y, max.z),
        vec3(max.x, max.y, max.z),
        vec3(min.x, max.y, max.z),
    ]
}

/// Displacement taking a `[0, size]` box to the anchor's local space: always
/// centered in XZ; in Y, base at the origin if the anchor is `Bottom` and center
/// at the origin if `Center`.
#[allow(dead_code)]
fn anchor_offset(size: Vec3, anchor: Anchor) -> Vec3 {
    match anchor {
        Anchor::Center => -size * 0.5,
        Anchor::Bottom => vec3(-size.x * 0.5, 0.0, -size.z * 0.5),
    }
}

#[allow(dead_code)]
fn bits3(v: [f32; 3]) -> String {
    v.iter()
        .map(|x| x.to_bits().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

#[allow(dead_code)]
impl Subject {
    /// Validates the declaration: identity, finite pose and sound sizes.
    /// Every rejection names the subject ([`glb::GlbError`]).
    pub fn validate(&self) -> Result<(), glb::GlbError> {
        let bad = |m: String| glb::GlbError::new(self.id.clone(), glb::SUBJECT_INVALID, m);
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 48
            && self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
        if !id_ok {
            return Err(bad(format!("incorrect subject identifier: {:?}", self.id)));
        }
        if !self
            .position
            .iter()
            .chain(self.rotation.iter())
            .all(|v| v.is_finite())
        {
            return Err(bad("the pose declares a non-finite number".into()));
        }
        let size_ok = |s: &[f32; 3]| s.iter().all(|v| v.is_finite() && *v > 0.0);
        match &self.shape {
            SubjectShape::Box { size } if !size_ok(size) => {
                return Err(bad("the box sides must be finite and positive".into()));
            }
            SubjectShape::Glb {
                path,
                fallback_size,
            } => {
                if !size_ok(fallback_size) {
                    return Err(bad(
                        "fallback_size must be finite and positive: it is the physical scale that is kept".into(),
                    ));
                }
                if path.is_empty() || path.contains("://") || path.starts_with("data:") {
                    return Err(bad(format!("the GLB path is not a local file: {path:?}")));
                }
                if !path.to_ascii_lowercase().ends_with(".glb") {
                    return Err(bad(format!(
                        "the declared resource is not a .glb: {path:?}"
                    )));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// World point the pose anchors to (the local origin).
    #[allow(dead_code)]
    pub fn anchor_point(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    /// Measures the box (a `Box` subject, in any view) or the simplified view
    /// of a GLB subject (its fallback box).
    ///
    /// A GLB's detailed view needs the resource: [`Self::measure_with_glb`] or
    /// [`Self::measure_from_path`].
    pub fn measure(&self, view: SubjectView) -> Result<SubjectMeasure, glb::GlbError> {
        self.validate()?;
        match &self.shape {
            SubjectShape::Box { size } => {
                let size_v = Vec3::from_array(*size);
                Ok(self.build(
                    view,
                    anchor_offset(size_v, self.anchor),
                    size_v + anchor_offset(size_v, self.anchor),
                    vec![(
                        anchor_offset(size_v, self.anchor),
                        anchor_offset(size_v, self.anchor) + size_v,
                        8,
                        12,
                    )],
                    Vec3::ONE,
                    None,
                    format!("box:{}", bits3(*size)),
                ))
            }
            SubjectShape::Glb { fallback_size, .. } if view == SubjectView::Simplified => {
                let size = Vec3::from_array(*fallback_size);
                let lo = anchor_offset(size, self.anchor);
                Ok(self.build(
                    view,
                    lo,
                    lo + size,
                    vec![(lo, lo + size, 8, 12)],
                    Vec3::ONE,
                    None,
                    format!("glb-simplified:{}", bits3(*fallback_size)),
                ))
            }
            SubjectShape::Glb { .. } => Err(glb::GlbError::new(
                self.id.clone(),
                glb::SUBJECT_INVALID,
                "a GLB's detailed view requires the bytes or the path: measure_with_glb / measure_from_path",
            )),
        }
    }

    /// Measures a GLB subject's detailed view from its bytes.
    ///
    /// Fit rule to the substituted box (deterministic): anisotropic scale per
    /// axis `fallback_size / native size`, applied to each point as
    /// `(p − native_min) · scale + anchor displacement`. The fitted envelope
    /// occupies exactly the fallback box, so ID, pose, anchor and physical size are
    /// kept; the per-axis scale is recorded in the measure. The GLB comes in meters
    /// (glTF standard) and no unit is converted. All primitives share the same affine
    /// fit, so their relative proportions and joint envelope as a single subject are
    /// kept.
    /// sus proporciones relativas y su envolvente conjunta como un
    /// solo sujeto se conservan.
    ///
    /// A corrupt, external or over-budget resource produces a located
    /// [`glb::GlbError`] and no measure: this function writes nothing nor returns
    /// partial results.
    pub fn measure_with_glb(
        &self,
        bytes: &[u8],
        budget: &glb::GlbBudget,
    ) -> Result<SubjectMeasure, glb::GlbError> {
        self.validate()?;
        let (path, fallback_size) = match &self.shape {
            SubjectShape::Glb {
                path,
                fallback_size,
            } => (path.clone(), *fallback_size),
            SubjectShape::Box { .. } => {
                return Err(glb::GlbError::new(
                    self.id.clone(),
                    glb::SUBJECT_INVALID,
                    "measure_with_glb on a box subject: the resource bytes are surplus",
                ));
            }
        };
        let geometry = glb::load_glb_bytes(&self.id, &path, bytes, budget)?;
        let native_size = geometry.size();
        if !(native_size.x > 0.0 && native_size.y > 0.0 && native_size.z > 0.0) {
            return Err(glb::GlbError::new(
                self.id.clone(),
                glb::GLB_UNSUPPORTED,
                "degenerate native envelope (zero size on some axis)",
            ));
        }
        let fallback = Vec3::from_array(fallback_size);
        let scale = fallback / native_size;
        let offset = anchor_offset(fallback, self.anchor);
        let fit = |p: Vec3| (p - geometry.min) * scale + offset;
        let primitives: Vec<(Vec3, Vec3, usize, usize)> = geometry
            .primitives
            .iter()
            .map(|p| (fit(p.min), fit(p.max), p.vertices, p.triangles))
            .collect();
        let shape_fp = format!(
            "glb:{}:{}:{}:{}:{}:{}:{}",
            path,
            bits3(fallback_size),
            geometry.resource.hash,
            geometry.resource.bytes,
            bits3(geometry.min.to_array()),
            bits3(geometry.max.to_array()),
            geometry.vertices
        );
        Ok(self.build(
            SubjectView::Detailed,
            fit(geometry.min),
            fit(geometry.max),
            primitives,
            scale,
            Some(geometry.resource),
            shape_fp,
        ))
    }

    /// Measures a GLB subject reading its declared local file.
    ///
    /// In the simplified view disk is not touched (the fallback box suffices); in
    /// the detailed one any read or import failure is a located error with no partial output.
    /// partial output.
    pub fn measure_from_path(
        &self,
        view: SubjectView,
        budget: &glb::GlbBudget,
    ) -> Result<SubjectMeasure, glb::GlbError> {
        if view == SubjectView::Simplified {
            return self.measure(view);
        }
        self.validate()?;
        let path = match &self.shape {
            SubjectShape::Glb { path, .. } => path.clone(),
            SubjectShape::Box { .. } => return self.measure(view),
        };
        // SAI-048: read bounded to the importer's byte budget (one
        // byte past it at most) before importing; an excess reaches
        // the importer only as its length, which its preflight
        // rejects as `glb_over_budget` before parsing anything.
        let bytes = (|| -> Result<Vec<u8>, glb::GlbError> {
            use std::io::Read as _;
            let file = std::fs::File::open(&path).map_err(|e| {
                glb::GlbError::new(
                    self.id.clone(),
                    glb::GLB_IO,
                    format!("cannot read the local resource {path}: {e}"),
                )
            })?;
            let mut bytes = Vec::new();
            file.take((budget.max_bytes as u64).saturating_add(1))
                .read_to_end(&mut bytes)
                .map_err(|e| {
                    glb::GlbError::new(
                        self.id.clone(),
                        glb::GLB_IO,
                        format!("cannot read the local resource {path}: {e}"),
                    )
                })?;
            Ok(bytes)
        })()?;
        self.measure_with_glb(&bytes, budget)
    }

    /// Applies pose and anchor to a local envelope and its primitives.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        view: SubjectView,
        local_min: Vec3,
        local_max: Vec3,
        primitives_local: Vec<(Vec3, Vec3, usize, usize)>,
        scale: Vec3,
        resource: Option<glb::ResourceRef>,
        shape_fp: String,
    ) -> SubjectMeasure {
        let rotation = Quat::from_euler(
            glam::EulerRot::XYZ,
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
        );
        let origin = Vec3::from_array(self.position);
        let to_world = |p: Vec3| rotation * p + origin;
        let corners = box_corners(local_min, local_max);
        let obb_corners: [[f32; 3]; 8] = std::array::from_fn(|i| to_world(corners[i]).to_array());
        let mut world_min = Vec3::splat(f32::INFINITY);
        let mut world_max = Vec3::splat(f32::NEG_INFINITY);
        for c in &obb_corners {
            let v = Vec3::from_array(*c);
            world_min = world_min.min(v);
            world_max = world_max.max(v);
        }
        let mut primitives = Vec::with_capacity(primitives_local.len());
        let mut vertices = 0usize;
        let mut triangles = 0usize;
        for (lo, hi, verts, tris) in &primitives_local {
            let mut pmin = Vec3::splat(f32::INFINITY);
            let mut pmax = Vec3::splat(f32::NEG_INFINITY);
            for c in box_corners(*lo, *hi) {
                let v = to_world(c);
                pmin = pmin.min(v);
                pmax = pmax.max(v);
            }
            primitives.push(PrimitiveMeasure {
                min: pmin.to_array(),
                max: pmax.to_array(),
                vertices: *verts,
                triangles: *tris,
            });
            vertices += verts;
            triangles += tris;
        }
        let mut hasher = blake3::Hasher::new();
        for line in [
            "sai026:subject-measure:v1".to_string(),
            format!("id:{}", self.id),
            format!("view:{}", view.name()),
            format!("anchor:{:?}", self.anchor),
            format!("position:{}", bits3(self.position)),
            format!("rotation:{}", bits3(self.rotation)),
            format!("shape:{shape_fp}"),
        ] {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        SubjectMeasure {
            id: self.id.clone(),
            view: view.name(),
            anchor: self.anchor,
            position: self.position,
            rotation: self.rotation,
            local_min: local_min.to_array(),
            local_max: local_max.to_array(),
            world_min: world_min.to_array(),
            world_max: world_max.to_array(),
            footprint_min: [world_min.x, world_min.z],
            footprint_max: [world_max.x, world_max.z],
            obb_corners,
            scale: scale.to_array(),
            primitives,
            vertices,
            triangles,
            resource,
            fingerprint: hasher.finalize().to_hex().to_string(),
        }
    }
}

#[cfg(test)]
mod subject_tests {
    use super::glb::{self, GlbBudget};
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    /// Minimal GLB cart: bodywork and cabin as two primitives in a native
    /// of 4.0 × 1.0 × 2.0 m (different look than the box).
    /// V1 units (SAI-043): declared cm ↔ world meters, at Puerto's camera lane
    /// limits (0..=900 cm).
    #[test]
    fn centimeters_and_meters_at_the_limits() {
        assert_eq!(Centimeter(0).to_meters(), 0.0);
        assert!((Centimeter(1).to_meters() - 0.01).abs() < 1e-6);
        assert_eq!(Centimeter(200).to_meters(), 2.0);
        assert_eq!(Centimeter(550).to_meters(), 5.5);
        assert_eq!(Centimeter(900).to_meters(), 9.0);
        assert_eq!(Meter::from_centimeters(Centimeter(550)), Meter(5.5));
        assert_eq!(Meter(5.5).to_centimeters(), Centimeter(550));
        assert_eq!(Centimeter::from_meters(0.0), Centimeter(0));
        assert_eq!(Centimeter::from_meters(-3.25), Centimeter(0));
        for cm in 0..=900u32 {
            assert_eq!(
                Centimeter::from_meters(Centimeter(cm).to_meters()),
                Centimeter(cm),
                "round trip of {cm} cm"
            );
        }
    }

    fn carro_glb() -> Vec<u8> {
        glb::write_test_glb(
            &[
                ([-2.0, 0.0, -1.0], [2.0, 0.6, 1.0]),
                ([-1.0, 0.6, -0.8], [1.0, 1.0, 0.8]),
            ],
            &[[0.0; 3], [0.0; 3]],
            &|_| {},
        )
    }

    fn carro_declarado() -> Subject {
        serde_json::from_str(
            r#"{
              "id": "carro",
              "shape": { "glb": { "path": "carro.glb", "fallback_size": [2.4, 1.4, 1.6] } },
              "position": [-11, 0, 0],
              "anchor": "bottom"
            }"#,
        )
        .unwrap()
    }

    fn cerca(a: [f32; 3], b: [f32; 3]) {
        let d = Vec3::from_array(a).distance(Vec3::from_array(b));
        assert!(d < 1e-4, "{a:?} far from {b:?} (d={d})");
    }

    #[test]
    fn ac1_substituting_the_box_keeps_id_anchor_scale_and_resource() {
        let sujeto = carro_declarado();
        let bytes = carro_glb();
        let m = sujeto
            .measure_with_glb(&bytes, &GlbBudget::default())
            .unwrap();
        assert_eq!(m.id, "carro");
        assert_eq!(m.anchor, Anchor::Bottom);
        // Base at the declared position and exact physical size of the box.
        cerca(m.world_min, [-12.2, 0.0, -0.8]);
        cerca(m.world_max, [-9.8, 1.4, 0.8]);
        assert_eq!(m.footprint_min, [-12.2, -0.8]);
        assert_eq!(m.footprint_max, [-9.8, 0.8]);
        // A single subject, two primitives, resource identified by content.
        assert_eq!(m.primitives.len(), 2);
        assert_eq!(m.vertices, 16);
        assert_eq!(m.triangles, 24);
        let recurso = m.resource.as_ref().unwrap();
        assert_eq!(recurso.path, "carro.glb");
        assert_eq!(recurso.hash, glb::content_hash(&bytes));
        // Registered anisotropic fit: 2.4/4, 1.4/1, 1.6/2.
        cerca(m.scale, [0.6, 1.4, 0.8]);
        // The cabin sits over the bodywork: different internal silhouette from the
        // single box, with the same outer envelope. The cabin is the tall primitive
        // (the traversal order is not the declared one).
        let cabina = m
            .primitives
            .iter()
            .max_by(|a, b| a.min[1].partial_cmp(&b.min[1]).unwrap())
            .unwrap();
        cerca(cabina.min, [-11.6, 0.84, -0.64]);
        cerca(cabina.max, [-10.4, 1.4, 0.64]);
        assert_eq!(m.obb_corners.len(), 8);
    }

    #[test]
    fn ac2_simplified_view_recovers_the_box_with_the_same_pose() {
        let sujeto = carro_declarado();
        let bytes = carro_glb();
        let detallada = sujeto
            .measure_with_glb(&bytes, &GlbBudget::default())
            .unwrap();
        let simple = sujeto.measure(SubjectView::Simplified).unwrap();
        // Same pose in both views: changing view does not move the cart.
        assert_eq!(simple.position, detallada.position);
        assert_eq!(simple.rotation, detallada.rotation);
        assert_eq!(sujeto.anchor_point(), Vec3::from_array(detallada.position));
        // Same outer envelope (kept physical scale) but a single primitive and no
        // resource: the historical box.
        cerca(simple.world_min, detallada.world_min);
        cerca(simple.world_max, detallada.world_max);
        assert_eq!(simple.primitives.len(), 1);
        assert!(simple.resource.is_none());
        assert!(detallada.resource.is_some());
        assert_ne!(simple.fingerprint, detallada.fingerprint);
    }

    #[test]
    fn ac2_rotado_ambas_vistas_giran_juntas() {
        let mut sujeto = carro_declarado();
        sujeto.rotation = [0.0, FRAC_PI_2, 0.0];
        let bytes = carro_glb();
        let detallada = sujeto
            .measure_with_glb(&bytes, &GlbBudget::default())
            .unwrap();
        let simple = sujeto.measure(SubjectView::Simplified).unwrap();
        // With 90° yaw the footprint swaps axes in both views.
        for m in [&detallada, &simple] {
            let width_x = m.footprint_max[0] - m.footprint_min[0];
            let width_z = m.footprint_max[1] - m.footprint_min[1];
            assert!((width_x - 1.6).abs() < 1e-4, "width X {width_x}");
            assert!((width_z - 2.4).abs() < 1e-4, "width Z {width_z}");
        }
        assert_eq!(detallada.position, simple.position);
    }

    #[test]
    fn ac2_distinct_bytes_with_the_same_name_have_distinct_hashes() {
        let sujeto = carro_declarado();
        let budget = GlbBudget::default();
        let a = sujeto.measure_with_glb(&carro_glb(), &budget).unwrap();
        let b = sujeto.measure_with_glb(&carro_glb(), &budget).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint, "same bytes, same hash");
        // Variant: taller cabin, same declared name.
        let variante = glb::write_test_glb(
            &[
                ([-2.0, 0.0, -1.0], [2.0, 0.6, 1.0]),
                ([-1.0, 0.6, -0.8], [1.0, 1.6, 0.8]),
            ],
            &[[0.0; 3], [0.0; 3]],
            &|_| {},
        );
        let c = sujeto.measure_with_glb(&variante, &budget).unwrap();
        assert_ne!(c.resource.unwrap().hash, a.resource.clone().unwrap().hash);
        assert_ne!(
            c.fingerprint, a.fingerprint,
            "new bytes invalidate the hash"
        );
        // The simplified view does not depend on the content: same hash even if the
        // declared resource path changes.
        let mut otro = carro_declarado();
        otro.shape = SubjectShape::Glb {
            path: "other.glb".into(),
            fallback_size: [2.4, 1.4, 1.6],
        };
        assert_eq!(
            otro.measure(SubjectView::Simplified).unwrap().fingerprint,
            sujeto.measure(SubjectView::Simplified).unwrap().fingerprint
        );
    }

    #[test]
    fn ac3_localized_errors_without_approved_output() {
        let sujeto = carro_declarado();
        let budget = GlbBudget::default();
        let corrupto = sujeto
            .measure_with_glb(b"esto no es un glb", &budget)
            .unwrap_err();
        assert_eq!(corrupto.subject, "carro");
        assert_eq!(corrupto.code, glb::GLB_CORRUPT);
        assert!(corrupto.to_string().contains("carro"));

        let externo =
            glb::write_test_glb(&[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])], &[[0.0; 3]], &|j| {
                j["buffers"][0]["uri"] = serde_json::Value::String("external.bin".into())
            });
        let e = sujeto.measure_with_glb(&externo, &budget).unwrap_err();
        assert_eq!(e.code, glb::GLB_EXTERNAL);
        assert_eq!(e.subject, "carro");

        let mini = GlbBudget {
            max_triangles: 1,
            ..GlbBudget::default()
        };
        let e = sujeto.measure_with_glb(&carro_glb(), &mini).unwrap_err();
        assert_eq!(e.code, glb::GLB_OVER_BUDGET);
        assert_eq!(e.subject, "carro");
    }

    #[test]
    fn ac3_from_corrupt_path_creates_no_output() {
        let dir = std::env::temp_dir().join(format!("sai026-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("carro.glb");
        std::fs::write(&ruta, b"basura no glb").unwrap();
        let mut sujeto = carro_declarado();
        sujeto.shape = SubjectShape::Glb {
            path: ruta.to_str().unwrap().into(),
            fallback_size: [2.4, 1.4, 1.6],
        };
        let antes: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let e = sujeto
            .measure_from_path(SubjectView::Detailed, &GlbBudget::default())
            .unwrap_err();
        assert_eq!(e.code, glb::GLB_CORRUPT);
        assert_eq!(e.subject, "carro");
        let despues: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(antes, despues, "no partial approved output");
        // The simplified one does not even touch disk with the corrupt resource.
        assert!(
            sujeto
                .measure_from_path(SubjectView::Simplified, &GlbBudget::default())
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-048: the path-based measure reads bounded to the byte
    /// budget; a resource over it is rejected as over budget before
    /// any parsing (its content need not even be a GLB).
    #[test]
    fn ac3_from_path_over_byte_budget_rejected_before_parse() {
        let dir = std::env::temp_dir().join(format!("sai048-scene-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ruta = dir.join("carro.glb");
        std::fs::write(&ruta, vec![b'x'; 100]).unwrap();
        let mut sujeto = carro_declarado();
        sujeto.shape = SubjectShape::Glb {
            path: ruta.to_str().unwrap().into(),
            fallback_size: [2.4, 1.4, 1.6],
        };
        let mini = GlbBudget {
            max_bytes: 8,
            ..GlbBudget::default()
        };
        let e = sujeto
            .measure_from_path(SubjectView::Detailed, &mini)
            .unwrap_err();
        assert_eq!(e.code, glb::GLB_OVER_BUDGET, "{e}");
        assert_eq!(e.subject, "carro");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no partial output: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn box_subject_keeps_measuring_as_before() {
        let caja: Subject = serde_json::from_str(
            r#"{ "id": "carro", "shape": { "box": { "size": [2.4, 1.4, 1.6] } },
                 "position": [-11, 0, 0], "anchor": "center" }"#,
        )
        .unwrap();
        let m = caja.measure(SubjectView::Detailed).unwrap();
        cerca(m.world_min, [-12.2, -0.7, -0.8]);
        cerca(m.world_max, [-9.8, 0.7, 0.8]);
        assert_eq!(m.primitives.len(), 1);
        assert!(m.resource.is_none());
    }
}

/// SAI-041: the arrangement travels with the built view, so color derives its
/// bounds from the same source as measurement.
#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn the_view_exposes_the_layout_that_is_measured() {
        // Puerto's arrangement is the one declared in this module.
        let puerto = View::new(72, 120, 24, 500);
        assert_eq!(puerto.layout().pier_lo, LO);
        assert_eq!(puerto.layout().pier_hi, HI);
        assert_eq!(puerto.layout().radius, R);
        // A custom arrangement reaches the view intact: mutating the pillar via the
        // public API changes what `layout()` returns.
        let custom = Layout {
            pier_lo: vec3(-0.45, -0.1, 1.9),
            pier_hi: vec3(0.45, 6.4, 2.8),
            ..Layout::puerto()
        };
        let vista = View::with_layout(72u16, 120u16, 24, 500, custom);
        assert_eq!(vista.layout().pier_lo, custom.pier_lo);
        assert_eq!(vista.layout().pier_hi, custom.pier_hi);
        assert_eq!(vista.layout().radius, custom.radius);
        assert_eq!(vista.layout().drone, custom.drone);
    }
}
