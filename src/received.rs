//! Received take: importing a generated or external clip and comparing it with
//! the guide (SAI-034).
//!
//! The name follows the project vocabulary: a *take* is the piece
//! of `takes`, and *received* distinguishes it from the guide and the store without
//! inventing a new term. The CLI wiring lives in `main.rs`
//! (command `received`): import, compare, classify,
//! reject, viewer and previous dispatch to this API without changing
//! its surface.
//!
//! Importing registers the clip with its own identity and hash (distinct
//! from the guide's) and metadata measured by counting decoded frames,
//! never copying the container-declared `nb_frames`. It never
//! mutates the guide nor the source file: it copies to a new directory
//! and an occupied destination is rejected untouched.
//!
//! The comparison is mechanical and bounded: per-frame fingerprint in
//! 48x27 gray (block mean with `scale=...:flags=area`) and
//! MAE distance between fingerprints. Declared threshold
//! [`DIVERGENCE_THRESHOLD`] with resynchronization margin
//! [`RESYNC_MARGIN`]. In the synthetic Puerto material measured to
//! fix it, a crf 28 re-encode gives max MAE 0.78 and crf 18
//! max 0.28 on that fingerprint, against a median of 1.44 between
//! adjacent guide frames; the order "the same index is
//! closer than the next one" holds in all 119 control pairs.
//! There is no universal detector: the valid scope is what the
//! synthetic tests demonstrate. A more aggressive re-encode, a crop
//! or a framing change may look like different content, and two
//! nearly identical adjacent frames may not separate.
//!
//! The semantic verdict is never inherited from the geometric rehearsal: the
//! comparison code does not depend on `diagnose`, `planner`, `scene`
//! nor the render (only synthetic test generation uses the existing
//! render to fabricate frames, and the comparison reads the resulting MP4s),
//! it has no `passed` field and the report copies no verdict from the
//! guide. Without an annotation the state is `pendiente_inspeccion`; the annotation is an
//! independent record signed by whoever observes (what was expected
//! to be seen versus what is seen) and is checked if its frame coincides
//! with the first mechanical divergence. Rejecting a received take writes
//! only a local record: in this module there is no path at all
//! that generates a new take when classifying or rejecting.
//! que genere una toma nueva al clasificar o rechazar.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identifier of the imported received-take manifest.
pub const SCHEMA: &str = "saiakera.recibida.v1";
/// Version of the manifest this code writes and accepts.
pub const VERSION: u32 = 1;
/// Identifier of the guide-versus-received comparison report.
pub const COMPARE_SCHEMA: &str = "saiakera.recibida-compare.v1";
/// Identifier of the independent observation annotation.
pub const ANNOTATION_SCHEMA: &str = "saiakera.recibida-annotation.v1";
/// Identifier of the local classification record of a divergence.
pub const CLASSIFICATION_SCHEMA: &str = "saiakera.recibida-classification.v1";
/// Identifier of the local rejection record of a received take.
pub const REJECTION_SCHEMA: &str = "saiakera.recibida-rejection.v1";
/// The destination already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The received-take manifest cannot be read or does not match the contract.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// The annotation cannot be read or does not match the contract.
pub const INVALID_ANNOTATION: &str = "invalid_annotation";
/// A fingerprint does not match the registered one: the piece changed.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// The external decoder cannot be launched.
pub const DECODER_UNAVAILABLE: &str = "decoder_unavailable";
/// The clip cannot be measured with the external probe.
pub const PROBE_UNAVAILABLE: &str = "probe_unavailable";
/// I/O failure when importing or registering.
pub const IO_ERROR: &str = "io_error";

/// Width of the per-frame fingerprint, in gray pixels.
pub const FP_W: usize = 48;
/// Height of the per-frame fingerprint, in gray pixels.
pub const FP_H: usize = 27;
/// Bytes of a fingerprint (`FP_W * FP_H`, in 8-bit gray).
pub const FP_BYTES: usize = FP_W * FP_H;
/// Declared MAE threshold (0..255) on the 48x27 fingerprint from which
/// an aligned frame counts as divergent.
pub const DIVERGENCE_THRESHOLD: f64 = 1.0;
/// Minimum margin by which the best neighboring frame must beat the
/// aligned one to count as resynchronization (temporal drift).
pub const RESYNC_MARGIN: f64 = 0.20;
/// Initial frames used to detect a shifted start.
pub const SHIFT_WINDOW: usize = 20;
/// Maximum initial shift, in frames, that is known to be searched.
pub const SHIFT_MAX: i64 = 12;
/// Neighbors tried when resynchronizing after a first divergence.
pub const RESYNC_MAX_DELTA: i64 = 3;

/// Name of the manifest inside the imported record.
pub const MANIFEST_NAME: &str = "recibida.json";
/// Name of the clip copy inside the imported record.
pub const CLIP_NAME: &str = "recibida.mp4";
/// Name of the local classification record.
pub const CLASSIFICATION_NAME: &str = "clasificacion.json";
/// Name of the local rejection record.
pub const REJECTION_NAME: &str = "rechazo.json";

/// Received-take error with a stable code for the client.
#[derive(Debug, Clone)]
pub struct ReceivedError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl ReceivedError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for ReceivedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for ReceivedError {}
impl Serialize for ReceivedError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            error: Detail<'a>,
        }
        #[derive(Serialize)]
        struct Detail<'a> {
            code: &'a str,
            message: &'a str,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
            },
        }
        .serialize(serializer)
    }
}

fn io_err(message: impl Into<String>) -> ReceivedError {
    ReceivedError::new(IO_ERROR, message)
}
fn invalid(message: impl Into<String>) -> ReceivedError {
    ReceivedError::new(INVALID_ARGUMENT, message)
}

/// Blake3 hash of the full content of a file, with its size.
fn hash_file(path: &Path) -> Result<(String, u64), ReceivedError> {
    let bytes = fs::read(path)
        .map_err(|e| io_err(format!("Cannot read {} to hash it: {e}", path.display())))?;
    Ok((
        blake3::hash(&bytes).to_hex().to_string(),
        bytes.len() as u64,
    ))
}

/// Identity of the guide in this record: its own namespace
/// over its content hash, so it is not confused with the received one.
fn guide_identity(content_hash: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:guide-ref:v1\0");
    h.update(content_hash.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Own identity of the received take: its content, the guide it was
/// registered against and its declared provenance. Distinct from the
/// guide identity even if the content looked alike.
fn received_identity(content_hash: &str, guide_hash: &str, origin: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:recibida-identity:v1\0");
    h.update(content_hash.as_bytes());
    h.update(b"\0");
    h.update(guide_hash.as_bytes());
    h.update(b"\0");
    h.update(origin.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Only the file name, never a machine path, in reports.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Declared provenance of the received take, supplied by whoever imports.
#[derive(Clone, Debug)]
pub struct DeclaredProvenance {
    /// Where the clip says it comes from (for example, an external generator).
    pub origin: String,
    /// Who declares it; nobody self-declares silently.
    pub declared_by: String,
}
impl DeclaredProvenance {
    fn validate(&self) -> Result<(), ReceivedError> {
        if self.origin.trim().is_empty() {
            return Err(invalid(
                "The declared provenance requires a non-empty origin",
            ));
        }
        if self.declared_by.trim().is_empty() {
            return Err(invalid("The declared provenance requires who declares it"));
        }
        Ok(())
    }
}

/// Reference to the comparison guide: its clip and, if it exists, its
/// public manifest (`guide.manifest.json`), from which the declared
/// times are read without depending on the rehearsal geometry.
#[derive(Clone, Debug)]
pub struct GuideRef {
    /// Local path of the guide MP4.
    pub clip: PathBuf,
    /// Local path of the guide manifest, if published with it.
    pub manifest: Option<PathBuf>,
}

/// Measured metadata of a clip: counted by decoding, not declared.
#[derive(Clone, Debug, Serialize)]
pub struct MeasuredClip {
    /// Width in pixels according to the probe.
    pub width: u32,
    /// Height in pixels according to the probe.
    pub height: u32,
    /// Numerator of the measured frames per second.
    pub fps_num: u32,
    /// Denominator of the measured frames per second.
    pub fps_den: u32,
    /// Measured frames per second, as a number.
    pub fps: f64,
    /// Frames counted by decoding the full clip.
    pub frames_counted: u32,
    /// Duration in seconds: counted frames between measured fps.
    pub duration_seconds: f64,
    /// Blake3 hash of the file content.
    pub blake3: String,
    /// Size of the file in bytes.
    pub bytes: u64,
    /// Only the file name, without machine paths.
    pub file_name: String,
}

/// Independent observation annotation: what is expected to be seen versus
/// what is seen in a frame. The signature and the kind (`manual` or
/// `declarada`) are supplied by whoever observes; this module infers neither
/// from any file name nor from any geometric measure.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    /// Must be the constant [`ANNOTATION_SCHEMA`].
    pub schema: String,
    /// Guide frame the observation refers to.
    pub frame: u32,
    /// What is expected to be seen in that frame.
    pub expected: String,
    /// What is actually seen in the received take in that frame.
    pub observed: String,
    /// Who signs the observation.
    pub signed_by: String,
    /// Kind of the signature: `manual` or `declarada`.
    pub kind: String,
    /// Optional free note of whoever observes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
impl Annotation {
    fn validate(&self) -> Result<(), ReceivedError> {
        let bad = |m: &str| ReceivedError::new(INVALID_ANNOTATION, m.to_string());
        if self.schema != ANNOTATION_SCHEMA {
            return Err(bad(&format!(
                "The annotation declares schema {:?}, not {ANNOTATION_SCHEMA:?}",
                self.schema
            )));
        }
        if self.kind != "manual" && self.kind != "declarada" && self.kind != "declared" {
            return Err(bad("The annotation must be signed as manual or declarada"));
        }
        if self.expected.trim().is_empty() || self.observed.trim().is_empty() {
            return Err(bad(
                "The annotation requires what is expected and what is seen",
            ));
        }
        if self.signed_by.trim().is_empty() {
            return Err(bad("The annotation must carry the observer's signature"));
        }
        Ok(())
    }
}

/// Reads and validates an independent annotation file.
pub fn load_annotation(path: &Path) -> Result<Annotation, ReceivedError> {
    let raw = fs::read(path).map_err(|e| {
        ReceivedError::new(
            INVALID_ANNOTATION,
            format!("Cannot read the annotation {}: {e}", path.display()),
        )
    })?;
    let ann: Annotation = serde_json::from_slice(&raw).map_err(|e| {
        ReceivedError::new(
            INVALID_ANNOTATION,
            format!("The annotation does not match the contract: {e}"),
        )
    })?;
    ann.validate()?;
    Ok(ann)
}

/// What the public guide manifest declares, read as generic JSON:
/// declared fps and frames and the shot intervals. The truth of the
/// comparison is the decoded counts; the declared is only reported and names the shot of a frame.
/// declared values are only reported and name the shot of a frame.
#[derive(Clone, Debug, Default)]
struct GuideManifestInfo {
    fps_declared: Option<f64>,
    frames_declared: Option<u32>,
    shots: Vec<(String, u32, u32)>,
}
impl GuideManifestInfo {
    fn shot_at(&self, frame: u32) -> Option<String> {
        self.shots
            .iter()
            .find(|(_, start, end)| frame >= *start && frame < *end)
            .map(|(id, _, _)| id.clone())
    }
}

fn read_guide_manifest(path: Option<&Path>) -> Result<GuideManifestInfo, ReceivedError> {
    let Some(path) = path else {
        return Ok(GuideManifestInfo::default());
    };
    let raw = fs::read(path).map_err(|e| {
        ReceivedError::new(
            INVALID_MANIFEST,
            format!("Cannot read the guide manifest {}: {e}", path.display()),
        )
    })?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        ReceivedError::new(
            INVALID_MANIFEST,
            format!("The guide manifest does not match the contract: {e}"),
        )
    })?;
    let fps_declared = value
        .get("fps")
        .and_then(serde_json::Value::as_f64)
        .filter(|f| *f > 0.0);
    let frames_declared = value
        .get("frames")
        .and_then(serde_json::Value::as_u64)
        .map(|n| n as u32);
    let mut shots = Vec::new();
    if let Some(list) = value.get("shots").and_then(serde_json::Value::as_array) {
        for shot in list {
            let id = shot
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let start = shot
                .get("start")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as u32;
            let end = shot
                .get("end")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as u32;
            if !id.is_empty() && end > start {
                shots.push((id, start, end));
            }
        }
    }
    Ok(GuideManifestInfo {
        fps_declared,
        frames_declared,
        shots,
    })
}

/// Rational fps of the probe: `24/1`, `24000/1001` and similar.
fn parse_rate(raw: &str) -> Option<(u32, u32)> {
    let (num, den) = raw.split_once('/')?;
    let num: u32 = num.trim().parse().ok()?;
    let den: u32 = den.trim().parse().ok()?;
    (num > 0 && den > 0).then_some((num, den))
}

struct Probed {
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
}

fn probe_with_program(path: &Path, ffprobe: &Path) -> Result<Probed, ReceivedError> {
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,avg_frame_rate,r_frame_rate",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            ReceivedError::new(
                PROBE_UNAVAILABLE,
                format!("Cannot launch the external probe: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(ReceivedError::new(
            PROBE_UNAVAILABLE,
            format!("The probe could not measure {}", path.display()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        ReceivedError::new(
            PROBE_UNAVAILABLE,
            format!("The probe returned an unreadable measure: {e}"),
        )
    })?;
    let stream = value
        .get("streams")
        .and_then(serde_json::Value::as_array)
        .and_then(|v| v.first())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let text = |key: &str| {
        stream
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
    };
    let rate = parse_rate(text("avg_frame_rate"))
        .or_else(|| parse_rate(text("r_frame_rate")))
        .ok_or_else(|| {
            ReceivedError::new(
                PROBE_UNAVAILABLE,
                format!("{} declares no usable frame rate", path.display()),
            )
        })?;
    Ok(Probed {
        width: stream
            .get("width")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32,
        height: stream
            .get("height")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32,
        fps_num: rate.0,
        fps_den: rate.1,
    })
}

/// Per-frame fingerprints: 48x27 gray with block mean. Decoding the
/// whole is also the counting: each fingerprint is one read frame.
fn fingerprints_with_program(path: &Path, ffmpeg: &Path) -> Result<Vec<Vec<u8>>, ReceivedError> {
    let filter = format!("scale={FP_W}:{FP_H}:flags=area,format=gray");
    let mut child = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vf", &filter, "-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            ReceivedError::new(
                DECODER_UNAVAILABLE,
                format!("Cannot launch the external decoder: {e}"),
            )
        })?;
    let mut stdout = child.stdout.take().expect("decoder stdout");
    let mut frames = Vec::new();
    let mut buf = vec![0u8; FP_BYTES];
    loop {
        match stdout.read_exact(&mut buf) {
            Ok(()) => frames.push(buf.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                let _ = child.kill();
                return Err(io_err(format!(
                    "Reading frames from {}: {e}",
                    path.display()
                )));
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| io_err(format!("Waiting for the decoder: {e}")))?;
    if !status.success() || frames.is_empty() {
        return Err(ReceivedError::new(
            DECODER_UNAVAILABLE,
            format!("The decoder could not read frames from {}", path.display()),
        ));
    }
    Ok(frames)
}

fn measure_with_programs(
    path: &Path,
    ffprobe: &Path,
    frames: &[Vec<u8>],
) -> Result<MeasuredClip, ReceivedError> {
    let probed = probe_with_program(path, ffprobe)?;
    let (hash, bytes) = hash_file(path)?;
    let fps = f64::from(probed.fps_num) / f64::from(probed.fps_den.max(1));
    let counted = frames.len() as u32;
    Ok(MeasuredClip {
        width: probed.width,
        height: probed.height,
        fps_num: probed.fps_num,
        fps_den: probed.fps_den,
        fps,
        frames_counted: counted,
        duration_seconds: f64::from(counted) / fps,
        blake3: hash,
        bytes,
        file_name: file_name(path),
    })
}

/// Per-frame fingerprints of a clip, decoding with FFmpeg.
/// Surface for the assembly (SAI-035): reuses exactly this
/// method (48x27 gray, block mean) instead of a new comparator.
pub fn frame_fingerprints(path: &Path) -> Result<Vec<Vec<u8>>, ReceivedError> {
    fingerprints_with_program(path, Path::new("ffmpeg"))
}

/// MAE distance (0..255) between two per-frame fingerprints.
pub fn fingerprint_distance(a: &[u8], b: &[u8]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
        .sum();
    sum as f64 / a.len().max(1) as f64
}

fn at(frames: &[Vec<u8>], index: i64) -> Option<&[u8]> {
    usize::try_from(index)
        .ok()
        .and_then(|i| frames.get(i))
        .map(Vec::as_slice)
}

/// Provenance stored in the manifest, without machine paths.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordProvenance {
    /// Origin declared by whoever imports.
    pub origin: String,
    /// Who declares it.
    pub declared_by: String,
    /// Name of the source file, without directories.
    pub source_file_name: String,
}

/// Measures stored in the manifest of the registered copy.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredMeasure {
    /// Width in pixels measured on the copy.
    pub width: u32,
    /// Height in pixels measured on the copy.
    pub height: u32,
    /// Numerator of the measured frames per second.
    pub fps_num: u32,
    /// Denominator of the measured frames per second.
    pub fps_den: u32,
    /// Frames counted by decoding the copy.
    pub frames_counted: u32,
    /// Duration in seconds of the copy.
    pub duration_seconds: f64,
}
impl From<&MeasuredClip> for StoredMeasure {
    fn from(m: &MeasuredClip) -> Self {
        Self {
            width: m.width,
            height: m.height,
            fps_num: m.fps_num,
            fps_den: m.fps_den,
            frames_counted: m.frames_counted,
            duration_seconds: m.duration_seconds,
        }
    }
}

/// The guide the take was registered against, linked by identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordGuide {
    /// Identity of the guide in its own namespace.
    pub identity: String,
    /// Blake3 hash of the guide content.
    pub blake3: String,
    /// Name of the guide file, without directories.
    pub file_name: String,
    /// Name of the public guide manifest, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_file_name: Option<String>,
    /// Guide frames counted at registration.
    pub frames_counted: u32,
    /// Numerator of the measured guide fps.
    pub fps_num: u32,
    /// Denominator of the measured guide fps.
    pub fps_den: u32,
}

/// Manifest of the imported record (`recibida.json`). It is written once
/// when importing and never rewritten: classifying, rejecting or
/// comparing leave this hash intact.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordManifest {
    /// Identifier of the manifest schema.
    pub schema: String,
    /// Version of the manifest format.
    pub version: u32,
    /// Initial state of the record: always `pendiente_inspeccion`
    /// until an independent annotation accompanies it in the
    /// comparison; importing approves nothing.
    pub status: String,
    /// Own identity of the received take.
    pub identity: String,
    /// Blake3 hash of the received clip.
    pub blake3: String,
    /// Size in bytes of the received clip.
    pub bytes: u64,
    /// Name of the clip inside the record.
    pub clip_file_name: String,
    /// Provenance declared at import.
    pub provenance: RecordProvenance,
    /// Measures counted on the registered copy.
    pub measured: StoredMeasure,
    /// Guide linked by identity at registration.
    pub guide: RecordGuide,
}

/// Report of importing (`import_received`).
#[derive(Clone, Debug, Serialize)]
pub struct ImportReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Directory of the created record, as requested by whoever imports.
    pub record: String,
    /// Published manifest, as requested by whoever imports.
    pub manifest: String,
    /// Own identity of the received take.
    pub identity: String,
    /// Blake3 hash of the received clip.
    pub blake3: String,
    /// Identity of the linked guide.
    pub guide_identity: String,
    /// Blake3 hash of the linked guide.
    pub guide_blake3: String,
    /// Frames counted of the registered copy.
    pub frames_counted: u32,
    /// State of the newly created record.
    pub status: &'static str,
}

/// The linked previous take: the guide registered at import, by
/// identity and hash. Returning to it overwrites no file.
#[derive(Clone, Debug, Serialize)]
pub struct PreviousTakeRef {
    /// Identity of the previous guide.
    pub guide_identity: String,
    /// Blake3 hash of the previous guide.
    pub guide_blake3: String,
    /// Name of the previous guide file.
    pub guide_file_name: String,
    /// Name of its public manifest, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_file_name: Option<String>,
    /// Identity of the registered received take.
    pub received_identity: String,
}

/// Reads the manifest of an imported record.
pub fn load_record(record_dir: &Path) -> Result<RecordManifest, ReceivedError> {
    let path = record_dir.join(MANIFEST_NAME);
    let raw = fs::read(&path).map_err(|e| {
        ReceivedError::new(
            INVALID_MANIFEST,
            format!("Cannot read {}: {e}", path.display()),
        )
    })?;
    let manifest: RecordManifest = serde_json::from_slice(&raw).map_err(|e| {
        ReceivedError::new(
            INVALID_MANIFEST,
            format!("The received-take manifest does not match the contract: {e}"),
        )
    })?;
    if manifest.schema != SCHEMA
        || manifest.version != VERSION
        || manifest.clip_file_name != CLIP_NAME
    {
        return Err(ReceivedError::new(
            INVALID_MANIFEST,
            "The manifest is not a received-take record v1",
        ));
    }
    Ok(manifest)
}

/// The guide linked at import, without mutating the record.
pub fn previous_take(record_dir: &Path) -> Result<PreviousTakeRef, ReceivedError> {
    let manifest = load_record(record_dir)?;
    Ok(PreviousTakeRef {
        guide_identity: manifest.guide.identity,
        guide_blake3: manifest.guide.blake3,
        guide_file_name: manifest.guide.file_name,
        manifest_file_name: manifest.guide.manifest_file_name,
        received_identity: manifest.identity,
    })
}

/// Path of the registered copy after checking its hash still matches
/// the manifest's.
fn verified_clip(record_dir: &Path, manifest: &RecordManifest) -> Result<PathBuf, ReceivedError> {
    let clip = record_dir.join(CLIP_NAME);
    let (hash, _) = hash_file(&clip)?;
    if hash != manifest.blake3 {
        return Err(ReceivedError::new(
            HASH_MISMATCH,
            format!(
                "The registered copy {} no longer matches its manifest hash",
                clip.display()
            ),
        ));
    }
    Ok(clip)
}

fn import_with_programs(
    source: &Path,
    dest_dir: &Path,
    provenance: &DeclaredProvenance,
    guide: &GuideRef,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<ImportReport, ReceivedError> {
    provenance.validate()?;
    if dest_dir.exists() {
        return Err(ReceivedError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination {} already exists and is not touched",
                dest_dir.display()
            ),
        ));
    }
    if !source.is_file() {
        return Err(invalid(format!(
            "The received take {} is not a file",
            source.display()
        )));
    }
    if !guide.clip.is_file() {
        return Err(invalid(format!(
            "The guide {} is not a file",
            guide.clip.display()
        )));
    }
    // Measure before creating anything: if the clip does not decode, no
    // half-done record remains. The guide is counted the same way, untouched.
    let guide_frames = fingerprints_with_program(&guide.clip, ffmpeg)?;
    let guide_measured = measure_with_programs(&guide.clip, ffprobe, &guide_frames)?;
    let _ = read_guide_manifest(guide.manifest.as_deref())?;
    let source_frames = fingerprints_with_program(source, ffmpeg)?;
    let source_measured = measure_with_programs(source, ffprobe, &source_frames)?;

    fs::create_dir(dest_dir)
        .map_err(|e| io_err(format!("Creating the record {}: {e}", dest_dir.display())))?;
    let created = (|| -> Result<ImportReport, ReceivedError> {
        let clip_dest = dest_dir.join(CLIP_NAME);
        fs::copy(source, &clip_dest).map_err(|e| {
            io_err(format!(
                "Copying the received take to {}: {e}",
                clip_dest.display()
            ))
        })?;
        let (copy_hash, copy_bytes) = hash_file(&clip_dest)?;
        if copy_hash != source_measured.blake3 {
            return Err(io_err("The registered copy does not match the source file"));
        }
        // The manifest measures come from the already registered copy,
        // counting its decoded frames.
        let copy_frames = fingerprints_with_program(&clip_dest, ffmpeg)?;
        let copy_measured = measure_with_programs(&clip_dest, ffprobe, &copy_frames)?;
        let identity = received_identity(&copy_hash, &guide_measured.blake3, &provenance.origin);
        let manifest = RecordManifest {
            schema: SCHEMA.to_string(),
            version: VERSION,
            status: "pendiente_inspeccion".to_string(),
            identity: identity.clone(),
            blake3: copy_hash.clone(),
            bytes: copy_bytes,
            clip_file_name: CLIP_NAME.to_string(),
            provenance: RecordProvenance {
                origin: provenance.origin.clone(),
                declared_by: provenance.declared_by.clone(),
                source_file_name: file_name(source),
            },
            measured: StoredMeasure::from(&copy_measured),
            guide: RecordGuide {
                identity: guide_identity(&guide_measured.blake3),
                blake3: guide_measured.blake3.clone(),
                file_name: guide_measured.file_name.clone(),
                manifest_file_name: guide.manifest.as_deref().map(file_name),
                frames_counted: guide_measured.frames_counted,
                fps_num: guide_measured.fps_num,
                fps_den: guide_measured.fps_den,
            },
        };
        let manifest_path = dest_dir.join(MANIFEST_NAME);
        let mut out = fs::File::create_new(&manifest_path)
            .map_err(|e| io_err(format!("Creating {}: {e}", manifest_path.display())))?;
        out.write_all(
            serde_json::to_string_pretty(&manifest)
                .expect("serializable manifest")
                .as_bytes(),
        )
        .and_then(|_| out.write_all(b"\n"))
        .map_err(|e| io_err(format!("Writing {}: {e}", manifest_path.display())))?;
        Ok(ImportReport {
            schema: SCHEMA,
            record: dest_dir.display().to_string(),
            manifest: manifest_path.display().to_string(),
            identity,
            blake3: copy_hash,
            guide_identity: guide_identity(&guide_measured.blake3),
            guide_blake3: guide_measured.blake3,
            frames_counted: copy_measured.frames_counted,
            status: "pendiente_inspeccion",
        })
    })();
    if created.is_err() {
        let _ = fs::remove_dir_all(dest_dir);
    }
    created
}

/// Imports a received take into a new directory: copies the clip,
/// registers it with its own identity and declared provenance, and measures
/// the copy by counting frames. Guide and source stay intact.
pub fn import_received(
    source: &Path,
    dest_dir: &Path,
    provenance: &DeclaredProvenance,
    guide: &GuideRef,
) -> Result<ImportReport, ReceivedError> {
    import_with_programs(
        source,
        dest_dir,
        provenance,
        guide,
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
    )
}

/// The guide in the comparison report, with the measured and the declared.
#[derive(Clone, Debug, Serialize)]
pub struct GuideSide {
    /// Identity of the guide in its own namespace.
    pub identity: String,
    /// Blake3 hash of the guide.
    pub blake3: String,
    /// Name of the guide file, without paths.
    pub file_name: String,
    /// Name of its public manifest, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_file_name: Option<String>,
    /// Fps declared in the manifest, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_fps: Option<f64>,
    /// Frames declared in the manifest, if there were any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_frames_declared: Option<u32>,
    /// Width measured in pixels.
    pub width: u32,
    /// Height measured in pixels.
    pub height: u32,
    /// Numerator of the measured fps.
    pub fps_num: u32,
    /// Denominator of the measured fps.
    pub fps_den: u32,
    /// Measured fps, as a number.
    pub fps: f64,
    /// Frames counted by decoding.
    pub frames_counted: u32,
    /// Shot of the manifest at the first divergence, if named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shot_at_first_divergence: Option<String>,
}

/// The received take in the report, with its own identity.
#[derive(Clone, Debug, Serialize)]
pub struct ReceivedSide {
    /// Own identity of the received take.
    pub identity: String,
    /// Blake3 hash of the received clip.
    pub blake3: String,
    /// Name of the received file, without paths.
    pub file_name: String,
    /// Origin declared at registration, if it came from a record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance_origin: Option<String>,
    /// Who declared the provenance, if it came from a record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance_declared_by: Option<String>,
    /// Width measured in pixels.
    pub width: u32,
    /// Height measured in pixels.
    pub height: u32,
    /// Numerator of the measured fps.
    pub fps_num: u32,
    /// Denominator of the measured fps.
    pub fps_den: u32,
    /// Measured fps, as a number.
    pub fps: f64,
    /// Frames counted by decoding.
    pub frames_counted: u32,
    /// Duration in seconds from the count.
    pub duration_seconds: f64,
}

/// Bounded comparison method, declared in every report.
#[derive(Clone, Debug, Serialize)]
pub struct MethodInfo {
    /// Fingerprint and distance used.
    pub fingerprint: &'static str,
    /// Declared divergence threshold.
    pub divergence_threshold: f64,
    /// Declared resynchronization margin.
    pub resync_margin: f64,
    /// Search window of the initial shift.
    pub shift_window: usize,
    /// Maximum initial shift searched.
    pub shift_max: i64,
    /// Neighbors tried when resynchronizing.
    pub resync_max_delta: i64,
    /// Honest scope of the method.
    pub note: &'static str,
}

/// A drift change detected during the sweep.
#[derive(Clone, Debug, Serialize)]
pub struct DriftChange {
    /// Received frame where resynchronization happens.
    pub received_frame: u32,
    /// Guide frame expected before the change.
    pub guide_frame_from: i64,
    /// Guide frame that matches in its place.
    pub guide_frame_to: i64,
    /// Drift delta applied (`to - from`).
    pub delta: i64,
}

/// Alignment between both scales after the mechanical sweep.
#[derive(Clone, Debug, Serialize)]
pub struct AlignmentInfo {
    /// Initial drift detected in the startup window.
    pub initial_drift_frames: i64,
    /// Drift the sweep ends with.
    pub final_drift_frames: i64,
    /// Received frames minus guide frames, counted.
    pub frame_count_delta_received_minus_guide: i64,
    /// Drift changes during the sweep, in order.
    pub drift_changes: Vec<DriftChange>,
    /// Largest aligned distance before the first divergence, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_aligned_distance_before_first_divergence: Option<f64>,
    /// Mean aligned distance before the first divergence, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_aligned_distance_before_first_divergence: Option<f64>,
}

/// The first instant guide and received diverge, on both
/// scales. No verdict field: it is a mechanical location.
#[derive(Clone, Debug, Serialize)]
pub struct FirstDivergence {
    /// `inicio_desplazado`, `desfase_temporal` or `cambio_de_contenido`.
    pub kind: &'static str,
    /// Guide frame where they diverge.
    pub guide_frame: u32,
    /// Second of the guide in that frame.
    pub guide_seconds: f64,
    /// Received frame where they diverge.
    pub received_frame: u32,
    /// Received second in that frame, in its own scale.
    pub received_seconds: f64,
    /// Expected drift at that instant (guide − received in content).
    pub drift_frames: i64,
    /// Distance to the expected aligned frame, if it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_aligned: Option<f64>,
    /// Distance to the same index without alignment, if it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_same_index: Option<f64>,
    /// Distance to the best neighboring frame, if tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_best_match: Option<f64>,
    /// Guide frame that matches best, if a neighbor was tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best_match_guide_frame: Option<u32>,
}

/// The independent annotation as it enters the report, marked as
/// independent: it comes from no geometric measure.
#[derive(Clone, Debug, Serialize)]
pub struct AnnotationRecord {
    /// Schema of the annotation.
    pub schema: String,
    /// Annotated guide frame.
    pub frame: u32,
    /// What was expected to be seen.
    pub expected: String,
    /// What is seen in the received take.
    pub observed: String,
    /// Who signs the observation.
    pub signed_by: String,
    /// Kind of the signature: `manual` or `declarada`.
    pub kind: String,
    /// Free note, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Always true: the annotation is not inherited from the rehearsal.
    pub independent: bool,
}

/// Contrast between the annotation and the first mechanical divergence.
#[derive(Clone, Debug, Serialize)]
pub struct SemanticCheck {
    /// Annotated frame in the guide scale.
    pub annotation_frame: u32,
    /// What was expected to be seen, according to the annotation.
    pub expected: String,
    /// What is seen, according to the annotation.
    pub observed: String,
    /// Guide frame of the first mechanical divergence, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_divergence_guide_frame: Option<u32>,
    /// True only if both coincide on the same frame.
    pub coincides_with_first_divergence: bool,
    /// Where this check comes from.
    pub source: &'static str,
}

/// Report of comparing a received take with the guide. This report has
/// no geometric verdict or approval field: the state is
/// `pendiente_inspeccion` without annotation and `con_anotacion` with one.
#[derive(Clone, Debug, Serialize)]
pub struct CompareReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// `pendiente_inspeccion` or `con_anotacion`.
    pub status: &'static str,
    /// The compared guide.
    pub guide: GuideSide,
    /// The compared received take.
    pub received: ReceivedSide,
    /// Declared method and tolerance.
    pub method: MethodInfo,
    /// Resulting alignment on both scales.
    pub alignment: AlignmentInfo,
    /// First located divergence, if there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_divergence: Option<FirstDivergence>,
    /// Independent annotation supplied, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotation: Option<AnnotationRecord>,
    /// Annotation-versus-mechanical-divergence contrast, if there was an annotation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic: Option<SemanticCheck>,
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

#[allow(clippy::too_many_arguments)]
fn compare_core(
    guide_measured: &MeasuredClip,
    guide_frames: &[Vec<u8>],
    guide_info: &GuideManifestInfo,
    received_measured: &MeasuredClip,
    received_frames: &[Vec<u8>],
    received_identity_value: String,
    provenance: Option<(&str, &str)>,
    annotation: Option<&Annotation>,
) -> Result<CompareReport, ReceivedError> {
    if let Some(ann) = annotation {
        ann.validate()?;
        if ann.frame >= guide_measured.frames_counted {
            return Err(ReceivedError::new(
                INVALID_ANNOTATION,
                format!(
                    "The annotation points to frame {} and the guide only has {} counted",
                    ann.frame, guide_measured.frames_counted
                ),
            ));
        }
    }
    let guide_len = guide_frames.len() as i64;
    let received_len = received_frames.len() as i64;

    // Shifted start: in the initial window, the best-matching shift must
    // beat the direct index by the declared margin.
    let window = (SHIFT_WINDOW as i64).min(received_len).max(0);
    let mean_for_shift = |shift: i64| -> Option<f64> {
        let mut values = Vec::new();
        for i in 0..window {
            if let (Some(rec), Some(gui)) = (at(received_frames, i), at(guide_frames, i + shift)) {
                values.push(fingerprint_distance(rec, gui));
            }
        }
        (values.len() >= 10).then(|| values.iter().sum::<f64>() / values.len() as f64)
    };
    let mean_zero = mean_for_shift(0).unwrap_or(f64::INFINITY);
    let mut best_shift = 0i64;
    let mut best_mean = mean_zero;
    for shift in -SHIFT_MAX..=SHIFT_MAX {
        if shift == 0 {
            continue;
        }
        if let Some(m) = mean_for_shift(shift)
            && m < best_mean
        {
            best_mean = m;
            best_shift = shift;
        }
    }
    let mut drift = 0i64;
    let mut first: Option<FirstDivergence> = None;
    if best_shift != 0
        && best_mean <= DIVERGENCE_THRESHOLD
        && mean_zero - best_mean >= RESYNC_MARGIN
    {
        drift = best_shift;
        let rec0 = &received_frames[0];
        let aligned = at(guide_frames, best_shift).map(|g| fingerprint_distance(rec0, g));
        first = Some(FirstDivergence {
            kind: "inicio_desplazado",
            guide_frame: best_shift.max(0) as u32,
            guide_seconds: best_shift.max(0) as f64 / guide_measured.fps,
            received_frame: 0,
            received_seconds: 0.0,
            drift_frames: best_shift,
            distance_aligned: aligned,
            distance_same_index: at(guide_frames, 0).map(|g| fingerprint_distance(rec0, g)),
            distance_best_match: aligned,
            best_match_guide_frame: (best_shift >= 0).then_some(best_shift as u32),
        });
    }
    let initial_drift = drift;
    let had_initial_divergence = first.is_some();
    let mut before_first: Vec<f64> = Vec::new();
    let mut drift_changes = Vec::new();

    for i in 0..received_len {
        let g = i + drift;
        let Some(aligned_fp) = at(guide_frames, g) else {
            if first.is_none() {
                let clamped = g.clamp(0, (guide_len - 1).max(0));
                first = Some(FirstDivergence {
                    kind: "cambio_de_contenido",
                    guide_frame: clamped as u32,
                    guide_seconds: clamped as f64 / guide_measured.fps,
                    received_frame: i as u32,
                    received_seconds: i as f64 / received_measured.fps,
                    drift_frames: drift,
                    distance_aligned: None,
                    distance_same_index: at(guide_frames, i)
                        .map(|gp| fingerprint_distance(&received_frames[i as usize], gp)),
                    distance_best_match: None,
                    best_match_guide_frame: None,
                });
            }
            continue;
        };
        let rec_fp = &received_frames[i as usize];
        let dist_aligned = fingerprint_distance(rec_fp, aligned_fp);
        let mut best_delta: Option<i64> = None;
        let mut best_dist: Option<f64> = None;
        for delta in -RESYNC_MAX_DELTA..=RESYNC_MAX_DELTA {
            if delta == 0 {
                continue;
            }
            if let Some(candidate) = at(guide_frames, g + delta) {
                let d = fingerprint_distance(rec_fp, candidate);
                if best_dist.is_none_or(|bd| d < bd) {
                    best_dist = Some(d);
                    best_delta = Some(delta);
                }
            }
        }
        let resync = best_dist
            .is_some_and(|bd| bd <= DIVERGENCE_THRESHOLD && bd < dist_aligned - RESYNC_MARGIN);
        let candidate = dist_aligned > DIVERGENCE_THRESHOLD || resync;
        if candidate {
            if first.is_none() {
                first = Some(FirstDivergence {
                    kind: if resync {
                        "desfase_temporal"
                    } else {
                        "cambio_de_contenido"
                    },
                    guide_frame: g as u32,
                    guide_seconds: g as f64 / guide_measured.fps,
                    received_frame: i as u32,
                    received_seconds: i as f64 / received_measured.fps,
                    drift_frames: drift,
                    distance_aligned: Some(dist_aligned),
                    distance_same_index: at(guide_frames, i)
                        .map(|gp| fingerprint_distance(rec_fp, gp)),
                    distance_best_match: best_dist,
                    best_match_guide_frame: best_delta.map(|d| (g + d).max(0) as u32),
                });
            }
            if resync {
                let delta = best_delta.expect("resync requires delta");
                drift_changes.push(DriftChange {
                    received_frame: i as u32,
                    guide_frame_from: g,
                    guide_frame_to: g + delta,
                    delta,
                });
                drift += delta;
            }
        } else if first.is_none() || (had_initial_divergence && i < SHIFT_WINDOW as i64) {
            before_first.push(dist_aligned);
        }
    }

    let shot = first
        .as_ref()
        .and_then(|f| guide_info.shot_at(f.guide_frame));
    let annotation_record = annotation.map(|ann| AnnotationRecord {
        schema: ann.schema.clone(),
        frame: ann.frame,
        expected: ann.expected.clone(),
        observed: ann.observed.clone(),
        signed_by: ann.signed_by.clone(),
        kind: ann.kind.clone(),
        note: ann.note.clone(),
        independent: true,
    });
    let semantic = annotation.map(|ann| SemanticCheck {
        annotation_frame: ann.frame,
        expected: ann.expected.clone(),
        observed: ann.observed.clone(),
        first_divergence_guide_frame: first.as_ref().map(|f| f.guide_frame),
        coincides_with_first_divergence: first.as_ref().is_some_and(|f| f.guide_frame == ann.frame),
        source: "anotacion_independiente_frente_a_desvio_mecanico",
    });
    Ok(CompareReport {
        schema: COMPARE_SCHEMA,
        status: if annotation.is_some() {
            "con_anotacion"
        } else {
            "pendiente_inspeccion"
        },
        guide: GuideSide {
            identity: guide_identity(&guide_measured.blake3),
            blake3: guide_measured.blake3.clone(),
            file_name: guide_measured.file_name.clone(),
            manifest_file_name: None,
            manifest_fps: guide_info.fps_declared,
            manifest_frames_declared: guide_info.frames_declared,
            width: guide_measured.width,
            height: guide_measured.height,
            fps_num: guide_measured.fps_num,
            fps_den: guide_measured.fps_den,
            fps: guide_measured.fps,
            frames_counted: guide_measured.frames_counted,
            shot_at_first_divergence: shot,
        },
        received: ReceivedSide {
            identity: received_identity_value,
            blake3: received_measured.blake3.clone(),
            file_name: received_measured.file_name.clone(),
            provenance_origin: provenance.map(|p| p.0.to_string()),
            provenance_declared_by: provenance.map(|p| p.1.to_string()),
            width: received_measured.width,
            height: received_measured.height,
            fps_num: received_measured.fps_num,
            fps_den: received_measured.fps_den,
            fps: received_measured.fps,
            frames_counted: received_measured.frames_counted,
            duration_seconds: received_measured.duration_seconds,
        },
        method: MethodInfo {
            fingerprint: "gray48x27-area-mae-v1",
            divergence_threshold: DIVERGENCE_THRESHOLD,
            resync_margin: RESYNC_MARGIN,
            shift_window: SHIFT_WINDOW,
            shift_max: SHIFT_MAX,
            resync_max_delta: RESYNC_MAX_DELTA,
            note: "Scope bounded to the synthetic test material: faithful re-encode without divergence, missing frame, shifted start and disappearing subject; no universal detector.",
        },
        alignment: AlignmentInfo {
            initial_drift_frames: initial_drift,
            final_drift_frames: drift,
            frame_count_delta_received_minus_guide: received_len - guide_len,
            drift_changes,
            max_aligned_distance_before_first_divergence: before_first
                .iter()
                .copied()
                .reduce(f64::max),
            mean_aligned_distance_before_first_divergence: mean(&before_first),
        },
        first_divergence: first,
        annotation: annotation_record,
        semantic,
    })
}

fn compare_clips_with_programs(
    guide: &GuideRef,
    received: &Path,
    annotation: Option<&Annotation>,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<CompareReport, ReceivedError> {
    if !guide.clip.is_file() {
        return Err(invalid(format!(
            "The guide {} is not a file",
            guide.clip.display()
        )));
    }
    if !received.is_file() {
        return Err(invalid(format!(
            "The received take {} is not a file",
            received.display()
        )));
    }
    let info = read_guide_manifest(guide.manifest.as_deref())?;
    let guide_frames = fingerprints_with_program(&guide.clip, ffmpeg)?;
    let guide_measured = measure_with_programs(&guide.clip, ffprobe, &guide_frames)?;
    let received_frames = fingerprints_with_program(received, ffmpeg)?;
    let received_measured = measure_with_programs(received, ffprobe, &received_frames)?;
    let identity = received_identity(
        &received_measured.blake3,
        &guide_measured.blake3,
        "sin-registro",
    );
    let mut report = compare_core(
        &guide_measured,
        &guide_frames,
        &info,
        &received_measured,
        &received_frames,
        identity,
        None,
        annotation,
    )?;
    report.guide.manifest_file_name = guide.manifest.as_deref().map(file_name);
    Ok(report)
}

/// Compares a loose received clip with the guide. Without a previous record there is
/// no declared provenance: the report says so with absent fields.
pub fn compare_clips(
    guide: &GuideRef,
    received: &Path,
    annotation: Option<&Annotation>,
) -> Result<CompareReport, ReceivedError> {
    compare_clips_with_programs(
        guide,
        received,
        annotation,
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
    )
}

fn compare_record_with_programs(
    record_dir: &Path,
    guide: &GuideRef,
    annotation: Option<&Annotation>,
    ffmpeg: &Path,
    ffprobe: &Path,
) -> Result<CompareReport, ReceivedError> {
    let manifest = load_record(record_dir)?;
    let clip = verified_clip(record_dir, &manifest)?;
    let info = read_guide_manifest(guide.manifest.as_deref())?;
    let guide_frames = fingerprints_with_program(&guide.clip, ffmpeg)?;
    let guide_measured = measure_with_programs(&guide.clip, ffprobe, &guide_frames)?;
    if guide_measured.blake3 != manifest.guide.blake3 {
        return Err(ReceivedError::new(
            HASH_MISMATCH,
            "The supplied guide is not the guide linked at take registration",
        ));
    }
    let received_frames = fingerprints_with_program(&clip, ffmpeg)?;
    let received_measured = measure_with_programs(&clip, ffprobe, &received_frames)?;
    let mut report = compare_core(
        &guide_measured,
        &guide_frames,
        &info,
        &received_measured,
        &received_frames,
        manifest.identity.clone(),
        Some((
            &manifest.provenance.origin,
            &manifest.provenance.declared_by,
        )),
        annotation,
    )?;
    report.guide.manifest_file_name = guide
        .manifest
        .as_deref()
        .map(file_name)
        .or_else(|| manifest.guide.manifest_file_name.clone());
    Ok(report)
}

/// Compares the registered copy of an imported take with the guide
/// linked at registration, checking both hashes.
pub fn compare_record(
    record_dir: &Path,
    guide: &GuideRef,
    annotation: Option<&Annotation>,
) -> Result<CompareReport, ReceivedError> {
    compare_record_with_programs(
        record_dir,
        guide,
        annotation,
        Path::new("ffmpeg"),
        Path::new("ffprobe"),
    )
}

/// Declared kind of a divergence when classifying a received take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviationKind {
    /// The content matches shifted in time.
    TemporalDrift,
    /// The subject the guide shows is missing.
    MissingSubject,
    /// The subject appears duplicated.
    DuplicatedSubject,
    /// Another camera or another framing.
    DifferentCamera,
    /// Another divergence described in free text.
    Other,
}
impl DeviationKind {
    /// Stable name of the kind in the records.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TemporalDrift => "desfase_temporal",
            Self::MissingSubject => "sujeto_ausente",
            Self::DuplicatedSubject => "sujeto_duplicado",
            Self::DifferentCamera => "camara_distinta",
            Self::Other => "otro",
        }
    }
    /// Parses the stable name of a kind.
    pub fn parse(raw: &str) -> Result<Self, ReceivedError> {
        match raw {
            "desfase_temporal" | "temporal_drift" => Ok(Self::TemporalDrift),
            "sujeto_ausente" | "missing_subject" => Ok(Self::MissingSubject),
            "sujeto_duplicado" | "duplicated_subject" => Ok(Self::DuplicatedSubject),
            "camara_distinta" | "different_camera" => Ok(Self::DifferentCamera),
            "otro" | "other" => Ok(Self::Other),
            other => Err(invalid(format!("Unknown divergence kind {other:?}"))),
        }
    }
    /// Declared minimal taxonomy, in presentation order.
    pub fn taxonomy() -> [Self; 5] {
        [
            Self::TemporalDrift,
            Self::MissingSubject,
            Self::DuplicatedSubject,
            Self::DifferentCamera,
            Self::Other,
        ]
    }
}

/// Local classification record of a divergence.
#[derive(Clone, Debug, Serialize)]
pub struct ClassificationRecord {
    /// Identifier of the record schema.
    pub schema: &'static str,
    /// Identity of the registered received take.
    pub received_identity: String,
    /// Hash of the received clip.
    pub received_blake3: String,
    /// Identity of the linked guide.
    pub guide_identity: String,
    /// Hash of the guide.
    pub guide_blake3: String,
    /// Declared kind of the divergence.
    pub kind: &'static str,
    /// Free text of whoever classifies.
    pub free_text: String,
    /// First mechanical divergence of the classified report, if there was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_divergence: Option<FirstDivergence>,
    /// Effect of the record: it only leaves a local trace.
    pub effect: &'static str,
}

/// Report of classifying (`classify`).
#[derive(Clone, Debug, Serialize)]
pub struct ClassificationReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Directory of the record, as requested by whoever classifies.
    pub record: String,
    /// Published classification file.
    pub classification: String,
    /// Declared kind.
    pub kind: &'static str,
    /// Identity of the received take.
    pub received_identity: String,
    /// Hash of the received clip.
    pub received_blake3: String,
}

/// Report of rejecting (`reject`).
#[derive(Clone, Debug, Serialize)]
pub struct RejectionReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Directory of the record, as requested by whoever rejects.
    pub record: String,
    /// Published rejection file.
    pub rejection: String,
    /// Identity of the rejected received take.
    pub received_identity: String,
    /// Hash of the rejected received clip.
    pub received_blake3: String,
    /// Declared effect: no path generates a new take.
    pub effect: &'static str,
}

fn check_report_matches_record(
    manifest: &RecordManifest,
    report: &CompareReport,
) -> Result<(), ReceivedError> {
    if report.received.blake3 != manifest.blake3 || report.guide.blake3 != manifest.guide.blake3 {
        return Err(ReceivedError::new(
            HASH_MISMATCH,
            "The report does not match the registered guide and received hashes",
        ));
    }
    Ok(())
}

fn write_new_json(path: &Path, value: &serde_json::Value) -> Result<(), ReceivedError> {
    if path.exists() {
        return Err(ReceivedError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination {} already exists and is not touched",
                path.display()
            ),
        ));
    }
    // No partial results (SAI-040): temporary file in the same directory +
    // hard link, via `crate::publish`; a midway failure leaves no
    // record occupying the final name.
    let mut content = serde_json::to_string_pretty(value)
        .expect("serializable record")
        .into_bytes();
    content.push(b'\n');
    crate::publish::publish_bytes(path, &content)
        .map_err(|e| io_err(format!("Writing {}: {e}", path.display())))
}

/// Classifies the first divergence of a registered take by storing a
/// new local record with the hash of both pieces. It generates no
/// take: it only writes `clasificacion.json` in the record.
/// The `otro` kind requires free text describing the divergence.
pub fn classify(
    record_dir: &Path,
    report: &CompareReport,
    kind: DeviationKind,
    free_text: &str,
) -> Result<ClassificationReport, ReceivedError> {
    if kind == DeviationKind::Other && free_text.trim().is_empty() {
        return Err(invalid(
            "The otro kind requires a text describing the divergence",
        ));
    }
    if free_text.chars().count() > 2000 {
        return Err(invalid(
            "The classification free text exceeds 2000 characters",
        ));
    }
    let manifest = load_record(record_dir)?;
    let _ = verified_clip(record_dir, &manifest)?;
    check_report_matches_record(&manifest, report)?;
    let record = ClassificationRecord {
        schema: CLASSIFICATION_SCHEMA,
        received_identity: manifest.identity.clone(),
        received_blake3: manifest.blake3.clone(),
        guide_identity: manifest.guide.identity.clone(),
        guide_blake3: manifest.guide.blake3.clone(),
        kind: kind.as_str(),
        free_text: free_text.to_string(),
        first_divergence: report.first_divergence.clone(),
        effect: "solo_registro_local",
    };
    let path = record_dir.join(CLASSIFICATION_NAME);
    write_new_json(
        &path,
        &serde_json::to_value(&record).expect("serializable classification"),
    )?;
    Ok(ClassificationReport {
        schema: CLASSIFICATION_SCHEMA,
        record: record_dir.display().to_string(),
        classification: path.display().to_string(),
        kind: kind.as_str(),
        received_identity: manifest.identity,
        received_blake3: manifest.blake3,
    })
}

/// Rejects a registered received take. The rejection is only a
/// local state (`rechazo.json` with both hashes): this path invokes no
/// generation at all, neither take encoder nor new guide.
pub fn reject(
    record_dir: &Path,
    report: &CompareReport,
    reason: &str,
) -> Result<RejectionReport, ReceivedError> {
    if reason.trim().is_empty() {
        return Err(invalid("The rejection requires a reason"));
    }
    let manifest = load_record(record_dir)?;
    let _ = verified_clip(record_dir, &manifest)?;
    check_report_matches_record(&manifest, report)?;
    let path = record_dir.join(REJECTION_NAME);
    let value = serde_json::json!({
        "schema": REJECTION_SCHEMA,
        "received_identity": manifest.identity,
        "received_blake3": manifest.blake3,
        "guide_identity": manifest.guide.identity,
        "guide_blake3": manifest.guide.blake3,
        "reason": reason,
        "effect": "sin_generacion",
        "note": "Local rejection: no new take is generated.",
    });
    write_new_json(&path, &value)?;
    Ok(RejectionReport {
        schema: REJECTION_SCHEMA,
        record: record_dir.display().to_string(),
        rejection: path.display().to_string(),
        received_identity: manifest.identity,
        received_blake3: manifest.blake3,
        effect: "sin_generacion",
    })
}

/// Identifier of the autonomous viewer of the received take.
pub const VIEWER_SCHEMA: &str = "saiakera.recibida-viewer.v1";

/// An instant adjacent to the first divergence, on both scales, with the
/// images already extracted from each clip.
#[derive(Clone, Debug, Serialize)]
pub struct SampleFrame {
    /// Offset from the first divergence: -1, 0 or 1.
    pub offset: i64,
    /// Guide frame, if it exists at that instant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_frame: Option<u32>,
    /// Second of the guide in that frame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_seconds: Option<f64>,
    /// Received frame, if it exists at that instant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_frame: Option<u32>,
    /// Received second in its own scale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_seconds: Option<f64>,
    /// Guide frame in base64 JPEG, if extracted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_image: Option<String>,
    /// Received frame in base64 JPEG, if extracted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_image: Option<String>,
}

/// Data the autonomous viewer reproduces without generating anything new.
#[derive(Clone, Debug, Serialize)]
pub struct ViewerPayload {
    /// Full comparison report.
    pub compare: CompareReport,
    /// Previous take linked by identity.
    pub previous: PreviousTakeRef,
    /// Minimal classification taxonomy.
    pub taxonomy: Vec<&'static str>,
    /// Instants adjacent to the first divergence.
    pub samples: Vec<SampleFrame>,
}

/// Report of writing the viewer (`write_viewer`).
#[derive(Clone, Debug, Serialize)]
pub struct ViewerReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Destination of the viewer, as requested by whoever writes it.
    pub viewer: String,
    /// Hash of the received clip in the report.
    pub received_blake3: String,
    /// Hash of the guide in the report.
    pub guide_blake3: String,
    /// Instants shown in the viewer.
    pub samples: usize,
}

fn extract_jpeg_with_program(
    path: &Path,
    frame: u32,
    ffmpeg: &Path,
) -> Result<Option<String>, ReceivedError> {
    let filter = format!("select='eq(n\\,{frame})',scale=288:162");
    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-vf",
            &filter,
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            ReceivedError::new(
                DECODER_UNAVAILABLE,
                format!("Cannot launch the external decoder: {e}"),
            )
        })?;
    Ok((out.status.success() && !out.stdout.is_empty()).then(|| STANDARD.encode(&out.stdout)))
}

fn samples_with_programs(
    guide_clip: &Path,
    received_clip: &Path,
    report: &CompareReport,
    ffmpeg: &Path,
) -> Result<Vec<SampleFrame>, ReceivedError> {
    let (guide_center, received_center) =
        report.first_divergence.as_ref().map_or((0i64, 0i64), |f| {
            (i64::from(f.guide_frame), i64::from(f.received_frame))
        });
    let mut samples = Vec::new();
    for offset in [-1i64, 0, 1] {
        let gf = guide_center + offset;
        let rf = received_center + offset;
        let guide_ok = gf >= 0 && gf < i64::from(report.guide.frames_counted);
        let received_ok = rf >= 0 && rf < i64::from(report.received.frames_counted);
        samples.push(SampleFrame {
            offset,
            guide_frame: guide_ok.then_some(gf as u32),
            guide_seconds: guide_ok.then(|| gf as f64 / report.guide.fps),
            received_frame: received_ok.then_some(rf as u32),
            received_seconds: received_ok.then(|| rf as f64 / report.received.fps),
            guide_image: if guide_ok {
                extract_jpeg_with_program(guide_clip, gf as u32, ffmpeg)?
            } else {
                None
            },
            received_image: if received_ok {
                extract_jpeg_with_program(received_clip, rf as u32, ffmpeg)?
            } else {
                None
            },
        });
    }
    Ok(samples)
}

/// Writes the autonomous HTML viewer to a new destination: guide and
/// received side by side at the first divergence and its neighbors, with
/// previous/next navigation, declared classification and a return
/// to the linked previous take. Never overwrites an existing destination.
pub fn write_viewer(
    dest: &Path,
    guide_clip: &Path,
    received_clip: &Path,
    report: &CompareReport,
    previous: &PreviousTakeRef,
) -> Result<ViewerReport, ReceivedError> {
    if dest.exists() {
        return Err(ReceivedError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination {} already exists and is not touched",
                dest.display()
            ),
        ));
    }
    let samples = samples_with_programs(guide_clip, received_clip, report, Path::new("ffmpeg"))?;
    let payload = ViewerPayload {
        compare: report.clone(),
        previous: previous.clone(),
        taxonomy: DeviationKind::taxonomy()
            .iter()
            .map(DeviationKind::as_str)
            .collect(),
        samples: samples.clone(),
    };
    let (head, tail) = include_str!("received.html")
        .split_once("/*PAYLOAD*/")
        .ok_or_else(|| io_err("The viewer template lacks the data marker"))?;
    // No partial results (SAI-040): the viewer is written to a temporary file
    // in the same directory and published by hard link
    // (`crate::publish`); a midway failure leaves no broken viewer
    // occupying the final name.
    crate::publish::publish_new(dest, |out| {
        out.write_all(head.as_bytes())?;
        serde_json::to_writer(&mut *out, &payload).map_err(std::io::Error::from)?;
        out.write_all(tail.as_bytes())
    })
    .map_err(|e| io_err(format!("Writing {}: {e}", dest.display())))?;
    Ok(ViewerReport {
        schema: VIEWER_SCHEMA,
        viewer: dest.display().to_string(),
        received_blake3: report.received.blake3.clone(),
        guide_blake3: report.guide.blake3.clone(),
        samples: samples.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;
    use crate::scene::{H, Layout, View, W};
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai034-received-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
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

    fn run_ok(program: &str, args: &[&str], what: &str) {
        let out = Command::new(program).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn evidence_guide() -> GuideRef {
        GuideRef {
            clip: PathBuf::from("evidence/guide.mp4"),
            manifest: None,
        }
    }

    fn make_reencode(source: &Path, dest: &Path, crf: u8) {
        let crf = crf.to_string();
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-i",
                source.to_str().unwrap(),
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                &crf,
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "re-encode",
        );
    }

    fn make_missing_frame(guide: &Path, dest: &Path, missing: u32) {
        let filter = format!("select='not(eq(n\\,{missing}))',setpts=N/(24*TB)");
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-i",
                guide.to_str().unwrap(),
                "-vf",
                &filter,
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "drop frame",
        );
    }

    fn make_shifted_start(guide: &Path, dest: &Path, skip: u32) {
        let filter = format!("trim=start_frame={skip},setpts=N/(24*TB)");
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-i",
                guide.to_str().unwrap(),
                "-vf",
                &filter,
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                dest.to_str().unwrap(),
            ],
            "shifted start",
        );
    }

    fn puerto_frame(frame: u32, radius: f32) -> Vec<u8> {
        let layout = Layout {
            radius,
            ..Layout::puerto()
        };
        let view = View::with_layout(frame, 120u32, 24, 550, layout);
        render::rgb(&view)
    }

    fn encode_rgb_frames(frames: &[Vec<u8>], dest: &Path) {
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-s",
                &format!("{W}x{H}"),
                "-r",
                "24",
                "-i",
                "-",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
            ])
            .arg(dest)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            for frame in frames {
                assert_eq!(frame.len(), W * H * 3);
                stdin.write_all(frame).unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "encode: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Synthetic pair of the F72 case: 80 frames of Puerto at 550 cm
    /// (the proposed camera, with the probe visible from F72).
    /// The received take uses the same renders up to F71 and renders with the
    /// probe removed (radius 0) from F72. The crop to 80 frames
    /// of the 120 line is declared: enough to fix the neighbors
    /// F71/F72/F73. The comparison does not use these renders: it only reads
    /// the two resulting MP4s and the minimal public manifest.
    fn build_probe_pair(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let guide_frames: Vec<Vec<u8>> = (0..80)
            .map(|f| puerto_frame(f, Layout::puerto().radius))
            .collect();
        let mut received_frames: Vec<Vec<u8>> = guide_frames[..72].to_vec();
        for f in 72..80 {
            received_frames.push(puerto_frame(f, 0.0));
        }
        let guide = dir.join("guia-f72.mp4");
        let received = dir.join("recibida-f72.mp4");
        encode_rgb_frames(&guide_frames, &guide);
        encode_rgb_frames(&received_frames, &received);
        let manifest = dir.join("guia-f72.manifest.json");
        fs::write(
            &manifest,
            serde_json::json!({
                "schema": "saiakera.guide.v1", "fps": 24, "frames": 80,
                "shots": [{"id": "puerto-01", "start": 0, "end": 80}]
            })
            .to_string(),
        )
        .unwrap();
        (guide, received, manifest)
    }

    fn probe_annotation() -> Annotation {
        Annotation {
            schema: ANNOTATION_SCHEMA.to_string(),
            frame: 72,
            expected: "La sonda se ve junto al pilar desde F72".to_string(),
            observed: "The probe does not appear from F72".to_string(),
            signed_by: "observacion-manual-sintetica-sai034".to_string(),
            kind: "manual".to_string(),
            note: Some("Synthetic sequence generated by code for SAI-034; the annotation is signed by the observer, not the geometric rehearsal.".to_string()),
        }
    }

    #[test]
    fn import_registers_own_identity_and_mutates_neither_guide_nor_source() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("importa");
        let guide = evidence_guide();
        let guide_path = guide.clip.clone();
        let source = dir.join("fuente-recibida.mp4");
        make_reencode(&guide_path, &source, 18);
        let guide_hash_before = hash_file(&guide_path).unwrap();
        let source_hash_before = hash_file(&source).unwrap();

        let record = dir.join("registro");
        let provenance = DeclaredProvenance {
            origin: "synthetic external test generator".to_string(),
            declared_by: "supervision-sai034".to_string(),
        };
        let report = import_received(&source, &record, &provenance, &guide).unwrap();
        assert_eq!(report.status, "pendiente_inspeccion");
        assert_ne!(report.identity, report.guide_identity);
        assert_eq!(report.frames_counted, 120);
        let manifest = load_record(&record).unwrap();
        assert_ne!(
            manifest.blake3, manifest.guide.blake3,
            "guide and received hashes differ"
        );
        assert_eq!(manifest.identity, report.identity);
        assert_eq!(
            manifest.measured.frames_counted, 120,
            "decoded count, not declared"
        );
        assert_eq!(
            (manifest.measured.fps_num, manifest.measured.fps_den),
            (24, 1)
        );
        assert_eq!(
            (manifest.measured.width, manifest.measured.height),
            (W as u32, H as u32)
        );
        assert_eq!(manifest.provenance.source_file_name, "fuente-recibida.mp4");
        assert_eq!(hash_file(&guide_path).unwrap(), guide_hash_before);
        assert_eq!(hash_file(&source).unwrap(), source_hash_before);
        let manifest_hash_before = hash_file(&record.join(MANIFEST_NAME)).unwrap();

        // Occupied destination: error without touching the record.
        let again = import_received(&source, &record, &provenance, &guide).unwrap_err();
        assert_eq!(again.code, DESTINATION_EXISTS);
        assert_eq!(
            hash_file(&record.join(MANIFEST_NAME)).unwrap(),
            manifest_hash_before
        );

        // Comparing, classifying and rejecting mutate neither guide, source nor manifest.
        let compare = compare_record(&record, &guide, None).unwrap();
        assert!(
            compare.first_divergence.is_none(),
            "the faithful re-encode is the no-divergence control"
        );
        assert_eq!(compare.status, "pendiente_inspeccion");
        let bad = classify(&record, &compare, DeviationKind::Other, "  ").unwrap_err();
        assert_eq!(bad.code, INVALID_ARGUMENT);
        assert!(!record.join(CLASSIFICATION_NAME).exists());
        let classified = classify(
            &record,
            &compare,
            DeviationKind::Other,
            "Faithful control re-encode, no mechanical divergence.",
        )
        .unwrap();
        assert_eq!(classified.kind, "otro");
        let record_json: serde_json::Value =
            serde_json::from_slice(&fs::read(record.join(CLASSIFICATION_NAME)).unwrap()).unwrap();
        assert_eq!(record_json["received_blake3"], manifest.blake3);
        assert_eq!(record_json["guide_blake3"], manifest.guide.blake3);
        assert_eq!(record_json["received_identity"], report.identity);
        assert_eq!(record_json["effect"], "solo_registro_local");
        let second =
            classify(&record, &compare, DeviationKind::TemporalDrift, "tarde").unwrap_err();
        assert_eq!(second.code, DESTINATION_EXISTS);

        let rejected = reject(
            &record,
            &compare,
            "Synthetic no-divergence control; rejected as an exercise.",
        )
        .unwrap();
        assert_eq!(rejected.effect, "sin_generacion");
        let rejection_json: serde_json::Value =
            serde_json::from_slice(&fs::read(record.join(REJECTION_NAME)).unwrap()).unwrap();
        assert_eq!(rejection_json["effect"], "sin_generacion");
        assert_eq!(rejection_json["received_blake3"], manifest.blake3);

        let mut names: Vec<String> = fs::read_dir(&record)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "clasificacion.json",
                "rechazo.json",
                "recibida.json",
                "recibida.mp4"
            ],
            "rejecting creates no new take"
        );

        let previous = previous_take(&record).unwrap();
        assert_eq!(previous.guide_identity, compare.guide.identity);
        assert_eq!(previous.guide_blake3, compare.guide.blake3);
        assert_eq!(previous.received_identity, manifest.identity);
        assert_eq!(hash_file(&guide_path).unwrap(), guide_hash_before);
        assert_eq!(hash_file(&source).unwrap(), source_hash_before);
        assert_eq!(
            hash_file(&record.join(MANIFEST_NAME)).unwrap(),
            manifest_hash_before
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn faithful_reencode_triggers_no_first_divergence() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("fiel");
        let guide = evidence_guide();
        for crf in [18u8, 28] {
            let received = dir.join(format!("fiel-{crf}.mp4"));
            make_reencode(&guide.clip, &received, crf);
            let report = compare_clips(&guide, &received, None).unwrap();
            eprintln!(
                "crf {crf}: max_before={:?} mean_before={:?} frames={}",
                report
                    .alignment
                    .max_aligned_distance_before_first_divergence,
                report
                    .alignment
                    .mean_aligned_distance_before_first_divergence,
                report.received.frames_counted
            );
            assert_eq!(report.received.frames_counted, 120);
            assert!(
                report.first_divergence.is_none(),
                "crf {crf} must not trigger a divergence: {:?}",
                report.first_divergence
            );
            assert_eq!(report.alignment.initial_drift_frames, 0);
            assert!(
                report
                    .alignment
                    .max_aligned_distance_before_first_divergence
                    .unwrap()
                    < DIVERGENCE_THRESHOLD
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_frame_at_30_is_located_on_both_scales() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("falta30");
        let guide = evidence_guide();
        let received = dir.join("sin-f30.mp4");
        make_missing_frame(&guide.clip, &received, 30);
        let report = compare_clips(&guide, &received, None).unwrap();
        let first = report
            .first_divergence
            .clone()
            .expect("must locate the first divergence");
        eprintln!(
            "falta30: {first:?} drift_changes={:?}",
            report.alignment.drift_changes
        );
        assert_eq!(report.received.frames_counted, 119);
        assert_eq!(first.kind, "desfase_temporal");
        assert_eq!(first.guide_frame, 30);
        assert_eq!(first.received_frame, 30);
        assert!((first.guide_seconds - 1.25).abs() < 1e-9);
        assert!((first.received_seconds - 1.25).abs() < 1e-9);
        assert_eq!(first.best_match_guide_frame, Some(31));
        assert_eq!(report.alignment.initial_drift_frames, 0);
        assert!(
            report
                .alignment
                .drift_changes
                .iter()
                .any(|d| d.received_frame == 30 && d.delta == 1 && d.guide_frame_to == 31)
        );
        assert_eq!(report.alignment.final_drift_frames, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_shifted_by_plus_five_is_located_on_both_scales() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("desplaza5");
        let guide = evidence_guide();
        let received = dir.join("desde-f5.mp4");
        make_shifted_start(&guide.clip, &received, 5);
        let report = compare_clips(&guide, &received, None).unwrap();
        let first = report
            .first_divergence
            .clone()
            .expect("must locate the initial drift");
        eprintln!("desplaza5: {first:?}");
        assert_eq!(report.received.frames_counted, 115);
        assert_eq!(first.kind, "inicio_desplazado");
        assert_eq!(first.received_frame, 0);
        assert_eq!(first.guide_frame, 5);
        assert!(first.received_seconds.abs() < 1e-9);
        assert!((first.guide_seconds - 5.0 / 24.0).abs() < 1e-9);
        assert_eq!(report.alignment.initial_drift_frames, 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_disappearing_at_f72_is_detected_with_independent_annotation() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("f72");
        let (guide_clip, received_clip, manifest_path) = build_probe_pair(&dir);
        let guide = GuideRef {
            clip: guide_clip.clone(),
            manifest: Some(manifest_path),
        };
        let annotation = probe_annotation();
        let report = compare_clips(&guide, &received_clip, Some(&annotation)).unwrap();
        let first = report
            .first_divergence
            .clone()
            .expect("the disappearance at F72 must be detected");
        eprintln!(
            "f72: {first:?} max_before={:?} mean_before={:?}",
            report
                .alignment
                .max_aligned_distance_before_first_divergence,
            report
                .alignment
                .mean_aligned_distance_before_first_divergence
        );
        assert_eq!(first.kind, "cambio_de_contenido");
        assert_eq!(first.guide_frame, 72);
        assert_eq!(first.received_frame, 72);
        assert!((first.guide_seconds - 3.0).abs() < 1e-9);
        assert!((first.received_seconds - 3.0).abs() < 1e-9);
        assert_eq!(report.status, "con_anotacion");
        let semantic = report
            .semantic
            .clone()
            .expect("with annotation there is semantic contrast");
        assert!(semantic.coincides_with_first_divergence);
        assert_eq!(semantic.annotation_frame, 72);
        assert_eq!(semantic.first_divergence_guide_frame, Some(72));
        let ann = report
            .annotation
            .clone()
            .expect("the annotation enters the report");
        assert!(ann.independent);
        assert_eq!(ann.signed_by, "observacion-manual-sintetica-sai034");
        assert_eq!(
            report.guide.shot_at_first_divergence.as_deref(),
            Some("puerto-01")
        );
        assert_eq!(report.guide.manifest_frames_declared, Some(80));
        assert_eq!(report.guide.frames_counted, 80);
        // Without annotation, the same pair is detected the same way mechanically
        // but stays pending: semantic certainty is not inherited.
        let bare = compare_clips(&guide, &received_clip, None).unwrap();
        assert_eq!(bare.status, "pendiente_inspeccion");
        assert!(bare.semantic.is_none() && bare.annotation.is_none());
        assert_eq!(
            bare.first_divergence
                .as_ref()
                .expect("mechanical divergence")
                .guide_frame,
            72
        );
        // No report field copies a rehearsal verdict.
        for candidate in [&report, &bare] {
            let json = serde_json::to_string(candidate).unwrap();
            assert!(
                !json.contains("\"passed\""),
                "sin campo passed heredado: {json}"
            );
            assert!(
                !json.contains("\"verdict\""),
                "sin campo verdict heredado: {json}"
            );
            assert!(!json.contains("aprobad"), "sin aprobado heredado: {json}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn video_without_annotations_stays_pending_without_inherited_verdict() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("arbitrario");
        let guide = evidence_guide();
        let arbitrary = dir.join("arbitrario.mp4");
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=576x324:rate=24",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "18",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "24",
                arbitrary.to_str().unwrap(),
            ],
            "arbitrary clip",
        );
        let record = dir.join("registro-arbitrario");
        let provenance = DeclaredProvenance {
            origin: "material arbitrario de prueba".to_string(),
            declared_by: "supervision-sai034".to_string(),
        };
        import_received(&arbitrary, &record, &provenance, &guide).unwrap();
        let report = compare_record(&record, &guide, None).unwrap();
        eprintln!(
            "arbitrario: status={} first={:?}",
            report.status, report.first_divergence
        );
        assert_eq!(report.status, "pendiente_inspeccion");
        assert!(report.annotation.is_none() && report.semantic.is_none());
        assert!(
            report.first_divergence.is_some(),
            "the mechanical part does compare without annotation"
        );
        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains("\"passed\"")
                && !json.contains("\"verdict\"")
                && !json.contains("aprobad")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn viewer_shows_both_scales_and_does_not_overwrite() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("visor");
        let guide = evidence_guide();
        let received = dir.join("sin-f30-visor.mp4");
        make_missing_frame(&guide.clip, &received, 30);
        let report = compare_clips(&guide, &received, None).unwrap();
        let previous = PreviousTakeRef {
            guide_identity: report.guide.identity.clone(),
            guide_blake3: report.guide.blake3.clone(),
            guide_file_name: report.guide.file_name.clone(),
            manifest_file_name: None,
            received_identity: report.received.identity.clone(),
        };
        let dest = dir.join("visor.html");
        let written = write_viewer(&dest, &guide.clip, &received, &report, &previous).unwrap();
        assert_eq!(written.samples, 3);
        let html = fs::read_to_string(&dest).unwrap();
        assert!(
            html.contains(&report.guide.blake3),
            "guide hash in the viewer"
        );
        assert!(
            html.contains(&report.received.blake3),
            "received hash in the viewer"
        );
        assert!(
            html.contains("\"guide_frame\":30") && html.contains("\"received_frame\":30"),
            "first divergence on both scales in the data"
        );
        assert!(
            html.contains("\"offset\":0")
                && html.contains("\"offset\":-1")
                && html.contains("\"offset\":1")
        );
        assert!(
            html.contains(&report.guide.identity),
            "toma anterior enlazada por identidad"
        );
        for needle in [
            "desfase_temporal",
            "sujeto_ausente",
            "sujeto_duplicado",
            "camara_distinta",
            "Back to the previous take",
            "sin_generacion",
            "id=\"prev\"",
            "id=\"next\"",
            "id=\"classify-btn\"",
            "id=\"reject-btn\"",
        ] {
            assert!(html.contains(needle), "the viewer must contain {needle}");
        }
        assert!(
            !html.contains("fetch(") && !html.contains("XMLHttpRequest"),
            "the autonomous viewer calls no service"
        );
        let hash_before = hash_file(&dest).unwrap();
        let again = write_viewer(&dest, &guide.clip, &received, &report, &previous).unwrap_err();
        assert_eq!(again.code, DESTINATION_EXISTS);
        assert_eq!(hash_file(&dest).unwrap(), hash_before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_annotation_and_missing_decoder_are_rejected() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("invalida");
        let mut ann = probe_annotation();
        ann.kind = "automatica".to_string();
        let path = dir.join("anotacion-mala.json");
        fs::write(&path, serde_json::to_string(&ann).unwrap()).unwrap();
        let err = load_annotation(&path).unwrap_err();
        assert_eq!(err.code, INVALID_ANNOTATION);

        let mut out_of_range = probe_annotation();
        out_of_range.frame = 999;
        let guide = evidence_guide();
        let received = dir.join("fiel-anotacion.mp4");
        make_reencode(&guide.clip, &received, 18);
        let err = compare_clips(&guide, &received, Some(&out_of_range)).unwrap_err();
        assert_eq!(err.code, INVALID_ANNOTATION);

        let err = fingerprints_with_program(&guide.clip, Path::new("/nonexistent/ffmpeg-sai034"))
            .unwrap_err();
        assert_eq!(err.code, DECODER_UNAVAILABLE);
        assert_eq!(
            DeviationKind::parse("sujeto_ausente").unwrap(),
            DeviationKind::MissingSubject
        );
        assert_eq!(
            DeviationKind::parse("magia").unwrap_err().code,
            INVALID_ARGUMENT
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
