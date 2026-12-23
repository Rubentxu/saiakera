//! Full 3D rehearsal: the editable film as MP4 (SAI-014).
//!
//! A rehearsal document joins three existing pieces: the editable
//! scene with trajectories (`Assembly`, sampled on the world clock),
//! the interval montage (`film::Film`, located with `locate`) and
//! one SAI-013 camera per shot. When generating, each output frame
//! resolves into its world frame, is sampled with `rough_resolve` + `camera_at` and drawn with `draw_with`: the world
//! does not restart at cuts, only the camera changes. The scene's
//! trajectories are prepared once per validation/encoding sweep
//! (`PreparedScene`, SAI-124) and reused for every frame, with
//! results identical to the stateless per-frame resolution.
//!
//! The same per-frame computation is exposed without drawing as
//! `PreparedRehearsal`/`ResolvedSample` (SAI-145): an external
//! Rust consumer reads shot and montage/local/world indices, exact
//! supported times, the effective camera, the appearance instant
//! and id-keyed transforms — a pose query, never a visibility
//! measurement — and encoding itself now draws through that one
//! sampler path.
//!
//! A shot camera may instead declare a keyframed path
//! (`CameraMode::Path` + `ShotCamera::path`, SAI-148): bounded
//! local-time keys of eye and target sampled by
//! `camera_at_with_path` at the shot's local progress `u`, so the
//! camera radius can move inward and outward while the target
//! moves, inside the one shot and on the shot's own clock —
//! during a declared hold the world pose freezes while the
//! camera keeps travelling. Fixed, travelling, tracking and
//! orbital shots keep their endpoint reading unchanged.
//!
//! An orbital shot camera may also declare an authored orbit
//! (`ShotCamera::orbit`, SAI-149): a local-frame window with an
//! explicit signed yaw span, radius and height, sampled by
//! `camera_at_authored_orbit` at the windowed local progress,
//! endpoints held outside the move. A declared full turn then
//! survives authoring instead of collapsing to the shortest
//! arc endpoint interpolation would choose; endpoint-only
//! orbital shots keep that shortest arc unchanged.
//!
//! `guide` does not serve for this: its source is Puerto (`Film`/`Brief`
//! rendered with `render::View`) and it offers no API to inject
//! `modules` frames. This module encodes with the same publication criteria
//! as `guide` (temp next to destination, occupied destination and
//! manifest protected, hard-link publication clobbering nothing,
//! declared codec tolerance with the same constants), without
//! editing it. Cut and sample measures come from pre-codec geometry;
//! decoded video is never used to measure.
//!
//! The continuity subject is the scene's declared subject
//! resolved once through `resolve_subject` (SAI-108/120): an
//! actor identity — or a legacy instance id naming its actor —
//! measures the union of the actor's parts, its documented
//! anchor is the first resolved part
//! (`subject_anchor`, the same point an actor-identity camera
//! target anchors at), and a center ray belongs to the subject
//! when its first hit is any of the resolved parts, never only
//! an identically named instance. A sibling part therefore
//! never counts as an external occluder; only a covering
//! instance outside the actor does. Tracking and orbital
//! cameras anchor by the same reading (`camera_at` /
//! `resolve_target`): an instance-id target anchors at that
//! instance, an actor-identity target at its first part, and
//! orbital mode orbits that anchor. Explicit inspection of a
//! single part stays available outside the rehearsal through
//! the per-instance draw. A subject that does not resolve, or
//! whose anchor is not before the camera, yields no center:
//! cut samples then read as missing evidence
//! (`missing_sample` in the planner verdict), never as a
//! certified direction.
use super::{
    Assembly, AuthoredOrbit, CAMERA_INSIDE_SOLID, Camera, CameraMode, CameraPath, DUPLICATE_ID,
    INVALID_ARGUMENT, INVALID_DIMENSION, INVALID_SCENE, PreparedScene, Resolved, ResolvedCamera,
    SceneError, UNKNOWN_INSTANCE, VerticalReserve, better, camera_at, camera_at_authored_orbit,
    camera_at_with_path, camera_inside_solid, draw_with, impact, pose_digest, resolve,
    resolve_subject, resolve_target, subject_anchor, valid_id,
};
use crate::film::{
    ExactWorldPosition, FRAME_BUDGET_EXCEEDED, FRAME_OUT_OF_RANGE, Film, FrameInterval,
    Interpolation, LocalFrame, MontageFrame, Shot, ShotId, TimeFraction,
};
use crate::guide::{TOLERANCE_MAX_MEAN_ABS_ERROR, TOLERANCE_MIN_PSNR_DB};
use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};
use crate::planner::{
    CUT_DISPLACEMENT_THRESHOLD_PX, CutContinuity, CutSample, CutVerdict, ScreenPosition, assess_cut,
};
use crate::render::{Appearance, AppearanceView};
use crate::scene::{H, W};
use glam::{Mat3, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Scope of every rehearsal verdict (SAI-125): technical
/// continuity evidence only — never director approval and never
/// Film package validation. Published in the report and repeated
/// as a manifest note next to the MP4.
pub const SCOPE: &str = "Rehearsal technical evidence only: pre-codec cut \
continuity and key samples of the staged scene; it is not director \
approval and does not validate a Film package";

/// Identifier of the rehearsal document schema.
pub const SCHEMA: &str = "saiakera.ensayo.v1";
/// Identifier of the manifest schema published next to the MP4.
pub const MANIFEST_SCHEMA: &str = "saiakera.ensayo-manifest.v1";
/// The destination or the manifest already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The encoder cannot be launched (missing tool or no permission).
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// The encoder closed its input before receiving the whole sequence.
pub const ENCODER_CLOSED_EARLY: &str = "encoder_closed_early";
/// The encoder finished with error.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// I/O failure when publishing the MP4 or the manifest.
pub const IO_ERROR: &str = "io_error";

/// Camera of a rehearsal shot, with the script translation justifying it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShotCamera {
    /// Identifier of the shot; must exist in `pelicula.shots` (published v1 path).
    pub id: String,
    /// Script → parameters translation, declared per shot. It does not alter the
    /// verdict: it is the reversible documentation of the choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "nota", alias = "note")]
    pub note: Option<String>,
    /// SAI-013 camera of the shot.
    pub camera: Camera,
    /// Keyframed eye/target path of the shot (SAI-148): required
    /// exactly when `camera.mode` is `path`, rejected with every
    /// other mode. Absent on endpoint documents, which keep
    /// round-tripping unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<CameraPath>,
    /// Authored orbit of the shot (SAI-149): allowed exactly
    /// when `camera.mode` is `orbital`, rejected with every
    /// other mode and together with `path`. Absent on endpoint
    /// documents, whose orbital shots keep the shortest-arc
    /// endpoint reading and round-trip without an `orbit` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbit: Option<AuthoredOrbit>,
}

/// Rehearsal document: editable scene + montage + camera per shot.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rehearsal {
    /// Version of the document schema.
    pub version: u8,
    /// Identifier of the rehearsal.
    pub name: String,
    /// Editable scene with trajectories; its `subject` is the continuity
    /// subject and that of the samples, resolved to its actor
    /// parts (`resolve_subject`, SAI-120).
    #[serde(rename = "escena", alias = "scene")]
    pub scene: Assembly,
    /// Interval montage. Its `subject` keeps “probe”, the stable subject
    /// required by `film::validate`; its `continuity` declares the direction rule
    /// if requested. `camera_end_cm` is Puerto v1 surface and is not used
    /// in the rehearsal.
    #[serde(rename = "pelicula", alias = "film")]
    pub film: Film,
    /// One camera per montage shot, no duplicates or extras.
    #[serde(rename = "camaras", alias = "cameras")]
    pub cameras: Vec<ShotCamera>,
    /// Output frames whose poses are stored in the manifest as
    /// pre-codec evidence; out-of-range ones are rejected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "muestras", alias = "samples")]
    pub samples: Vec<u32>,
}

/// Rehearsal shot in the report and manifest, with its summarized camera.
#[derive(Clone, Debug, Serialize)]
pub struct RehearsalShot {
    /// Identifier of the shot.
    pub id: String,
    /// First output frame.
    pub start: u32,
    /// Last output frame, exclusive.
    pub end: u32,
    /// Frames of the shot.
    pub frames: u32,
    /// World frame where it starts.
    pub world_origin: u32,
    /// World frame where it ends, exclusive: the sampled interval
    /// end under a declared time mapping, identity when unmapped
    /// (SAI-114, the film clock).
    pub world_end: u32,
    /// Declared camera mode: fixed, travelling or tracking (published v1 values).
    #[serde(rename = "modo", alias = "mode")]
    pub mode: String,
    /// Declared script translation in the document, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "nota", alias = "note")]
    pub note: Option<String>,
}

/// Inclusive-exclusive range of output frames (`end` exclusive).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FrameRange {
    /// First frame of the range.
    pub start: u32,
    /// Frame after the last one of the range.
    pub end: u32,
}

/// Film coverage of a generated rehearsal (SAI-206): what was encoded,
/// what was actually measured for cut continuity, and what was not.
///
/// Every output frame is drawn and encoded (`encoded_frames` equals
/// `total_frames` on success; encoding failure publishes nothing).
/// Continuity is measured only at the sampled boundary frames around
/// each cut (last two of the previous shot, first two of the next),
/// so `sampled_ranges` names exactly the measured frames and
/// `unobserved_ranges` the encoded frames no cut sample observed:
/// an unobserved frame carries no continuity evidence, whatever its
/// neighbours show. Declared key samples (`muestras`) are poses
/// stored for evidence, listed in `key_sample_frames`; they are a
/// separate sampling from the cut samples and carry no pixel counts.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FilmCoverage {
    /// Output frames of the montage.
    pub total_frames: u32,
    /// Frames drawn and encoded (equals `total_frames` here).
    pub encoded_frames: u32,
    /// Frames with a cut sample measured pre-codec.
    pub measured_frames: u32,
    /// Merged ranges of measured cut-sample frames, in output order.
    pub sampled_ranges: Vec<FrameRange>,
    /// Merged ranges of encoded frames with no cut sample.
    pub unobserved_ranges: Vec<FrameRange>,
    /// Declared key-sample frames stored in the manifest, in order.
    pub key_sample_frames: Vec<u32>,
}

/// Merges sorted measured frames into ranges and complements them
/// against `[0, total)` (SAI-206): only measured frames appear as
/// sampled; everything else is reported unobserved, never inferred.
fn film_coverage(
    total_frames: u32,
    encoded_frames: u32,
    measured: &BTreeSet<u32>,
    key_sample_frames: &[u32],
) -> FilmCoverage {
    let mut sampled_ranges: Vec<FrameRange> = Vec::new();
    for &frame in measured {
        match sampled_ranges.last_mut() {
            Some(range) if range.end == frame => range.end = frame + 1,
            _ => sampled_ranges.push(FrameRange {
                start: frame,
                end: frame + 1,
            }),
        }
    }
    let mut unobserved_ranges: Vec<FrameRange> = Vec::new();
    let mut cursor = 0u32;
    for range in &sampled_ranges {
        if range.start > cursor {
            unobserved_ranges.push(FrameRange {
                start: cursor,
                end: range.start,
            });
        }
        cursor = cursor.max(range.end);
    }
    if cursor < total_frames {
        unobserved_ranges.push(FrameRange {
            start: cursor,
            end: total_frames,
        });
    }
    FilmCoverage {
        total_frames,
        encoded_frames,
        measured_frames: measured.len() as u32,
        sampled_ranges,
        unobserved_ranges,
        key_sample_frames: key_sample_frames.to_vec(),
    }
}

/// Report of a generated rehearsal: destination, manifest and cut verdicts.
///
/// Three readings stay independent here (SAI-206): this report's
/// `required_cut_passed` judges only required cut continuity — it is
/// false if any cut with required direction reverses (indeterminate
/// does not block the rehearsal; it stays judged in `cuts`, with its
/// reason) — while `film_coverage` states which frames were measured
/// and which were not. Neither reading includes the separate static
/// preview visibility of the top-level `modules` report, whose pixel
/// counts come from the scene (base) camera, whereas the pixel counts
/// inside `cuts[].samples` come from each shot camera's pre-codec
/// draw at that sampled montage frame. The published v1 field
/// `passed` is kept as a compatible alias of `required_cut_passed`;
/// consumers that need the exit signal of the `modules` command in
/// movie mode must read the top-level `exit_passed` (identical to
/// `required_cut_passed` in this mode), never a static measurement.
#[derive(Clone, Debug, Serialize)]
pub struct RehearsalReport {
    /// Identifier of the rehearsal document schema generated from;
    /// the published manifest carries its own schema.
    pub schema: &'static str,
    /// Identifier of the rehearsal.
    #[serde(rename = "ensayo", alias = "rehearsal")]
    pub rehearsal: String,
    /// Path of the published MP4.
    #[serde(rename = "pelicula", alias = "film")]
    pub film: String,
    /// Path of the published manifest.
    pub manifest: String,
    /// Frames per second of the encoding (integer montage rate).
    pub fps: u16,
    /// Output frames.
    pub frames: u32,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Duration in seconds (`frames / fps`).
    pub duration_seconds: f64,
    /// Whether no cut with required direction reverses (published
    /// v1 field; compatible alias of `required_cut_passed`).
    pub passed: bool,
    /// Required cut continuity verdict (SAI-206): the same truth as
    /// `passed`, named for its own reading. False only when a cut
    /// with required direction reverses; indeterminate cuts keep
    /// their reason in `cuts` and do not block.
    pub required_cut_passed: bool,
    /// Film coverage (SAI-206): encoded frames, measured cut-sample
    /// ranges and unobserved ranges. Coverage is evidence about
    /// observation, not a verdict: it never upgrades an unobserved
    /// frame to measured.
    pub film_coverage: FilmCoverage,
    /// Continuity subject: the editable scene's `subject`.
    #[serde(rename = "sujeto", alias = "subject")]
    pub subject: String,
    /// Rehearsal shots, in output order.
    pub shots: Vec<RehearsalShot>,
    /// Continuity of each neighboring cut, measured before the codec.
    #[serde(rename = "cortes", alias = "cuts")]
    pub cuts: Vec<CutContinuity>,
    /// Readable warnings of reversed cuts, with shot and frames.
    #[serde(rename = "avisos", alias = "warnings")]
    pub warnings: Vec<String>,
    /// Scope by artifact (SAI-125): what this verdict checks and
    /// what it does not check. Always [`SCOPE`].
    pub scope: &'static str,
}

/// Correspondence of an output frame with its shot and clocks.
#[derive(Clone, Debug, Serialize)]
struct FrameAttribution {
    frame: u32,
    shot: String,
    local_frame: u32,
    world_frame: u32,
    output_time: f64,
    world_time: f64,
}

/// Shot in the manifest, with the camera declared as is.
#[derive(Clone, Debug, Serialize)]
struct ManifestShot {
    id: String,
    start: u32,
    end: u32,
    frames: u32,
    world_origin: u32,
    world_end: u32,
    #[serde(rename = "modo", alias = "mode")]
    mode: String,
    target_actor: Option<String>,
    eye: [f32; 3],
    eye_end: Option<[f32; 3]>,
    target: [f32; 3],
    /// Declared keyframed path, as in the document (SAI-148);
    /// absent on endpoint shots.
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<CameraPath>,
    /// Declared authored orbit, as in the document (SAI-149);
    /// absent on endpoint shots.
    #[serde(skip_serializing_if = "Option::is_none")]
    orbit: Option<AuthoredOrbit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    up: Option<[f32; 3]>,
    fov_deg: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "nota", alias = "note")]
    note: Option<String>,
}

/// World position of an instance in a key sample.
#[derive(Clone, Debug, Serialize)]
struct SamplePosition {
    id: String,
    #[serde(rename = "mundo", alias = "world")]
    world: [f32; 3],
}

/// Pre-codec key sample: world poses and subject screen.
#[derive(Clone, Debug, Serialize)]
struct KeySample {
    frame: u32,
    shot: String,
    world_frame: u32,
    #[serde(rename = "posiciones", alias = "positions")]
    positions: Vec<SamplePosition>,
    #[serde(rename = "sujeto_pantalla_px", alias = "subject_screen_px")]
    subject_screen_px: Option<[f32; 2]>,
}

/// Manifest published next to the rehearsal MP4.
#[derive(Clone, Debug, Serialize)]
struct Manifest {
    schema: &'static str,
    #[serde(rename = "ensayo", alias = "rehearsal")]
    rehearsal: String,
    #[serde(rename = "escena", alias = "scene")]
    scene: String,
    #[serde(rename = "pelicula", alias = "film")]
    film: String,
    fps: u16,
    width: usize,
    height: usize,
    frames: u32,
    duration_seconds: f64,
    codec: CodecInfo,
    shots: Vec<ManifestShot>,
    frame_attribution: Vec<FrameAttribution>,
    #[serde(rename = "cortes", alias = "cuts")]
    cuts: Vec<CutContinuity>,
    #[serde(rename = "muestras_clave", alias = "key_samples")]
    key_samples: Vec<KeySample>,
    #[serde(rename = "avisos", alias = "warnings")]
    warnings: Vec<String>,
    #[serde(rename = "notas", alias = "notes")]
    notes: Vec<String>,
    /// Finish receipt (SAI-219): requested look vs the
    /// pass effectively applied at encode time, the
    /// artifact digest sealing the published MP4 and the
    /// evidence scope of the claim. Sealed after encoding,
    /// before publication; decoded-interval credit is
    /// verified separately (`crate::finish`), never by
    /// this receipt alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    finish_receipt: Option<crate::finish::FinishReceipt>,
}

#[derive(Clone, Debug, Serialize)]
struct CodecInfo {
    name: &'static str,
    preset: &'static str,
    crf: u8,
    pixel_format: &'static str,
    tolerance: Tolerance,
}

#[derive(Clone, Debug, Serialize)]
struct Tolerance {
    metric: &'static str,
    max_mean_abs_error: f64,
    min_psnr_db: f64,
    note: &'static str,
}

fn film_to_assembly(e: crate::film::FilmError, path: &str) -> SceneError {
    SceneError::with_path(e.code, e.message, path.to_string())
}

impl Rehearsal {
    /// Validates the whole document before encoding any frame:
    /// scene, montage, one camera per shot and healthy cameras at both
    /// ends of their shot (outside solids and without degenerating the target).
    pub fn validate(&self) -> Result<(), SceneError> {
        if self.version != 1 {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "Only version 1 of the rehearsal is admitted",
                "version",
            ));
        }
        if !valid_id(&self.name) {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "Incorrect rehearsal identifier",
                "name",
            ));
        }
        self.scene.validate()?;
        self.film
            .validate()
            .map_err(|e| film_to_assembly(e, "pelicula"))?;
        if self.film.frame_rate.is_some() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The rehearsal encodes at an integer rate: declare `pelicula.fps` without `frame_rate` (published v1 paths)",
                "pelicula.frame_rate",
            ));
        }
        // One validated shot clock (SAI-114): the rehearsal resolves
        // stored movement at integer world frames (`resolve_at`), so
        // a `linear` mapping's exact fractional position has no
        // rehearsal reading. Reject it here instead of silently
        // flooring to the sampled frame; `hold`/`nearest` declare
        // integer samples and keep working.
        for (index, shot) in self.film.shots.iter().enumerate() {
            if shot
                .time_mapping()
                .is_some_and(|mapping| mapping.interpolation == Interpolation::Linear)
            {
                return Err(SceneError::with_path(
                    INVALID_SCENE,
                    format!(
                        "Shot {} declares a linear time mapping; rehearsal sampling \
                         is integer world frames and cannot read the exact \
                         fractional position — declare hold or nearest instead",
                        shot.id
                    ),
                    format!("pelicula.shots[{index}].time_mapping.interpolation"),
                ));
            }
        }
        let mut declared_ids: BTreeSet<&str> = BTreeSet::new();
        for (i, shot_cam) in self.cameras.iter().enumerate() {
            if !declared_ids.insert(shot_cam.id.as_str()) {
                return Err(SceneError::with_path(
                    DUPLICATE_ID,
                    format!("Camera of shot {} is duplicated", shot_cam.id),
                    format!("camaras[{i}].id"),
                ));
            }
        }
        for shot in &self.film.shots {
            if !declared_ids.contains(shot.id.as_str()) {
                return Err(SceneError::with_path(
                    INVALID_SCENE,
                    format!("Shot {} declares no camera in the rehearsal", shot.id),
                    "camaras",
                ));
            }
        }
        for shot_cam in &self.cameras {
            if !self.film.shots.iter().any(|s| s.id == shot_cam.id) {
                let i = self
                    .cameras
                    .iter()
                    .position(|p| p.id == shot_cam.id)
                    .expect("declared shot");
                return Err(SceneError::with_path(
                    INVALID_SCENE,
                    format!("Camera {} corresponds to no montage shot", shot_cam.id),
                    format!("camaras[{i}].id"),
                ));
            }
        }
        // Camera targets resolve against the scene's resolved
        // subjects (SAI-120): an actor identity names its parts
        // exactly as `Assembly::validate` admits it, instead of
        // requiring an instance with that literal id.
        let resolved_scene = resolve(&self.scene);
        // Trajectories are prepared once for the whole validation
        // sweep (SAI-124): every shot's endpoints sample the same
        // immutable keys instead of re-preparing per endpoint.
        let prepared = PreparedScene::new(&self.scene);
        for (i, shot_cam) in self.cameras.iter().enumerate() {
            let shot = self
                .film
                .shots
                .iter()
                .find(|s| s.id == shot_cam.id)
                .expect("coverage checked above");
            self.validate_camera(i, shot_cam, shot, &resolved_scene, &prepared)?;
        }
        for (i, frame) in self.samples.iter().enumerate() {
            if *frame >= self.film.frames() {
                return Err(SceneError::with_path(
                    INVALID_ARGUMENT,
                    format!(
                        "Sample {frame} is outside the montage of {} frames",
                        self.film.frames()
                    ),
                    format!("muestras[{i}]"),
                ));
            }
        }
        Ok(())
    }

    /// Validates a shot camera: domain, mode coherence, known
    /// target actor and eye outside solids at the shot's ends —
    /// at every declared key for a path camera (SAI-148).
    fn validate_camera(
        &self,
        i: usize,
        shot_cam: &ShotCamera,
        shot: &Shot,
        resolved_scene: &[Resolved],
        prepared: &PreparedScene,
    ) -> Result<(), SceneError> {
        let base = format!("camaras[{i}].camera");
        let cam = &shot_cam.camera;
        if !(1.0..=120.0).contains(&cam.fov_deg) {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The field of view is not valid",
                format!("{base}.fov_deg"),
            ));
        }
        let finitas = cam
            .eye
            .iter()
            .chain(cam.target.iter())
            .all(|v| v.is_finite())
            && cam
                .eye_end
                .is_none_or(|fin| fin.iter().all(|v| v.is_finite()))
            && cam.up.is_none_or(|up| up.iter().all(|v| v.is_finite()));
        if !finitas {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "The camera has no valid position",
                base.clone(),
            ));
        }
        // Path coherence (SAI-148): the keys belong to path mode
        // alone. A path target is declared per key — never the
        // base target, never an actor, never the origin.
        if cam.mode == CameraMode::Path {
            if shot_cam.path.is_none() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "Path mode needs its keys in path",
                    format!("camaras[{i}].path"),
                ));
            }
            if cam.eye_end.is_some() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "A path camera does not declare an end extreme",
                    format!("{base}.eye_end"),
                ));
            }
            if cam.target_actor.is_some() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "A path camera declares its target per key, not in target_actor",
                    format!("{base}.target_actor"),
                ));
            }
        } else if shot_cam.path.is_some() {
            return Err(SceneError::with_path(
                INVALID_DIMENSION,
                "Camera path keys belong to path mode; this camera declares another mode",
                format!("camaras[{i}].path"),
            ));
        }
        // Authored-orbit coherence (SAI-149): the declaration
        // belongs to orbital mode alone, rules the target itself
        // (never the base `target_actor`) and replaces the
        // endpoint pair, so `eye_end` is surplus with it. An
        // authored orbit and a camera path never rule one shot.
        if shot_cam.orbit.is_some() {
            let orbit_path = format!("camaras[{i}].orbit");
            if shot_cam.path.is_some() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "An authored orbit and a camera path cannot both rule one shot",
                    orbit_path,
                ));
            }
            if cam.mode != CameraMode::Orbital {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "An authored orbit belongs to orbital mode; this camera declares another mode",
                    orbit_path,
                ));
            }
            if cam.eye_end.is_some() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "An authored-orbit camera does not declare an end extreme",
                    format!("{base}.eye_end"),
                ));
            }
            if cam.target_actor.is_some() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "An authored orbit declares its target in orbit, not in target_actor",
                    format!("{base}.target_actor"),
                ));
            }
        }
        match cam.mode {
            CameraMode::Fixed if cam.eye_end.is_some() => {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "A fixed camera does not declare an end extreme",
                    format!("{base}.eye_end"),
                ));
            }
            CameraMode::Orbital if cam.eye_end.is_none() && shot_cam.orbit.is_none() => {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "Orbital needs an end extreme in eye_end",
                    format!("{base}.eye_end"),
                ));
            }
            CameraMode::Travelling if cam.eye_end.is_none() => {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    "Travelling needs an end extreme in eye_end",
                    format!("{base}.eye_end"),
                ));
            }
            CameraMode::Tracking => {
                if cam.eye_end.is_none() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Tracking needs an end extreme in eye_end",
                        format!("{base}.eye_end"),
                    ));
                }
                if cam.target_actor.is_none() {
                    return Err(SceneError::with_path(
                        INVALID_DIMENSION,
                        "Tracking needs a target actor in target_actor",
                        format!("{base}.target_actor"),
                    ));
                }
            }
            _ => {}
        }
        if let Some(path) = &shot_cam.path {
            path.validate(&format!("camaras[{i}].path"))?;
        }
        // Authored orbit (SAI-149): its own bounds first (window
        // shape, span, radius, elevation), then membership of
        // the window in this shot's local interval — the shot
        // owns the interval, so only here can an `until` past
        // the last local frame be named — and its anchor actor
        // under the same reading as a camera `target_actor`.
        if let Some(orbit) = &shot_cam.orbit {
            let orbit_path = format!("camaras[{i}].orbit");
            orbit.validate(&orbit_path)?;
            if orbit.until > shot.frame_count() {
                return Err(SceneError::with_path(
                    INVALID_DIMENSION,
                    format!(
                        "The authored orbit window ends at local frame {} past the shot's {} frames",
                        orbit.until,
                        shot.frame_count()
                    ),
                    format!("{orbit_path}.until"),
                ));
            }
            if let Some(actor) = &orbit.target_actor
                && (!valid_id(actor) || resolve_subject(resolved_scene, actor).is_none())
            {
                return Err(SceneError::with_path(
                    UNKNOWN_INSTANCE,
                    format!("The scene does not declare target actor {actor}"),
                    format!("{orbit_path}.target_actor"),
                ));
            }
        }
        if let Some(actor) = &cam.target_actor
            && (!valid_id(actor) || resolve_subject(resolved_scene, actor).is_none())
        {
            return Err(SceneError::with_path(
                UNKNOWN_INSTANCE,
                format!("The scene does not declare target actor {actor}"),
                format!("{base}.target_actor"),
            ));
        }
        // Camera endpoints on the film clock (SAI-114): the first
        // and last local frames read through the shot's validated
        // mapping, not the identity shift from `world_origin`. The
        // camera progress `u` stays local (0 at the first local
        // frame, 1 at the last); only the sampled world pose moves.
        let frames = shot.frame_count();
        let endpoints: Vec<(u32, f32)> = if frames == 0 {
            Vec::new()
        } else {
            let first = shot.world_of_local(LocalFrame(0));
            let last = shot.world_of_local(LocalFrame(frames - 1));
            match (first, last) {
                (Some(first), Some(last)) => vec![(first.get(), 0.0f32), (last.get(), 1.0f32)],
                _ => {
                    let index = self
                        .film
                        .shots
                        .iter()
                        .position(|s| s.id == shot.id)
                        .unwrap_or(usize::MAX);
                    return Err(SceneError::with_path(
                        INVALID_SCENE,
                        format!(
                            "Shot {}'s time mapping does not resolve its endpoint frames",
                            shot.id
                        ),
                        format!("pelicula.shots[{index}].time_mapping"),
                    ));
                }
            }
        };
        // Path cameras are certified at every key before drawing
        // (SAI-148): the key eye outside solids at the world pose
        // its local time reads, and the keyed camera healthy there.
        if cam.mode == CameraMode::Path {
            if frames == 0 {
                return Ok(());
            }
            let path = shot_cam.path.as_ref().expect("coherence checked above");
            for (k, key) in path.keys.iter().enumerate() {
                let local = ((key.u * (frames - 1) as f32).round() as u32).min(frames - 1);
                let world = match shot.world_of_local(LocalFrame(local)) {
                    Some(world) => world,
                    None => {
                        let index = self
                            .film
                            .shots
                            .iter()
                            .position(|s| s.id == shot.id)
                            .unwrap_or(usize::MAX);
                        return Err(SceneError::with_path(
                            INVALID_SCENE,
                            format!(
                                "Shot {}'s time mapping does not resolve key {}'s frame",
                                shot.id, k
                            ),
                            format!("pelicula.shots[{index}].time_mapping"),
                        ));
                    }
                };
                let resolved = prepared.resolve_at(world.get());
                if let Some(id) = camera_inside_solid(glam::Vec3::from_array(key.eye), &resolved) {
                    return Err(SceneError::with_path(
                        CAMERA_INSIDE_SOLID,
                        format!("The camera is inside {id} at key {k}"),
                        format!("camaras[{i}].path.keys[{k}].eye"),
                    ));
                }
                camera_at_with_path(cam, path, &resolved, key.u).map_err(|e| {
                    SceneError::with_path(e.code, e.message, format!("camaras[{i}].path.keys[{k}]"))
                })?;
            }
            return Ok(());
        }
        // Authored-orbit cameras are certified across the move
        // before drawing (SAI-149): the windowed camera healthy
        // (outside solids, gaze off its viewpoint) at the start,
        // quarter turns, midpoint and end, each at the world
        // pose its local frame reads — the hold frames outside
        // the window repeat the end poses, never new evidence.
        if let Some(orbit) = &shot_cam.orbit {
            for fraction in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
                let local =
                    orbit.from + ((orbit.until - orbit.from) as f32 * fraction).round() as u32;
                let world_local = local.min(frames - 1);
                let world = match shot.world_of_local(LocalFrame(world_local)) {
                    Some(world) => world,
                    None => {
                        let index = self
                            .film
                            .shots
                            .iter()
                            .position(|s| s.id == shot.id)
                            .unwrap_or(usize::MAX);
                        return Err(SceneError::with_path(
                            INVALID_SCENE,
                            format!(
                                "Shot {}'s time mapping does not resolve authored orbit frame {}",
                                shot.id, local
                            ),
                            format!("pelicula.shots[{index}].time_mapping"),
                        ));
                    }
                };
                let resolved = prepared.resolve_at(world.get());
                camera_at_authored_orbit(orbit, cam, &resolved, local).map_err(|e| {
                    SceneError::with_path(e.code, e.message, format!("camaras[{i}].orbit"))
                })?;
            }
            return Ok(());
        }
        for (frame, u) in endpoints {
            let resolved = prepared.resolve_at(frame);
            let mut ojos: Vec<([f32; 3], &str)> = vec![(cam.eye, "eye")];
            if let Some(fin) = cam.eye_end {
                ojos.push((fin, "eye_end"));
            }
            for (ojo, field) in &ojos {
                if let Some(id) = camera_inside_solid(glam::Vec3::from_array(*ojo), &resolved) {
                    return Err(SceneError::with_path(
                        CAMERA_INSIDE_SOLID,
                        format!("The camera is inside {id} at frame {frame}"),
                        format!("{base}.{field}"),
                    ));
                }
            }
            camera_at(cam, &resolved, u)
                .map_err(|e| SceneError::with_path(e.code, e.message, base.clone()))?;
        }
        Ok(())
    }

    /// Declared camera for a montage shot.
    fn camera_of(&self, id: &str) -> &Camera {
        self.cameras
            .iter()
            .find(|p| p.id == id)
            .map(|p| &p.camera)
            .expect("validate guarantees one camera per shot")
    }

    /// Effective continuity rule: the montage's, or free direction with
    /// the default threshold if the montage declares none.
    fn continuity_rule(&self) -> (bool, f32) {
        match &self.film.continuity {
            Some(rule) => (rule.preserve_direction, rule.min_displacement_px),
            None => (false, CUT_DISPLACEMENT_THRESHOLD_PX),
        }
    }
}

/// Largest chunk a bounded resolved-sample sweep may hold at once
/// (SAI-145): the same 256-frame bound the film clock-range
/// reading uses (`film::MAX_CLOCK_RANGE_FRAMES`). A chunked sweep
/// retains at most this many samples; the range itself may span
/// the whole montage, delivered chunk by chunk.
pub const MAX_SAMPLE_CHUNK_FRAMES: u32 = 256;

/// One instance transform inside a [`ResolvedSample`] (SAI-145):
/// the pose facts keyed by stable instance id, with no shape or
/// mesh data — sampling never clones a mesh per sample.
#[derive(Clone, Debug)]
pub struct SampleTransform {
    /// Local translation in the parent space (meters): the
    /// trajectory/clip sample of this frame, or the declared
    /// `position` in a static pose.
    pub local: Vec3,
    /// World position of the instance origin: the image of its
    /// local origin under the composed world affine.
    pub world: Vec3,
    /// Linear part of the composed world affine (rotation with
    /// scale); identity for legacy translation-only nodes.
    pub world_linear: Mat3,
    /// Declared pivot offset (meters), zero when undeclared. The
    /// pivot point is invariant under this node's own
    /// rotation/scale: it lands at `position + pivot` in parent
    /// space (SAI-070).
    pub pivot: Vec3,
    /// Parent instance id, if any.
    pub parent: Option<String>,
    /// Semantic actor identity (the declared `actor`, or the
    /// instance id when none is declared).
    pub actor: String,
    /// Declared part name within the actor, if any.
    pub part: Option<String>,
}
impl SampleTransform {
    /// Composed world affine of this instance.
    pub fn world_affine(&self) -> super::Affine3 {
        super::Affine3 {
            linear: self.world_linear,
            translation: self.world,
        }
    }
    /// World position of the declared pivot point.
    pub fn pivot_world(&self) -> Vec3 {
        self.world_affine().apply_point(self.pivot)
    }
}

/// Effective shot camera of a [`ResolvedSample`] (SAI-145): the
/// camera `camera_at` resolved for this frame's shot at its
/// progress `u`, restated for consumers that must not rasterize
/// to learn where the shot is looking from.
#[derive(Clone, Copy, Debug)]
pub struct EffectiveCamera {
    /// Camera position in meters.
    pub eye: Vec3,
    /// Direction the camera looks toward (unit).
    pub forward: Vec3,
    /// Horizontal camera axis (unit).
    pub right: Vec3,
    /// Vertical camera axis (unit): the declared `up` gathered
    /// through the documented reserve order when it cannot serve.
    pub up: Vec3,
    /// Resolved target point in meters: the keyed target at this
    /// instant on a path shot (SAI-148), else the `target_actor`
    /// anchor at this instant when declared (instance or first
    /// actor part), else the declared point `target`.
    pub target: Vec3,
    /// Vertical field of view in degrees, as declared on the
    /// shot camera.
    pub fov_deg: f32,
    /// Tangent of half the vertical field of view — the `k` the
    /// drawing projection uses.
    pub k: f32,
    /// Vertical effectively used: declared or reserve.
    pub vertical: VerticalReserve,
}
impl EffectiveCamera {
    fn from_resolved(resolved: &ResolvedCamera, fov_deg: f32, target: Vec3) -> Self {
        Self {
            eye: resolved.eye,
            forward: resolved.forward,
            right: resolved.right,
            up: resolved.up,
            target,
            fov_deg,
            k: resolved.k,
            vertical: resolved.vertical,
        }
    }
}

/// One resolved rehearsal sample (SAI-145): everything an
/// external Rust consumer needs to inspect a montage frame
/// without images or encoding — which shot it is, where it sits
/// on the montage/local/world clocks, its exact supported times,
/// the effective shot camera, the appearance instant the encoder
/// would use for this world frame, and the transforms keyed by
/// stable instance id. A pose query, never a visibility
/// measurement: no raster is drawn and no coverage is claimed;
/// measuring visibility stays `draw_with`'s job on the same
/// `resolved` vec this struct carries.
#[derive(Clone, Debug)]
pub struct ResolvedSample {
    /// Shot the frame belongs to.
    pub shot: ShotId,
    /// Frame on the assembly (montage/output) clock.
    pub montage_frame: u32,
    /// Frame inside the shot, on its local clock.
    pub local_frame: u32,
    /// World frame whose pose is sampled, under the shot's
    /// declared time mapping when it has one.
    pub world_frame: u32,
    /// Exact rational world position this frame reads under the
    /// shot's time mapping: present only on mapped shots, as in
    /// `film::FrameQuery`. Rehearsal sampling reads the sampled
    /// integer frame under `hold`/`nearest`; a `linear` mapping
    /// is rejected explicitly instead of being floored.
    pub world_exact: Option<ExactWorldPosition>,
    /// Exact start instant of the montage frame (reduced
    /// fraction, seconds at the film rate).
    pub montage_time: TimeFraction,
    /// Exact start instant of the sampled world frame.
    pub world_time: TimeFraction,
    /// `montage_time` in seconds (`to_f64`, display only).
    pub montage_time_seconds: f64,
    /// `world_time` in seconds (`to_f64`, display only).
    pub world_time_seconds: f64,
    /// Camera progress inside the shot: `0` at its first local
    /// frame, `1` at its last (the `u` the encoder feeds
    /// `camera_at`; `0` for a single-frame shot).
    pub camera_u: f32,
    /// Effective shot camera at `camera_u`.
    pub camera: EffectiveCamera,
    /// The same camera as the drawing surface consumes it
    /// (`draw_with`, `cut_sample`), for consumers that continue
    /// to measurement without recomputing it.
    pub resolved_camera: ResolvedCamera,
    /// Appearance the encoder would grade this frame with: the
    /// caller's base appearance with its instant advanced to
    /// this world frame (`base.instant + world_frame / fps`).
    pub appearance: Appearance,
    /// `appearance.instant`, restated for clock-only consumers.
    pub appearance_instant: f32,
    /// Transforms keyed by stable instance id, in id order.
    pub transforms: BTreeMap<String, SampleTransform>,
    /// The full resolution of the scene at `world_frame`, in
    /// declaration order — the identical vec the rehearsal
    /// encoder draws from, so pose queries and encoding can
    /// never diverge.
    pub resolved: Vec<Resolved>,
    /// Blake3 hex digest of the pose only (see
    /// `modules::pose_digest`): camera edits preserve it, any
    /// transform change rotates it, and seeking in any order
    /// reproduces it.
    pub pose_digest: String,
}
impl ResolvedSample {
    /// The same frame on the assembly (montage) clock, typed.
    pub fn montage(&self) -> MontageFrame {
        MontageFrame(self.montage_frame)
    }
    /// The same frame on the shot's local clock, typed.
    pub fn local(&self) -> LocalFrame {
        LocalFrame(self.local_frame)
    }
    /// The same frame on the world clock, typed.
    pub fn world(&self) -> crate::film::WorldFrame {
        crate::film::WorldFrame(self.world_frame)
    }
    /// Transform of one instance by its stable id.
    pub fn transform(&self, instance: &str) -> Option<&SampleTransform> {
        self.transforms.get(instance)
    }
}

/// A rehearsal whose scene is prepared once for pose queries
/// (SAI-145): the immutable [`PreparedScene`] of SAI-124 plus the
/// shot cameras and declared pivots indexed once, so every sample
/// — in any order, across cuts and freezes — reuses the same
/// preparation and the same resolution path as encoding
/// (`locate` + checked prepared resolution + `camera_at`), bound
/// to the caller's [`OperationContext`] when one is supplied.
/// Seeking never mutates the document: validation, revision and
/// any selected take read identically before and after a sweep.
/// Preparation is counted separately from steady sampling
/// ([`PreparedRehearsal::preparation_count`] stays `1` for the
/// life of this value; [`PreparedRehearsal::samples_resolved`]
/// counts the pose queries it serves).
pub struct PreparedRehearsal<'a> {
    doc: &'a Rehearsal,
    prepared: PreparedScene<'a>,
    cameras: BTreeMap<&'a str, &'a Camera>,
    paths: BTreeMap<&'a str, &'a CameraPath>,
    orbits: BTreeMap<&'a str, &'a AuthoredOrbit>,
    pivots: BTreeMap<&'a str, Vec3>,
    preparations: u64,
    samples_resolved: AtomicU64,
}
impl<'a> PreparedRehearsal<'a> {
    /// Prepares the scene's trajectories and indexes the shot
    /// cameras and pivots once. Like [`PreparedScene::new`] this
    /// is infallible and validates nothing; the sampling methods
    /// reject the unsupported shapes explicitly (rational frame
    /// rate, `linear` time mapping, unevaluable articulation)
    /// instead of silently sampling around them, and
    /// [`Rehearsal::validate`] remains the whole-document gate.
    pub fn new(doc: &'a Rehearsal) -> Self {
        Self {
            prepared: PreparedScene::new(&doc.scene),
            cameras: doc
                .cameras
                .iter()
                .map(|c| (c.id.as_str(), &c.camera))
                .collect(),
            paths: doc
                .cameras
                .iter()
                .filter_map(|c| c.path.as_ref().map(|p| (c.id.as_str(), p)))
                .collect(),
            orbits: doc
                .cameras
                .iter()
                .filter_map(|c| c.orbit.as_ref().map(|o| (c.id.as_str(), o)))
                .collect(),
            pivots: doc
                .scene
                .instances
                .iter()
                .map(|i| {
                    (
                        i.id.as_str(),
                        i.transform.map_or(Vec3::ZERO, |t| t.pivot_vec()),
                    )
                })
                .collect(),
            doc,
            preparations: 1,
            samples_resolved: AtomicU64::new(0),
        }
    }

    /// The rehearsal document this sampler reads (never mutated).
    pub fn document(&self) -> &'a Rehearsal {
        self.doc
    }

    /// How many times the immutable scene was prepared: exactly
    /// once, in [`PreparedRehearsal::new`], per sweep.
    pub fn preparation_count(&self) -> u64 {
        self.preparations
    }

    /// Pose queries resolved so far by this sampler — the steady
    /// sampling counter, kept apart from preparation.
    pub fn samples_resolved(&self) -> u64 {
        self.samples_resolved.load(Ordering::Relaxed)
    }

    /// Samples one montage frame (typed clock): the shot, its
    /// three indices, exact supported times, effective camera,
    /// appearance instant and id-keyed transforms, with no image
    /// drawn and no visibility measured.
    pub fn sample_montage(&self, montage: MontageFrame) -> Result<ResolvedSample, SceneError> {
        self.sample_core(montage, &Appearance::no_effects(), None)
    }

    /// [`PreparedRehearsal::sample_montage`] on the v1 primitive
    /// montage index.
    pub fn sample(&self, montage: u32) -> Result<ResolvedSample, SceneError> {
        self.sample_montage(MontageFrame(montage))
    }

    /// [`PreparedRehearsal::sample`] charging the preparation and
    /// the resolution to the shared operation context: a
    /// cancelled token or an exhausted budget fails with the
    /// operation's stable code and publishes no sample.
    pub fn sample_with_context(
        &self,
        montage: u32,
        ctx: &OperationContext,
    ) -> Result<ResolvedSample, SceneError> {
        self.sample_core(MontageFrame(montage), &Appearance::no_effects(), Some(ctx))
    }

    /// Typed sample bound to a shared operation context and a
    /// base appearance whose instant advances to the sampled
    /// world frame — the exact computation the encoder performs
    /// per frame, without drawing.
    pub fn sample_montage_with_context(
        &self,
        montage: MontageFrame,
        ctx: &OperationContext,
        appearance: &Appearance,
    ) -> Result<ResolvedSample, SceneError> {
        self.sample_core(montage, appearance, Some(ctx))
    }

    /// The one resolution path every sampler entry point shares:
    /// explicit support checks first (integer rate, integer world
    /// sampling), then `locate`, checked prepared resolution at
    /// the sampled world frame, and `camera_at` at the shot's
    /// local progress — identical to the encoder's per-frame
    /// computation, never a second pose model.
    fn sample_core(
        &self,
        montage: MontageFrame,
        appearance: &Appearance,
        ctx: Option<&OperationContext>,
    ) -> Result<ResolvedSample, SceneError> {
        let film = &self.doc.film;
        if film.frame_rate.is_some() {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The rehearsal sampler reads an integer fps rate: declare `pelicula.fps` \
                 without `frame_rate` (published v1 paths)",
                "pelicula.frame_rate",
            ));
        }
        if film.fps == 0 {
            return Err(SceneError::with_path(
                INVALID_SCENE,
                "The rehearsal sampler needs a nonzero integer fps",
                "pelicula.fps",
            ));
        }
        appearance
            .validate()
            .map_err(|m| SceneError::without_path(INVALID_ARGUMENT, m))?;
        if let Some(ctx) = ctx {
            ctx.check()
                .map_err(|e| at_montage(SceneError::from(e), montage))?;
        }
        let p = film
            .locate_montage(montage)
            .map_err(|e| film_to_assembly(e, "pelicula"))?;
        if p.shot
            .time_mapping()
            .is_some_and(|mapping| mapping.interpolation == Interpolation::Linear)
        {
            let index = film
                .shots
                .iter()
                .position(|s| s.id == p.shot.id)
                .unwrap_or(usize::MAX);
            return Err(SceneError::with_path(
                INVALID_SCENE,
                format!(
                    "Shot {} declares a linear time mapping; rehearsal sampling \
                     is integer world frames and cannot read the exact \
                     fractional position — declare hold or nearest instead",
                    p.shot.id
                ),
                format!("pelicula.shots[{index}].time_mapping.interpolation"),
            ));
        }
        let resolved = match ctx {
            Some(ctx) => self
                .prepared
                .resolve_at_checked_with_context(p.world_frame, ctx),
            None => self.prepared.resolve_at_checked(p.world_frame),
        }
        .map_err(|e| at_montage(e, montage))?;
        let shot_camera = self.cameras.get(p.shot.id.as_str()).ok_or_else(|| {
            SceneError::with_path(
                INVALID_SCENE,
                format!("Shot {} declares no camera in the rehearsal", p.shot.id),
                "camaras",
            )
        })?;
        let len = p.shot.end - p.shot.start;
        let mut u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        // Authored-orbit shots (SAI-149) resolve eye and anchor
        // from the declared window at this local frame — the
        // windowed progress replaces the shot progress as the
        // reported `camera_u`, endpoints held outside the move.
        // Path shots (SAI-148) resolve eye and target from the
        // keys at this local progress; every other mode keeps the
        // endpoint reading. The target restated on the sample is
        // the authored anchor itself, never a fallback.
        let (camera_resolved, target) = match (
            self.orbits.get(p.shot.id.as_str()),
            self.paths.get(p.shot.id.as_str()),
        ) {
            (Some(orbit), _) => {
                u = orbit.u_at(p.local_frame);
                let resolved_camera =
                    camera_at_authored_orbit(orbit, shot_camera, &resolved, p.local_frame)
                        .map_err(|e| at_montage(e, montage))?;
                let target = orbit
                    .anchor_at(&resolved)
                    .map_err(|e| at_montage(e, montage))?;
                (resolved_camera, target)
            }
            (None, Some(path)) => {
                let resolved_camera = camera_at_with_path(shot_camera, path, &resolved, u)
                    .map_err(|e| at_montage(e, montage))?;
                let target = path
                    .sample(u)
                    .map(|(_, target)| target)
                    .map_err(|e| at_montage(e, montage))?;
                (resolved_camera, target)
            }
            (None, None) => {
                let resolved_camera =
                    camera_at(shot_camera, &resolved, u).map_err(|e| at_montage(e, montage))?;
                let target =
                    resolve_target(shot_camera, &resolved).map_err(|e| at_montage(e, montage))?;
                (resolved_camera, target)
            }
        };
        let mut appearance = *appearance;
        appearance.instant += p.world_frame as f32 / film.fps as f32;
        let transforms = resolved
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    SampleTransform {
                        local: r.local,
                        world: r.world,
                        world_linear: r.world_linear,
                        pivot: self
                            .pivots
                            .get(r.id.as_str())
                            .copied()
                            .unwrap_or(Vec3::ZERO),
                        parent: r.parent.clone(),
                        actor: r.actor.clone(),
                        part: r.part.clone(),
                    },
                )
            })
            .collect();
        let montage_time = film.time_at_frame(u64::from(montage.get()));
        let world_time = film.time_at_world_frame(u64::from(p.world_frame));
        let sample = ResolvedSample {
            shot: p.shot.id.clone(),
            montage_frame: montage.get(),
            local_frame: p.local_frame,
            world_frame: p.world_frame,
            world_exact: p
                .shot
                .time_mapping
                .is_some()
                .then(|| p.shot.exact_world_of_local(LocalFrame(p.local_frame)))
                .flatten(),
            montage_time,
            world_time,
            montage_time_seconds: montage_time.to_f64(),
            world_time_seconds: world_time.to_f64(),
            camera_u: u,
            camera: EffectiveCamera::from_resolved(&camera_resolved, shot_camera.fov_deg, target),
            resolved_camera: camera_resolved,
            appearance,
            appearance_instant: appearance.instant,
            transforms,
            pose_digest: pose_digest(&resolved),
            resolved,
        };
        self.samples_resolved.fetch_add(1, Ordering::Relaxed);
        Ok(sample)
    }

    /// Validates a bounded sweep before the first frame is
    /// located: chunk bound, non-empty forward range, and range
    /// inside the montage — each with its stable code, before any
    /// sample exists to publish.
    fn validate_sweep(&self, range: FrameInterval, chunk_size: u32) -> Result<(), SceneError> {
        if chunk_size == 0 || chunk_size > MAX_SAMPLE_CHUNK_FRAMES {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                format!("Sample chunk size {chunk_size} is outside 1..={MAX_SAMPLE_CHUNK_FRAMES}"),
            ));
        }
        if range.end <= range.start {
            return Err(SceneError::without_path(
                INVALID_ARGUMENT,
                format!(
                    "Sample range [{}, {}) is empty or reversed",
                    range.start, range.end
                ),
            ));
        }
        if range.end > self.doc.film.frames() {
            return Err(SceneError::without_path(
                FRAME_OUT_OF_RANGE,
                format!(
                    "Sample range [{}, {}) is outside the montage of {} frames",
                    range.start,
                    range.end,
                    self.doc.film.frames()
                ),
            ));
        }
        Ok(())
    }

    /// Sweeps a montage range in bounded chunks (SAI-145): each
    /// chunk of at most `chunk_size` samples is resolved, handed
    /// to `visitor`, and dropped before the next chunk resolves,
    /// so a long sweep never retains every frame. The scene was
    /// prepared once in [`PreparedRehearsal::new`]. A visitor
    /// error stops the sweep and propagates unchanged; a
    /// cancelled or exhausted `ctx` stops it with the operation's
    /// code at the frame it could not resolve, and the incomplete
    /// chunk is never delivered.
    pub fn for_each_chunk<F>(
        &self,
        range: FrameInterval,
        chunk_size: u32,
        ctx: Option<&OperationContext>,
        appearance: &Appearance,
        mut visitor: F,
    ) -> Result<(), SceneError>
    where
        F: FnMut(&[ResolvedSample]) -> Result<(), SceneError>,
    {
        self.validate_sweep(range, chunk_size)?;
        let mut start = range.start;
        while start < range.end {
            let end = start.saturating_add(chunk_size).min(range.end);
            let mut chunk = Vec::with_capacity((end - start) as usize);
            for montage in start..end {
                chunk.push(self.sample_core(MontageFrame(montage), appearance, ctx)?);
            }
            visitor(&chunk)?;
            start = end;
        }
        Ok(())
    }

    /// [`PreparedRehearsal::for_each_chunk`] with the plain
    /// entry points' resources (no-effects appearance, no
    /// context): the sweep a consumer that only reads poses runs.
    pub fn for_each_chunk_plain<F>(
        &self,
        range: FrameInterval,
        chunk_size: u32,
        visitor: F,
    ) -> Result<(), SceneError>
    where
        F: FnMut(&[ResolvedSample]) -> Result<(), SceneError>,
    {
        self.for_each_chunk(range, chunk_size, None, &Appearance::no_effects(), visitor)
    }

    /// Collects a bounded range of samples (SAI-145): the range
    /// may span at most [`MAX_SAMPLE_CHUNK_FRAMES`] frames —
    /// longer sweeps go through [`PreparedRehearsal::for_each_chunk`]
    /// so retention stays bounded by the chunk, not the montage.
    /// Oversized ranges fail with
    /// [`FRAME_BUDGET_EXCEEDED`] before any frame is resolved.
    pub fn sample_range(
        &self,
        range: FrameInterval,
        ctx: Option<&OperationContext>,
        appearance: &Appearance,
    ) -> Result<Vec<ResolvedSample>, SceneError> {
        if range.end > range.start && range.end - range.start > MAX_SAMPLE_CHUNK_FRAMES {
            return Err(SceneError::without_path(
                FRAME_BUDGET_EXCEEDED,
                format!(
                    "Sample range [{}, {}) spans {} frames, over the \
                     {MAX_SAMPLE_CHUNK_FRAMES}-frame collecting bound; \
                     sweep it in chunks instead",
                    range.start,
                    range.end,
                    range.end - range.start
                ),
            ));
        }
        let mut samples = Vec::new();
        self.for_each_chunk(range, MAX_SAMPLE_CHUNK_FRAMES, ctx, appearance, |chunk| {
            samples.extend(chunk.iter().cloned());
            Ok(())
        })?;
        Ok(samples)
    }
}

/// Attributes a sampling failure to its montage frame without
/// changing its stable code: budget exhaustion and cancellation
/// name the frame they stopped at, in message and path.
fn at_montage(err: SceneError, montage: MontageFrame) -> SceneError {
    if err.code == OPERATION_CANCELLED || err.code == OPERATION_BUDGET_EXCEEDED {
        SceneError {
            code: err.code,
            message: format!("{} (at montage frame {})", err.message, montage.get()),
            path: Some(format!("montage[{}]", montage.get())),
        }
    } else {
        err
    }
}

/// Manifest next to the MP4: `el-paso.mp4` publishes `el-paso.manifest.json`.
fn manifest_path_for(destination: &Path) -> PathBuf {
    match destination.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => destination.with_file_name(format!("{stem}.manifest.json")),
        None => destination.with_extension("manifest.json"),
    }
}

/// Reserves a temporary name next to the destination, clobbering nothing existing.
/// Same criterion as `guide::reserve_temp`, replicated because there it is private.
fn reserve_temp(destination: &Path, suffix: &str) -> Result<PathBuf, SceneError> {
    let dir = destination
        .parent()
        .map_or_else(|| Path::new("."), Path::new);
    for i in 0..1000u32 {
        let candidate = dir.join(format!(".rehearsal.tmp-{}-{i}{suffix}", std::process::id()));
        match fs::File::create_new(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(SceneError::without_path(
                    IO_ERROR,
                    format!(
                        "Cannot create the temporary file next to {}: {e}",
                        destination.display()
                    ),
                ));
            }
        }
    }
    Err(SceneError::without_path(
        IO_ERROR,
        format!(
            "No free temporary name remains next to {}",
            destination.display()
        ),
    ))
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Publishes a temp file to its destination without overwriting: the hard link
/// fails if the destination appeared meanwhile. Same directory, same volume.
fn publish(temp: &Path, destination: &Path) -> Result<(), SceneError> {
    match fs::hard_link(temp, destination) {
        Ok(()) => {
            remove_quiet(temp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(SceneError::without_path(
            DESTINATION_EXISTS,
            format!("The destination already exists: {}", destination.display()),
        )),
        Err(e) => Err(SceneError::without_path(
            IO_ERROR,
            format!("Cannot publish {}: {e}", destination.display()),
        )),
    }
}

/// Portable pass label effectively applied for a view
/// (SAI-219): the same naming the delivered-grade
/// comparisons credit (`appearance/<look> (portable)`).
fn finish_pass_label(view: AppearanceView) -> &'static str {
    match view {
        AppearanceView::Neutral => "appearance/neutral (portable)",
        AppearanceView::BlueNight => "appearance/blue-night (portable)",
        AppearanceView::WetNight => "appearance/wet-night (portable)",
    }
}

/// Seals the encoded temporary movie under its finish
/// receipt (SAI-219): Blake3 of the exact bytes about to
/// be published, the requested look (`AppearanceView::name`)
/// distinguished from the pass effectively applied while
/// encoding, and a scope stating that decoded-interval
/// credit is verified separately. A read or sealing
/// failure publishes nothing.
fn seal_finish_receipt(
    temp_video: &Path,
    apariencia: &Appearance,
    frames: u32,
) -> Result<crate::finish::FinishReceipt, SceneError> {
    let bytes = fs::read(temp_video).map_err(|e| {
        SceneError::without_path(
            IO_ERROR,
            format!("Cannot read the encoded movie to seal its finish receipt: {e}"),
        )
    })?;
    let artifact_digest = blake3::hash(&bytes).to_hex().to_string();
    crate::finish::FinishReceipt::encode_time(
        apariencia.view.name(),
        finish_pass_label(apariencia.view),
        &artifact_digest,
        None,
        &format!(
            "encode-time applied pass over all {frames} frames at {W}x{H}; \
             decoded delivered-interval credit is verified separately \
             (finish::compare_delivered_grades), never by this receipt alone"
        ),
    )
    .map_err(|e| SceneError::without_path(IO_ERROR, format!("Cannot seal the finish receipt: {e}")))
}

fn codec_info() -> CodecInfo {
    CodecInfo {
        name: "libx264",
        preset: "fast",
        crf: 17,
        pixel_format: "yuv420p",
        tolerance: Tolerance {
            metric: "mean_absolute_error_rgb24",
            max_mean_abs_error: TOLERANCE_MAX_MEAN_ABS_ERROR,
            min_psnr_db: TOLERANCE_MIN_PSNR_DB,
            note: "Compare each decoded frame (rgb24) with the pre-codec RGB \
                   (`draw_with`); geometric measures are kept before the codec and never taken from the video \
                   (see previous line)",
        },
    }
}

/// Screen position of a declared subject's documented anchor
/// (SAI-120) in an already resolved frame: the first part of
/// its `resolve_subject` resolution, projected. `None` when the
/// subject does not resolve or the anchor is not before the
/// camera — the key-sample reading of that absence, with no
/// invented center. A single-part subject reads exactly as v1.
pub fn subject_screen_position(
    resolved: &[Resolved],
    camera: &super::ResolvedCamera,
    subject: &str,
) -> Option<[f32; 2]> {
    subject_anchor(resolved, subject)
        .and_then(|world| camera.project(world))
        .map(|(x, y)| [x, y])
}

/// Cut sample of the subject in an already drawn frame: center projection,
/// center visibility by ray and pixels measured when drawing.
///
/// The center is the subject's documented anchor
/// (`subject_anchor`: first resolved part, SAI-120) and the
/// center ray belongs to the subject when its first hit is
/// any part of the `resolve_subject` resolution — a sibling
/// part in front of the anchor still counts as the actor,
/// while an external instance covering the center does not.
/// The center ray's first hit is selected with the shared
/// `better` rule (SAI-140) — coincident hits resolve by identifier
/// order, exactly as when drawing — so the probe and the drawn
/// measure pick the same piece at the center in either declaration
/// order. That is a single-ray fact only: it is not whole-frame
/// coverage, which remains the drawn measure's pixel union.
/// When the subject does not resolve the sample carries no
/// projection and no visible center, so the planner reports
/// missing evidence instead of a direction. The pixel counts
/// are the caller's `measure`, taken from the same drawn
/// frame (`draw_with` measures the resolved union).
pub fn cut_sample(
    frame: u32,
    p: &crate::film::Placement,
    resolved: &[Resolved],
    camera: &super::ResolvedCamera,
    subject: &str,
    measure: &super::Measurement,
) -> CutSample {
    let resolution = resolve_subject(resolved, subject);
    let world = subject_anchor(resolved, subject);
    let projected = world
        .and_then(|p| camera.project(p))
        .map(|(x_px, y_px)| ScreenPosition { x_px, y_px });
    let center_visible = projected.is_some_and(|p| {
        if !(p.x_px >= 0.0 && p.x_px < W as f32 && p.y_px >= 0.0 && p.y_px < H as f32) {
            return false;
        }
        let px = (p.x_px.floor() as usize).min(W - 1);
        let py = (p.y_px.floor() as usize).min(H - 1);
        let ray = camera.ray(px, py);
        // SAI-140: select the center ray's first hit with the same
        // shared selector as the drawing path (`better` in
        // `super`), so coincident hits resolve by identifier order
        // in both paths and in either declaration order.
        let ids: Vec<String> = resolved.iter().map(|r| r.id.clone()).collect();
        let mut primero: Option<(f32, usize)> = None;
        for (i, r) in resolved.iter().enumerate() {
            if let Some((t, _)) = impact(r, camera.eye, ray) {
                primero = better(primero, t, i, &ids);
            }
        }
        primero
            .map(|(_, i)| {
                resolution
                    .as_ref()
                    .is_some_and(|r| r.parts.iter().any(|part| part == &resolved[i].id))
            })
            .unwrap_or(false)
    });
    CutSample {
        montage_frame: frame,
        shot: p.shot.id.to_string(),
        local_frame: p.local_frame,
        world_frame: p.world_frame,
        camera_end_cm: p.shot.camera_end_cm,
        projected,
        center_visible,
        isolated_px: measure.isolated_px,
        visible_px: measure.visible_px,
    }
}

/// Data of the already closed encoding, before judging cuts or publishing.
struct Codificado {
    attribution: Vec<FrameAttribution>,
    cortes_muestra: BTreeMap<u32, CutSample>,
    key_samples: Vec<KeySample>,
}

/// Encodes the rehearsal to the temp file and returns attribution, cut samples
/// and key samples. It only publishes if the encoder closes without error
/// after receiving every frame; the caller removes the temp file if it fails.
#[allow(clippy::too_many_arguments)]
fn encode(
    doc: &Rehearsal,
    temp: &Path,
    program: &Path,
    apariencia: &Appearance,
    boundary: &BTreeSet<u32>,
    samples: &BTreeSet<u32>,
) -> Result<Codificado, SceneError> {
    let fps = doc.film.fps;
    let frames = doc.film.frames();
    let mut child = Command::new(program)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgb24",
            "-video_size",
            &format!("{W}x{H}"),
            "-framerate",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(temp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| {
            SceneError::without_path(
                ENCODER_UNAVAILABLE,
                format!(
                    "Cannot launch encoder {}: {e}. Install FFmpeg \
                     (libx264) or adjust PATH; no partial MP4 is published",
                    program.display()
                ),
            )
        })?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let mut attribution = Vec::with_capacity(frames as usize);
    let mut cortes_muestra: BTreeMap<u32, CutSample> = BTreeMap::new();
    let mut key_samples: Vec<KeySample> = Vec::new();
    let subject = doc.scene.subject.as_str();
    // Trajectories are prepared once for the whole frame loop
    // (SAI-124) and every frame resolves through the one sampler
    // path (SAI-145): the pose/camera/appearance-instant an
    // external consumer reads from `PreparedRehearsal` is the
    // computation this encoder draws, never a second model.
    // `generate` validated the document first, so the sampler's
    // checked articulation agrees with the legacy prepared
    // resolution it replaces.
    let sampler = PreparedRehearsal::new(doc);
    let unlimited = OperationContext::unlimited();
    for frame in 0..frames {
        let p = doc
            .film
            .locate(frame)
            .map_err(|e| film_to_assembly(e, "pelicula"))?;
        let sampled =
            sampler.sample_montage_with_context(MontageFrame(frame), &unlimited, apariencia)?;
        let resolved = &sampled.resolved;
        let camera = &sampled.resolved_camera;
        let ap = sampled.appearance;
        let (imagen, measure, _) =
            draw_with(resolved, camera, &doc.scene.road, subject, &ap, false);
        if let Err(e) = stdin.write_all(&imagen) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            let code = if e.kind() == std::io::ErrorKind::BrokenPipe {
                ENCODER_CLOSED_EARLY
            } else {
                ENCODER_FAILED
            };
            return Err(SceneError::without_path(
                code,
                format!(
                    "The encoder closed while writing frame {frame}: {e}. \
                     No partial MP4 is published"
                ),
            ));
        }
        let fps_f64 = f64::from(fps);
        attribution.push(FrameAttribution {
            frame,
            shot: p.shot.id.to_string(),
            local_frame: p.local_frame,
            world_frame: p.world_frame,
            output_time: f64::from(frame) / fps_f64,
            world_time: f64::from(p.world_frame) / fps_f64,
        });
        if boundary.contains(&frame) {
            cortes_muestra.insert(
                frame,
                cut_sample(frame, &p, resolved, camera, subject, &measure),
            );
        }
        if samples.contains(&frame) {
            let subject_px = subject_screen_position(resolved, camera, subject);
            key_samples.push(KeySample {
                frame,
                shot: p.shot.id.to_string(),
                world_frame: p.world_frame,
                positions: resolved
                    .iter()
                    .map(|r| SamplePosition {
                        id: r.id.clone(),
                        world: r.world.to_array(),
                    })
                    .collect(),
                subject_screen_px: subject_px,
            });
        }
    }
    drop(stdin);
    let status = child.wait().map_err(|e| {
        SceneError::without_path(
            ENCODER_FAILED,
            format!("Could not wait for the encoder: {e}"),
        )
    })?;
    if !status.success() {
        return Err(SceneError::without_path(
            ENCODER_FAILED,
            format!(
                "The encoder finished with {} after {} frames. \
                 No partial MP4 is published",
                status,
                attribution.len()
            ),
        ));
    }
    Ok(Codificado {
        attribution,
        cortes_muestra,
        key_samples,
    })
}

/// Generates the rehearsal MP4 at `destination` and its manifest
/// (`<destination without .mp4>.manifest.json`). It never overwrites existing destinations or
/// manifests; on any encoding failure it publishes nothing. A reversed cut
/// does not block the rehearsal: it publishes and warns in
/// `RehearsalReport::warnings`, in the manifest and in the
/// `required_cut_passed` verdict (aliased by the v1 `passed`). The
/// verdict judges only the shot cameras and sampled boundary frames;
/// the scene (base) camera behind the separate static preview cannot
/// move it (SAI-206). Pixel counts in `cuts[].samples` come from the
/// shot-camera draws at those sampled frames; frames outside
/// `film_coverage.sampled_ranges` were encoded but not observed for
/// continuity (`unobserved_ranges`). The manifest also seals a
/// finish receipt (SAI-219): requested look, effective pass
/// applied at encode time, artifact digest and evidence scope;
/// decoded-interval credit is verified separately through
/// `crate::finish` and is not claimed by the receipt alone.
pub fn generate(
    doc: &Rehearsal,
    destination: &str,
    apariencia: &Appearance,
) -> Result<RehearsalReport, SceneError> {
    generate_with_program(doc, destination, apariencia, Path::new("ffmpeg"))
}

fn generate_with_program(
    doc: &Rehearsal,
    destination: &str,
    apariencia: &Appearance,
    program: &Path,
) -> Result<RehearsalReport, SceneError> {
    doc.validate()?;
    let destination_path = Path::new(destination);
    let manifest_path = manifest_path_for(destination_path);
    if destination_path.exists() {
        return Err(SceneError::without_path(
            DESTINATION_EXISTS,
            format!("The destination already exists: {destination}"),
        ));
    }
    if manifest_path.exists() {
        return Err(SceneError::without_path(
            DESTINATION_EXISTS,
            format!("The manifest already exists: {}", manifest_path.display()),
        ));
    }
    let frames = doc.film.frames();
    let fps = doc.film.fps;
    let mut boundary: BTreeSet<u32> = BTreeSet::new();
    for pair in doc.film.shots.windows(2) {
        if pair[0].end - pair[0].start >= 2 {
            boundary.insert(pair[0].end - 2);
        }
        boundary.insert(pair[0].end - 1);
        boundary.insert(pair[1].start);
        if pair[1].end - pair[1].start >= 2 {
            boundary.insert(pair[1].start + 1);
        }
    }
    let samples: BTreeSet<u32> = doc.samples.iter().copied().collect();
    let temp_video = reserve_temp(destination_path, ".mp4.part")?;
    let codificado = match encode(doc, &temp_video, program, apariencia, &boundary, &samples) {
        Ok(datos) => datos,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let Codificado {
        attribution,
        cortes_muestra,
        key_samples,
    } = codificado;
    // SAI-219 finish receipt: seal the encoded temporary
    // (the exact bytes about to be published) under the
    // look requested and the portable pass effectively
    // applied to every encoded frame. The receipt claims
    // the encode-time applied pass only; decoded-interval
    // credit stays with `crate::finish::compare_delivered_grades`.
    let finish_receipt = match seal_finish_receipt(&temp_video, apariencia, frames) {
        Ok(receipt) => receipt,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let (required, threshold) = doc.continuity_rule();
    let toma = |frame: u32| cortes_muestra.get(&frame).cloned();
    let mut cuts: Vec<CutContinuity> = Vec::new();
    for pair in doc.film.shots.windows(2) {
        let before_prev = (pair[0].end - pair[0].start >= 2)
            .then(|| toma(pair[0].end - 2))
            .flatten();
        let before_last = toma(pair[0].end - 1);
        let after_first = toma(pair[1].start);
        let after_next = (pair[1].end - pair[1].start >= 2)
            .then(|| toma(pair[1].start + 1))
            .flatten();
        cuts.push(assess_cut(
            before_prev,
            before_last,
            after_first,
            after_next,
            threshold,
            required,
        ));
    }
    let warnings: Vec<String> = cuts
        .iter()
        .filter(|c| required && c.verdict == CutVerdict::Inverted)
        .map(|c| {
            format!(
                "Reversed direction at cut {}→{} (F{}→F{}): subject {} \
                 moves in the opposite direction inside {} with respect to {}.",
                c.from_shot,
                c.to_shot,
                c.frame_before_cut.unwrap_or(u32::MAX),
                c.frame_after_cut.unwrap_or(u32::MAX),
                doc.scene.subject,
                c.to_shot,
                c.from_shot,
            )
        })
        .collect();
    let passed = !required || warnings.is_empty();
    // SAI-206 coverage: measured frames are exactly the cut samples
    // taken during encoding; encoded-but-unsampled frames stay
    // unobserved instead of inheriting a neighbour's evidence.
    let measured: BTreeSet<u32> = cortes_muestra.keys().copied().collect();
    let key_sample_frames: Vec<u32> = key_samples.iter().map(|k| k.frame).collect();
    let coverage = film_coverage(
        frames,
        attribution.len() as u32,
        &measured,
        &key_sample_frames,
    );
    let shots_report: Vec<RehearsalShot> = doc
        .film
        .shots
        .iter()
        .map(|s| {
            let shot_cam = doc
                .cameras
                .iter()
                .find(|p| p.id == s.id)
                .expect("validate guarantees the camera");
            RehearsalShot {
                id: s.id.to_string(),
                start: s.start,
                end: s.end,
                frames: s.end - s.start,
                world_origin: s.world_origin,
                // The film clock (SAI-114): sampled interval
                // end under the declared mapping, not identity.
                world_end: s.world_interval().end,
                mode: shot_cam.camera.mode.name().to_string(),
                note: shot_cam.note.clone(),
            }
        })
        .collect();
    let manifest = Manifest {
        schema: MANIFEST_SCHEMA,
        rehearsal: doc.name.clone(),
        scene: doc.scene.name.clone(),
        film: doc.film.film.to_string(),
        fps,
        width: W,
        height: H,
        frames,
        duration_seconds: f64::from(frames) / f64::from(fps),
        codec: codec_info(),
        shots: doc
            .film
            .shots
            .iter()
            .map(|s| {
                let cam = doc.camera_of(&s.id);
                let shot_cam = doc
                    .cameras
                    .iter()
                    .find(|p| p.id == s.id)
                    .expect("validate guarantees the camera");
                ManifestShot {
                    id: s.id.to_string(),
                    start: s.start,
                    end: s.end,
                    frames: s.end - s.start,
                    world_origin: s.world_origin,
                    world_end: s.world_interval().end,
                    mode: cam.mode.name().to_string(),
                    target_actor: cam.target_actor.clone(),
                    eye: cam.eye,
                    eye_end: cam.eye_end,
                    target: cam.target,
                    path: shot_cam.path.clone(),
                    orbit: shot_cam.orbit.clone(),
                    up: cam.up,
                    fov_deg: cam.fov_deg,
                    note: shot_cam.note.clone(),
                }
            })
            .collect(),
        frame_attribution: attribution,
        cuts: cuts.clone(),
        key_samples,
        warnings: warnings.clone(),
        notes: vec![
            "pelicula.camera_end_cm is Puerto's v1 surface and is not used \
             in the rehearsal; each shot's camera is camaras[].camera (published v1 path)."
                .to_string(),
            "pelicula.subject keeps “probe”, the stable subject required by \
             film::validate; the rehearsal continuity subject is \
             escena.subject."
                .to_string(),
            "Cut and sample measures come from the pre-codec \
             geometry; decoded video is not used to measure."
                .to_string(),
            "escena.subject resolves to its actor parts \
             (resolve_subject): measurement unions every part, the \
             documented anchor is the first resolved part, and a \
             sibling part never counts as an external occluder. \
             Tracking and orbital cameras anchor by instance id \
             (that instance) or actor identity (its first part). \
             Explicit single-part inspection stays outside the \
             rehearsal (per-instance draw). A subject with no \
             resolved anchor has no center and reads as missing \
             evidence, never as a certified direction."
                .to_string(),
            SCOPE.to_string(),
        ],
        finish_receipt: Some(finish_receipt),
    };
    let temp_manifest = match reserve_temp(destination_path, ".manifest.json.part") {
        Ok(p) => p,
        Err(e) => {
            remove_quiet(&temp_video);
            return Err(e);
        }
    };
    let written = (|| -> Result<(), SceneError> {
        let mut file = fs::File::create(&temp_manifest).map_err(|e| {
            SceneError::without_path(
                IO_ERROR,
                format!("Cannot create the manifest temporary file: {e}"),
            )
        })?;
        serde_json::to_writer_pretty(&mut file, &manifest).map_err(|e| {
            SceneError::without_path(IO_ERROR, format!("Cannot write the manifest: {e}"))
        })?;
        file.write_all(b"\n").map_err(|e| {
            SceneError::without_path(IO_ERROR, format!("Cannot write the manifest: {e}"))
        })?;
        file.sync_all().map_err(|e| {
            SceneError::without_path(IO_ERROR, format!("Cannot close the manifest: {e}"))
        })
    })();
    if let Err(e) = written {
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    if let Err(e) = publish(&temp_video, destination_path) {
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    if let Err(e) = publish(&temp_manifest, &manifest_path) {
        remove_quiet(destination_path);
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        return Err(e);
    }
    Ok(RehearsalReport {
        schema: SCHEMA,
        rehearsal: doc.name.clone(),
        film: destination.to_string(),
        manifest: manifest_path.display().to_string(),
        fps,
        frames,
        width: W,
        height: H,
        duration_seconds: f64::from(frames) / f64::from(fps),
        passed,
        required_cut_passed: passed,
        film_coverage: coverage,
        subject: doc.scene.subject.clone(),
        shots: shots_report,
        cuts,
        warnings,
        scope: SCOPE,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{
        CameraPath, CameraPathKey, CameraPathSampling, Form, Instance, Road, parse, resolve_at,
    };
    use super::*;
    use crate::planner::CutVerdict;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "sai014-rehearsal-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect()
    }

    fn ffmpeg_present() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Minimal rehearsal: two 4-frame shots and a subject crossing at +X
    /// at 1 m per frame on the world clock.
    fn mini() -> Rehearsal {
        serde_json::from_value(serde_json::json!({
            "version": 1,
            "name": "mini",
            "escena": {
                "version": 1,
                "name": "mini-escena",
                "road": { "x_limits": [-9, 9], "z_limits": [-1.5, 1.5] },
                "camera": { "eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1] },
                "subject": "carro",
                "instances": [
                    { "id": "bloque", "form": "box", "size": [6, 0.6, 3], "position": [0, -0.3, 3] },
                    { "id": "carro", "form": "box", "size": [2.4, 1.4, 1.6], "position": [-3.5, 0, 0],
                      "trayectoria": { "claves": [
                        { "fotograma": 0, "posicion": [-3.5, 0, 0] },
                        { "fotograma": 7, "posicion": [3.5, 0, 0] }
                      ] } }
                ]
            },
            "pelicula": {
                "version": 1, "film": "mini", "fps": 24, "subject": "probe",
                "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
                "shots": [
                    { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "A", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "B", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ],
            "muestras": [3, 4]
        }))
        .unwrap()
    }

    /// SAI-138 AC1: a cut sample past the `u16` boundary keeps its
    /// full-width local frame — never clamped to 65535. The sample
    /// is taken directly, without encoding a long film.
    #[test]
    fn sai138_cut_sample_keeps_full_width_local_frame() {
        use crate::film::{LocalFrame, Placement, WorldFrame};
        use crate::planner::Diagnostic;
        let doc = mini();
        let prepared = PreparedScene::new(&doc.scene);
        let resolved = prepared.resolve_at(65536);
        let camera = camera_at(doc.camera_of("A"), &resolved, 0.0).unwrap();
        let measure = super::super::Measurement {
            subject: "carro".to_string(),
            diagnostic: Diagnostic::Clear,
            isolated_px: 1,
            visible_px: 1,
            occluded_px: 0,
            clipped: false,
            occluded_by: None,
            depth_cm: None,
            passed: true,
        };
        let p = Placement::new(
            doc.film.shots[0].clone(),
            LocalFrame(65536),
            WorldFrame(65536),
        );
        let sample = cut_sample(65536, &p, &resolved, &camera, "carro", &measure);
        assert_eq!(sample.montage_frame, 65536);
        assert_eq!(sample.local_frame, 65536);
        assert_eq!(sample.world_frame, 65536);
    }

    /// SAI-140 tie fixture piece: a 2 m box at `position`, optionally
    /// one part of `actor`.
    fn tie_box(id: &str, actor: Option<&str>, part: Option<&str>, position: [f32; 3]) -> Instance {
        Instance {
            id: id.to_string(),
            form: Form::Box,
            size: Some([2.0, 2.0, 2.0]),
            radius: None,
            position,
            parent: None,
            trajectory: None,
            transform: None,
            actor: actor.map(str::to_string),
            part: part.map(str::to_string),
            representation: None,
        }
    }

    /// SAI-140 tie scene: frontal camera at z = 8 looking at the
    /// origin, subject `hero`, pieces in the given declaration order.
    fn tie_scene(instances: Vec<Instance>) -> Assembly {
        Assembly {
            version: 1,
            name: "sai140-tie".to_string(),
            road: Road {
                x_limits: [-9.0, 9.0],
                z_limits: [-1.5, 1.5],
            },
            camera: Camera {
                eye: [0.0, 0.0, 8.0],
                eye_end: None,
                target: [0.0, 0.0, 0.0],
                target_actor: None,
                fov_deg: 38.0,
                up: None,
                mode: CameraMode::Fixed,
            },
            subject: "hero".to_string(),
            instances,
            rig: None,
            clip: None,
            motion_track: None,
        }
    }

    /// SAI-140 outcomes on one drawn frame: the cut-sample center
    /// visibility and the drawing measure's pixel counts and
    /// occluder, as `(center_visible, visible_px, isolated_px,
    /// occluded_by)`.
    fn tie_outcome(scene: &Assembly) -> (bool, u32, u32, Option<String>) {
        use crate::film::{LocalFrame, Placement, WorldFrame};
        let resolved = resolve(scene);
        let camera = super::super::ResolvedCamera::new(&scene.camera).unwrap();
        let (_, measure, _) = draw_with(
            &resolved,
            &camera,
            &scene.road,
            &scene.subject,
            &Appearance::no_effects(),
            false,
        );
        let p = Placement::new(mini().film.shots[0].clone(), LocalFrame(0), WorldFrame(0));
        let sample = cut_sample(0, &p, &resolved, &camera, &scene.subject, &measure);
        (
            sample.center_visible,
            measure.visible_px,
            measure.isolated_px,
            measure.occluded_by,
        )
    }

    /// SAI-140 AC1/AC2 (rehearsal integration, reversed order): the
    /// cut-sample center probe and the drawing measurement choose
    /// the same winner in both declaration orders — coincident ties
    /// and near-equal depths (within tolerance) by identifier order,
    /// a strictly closer occluder and a far background by depth, and
    /// a same-actor part in front still counts as the actor
    /// (SAI-120). Center visibility stays a single-ray fact;
    /// whole-frame coverage remains the drawing measure's pixels.
    #[test]
    fn sai140_center_probe_matches_drawing_tie_in_both_orders() {
        // (name, instances, expected center_visible, expected occluder).
        let cases: Vec<(&str, Vec<Instance>, bool, Option<&str>)> = vec![
            (
                "coincident occluder smallest",
                vec![
                    tie_box("zz_actor", Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box("aa_blocker", None, None, [0.0, 0.0, 0.0]),
                ],
                false,
                Some("aa_blocker"),
            ),
            (
                "coincident actor smallest",
                vec![
                    tie_box("aa_actor", Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box("zz_blocker", None, None, [0.0, 0.0, 0.0]),
                ],
                true,
                None,
            ),
            (
                "strictly closer occluder",
                vec![
                    tie_box("aa_actor", Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box("zz_blocker", None, None, [0.0, 0.0, 3.0]),
                ],
                false,
                Some("zz_blocker"),
            ),
            (
                "near-equal within tolerance",
                vec![
                    tie_box("aa_actor", Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box("zz_blocker", None, None, [0.0, 0.0, 0.00004]),
                ],
                true,
                None,
            ),
            (
                "far background smallest identifier",
                vec![
                    tie_box("zz_actor", Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box("aa_background", None, None, [0.0, 0.0, -6.0]),
                ],
                true,
                None,
            ),
            (
                "same-actor part in front",
                vec![
                    tie_box("hero_body", Some("hero"), Some("body"), [0.0, 0.0, 0.0]),
                    tie_box("hero_head", Some("hero"), Some("head"), [0.0, 0.0, 2.0]),
                ],
                true,
                None,
            ),
        ];
        for (name, instances, expected_center, expected_occluder) in cases {
            let scene = tie_scene(instances);
            scene.validate().unwrap();
            let forward = tie_outcome(&scene);
            let mut reversed = scene.clone();
            reversed.instances.reverse();
            let backward = tie_outcome(&reversed);
            assert_eq!(
                forward, backward,
                "{name}: declaration order changed the outcome"
            );
            let (center, visible, isolated, occluded_by) = forward;
            assert_eq!(center, expected_center, "{name}: center probe");
            assert_eq!(
                occluded_by.as_deref(),
                expected_occluder,
                "{name}: drawing occluder"
            );
            assert!(isolated > 0, "{name}: subject seen in isolation");
            if expected_center {
                assert_eq!(visible, isolated, "{name}: drawing sees the actor");
            } else {
                assert_eq!(visible, 0, "{name}: drawing sees no actor pixel");
            }
        }
        // Background control: the camera looks away, so the subject
        // has no projection and no center hit — missing evidence,
        // never a visible center.
        let mut away = tie_scene(vec![tie_box(
            "aa_actor",
            Some("hero"),
            Some("body"),
            [0.0, 0.0, 0.0],
        )]);
        away.camera.target = [0.0, 0.0, 16.0];
        away.validate().unwrap();
        let (center, visible, isolated, _) = tie_outcome(&away);
        assert!(!center, "no projection means no visible center");
        assert_eq!((visible, isolated), (0, 0));
    }

    /// SAI-114 (AC4): a fractional `linear` mapping is rejected at
    /// validation — rehearsal sampling is integer world frames and
    /// must not silently floor the exact position — while the same
    /// geometry under `hold` validates. No encoding is involved.
    #[test]
    fn sai114_rehearsal_rejects_linear_mapping_and_keeps_hold() {
        use crate::film::{Interpolation, ShotTimeMapping, TimeRate, TimeSegment};
        fn seg(
            local_start: u32,
            local_end: u32,
            numerator: i64,
            denominator: u32,
            world_at_start: i64,
        ) -> TimeSegment {
            TimeSegment {
                local_start,
                local_end,
                rate: TimeRate {
                    numerator,
                    denominator,
                },
                world_at_start,
            }
        }
        let mut linear = mini();
        linear.film.shots[1].time_mapping = Some(ShotTimeMapping {
            interpolation: Interpolation::Linear,
            segments: vec![seg(0, 4, 1, 2, 4)],
        });
        let err = linear.validate().unwrap_err();
        assert_eq!(err.code, INVALID_SCENE);
        assert!(
            err.message.to_lowercase().contains("linear"),
            "message names the interpolation: {err}"
        );
        assert_eq!(
            err.path.as_deref(),
            Some("pelicula.shots[1].time_mapping.interpolation")
        );

        let mut hold = mini();
        hold.film.shots[1].time_mapping = Some(ShotTimeMapping {
            interpolation: Interpolation::Hold,
            segments: vec![seg(0, 2, 1, 1, 4), seg(2, 4, 0, 1, 6)],
        });
        hold.validate().unwrap();
    }

    /// SAI-124: the rehearsal's prepared sweep resolves exactly
    /// like stateless per-frame sampling — poses, subject parts
    /// (SAI-120 actor identity) and anchor included — on the
    /// trajectory fixture and on the real El paso document.
    #[test]
    fn sai124_prepared_sweep_matches_stateless_sampling() {
        let cases: [(Rehearsal, Vec<u32>); 2] = [
            (mini(), (0..=8).chain([100]).collect()),
            (
                el_paso(),
                vec![0, 480, 575, 576, 577, 719, 720, 814, 815, 816, 817, 959],
            ),
        ];
        for (doc, frames) in &cases {
            doc.validate().unwrap();
            let prepared = PreparedScene::new(&doc.scene);
            for &frame in frames {
                let expected = resolve_at(&doc.scene, frame);
                let actual = prepared.resolve_at(frame);
                assert_eq!(actual.len(), expected.len(), "frame {frame}");
                for (a, e) in actual.iter().zip(&expected) {
                    assert_eq!(a.id, e.id, "frame {frame}");
                    assert_eq!(a.local, e.local, "local frame {frame} {}", e.id);
                    assert_eq!(a.world, e.world, "world frame {frame} {}", e.id);
                    assert_eq!(
                        a.world_linear, e.world_linear,
                        "linear frame {frame} {}",
                        e.id
                    );
                }
                assert_eq!(
                    resolve_subject(&actual, &doc.scene.subject).map(|r| r.parts),
                    resolve_subject(&expected, &doc.scene.subject).map(|r| r.parts),
                    "subject parts frame {frame}"
                );
                assert_eq!(
                    subject_anchor(&actual, &doc.scene.subject),
                    subject_anchor(&expected, &doc.scene.subject),
                    "anchor frame {frame}"
                );
            }
        }
    }

    /// Subject center projected in an output frame of the document.
    fn screen_point(doc: &Rehearsal, frame: u32) -> Option<(f32, f32)> {
        let p = doc.film.locate(frame).unwrap();
        let len = p.shot.end - p.shot.start;
        let u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        let resolved = resolve_at(&doc.scene, p.world_frame);
        let camera = camera_at(doc.camera_of(&p.shot.id), &resolved, u).unwrap();
        let anchor = subject_anchor(&resolved, &doc.scene.subject).expect("resolved subject");
        camera.project(anchor)
    }

    #[test]
    fn mini_rehearsal_publishes_mp4_and_manifest_and_keeps_direction() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let dir = tmpdir("mini");
        let destination = dir.join("mini.mp4");
        let report = generate_with_program(
            &mini(),
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report.frames, 8);
        assert_eq!(report.duration_seconds, 8.0 / 24.0);
        assert!(report.passed, "avisos: {:?}", report.warnings);
        assert_eq!(report.cuts.len(), 1);
        assert_eq!(report.cuts[0].verdict, CutVerdict::Preserved);
        assert_eq!(report.cuts[0].from_shot, "A");
        assert_eq!(report.cuts[0].to_shot, "B");
        assert_eq!(report.cuts[0].frame_before_cut, Some(3));
        assert_eq!(report.cuts[0].frame_after_cut, Some(4));
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        assert_eq!(manifest["schema"], MANIFEST_SCHEMA);
        assert_eq!(manifest["frames"], 8);
        assert_eq!(manifest["frame_attribution"].as_array().unwrap().len(), 8);
        assert_eq!(manifest["frame_attribution"][3]["shot"], "A");
        assert_eq!(manifest["frame_attribution"][4]["shot"], "B");
        assert_eq!(manifest["frame_attribution"][4]["world_frame"], 4);
        assert_eq!(manifest["cortes"][0]["verdict"], "preserved");
        assert_eq!(manifest["muestras_clave"].as_array().unwrap().len(), 2);
        assert!(destination.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inverting_only_the_second_shot_reverses_the_cut_and_warns() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            // Screen direction checks the same without encoding.
            let mut doc = mini();
            doc.cameras[1].camera.eye = [0.0, 1.0, -8.0];
            let en_a = screen_point(&doc, 2).unwrap().0 < screen_point(&doc, 3).unwrap().0;
            let en_b = screen_point(&doc, 4).unwrap().0 > screen_point(&doc, 5).unwrap().0;
            assert!(
                en_a && en_b,
                "A debe ir a la derecha y B inverted a la izquierda"
            );
            return;
        }
        let mut doc = mini();
        doc.cameras[1].camera.eye = [0.0, 1.0, -8.0];
        let dir = tmpdir("inverted");
        let destination = dir.join("inverted.mp4");
        let report = generate_with_program(
            &doc,
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert!(!report.passed);
        assert_eq!(report.cuts[0].verdict, CutVerdict::Inverted);
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("A→B"), "{}", report.warnings[0]);
        assert!(
            report.warnings[0].contains("F3→F4"),
            "{}",
            report.warnings[0]
        );
        // The reversed rehearsal also publishes: it is a rehearsal, not an exam.
        assert!(destination.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-206 AC3 (pure): coverage names only measured frames as
    /// sampled and every other encoded frame as unobserved.
    #[test]
    fn sai206_coverage_names_only_measured_frames() {
        let measured: BTreeSet<u32> = [2, 3, 4, 5].into_iter().collect();
        let coverage = film_coverage(8, 8, &measured, &[3, 4]);
        assert_eq!(coverage.total_frames, 8);
        assert_eq!(coverage.encoded_frames, 8);
        assert_eq!(coverage.measured_frames, 4);
        assert_eq!(
            coverage.sampled_ranges,
            vec![FrameRange { start: 2, end: 6 }]
        );
        assert_eq!(
            coverage.unobserved_ranges,
            vec![
                FrameRange { start: 0, end: 2 },
                FrameRange { start: 6, end: 8 },
            ]
        );
        assert_eq!(coverage.key_sample_frames, vec![3, 4]);
        let none = film_coverage(4, 4, &BTreeSet::new(), &[]);
        assert!(none.sampled_ranges.is_empty());
        assert_eq!(
            none.unobserved_ranges,
            vec![FrameRange { start: 0, end: 4 }]
        );
        let edge = film_coverage(1, 1, &BTreeSet::from([0]), &[]);
        assert_eq!(edge.sampled_ranges, vec![FrameRange { start: 0, end: 1 }]);
        assert!(edge.unobserved_ranges.is_empty());
    }

    /// SAI-206 AC1/AC3 (encoded): the report names required-cut
    /// continuity and film coverage independently; cut-sample pixel
    /// counts are the shot cameras' counts at the sampled frames.
    #[test]
    fn sai206_report_names_coverage_and_required_cut() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: encoding skipped");
            return;
        }
        let dir = tmpdir("sai206-coverage");
        let destination = dir.join("mini.mp4");
        let report = generate_with_program(
            &mini(),
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert!(report.required_cut_passed);
        assert_eq!(report.passed, report.required_cut_passed);
        let coverage = &report.film_coverage;
        assert_eq!((coverage.total_frames, coverage.encoded_frames), (8, 8));
        assert_eq!(coverage.measured_frames, 4);
        assert_eq!(
            coverage.sampled_ranges,
            vec![FrameRange { start: 2, end: 6 }]
        );
        assert_eq!(
            coverage.unobserved_ranges,
            vec![
                FrameRange { start: 0, end: 2 },
                FrameRange { start: 6, end: 8 },
            ]
        );
        assert_eq!(coverage.key_sample_frames, vec![3, 4]);
        let sampled: Vec<u32> = report.cuts[0]
            .samples
            .iter()
            .map(|s| s.montage_frame)
            .collect();
        assert_eq!(sampled, vec![2, 3, 4, 5]);
        assert!(
            report.cuts[0].samples.iter().all(|s| s.isolated_px > 0),
            "shot-view pixel counts at sampled frames: {:?}",
            report.cuts[0].samples
        );

        let mut inverted = mini();
        inverted.cameras[1].camera.eye = [0.0, 1.0, -8.0];
        let destination = dir.join("inverted.mp4");
        let report = generate_with_program(
            &inverted,
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert!(!report.required_cut_passed);
        assert_eq!(report.passed, report.required_cut_passed);
        assert_eq!(report.cuts[0].frame_before_cut, Some(3));
        assert_eq!(report.cuts[0].frame_after_cut, Some(4));
        assert_eq!(report.warnings.len(), 1);
        assert!(
            report.warnings[0].contains("F3→F4"),
            "{}",
            report.warnings[0]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn occupied_destination_stays_intact_and_no_encoder_means_no_partials() {
        let dir = tmpdir("ocupado");
        let destination = dir.join("mini.mp4");
        fs::write(&destination, b"original").unwrap();
        let err = generate_with_program(
            &mini(),
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("ffmpeg"),
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&destination).unwrap(), b"original");
        assert_eq!(leftovers(&dir), ["mini.mp4"]);
        let _ = fs::remove_dir_all(&dir);

        let dir = tmpdir("ausente");
        let destination = dir.join("mini.mp4");
        let err = generate_with_program(
            &mini(),
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("/nonexistent/ffmpeg-sai014-xyz"),
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE);
        assert!(!destination.exists());
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rehearsal_option_is_parsed_and_not_combined_with_preview() {
        let o = parse(&[
            "examples/el-paso-ensayo.json".into(),
            "--ensayo".into(),
            "/tmp/el-paso.mp4".into(),
        ])
        .unwrap();
        assert_eq!(o.rehearsal.as_deref(), Some("/tmp/el-paso.mp4"));
        assert!(
            parse(&[
                "examples/el-paso-ensayo.json".into(),
                "--ensayo=/tmp/el-paso.mp4".into(),
                "--preview=/tmp/extra.jpg".into(),
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "examples/el-paso-ensayo.json".into(),
                "--ensayo=/tmp/el-paso.mp4".into(),
                "--fotograma=576".into(),
            ])
            .is_err()
        );
        assert!(parse(&["examples/el-paso-ensayo.json".into(), "--ensayo".into()]).is_err());
    }

    fn el_paso() -> Rehearsal {
        serde_json::from_str(include_str!("../../examples/el-paso-ensayo.json")).unwrap()
    }

    fn world_at(doc: &Rehearsal, frame: u32, id: &str) -> glam::Vec3 {
        resolve_at(&doc.scene, frame)
            .iter()
            .find(|r| r.id == id)
            .expect("instancia resuelta")
            .world
    }

    /// SAI-014 AC1/AC2/AC3 on pre-codec geometry: intervals and
    /// cameras of the real document, poses separated before F576 and joined
    /// at F576, cart stop until F720 and direction at F815–F817.
    #[test]
    fn el_paso_meets_the_measurable_ac_facts() {
        let doc = el_paso();
        doc.validate().unwrap();
        assert_eq!(doc.film.fps, 24);
        assert_eq!(doc.film.frames(), 960);
        let ids: Vec<&str> = doc.film.shots.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "S01", "S02", "S03", "S04", "S05", "S06", "S07", "S08", "S09", "S10", "S11", "S12",
                "S13"
            ]
        );
        assert_eq!(doc.cameras.len(), 13);
        // S09 is the literal overhead of the script already exercised in modulos.json (published fixture name).
        let s09 = doc.cameras.iter().find(|p| p.id == "S09").unwrap();
        assert_eq!(s09.camera.eye, [0.0, 24.0, 0.0]);
        assert_eq!(s09.camera.target, [0.0, 0.0, 0.0]);
        assert_eq!(s09.camera.up, Some([0.0, 0.0, -1.0]));
        assert_eq!(s09.camera.mode, CameraMode::Fixed);
        // AC2 (world): at F480 the three centers are separated in Z; at
        // F575 gentle braking already leaves them within a millimeter of the
        // join, still without touching it; at F576 all three are at z = 0.
        for id in ["M1", "M2", "M3"] {
            assert!(
                world_at(&doc, 480, id).z.abs() >= 1.0,
                "{id} separado en F480: {}",
                world_at(&doc, 480, id).z
            );
            let z575 = world_at(&doc, 575, id).z;
            assert!(z575 != 0.0 && z575.abs() < 0.001, "{id} en F575: {z575}");
            assert_eq!(world_at(&doc, 576, id).z, 0.0, "{id} unido en F576");
        }
        // At F576 the three modules and the cart fall inside the overhead.
        for id in ["M1", "M2", "M3", "carro"] {
            let p = doc.film.locate(576).unwrap();
            let resolved = resolve_at(&doc.scene, p.world_frame);
            let camera = camera_at(doc.camera_of("S09"), &resolved, 0.0).unwrap();
            let center = resolved.iter().find(|r| r.id == id).unwrap().world;
            let (px, py) = camera.project(center).expect("center before the camera");
            assert!(
                (0.0..W as f32).contains(&px) && (0.0..H as f32).contains(&py),
                "{id} dentro del cenital en F576: ({px}, {py})"
            );
        }
        // AC3 (world): the cart does not move until the close at F720.
        assert_eq!(world_at(&doc, 719, "carro").x, -11.0);
        assert_eq!(world_at(&doc, 720, "carro").x, -11.0);
        for (frame, esperado) in [(815u32, -0.625f32), (816, -0.5), (817, -0.375)] {
            let x = world_at(&doc, frame, "carro").x;
            assert!(
                (x - esperado).abs() < 1e-4,
                "carro en F{frame}: {x} (esperado {esperado})"
            );
        }
        // AC3 (screen): the center advances rightward inside S11 and
        // inside S12; inverting only S12 sends it leftward.
        let dx_s11 = screen_point(&doc, 815).unwrap().0 - screen_point(&doc, 814).unwrap().0;
        let dx_s12 = screen_point(&doc, 817).unwrap().0 - screen_point(&doc, 816).unwrap().0;
        assert!(dx_s11 > 0.25, "S11 derecha en F815: {dx_s11}");
        assert!(dx_s12 > 0.25, "S12 derecha en F816: {dx_s12}");
        let mut inverted = doc.clone();
        for shot_cam in inverted.cameras.iter_mut().filter(|p| p.id == "S12") {
            shot_cam.camera.eye[2] = -11.0;
            if let Some(fin) = shot_cam.camera.eye_end.as_mut() {
                fin[2] = -11.0;
            }
        }
        let dx_inv =
            screen_point(&inverted, 817).unwrap().0 - screen_point(&inverted, 816).unwrap().0;
        assert!(dx_inv < -0.25, "S12 invertida a la izquierda: {dx_inv}");
        // The cart is also seen (not cropped) on both sides of the cut.
        for frame in [815u32, 816] {
            let (px, py) = screen_point(&doc, frame).expect("cart before the camera");
            assert!(
                (0.0..W as f32).contains(&px) && (0.0..H as f32).contains(&py),
                "carro en screen_point en F{frame}: ({px}, {py})"
            );
        }
    }

    /// SAI-148 Orbe reference document: one 84-frame shot whose
    /// declared hold freezes the world at 24 during [24, 60)
    /// while the keyframed camera keeps moving (doc-006).
    fn orbe() -> Rehearsal {
        serde_json::from_str(include_str!("../../examples/orbe-ensayo.json")).unwrap()
    }

    /// Reference eye/target of output frame `i`, from the
    /// doc-006 formulas in f64, components rounded to seven
    /// decimals as the reference prescribes.
    fn orbe_reference(i: u32) -> ([f64; 3], [f64; 3]) {
        let u = f64::from(i) / 83.0;
        let smooth = u * u * (3.0 - 2.0 * u);
        let azimuth = -0.95 + 1.98 * smooth;
        let radius = 5.75 - 0.58 * (std::f64::consts::PI * u).sin();
        let round = |v: f64| (v * 1.0e7).round() / 1.0e7;
        (
            [
                round(radius * azimuth.sin()),
                round(2.87 - 0.98 * u),
                round(radius * azimuth.cos()),
            ],
            [0.0, round(1.48 + 0.12 * u), 0.0],
        )
    }

    /// Reference world frame of a montage frame under the Orbe
    /// hold: identity before 24, frozen at 24, then montage − 36.
    fn orbe_world(montage: u32) -> u32 {
        if montage < 24 {
            montage
        } else if montage < 60 {
            24
        } else {
            montage - 36
        }
    }

    /// Reference planet centre at world frame `w` (doc-006).
    fn orbe_planet(dist: f64, incl: f64, axis: f64, phase: f64, speed: f64, w: u32) -> Vec3 {
        let q = phase + speed * f64::from(w) / 24.0;
        let x = dist * q.cos();
        let z = dist * incl.cos() * q.sin();
        let y = 1.63 + dist * incl.sin() * q.sin();
        Vec3::new(
            (x * axis.cos() - z * axis.sin()) as f32,
            y as f32,
            (x * axis.sin() + z * axis.cos()) as f32,
        )
    }

    /// SAI-148 AC1: the keyframed Orbe shot round-trips through
    /// `PreparedRehearsal` as one shot with no invented cuts, and
    /// its effective camera agrees with every reference ray and
    /// projection within 0.01 px at 576 × 324 — early, middle
    /// and late distances included (radius in, then back out).
    #[test]
    fn sai148_orbe_reference_agrees_within_a_hundredth_pixel() {
        let doc = orbe();
        doc.validate().unwrap();
        assert_eq!(doc.film.shots.len(), 1, "one shot, zero invented cuts");
        assert_eq!(doc.film.frames(), 84);
        let sampler = PreparedRehearsal::new(&doc);
        let mut distances = [0.0f32; 3];
        let mut worst_px = 0.0f32;
        let mut worst_at = String::new();
        for i in 0..84u32 {
            let sample = sampler.sample(i).unwrap();
            assert_eq!(sample.shot.as_str(), "uno", "frame {i}");
            assert_eq!(sample.world_frame, orbe_world(i), "frame {i} world");
            let (eye_ref, target_ref) = orbe_reference(i);
            let eye_ref = Vec3::new(eye_ref[0] as f32, eye_ref[1] as f32, eye_ref[2] as f32);
            let target_ref = Vec3::new(
                target_ref[0] as f32,
                target_ref[1] as f32,
                target_ref[2] as f32,
            );
            assert!(
                (sample.camera.eye - eye_ref).length() < 1.0e-4,
                "frame {i}: eye {} vs reference {eye_ref}",
                sample.camera.eye
            );
            assert!(
                (sample.camera.target - target_ref).length() < 1.0e-4,
                "frame {i}: target {} vs reference {target_ref}",
                sample.camera.target
            );
            if [0, 42, 83].contains(&i) {
                distances[[0, 42, 83].iter().position(|&x| x == i).unwrap()] =
                    (sample.camera.eye - sample.camera.target).length();
            }
            // Reference camera from the formula, independent of
            // the declared keys: cast its rays onto a far plane
            // and through the sampled camera, in pixels.
            let reference = ResolvedCamera::new(&Camera {
                eye: eye_ref.to_array(),
                eye_end: None,
                target: target_ref.to_array(),
                target_actor: None,
                fov_deg: 35.0,
                up: None,
                mode: CameraMode::Fixed,
            })
            .unwrap();
            for y in (0..H).step_by(27) {
                for x in (0..W).step_by(31) {
                    let point = eye_ref + reference.ray(x, y) * 10.0;
                    let (px, py) = sample
                        .resolved_camera
                        .project(point)
                        .unwrap_or_else(|| panic!("frame {i} pixel ({x},{y}) behind camera"));
                    // project() returns continuous image coordinates;
                    // ray(x, y) casts through the pixel centre.
                    let diff = (px - (x as f32 + 0.5)).hypot(py - (y as f32 + 0.5));
                    if diff > worst_px {
                        worst_px = diff;
                        worst_at = format!("frame {i} ray pixel ({x},{y}) -> ({px},{py})");
                    }
                }
            }
            // Scene projections: sun centre and the three planets
            // at this frame's world pose, both cameras.
            let w = orbe_world(i);
            let points = [
                Vec3::new(0.0, 1.63, 0.0),
                orbe_planet(1.26, 0.46, 0.28, 0.42, 1.83, w),
                orbe_planet(0.94, 1.04, 2.10, 3.23, -2.30, w),
                orbe_planet(1.18, 1.26, -0.56, 1.60, 1.67, w),
            ];
            for point in points {
                let expected = reference.project(point).expect("point before camera");
                let actual = sample
                    .resolved_camera
                    .project(point)
                    .expect("point before sampled camera");
                let diff = (actual.0 - expected.0).hypot(actual.1 - expected.1);
                if diff > worst_px {
                    worst_px = diff;
                    worst_at = format!(
                        "frame {i} world {w} point {point} expected {expected:?} actual {actual:?}"
                    );
                }
            }
        }
        assert!(
            worst_px < 0.01,
            "worst ray/projection disagreement {worst_px} px at {worst_at}"
        );
        assert!(
            distances[1] < distances[0] && distances[1] < distances[2],
            "radius dips in the middle: early {}, middle {}, late {}",
            distances[0],
            distances[1],
            distances[2]
        );
    }

    /// SAI-148 AC2: during [24, 61) the world pose is one frozen
    /// sample while all 37 eyes and targets are distinct, the
    /// target rises without ever falling back to the origin, and
    /// reverse seeks are identical (60, 24, 60 included).
    #[test]
    fn sai148_freeze_holds_one_pose_while_37_cameras_move() {
        let doc = orbe();
        doc.validate().unwrap();
        let sampler = PreparedRehearsal::new(&doc);
        let at60 = sampler.sample(60).unwrap();
        let at24 = sampler.sample(24).unwrap();
        let at60_again = sampler.sample(60).unwrap();
        assert_eq!(at60.world_frame, 24);
        assert_eq!(at24.world_frame, 24);
        let bits = |v: Vec3| (v.x.to_bits(), v.y.to_bits(), v.z.to_bits());
        assert_eq!(
            (bits(at60.camera.eye), bits(at60.camera.target)),
            (bits(at60_again.camera.eye), bits(at60_again.camera.target)),
            "seeking 60, 24, 60 must reproduce 60 exactly"
        );
        assert_ne!(at60.camera.eye, at24.camera.eye, "camera moved in the hold");

        let frozen = sampler.sample_range(
            crate::film::FrameInterval { start: 24, end: 61 },
            None,
            &Appearance::no_effects(),
        );
        let frozen = frozen.unwrap();
        assert_eq!(frozen.len(), 37);
        let mut eyes = BTreeSet::new();
        let mut targets = BTreeSet::new();
        let mut previous_y = f32::NEG_INFINITY;
        for sample in &frozen {
            assert_eq!(sample.world_frame, 24, "one world sample");
            assert_eq!(sample.pose_digest, at24.pose_digest, "one frozen pose");
            assert_ne!(sample.camera.target, Vec3::ZERO, "target never the origin");
            assert!(
                sample.camera.target.y > previous_y,
                "target rises through the hold: {} after {previous_y}",
                sample.camera.target.y
            );
            previous_y = sample.camera.target.y;
            eyes.insert((
                sample.camera.eye.x.to_bits(),
                sample.camera.eye.y.to_bits(),
                sample.camera.eye.z.to_bits(),
            ));
            targets.insert((
                sample.camera.target.x.to_bits(),
                sample.camera.target.y.to_bits(),
                sample.camera.target.z.to_bits(),
            ));
        }
        assert_eq!(eyes.len(), 37, "37 distinct eyes");
        assert_eq!(targets.len(), 37, "37 distinct targets");

        let forward: Vec<(u32, u32, u32, u32, u32, u32)> = (0..84)
            .map(|i| {
                let s = sampler.sample(i).unwrap();
                (
                    s.camera.eye.x.to_bits(),
                    s.camera.eye.y.to_bits(),
                    s.camera.eye.z.to_bits(),
                    s.camera.target.x.to_bits(),
                    s.camera.target.y.to_bits(),
                    s.camera.target.z.to_bits(),
                )
            })
            .collect();
        let backward: Vec<(u32, u32, u32, u32, u32, u32)> = (0..84)
            .rev()
            .map(|i| {
                let s = sampler.sample(i).unwrap();
                (
                    s.camera.eye.x.to_bits(),
                    s.camera.eye.y.to_bits(),
                    s.camera.eye.z.to_bits(),
                    s.camera.target.x.to_bits(),
                    s.camera.target.y.to_bits(),
                    s.camera.target.z.to_bits(),
                )
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert_eq!(forward, backward, "reverse seeks are identical");
    }

    /// SAI-148 AC1/AC3 round-trips: the Orbe path document
    /// serializes and re-reads with identical sampling, and the
    /// existing endpoint documents keep round-tripping without
    /// inventing a `path` key.
    #[test]
    fn sai148_round_trips_and_endpoint_documents_stay_unchanged() {
        let doc = orbe();
        let text = serde_json::to_string(&doc).unwrap();
        assert!(text.contains("\"path\""), "declared path is serialized");
        assert!(
            text.contains("\"lineal\""),
            "sampling policy is serialized explicitly"
        );
        let again: Rehearsal = serde_json::from_str(&text).unwrap();
        again.validate().unwrap();
        assert_eq!(serde_json::to_string(&again).unwrap(), text);
        let path = again.cameras[0].path.as_ref().unwrap();
        assert_eq!(path.sampling, CameraPathSampling::Linear);
        assert_eq!(path.keys.len(), 84);
        let before = PreparedRehearsal::new(&doc);
        let after = PreparedRehearsal::new(&again);
        for i in [0, 24, 60, 83] {
            let (a, b) = (before.sample(i).unwrap(), after.sample(i).unwrap());
            assert_eq!(a.camera.eye, b.camera.eye, "frame {i}");
            assert_eq!(a.camera.target, b.camera.target, "frame {i}");
        }

        for existing in [el_paso(), mini()] {
            let text = serde_json::to_string(&existing).unwrap();
            assert!(
                !text.contains("\"path\""),
                "endpoint documents gain no path key"
            );
            let reparsed: Rehearsal = serde_json::from_str(&text).unwrap();
            reparsed.validate().unwrap();
            assert_eq!(
                serde_json::to_string(&reparsed).unwrap(),
                text,
                "existing endpoint document round-trips unchanged"
            );
        }

        // The declared smooth policy shapes each segment with the
        // v1 smoothing: quarter segment advances 0.15625.
        let smooth_path = CameraPath {
            sampling: CameraPathSampling::Smooth,
            keys: vec![
                CameraPathKey {
                    u: 0.0,
                    eye: [0.0, 0.0, 8.0],
                    target: [0.0, 0.0, 0.0],
                },
                CameraPathKey {
                    u: 1.0,
                    eye: [8.0, 0.0, 8.0],
                    target: [0.0, 4.0, 0.0],
                },
            ],
        };
        let (eye, target) = smooth_path.sample(0.25).unwrap();
        assert_eq!(eye, Vec3::new(1.25, 0.0, 8.0));
        assert_eq!(target, Vec3::new(0.0, 0.625, 0.0));
    }

    /// SAI-148 AC3: incompatible modes, end gaps, ambiguous or
    /// decreasing knots, singular keys, out-of-range or
    /// non-finite data and excessive key counts are rejected by
    /// whole-document validation — before any frame is drawn —
    /// and sampling an invalid path fails instead of guessing.
    #[test]
    fn sai148_rejects_incompatible_gapped_ambiguous_and_singular_paths() {
        let base = orbe();
        let path_at = |doc: &Rehearsal| doc.cameras[0].path.as_ref().unwrap().clone();
        let mut cases: Vec<(String, Rehearsal, &str, &str)> = Vec::new();
        let mut fixed = base.clone();
        fixed.cameras[0].camera.mode = CameraMode::Fixed;
        cases.push((
            "path keys under fixed mode".into(),
            fixed,
            INVALID_DIMENSION,
            "camaras[0].path",
        ));
        let mut missing = base.clone();
        missing.cameras[0].path = None;
        cases.push((
            "path mode without keys".into(),
            missing,
            INVALID_DIMENSION,
            "camaras[0].path",
        ));
        let mut actor = base.clone();
        actor.cameras[0].camera.target_actor = Some("sol".into());
        cases.push((
            "path target declared as actor".into(),
            actor,
            INVALID_DIMENSION,
            "camaras[0].camera.target_actor",
        ));
        let mut end = base.clone();
        end.cameras[0].camera.eye_end = Some([0.0, 2.0, 6.0]);
        cases.push((
            "path mode with eye_end".into(),
            end,
            INVALID_DIMENSION,
            "camaras[0].camera.eye_end",
        ));
        let mut gap_start = base.clone();
        gap_start.cameras[0].path.as_mut().unwrap().keys[0].u = 0.05;
        cases.push((
            "gap before first key".into(),
            gap_start,
            INVALID_DIMENSION,
            "camaras[0].path.keys[0].u",
        ));
        let mut gap_end = base.clone();
        gap_end.cameras[0].path.as_mut().unwrap().keys[83].u = 0.95;
        cases.push((
            "gap after last key".into(),
            gap_end,
            INVALID_DIMENSION,
            "camaras[0].path.keys[83].u",
        ));
        let mut duplicate = base.clone();
        duplicate.cameras[0].path.as_mut().unwrap().keys[1].u = 0.0;
        cases.push((
            "ambiguous knot".into(),
            duplicate,
            "contradictory_key",
            "camaras[0].path.keys[1].u",
        ));
        let mut decreasing = base.clone();
        {
            let keys = &mut decreasing.cameras[0].path.as_mut().unwrap().keys;
            keys[5].u = keys[4].u - 0.001;
        }
        cases.push((
            "decreasing knots".into(),
            decreasing,
            INVALID_DIMENSION,
            "camaras[0].path.keys[5].u",
        ));
        let mut singular = base.clone();
        {
            let keys = &mut singular.cameras[0].path.as_mut().unwrap().keys;
            keys[10].target = keys[10].eye;
        }
        cases.push((
            "singular key".into(),
            singular,
            INVALID_DIMENSION,
            "camaras[0].path.keys[10].target",
        ));
        let mut range = base.clone();
        range.cameras[0].path.as_mut().unwrap().keys[10].u = 1.5;
        cases.push((
            "key time out of range".into(),
            range,
            INVALID_DIMENSION,
            "camaras[0].path.keys[10].u",
        ));
        let mut nonfinite = base.clone();
        nonfinite.cameras[0].path.as_mut().unwrap().keys[3].eye[1] = f32::NAN;
        cases.push((
            "non-finite key eye".into(),
            nonfinite,
            INVALID_DIMENSION,
            "camaras[0].path.keys[3].eye",
        ));
        let mut excessive = base.clone();
        {
            let path = excessive.cameras[0].path.as_mut().unwrap();
            let extra = path.keys[1].clone();
            for _ in 0..173 {
                path.keys.push(extra.clone());
            }
        }
        cases.push((
            "excessive key count".into(),
            excessive,
            INVALID_SCENE,
            "camaras[0].path.keys",
        ));
        let mut empty = base.clone();
        empty.cameras[0].path.as_mut().unwrap().keys.clear();
        cases.push((
            "empty path".into(),
            empty,
            INVALID_SCENE,
            "camaras[0].path.keys",
        ));

        assert_eq!(path_at(&base).keys.len(), 84);
        for (name, doc, code, datum) in &cases {
            let err = doc.validate().unwrap_err();
            assert_eq!(err.code, *code, "{name}: {err:?}");
            assert_eq!(err.path.as_deref(), Some(*datum), "{name}: {err:?}");
        }
        // Sampling an invalid path fails explicitly; it never
        // interpolates around an ambiguous knot.
        let mut invalid = base.clone();
        invalid.cameras[0].path.as_mut().unwrap().keys[1].u = 0.0;
        let sampler = PreparedRehearsal::new(&invalid);
        assert!(sampler.sample(0).is_err(), "invalid path must not sample");
        // And camera_at refuses path mode outright: without the
        // keys it would have to guess eye and target.
        let sampler = PreparedRehearsal::new(&base);
        let sample = sampler.sample(0).unwrap();
        let err = camera_at(&base.cameras[0].camera, &sample.resolved, 0.0).unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION);
        assert_eq!(err.path.as_deref(), Some("camera.path"));
    }

    /// SAI-148 consumer serialization: a path shot publishes its
    /// mode and declared keys in the manifest, and endpoint
    /// shots in the same document gain no `path` key.
    #[test]
    fn sai148_path_shot_publishes_declared_path_in_manifest() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg absent: manifest check skipped");
            return;
        }
        let mut doc = mini();
        doc.cameras[0].camera.mode = CameraMode::Path;
        doc.cameras[0].path = Some(CameraPath {
            sampling: CameraPathSampling::Linear,
            keys: vec![
                CameraPathKey {
                    u: 0.0,
                    eye: [0.0, 1.0, 8.0],
                    target: [0.0, 0.0, 0.0],
                },
                CameraPathKey {
                    u: 0.5,
                    eye: [2.0, 1.0, 6.0],
                    target: [0.0, 0.5, 0.0],
                },
                CameraPathKey {
                    u: 1.0,
                    eye: [0.0, 1.0, 8.0],
                    target: [0.0, 0.0, 0.0],
                },
            ],
        });
        doc.validate().unwrap();
        let dir = tmpdir("sai148-manifest");
        let destination = dir.join("mini.mp4");
        let report = generate_with_program(
            &doc,
            destination.to_str().unwrap(),
            &Appearance::no_effects(),
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report.shots[0].mode, "path");
        assert_eq!(report.shots[1].mode, "fija");
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        let shots = manifest["shots"].as_array().unwrap();
        assert_eq!(shots[0]["modo"], "path");
        assert_eq!(shots[0]["path"]["sampling"], "lineal");
        assert_eq!(shots[0]["path"]["keys"].as_array().unwrap().len(), 3);
        assert_eq!(
            shots[0]["path"]["keys"][1]["eye"],
            serde_json::json!([2.0, 1.0, 6.0])
        );
        assert!(
            shots[1].get("path").is_none(),
            "endpoint shot gains no path key: {shots:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// Optional dump (SAI014_DUMP_DIR) of pre-codec RGB of
    /// F575/F576/F815/F816 of El paso, for external still review.
    #[test]
    fn dump_pre_codec_rgb() {
        let Ok(dir) = std::env::var("SAI014_DUMP_DIR") else {
            return;
        };
        let doc = el_paso();
        doc.validate().unwrap();
        for frame in [575u32, 576, 720, 815, 816] {
            let p = doc.film.locate(frame).unwrap();
            let len = p.shot.end - p.shot.start;
            let u = p.local_frame as f32 / (len - 1) as f32;
            let resolved = resolve_at(&doc.scene, p.world_frame);
            let camera = camera_at(doc.camera_of(&p.shot.id), &resolved, u).unwrap();
            let (imagen, _, _) = draw_with(
                &resolved,
                &camera,
                &doc.scene.road,
                &doc.scene.subject,
                &Appearance::no_effects(),
                false,
            );
            fs::write(Path::new(&dir).join(format!("F{frame}.rgb")), imagen).unwrap();
        }
    }
}
