//! Native-finish visibility attribution (SAI-171): bind the
//! existing shot assessment to the exact styled output a
//! finish produced, and compare it with the baseline at the
//! same shot sample.
//!
//! The assessment itself is not reinvented here:
//! [`assess_shot_evidence`](crate::planner::evidence::assess_shot_evidence)
//! judges every frame and
//! [`compare_representations`](crate::planner::evidence::compare_representations)
//! compares the two sides. This module adds only the
//! attribution the older key could not carry — revision,
//! actual renderer, representation, pass, resolution, sample,
//! material and frame digest — and the native opaque fixture
//! that measures it for real through the SAI-163 mesh view
//! ([`crate::modules::meshview::render_mesh_view`]): opaque
//! indexed meshes drawn under the resolved instances, with
//! matching subject ids, depth and camera. A decorative rail
//! moved from behind the subject to in front of it is the
//! first check: the rear rail leaves the measured visibility
//! unchanged within tolerance, the front rail creates a
//! finish-only failure at the first divergent sample, with
//! both evidence references named.
//!
//! Trust boundary, stated once and enforced in code:
//!
//! - Counts are validated before judging
//!   ([`validate_observation_counts`]): `visible_px` beyond
//!   `isolated_px`, occluder shares beyond the occluded
//!   remainder, zero-pixel occluders and similar
//!   impossibilities reject instead of being clamped into a
//!   pass.
//! - Identity and revision must match across the compared
//!   sides: same subject, same revision, same camera digest,
//!   same measurement dimensions. A mismatch is a typed
//!   error, never a comparison.
//! - Only the native reference surface ([`crate::scene::W`]
//!   x [`crate::scene::H`]) is assessed. The older
//!   assessment's screen-occupancy cell divides by that
//!   reference area, so a larger output measured elsewhere
//!   would silently inflate the share; such dimensions are
//!   rejected as incompatible instead of being mixed in.
//!   Invalid dimensions (zero or beyond the cap) reject
//!   separately.
//! - Transparency, blur and incomplete frame coverage are
//!   reported as explicitly unverified, never as passes:
//!   eight measured samples cannot certify an 84-frame
//!   shot. A style preference is carried in the report but
//!   never consulted for the measured minimum — the
//!   declared window minimum is the only minimum judged.
//! - Representation and pass are part of every
//!   [`FinishEvidenceKey`]. An opaque caption drawn over
//!   the subject in the composite pass is therefore a
//!   different evidence from the pre-overlay pass: a valid
//!   pre-overlay mask cannot certify the composite. When
//!   composite coverage is unavailable, the affected
//!   interval is returned as unmeasured and the original
//!   observation is retained unchanged.
use crate::geometry::{Budget, Mesh, MeshData, ShapeDescriptor};
use crate::modules::meshview::{
    MeshViewEvidence, MeshViewLimits, MeshViewSubject, render_mesh_view,
};
use crate::modules::{Assembly, Camera, CameraMode, Form, Instance, Road, resolve};
use crate::planner::evidence::{
    EvidenceClock, EvidenceKey, EvidenceOrigin, EvidenceWindows, OccluderShare,
    RepresentationComparison, ShotEvidence, SubjectDeclaration, SubjectFrameObservation,
    SubjectObservation, Verdict, aggregate_verdicts, assess_shot_evidence, compare_representations,
    validate_observation_counts,
};
use crate::scene::{H, Meter, W};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Schema identifier of a finish comparison summary.
pub const FINISH_SCHEMA: &str = "saiakera.finish-visibility.v1";
/// Shot the native opaque fixture measures.
pub const FIXTURE_SHOT: &str = "finish-fixture";
/// Declared subject of the native opaque fixture.
pub const FIXTURE_SUBJECT: &str = "subject";
/// Semantic actor behind [`FIXTURE_SUBJECT`].
pub const FIXTURE_ACTOR: &str = "hero";
/// Instance id of the fixture subject mesh.
pub const FIXTURE_SUBJECT_INSTANCE: &str = "subject-1";
/// Instance id of the fixture decoration rail.
pub const FIXTURE_RAIL_INSTANCE: &str = "rail-1";
/// Actual renderer that produced fixture evidence: the
/// device-free native mesh view, named as measured — never
/// the built-in Puerto primitive renderer.
pub const NATIVE_RENDERER: &str = "cpu-meshview-native";
/// Stable code: a dimension is zero or beyond the cap.
pub const INVALID_RESOLUTION: &str = "invalid_resolution";
/// Stable code: the two sides were measured at incompatible
/// dimensions, or away from the native reference surface the
/// assessment's screen area is defined on.
pub const INCOMPATIBLE_RESOLUTION: &str = "incompatible_measurement_dimensions";
/// Stable code: the compared subjects do not match.
pub const IDENTITY_MISMATCH: &str = "identity_mismatch";
/// Stable code: the compared revisions do not match.
pub const REVISION_MISMATCH: &str = "revision_mismatch";
/// Stable code: the compared cameras do not match.
pub const CAMERA_MISMATCH: &str = "camera_mismatch";
/// Stable code: a required attribution field is empty.
pub const INCOMPLETE_ATTRIBUTION: &str = "incomplete_finish_attribution";
/// Stable code: a frame series does not cover the declared
/// sample range (reported, and compared only when both sides
/// carry the same measured samples).
pub const INCOMPLETE_COVERAGE: &str = "incomplete_frame_coverage";
/// Stable code: composite (post-overlay) coverage is absent.
pub const COMPOSITE_COVERAGE_UNAVAILABLE: &str = "composite_coverage_unavailable";
/// Largest admitted dimension on either axis, in pixels.
pub const MAX_DIMENSION: u32 = 7680;
/// Unverified effect word for transparent materials.
pub const UNVERIFIED_TRANSPARENCY: &str = "transparency";
/// Unverified effect word for blur / defocus.
pub const UNVERIFIED_BLUR: &str = "blur";
/// Unverified effect word for partial frame coverage.
pub const UNVERIFIED_COVERAGE: &str = "incomplete_frame_coverage";

/// Rejection of a finish attribution, measurement or
/// comparison, with a stable [`Self::code`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
}
impl FinishError {
    fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
}
impl fmt::Display for FinishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for FinishError {}
impl Serialize for FinishError {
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
impl From<crate::planner::evidence::ObservationCountsError> for FinishError {
    fn from(error: crate::planner::evidence::ObservationCountsError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.subject,
        }
    }
}
impl From<crate::modules::meshview::MeshViewError> for FinishError {
    fn from(error: crate::modules::meshview::MeshViewError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
        }
    }
}
impl From<crate::geometry::GeometryError> for FinishError {
    fn from(error: crate::geometry::GeometryError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
        }
    }
}

/// Evidence identity of one finish measurement (SAI-171):
/// everything the older [`EvidenceKey`] carried (renderer as
/// `backend`, frame digest as `asset_digest`, camera identity,
/// clock, origin) plus the attribution a finish comparison
/// needs — document revision, representation, pass,
/// resolution, shot sample and material. Two evidences whose
/// finish keys differ in any of these fields never inherit
/// each other's verdicts; [`FinishEvidenceKey::base_key`]
/// projects the older key the reused assessment stamps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FinishEvidenceKey {
    /// Document revision both sides were measured against.
    pub revision: String,
    /// Actual renderer that produced the evidence.
    pub renderer: String,
    /// Representation measured, e.g. `baseline` or `finish`.
    pub representation: String,
    /// Pass that produced the evidence, e.g. `geometry`,
    /// `appearance` or `overlay-composite`.
    pub pass: String,
    /// Measurement surface width in pixels.
    pub width: u32,
    /// Measurement surface height in pixels.
    pub height: u32,
    /// Shot sample (montage index) this evidence measures.
    pub sample: u32,
    /// Material identity the finish declared for the subject.
    pub material: String,
    /// Digest of the measured frame content (RGB, ids, depth).
    pub asset_digest: String,
    /// Camera identity (digest) the measures were taken from.
    pub camera: String,
    /// Clock the sample belongs to.
    #[serde(default = "default_clock")]
    pub clock: EvidenceClock,
    /// Who produced the observations behind this key.
    #[serde(default)]
    pub origin: EvidenceOrigin,
}
fn default_clock() -> EvidenceClock {
    EvidenceClock::Montage
}
impl FinishEvidenceKey {
    /// Validates the attribution: every identity field named,
    /// dimensions admitted. An empty revision, renderer,
    /// representation, pass, material or camera rejects with
    /// [`INCOMPLETE_ATTRIBUTION`]; a zero or over-cap
    /// dimension rejects with [`INVALID_RESOLUTION`].
    pub fn validate(&self) -> Result<(), FinishError> {
        for (field, value) in [
            ("revision", &self.revision),
            ("renderer", &self.renderer),
            ("representation", &self.representation),
            ("pass", &self.pass),
            ("material", &self.material),
            ("camera", &self.camera),
        ] {
            if value.is_empty() {
                return Err(FinishError::at(
                    INCOMPLETE_ATTRIBUTION,
                    format!("the finish evidence key names no {field}"),
                    field,
                ));
            }
        }
        if self.width == 0
            || self.height == 0
            || self.width > MAX_DIMENSION
            || self.height > MAX_DIMENSION
        {
            return Err(FinishError::at(
                INVALID_RESOLUTION,
                format!(
                    "the measurement surface {}x{} is not admitted (1..={MAX_DIMENSION} per axis)",
                    self.width, self.height
                ),
                "resolution",
            ));
        }
        Ok(())
    }
    /// Complete attribution: valid fields, a specified origin,
    /// and no built-in-renderer claim for evidence this crate
    /// did not generate (the older key's rule, preserved).
    pub fn is_complete(&self) -> bool {
        self.validate().is_ok()
            && self.origin.is_specified()
            && (self.renderer != "cpu-puerto" || self.origin == EvidenceOrigin::InternalGenerated)
    }
    /// Whether this evidence was measured on the native
    /// reference surface the reused assessment's screen area
    /// is defined on.
    pub fn is_native_reference(&self) -> bool {
        self.width == u32::try_from(W).unwrap_or(0) && self.height == u32::try_from(H).unwrap_or(0)
    }
    /// The older evidence key the reused assessment stamps:
    /// renderer as backend, frame digest, camera, clock and
    /// origin — representation and pass stay in this key and
    /// in every comparison reference derived from it.
    pub fn base_key(&self) -> EvidenceKey {
        EvidenceKey {
            backend: self.renderer.clone(),
            asset_digest: self.asset_digest.clone(),
            camera: self.camera.clone(),
            clock: self.clock,
            origin: self.origin,
        }
    }
    /// Compact reference naming this exact evidence, for
    /// divergence reports: representation, pass, revision,
    /// renderer, resolution, sample and digest prefix.
    pub fn reference(&self) -> String {
        let digest: String = self.asset_digest.chars().take(12).collect();
        format!(
            "{}/{}/{}@{}/{}x{}/s{}/{}",
            self.representation,
            self.pass,
            self.revision,
            self.renderer,
            self.width,
            self.height,
            self.sample,
            digest
        )
    }
}

/// One measured finish frame: its full evidence key, the
/// observation the reused assessment judges (isolated and
/// visible union counts, edge contact, occluder breakdown
/// with depths), and the closest subject depth in
/// centimeters from the same native view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FinishFrame {
    /// Evidence identity of this measurement.
    pub key: FinishEvidenceKey,
    /// Per-subject measurement, judged by the reused
    /// assessment without modification.
    pub observation: SubjectObservation,
    /// Closest subject depth in centimeters (forward
    /// distance), from the native view's depth buffer.
    pub subject_depth_cm: u32,
}
impl FinishFrame {
    /// Visible share of the isolated union, in percent;
    /// `None` when the subject projects no pixel.
    pub fn visible_pct(&self) -> Option<f64> {
        self.observation.pct()
    }
    /// Validates this frame for assessment: complete native
    /// attribution and physically possible counts.
    pub fn validate(&self) -> Result<(), FinishError> {
        self.key.validate()?;
        if !self.key.is_complete() {
            return Err(FinishError::plain(
                INCOMPLETE_ATTRIBUTION,
                format!(
                    "the finish evidence {} is not complete (origin or renderer claim)",
                    self.key.reference()
                ),
            ));
        }
        if !self.key.is_native_reference() {
            return Err(FinishError::at(
                INCOMPATIBLE_RESOLUTION,
                format!(
                    "the finish evidence {} was measured at {}x{}, not the native \
                     {}x{} reference surface; its counts must not be judged against \
                     the reference screen area",
                    self.key.reference(),
                    self.key.width,
                    self.key.height,
                    W,
                    H
                ),
                "resolution",
            ));
        }
        validate_observation_counts(&self.observation)?;
        Ok(())
    }
}

/// Effects a finish may declare that this comparison does
/// not measure. Declaring one never fails the comparison
/// outright; it stays explicitly unverified and blocks
/// certification (AC4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FinishEffects {
    /// Transparent (alpha-blended) materials are present.
    #[serde(default)]
    pub transparent: bool,
    /// Blur / defocus is applied by the finish.
    #[serde(default)]
    pub blur: bool,
}

/// Comparison policy: divergence tolerance, declared shot
/// coverage, unsupported effects and an optional style
/// preference. The preference is reported, never consulted
/// for a measured minimum (AC4).
#[derive(Clone, Debug, PartialEq)]
pub struct FinishPolicy {
    /// Absolute visible-share difference, in percentage
    /// points, beyond which a sample diverges.
    pub tolerance_pct: f64,
    /// Declared number of samples in the shot interval;
    /// `None` declares no interval to cover.
    pub required_samples: Option<u32>,
    /// Declared effects this comparison does not measure.
    pub effects: FinishEffects,
    /// Author style preference, carried for the summary.
    /// It cannot change [`EvidenceWindows::min_visible_pct`]
    /// or any other measured minimum.
    pub style_preference: Option<String>,
}
impl Default for FinishPolicy {
    fn default() -> Self {
        Self {
            tolerance_pct: 1.0,
            required_samples: None,
            effects: FinishEffects::default(),
            style_preference: None,
        }
    }
}

/// Where the fixture decoration sits relative to the subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecorationPlacement {
    /// No decoration in the scene.
    Absent,
    /// Rail behind the subject (farther from the camera).
    Rear,
    /// Rail in front of the subject (between camera and
    /// subject): the finish element that can cover it.
    Front,
}

/// Declared subject of the native opaque fixture.
pub fn fixture_declaration() -> SubjectDeclaration {
    SubjectDeclaration {
        id: FIXTURE_SUBJECT.to_string(),
        actors: vec![FIXTURE_ACTOR.to_string()],
        constraints: Vec::new(),
    }
}

/// Windows the fixture tests judge against: reveal from the
/// first sample, 90 % visible minimum, 3 % screen minimum.
pub fn fixture_windows() -> EvidenceWindows {
    EvidenceWindows {
        keep_hidden_until: 0,
        max_visible_before_pct: 5,
        show_from: 0,
        min_visible_pct: 90,
        min_screen_pct: 3,
    }
}

fn quad_mesh(half_width: f32, half_height: f32) -> Result<Mesh, FinishError> {
    let vertices = vec![
        [Meter(-half_width), Meter(-half_height), Meter(0.0)],
        [Meter(half_width), Meter(-half_height), Meter(0.0)],
        [Meter(half_width), Meter(half_height), Meter(0.0)],
        [Meter(-half_width), Meter(half_height), Meter(0.0)],
    ];
    let mesh = crate::geometry::meshgen::generate(
        &ShapeDescriptor::IndexedMesh(MeshData {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
        }),
        &Budget::default(),
    )?;
    Ok(mesh)
}

fn instance(id: &str, actor: &str, size: [f32; 3], position: [f32; 3]) -> Instance {
    Instance {
        id: id.to_string(),
        form: Form::Box,
        size: Some(size),
        radius: None,
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: Some(actor.to_string()),
        part: None,
        representation: None,
    }
}

/// The native opaque fixture scene: a 1.2 x 1.2 m subject
/// quad at the origin and, unless `Absent`, a 1.2 x 0.5 m
/// opaque rail crossing its centre — in front of the subject
/// (between camera and subject) or behind it.
pub fn fixture_scene(placement: DecorationPlacement) -> Assembly {
    let mut instances = vec![instance(
        FIXTURE_SUBJECT_INSTANCE,
        FIXTURE_ACTOR,
        [1.2, 1.2, 0.05],
        [0.0, 0.0, 0.0],
    )];
    let rail_z = match placement {
        DecorationPlacement::Absent => None,
        DecorationPlacement::Rear => Some(-2.0),
        DecorationPlacement::Front => Some(2.0),
    };
    if let Some(z) = rail_z {
        instances.push(instance(
            FIXTURE_RAIL_INSTANCE,
            "rail",
            [1.2, 0.5, 0.05],
            [0.0, 0.0, z],
        ));
    }
    Assembly {
        version: 1,
        name: "sai171-finish-fixture".to_string(),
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
        subject: FIXTURE_ACTOR.to_string(),
        instances,
        rig: None,
        clip: None,
        motion_track: None,
    }
}

fn camera_digest(camera: &crate::modules::ResolvedCamera) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera:finish-camera:v1");
    for point in [camera.eye, camera.forward, camera.right, camera.up] {
        for component in point.to_array() {
            hasher.update(&component.to_bits().to_le_bytes());
        }
    }
    hasher.update(&camera.k.to_bits().to_le_bytes());
    hasher.finalize().to_hex().to_string()
}

fn frame_digest(rgb: &[u8], ids: &[u32], depth_m: &[f32]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera:finish-frame:v1");
    hasher.update(rgb);
    for id in ids {
        hasher.update(&id.to_le_bytes());
    }
    for depth in depth_m {
        hasher.update(&depth.to_bits().to_le_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Measures one native opaque fixture sample for real: the
/// subject mesh alone gives the isolated union, the subject
/// with the decoration gives the visible count, and both
/// views share the same resolved scene, camera and subject
/// render id — so the counts, the matching ids, the depth
/// buffer and the camera digest describe one frame.
/// `representation` and `pass` are caller-declared words
/// (e.g. `baseline`/`geometry`, `finish`/`geometry`) bound
/// into the evidence key together with revision, renderer
/// ([`NATIVE_RENDERER`]), resolution, sample, material and
/// the combined frame digest.
pub fn measure_fixture_frame(
    placement: DecorationPlacement,
    sample: u32,
    revision: &str,
    material: &str,
    representation: &str,
    pass: &str,
) -> Result<FinishFrame, FinishError> {
    let scene = fixture_scene(placement);
    let resolved = resolve(&scene);
    let camera = crate::modules::ResolvedCamera::new(&scene.camera)
        .map_err(|e| FinishError::plain(e.code, e.message))?;
    let subject_mesh = quad_mesh(0.6, 0.6)?;
    let rail_mesh = quad_mesh(0.6, 0.25)?;
    let limits = MeshViewLimits::default();
    let subject_only = [MeshViewSubject {
        instance_id: FIXTURE_SUBJECT_INSTANCE,
        mesh: &subject_mesh,
        color_rgb: [210, 120, 60],
        evidence: MeshViewEvidence::Measured,
    }];
    let alone = render_mesh_view(&resolved, &camera, &subject_only, &limits)?;
    let subject_render_id = alone
        .report
        .subject(FIXTURE_SUBJECT_INSTANCE)
        .map(|s| s.render_id)
        .ok_or_else(|| {
            FinishError::plain(IDENTITY_MISMATCH, "the subject alone drew no report row")
        })?;
    let combined = match placement {
        DecorationPlacement::Absent => {
            render_mesh_view(&resolved, &camera, &subject_only, &limits)?
        }
        _ => {
            let both = [
                MeshViewSubject {
                    instance_id: FIXTURE_SUBJECT_INSTANCE,
                    mesh: &subject_mesh,
                    color_rgb: [210, 120, 60],
                    evidence: MeshViewEvidence::Measured,
                },
                MeshViewSubject {
                    instance_id: FIXTURE_RAIL_INSTANCE,
                    mesh: &rail_mesh,
                    color_rgb: [70, 110, 180],
                    evidence: MeshViewEvidence::Measured,
                },
            ];
            render_mesh_view(&resolved, &camera, &both, &limits)?
        }
    };
    // Matching ids: the subject keeps render id 1 in both
    // views because it is first in both subject slices.
    let combined_subject_id = combined
        .report
        .subject(FIXTURE_SUBJECT_INSTANCE)
        .map(|s| s.render_id)
        .unwrap_or(0);
    if combined_subject_id != subject_render_id {
        return Err(FinishError::plain(
            IDENTITY_MISMATCH,
            format!(
                "the subject render id moved between the isolated and combined views ({subject_render_id} vs {combined_subject_id})"
            ),
        ));
    }
    let mut isolated_px = 0u32;
    let mut visible_px = 0u32;
    let mut clipped = false;
    let mut occluded_px = 0u32;
    let mut subject_depth_cm = u32::MAX;
    let mut occluder_depth_cm = u32::MAX;
    for (index, (&alone_id, &combined_id)) in alone.ids.iter().zip(combined.ids.iter()).enumerate()
    {
        if alone_id == subject_render_id {
            isolated_px += 1;
            let x = index % W;
            let y = index / W;
            if x == 0 || y == 0 || x == W - 1 || y == H - 1 {
                clipped = true;
            }
            let depth = alone.depth_m[index];
            if depth.is_finite() {
                subject_depth_cm = subject_depth_cm.min((100.0 * depth).round() as u32);
            }
            if combined_id == subject_render_id {
                visible_px += 1;
            } else if combined_id != 0 {
                occluded_px += 1;
                let depth = combined.depth_m[index];
                if depth.is_finite() {
                    occluder_depth_cm = occluder_depth_cm.min((100.0 * depth).round() as u32);
                }
            }
        }
    }
    if subject_depth_cm == u32::MAX {
        subject_depth_cm = 0;
    }
    let mut occluders = Vec::new();
    if occluded_px > 0 {
        occluders.push(OccluderShare {
            by: FIXTURE_RAIL_INSTANCE.to_string(),
            px: occluded_px,
            depth_cm: if occluder_depth_cm == u32::MAX {
                0
            } else {
                occluder_depth_cm
            },
        });
    }
    let key = FinishEvidenceKey {
        revision: revision.to_string(),
        renderer: NATIVE_RENDERER.to_string(),
        representation: representation.to_string(),
        pass: pass.to_string(),
        width: u32::try_from(combined.width).unwrap_or(0),
        height: u32::try_from(combined.height).unwrap_or(0),
        sample,
        material: material.to_string(),
        asset_digest: frame_digest(&combined.rgb, &combined.ids, &combined.depth_m),
        camera: camera_digest(&camera),
        clock: EvidenceClock::Montage,
        origin: EvidenceOrigin::InternalGenerated,
    };
    let frame = FinishFrame {
        key,
        observation: SubjectObservation {
            subject: FIXTURE_SUBJECT.to_string(),
            isolated_px,
            visible_px,
            clipped,
            occluders,
        },
        subject_depth_cm,
    };
    frame.validate()?;
    Ok(frame)
}

/// Judges one finish frame with the reused assessment:
/// exactly [`assess_shot_evidence`] over one ruling-clock
/// frame, stamped with the frame's base key. Identity is
/// checked first — an observation for a subject no
/// declaration named rejects instead of judging `Unknown`
/// against the wrong subject.
pub fn assess_finish_frame(
    frame: &FinishFrame,
    declarations: &[SubjectDeclaration],
    windows: &EvidenceWindows,
) -> Result<ShotEvidence, FinishError> {
    frame.validate()?;
    if !declarations
        .iter()
        .any(|d| d.id == frame.observation.subject)
    {
        return Err(FinishError::at(
            IDENTITY_MISMATCH,
            format!(
                "the finish observation names subject {} but no declaration declares it",
                frame.observation.subject
            ),
            "subject",
        ));
    }
    let frames = vec![SubjectFrameObservation {
        shot: FIXTURE_SHOT.to_string(),
        at: frame.key.sample,
        observations: vec![frame.observation.clone()],
    }];
    Ok(assess_shot_evidence(
        FIXTURE_SHOT,
        declarations,
        &frames,
        windows,
        &frame.key.base_key(),
    ))
}

/// One sample where the finish visibility changed beyond
/// tolerance, with both evidence references.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FinishDivergence {
    /// Zero-based position in the compared series.
    pub index: usize,
    /// Shot sample both frames measure.
    pub sample: u32,
    /// Subject measured on both sides.
    pub subject: String,
    /// Isolated union pixels, baseline side.
    pub baseline_isolated_px: u32,
    /// Visible pixels, baseline side.
    pub baseline_visible_px: u32,
    /// Isolated union pixels, finish side.
    pub finish_isolated_px: u32,
    /// Visible pixels, finish side.
    pub finish_visible_px: u32,
    /// Visible share on the baseline side, %; `None` when
    /// nothing projected.
    pub baseline_pct: Option<f64>,
    /// Visible share on the finish side, %.
    pub finish_pct: Option<f64>,
    /// Evidence reference of the baseline frame.
    pub baseline_ref: String,
    /// Evidence reference of the finish frame.
    pub finish_ref: String,
}

/// Baseline-vs-finish comparison of one measured series:
/// the reused assessment's verdicts on both sides, the
/// reused representation comparison, every divergent sample
/// beyond tolerance, and the honest coverage account.
/// `certified` requires a finish `Pass`, full declared
/// coverage and no unverified effect — divergence alone
/// does not certify or decertify, only the measured
/// minimum does.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FinishComparison {
    /// Schema identifier of this summary.
    pub schema: &'static str,
    /// Baseline series verdict (reused assessment).
    pub baseline_verdict: Verdict,
    /// Finish series verdict (reused assessment).
    pub finish_verdict: Verdict,
    /// Comparison verdict: always the finish verdict, as in
    /// [`compare_representations`] — a baseline pass never
    /// inherits into the finish.
    pub verdict: Verdict,
    /// Reused proxy-vs-detailed comparison of the two
    /// series evidences.
    pub representation: RepresentationComparison,
    /// Whether any sample diverged beyond tolerance.
    pub divergent: bool,
    /// First divergent series index, when any.
    pub first_divergent_index: Option<usize>,
    /// Every divergent sample, in series order.
    pub divergences: Vec<FinishDivergence>,
    /// Samples measured on each side (equal by validation).
    pub measured_samples: usize,
    /// Declared shot coverage, when the policy declares it.
    pub required_samples: Option<u32>,
    /// Whether the measured series covers the declared
    /// interval. Without a declared interval this stays
    /// false: measured samples alone never claim a whole
    /// shot.
    pub covers_all_frames: bool,
    /// Effects declared but explicitly unverified here.
    pub unverified_effects: Vec<&'static str>,
    /// Style preference carried from the policy, reported
    /// only — it judged nothing.
    pub style_preference: Option<String>,
    /// Measured visibility minimum actually judged, copied
    /// from the declared windows. A style preference cannot
    /// change it.
    pub measured_min_visible_pct: u8,
    /// Full evidence key of every baseline frame.
    pub baseline_keys: Vec<FinishEvidenceKey>,
    /// Full evidence key of every finish frame.
    pub finish_keys: Vec<FinishEvidenceKey>,
}
impl FinishComparison {
    /// The finish failed where the baseline passed: the
    /// change the finish introduced is itself the failure.
    pub fn is_finish_only_failure(&self) -> bool {
        self.baseline_verdict == Verdict::Pass
            && self.finish_verdict == Verdict::Fail
            && self.first_divergent_index.is_some()
    }
    /// Only a fully covered, fully verified finish `Pass`
    /// certifies. Eight samples never certify 84: coverage
    /// must be declared and met, and no declared effect may
    /// stay unverified.
    pub fn certified(&self) -> bool {
        self.finish_verdict == Verdict::Pass
            && self.covers_all_frames
            && self.unverified_effects.is_empty()
    }
}

/// Compares a baseline series with a finish series sample
/// by sample. Both sides must carry the same subject, the
/// same revision, the same camera digest and the same
/// native measurement dimensions at every index; counts
/// must be physically possible. Any mismatch rejects with
/// its stable code instead of producing a comparison.
/// Judging reuses [`assess_shot_evidence`] per frame and
/// [`compare_representations`] over the series evidences.
pub fn compare_finish_series(
    baseline: &[FinishFrame],
    finish: &[FinishFrame],
    declarations: &[SubjectDeclaration],
    windows: &EvidenceWindows,
    policy: &FinishPolicy,
) -> Result<FinishComparison, FinishError> {
    if baseline.is_empty() || finish.is_empty() {
        return Err(FinishError::plain(
            INCOMPLETE_COVERAGE,
            "a finish comparison needs at least one measured sample on each side",
        ));
    }
    if baseline.len() != finish.len() {
        return Err(FinishError::at(
            INCOMPLETE_COVERAGE,
            format!(
                "the baseline measures {} samples and the finish {}: coverage must match sample by sample",
                baseline.len(),
                finish.len()
            ),
            "samples",
        ));
    }
    if !policy.tolerance_pct.is_finite() || policy.tolerance_pct < 0.0 {
        return Err(FinishError::at(
            "invalid_tolerance",
            format!(
                "the divergence tolerance {} is not a finite non-negative share",
                policy.tolerance_pct
            ),
            "tolerance_pct",
        ));
    }
    for (index, (base, fin)) in baseline.iter().zip(finish.iter()).enumerate() {
        base.validate()?;
        fin.validate()?;
        if base.observation.subject != fin.observation.subject {
            return Err(FinishError::at(
                IDENTITY_MISMATCH,
                format!(
                    "sample index {index} compares subject {} with {}",
                    base.observation.subject, fin.observation.subject
                ),
                "subject",
            ));
        }
        if base.key.revision != fin.key.revision {
            return Err(FinishError::at(
                REVISION_MISMATCH,
                format!(
                    "sample index {index} compares revision {} with {}",
                    base.key.revision, fin.key.revision
                ),
                "revision",
            ));
        }
        if base.key.camera != fin.key.camera {
            return Err(FinishError::at(
                CAMERA_MISMATCH,
                format!(
                    "sample index {index} compares camera {} with {}",
                    base.key.camera, fin.key.camera
                ),
                "camera",
            ));
        }
        if base.key.width != fin.key.width || base.key.height != fin.key.height {
            return Err(FinishError::at(
                INCOMPATIBLE_RESOLUTION,
                format!(
                    "sample index {index} compares {}x{} with {}x{} measurement dimensions",
                    base.key.width, base.key.height, fin.key.width, fin.key.height
                ),
                "resolution",
            ));
        }
        if base.key.sample != fin.key.sample {
            return Err(FinishError::at(
                IDENTITY_MISMATCH,
                format!(
                    "series index {index} compares sample {} with {}",
                    base.key.sample, fin.key.sample
                ),
                "sample",
            ));
        }
    }
    // Reused assessment, per frame so each verdict keeps its
    // own exact key, then aggregated honestly.
    let mut baseline_verdicts = Vec::with_capacity(baseline.len());
    let mut finish_verdicts = Vec::with_capacity(finish.len());
    for frame in baseline {
        baseline_verdicts.push(assess_finish_frame(frame, declarations, windows)?.verdict);
    }
    for frame in finish {
        finish_verdicts.push(assess_finish_frame(frame, declarations, windows)?.verdict);
    }
    let baseline_verdict = aggregate_verdicts(baseline_verdicts);
    let finish_verdict = aggregate_verdicts(finish_verdicts);
    // Reused representation comparison over the series.
    let series_evidence = |frames: &[FinishFrame]| {
        let observations: Vec<SubjectFrameObservation> = frames
            .iter()
            .map(|f| SubjectFrameObservation {
                shot: FIXTURE_SHOT.to_string(),
                at: f.key.sample,
                observations: vec![f.observation.clone()],
            })
            .collect();
        assess_shot_evidence(
            FIXTURE_SHOT,
            declarations,
            &observations,
            windows,
            &frames[0].key.base_key(),
        )
    };
    let representation =
        compare_representations(&series_evidence(baseline), &series_evidence(finish));
    let mut divergences = Vec::new();
    for (index, (base, fin)) in baseline.iter().zip(finish.iter()).enumerate() {
        let base_pct = base.visible_pct();
        let fin_pct = fin.visible_pct();
        let diverges = match (base_pct, fin_pct) {
            (Some(a), Some(b)) => (a - b).abs() > policy.tolerance_pct,
            (None, None) => false,
            _ => true,
        };
        if diverges {
            divergences.push(FinishDivergence {
                index,
                sample: base.key.sample,
                subject: base.observation.subject.clone(),
                baseline_isolated_px: base.observation.isolated_px,
                baseline_visible_px: base.observation.visible_px,
                finish_isolated_px: fin.observation.isolated_px,
                finish_visible_px: fin.observation.visible_px,
                baseline_pct: base_pct,
                finish_pct: fin_pct,
                baseline_ref: base.key.reference(),
                finish_ref: fin.key.reference(),
            });
        }
    }
    let measured_samples = baseline.len();
    let covers_all_frames = policy.required_samples.is_some_and(|required| {
        required > 0 && u32::try_from(measured_samples).unwrap_or(u32::MAX) >= required
    });
    let mut unverified_effects = Vec::new();
    if policy.effects.transparent {
        unverified_effects.push(UNVERIFIED_TRANSPARENCY);
    }
    if policy.effects.blur {
        unverified_effects.push(UNVERIFIED_BLUR);
    }
    if !covers_all_frames {
        unverified_effects.push(UNVERIFIED_COVERAGE);
    }
    Ok(FinishComparison {
        schema: FINISH_SCHEMA,
        baseline_verdict,
        finish_verdict,
        verdict: finish_verdict,
        first_divergent_index: divergences.first().map(|d| d.index),
        divergent: !divergences.is_empty(),
        divergences,
        measured_samples,
        required_samples: policy.required_samples,
        covers_all_frames,
        unverified_effects,
        style_preference: policy.style_preference.clone(),
        measured_min_visible_pct: windows.min_visible_pct,
        baseline_keys: baseline.iter().map(|f| f.key.clone()).collect(),
        finish_keys: finish.iter().map(|f| f.key.clone()).collect(),
        representation,
    })
}

/// An opaque caption rectangle painted over a control id
/// image (AC5): pixels inside win the `render_id`, exactly
/// as an opaque burned-in caption covers the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CaptionRect {
    /// Left edge in pixels.
    pub x: u32,
    /// Top edge in pixels.
    pub y: u32,
    /// Width in pixels (positive).
    pub width: u32,
    /// Height in pixels (positive).
    pub height: u32,
    /// Render id the caption pixels carry in the composite.
    pub render_id: u32,
}

/// Paints an opaque caption rectangle over a row-major id
/// image. The rectangle must lie inside the image; anything
/// else rejects instead of being clipped silently.
pub fn apply_opaque_caption(
    ids: &[u32],
    width: u32,
    height: u32,
    caption: &CaptionRect,
) -> Result<Vec<u32>, FinishError> {
    let expected = (u64::from(width) * u64::from(height)) as usize;
    if ids.len() != expected {
        return Err(FinishError::at(
            INCOMPATIBLE_RESOLUTION,
            format!(
                "the control image carries {} ids for a {width}x{height} surface ({expected})",
                ids.len()
            ),
            "resolution",
        ));
    }
    if caption.width == 0
        || caption.height == 0
        || caption
            .x
            .checked_add(caption.width)
            .is_none_or(|end| end > width)
        || caption
            .y
            .checked_add(caption.height)
            .is_none_or(|end| end > height)
    {
        return Err(FinishError::at(
            INVALID_RESOLUTION,
            format!(
                "the caption rectangle x{} y{} {}x{} leaves the {width}x{height} image",
                caption.x, caption.y, caption.width, caption.height
            ),
            "caption",
        ));
    }
    let mut composite = ids.to_vec();
    let stride = width as usize;
    for row in caption.y..caption.y + caption.height {
        let start = row as usize * stride + caption.x as usize;
        composite[start..start + caption.width as usize].fill(caption.render_id);
    }
    Ok(composite)
}

/// Derives the composite observation from a control id image
/// after an opaque caption: the isolated union is unchanged
/// (the subject still projects the same pixels), the visible
/// count is what remains after the caption, and the caption
/// share is named as the occluder with depth `0` — an
/// overlay pass has no scene depth, and the `0` records that
/// instead of inventing one.
pub fn composite_observation(
    pre_overlay: &SubjectObservation,
    composite_ids: &[u32],
    subject_render_id: u32,
    caption_name: &str,
) -> Result<SubjectObservation, FinishError> {
    let visible_px = composite_ids
        .iter()
        .filter(|&&id| id == subject_render_id)
        .count();
    let visible_px = u32::try_from(visible_px).unwrap_or(u32::MAX);
    if visible_px > pre_overlay.visible_px {
        return Err(FinishError::plain(
            crate::planner::evidence::IMPOSSIBLE_OBSERVATION_COUNTS,
            format!(
                "subject {} composite visible_px {visible_px} exceeds the pre-overlay visible_px {}: an opaque caption cannot reveal pixels",
                pre_overlay.subject, pre_overlay.visible_px
            ),
        ));
    }
    let caption_px = pre_overlay.visible_px - visible_px;
    let mut occluders = pre_overlay.occluders.clone();
    if caption_px > 0 {
        occluders.push(OccluderShare {
            by: caption_name.to_string(),
            px: caption_px,
            depth_cm: 0,
        });
        occluders.sort_by(|a, b| a.by.cmp(&b.by));
    }
    let observation = SubjectObservation {
        subject: pre_overlay.subject.clone(),
        isolated_px: pre_overlay.isolated_px,
        visible_px,
        clipped: pre_overlay.clipped,
        occluders,
    };
    validate_observation_counts(&observation)?;
    Ok(observation)
}

/// Builds the composite finish frame for a caption control:
/// same revision, renderer, resolution, sample, material
/// and camera as the pre-overlay frame, but representation
/// and pass move to `finish` / `overlay-composite` and the
/// digest covers the composite ids — a pre-overlay mask
/// therefore cannot certify this frame under its key.
pub fn caption_composite_frame(
    pre_overlay_ids: &[u32],
    pre_overlay_frame: &FinishFrame,
    subject_render_id: u32,
    caption: &CaptionRect,
    caption_name: &str,
) -> Result<FinishFrame, FinishError> {
    let composite_ids = apply_opaque_caption(
        pre_overlay_ids,
        pre_overlay_frame.key.width,
        pre_overlay_frame.key.height,
        caption,
    )?;
    let observation = composite_observation(
        &pre_overlay_frame.observation,
        &composite_ids,
        subject_render_id,
        caption_name,
    )?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera:finish-composite:v1");
    for id in &composite_ids {
        hasher.update(&id.to_le_bytes());
    }
    let mut key = pre_overlay_frame.key.clone();
    key.representation = "finish".to_string();
    key.pass = "overlay-composite".to_string();
    key.asset_digest = hasher.finalize().to_hex().to_string();
    let frame = FinishFrame {
        key,
        observation,
        subject_depth_cm: pre_overlay_frame.subject_depth_cm,
    };
    frame.validate()?;
    Ok(frame)
}

/// Interval whose composite coverage is unavailable: the
/// affected samples are unmeasured, never certified by the
/// pre-overlay observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct UnmeasuredInterval {
    /// First affected sample (included).
    pub start_sample: u32,
    /// Last affected sample (included).
    pub end_sample: u32,
    /// Why the interval is unmeasured.
    pub reason: &'static str,
}

/// Certification attempt for the composite of one frame:
/// the original observation is always retained unchanged;
/// when composite coverage is missing the affected interval
/// is returned as unmeasured instead of inheriting the
/// pre-overlay verdict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompositeCertification {
    /// Original pre-overlay frame, retained unchanged.
    pub original: FinishFrame,
    /// Composite frame, when coverage was available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composite: Option<FinishFrame>,
    /// Affected interval, unmeasured, when no composite
    /// coverage exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected_interval: Option<UnmeasuredInterval>,
}
impl CompositeCertification {
    /// Whether the composite was measured at all. Only then
    /// may a verdict about the composite be judged.
    pub fn composite_available(&self) -> bool {
        self.composite.is_some()
    }
}

/// Certifies the composite only from composite coverage:
/// `None` returns the affected sample range as unmeasured
/// and keeps `original` byte-identical.
pub fn certify_composite(
    original: &FinishFrame,
    composite: Option<&FinishFrame>,
    affected: (u32, u32),
) -> CompositeCertification {
    match composite {
        Some(frame) => CompositeCertification {
            original: original.clone(),
            composite: Some(frame.clone()),
            affected_interval: None,
        },
        None => CompositeCertification {
            original: original.clone(),
            composite: None,
            affected_interval: Some(UnmeasuredInterval {
                start_sample: affected.0,
                end_sample: affected.1,
                reason: COMPOSITE_COVERAGE_UNAVAILABLE,
            }),
        },
    }
}

/// Compact Director summary of a finish comparison: verdicts,
/// first divergence, coverage and unverified effects, with
/// stable notes. The Director surface consumes this summary;
/// the full keys and divergences stay in
/// [`FinishComparison`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FinishDirectorSummary {
    /// Summary schema.
    pub schema: &'static str,
    /// Baseline verdict word.
    pub baseline_verdict: &'static str,
    /// Finish verdict word.
    pub finish_verdict: &'static str,
    /// Whether the finish failed where the baseline passed.
    pub finish_only_failure: bool,
    /// First divergent series index, when any.
    pub first_divergent_index: Option<usize>,
    /// Samples measured on each side.
    pub measured_samples: usize,
    /// Declared required samples, when declared.
    pub required_samples: Option<u32>,
    /// Whether the declared interval is fully covered.
    pub covers_all_frames: bool,
    /// Whether the finish result certifies (pass, covered,
    /// nothing unverified).
    pub certified: bool,
    /// Effects explicitly unverified.
    pub unverified_effects: Vec<&'static str>,
    /// Measured minimum actually judged.
    pub measured_min_visible_pct: u8,
    /// Stable machine notes, in order.
    pub notes: Vec<&'static str>,
}

/// Builds the Director summary of one comparison.
pub fn director_summary(comparison: &FinishComparison) -> FinishDirectorSummary {
    let mut notes = Vec::new();
    if comparison.is_finish_only_failure() {
        notes.push("finish_only_failure");
    }
    if comparison.divergent {
        notes.push("visibility_diverged_beyond_tolerance");
    }
    if !comparison.covers_all_frames {
        notes.push("incomplete_frame_coverage_unverified");
    }
    for effect in &comparison.unverified_effects {
        if *effect == UNVERIFIED_TRANSPARENCY {
            notes.push("transparency_unverified");
        }
        if *effect == UNVERIFIED_BLUR {
            notes.push("blur_unverified");
        }
    }
    if comparison.style_preference.is_some() {
        notes.push("style_preference_reported_not_judged");
    }
    FinishDirectorSummary {
        schema: FINISH_SCHEMA,
        baseline_verdict: comparison.baseline_verdict.name(),
        finish_verdict: comparison.finish_verdict.name(),
        finish_only_failure: comparison.is_finish_only_failure(),
        first_divergent_index: comparison.first_divergent_index,
        measured_samples: comparison.measured_samples,
        required_samples: comparison.required_samples,
        covers_all_frames: comparison.covers_all_frames,
        certified: comparison.certified(),
        unverified_effects: comparison.unverified_effects.clone(),
        measured_min_visible_pct: comparison.measured_min_visible_pct,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_key(sample: u32, representation: &str) -> FinishEvidenceKey {
        FinishEvidenceKey {
            revision: "rev-1".to_string(),
            renderer: NATIVE_RENDERER.to_string(),
            representation: representation.to_string(),
            pass: "geometry".to_string(),
            width: u32::try_from(W).unwrap(),
            height: u32::try_from(H).unwrap(),
            sample,
            material: "concrete".to_string(),
            asset_digest: format!("digest-{sample}"),
            camera: "cam-1".to_string(),
            clock: EvidenceClock::Montage,
            origin: EvidenceOrigin::InternalGenerated,
        }
    }

    fn synthetic_frame(sample: u32, representation: &str, visible_px: u32) -> FinishFrame {
        FinishFrame {
            key: synthetic_key(sample, representation),
            observation: SubjectObservation {
                subject: FIXTURE_SUBJECT.to_string(),
                isolated_px: 10_000,
                visible_px,
                clipped: false,
                occluders: Vec::new(),
            },
            subject_depth_cm: 600,
        }
    }

    #[test]
    fn key_validation_names_every_attribution_field() {
        let mut key = synthetic_key(0, "baseline");
        assert!(key.validate().is_ok() && key.is_complete());
        key.pass.clear();
        assert_eq!(key.validate().unwrap_err().code, INCOMPLETE_ATTRIBUTION);
        assert!(!key.is_complete());
        let mut key = synthetic_key(0, "baseline");
        key.width = 0;
        assert_eq!(key.validate().unwrap_err().code, INVALID_RESOLUTION);
        let mut key = synthetic_key(0, "baseline");
        key.height = MAX_DIMENSION + 1;
        assert_eq!(key.validate().unwrap_err().code, INVALID_RESOLUTION);
        // A larger, well-formed output is admissible as a key
        // but never as assessed evidence: the reference
        // screen area must not be mixed with it.
        let mut key = synthetic_key(0, "baseline");
        key.width = 1152;
        key.height = 648;
        assert!(key.validate().is_ok());
        assert!(!key.is_native_reference());
        let frame = FinishFrame {
            key,
            observation: SubjectObservation {
                subject: FIXTURE_SUBJECT.to_string(),
                isolated_px: 10_000,
                visible_px: 10_000,
                clipped: false,
                occluders: Vec::new(),
            },
            subject_depth_cm: 600,
        };
        assert_eq!(frame.validate().unwrap_err().code, INCOMPATIBLE_RESOLUTION);
        // Representation and pass are part of the reference.
        let reference = synthetic_key(3, "finish").reference();
        assert!(
            reference.starts_with("finish/geometry/rev-1@"),
            "{reference}"
        );
        assert!(reference.contains("/576x324/s3/"), "{reference}");
    }

    #[test]
    fn impossible_counts_reject_before_judging() {
        let mut frame = synthetic_frame(0, "finish", 10_001);
        assert_eq!(
            frame.validate().unwrap_err().code,
            crate::planner::evidence::IMPOSSIBLE_OBSERVATION_COUNTS
        );
        frame.observation.visible_px = 5_000;
        frame.observation.occluders = vec![OccluderShare {
            by: "rail-1".to_string(),
            px: 5_001,
            depth_cm: 400,
        }];
        assert_eq!(
            frame.validate().unwrap_err().code,
            crate::planner::evidence::IMPOSSIBLE_OBSERVATION_COUNTS
        );
    }

    #[test]
    fn identity_revision_and_camera_mismatches_reject() {
        let declarations = vec![fixture_declaration()];
        let windows = fixture_windows();
        let baseline = vec![synthetic_frame(0, "baseline", 10_000)];
        let mut wrong_subject = synthetic_frame(0, "finish", 10_000);
        wrong_subject.observation.subject = "other".to_string();
        let err = compare_finish_series(
            &baseline,
            &[wrong_subject],
            &declarations,
            &windows,
            &FinishPolicy::default(),
        )
        .unwrap_err();
        assert_eq!(err.code, IDENTITY_MISMATCH);
        let mut wrong_revision = synthetic_frame(0, "finish", 10_000);
        wrong_revision.key.revision = "rev-2".to_string();
        let err = compare_finish_series(
            &baseline,
            &[wrong_revision],
            &declarations,
            &windows,
            &FinishPolicy::default(),
        )
        .unwrap_err();
        assert_eq!(err.code, REVISION_MISMATCH);
        let mut wrong_camera = synthetic_frame(0, "finish", 10_000);
        wrong_camera.key.camera = "cam-2".to_string();
        let err = compare_finish_series(
            &baseline,
            &[wrong_camera],
            &declarations,
            &windows,
            &FinishPolicy::default(),
        )
        .unwrap_err();
        assert_eq!(err.code, CAMERA_MISMATCH);
    }

    #[test]
    fn eight_samples_cannot_certify_eighty_four_and_style_cannot_move_the_minimum() {
        let declarations = vec![fixture_declaration()];
        let windows = fixture_windows();
        let baseline: Vec<_> = (0..8)
            .map(|s| synthetic_frame(s, "baseline", 10_000))
            .collect();
        let finish: Vec<_> = (0..8)
            .map(|s| synthetic_frame(s, "finish", 10_000))
            .collect();
        let policy = FinishPolicy {
            required_samples: Some(84),
            style_preference: Some("show-transit".to_string()),
            ..FinishPolicy::default()
        };
        let comparison =
            compare_finish_series(&baseline, &finish, &declarations, &windows, &policy).unwrap();
        assert_eq!(comparison.finish_verdict, Verdict::Pass);
        assert!(!comparison.covers_all_frames);
        assert!(!comparison.certified());
        assert!(comparison.unverified_effects.contains(&UNVERIFIED_COVERAGE));
        // The style preference is reported, never judged:
        // the measured minimum stays the declared one.
        assert_eq!(comparison.measured_min_visible_pct, 90);
        assert_eq!(comparison.style_preference.as_deref(), Some("show-transit"));
        let summary = director_summary(&comparison);
        assert!(!summary.certified);
        assert!(
            summary
                .notes
                .contains(&"style_preference_reported_not_judged")
        );
        // Same observations, no preference: same minimum.
        let plain = compare_finish_series(
            &baseline,
            &finish,
            &declarations,
            &windows,
            &FinishPolicy {
                required_samples: Some(84),
                ..FinishPolicy::default()
            },
        )
        .unwrap();
        assert_eq!(plain.measured_min_visible_pct, 90);
        assert_eq!(plain.finish_verdict, comparison.finish_verdict);
    }

    #[test]
    fn transparency_and_blur_stay_unverified_and_block_certification() {
        let declarations = vec![fixture_declaration()];
        let windows = fixture_windows();
        let baseline = vec![synthetic_frame(0, "baseline", 10_000)];
        let finish = vec![synthetic_frame(0, "finish", 10_000)];
        let policy = FinishPolicy {
            required_samples: Some(1),
            effects: FinishEffects {
                transparent: true,
                blur: true,
            },
            ..FinishPolicy::default()
        };
        let comparison =
            compare_finish_series(&baseline, &finish, &declarations, &windows, &policy).unwrap();
        assert!(comparison.covers_all_frames);
        assert_eq!(comparison.finish_verdict, Verdict::Pass);
        assert!(!comparison.certified());
        assert!(
            comparison
                .unverified_effects
                .contains(&UNVERIFIED_TRANSPARENCY)
        );
        assert!(comparison.unverified_effects.contains(&UNVERIFIED_BLUR));
    }

    #[test]
    fn missing_composite_coverage_returns_unmeasured_and_keeps_original() {
        let original = synthetic_frame(4, "baseline", 10_000);
        let kept = original.clone();
        let certification = certify_composite(&original, None, (4, 4));
        assert!(!certification.composite_available());
        assert_eq!(certification.original, kept);
        assert_eq!(original, kept, "the original observation is untouched");
        let interval = certification
            .affected_interval
            .expect("unmeasured interval");
        assert_eq!((interval.start_sample, interval.end_sample), (4, 4));
        assert_eq!(interval.reason, COMPOSITE_COVERAGE_UNAVAILABLE);
    }

    #[test]
    fn caption_outside_the_control_image_rejects() {
        let ids = vec![0u32; W * H];
        let caption = CaptionRect {
            x: (W - 4) as u32,
            y: 0,
            width: 8,
            height: 8,
            render_id: 9,
        };
        assert_eq!(
            apply_opaque_caption(&ids, W as u32, H as u32, &caption)
                .unwrap_err()
                .code,
            INVALID_RESOLUTION
        );
    }
}
