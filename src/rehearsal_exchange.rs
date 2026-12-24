//! Rehearsal conditioning exchange with Media candidates
//! (SAI-238, key M09 of Media 2026-12-23 v2).
//!
//! Three steps stay separate here, on public seams only:
//!
//! 1. **Export (Director/Rehearsal side).**
//!    [`export_conditioning_pack`] derives a typed
//!    [`ConditioningPack`] from a validated
//!    [`crate::modules::rehearsal::Rehearsal`]: the film
//!    (source) revision — the same digest the Director
//!    report publishes as its `revision`
//!    (`crate::lab::director_report_with_ctx` reads
//!    `film.revision()`) — the integer timebase the
//!    rehearsal encodes at, the render dimensions, the
//!    coordinate conventions the samples use, and one row
//!    per montage shot carrying the declared camera mode
//!    and a digest of the declared shot camera (SAI-250):
//!    a camera-only change moves the pack digest while
//!    the film revision and the sampled pose stay put
//!    (the film revision hashes the montage alone —
//!    cameras live beside it, SAI-253), so the
//!    `expected_revision` promotion gate is unaffected
//!    by a camera edit. Export is pure derivation: it
//!    draws nothing, encodes nothing and needs no
//!    Python, no models and no Media runtime (AC5).
//! 2. **Production (Media side).** [`condition_sample`]
//!    resolves one montage frame of the existing rehearsal
//!    through the public `PreparedRehearsal` sampler
//!    (shot, three clocks, pose digest, effective camera);
//!    [`conditioned_request`] binds those facts to the
//!    pack, and [`conditioned_recipe_request`] maps them
//!    onto the typed SAI-231 recipe request with the pack
//!    dimensions forced. A caller-supplied
//!    [`CandidateExecutor`] turns the request into bytes;
//!    [`produce_candidate`] wraps the result as a sealed
//!    [`MediaCandidate`] with its receipt (requested vs
//!    effective facts, artifact digest, evidence scope —
//!    the SAI-219 receipt discipline). Production writes
//!    at most an inert candidate record: it can never
//!    approve anything, and the real ComfyUI path enters
//!    only as executor output (SAI-225 handle digest plus
//!    reference, see [`ProducedArtifact::from_comfy_handle`]).
//!    The shipped [`DeterministicFakeExecutor`] is a
//!    labelled **mock**: deterministic bytes derived from
//!    the request, no ComfyUI, Python or model ran.
//! 3. **Promotion (Director side, alone).**
//!    [`promote_candidate`] is the only function here that
//!    writes an approval. It requires the caller's
//!    expected revision to equal both the pack's source
//!    revision and the candidate's, its clock and
//!    dimensions to still match the pack, and — since
//!    SAI-253 — the candidate's per-shot dependency
//!    digest ([`shot_dependency_digest`]) to recompute
//!    over the current pack; any mismatch rejects
//!    before the store is touched, so an approved
//!    candidate stays byte-identical (AC2/AC3). The
//!    per-shot digest binds the candidate's shot row
//!    (range, world interval, camera digest), the
//!    pack facts applicable to that shot (source
//!    revision, fps, dimensions, coordinates), the
//!    sealed frame facts (montage/local/world indices
//!    and pose digest), and the rows of every shot
//!    sharing its world interval — overlapping world
//!    intervals share world frames and therefore
//!    poses, so those shots invalidate together.
//!    Merely adjacent intervals (touching at an
//!    endpoint) or coincidentally equal poses at
//!    disjoint world frames are not dependencies.
//!    Editing one shot's camera therefore leaves an
//!    independent shot's candidate promotable against
//!    the new pack with no re-production, while the
//!    edited shot's own old candidate — and any
//!    world-overlapping dependent's — goes stale in
//!    both directions. Candidates sealed before
//!    SAI-253 carry no per-shot digest: they keep the
//!    pre-existing exact-global-pack rule (promotable
//!    only against the very pack digest they were
//!    conditioned under, stale against any other) —
//!    fail-closed reuse is never granted by guessing.
//!    The store is one directory: immutable
//!    `candidates/<id>.json` records plus the single
//!    `approved.json` pointer promotion moves. No
//!    pixel determinism is claimed anywhere here: the
//!    seal binds conditioning facts, not rendered
//!    bytes beyond the artifact digest production
//!    recorded.
//!
//! The export and promotion paths import no Media runtime
//! code: the recipe mapping is compile-time typing only,
//! and a missing Media backend degrades production (the
//! executor fails or is absent), never the pack seam or
//! the Director rehearsal/director surfaces (AC5).

use crate::media_recipe::ComfyRecipeRequest;
use crate::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use crate::scene::{H, W};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Schema of the exported conditioning pack.
pub const CONDITIONING_PACK_SCHEMA: &str = "saiakera.rehearsal-conditioning.v1";
/// Schema of one sealed Media candidate artifact record.
pub const CANDIDATE_SCHEMA: &str = "saiakera.rehearsal-media-candidate.v1";
/// Schema of the candidate receipt inside a candidate record.
pub const CANDIDATE_RECEIPT_SCHEMA: &str = "saiakera.rehearsal-media-candidate-receipt.v1";
/// Schema of the store approval pointer.
pub const APPROVED_SCHEMA: &str = "saiakera.rehearsal-media-approved.v1";
/// Schema of a promotion receipt.
pub const PROMOTION_RECEIPT_SCHEMA: &str = "saiakera.rehearsal-media-promotion.v1";
/// Schema of the conditioned Media request.
pub const CONDITIONED_REQUEST_SCHEMA: &str = "saiakera.rehearsal-media-request.v1";
/// Backend label of the shipped deterministic executor: a
/// mock. No ComfyUI server, Python interpreter or model
/// participates in what it produces.
pub const FAKE_BACKEND: &str = "deterministic-fake-mock";
/// The expected revision no longer names the pack or the
/// candidate (or the pack digest moved): stale, refused
/// before the store is touched.
pub const STALE_REVISION: &str = "stale_revision";
/// The candidate clock (rate or frame indices) disagrees
/// with the pack shot table.
pub const WRONG_CLOCK: &str = "wrong_clock";
/// The candidate dimensions disagree with the pack.
pub const DIMENSION_MISMATCH: &str = "dimension_mismatch";
/// The pack digest does not recompute over the pack.
pub const PACK_DIGEST_MISMATCH: &str = "pack_digest_mismatch";
/// The requested candidate id is not in the store.
pub const CANDIDATE_NOT_FOUND: &str = "candidate_not_found";
/// A stored candidate or approval is unreadable or its
/// sealed digest does not recompute.
pub const CANDIDATE_CORRUPT: &str = "candidate_corrupt";
/// The rehearsal document does not validate, so no pack
/// can be exported from it.
pub const INVALID_PACK: &str = "invalid_pack";
/// A conditioning request is outside the pack (unknown
/// shot, frame outside the montage, bad executor output).
pub const INVALID_REQUEST: &str = "invalid_conditioning_request";
/// Scope of every candidate receipt produced here.
pub const CANDIDATE_SCOPE: &str =
    "Conditioned candidate only: the executor rendered the named rehearsal \
frame at the pack dimensions and clock; approval exists only after a \
Director promotion receipt names this candidate digest";

/// Exchange refusal, with the stable code the client reads.
#[derive(Debug, Clone)]
pub struct ExchangeError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, when one applies.
    pub path: Option<String>,
}
impl ExchangeError {
    fn new(code: &'static str, message: impl Into<String>, path: Option<&str>) -> Self {
        Self {
            code,
            message: message.into(),
            path: path.map(str::to_string),
        }
    }
}
impl fmt::Display for ExchangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ExchangeError {}
impl Serialize for ExchangeError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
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

/// Result of an exchange operation.
pub type ExchangeResult<T> = Result<T, ExchangeError>;

fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|key| format!("{}:{}", key, canonical(&map[*key])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", parts.join(","))
        }
        other => other.to_string(),
    }
}

fn digest_of(value: &Value) -> String {
    blake3::hash(canonical(value).as_bytes())
        .to_hex()
        .to_string()
}

fn is_hex64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// Integer timebase of the rehearsal montage: the rate the
/// rehearsal encodes at (its published integer path rejects
/// a rational `frame_rate`), the montage length, and the
/// duration as a reduced fraction plus its display float.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timebase {
    /// Frames per second (integer montage rate).
    pub fps: u32,
    /// Output (montage) frames of the rehearsal.
    pub total_frames: u32,
    /// Duration numerator in seconds (`total_frames / fps`, reduced).
    pub duration_numerator: u64,
    /// Duration denominator in seconds.
    pub duration_denominator: u64,
    /// Duration in seconds (`total_frames / fps`, display only).
    pub duration_seconds: f64,
}

/// Render dimensions every conditioned candidate must keep:
/// the scene width/height the rehearsal draws at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Coordinate conventions the pack's facts are read under:
/// world positions and cameras in meters (the rehearsal
/// sampler's unit), screen positions in pixels with the
/// origin at the top-left corner, x rightward and y
/// downward — exactly the projection the drawing surface
/// applies (`(sx + 1) * 0.5 * W`, `(1 - sy) * 0.5 * H`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinateConventions {
    /// World unit for positions and camera facts.
    pub world_units: String,
    /// Screen unit for pixel positions.
    pub screen_units: String,
    /// Screen origin corner.
    pub screen_origin: String,
    /// Direction screen x grows.
    pub screen_x_direction: String,
    /// Direction screen y grows.
    pub screen_y_direction: String,
}

/// One montage shot row of the pack: montage range, world
/// origin and world interval end under the shot's declared
/// time mapping (identity when unmapped), and the declared
/// camera mode word the rehearsal publishes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditioningShot {
    /// Shot identifier, as in the film montage.
    pub shot: String,
    /// First montage frame of the shot.
    pub montage_start: u32,
    /// Montage frame after the shot's last one.
    pub montage_end: u32,
    /// Declared world origin of the shot.
    pub world_origin: u32,
    /// World interval end, exclusive, under the mapping.
    pub world_end: u32,
    /// Declared camera mode (`fixed`, `travelling`, ...).
    pub camera_mode: String,
    /// Blake3 of the canonical declared shot camera
    /// (camera endpoints, mode, path and authored orbit;
    /// the shot id and the script-translation note are
    /// excluded — the note documents the choice and never
    /// alters a verdict). The film revision hashes the
    /// montage alone, so without this digest a camera-only
    /// change would leave the pack digest — and every
    /// candidate conditioned under it — apparently current
    /// (SAI-250). Empty only on a pack predating the
    /// binding, which [`ConditioningPack::validate_digest`]
    /// refuses rather than promoting under.
    #[serde(default)]
    pub camera_digest: String,
}

/// Typed conditioning pack exported from one rehearsal
/// (AC1): source revision, timebase, dimensions,
/// coordinate conventions and the shot table, sealed by
/// `pack_digest` (Blake3 of the canonical pack with the
/// digest field empty). Serializing and re-reading changes
/// nothing (round-trip).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditioningPack {
    /// Pack schema ([`CONDITIONING_PACK_SCHEMA`]).
    pub schema: String,
    /// Rehearsal document name.
    pub rehearsal: String,
    /// Film identifier inside the rehearsal.
    pub film: String,
    /// Source revision: `film.revision()` of the rehearsal
    /// montage, the digest Director surfaces publish.
    pub source_revision: String,
    /// Integer montage timebase.
    pub timebase: Timebase,
    /// Draw dimensions candidates must match.
    pub dimensions: Dimensions,
    /// Coordinate conventions of every exported fact.
    pub coordinates: CoordinateConventions,
    /// One row per montage shot, in montage order.
    pub shots: Vec<ConditioningShot>,
    /// Blake3 of the canonical pack (this field empty).
    pub pack_digest: String,
}
impl ConditioningPack {
    /// Recomputed pack digest (this pack with the digest
    /// field empty), the value promotion re-derives.
    pub fn compute_digest(&self) -> String {
        let mut probe = self.clone();
        probe.pack_digest = String::new();
        digest_of(&serde_json::to_value(&probe).unwrap_or(Value::Null))
    }
    /// Refuses a pack whose sealed digest does not
    /// recompute, or whose schema/rows are inconsistent.
    pub fn validate_digest(&self) -> ExchangeResult<()> {
        if self.schema != CONDITIONING_PACK_SCHEMA {
            return Err(ExchangeError::new(
                INVALID_PACK,
                format!("unknown conditioning pack schema `{}`", self.schema),
                Some("schema"),
            ));
        }
        if self.source_revision.trim().is_empty() {
            return Err(ExchangeError::new(
                INVALID_PACK,
                "the pack declares no source revision",
                Some("source_revision"),
            ));
        }
        if self.timebase.fps == 0 || self.shots.is_empty() {
            return Err(ExchangeError::new(
                INVALID_PACK,
                "the pack timebase or shot table is empty",
                Some("timebase"),
            ));
        }
        // A shot without its declared-camera digest predates
        // the SAI-250 binding (or was hand-made): its pack
        // digest cannot be trusted to move when the camera
        // moves, so refuse it whole instead of letting a
        // stale-viewpoint candidate promote under it.
        if let Some(row) = self.shots.iter().find(|row| row.camera_digest.is_empty()) {
            return Err(ExchangeError::new(
                INVALID_PACK,
                format!(
                    "shot `{}` carries no declared-camera digest; re-export the pack from the rehearsal",
                    row.shot
                ),
                Some("shots.camera_digest"),
            ));
        }
        if self.compute_digest() != self.pack_digest {
            return Err(ExchangeError::new(
                PACK_DIGEST_MISMATCH,
                "the pack digest does not recompute over the pack; re-export it from the rehearsal",
                Some("pack_digest"),
            ));
        }
        Ok(())
    }
    /// The pack row of one shot, when the montage has it.
    pub fn shot(&self, shot: &str) -> Option<&ConditioningShot> {
        self.shots.iter().find(|row| row.shot == shot)
    }
}

/// Whether two pack rows share world frames: their
/// `[world_origin, world_end)` intervals overlap with
/// positive length. Touching at an endpoint is
/// adjacency, not sharing; an empty interval shares
/// nothing.
fn world_intervals_overlap(a: &ConditioningShot, b: &ConditioningShot) -> bool {
    a.world_origin < a.world_end
        && b.world_origin < b.world_end
        && a.world_origin < b.world_end
        && b.world_origin < a.world_end
}

/// Rows of the shots materially dependent on `row`
/// (SAI-253), in pack (montage) order: the transitive
/// closure of world-interval overlap, excluding the
/// row itself. Shots whose intervals overlap sample
/// one another's world frames — the same world frame
/// resolves through the same scene pose whichever
/// shot reads it — so a conditioning change to any
/// of them is a conditioning change to all of them.
/// The closure is fail-closed: dependence propagates
/// through intermediaries even when the endpoints do
/// not themselves overlap.
fn dependent_rows<'a>(
    pack: &'a ConditioningPack,
    row: &ConditioningShot,
) -> Vec<&'a ConditioningShot> {
    let mut member: Vec<bool> = pack
        .shots
        .iter()
        .map(|candidate| candidate.shot != row.shot && world_intervals_overlap(row, candidate))
        .collect();
    loop {
        let mut grown = false;
        for (index, candidate) in pack.shots.iter().enumerate() {
            if member[index] || candidate.shot == row.shot {
                continue;
            }
            if pack
                .shots
                .iter()
                .zip(member.iter())
                .any(|(other, is_member)| *is_member && world_intervals_overlap(other, candidate))
            {
                member[index] = true;
                grown = true;
            }
        }
        if !grown {
            break;
        }
    }
    pack.shots
        .iter()
        .zip(member.iter())
        .filter_map(|(candidate, is_member)| is_member.then_some(candidate))
        .collect()
}

/// Per-shot dependency digest (SAI-253): Blake3 over
/// the canonical JSON of the shot's own pack row, the
/// rows of its world-overlapping dependents (see
/// [`dependent_rows`]), the pack facts applicable to
/// the shot (source revision, fps, dimensions,
/// coordinates) and one sealed frame's facts
/// (montage/local/world indices and pose digest).
/// Recomputable from the pack plus those frame facts
/// alone — no sampler or executor runs — which is
/// what promotion re-derives against the current
/// pack. A camera edit to another, independent shot
/// moves the global pack digest but none of these
/// inputs, so an untouched shot's digest survives;
/// an edit to the shot itself, to a dependent, or to
/// the montage (`source_revision`) moves it.
pub fn shot_dependency_digest(
    pack: &ConditioningPack,
    shot: &str,
    montage_frame: u32,
    local_frame: u32,
    world_frame: u32,
    pose_digest: &str,
) -> ExchangeResult<String> {
    let row = pack.shot(shot).ok_or_else(|| {
        ExchangeError::new(
            INVALID_REQUEST,
            format!("shot `{shot}` is not in the conditioning pack"),
            Some("sample.shot"),
        )
    })?;
    let dependencies: Vec<Value> = dependent_rows(pack, row)
        .iter()
        .map(|dep| serde_json::to_value(dep).unwrap_or(Value::Null))
        .collect();
    Ok(digest_of(&serde_json::json!({
        "domain": "saiakera.shot-dependency.v1",
        "source_revision": pack.source_revision,
        "fps": pack.timebase.fps,
        "dimensions": pack.dimensions,
        "coordinates": pack.coordinates,
        "shot": row,
        "dependencies": dependencies,
        "frame": {
            "montage_frame": montage_frame,
            "local_frame": local_frame,
            "world_frame": world_frame,
            "pose_digest": pose_digest,
        },
    })))
}

/// Exports the conditioning pack of a validated rehearsal
/// (AC1). Pure derivation over the document's public
/// reading: the document is validated whole first (its own
/// refusal keeps its message under [`INVALID_PACK`]), the
/// source revision is `doc.film.revision()`, the timebase
/// is the integer rate the rehearsal encodes at, and the
/// dimensions are the scene draw size. Nothing is drawn,
/// encoded or sent anywhere.
pub fn export_conditioning_pack(doc: &Rehearsal) -> ExchangeResult<ConditioningPack> {
    doc.validate().map_err(|e| {
        ExchangeError::new(
            INVALID_PACK,
            format!(
                "rehearsal does not validate, so no pack can be exported: {}: {}",
                e.code, e.message
            ),
            e.path.as_deref(),
        )
    })?;
    let fps = u32::from(doc.film.fps);
    let total_frames = doc.film.frames();
    let divisor = gcd(u64::from(total_frames), u64::from(fps));
    let shots: Vec<ConditioningShot> = doc
        .film
        .shots
        .iter()
        .map(|shot| {
            let shot_camera = doc.cameras.iter().find(|cam| cam.id == shot.id);
            ConditioningShot {
                shot: shot.id.to_string(),
                montage_start: shot.start,
                montage_end: shot.end,
                world_origin: shot.world_origin,
                world_end: shot.world_interval().end,
                camera_mode: shot_camera
                    .map_or_else(String::new, |cam| cam.camera.mode.name().to_string()),
                camera_digest: shot_camera.map_or_else(String::new, |cam| {
                    digest_of(&serde_json::json!({
                        "camera": cam.camera,
                        "path": cam.path,
                        "orbit": cam.orbit,
                    }))
                }),
            }
        })
        .collect();
    let mut pack = ConditioningPack {
        schema: CONDITIONING_PACK_SCHEMA.to_string(),
        rehearsal: doc.name.clone(),
        film: doc.film.film.to_string(),
        source_revision: doc.film.revision(),
        timebase: Timebase {
            fps,
            total_frames,
            duration_numerator: u64::from(total_frames) / divisor,
            duration_denominator: u64::from(fps) / divisor,
            duration_seconds: f64::from(total_frames) / f64::from(fps),
        },
        dimensions: Dimensions {
            width: W as u32,
            height: H as u32,
        },
        coordinates: CoordinateConventions {
            world_units: "meters".to_string(),
            screen_units: "pixels".to_string(),
            screen_origin: "top_left".to_string(),
            screen_x_direction: "right".to_string(),
            screen_y_direction: "down".to_string(),
        },
        shots,
        pack_digest: String::new(),
    };
    pack.pack_digest = pack.compute_digest();
    pack.validate_digest()?;
    Ok(pack)
}

/// One conditioned frame fact set: what the public
/// rehearsal sampler resolves at one montage frame — shot,
/// the three clocks, pose digest and effective camera —
/// restated as exchange data. Produced by
/// [`condition_sample`]; never measured here.
#[derive(Clone, Debug, PartialEq)]
pub struct ConditionedSample {
    /// Shot the frame belongs to.
    pub shot: String,
    /// Frame on the montage clock.
    pub montage_frame: u32,
    /// Frame inside the shot, on its local clock.
    pub local_frame: u32,
    /// World frame whose pose is sampled.
    pub world_frame: u32,
    /// Montage rate of the rehearsal (frames per second).
    pub fps: u32,
    /// Draw width in pixels.
    pub width: u32,
    /// Draw height in pixels.
    pub height: u32,
    /// Blake3 hex digest of the sampled pose.
    pub pose_digest: String,
    /// Camera progress inside the shot (`0..=1`).
    pub camera_u: f32,
    /// Effective camera eye, meters `[x, y, z]`.
    pub eye: [f32; 3],
    /// Effective camera target, meters `[x, y, z]`.
    pub target: [f32; 3],
    /// Vertical field of view in degrees.
    pub fov_deg: f32,
}

/// Resolves one montage frame of an existing rehearsal
/// through the public sampler (`PreparedRehearsal::sample`):
/// the same shot, clocks, pose digest and effective camera
/// encoding would use, with no image drawn. A frame
/// outside the montage (or a document the sampler cannot
/// read) refuses with [`INVALID_REQUEST`].
pub fn condition_sample(doc: &Rehearsal, montage_frame: u32) -> ExchangeResult<ConditionedSample> {
    let sample = PreparedRehearsal::new(doc)
        .sample(montage_frame)
        .map_err(|e| {
            ExchangeError::new(
                INVALID_REQUEST,
                format!(
                    "montage frame {montage_frame} cannot be conditioned: {}: {}",
                    e.code, e.message
                ),
                e.path.as_deref(),
            )
        })?;
    Ok(ConditionedSample {
        shot: sample.shot.to_string(),
        montage_frame: sample.montage_frame,
        local_frame: sample.local_frame,
        world_frame: sample.world_frame,
        fps: u32::from(doc.film.fps),
        width: W as u32,
        height: H as u32,
        pose_digest: sample.pose_digest,
        camera_u: sample.camera_u,
        eye: sample.camera.eye.to_array(),
        target: sample.camera.target.to_array(),
        fov_deg: sample.camera.fov_deg,
    })
}

/// Media-side request bound to one conditioned frame: the
/// pack identity plus the sample's shot, clocks, pose and
/// camera facts an executor must honor. Produced by
/// [`conditioned_request`], which refuses a sample the
/// pack does not contain (wrong clock or dimensions).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConditionedMediaRequest {
    /// Request schema ([`CONDITIONED_REQUEST_SCHEMA`]).
    pub schema: String,
    /// Pack digest this request was conditioned under.
    pub pack_digest: String,
    /// Source revision of the pack.
    pub source_revision: String,
    /// Shot of the conditioned frame.
    pub shot: String,
    /// Frame on the montage clock.
    pub montage_frame: u32,
    /// Frame inside the shot, on its local clock.
    pub local_frame: u32,
    /// World frame whose pose is sampled.
    pub world_frame: u32,
    /// Montage rate the executor must use.
    pub fps: u32,
    /// Width the executor must render at.
    pub width: u32,
    /// Height the executor must render at.
    pub height: u32,
    /// Pose digest of the conditioned frame.
    pub pose_digest: String,
    /// Per-shot dependency digest of this frame under
    /// the pack ([`shot_dependency_digest`], SAI-253):
    /// the binding promotion re-derives per shot.
    pub shot_dependency_digest: String,
    /// Camera progress inside the shot.
    pub camera_u: f32,
    /// Effective camera eye, meters.
    pub eye: [f32; 3],
    /// Effective camera target, meters.
    pub target: [f32; 3],
    /// Vertical field of view in degrees.
    pub fov_deg: f32,
}

/// Binds one conditioned sample to its pack, refusing
/// before any executor runs: an unknown shot or a frame
/// outside that shot's montage range ([`INVALID_REQUEST`]),
/// a rate or local index the shot table contradicts
/// ([`WRONG_CLOCK`]), or dimensions other than the pack's
/// ([`DIMENSION_MISMATCH`]).
pub fn conditioned_request(
    pack: &ConditioningPack,
    sample: &ConditionedSample,
) -> ExchangeResult<ConditionedMediaRequest> {
    pack.validate_digest()?;
    let row = pack.shot(&sample.shot).ok_or_else(|| {
        ExchangeError::new(
            INVALID_REQUEST,
            format!("shot `{}` is not in the conditioning pack", sample.shot),
            Some("sample.shot"),
        )
    })?;
    if sample.montage_frame < row.montage_start || sample.montage_frame >= row.montage_end {
        return Err(ExchangeError::new(
            INVALID_REQUEST,
            format!(
                "montage frame {} is outside shot {} [{}, {})",
                sample.montage_frame, row.shot, row.montage_start, row.montage_end
            ),
            Some("sample.montage_frame"),
        ));
    }
    if sample.fps != pack.timebase.fps
        || sample.local_frame != sample.montage_frame - row.montage_start
    {
        return Err(ExchangeError::new(
            WRONG_CLOCK,
            format!(
                "sample clock (fps {}, local {}) does not match the pack (fps {}, shot {} starts at {})",
                sample.fps, sample.local_frame, pack.timebase.fps, row.shot, row.montage_start
            ),
            Some("sample"),
        ));
    }
    if sample.width != pack.dimensions.width || sample.height != pack.dimensions.height {
        return Err(ExchangeError::new(
            DIMENSION_MISMATCH,
            format!(
                "sample dimensions {}x{} do not match the pack {}x{}",
                sample.width, sample.height, pack.dimensions.width, pack.dimensions.height
            ),
            Some("sample"),
        ));
    }
    Ok(ConditionedMediaRequest {
        schema: CONDITIONED_REQUEST_SCHEMA.to_string(),
        pack_digest: pack.pack_digest.clone(),
        source_revision: pack.source_revision.clone(),
        shot: sample.shot.clone(),
        montage_frame: sample.montage_frame,
        local_frame: sample.local_frame,
        world_frame: sample.world_frame,
        fps: sample.fps,
        width: sample.width,
        height: sample.height,
        pose_digest: sample.pose_digest.clone(),
        shot_dependency_digest: shot_dependency_digest(
            pack,
            &sample.shot,
            sample.montage_frame,
            sample.local_frame,
            sample.world_frame,
            &sample.pose_digest,
        )?,
        camera_u: sample.camera_u,
        eye: sample.eye,
        target: sample.target,
        fov_deg: sample.fov_deg,
    })
}

/// Caller options for the recipe mapping; dimensions are
/// never options here — the pack forces them.
#[derive(Clone, Debug, Default)]
pub struct RecipeMappingOptions {
    /// Positive prompt, the short semantic request.
    pub prompt: String,
    /// Negative prompt text (may be empty).
    pub negative_prompt: String,
    /// Checkpoint filename the template loads.
    pub model: String,
    /// KSampler seed; derived from the pose digest when absent.
    pub seed: Option<u32>,
    /// Sampling steps; the recipe default when absent.
    pub steps: Option<u32>,
    /// Guidance scale; the recipe default when absent.
    pub cfg: Option<f64>,
    /// Resource ids the caller explicitly authorizes.
    pub authorized: Vec<String>,
}

/// Maps a conditioned sample onto the typed SAI-231 recipe
/// request: width/height are the pack dimensions (never
/// caller-chosen), and the seed defaults deterministically
/// from the pose digest so the same frame re-derives the
/// same request. Compilation against a catalog stays
/// `compile_recipe_plan`'s job; nothing runs here.
pub fn conditioned_recipe_request(
    pack: &ConditioningPack,
    sample: &ConditionedSample,
    options: &RecipeMappingOptions,
) -> ExchangeResult<ComfyRecipeRequest> {
    let request = conditioned_request(pack, sample)?;
    let width = u16::try_from(request.width).map_err(|_| {
        ExchangeError::new(
            DIMENSION_MISMATCH,
            format!("pack width {} exceeds the recipe size bound", request.width),
            Some("width"),
        )
    })?;
    let height = u16::try_from(request.height).map_err(|_| {
        ExchangeError::new(
            DIMENSION_MISMATCH,
            format!(
                "pack height {} exceeds the recipe size bound",
                request.height
            ),
            Some("height"),
        )
    })?;
    let defaults = ComfyRecipeRequest::default();
    let seed = options.seed.unwrap_or_else(|| {
        let head = request.pose_digest.get(..4).unwrap_or("0");
        u32::from_str_radix(head, 16).unwrap_or(0) % 65536
    });
    Ok(ComfyRecipeRequest {
        prompt: options.prompt.clone(),
        negative_prompt: options.negative_prompt.clone(),
        model: options.model.clone(),
        seed,
        steps: options.steps.unwrap_or(defaults.steps),
        cfg: options.cfg.unwrap_or(defaults.cfg),
        width,
        height,
        authorized: options.authorized.clone(),
        runtime_lock_digest: None,
    })
}

/// What an executor claims it produced: the artifact
/// reference, the Blake3 hex digest of its bytes, the
/// rendered dimensions, and the backend label that must
/// say honestly what ran (a real backend or the mock).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducedArtifact {
    /// Artifact reference (store path, URL or handle).
    pub reference: String,
    /// Blake3 hex digest of the produced bytes.
    pub artifact_digest: String,
    /// Rendered width in pixels.
    pub width: u32,
    /// Rendered height in pixels.
    pub height: u32,
    /// Backend that produced the bytes, in words.
    pub backend: String,
}
impl ProducedArtifact {
    /// Builds the produced claim from raw bytes: the
    /// digest is computed over exactly these bytes, never
    /// trusted from the caller. The rendered dimensions
    /// are the caller's claim about those bytes;
    /// [`produce_candidate`] still refuses any mismatch.
    pub fn from_bytes(
        reference: impl Into<String>,
        bytes: &[u8],
        width: u32,
        height: u32,
        backend: impl Into<String>,
    ) -> Self {
        Self {
            reference: reference.into(),
            artifact_digest: blake3::hash(bytes).to_hex().to_string(),
            width,
            height,
            backend: backend.into(),
        }
    }
    /// Builds the produced claim from a real SAI-225 job
    /// execution handle: its published artifact digest and
    /// store-relative path, with the job backend named.
    /// The caller passes the request dimensions it
    /// compiled the plan with; [`produce_candidate`]
    /// still refuses any mismatch against the pack.
    pub fn from_comfy_handle(
        reference: impl Into<String>,
        artifact_digest: impl Into<String>,
        width: u32,
        height: u32,
        backend: impl Into<String>,
    ) -> Self {
        Self {
            reference: reference.into(),
            artifact_digest: artifact_digest.into(),
            width,
            height,
            backend: backend.into(),
        }
    }
}

/// A Media executor: turns one conditioned request into
/// produced bytes. Implementations own their runtime
/// (a ComfyUI submission through SAI-225, a test double);
/// this seam owns only the claim's shape.
pub trait CandidateExecutor {
    /// Produces the candidate artifact for this request.
    fn produce(&self, request: &ConditionedMediaRequest) -> ExchangeResult<ProducedArtifact>;
}

/// Deterministic **mock** executor: derives fixed bytes
/// from the canonical request (the same request always
/// derives the same artifact) and labels them
/// [`FAKE_BACKEND`]. No ComfyUI server, Python interpreter
/// or model participates; tests and the offline CLI mode
/// use it so the conditioning seam is exercisable with
/// the Media backend absent, and its receipts say so.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeterministicFakeExecutor;
impl CandidateExecutor for DeterministicFakeExecutor {
    fn produce(&self, request: &ConditionedMediaRequest) -> ExchangeResult<ProducedArtifact> {
        let seed = digest_of(&serde_json::to_value(request).unwrap_or(Value::Null));
        let mut bytes = Vec::with_capacity(4096);
        let mut counter = 0u32;
        while bytes.len() < 4096 {
            let block = blake3::hash(format!("{seed}:{counter}").as_bytes());
            bytes.extend_from_slice(block.as_bytes());
            counter += 1;
        }
        Ok(ProducedArtifact::from_bytes(
            format!("deterministic-fake://{}", &seed[..20]),
            &bytes[..4096],
            request.width,
            request.height,
            FAKE_BACKEND,
        ))
    }
}

/// Requested facts of a candidate receipt: what the
/// Director/Rehearsal side asked the executor for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedFacts {
    /// Source revision of the pack.
    pub source_revision: String,
    /// Pack digest the candidate was conditioned under.
    pub pack_digest: String,
    /// Shot of the conditioned frame.
    pub shot: String,
    /// Frame on the montage clock.
    pub montage_frame: u32,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame whose pose is sampled.
    pub world_frame: u32,
    /// Montage rate requested.
    pub fps: u32,
    /// Width requested.
    pub width: u32,
    /// Height requested.
    pub height: u32,
    /// Pose digest of the conditioned frame.
    pub pose_digest: String,
    /// Per-shot dependency digest requested (SAI-253).
    /// Empty only on a receipt sealed before SAI-253;
    /// `skip_serializing_if` keeps those historical
    /// digests recomputing byte-for-byte.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shot_dependency_digest: String,
}

/// Effective facts of a candidate receipt: what the
/// executor actually produced, in its own words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectiveFacts {
    /// Backend that produced the bytes.
    pub backend: String,
    /// Artifact reference it published.
    pub reference: String,
    /// Rendered width in pixels.
    pub width: u32,
    /// Rendered height in pixels.
    pub height: u32,
}

/// Receipt sealing one produced candidate (the SAI-219
/// discipline: requested vs effective, artifact digest,
/// evidence scope). Inspecting it never proves approval;
/// only a promotion receipt does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateReceipt {
    /// Receipt schema ([`CANDIDATE_RECEIPT_SCHEMA`]).
    pub schema: String,
    /// Facts requested from the executor.
    pub requested: RequestedFacts,
    /// Facts effectively produced.
    pub effective: EffectiveFacts,
    /// Blake3 hex digest of the produced artifact bytes.
    pub artifact_digest: String,
    /// What the claim rests on ([`CANDIDATE_SCOPE`], with
    /// the backend's own honesty appended by production).
    pub evidence_scope: String,
}

/// One sealed Media candidate artifact: the conditioned
/// frame facts, the produced artifact claim and its
/// receipt, bound by `candidate_digest` (Blake3 of the
/// canonical record with the digest field empty) and
/// named by `candidate_id` (Blake3 over pack digest, shot,
/// montage frame and artifact digest). A candidate is
/// inert until Director promotion approves its digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaCandidate {
    /// Candidate schema ([`CANDIDATE_SCHEMA`]).
    pub schema: String,
    /// Content-derived candidate identifier (hex digest).
    pub candidate_id: String,
    /// Source revision of the pack it was conditioned under.
    pub source_revision: String,
    /// Pack digest it was conditioned under.
    pub pack_digest: String,
    /// Shot of the conditioned frame.
    pub shot: String,
    /// Frame on the montage clock.
    pub montage_frame: u32,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame whose pose is sampled.
    pub world_frame: u32,
    /// Montage rate it was rendered at.
    pub fps: u32,
    /// Rendered width in pixels.
    pub width: u32,
    /// Rendered height in pixels.
    pub height: u32,
    /// Pose digest of the conditioned frame.
    pub pose_digest: String,
    /// Per-shot dependency digest this candidate was
    /// conditioned under ([`shot_dependency_digest`],
    /// SAI-253). Empty only on a record sealed before
    /// SAI-253, which promotion treats under the
    /// legacy exact-pack rule; `skip_serializing_if`
    /// keeps those historical records' digests
    /// recomputing byte-for-byte.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shot_dependency_digest: String,
    /// Blake3 hex digest of the produced artifact bytes.
    pub artifact_digest: String,
    /// Artifact reference the executor published.
    pub reference: String,
    /// Backend that produced the bytes, in words.
    pub backend: String,
    /// Receipt sealing the production claim.
    pub receipt: CandidateReceipt,
    /// Blake3 of the canonical record (this field empty).
    pub candidate_digest: String,
}
impl MediaCandidate {
    /// Recomputed candidate digest (this record with the
    /// digest field empty), the value the store verifies.
    pub fn compute_digest(&self) -> String {
        let mut probe = self.clone();
        probe.candidate_digest = String::new();
        digest_of(&serde_json::to_value(&probe).unwrap_or(Value::Null))
    }
    /// Recomputed candidate identifier from its binding
    /// facts, checked against the stored one at read time.
    pub fn compute_id(&self) -> String {
        let binding = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            self.pack_digest,
            self.shot,
            self.montage_frame,
            self.local_frame,
            self.fps,
            self.width,
            self.height,
            self.artifact_digest
        );
        blake3::hash(binding.as_bytes()).to_hex().to_string()
    }
    /// Refuses a record whose sealed digest, identifier or
    /// receipt facts do not recompute over the record.
    pub fn validate_sealed(&self) -> ExchangeResult<()> {
        let corrupt = |message: &str| {
            ExchangeError::new(CANDIDATE_CORRUPT, message.to_string(), Some("candidate"))
        };
        if self.schema != CANDIDATE_SCHEMA {
            return Err(corrupt("unknown candidate schema"));
        }
        if !is_hex64(&self.artifact_digest) || !is_hex64(&self.candidate_id) {
            return Err(corrupt(
                "candidate or artifact digest is not a Blake3 hex digest",
            ));
        }
        // SAI-253: the per-shot digest is either absent
        // on both record and receipt (a pre-SAI-253
        // seal) or a Blake3 hex digest on both.
        if !self.shot_dependency_digest.is_empty() && !is_hex64(&self.shot_dependency_digest) {
            return Err(corrupt("shot dependency digest is not a Blake3 hex digest"));
        }
        if self.compute_digest() != self.candidate_digest {
            return Err(corrupt(
                "candidate digest does not recompute over the record",
            ));
        }
        if self.compute_id() != self.candidate_id {
            return Err(corrupt(
                "candidate id does not recompute from its binding facts",
            ));
        }
        let r = &self.receipt.requested;
        let e = &self.receipt.effective;
        let agrees = self.receipt.schema == CANDIDATE_RECEIPT_SCHEMA
            && self.receipt.artifact_digest == self.artifact_digest
            && r.source_revision == self.source_revision
            && r.pack_digest == self.pack_digest
            && r.shot == self.shot
            && r.montage_frame == self.montage_frame
            && r.local_frame == self.local_frame
            && r.world_frame == self.world_frame
            && r.fps == self.fps
            && r.width == self.width
            && r.height == self.height
            && r.pose_digest == self.pose_digest
            && r.shot_dependency_digest == self.shot_dependency_digest
            && e.backend == self.backend
            && e.reference == self.reference
            && e.width == self.width
            && e.height == self.height;
        if !agrees {
            return Err(corrupt(
                "candidate receipt facts disagree with the candidate record",
            ));
        }
        Ok(())
    }
}

/// Runs one executor over a conditioned request and seals
/// the result as a candidate (AC2 production half). The
/// request is re-bound to the pack first, and the produced
/// claim is refused when its dimensions or digest shape
/// disagree — production never writes an approval and
/// never touches any store; storing the record is
/// [`store_candidate`]'s separate, still inert step.
pub fn produce_candidate(
    pack: &ConditioningPack,
    request: &ConditionedMediaRequest,
    executor: &dyn CandidateExecutor,
) -> ExchangeResult<MediaCandidate> {
    pack.validate_digest()?;
    if request.schema != CONDITIONED_REQUEST_SCHEMA
        || request.pack_digest != pack.pack_digest
        || request.source_revision != pack.source_revision
    {
        return Err(ExchangeError::new(
            STALE_REVISION,
            "the request was not conditioned under this pack; re-derive it from the current pack",
            Some("request.pack_digest"),
        ));
    }
    // SAI-253: the request's per-shot digest must be
    // the one this pack derives for its frame facts —
    // production stays exact-pack; reuse across packs
    // is a promotion-time question, never a licence
    // to produce under a stale request.
    let expected_shot_digest = shot_dependency_digest(
        pack,
        &request.shot,
        request.montage_frame,
        request.local_frame,
        request.world_frame,
        &request.pose_digest,
    )?;
    if request.shot_dependency_digest != expected_shot_digest {
        return Err(ExchangeError::new(
            STALE_REVISION,
            "the request shot dependency digest does not recompute over this pack; re-derive it from the current pack",
            Some("request.shot_dependency_digest"),
        ));
    }
    // Re-bind through the sample-shaped facts: the same
    // clock/dimension refusals as conditioned_request.
    let sample = ConditionedSample {
        shot: request.shot.clone(),
        montage_frame: request.montage_frame,
        local_frame: request.local_frame,
        world_frame: request.world_frame,
        fps: request.fps,
        width: request.width,
        height: request.height,
        pose_digest: request.pose_digest.clone(),
        camera_u: request.camera_u,
        eye: request.eye,
        target: request.target,
        fov_deg: request.fov_deg,
    };
    let _ = conditioned_request(pack, &sample)?;
    let produced = executor.produce(request)?;
    if produced.width != pack.dimensions.width || produced.height != pack.dimensions.height {
        return Err(ExchangeError::new(
            DIMENSION_MISMATCH,
            format!(
                "executor produced {}x{} but the pack requires {}x{}",
                produced.width, produced.height, pack.dimensions.width, pack.dimensions.height
            ),
            Some("produced"),
        ));
    }
    if !is_hex64(&produced.artifact_digest)
        || produced.reference.trim().is_empty()
        || produced.backend.trim().is_empty()
    {
        return Err(ExchangeError::new(
            INVALID_REQUEST,
            "executor produced an unnamed artifact or a non-Blake3 digest claim",
            Some("produced"),
        ));
    }
    let receipt = CandidateReceipt {
        schema: CANDIDATE_RECEIPT_SCHEMA.to_string(),
        requested: RequestedFacts {
            source_revision: request.source_revision.clone(),
            pack_digest: request.pack_digest.clone(),
            shot: request.shot.clone(),
            montage_frame: request.montage_frame,
            local_frame: request.local_frame,
            world_frame: request.world_frame,
            fps: request.fps,
            width: request.width,
            height: request.height,
            pose_digest: request.pose_digest.clone(),
            shot_dependency_digest: request.shot_dependency_digest.clone(),
        },
        effective: EffectiveFacts {
            backend: produced.backend.clone(),
            reference: produced.reference.clone(),
            width: produced.width,
            height: produced.height,
        },
        artifact_digest: produced.artifact_digest.clone(),
        evidence_scope: format!("{CANDIDATE_SCOPE}; backend: {}", produced.backend),
    };
    let mut candidate = MediaCandidate {
        schema: CANDIDATE_SCHEMA.to_string(),
        candidate_id: String::new(),
        source_revision: request.source_revision.clone(),
        pack_digest: request.pack_digest.clone(),
        shot: request.shot.clone(),
        montage_frame: request.montage_frame,
        local_frame: request.local_frame,
        world_frame: request.world_frame,
        fps: request.fps,
        width: produced.width,
        height: produced.height,
        pose_digest: request.pose_digest.clone(),
        shot_dependency_digest: request.shot_dependency_digest.clone(),
        artifact_digest: produced.artifact_digest.clone(),
        reference: produced.reference.clone(),
        backend: produced.backend.clone(),
        receipt,
        candidate_digest: String::new(),
    };
    candidate.candidate_id = candidate.compute_id();
    candidate.candidate_digest = candidate.compute_digest();
    candidate.validate_sealed()?;
    Ok(candidate)
}

/// Re-checks a candidate against a pack at promotion
/// time: sealed shape first, then dimensions, then the
/// clock against the pack shot table. The world index was
/// bound at production against the live sampler and is
/// sealed by both digests; the montage/local arithmetic
/// and rate are re-derived here because the pack alone
/// decides them.
fn validate_candidate_against_pack(
    pack: &ConditioningPack,
    candidate: &MediaCandidate,
) -> ExchangeResult<()> {
    candidate.validate_sealed()?;
    if candidate.width != pack.dimensions.width || candidate.height != pack.dimensions.height {
        return Err(ExchangeError::new(
            DIMENSION_MISMATCH,
            format!(
                "candidate dimensions {}x{} do not match the pack {}x{}",
                candidate.width, candidate.height, pack.dimensions.width, pack.dimensions.height
            ),
            Some("candidate.dimensions"),
        ));
    }
    let row = pack.shot(&candidate.shot).ok_or_else(|| {
        ExchangeError::new(
            WRONG_CLOCK,
            format!(
                "candidate shot `{}` is not in the pack shot table",
                candidate.shot
            ),
            Some("candidate.shot"),
        )
    })?;
    if candidate.fps != pack.timebase.fps
        || candidate.montage_frame < row.montage_start
        || candidate.montage_frame >= row.montage_end
        || candidate.local_frame != candidate.montage_frame - row.montage_start
    {
        return Err(ExchangeError::new(
            WRONG_CLOCK,
            format!(
                "candidate clock (fps {}, montage {}, local {}) does not match the pack (fps {}, shot {} [{}, {}))",
                candidate.fps,
                candidate.montage_frame,
                candidate.local_frame,
                pack.timebase.fps,
                row.shot,
                row.montage_start,
                row.montage_end
            ),
            Some("candidate.clock"),
        ));
    }
    Ok(())
}

/// The approval pointer of a candidate store: which
/// candidate the Director currently approves, sealed by
/// the digests promotion checked. Written only by
/// [`promote_candidate`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedCandidate {
    /// Approval schema ([`APPROVED_SCHEMA`]).
    pub schema: String,
    /// Approved candidate identifier.
    pub candidate_id: String,
    /// Source revision the approval binds.
    pub source_revision: String,
    /// Pack digest the approval binds: the pack the
    /// promotion was granted against. Before SAI-253
    /// promotion required it to equal the candidate's
    /// conditioning pack digest, so the value is
    /// unchanged in every case promotable then; since
    /// SAI-253 an independent shot may promote under a
    /// newer pack, and this field names that pack.
    pub pack_digest: String,
    /// Per-shot dependency digest validated at
    /// promotion (SAI-253); empty only when a legacy
    /// candidate promoted under the exact-pack rule.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shot_dependency_digest: String,
    /// Artifact digest the approval binds.
    pub artifact_digest: String,
    /// Sealed candidate digest the approval binds.
    pub candidate_digest: String,
}

/// Receipt of one Director promotion: the candidate and
/// pack it binds, plus the approval file digests before
/// and after, so a rejected promotion can be shown to
/// have left the previous approval byte-identical.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionReceipt {
    /// Receipt schema ([`PROMOTION_RECEIPT_SCHEMA`]).
    pub schema: String,
    /// Promoted candidate identifier.
    pub candidate_id: String,
    /// Source revision bound at promotion.
    pub source_revision: String,
    /// Pack digest bound at promotion: the pack the
    /// promotion was granted against (see
    /// [`ApprovedCandidate::pack_digest`]).
    pub pack_digest: String,
    /// Per-shot dependency digest validated at
    /// promotion (SAI-253); empty only when a legacy
    /// candidate promoted under the exact-pack rule.
    pub shot_dependency_digest: String,
    /// Artifact digest approved.
    pub artifact_digest: String,
    /// Candidate digest approved.
    pub candidate_digest: String,
    /// Blake3 of `approved.json` before this promotion,
    /// when an approval already existed.
    pub previous_approved_digest: Option<String>,
    /// Blake3 of `approved.json` after this promotion.
    pub approved_digest: String,
}

fn store_io(code: &'static str, message: String) -> ExchangeError {
    ExchangeError::new(code, message, Some("store"))
}

fn candidates_dir(store: &Path) -> PathBuf {
    store.join("candidates")
}

fn candidate_path(store: &Path, candidate_id: &str) -> PathBuf {
    candidates_dir(store).join(format!("{candidate_id}.json"))
}

fn approved_path(store: &Path) -> PathBuf {
    store.join("approved.json")
}

/// Blake3 hex digest of the current approval bytes, when
/// an approval exists: the before/after witness that a
/// rejected promotion changed nothing (AC3).
pub fn approved_digest(store: &Path) -> ExchangeResult<Option<String>> {
    match fs::read(approved_path(store)) {
        Ok(bytes) => Ok(Some(blake3::hash(&bytes).to_hex().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(store_io(
            CANDIDATE_CORRUPT,
            format!("approval cannot be read: {e}"),
        )),
    }
}

/// Stores one sealed candidate record, inertly: the file
/// is created without overwriting, and re-storing the
/// same candidate replays to the same identifier. This
/// writes no approval (AC2).
pub fn store_candidate(store: &Path, candidate: &MediaCandidate) -> ExchangeResult<String> {
    candidate.validate_sealed()?;
    let dir = candidates_dir(store);
    fs::create_dir_all(&dir).map_err(|e| {
        store_io(
            CANDIDATE_CORRUPT,
            format!("candidate store cannot be created: {e}"),
        )
    })?;
    let path = candidate_path(store, &candidate.candidate_id);
    let body = serde_json::to_vec_pretty(candidate).map_err(|e| {
        store_io(
            CANDIDATE_CORRUPT,
            format!("candidate cannot be serialized: {e}"),
        )
    })?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut file) => {
            file.write_all(&body)
                .and_then(|()| file.write_all(b"\n"))
                .map_err(|e| {
                    store_io(
                        CANDIDATE_CORRUPT,
                        format!("candidate cannot be written: {e}"),
                    )
                })?;
            Ok(candidate.candidate_id.clone())
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let existing = load_candidate(store, &candidate.candidate_id)?;
            if existing.candidate_digest != candidate.candidate_digest {
                return Err(store_io(
                    CANDIDATE_CORRUPT,
                    "the candidate id already names a different sealed record".to_string(),
                ));
            }
            Ok(candidate.candidate_id.clone())
        }
        Err(e) => Err(store_io(
            CANDIDATE_CORRUPT,
            format!("candidate cannot be created: {e}"),
        )),
    }
}

/// Reads one stored candidate and re-verifies its sealed
/// digests. A non-digest identifier refuses as not found
/// (it can never name a file under the store), a missing
/// file as [`CANDIDATE_NOT_FOUND`], and unreadable or
/// tampered bytes as [`CANDIDATE_CORRUPT`].
pub fn load_candidate(store: &Path, candidate_id: &str) -> ExchangeResult<MediaCandidate> {
    if !is_hex64(candidate_id) {
        return Err(ExchangeError::new(
            CANDIDATE_NOT_FOUND,
            format!("candidate id `{candidate_id}` is not a stored candidate identifier"),
            Some("candidate_id"),
        ));
    }
    let bytes = fs::read(candidate_path(store, candidate_id)).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            ExchangeError::new(
                CANDIDATE_NOT_FOUND,
                format!("candidate {candidate_id} is not in the store"),
                Some("candidate_id"),
            )
        } else {
            store_io(CANDIDATE_CORRUPT, format!("candidate cannot be read: {e}"))
        }
    })?;
    let candidate: MediaCandidate = serde_json::from_slice(&bytes).map_err(|e| {
        store_io(
            CANDIDATE_CORRUPT,
            format!("stored candidate does not parse: {e}"),
        )
    })?;
    candidate.validate_sealed()?;
    if candidate.candidate_id != candidate_id {
        return Err(store_io(
            CANDIDATE_CORRUPT,
            "stored candidate id disagrees with the name it was read from".to_string(),
        ));
    }
    Ok(candidate)
}

/// Reads the current approval pointer, when one exists,
/// verifying its schema. An unreadable or tampered
/// pointer refuses as [`CANDIDATE_CORRUPT`] instead of
/// reading as a silent absence.
pub fn approved_candidate(store: &Path) -> ExchangeResult<Option<ApprovedCandidate>> {
    let bytes = match fs::read(approved_path(store)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(store_io(
                CANDIDATE_CORRUPT,
                format!("approval cannot be read: {e}"),
            ));
        }
    };
    let approved: ApprovedCandidate = serde_json::from_slice(&bytes)
        .map_err(|e| store_io(CANDIDATE_CORRUPT, format!("approval does not parse: {e}")))?;
    if approved.schema != APPROVED_SCHEMA
        || !is_hex64(&approved.candidate_id)
        || !is_hex64(&approved.artifact_digest)
        || !is_hex64(&approved.candidate_digest)
        || (!approved.shot_dependency_digest.is_empty()
            && !is_hex64(&approved.shot_dependency_digest))
    {
        return Err(store_io(
            CANDIDATE_CORRUPT,
            "approval pointer is malformed".to_string(),
        ));
    }
    Ok(Some(approved))
}

/// Director promotion (AC2): the only approval writer.
/// The caller's expected revision must equal the pack's
/// source revision and the stored candidate's, and its
/// clock and dimensions must still match the pack.
/// Conditioning currency is then per shot (SAI-253):
/// the candidate's shot dependency digest must
/// recompute over the current pack — so a candidate
/// from an independent, untouched shot promotes under
/// a newer pack (its conditioning pack digest may
/// differ; the receipt's `pack_digest` names the pack
/// granted against), while a candidate from the
/// edited shot, or from a world-overlapping
/// dependent, refuses [`STALE_REVISION`] in both
/// directions. A pre-SAI-253 candidate (no per-shot
/// digest) promotes only when its pack digest still
/// equals the pack's exactly. Every refusal
/// ([`STALE_REVISION`], [`WRONG_CLOCK`],
/// [`DIMENSION_MISMATCH`]) happens before the store
/// is touched, so an existing approval stays
/// byte-identical. On success the approval pointer
/// is replaced atomically (temp file, synced, renamed)
/// and the receipt records both approval digests.
pub fn promote_candidate(
    store: &Path,
    pack: &ConditioningPack,
    candidate_id: &str,
    expected_revision: &str,
) -> ExchangeResult<PromotionReceipt> {
    pack.validate_digest()?;
    if expected_revision.trim().is_empty() || expected_revision != pack.source_revision {
        return Err(ExchangeError::new(
            STALE_REVISION,
            format!(
                "expected revision `{expected_revision}` does not match the pack source revision `{}`; nothing was promoted",
                pack.source_revision
            ),
            Some("expected_revision"),
        ));
    }
    let candidate = load_candidate(store, candidate_id)?;
    if candidate.source_revision != expected_revision {
        return Err(ExchangeError::new(
            STALE_REVISION,
            format!(
                "candidate was conditioned under revision `{}` but promotion expects `{expected_revision}`; nothing was promoted",
                candidate.source_revision
            ),
            Some("candidate.source_revision"),
        ));
    }
    validate_candidate_against_pack(pack, &candidate)?;
    if candidate.shot_dependency_digest.is_empty() {
        // Legacy seal (pre-SAI-253): no per-shot
        // binding exists to re-derive, so only the
        // exact global pack equality that always
        // governed it may promote — against any other
        // pack it is stale, never guessed-current.
        if candidate.pack_digest != pack.pack_digest {
            return Err(ExchangeError::new(
                STALE_REVISION,
                "candidate predates the per-shot dependency digest and was conditioned under a different pack digest; re-condition it from the current pack",
                Some("candidate.pack_digest"),
            ));
        }
    } else {
        let recomputed = shot_dependency_digest(
            pack,
            &candidate.shot,
            candidate.montage_frame,
            candidate.local_frame,
            candidate.world_frame,
            &candidate.pose_digest,
        )?;
        if recomputed != candidate.shot_dependency_digest {
            return Err(ExchangeError::new(
                STALE_REVISION,
                format!(
                    "candidate shot `{}` conditioning no longer recomputes over the current pack (its shot, a world-overlapping dependent, or the source revision moved); re-condition it from the current pack",
                    candidate.shot
                ),
                Some("candidate.shot_dependency_digest"),
            ));
        }
    }
    let previous_approved_digest = approved_digest(store)?;
    let approved = ApprovedCandidate {
        schema: APPROVED_SCHEMA.to_string(),
        candidate_id: candidate.candidate_id.clone(),
        source_revision: candidate.source_revision.clone(),
        pack_digest: pack.pack_digest.clone(),
        shot_dependency_digest: candidate.shot_dependency_digest.clone(),
        artifact_digest: candidate.artifact_digest.clone(),
        candidate_digest: candidate.candidate_digest.clone(),
    };
    let body = serde_json::to_vec_pretty(&approved).map_err(|e| {
        store_io(
            CANDIDATE_CORRUPT,
            format!("approval cannot be serialized: {e}"),
        )
    })?;
    fs::create_dir_all(store).map_err(|e| {
        store_io(
            CANDIDATE_CORRUPT,
            format!("candidate store cannot be created: {e}"),
        )
    })?;
    let temp = store.join(format!(".approved.json.tmp-{}", candidate.candidate_id));
    {
        let mut file = fs::File::create(&temp).map_err(|e| {
            store_io(
                CANDIDATE_CORRUPT,
                format!("approval temp cannot be created: {e}"),
            )
        })?;
        file.write_all(&body)
            .and_then(|()| file.write_all(b"\n"))
            .and_then(|()| file.sync_all())
            .map_err(|e| {
                store_io(
                    CANDIDATE_CORRUPT,
                    format!("approval temp cannot be written: {e}"),
                )
            })?;
    }
    fs::rename(&temp, approved_path(store)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        store_io(
            CANDIDATE_CORRUPT,
            format!("approval cannot be published: {e}"),
        )
    })?;
    let after = approved_digest(store)?.ok_or_else(|| {
        store_io(
            CANDIDATE_CORRUPT,
            "approval missing after publication".to_string(),
        )
    })?;
    Ok(PromotionReceipt {
        schema: PROMOTION_RECEIPT_SCHEMA.to_string(),
        candidate_id: candidate.candidate_id.clone(),
        source_revision: candidate.source_revision.clone(),
        pack_digest: pack.pack_digest.clone(),
        shot_dependency_digest: candidate.shot_dependency_digest.clone(),
        artifact_digest: candidate.artifact_digest.clone(),
        candidate_digest: candidate.candidate_digest.clone(),
        previous_approved_digest,
        approved_digest: after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn mini() -> Rehearsal {
        serde_json::from_value(json!({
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

    /// Three world-disjoint shots A/B/C: editing one
    /// camera cannot reach the others' conditioning.
    fn mini3() -> Rehearsal {
        serde_json::from_value(json!({
            "version": 1,
            "name": "mini3",
            "escena": {
                "version": 1,
                "name": "mini3-escena",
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
                "version": 1, "film": "mini3", "fps": 24, "subject": "probe",
                "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
                "shots": [
                    { "id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0 },
                    { "id": "C", "start": 8, "end": 12, "world_origin": 8, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "A", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "B", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "C", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ],
            "muestras": [2, 6, 10]
        }))
        .unwrap()
    }

    /// X and Y share world frames 2..4 (Y starts at
    /// world 2 while X still runs); Z is disjoint.
    fn mini_dep() -> Rehearsal {
        serde_json::from_value(json!({
            "version": 1,
            "name": "mini-dep",
            "escena": {
                "version": 1,
                "name": "mini-dep-escena",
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
                "version": 1, "film": "mini-dep", "fps": 24, "subject": "probe",
                "continuity": { "preserve_direction": true, "min_displacement_px": 0.5 },
                "shots": [
                    { "id": "X", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0 },
                    { "id": "Y", "start": 4, "end": 8, "world_origin": 2, "camera_end_cm": 0 },
                    { "id": "Z", "start": 8, "end": 12, "world_origin": 8, "camera_end_cm": 0 }
                ]
            },
            "camaras": [
                { "id": "X", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "Y", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } },
                { "id": "Z", "camera": { "eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38 } }
            ],
            "muestras": [2, 4, 10]
        }))
        .unwrap()
    }

    fn temp_store(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sai238-{tag}-{}-{n}", std::process::id()))
    }

    fn fake_candidate(doc: &Rehearsal, montage: u32) -> (ConditioningPack, MediaCandidate) {
        let pack = export_conditioning_pack(doc).unwrap();
        let sample = condition_sample(doc, montage).unwrap();
        let request = conditioned_request(&pack, &sample).unwrap();
        let candidate = produce_candidate(&pack, &request, &DeterministicFakeExecutor).unwrap();
        (pack, candidate)
    }

    fn reseal(candidate: &mut MediaCandidate) {
        candidate.candidate_id = candidate.compute_id();
        candidate.candidate_digest = candidate.compute_digest();
    }

    #[test]
    fn ac1_pack_exports_typed_timebase_dimensions_conventions_and_revision() {
        let doc = mini();
        let pack = export_conditioning_pack(&doc).unwrap();
        assert_eq!(pack.schema, CONDITIONING_PACK_SCHEMA);
        assert_eq!(pack.source_revision, doc.film.revision());
        assert_eq!(pack.timebase.fps, 24);
        assert_eq!(pack.timebase.total_frames, 8);
        assert_eq!(pack.timebase.duration_numerator, 1);
        assert_eq!(pack.timebase.duration_denominator, 3);
        assert_eq!(pack.dimensions.width, W as u32);
        assert_eq!(pack.dimensions.height, H as u32);
        assert_eq!(pack.coordinates.world_units, "meters");
        assert_eq!(pack.coordinates.screen_origin, "top_left");
        assert_eq!(pack.coordinates.screen_y_direction, "down");
        assert_eq!(pack.shots.len(), 2);
        assert_eq!(pack.shots[1].shot, "B");
        assert_eq!(pack.shots[1].montage_start, 4);
        assert_eq!(pack.shots[1].montage_end, 8);
        assert_eq!(pack.shots[1].world_origin, 4);
        assert!(!pack.shots[1].camera_mode.is_empty());
        // SAI-250: every shot carries the digest of its
        // declared camera; the two identical declarations
        // in `mini` content-address to the same digest.
        assert!(is_hex64(&pack.shots[0].camera_digest));
        assert_eq!(pack.shots[0].camera_digest, pack.shots[1].camera_digest);
        pack.validate_digest().unwrap();
        // Round-trip: serializing and re-reading changes nothing.
        let bytes = serde_json::to_vec(&pack).unwrap();
        let back: ConditioningPack = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, pack);
        // A tampered pack no longer recomputes.
        let mut tampered = pack.clone();
        tampered.timebase.fps = 25;
        assert_eq!(
            tampered.validate_digest().unwrap_err().code,
            PACK_DIGEST_MISMATCH
        );
    }

    #[test]
    fn ac4_conditioned_candidate_from_existing_rehearsal_carries_its_receipt() {
        // MOCK evidence: DeterministicFakeExecutor ran; no
        // ComfyUI server, Python or model participated.
        let doc = mini();
        let pack = export_conditioning_pack(&doc).unwrap();
        let sample = condition_sample(&doc, 3).unwrap();
        assert_eq!(sample.shot, "A");
        assert_eq!(
            (sample.montage_frame, sample.local_frame, sample.world_frame),
            (3, 3, 3)
        );
        let request = conditioned_request(&pack, &sample).unwrap();
        assert_eq!(request.pack_digest, pack.pack_digest);
        let candidate = produce_candidate(&pack, &request, &DeterministicFakeExecutor).unwrap();
        let receipt = &candidate.receipt;
        assert_eq!(receipt.schema, CANDIDATE_RECEIPT_SCHEMA);
        assert_eq!(receipt.requested.source_revision, pack.source_revision);
        assert_eq!(receipt.requested.pack_digest, pack.pack_digest);
        assert_eq!(receipt.requested.pose_digest, sample.pose_digest);
        assert_eq!(receipt.requested.fps, 24);
        assert_eq!(receipt.effective.backend, FAKE_BACKEND);
        assert!(receipt.evidence_scope.contains(FAKE_BACKEND));
        assert_eq!(receipt.artifact_digest, candidate.artifact_digest);
        assert!(is_hex64(&candidate.artifact_digest));
        assert_eq!(candidate.width, W as u32);
        // The same conditioning derives the same candidate id.
        let again = produce_candidate(&pack, &request, &DeterministicFakeExecutor).unwrap();
        assert_eq!(again.candidate_id, candidate.candidate_id);
        assert_eq!(again.artifact_digest, candidate.artifact_digest);
        // Recipe mapping forces the pack dimensions.
        let options = RecipeMappingOptions {
            prompt: "a cart crossing".to_string(),
            model: "model.safetensors".to_string(),
            ..RecipeMappingOptions::default()
        };
        let recipe = conditioned_recipe_request(&pack, &sample, &options).unwrap();
        assert_eq!((recipe.width, recipe.height), (W as u16, H as u16));
    }

    #[test]
    fn ac2_production_is_inert_and_only_director_promotion_approves() {
        let doc = mini();
        let (pack, candidate) = fake_candidate(&doc, 3);
        let store = temp_store("ac2");
        let id = store_candidate(&store, &candidate).unwrap();
        assert_eq!(id, candidate.candidate_id);
        // Idempotent replay: same id, still no approval.
        assert_eq!(store_candidate(&store, &candidate).unwrap(), id);
        assert_eq!(approved_candidate(&store).unwrap(), None);
        assert_eq!(approved_digest(&store).unwrap(), None);
        let receipt = promote_candidate(&store, &pack, &id, &pack.source_revision).unwrap();
        assert_eq!(receipt.previous_approved_digest, None);
        assert!(is_hex64(&receipt.approved_digest));
        assert_eq!(
            approved_digest(&store).unwrap().as_deref(),
            Some(receipt.approved_digest.as_str())
        );
        let approved = approved_candidate(&store).unwrap().unwrap();
        assert_eq!(approved.candidate_id, id);
        assert_eq!(approved.candidate_digest, candidate.candidate_digest);
        assert_eq!(approved.artifact_digest, candidate.artifact_digest);
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn ac3_rejections_leave_the_approved_candidate_byte_identical() {
        let doc = mini();
        let (pack, candidate) = fake_candidate(&doc, 3);
        let store = temp_store("ac3");
        store_candidate(&store, &candidate).unwrap();
        promote_candidate(
            &store,
            &pack,
            &candidate.candidate_id,
            &pack.source_revision,
        )
        .unwrap();
        let intact = approved_digest(&store).unwrap();
        assert!(intact.is_some());

        // Stale expected revision: refused before anything moves.
        let err =
            promote_candidate(&store, &pack, &candidate.candidate_id, "deadbeef").unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(approved_digest(&store).unwrap(), intact);

        // Wrong clock: a self-consistent record at another rate.
        let mut wrong_clock = candidate.clone();
        wrong_clock.fps = 25;
        wrong_clock.receipt.requested.fps = 25;
        reseal(&mut wrong_clock);
        store_candidate(&store, &wrong_clock).unwrap();
        let err = promote_candidate(
            &store,
            &pack,
            &wrong_clock.candidate_id,
            &pack.source_revision,
        )
        .unwrap_err();
        assert_eq!(err.code, WRONG_CLOCK);
        assert_eq!(approved_digest(&store).unwrap(), intact);

        // Mismatched dimensions: a self-consistent wider record.
        let mut wrong_dims = candidate.clone();
        wrong_dims.width = 640;
        wrong_dims.height = 360;
        wrong_dims.receipt.requested.width = 640;
        wrong_dims.receipt.requested.height = 360;
        wrong_dims.receipt.effective.width = 640;
        wrong_dims.receipt.effective.height = 360;
        reseal(&mut wrong_dims);
        store_candidate(&store, &wrong_dims).unwrap();
        let err = promote_candidate(
            &store,
            &pack,
            &wrong_dims.candidate_id,
            &pack.source_revision,
        )
        .unwrap_err();
        assert_eq!(err.code, DIMENSION_MISMATCH);
        assert_eq!(approved_digest(&store).unwrap(), intact);

        // Moved pack: candidate conditioned under pack 1
        // cannot promote against pack 2's revision.
        let mut moved = mini();
        moved.film.shots[1].end = 9;
        let pack2 = export_conditioning_pack(&moved).unwrap();
        assert_ne!(pack2.source_revision, pack.source_revision);
        let err = promote_candidate(
            &store,
            &pack2,
            &candidate.candidate_id,
            &pack2.source_revision,
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(approved_digest(&store).unwrap(), intact);

        // The approved candidate is still the original one.
        let approved = approved_candidate(&store).unwrap().unwrap();
        assert_eq!(approved.candidate_digest, candidate.candidate_digest);
        // Unknown candidate refuses as not found, untouched store.
        let err =
            promote_candidate(&store, &pack, &"0".repeat(64), &pack.source_revision).unwrap_err();
        assert_eq!(err.code, CANDIDATE_NOT_FOUND);
        assert_eq!(approved_digest(&store).unwrap(), intact);
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn sai250_camera_only_change_stales_the_old_candidate_not_the_pose() {
        // Regression (SAI-250 matrix cell 4): moving only
        // shot A's camera eye leaves the film revision and
        // the sampled pose untouched, but moves that shot's
        // camera digest and therefore the pack digest — so
        // the candidate conditioned under the old camera
        // refuses as stale against the new pack (before the
        // fix it promoted: the pack sealed only the mode
        // word, and the film revision excludes cameras),
        // while a candidate re-conditioned from the new
        // pack promotes cleanly.
        let doc = mini();
        let (pack, candidate) = fake_candidate(&doc, 3);
        let store = temp_store("sai250-camera");
        store_candidate(&store, &candidate).unwrap();
        promote_candidate(
            &store,
            &pack,
            &candidate.candidate_id,
            &pack.source_revision,
        )
        .unwrap();
        let intact = approved_digest(&store).unwrap();

        let mut moved = mini();
        moved.cameras[0].camera.eye = [0.0, 2.0, 8.0];
        let pack2 = export_conditioning_pack(&moved).unwrap();
        assert_eq!(pack2.source_revision, pack.source_revision);
        assert_ne!(pack2.pack_digest, pack.pack_digest);
        assert_ne!(pack2.shots[0].camera_digest, pack.shots[0].camera_digest);
        assert_eq!(pack2.shots[1].camera_digest, pack.shots[1].camera_digest);
        assert_eq!(pack2.shots[0].camera_mode, pack.shots[0].camera_mode);
        let sample2 = condition_sample(&moved, 3).unwrap();
        assert_eq!(sample2.pose_digest, candidate.pose_digest);
        assert_eq!(sample2.eye, [0.0, 2.0, 8.0]);

        let err = promote_candidate(
            &store,
            &pack2,
            &candidate.candidate_id,
            &pack2.source_revision,
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(approved_digest(&store).unwrap(), intact);

        let request2 = conditioned_request(&pack2, &sample2).unwrap();
        let candidate2 = produce_candidate(&pack2, &request2, &DeterministicFakeExecutor).unwrap();
        assert_ne!(candidate2.candidate_id, candidate.candidate_id);
        store_candidate(&store, &candidate2).unwrap();
        let receipt = promote_candidate(
            &store,
            &pack2,
            &candidate2.candidate_id,
            &pack2.source_revision,
        )
        .unwrap();
        assert_eq!(receipt.candidate_id, candidate2.candidate_id);
        assert_eq!(
            approved_candidate(&store).unwrap().unwrap().candidate_id,
            candidate2.candidate_id
        );
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn sai253_independent_shot_reuses_after_other_shot_camera_edit() {
        // AC1/AC2 (SAI-253): editing shot A's camera
        // moves the global pack digest and A's camera
        // digest, but shot B is world-disjoint, so B's
        // per-shot digest recomputes identically under
        // the new pack and its candidate promotes with
        // no re-production — while A's old candidate
        // is stale against the new pack and a
        // re-conditioned A candidate is stale against
        // the old pack (both directions). The film
        // revision does not move on a camera-only edit.
        let doc = mini3();
        let (pack, cand_a) = fake_candidate(&doc, 2);
        let (_, cand_b) = fake_candidate(&doc, 6);
        assert!(is_hex64(&cand_b.shot_dependency_digest));
        assert_eq!(
            cand_b.receipt.requested.shot_dependency_digest,
            cand_b.shot_dependency_digest
        );
        let store = temp_store("sai253-indep");
        store_candidate(&store, &cand_a).unwrap();
        store_candidate(&store, &cand_b).unwrap();
        promote_candidate(&store, &pack, &cand_a.candidate_id, &pack.source_revision).unwrap();

        let mut moved = mini3();
        moved.cameras[0].camera.eye = [0.0, 2.0, 8.0];
        let pack2 = export_conditioning_pack(&moved).unwrap();
        assert_eq!(pack2.source_revision, pack.source_revision);
        assert_ne!(pack2.pack_digest, pack.pack_digest);
        assert_ne!(pack2.shots[0].camera_digest, pack.shots[0].camera_digest);
        assert_eq!(pack2.shots[1].camera_digest, pack.shots[1].camera_digest);
        // B's digest recomputes under both packs; A's does not.
        let b_under_new = shot_dependency_digest(
            &pack2,
            &cand_b.shot,
            cand_b.montage_frame,
            cand_b.local_frame,
            cand_b.world_frame,
            &cand_b.pose_digest,
        )
        .unwrap();
        assert_eq!(b_under_new, cand_b.shot_dependency_digest);
        let a_under_new = shot_dependency_digest(
            &pack2,
            &cand_a.shot,
            cand_a.montage_frame,
            cand_a.local_frame,
            cand_a.world_frame,
            &cand_a.pose_digest,
        )
        .unwrap();
        assert_ne!(a_under_new, cand_a.shot_dependency_digest);

        let receipt =
            promote_candidate(&store, &pack2, &cand_b.candidate_id, &pack2.source_revision)
                .unwrap();
        assert_eq!(receipt.candidate_id, cand_b.candidate_id);
        assert_eq!(receipt.pack_digest, pack2.pack_digest);
        assert_eq!(
            receipt.shot_dependency_digest,
            cand_b.shot_dependency_digest
        );
        assert_ne!(cand_b.pack_digest, pack2.pack_digest);
        let approved = approved_candidate(&store).unwrap().unwrap();
        assert_eq!(approved.candidate_id, cand_b.candidate_id);
        assert_eq!(approved.pack_digest, pack2.pack_digest);
        let intact = approved_digest(&store).unwrap();

        let err = promote_candidate(&store, &pack2, &cand_a.candidate_id, &pack2.source_revision)
            .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(approved_digest(&store).unwrap(), intact);

        let (pack2b, cand_a2) = fake_candidate(&moved, 2);
        assert_eq!(pack2b.pack_digest, pack2.pack_digest);
        store_candidate(&store, &cand_a2).unwrap();
        let err = promote_candidate(&store, &pack, &cand_a2.candidate_id, &pack.source_revision)
            .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        assert_eq!(approved_digest(&store).unwrap(), intact);
        promote_candidate(
            &store,
            &pack2,
            &cand_a2.candidate_id,
            &pack2.source_revision,
        )
        .unwrap();
        let _ = fs::remove_dir_all(&store);
    }

    #[test]
    fn sai253_overlapping_shot_stales_together_and_legacy_fails_closed() {
        // AC3 + compatibility (SAI-253): X and Y share
        // world frames (both sample world frame 2, so
        // their pose digests coincide there); editing
        // X's camera stales Y's candidate too, even
        // though Y's own row is untouched, while
        // disjoint Z still promotes. A pre-SAI-253
        // candidate (empty per-shot digest) promotes
        // only against its exact conditioning pack.
        let doc = mini_dep();
        let (pack, cand_x) = fake_candidate(&doc, 2);
        // The closure excludes the shot itself.
        let deps = |shot: &str| {
            dependent_rows(&pack, pack.shot(shot).unwrap())
                .iter()
                .map(|row| row.shot.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(deps("Y"), vec!["X"]);
        assert_eq!(deps("X"), vec!["Y"]);
        assert!(deps("Z").is_empty());
        let (_, cand_y) = fake_candidate(&doc, 4);
        let (_, cand_z) = fake_candidate(&doc, 10);
        assert_eq!(cand_x.world_frame, 2);
        assert_eq!(cand_y.world_frame, 2);
        assert_eq!(cand_x.pose_digest, cand_y.pose_digest);
        let store = temp_store("sai253-dep");
        for cand in [&cand_x, &cand_y, &cand_z] {
            store_candidate(&store, cand).unwrap();
        }
        promote_candidate(&store, &pack, &cand_z.candidate_id, &pack.source_revision).unwrap();
        let intact = approved_digest(&store).unwrap();

        let mut moved = mini_dep();
        moved.cameras[0].camera.eye = [0.0, 2.0, 8.0];
        let pack2 = export_conditioning_pack(&moved).unwrap();
        assert_eq!(pack2.shots[1].camera_digest, pack.shots[1].camera_digest);
        assert_ne!(pack2.shots[0].camera_digest, pack.shots[0].camera_digest);
        for stale in [&cand_x, &cand_y] {
            let err =
                promote_candidate(&store, &pack2, &stale.candidate_id, &pack2.source_revision)
                    .unwrap_err();
            assert_eq!(err.code, STALE_REVISION, "shot {}", stale.shot);
            assert_eq!(approved_digest(&store).unwrap(), intact);
        }
        promote_candidate(&store, &pack2, &cand_z.candidate_id, &pack2.source_revision).unwrap();

        // Legacy seal: strip the SAI-253 fields and
        // reseal; the record must verify and round-trip
        // without the new keys, then obey the old rule.
        let mut legacy = cand_z.clone();
        legacy.shot_dependency_digest = String::new();
        legacy.receipt.requested.shot_dependency_digest = String::new();
        reseal(&mut legacy);
        assert_eq!(legacy.candidate_id, cand_z.candidate_id);
        legacy.validate_sealed().unwrap();
        let value = serde_json::to_value(&legacy).unwrap();
        assert!(value.get("shot_dependency_digest").is_none());
        assert!(
            value["receipt"]["requested"]
                .get("shot_dependency_digest")
                .is_none()
        );
        let legacy_store = temp_store("sai253-legacy");
        store_candidate(&legacy_store, &legacy).unwrap();
        let err = promote_candidate(
            &legacy_store,
            &pack2,
            &legacy.candidate_id,
            &pack2.source_revision,
        )
        .unwrap_err();
        assert_eq!(err.code, STALE_REVISION);
        let receipt = promote_candidate(
            &legacy_store,
            &pack,
            &legacy.candidate_id,
            &pack.source_revision,
        )
        .unwrap();
        assert_eq!(receipt.pack_digest, pack.pack_digest);
        assert_eq!(receipt.shot_dependency_digest, "");
        let _ = fs::remove_dir_all(&store);
        let _ = fs::remove_dir_all(&legacy_store);
    }

    #[test]
    fn ac5_seam_works_without_media_runtime_and_production_guards_dimensions() {
        // No ComfyUI endpoint, Python or model is consulted
        // anywhere in this test: export, conditioning, the
        // mock executor and promotion are pure Rust over
        // the rehearsal document (AC5). The recipe mapping
        // is compile-time typing only.
        let doc = mini();
        let pack = export_conditioning_pack(&doc).unwrap();
        let sample = condition_sample(&doc, 5).unwrap();
        assert_eq!(sample.shot, "B");
        let request = conditioned_request(&pack, &sample).unwrap();

        struct WrongSizeExecutor;
        impl CandidateExecutor for WrongSizeExecutor {
            fn produce(
                &self,
                request: &ConditionedMediaRequest,
            ) -> ExchangeResult<ProducedArtifact> {
                Ok(ProducedArtifact::from_bytes(
                    "wrong-size://x",
                    b"bytes",
                    request.width + 1,
                    request.height,
                    "wrong-size-test-double",
                ))
            }
        }
        let err = produce_candidate(&pack, &request, &WrongSizeExecutor).unwrap_err();
        assert_eq!(err.code, DIMENSION_MISMATCH);

        // A sample on the wrong clock never reaches an executor.
        let mut drifted = sample.clone();
        drifted.fps = 30;
        assert_eq!(
            conditioned_request(&pack, &drifted).unwrap_err().code,
            WRONG_CLOCK
        );
        let mut wider = sample.clone();
        wider.width = 640;
        assert_eq!(
            conditioned_request(&pack, &wider).unwrap_err().code,
            DIMENSION_MISMATCH
        );
        // A frame outside the montage cannot be conditioned.
        assert_eq!(condition_sample(&doc, 8).unwrap_err().code, INVALID_REQUEST);
        // Real-handle claim shape (SAI-225) wraps and seals
        // through the same production guard.
        struct HandleExecutor;
        impl CandidateExecutor for HandleExecutor {
            fn produce(
                &self,
                request: &ConditionedMediaRequest,
            ) -> ExchangeResult<ProducedArtifact> {
                Ok(ProducedArtifact::from_comfy_handle(
                    "artifacts/job-x/image.png",
                    "a".repeat(64),
                    request.width,
                    request.height,
                    "comfyui-test-double",
                ))
            }
        }
        let candidate = produce_candidate(&pack, &request, &HandleExecutor).unwrap();
        assert_eq!(candidate.backend, "comfyui-test-double");
        assert_eq!(candidate.reference, "artifacts/job-x/image.png");
    }
}
