//! Local assembly: substitute a single shot and recover the original
//! assembly (SAI-035).
//!
//! The name follows the project vocabulary: *montaje* (assembly) is the
//! film ordered by shots (that is how `modules::rehearsal`'s rehearsal
//! and the guide speak —"interval assembly"—), not a new editor.
//! This module is declared from `modules.rs`, like `blind`, because
//! `main.rs` is reserved to the parallel budget wave (SAI-032): no
//! provisional `lib.rs` is created (it would be a second crate root to
//! remove later when integrating) and CLI wiring remains as next step
//! after integrating that wave. API surface + tests for now.
//! integrar esa ola. Superficie API + pruebas ahora.
//!
//! Model: a versioned assembly manifest references each segment by identity
//! and Blake3 hash of its approved source —a `received` take reuses its
//! record (identity, hash and recorded copy verified when measuring); a
//! guide shot or a local result is measured equally, counting decoded
//! frames with `received`'s method, never the declared `nb_frames`.
//! Substituting writes a new manifest version pointing one segment at
//! another source; reverting writes another version returning to the
//! previous manifest's sources. No destination is ever overwritten and
//! no source file is opened for writing on any path: sources are only read
//! (`ffmpeg -i`, read copy) and reversion recovers previous hashes because
//! the originals were never touched.
//!
//! Compatibility and normalization (AC2): if the substitute source brings
//! another rate, another geometry or a different duration than the slot's
//! frames, substituting with no declared normalization decision is rejected
//! naming each incompatibility against the assembly's value. With a decision
//! —resample the rate, scale and crop to the geometry, adjust duration by
//! trimming or filling with the last frame—, the three flags must cover each
//! computed incompatibility and the decision stays registered with its
//! numbers (frames before, after resampling and after adjustment; resulting
//! shift: zero by construction, verified by counting when exporting).
//!
//! Honest export (AC3): per segment it declares whether its stream was reused
//! (copy without re-encoding, only when rate, geometry, duration and H.264
//! codec already match) or re-encoded (there is registered normalization or
//! the codec is not copyable to H.264 MP4), with the reason. Audio, if any,
//! is `sound`'s sidecar WAV (SAI-015): never muxed inside the MP4; it is
//! copied to a new sibling and the marks' onsets are verified at their exact
//! samples, so substituting video does not shift the sound. Scope limited
//! to direct cuts: no fades or transitions. Everything is local with external
//! FFmpeg/ffprobe: this module references no network nor any provider.

use crate::film::FrameRate;
use crate::received;
use crate::sound;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identifier of the assembly manifest.
pub const SCHEMA: &str = "saiakera.montaje.v1";
/// Identifier of the export report.
pub const EXPORT_SCHEMA: &str = "saiakera.montaje-export.v1";
/// Initial version of the manifest; each substitution or reversion
/// publishes the next one (the `SCHEMA` schema fixes the format).
pub const VERSION: u32 = 1;
/// The destination already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The manifest cannot be read or does not meet the contract.
pub const INVALID_MANIFEST: &str = "invalid_manifest";
/// The requested shot does not exist in the assembly.
pub const SHOT_NOT_FOUND: &str = "shot_not_found";
/// A normalization decision covering an incompatibility is missing.
pub const NORMALIZATION_REQUIRED: &str = "normalization_required";
/// A hash does not match the registered one: the piece changed.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// The external decoder cannot be launched.
pub const DECODER_UNAVAILABLE: &str = "decoder_unavailable";
/// The clip cannot be measured with the external probe.
pub const PROBE_UNAVAILABLE: &str = "probe_unavailable";
/// The encoder failed or the result does not match the manifest.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// The sidecar sound track does not meet the format or lost synchrony.
pub const INVALID_SOUND: &str = "invalid_sound";
/// Input/output failure publishing manifest or export.
pub const IO_ERROR: &str = "io_error";

/// Assembly error with stable client code.
#[derive(Debug, Clone)]
pub struct AssemblyError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl AssemblyError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for AssemblyError {}
impl Serialize for AssemblyError {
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

fn io_err(message: impl Into<String>) -> AssemblyError {
    AssemblyError::new(IO_ERROR, message)
}
fn invalid(message: impl Into<String>) -> AssemblyError {
    AssemblyError::new(INVALID_ARGUMENT, message)
}
fn from_received(e: received::ReceivedError) -> AssemblyError {
    AssemblyError::new(e.code, e.message)
}

/// Blake3 hash of a file's full content, with its size.
/// The source is only read; never opened for writing.
fn hash_file(path: &Path) -> Result<(String, u64), AssemblyError> {
    let bytes = fs::read(path)
        .map_err(|e| io_err(format!("Cannot read {} to seal it: {e}", path.display())))?;
    Ok((
        blake3::hash(&bytes).to_hex().to_string(),
        bytes.len() as u64,
    ))
}

/// Only the file name, never a machine path, where the report does
/// not need the full path.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Kind of an approved source that may occupy a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Segment coming from the package/guide (SAI-009/028): its identity is
    /// declared by whoever assembles (guide source and shot identifier).
    #[serde(rename = "guia", alias = "guide")]
    Guide,
    /// Take imported by `received` (SAI-034): identity and hash are the
    /// record's, verified over the recorded copy.
    #[serde(rename = "recibida", alias = "received")]
    Received,
    /// Loose approved local result (an already accepted clip, no record):
    /// its identity derives from its hash, with its own namespace so as not
    /// to confuse it with a guide.
    Local,
}
impl SourceKind {
    /// Stable name of the kind, for reports and reasons.
    pub fn name(self) -> &'static str {
        match self {
            SourceKind::Guide => "guia",
            SourceKind::Received => "recibida",
            SourceKind::Local => "local",
        }
    }
}

/// Own identity of a local source: its hash in a namespace
/// distinguishing it from a guide identity.
fn derived_identity(kind: SourceKind, content_hash: &str) -> String {
    let domain: &[u8] = match kind {
        SourceKind::Guide => b"saiakera:montaje-guia-ref:v1\0",
        SourceKind::Received => b"saiakera:montaje-recibida-ref:v1\0",
        SourceKind::Local => b"saiakera:montaje-local:v1\0",
    };
    let mut h = blake3::Hasher::new();
    h.update(domain);
    h.update(content_hash.as_bytes());
    h.finalize().to_hex().to_string()
}

/// Persisted reference to a segment's source: kind, identity, hash
/// and path as declared by whoever assembled.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRef {
    /// Kind of the approved source.
    pub kind: SourceKind,
    /// Identity of the source (from the record if `recibida`).
    pub identity: String,
    /// Blake3 hash of the source file content.
    pub blake3: String,
    /// Path of the source file as declared when measuring it.
    pub path: String,
    /// Only the source file name.
    pub file_name: String,
}

/// Source measures stored in the manifest: counted by decoding and
/// probed, never declared by the container.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredSourceMeasure {
    /// Measured width in pixels.
    pub width: u32,
    /// Measured height in pixels.
    pub height: u32,
    /// Numerator of the measured fps.
    pub fps_num: u32,
    /// Denominator of the measured fps.
    pub fps_den: u32,
    /// Frames counted by decoding the source.
    pub frames_counted: u32,
    /// Measured video codec (`h264`, `mpeg4`, …).
    pub codec_name: String,
}

/// An approved source candidate to substitute a segment. For a received
/// take it is built from its record, not by hand.
#[derive(Clone, Debug)]
pub struct ApprovedSource {
    /// Kind of the source.
    pub kind: SourceKind,
    /// Declared identity, if the source carries one (guide or received).
    pub identity: Option<String>,
    /// Local path of the approved clip.
    pub path: PathBuf,
    /// Expected hash if the source comes from a record: when measuring, the
    /// content must still be the registered one.
    expected_blake3: Option<String>,
}
impl ApprovedSource {
    /// A loose approved local result; its identity derives from its hash
    /// when measured.
    pub fn local_clip(path: impl Into<PathBuf>) -> Self {
        Self {
            kind: SourceKind::Local,
            identity: None,
            path: path.into(),
            expected_blake3: None,
        }
    }

    /// A guide/package segment, with the identity declared by whoever
    /// assembles (for example, guide source and shot identifier).
    pub fn guide_clip(
        path: impl Into<PathBuf>,
        identity: impl Into<String>,
    ) -> Result<Self, AssemblyError> {
        let identity = identity.into();
        if identity.trim().is_empty() {
            return Err(invalid(
                "A guide segment requires its source's declared identity",
            ));
        }
        Ok(Self {
            kind: SourceKind::Guide,
            identity: Some(identity),
            path: path.into(),
            expected_blake3: None,
        })
    }

    /// The received take recorded at `record_dir`: identity, hash and
    /// recorded copy come from `received`, not from the caller. The record's
    /// manifest is not modified.
    pub fn from_received_record(record_dir: &Path) -> Result<Self, AssemblyError> {
        let manifest = received::load_record(record_dir).map_err(from_received)?;
        Ok(Self {
            kind: SourceKind::Received,
            identity: Some(manifest.identity),
            path: record_dir.join(received::CLIP_NAME),
            expected_blake3: Some(manifest.blake3),
        })
    }
}

/// An already measured approved source: persistable reference and
/// measures counted by decoding (`received` hashes) plus probe.
#[derive(Clone, Debug, Serialize)]
pub struct MeasuredSource {
    /// Reference to the source (kind, identity, hash, path).
    pub source: SourceRef,
    /// Counted/probed measures of the source.
    pub measured: StoredSourceMeasure,
    /// Size in bytes of the source file.
    pub bytes: u64,
}

/// Probe fps rational: `24/1`, `24000/1001` and similar.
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
    codec_name: String,
}

fn probe_clip(path: &Path) -> Result<Probed, AssemblyError> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,avg_frame_rate,r_frame_rate",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            AssemblyError::new(
                PROBE_UNAVAILABLE,
                format!("Cannot launch the external probe: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(AssemblyError::new(
            PROBE_UNAVAILABLE,
            format!("The probe could not measure {}", path.display()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        AssemblyError::new(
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
            .to_string()
    };
    let rate = parse_rate(&text("avg_frame_rate"))
        .or_else(|| parse_rate(&text("r_frame_rate")))
        .ok_or_else(|| {
            AssemblyError::new(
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
        codec_name: text("codec_name"),
    })
}

/// Measures an approved source without touching it: content hash
/// (verified against the record if it comes from `received`), probe of
/// geometry/rate/codec and frame count by decoding with `received`'s
/// method (each hash is one read frame).
pub fn measure_approved_source(
    candidate: &ApprovedSource,
) -> Result<MeasuredSource, AssemblyError> {
    if !candidate.path.is_file() {
        return Err(invalid(format!(
            "The approved source {} is not a file",
            candidate.path.display()
        )));
    }
    let (hash, bytes) = hash_file(&candidate.path)?;
    if let Some(expected) = &candidate.expected_blake3
        && expected != &hash
    {
        return Err(AssemblyError::new(
            HASH_MISMATCH,
            format!(
                "The recorded copy {} no longer matches its record hash",
                candidate.path.display()
            ),
        ));
    }
    let identity = candidate
        .identity
        .clone()
        .unwrap_or_else(|| derived_identity(candidate.kind, &hash));
    let probed = probe_clip(&candidate.path)?;
    let frames = received::frame_fingerprints(&candidate.path).map_err(from_received)?;
    Ok(MeasuredSource {
        source: SourceRef {
            kind: candidate.kind,
            identity,
            blake3: hash,
            path: candidate.path.display().to_string(),
            file_name: file_name(&candidate.path),
        },
        measured: StoredSourceMeasure {
            width: probed.width,
            height: probed.height,
            fps_num: probed.fps_num,
            fps_den: probed.fps_den,
            frames_counted: frames.len() as u32,
            codec_name: probed.codec_name,
        },
        bytes,
    })
}

/// Normalization decision declared by whoever substitutes. With no
/// decision covering each incompatibility, there is no substitution:
/// converting an incompatible stream is signaled, not hidden.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizationDecision {
    /// Who declares the decision; nobody declares themselves silently.
    pub declared_by: String,
    /// Why normalization happens instead of using the source as is.
    pub reason: String,
    /// Resample the source rate to the assembly rate.
    #[serde(rename = "remuestrear_tasa", alias = "resample_rate")]
    pub resample_rate: bool,
    /// Scale and crop (centered) to the assembly geometry.
    #[serde(rename = "escalar_recortar_geometria", alias = "scale_crop_geometry")]
    pub scale_crop_geometry: bool,
    /// Adjust duration to the slot: trim surplus or fill by cloning the
    /// last frame.
    #[serde(rename = "ajustar_duracion", alias = "adjust_duration")]
    pub adjust_duration: bool,
}
impl NormalizationDecision {
    fn validate(&self) -> Result<(), AssemblyError> {
        if self.declared_by.trim().is_empty() {
            return Err(invalid("The normalization decision requires declared_by"));
        }
        if self.reason.trim().is_empty() {
            return Err(invalid("The normalization decision requires a reason"));
        }
        Ok(())
    }
}

/// The normalization applied to a segment, with its numbers. It stays
/// in the manifest: export cites it as re-encoding reason and reverting
/// returns to the previous version without it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalizationRecord {
    /// Who declared the decision.
    pub declared_by: String,
    /// Declared reason.
    pub reason: String,
    /// Source rate before normalizing (numerator).
    pub fps_before_num: u32,
    /// Denominator of the previous rate.
    pub fps_before_den: u32,
    /// Source width before.
    pub width_before: u32,
    /// Source height before.
    pub height_before: u32,
    /// Counted frames of the source before normalizing.
    pub frames_before: u32,
    /// Frames the rate resampling leaves, if any (the same as before if none).
    /// (los mismos de antes si no lo hubo).
    #[serde(rename = "frames_after_remuestreo", alias = "frames_after_resampling")]
    pub frames_after_resampling: u32,
    /// Slot frames after duration adjustment.
    pub frames_after: u32,
    /// Resulting shift in frames after normalizing: zero by construction
    /// (the slot does not move), verified when counting the exported segment.
    /// contar el segmento exportado.
    #[serde(rename = "desplazamiento_resultante", alias = "resulting_shift")]
    pub resulting_shift: i64,
    /// Whether the rate was resampled.
    #[serde(rename = "remuestreo_tasa", alias = "rate_resampled")]
    pub rate_resampled: bool,
    /// Whether the geometry was scaled/cropped.
    #[serde(rename = "geometria_normalizada", alias = "geometry_normalized")]
    pub geometry_normalized: bool,
    /// Whether duration was adjusted (trim or fill).
    #[serde(rename = "duracion_ajustada", alias = "duration_adjusted")]
    pub duration_adjusted: bool,
}

/// An assembly segment: shot, interval on the assembly clock, approved
/// source with its hash and, if any, the normalization applied when substituting it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    /// Identifier of the shot (S01, S09…).
    pub shot: String,
    /// First frame of the segment on the assembly clock.
    pub start: u32,
    /// Last frame of the segment, exclusive.
    pub end: u32,
    /// Frames of the segment (`end - start`).
    pub frames: u32,
    /// Approved source occupying the segment.
    pub source: SourceRef,
    /// Counted measures of the source when registered.
    pub measured: StoredSourceMeasure,
    /// Registered normalization when substituting, if needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationRecord>,
}

/// A sidecar track mark: assembly frame and its exact onset sample
/// (`sound` policy, SAI-015).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundMark {
    /// Assembly frame of the mark.
    pub frame: u32,
    /// Onset sample per channel.
    pub sample: u64,
}

/// Reference to the assembly's sidecar WAV track. Never muxed inside
/// the MP4 (`sound` precedent): copied as sibling and its onsets verified
/// sample by sample.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundRef {
    /// Path of the track as declared when registering it.
    pub path: String,
    /// Only the sound file name.
    pub file_name: String,
    /// Blake3 hash of the track content.
    pub blake3: String,
    /// Samples per second.
    pub sample_rate: u32,
    /// Channels.
    pub channels: u16,
    /// Samples per channel of the full track.
    pub samples_per_channel: u64,
    /// Assembly frames the track covers.
    pub total_frames: u32,
    /// Marks with their exact onset, in frame order.
    pub marks: Vec<SoundMark>,
}

/// Link to the previous manifest version: path, file hash and version.
/// Reverting returns to that content without touching it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousManifest {
    /// Path of the previous manifest as declared.
    pub path: String,
    /// Blake3 hash of the previous manifest file.
    pub blake3: String,
    /// Version of the previous manifest.
    pub version: u32,
}

/// Versioned assembly manifest. Each substitution or reversion writes
/// a new version; none is rewritten.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MontageManifest {
    /// Identifier of the manifest schema.
    pub schema: String,
    /// Version of the format (1).
    pub version: u32,
    /// Declared identifier of the assembly (e.g. `paso-40s`).
    pub id: String,
    /// Content revision: hash of the canonical content (rate, geometry,
    /// segments with source and sound). Changes with each substitution; on
    /// load it is recomputed and must match.
    pub revision: String,
    /// Numerator of the assembly rate.
    pub fps_num: u32,
    /// Denominator of the assembly rate.
    pub fps_den: u32,
    /// Width of the assembly in pixels.
    pub width: u32,
    /// Height of the assembly in pixels.
    pub height: u32,
    /// Total frames of the assembly.
    pub total_frames: u32,
    /// Segments in output order, contiguous from 0.
    pub segments: Vec<Segment>,
    /// Sidecar sound track, if the assembly has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundRef>,
    /// Immediate previous version, if this one comes from substituting or
    /// reverting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<PreviousManifest>,
}

/// canonical hash of the assembly content (no version nor link to the
/// previous: reverting to an already-seen content gives it the same
/// revision it had then).
fn content_revision(m: &MontageManifest) -> String {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:montaje-revision:v1\0");
    let mut push = |s: &str| {
        h.update(s.as_bytes());
        h.update(b"\0");
    };
    push(&m.id);
    push(&m.fps_num.to_string());
    push(&m.fps_den.to_string());
    push(&m.width.to_string());
    push(&m.height.to_string());
    push(&m.total_frames.to_string());
    for seg in &m.segments {
        push(&seg.shot);
        push(&seg.start.to_string());
        push(&seg.end.to_string());
        push(seg.source.identity.as_str());
        push(seg.source.blake3.as_str());
        push(&seg.measured.frames_counted.to_string());
        push(&seg.measured.codec_name);
        if let Some(n) = &seg.normalization {
            push(&n.declared_by);
            push(&n.reason);
            push(&n.frames_before.to_string());
            push(&n.frames_after.to_string());
        }
    }
    if let Some(sound) = &m.sound {
        push(sound.blake3.as_str());
        for mark in &sound.marks {
            push(&mark.frame.to_string());
            push(&mark.sample.to_string());
        }
    }
    h.finalize().to_hex().to_string()
}

fn valid_montage_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

impl MontageManifest {
    /// Recomputes the content revision and stores it; called by whoever
    /// builds and whoever substitutes/reverts before writing.
    fn refresh_revision(&mut self) {
        self.revision = content_revision(self);
    }

    /// Validates the contract: schema, usable rate and geometry, segments
    /// contiguous from 0 with coherent intervals, unique shots, sound with
    /// marks inside the assembly and intact content revision.
    pub fn validate(&self) -> Result<(), AssemblyError> {
        let bad = |msg: &str| AssemblyError::new(INVALID_MANIFEST, msg.to_string());
        if self.schema != SCHEMA {
            return Err(bad(&format!(
                "The manifest declares schema {:?}, not {SCHEMA:?}",
                self.schema
            )));
        }
        if self.version == 0 {
            return Err(bad("The assembly manifest version starts at 1"));
        }
        if !valid_montage_id(&self.id) {
            return Err(bad("Incorrect assembly identifier"));
        }
        if self.fps_num == 0 || self.fps_den == 0 || self.width == 0 || self.height == 0 {
            return Err(bad("The assembly rate or geometry are not usable"));
        }
        if self.segments.is_empty() {
            return Err(bad("The assembly declares no segments"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = 0u32;
        for seg in &self.segments {
            if seg.shot.trim().is_empty() || !seen.insert(seg.shot.clone()) {
                return Err(bad(&format!(
                    "Repeated shot or shot with no identifier: {:?}",
                    seg.shot
                )));
            }
            if seg.start != cursor || seg.end <= seg.start || seg.frames != seg.end - seg.start {
                return Err(bad(&format!(
                    "Segment {} is not contiguous: [{}, {}) with {} frames; it was expected to start at {}",
                    seg.shot, seg.start, seg.end, seg.frames, cursor
                )));
            }
            if seg.source.identity.trim().is_empty() || seg.source.blake3.is_empty() {
                return Err(bad(&format!(
                    "The source of segment {} lacks identity or hash",
                    seg.shot
                )));
            }
            cursor = seg.end;
        }
        if cursor != self.total_frames {
            return Err(bad(&format!(
                "The segments sum {cursor} frames and the manifest declares {}",
                self.total_frames
            )));
        }
        if let Some(sound) = &self.sound {
            if sound.total_frames != self.total_frames {
                return Err(bad("The sound track does not cover the assembly total"));
            }
            for mark in &sound.marks {
                if mark.frame >= self.total_frames {
                    return Err(bad("A sound mark falls outside the assembly"));
                }
            }
        }
        if content_revision(self) != self.revision {
            return Err(bad(
                "The content revision does not match: the manifest changed after sealing",
            ));
        }
        Ok(())
    }

    /// The segment of a shot, if it exists.
    pub fn segment(&self, shot: &str) -> Option<&Segment> {
        self.segments.iter().find(|s| s.shot == shot)
    }
}

/// Reads the header of a PCM WAV like the one `sound` writes: rate,
/// channels, bits and `data` block size. Without executing anything:
/// read-only over the declared file.
struct WavInfo {
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    data_offset: usize,
    data_bytes: usize,
}

fn read_wav_info(path: &Path) -> Result<WavInfo, AssemblyError> {
    let bad = |m: &str| AssemblyError::new(INVALID_SOUND, m.to_string());
    let bytes = fs::read(path).map_err(|e| {
        AssemblyError::new(
            INVALID_SOUND,
            format!("Cannot read the track {}: {e}", path.display()),
        )
    })?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("The track is not a readable RIFF WAV"));
    }
    let u16le = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32le =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let info = WavInfo {
        sample_rate: u32le(24),
        channels: u16le(22),
        bits_per_sample: u16le(34),
        data_offset: 0,
        data_bytes: 0,
    };
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32le(at + 4) as usize;
        if id == b"data" {
            return Ok(WavInfo {
                sample_rate: info.sample_rate,
                channels: info.channels,
                bits_per_sample: info.bits_per_sample,
                data_offset: at + 8,
                data_bytes: size.min(bytes.len() - (at + 8)),
            });
        }
        at += 8 + size + (size % 2);
    }
    Err(bad("The track declares no data block"))
}

/// Registers an assembly's sidecar track: hash, read header and exact
/// mark onsets with `sound`'s policy (`round_half_even` at 48 kHz). The
/// track is only read.
pub fn sound_ref(
    path: &Path,
    fps_num: u32,
    fps_den: u32,
    total_frames: u32,
    marks: &[u32],
) -> Result<SoundRef, AssemblyError> {
    if !path.is_file() {
        return Err(AssemblyError::new(
            INVALID_SOUND,
            format!("The track {} is not a file", path.display()),
        ));
    }
    let info = read_wav_info(path)?;
    if info.sample_rate != sound::SAMPLE_RATE
        || info.channels != sound::CHANNELS
        || info.bits_per_sample != sound::BITS_PER_SAMPLE
    {
        return Err(AssemblyError::new(
            INVALID_SOUND,
            format!(
                "The track is {} Hz/{} channels/{} bits; the assembly uses the sound format ({} Hz, {} channels, {} bits)",
                info.sample_rate,
                info.channels,
                info.bits_per_sample,
                sound::SAMPLE_RATE,
                sound::CHANNELS,
                sound::BITS_PER_SAMPLE
            ),
        ));
    }
    let resolved = sound::resolve_marks(marks, total_frames)
        .map_err(|e| AssemblyError::new(e.code, e.message))?;
    let rate = FrameRate {
        numerator: fps_num.max(1),
        denominator: fps_den.max(1),
    };
    let (blake3, _) = hash_file(path)?;
    Ok(SoundRef {
        path: path.display().to_string(),
        file_name: file_name(path),
        blake3,
        sample_rate: info.sample_rate,
        channels: info.channels,
        samples_per_channel: (info.data_bytes / 2 / usize::from(info.channels.max(1))) as u64,
        total_frames,
        marks: resolved
            .iter()
            .map(|&frame| SoundMark {
                frame,
                sample: sound::sample_at_frame(rate, u64::from(frame)),
            })
            .collect(),
    })
}

/// Builds the initial manifest: intervals come from the counted frames
/// of each measured source, in the given order, and each source must
/// already share the assembly rate and geometry (normalization only
/// enters when substituting, with registered decision; see `substitute`).
/// registrada; ver `substitute`).
pub fn build_manifest(
    id: impl Into<String>,
    fps_num: u32,
    fps_den: u32,
    width: u32,
    height: u32,
    specs: Vec<(String, MeasuredSource)>,
    sound: Option<SoundRef>,
) -> Result<MontageManifest, AssemblyError> {
    let id = id.into();
    if !valid_montage_id(&id) {
        return Err(invalid("Incorrect assembly identifier"));
    }
    if fps_num == 0 || fps_den == 0 || width == 0 || height == 0 {
        return Err(invalid("The assembly rate or geometry are not usable"));
    }
    if specs.is_empty() {
        return Err(invalid(
            "The initial assembly requires at least one segment",
        ));
    }
    let mut segments = Vec::with_capacity(specs.len());
    let mut cursor = 0u32;
    for (shot, measured) in specs {
        if measured.measured.fps_num != fps_num || measured.measured.fps_den != fps_den {
            return Err(invalid(format!(
                "The source of {shot} measures {}/{} fps and the assembly is {fps_num}/{fps_den} fps: assembling an incompatible source requires substituting with a normalization decision",
                measured.measured.fps_num, measured.measured.fps_den
            )));
        }
        if measured.measured.width != width || measured.measured.height != height {
            return Err(invalid(format!(
                "The source of {shot} measures {}x{} and the assembly is {width}x{height}",
                measured.measured.width, measured.measured.height
            )));
        }
        if measured.measured.frames_counted == 0 {
            return Err(invalid(format!(
                "The source of {shot} has no counted frames"
            )));
        }
        let frames = measured.measured.frames_counted;
        segments.push(Segment {
            shot,
            start: cursor,
            end: cursor + frames,
            frames,
            source: measured.source,
            measured: measured.measured,
            normalization: None,
        });
        cursor += frames;
    }
    let mut manifest = MontageManifest {
        schema: SCHEMA.to_string(),
        version: VERSION,
        id,
        revision: String::new(),
        fps_num,
        fps_den,
        width,
        height,
        total_frames: cursor,
        segments,
        sound,
        previous_manifest: None,
    };
    manifest.refresh_revision();
    manifest.validate()?;
    Ok(manifest)
}

/// Publishes a manifest never overwriting an existing destination and
/// leaving no partial if writing fails (SAI-040, via `crate::publish`).
/// (SAI-040, via `crate::publish`). Returns the Blake3 hash of the
/// published file.
pub fn write_manifest(manifest: &MontageManifest, path: &Path) -> Result<String, AssemblyError> {
    manifest.validate()?;
    let text = serde_json::to_string_pretty(manifest).expect("serializable manifest");
    let mut contenido = text.into_bytes();
    contenido.push(b'\n');
    crate::publish::publish_bytes(path, &contenido).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            AssemblyError::new(
                DESTINATION_EXISTS,
                format!(
                    "The manifest {} already exists and is not touched",
                    path.display()
                ),
            )
        } else {
            io_err(format!("Writing {}: {e}", path.display()))
        }
    })?;
    Ok(hash_file(path)?.0)
}

/// Reads and validates a published manifest, including its
/// content revision.
pub fn load_manifest(path: &Path) -> Result<MontageManifest, AssemblyError> {
    let raw = fs::read(path).map_err(|e| {
        AssemblyError::new(
            INVALID_MANIFEST,
            format!("Cannot read the manifest {}: {e}", path.display()),
        )
    })?;
    let manifest: MontageManifest = serde_json::from_slice(&raw).map_err(|e| {
        AssemblyError::new(
            INVALID_MANIFEST,
            format!(
                "The manifest {} does not meet the contract: {e}",
                path.display()
            ),
        )
    })?;
    manifest.validate()?;
    Ok(manifest)
}

/// A concrete incompatibility of a candidate source against the assembly,
/// named with both values.
#[derive(Clone, Debug, Serialize)]
pub struct Incompatibility {
    /// Kind: `fps`, `geometria` or `duracion` (published v1 values).
    pub kind: &'static str,
    /// Readable detail: what is incompatible and what it clashes with.
    pub detail: String,
}

/// Compares a measured source against a segment's slot: rate (rational),
/// geometry and duration in frames. The codec is not a substitution
/// incompatibility (it moves no cuts): at most it decides reuse/re-encode
/// when exporting.
fn incompatibilities(
    manifest: &MontageManifest,
    seg: &Segment,
    measured: &StoredSourceMeasure,
) -> Vec<Incompatibility> {
    let mut out = Vec::new();
    let fps_differs = i128::from(measured.fps_num) * i128::from(manifest.fps_den)
        != i128::from(manifest.fps_num) * i128::from(measured.fps_den.max(1));
    if fps_differs {
        out.push(Incompatibility {
            kind: "fps",
            detail: format!(
                "rate: the source measures {}/{} fps and the assembly is {}/{} fps",
                measured.fps_num, measured.fps_den, manifest.fps_num, manifest.fps_den
            ),
        });
    }
    if measured.width != manifest.width || measured.height != manifest.height {
        out.push(Incompatibility {
            kind: "geometria",
            detail: format!(
                "geometry: the source measures {}x{} and the assembly is {}x{}",
                measured.width, measured.height, manifest.width, manifest.height
            ),
        });
    }
    if measured.frames_counted != seg.frames {
        out.push(Incompatibility {
            kind: "duracion",
            detail: format!(
                "duration: the source has {} frames and {}'s slot has {}",
                measured.frames_counted, seg.shot, seg.frames
            ),
        });
    }
    out
}

/// Frames remaining after resampling the rate (rounding to nearest
/// integer, exact integer arithmetic).
fn frames_after_resample(
    frames: u32,
    src_num: u32,
    src_den: u32,
    dst_num: u32,
    dst_den: u32,
) -> u32 {
    let num = i128::from(frames) * i128::from(dst_num) * i128::from(src_den.max(1));
    let den = i128::from(dst_den.max(1)) * i128::from(src_num.max(1));
    let rounded = (2 * num + den) / (2 * den);
    u32::try_from(rounded.max(0)).unwrap_or(u32::MAX)
}

/// Decision flags required by the incompatibilities: resampling if the
/// rate differs; duration adjustment if, after resampling, the count is
/// not the slot's (a 30 fps source with 90 frames becomes exactly 72
/// only with resampling).
fn required_flags(
    manifest: &MontageManifest,
    seg: &Segment,
    measured: &StoredSourceMeasure,
) -> (bool, bool, bool, u32) {
    let fps_needed = incompatibilities(manifest, seg, measured)
        .iter()
        .any(|i| i.kind == "fps");
    let geo_needed = measured.width != manifest.width || measured.height != manifest.height;
    let after = if fps_needed {
        frames_after_resample(
            measured.frames_counted,
            measured.fps_num,
            measured.fps_den,
            manifest.fps_num,
            manifest.fps_den,
        )
    } else {
        measured.frames_counted
    };
    (fps_needed, geo_needed, after != seg.frames, after)
}

/// Report of a substitution: previous and new version, outgoing and
/// incoming sources, incompatibilities found and applied decision if any.
/// aplicada si la hubo.
#[derive(Clone, Debug, Serialize)]
pub struct SubstituteReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Substituted shot.
    pub shot: String,
    /// Version of the previous manifest.
    pub previous_version: u32,
    /// Version of the new manifest.
    pub new_version: u32,
    /// Path of the previous manifest.
    pub previous_manifest: String,
    /// Hash of the previous manifest file.
    pub previous_manifest_blake3: String,
    /// Path of the new published manifest.
    pub new_manifest: String,
    /// Hash of the new manifest file.
    pub new_manifest_blake3: String,
    /// Source that left the slot.
    pub previous_source: SourceRef,
    /// Source that entered the slot.
    pub new_source: SourceRef,
    /// Declared incompatibilities of the incoming one, if any.
    pub incompatibilities: Vec<Incompatibility>,
    /// Registered normalization, if needed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationRecord>,
}

/// Substitutes `shot` with an approved source and publishes a new
/// manifest version (the previous stays intact and linked). With no
/// incompatibilities, the source enters as is. With incompatibilities, it
/// requires a normalization decision covering them all: without it —or
/// incomplete— it rejects naming each clash and the missing flag. Sources
/// are never written.
pub fn substitute(
    manifest_path: &Path,
    shot: &str,
    candidate: &ApprovedSource,
    decision: Option<&NormalizationDecision>,
    new_manifest_path: &Path,
) -> Result<SubstituteReport, AssemblyError> {
    let current = load_manifest(manifest_path)?;
    let Some(seg) = current.segment(shot) else {
        return Err(AssemblyError::new(
            SHOT_NOT_FOUND,
            format!("The assembly {} has no shot {shot}", current.id),
        ));
    };
    let seg = seg.clone();
    let measured_full = measure_approved_source(candidate)?;
    let measured = &measured_full.measured;
    let found = incompatibilities(&current, &seg, measured);
    let (need_fps, need_geo, need_dur, after_resample) = required_flags(&current, &seg, measured);
    let mut normalization = None;
    if !found.is_empty() {
        let Some(decision) = decision else {
            let list = found
                .iter()
                .map(|i| i.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(AssemblyError::new(
                NORMALIZATION_REQUIRED,
                format!(
                    "The source for {shot} is incompatible and there is no normalization decision: {list}. Declare resample_rate, scale_crop_geometry and/or adjust_duration with their numbers before assembling it"
                ),
            ));
        };
        decision.validate()?;
        let mut missing: Vec<&str> = Vec::new();
        if need_fps && !decision.resample_rate {
            missing.push("resample_rate to the assembly rate");
        }
        if need_geo && !decision.scale_crop_geometry {
            missing.push("scale_crop_geometry to the assembly geometry");
        }
        if need_dur && !decision.adjust_duration {
            missing.push("adjust_duration to the shot's slot");
        }
        if !missing.is_empty() {
            return Err(AssemblyError::new(
                NORMALIZATION_REQUIRED,
                format!(
                    "The decision declared by {} does not cover: {} (incompatibilities: {})",
                    decision.declared_by,
                    missing.join(", "),
                    found
                        .iter()
                        .map(|i| i.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            ));
        }
        normalization = Some(NormalizationRecord {
            declared_by: decision.declared_by.clone(),
            reason: decision.reason.clone(),
            fps_before_num: measured.fps_num,
            fps_before_den: measured.fps_den,
            width_before: measured.width,
            height_before: measured.height,
            frames_before: measured.frames_counted,
            frames_after_resampling: after_resample,
            frames_after: seg.frames,
            resulting_shift: 0,
            rate_resampled: need_fps,
            geometry_normalized: need_geo,
            duration_adjusted: need_dur,
        });
    }
    let previous_blake3 = hash_file(manifest_path)?.0;
    let mut next = current.clone();
    next.version += 1;
    for slot in &mut next.segments {
        if slot.shot == shot {
            slot.source = measured_full.source.clone();
            slot.measured = measured_full.measured.clone();
            slot.normalization = normalization.clone();
        }
    }
    next.previous_manifest = Some(PreviousManifest {
        path: manifest_path.display().to_string(),
        blake3: previous_blake3.clone(),
        version: current.version,
    });
    next.refresh_revision();
    let new_blake3 = write_manifest(&next, new_manifest_path)?;
    Ok(SubstituteReport {
        schema: SCHEMA,
        shot: shot.to_string(),
        previous_version: current.version,
        new_version: next.version,
        previous_manifest: manifest_path.display().to_string(),
        previous_manifest_blake3: previous_blake3,
        new_manifest: new_manifest_path.display().to_string(),
        new_manifest_blake3: new_blake3,
        previous_source: seg.source,
        new_source: measured_full.source,
        incompatibilities: found,
        normalization,
    })
}

/// Report of a reversion: the restored version recovers the previous
/// manifest's sources (identity and hash).
#[derive(Clone, Debug, Serialize)]
pub struct RevertReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Version being abandoned.
    pub from_version: u32,
    /// New published version with the previous content.
    pub new_version: u32,
    /// Path of the reverted manifest (unmodified).
    pub restored_from: String,
    /// Hash of the manifest being restored from.
    pub restored_from_blake3: String,
    /// Path of the new published manifest.
    pub new_manifest: String,
    /// Hash of the new manifest file.
    pub new_manifest_blake3: String,
    /// Restored content revision: the one that version had.
    pub restored_revision: String,
}

/// Reverts the last substitution (or reversion): publishes a new version
/// whose content —segments, sources and sound— is the linked previous
/// manifest's, verifying its hash. Neither the previous manifest nor any
/// source is modified: re-exporting from the reverted version brings back
/// the sources' previous hashes because the originals were never touched.
/// previas de las fuentes porque los originales nunca se tocaron.
pub fn revert(
    manifest_path: &Path,
    new_manifest_path: &Path,
) -> Result<RevertReport, AssemblyError> {
    let current = load_manifest(manifest_path)?;
    let Some(prev) = &current.previous_manifest else {
        return Err(invalid(
            "This manifest links no previous version: nothing to revert",
        ));
    };
    let prev_path = PathBuf::from(&prev.path);
    let (prev_hash, _) = hash_file(&prev_path)?;
    if prev_hash != prev.blake3 {
        return Err(AssemblyError::new(
            HASH_MISMATCH,
            format!(
                "The previous manifest {} changed since it was linked; no reverting onto a different hash",
                prev.path
            ),
        ));
    }
    let previous = load_manifest(&prev_path)?;
    if previous.version != prev.version {
        return Err(AssemblyError::new(
            HASH_MISMATCH,
            "The previous manifest declares a different version than the linked one",
        ));
    }
    let current_hash = hash_file(manifest_path)?.0;
    let mut next = previous.clone();
    let restored_revision = next.revision.clone();
    next.version = current.version + 1;
    next.previous_manifest = Some(PreviousManifest {
        path: manifest_path.display().to_string(),
        blake3: current_hash,
        version: current.version,
    });
    next.refresh_revision();
    let new_blake3 = write_manifest(&next, new_manifest_path)?;
    Ok(RevertReport {
        schema: SCHEMA,
        from_version: current.version,
        new_version: next.version,
        restored_from: prev.path.clone(),
        restored_from_blake3: prev_hash,
        new_manifest: new_manifest_path.display().to_string(),
        new_manifest_blake3: new_blake3,
        restored_revision,
    })
}

/// A reviewed junction of the changed shot: frames adjacent on both sides
/// of the cut, compared with `received`'s method (48x27 gray hash and MAE
/// distance), with its declared threshold.
#[derive(Clone, Debug, Serialize)]
pub struct JunctionReport {
    /// Shot before the cut.
    pub from_shot: String,
    /// Shot after the cut.
    pub to_shot: String,
    /// Last frame of the previous shot in the export.
    pub before_frame: u32,
    /// First frame of the following shot in the export.
    pub after_frame: u32,
    /// MAE distance between both hashes (0..255).
    pub mae_adjacent: f64,
    /// Declared `received` threshold against which the MAE is read.
    pub divergence_threshold: f64,
    /// Whether both frames are identical (MAE 0): the cut introduces no new
    /// frame or there is a frozen duplication.
    pub identical_both_sides: bool,
    /// Review state: always `revisada` when in the report.
    pub state: &'static str,
    /// Mechanical reading of the value, with the threshold in sight.
    pub note: String,
}

/// Explicitly reviews `shot`'s junctions in an already exported MP4: the
/// incoming one (previous shot → this) and the outgoing one (this → next
/// shot). A shot at an end has a single junction. Frames are compared
/// with `received`'s method (48x27 hashes and `fingerprint_distance`), with
/// no new comparator; the cut between different shots shows by definition
/// a content jump, and what is refined is whether there is a new frame on
/// both sides and how far from the declared threshold.
pub fn review_junctions(
    exported: &Path,
    manifest: &MontageManifest,
    shot: &str,
) -> Result<Vec<JunctionReport>, AssemblyError> {
    let fingerprints = received::frame_fingerprints(exported).map_err(from_received)?;
    if fingerprints.len() as u32 != manifest.total_frames {
        return Err(invalid(format!(
            "The export {} has {} frames and the manifest declares {}; junctions are not reviewed over another count",
            exported.display(),
            fingerprints.len(),
            manifest.total_frames
        )));
    }
    let Some(idx) = manifest.segments.iter().position(|s| s.shot == shot) else {
        return Err(AssemblyError::new(
            SHOT_NOT_FOUND,
            format!("The assembly {} has no shot {shot}", manifest.id),
        ));
    };
    let mut out = Vec::new();
    let mut review = |from: &Segment, to: &Segment| {
        let before = to.start - 1;
        let mae = received::fingerprint_distance(
            &fingerprints[before as usize],
            &fingerprints[to.start as usize],
        );
        let identical = mae == 0.0;
        let note = if identical {
            format!(
                "Identical adjacent frames (MAE {mae:.4}): the cut introduces no new frame in {}→{}; check for a possible duplication",
                from.shot, to.shot
            )
        } else if mae >= received::DIVERGENCE_THRESHOLD {
            format!(
                "Content jump at the cut {}→{} (MAE {mae:.4} ≥ threshold {}): new frame on both sides, as befits a direct cut",
                from.shot,
                to.shot,
                received::DIVERGENCE_THRESHOLD
            )
        } else {
            format!(
                "Continuity under the threshold in {}→{} (MAE {mae:.4} < {}): adjacent frames look almost like an advance within the shot",
                from.shot,
                to.shot,
                received::DIVERGENCE_THRESHOLD
            )
        };
        out.push(JunctionReport {
            from_shot: from.shot.clone(),
            to_shot: to.shot.clone(),
            before_frame: before,
            after_frame: to.start,
            mae_adjacent: mae,
            divergence_threshold: received::DIVERGENCE_THRESHOLD,
            identical_both_sides: identical,
            state: "revisada",
            note,
        });
    };
    if idx > 0 {
        review(&manifest.segments[idx - 1], &manifest.segments[idx]);
    }
    if idx + 1 < manifest.segments.len() {
        review(&manifest.segments[idx], &manifest.segments[idx + 1]);
    }
    Ok(out)
}

/// Export disposition of a segment, with its reason.
#[derive(Clone, Debug, Serialize)]
pub struct SegmentExport {
    /// Shot of the segment.
    pub shot: String,
    /// First frame on the assembly clock.
    pub start: u32,
    /// Exclusive end.
    pub end: u32,
    /// Frames of the slot.
    pub frames: u32,
    /// Identity of the assembled source.
    pub source_identity: String,
    /// Hash of the assembled source.
    pub source_blake3: String,
    /// `reutilizado` (stream copy) or `recodificado` (published v1 values).
    pub disposition: &'static str,
    /// Why: compatibility or applied normalization.
    pub motive: String,
    /// Registered normalization, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalization: Option<NormalizationRecord>,
}

/// Exported and verified sidecar sound.
#[derive(Clone, Debug, Serialize)]
pub struct SoundExport {
    /// Origin track as declared by the manifest.
    pub source: String,
    /// Sibling published next to the export.
    pub copied_to: String,
    /// Hash of the track (origin and copy match).
    pub blake3: String,
    /// Samples per channel of the track.
    pub samples_per_channel: u64,
    /// Marks whose exact onset was verified in the copy.
    pub marks_verified: usize,
    /// Total marks of the manifest.
    pub marks_total: usize,
    /// Whether every onset fell on its declared sample.
    pub synchronized: bool,
}

/// Export report: destination, real count, per-segment disposition,
/// junctions of the changed shot if the manifest links a previous version,
/// and verified sound if any.
#[derive(Clone, Debug, Serialize)]
pub struct ExportReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Path of the exported manifest, as declared.
    pub manifest: String,
    /// Hash of the manifest file.
    pub manifest_blake3: String,
    /// Published MP4 destination.
    pub destination: String,
    /// Hash of the published MP4.
    pub destination_blake3: String,
    /// Frames counted by decoding the export.
    pub frames_counted: u32,
    /// Frames declared by the manifest.
    pub total_frames: u32,
    /// Disposition per segment, in order.
    pub segments: Vec<SegmentExport>,
    /// Reviewed junctions of the changed shot, if any.
    pub junctions: Vec<JunctionReport>,
    /// Sidecar sound copied and verified, if the assembly has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundExport>,
    /// Published sidecar report `<destination>.montaje-export.json`.
    pub report_file: String,
}

/// Resolves a path declared in the manifest: as is if absolute; if
/// relative, first next to the manifest and then as is (with respect to
/// the work directory).
fn resolve_declared(manifest_path: &Path, declared: &str) -> PathBuf {
    let path = PathBuf::from(declared);
    if path.is_absolute() {
        return path;
    }
    if let Some(dir) = manifest_path.parent()
        && dir.join(&path).exists()
    {
        return dir.join(path);
    }
    path
}

/// Runs FFmpeg (args without the program) and converts an error close
/// into the module code, with the stderr tail in sight.
fn run_ffmpeg(args: &[std::ffi::OsString], context: &str) -> Result<(), AssemblyError> {
    let out = Command::new("ffmpeg")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| {
            AssemblyError::new(
                DECODER_UNAVAILABLE,
                format!("Cannot launch the external encoder: {e}"),
            )
        })?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = err.lines().rev().take(3).collect();
    Err(AssemblyError::new(
        ENCODER_FAILED,
        format!(
            "{context}: {}",
            tail.iter().rev().cloned().collect::<Vec<_>>().join(" | ")
        ),
    ))
}

/// Sound sibling of an export: `montaje.mp4` → `montaje.sound.wav` (same
/// precedent as the guide, SAI-015).
fn sound_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.sound.wav")),
        None => dest.with_extension("sound.wav"),
    }
}

/// Sidecar report of an export: `<destination>.montaje-export.json`.
fn report_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.montaje-export.json")),
        None => dest.with_extension("montaje-export.json"),
    }
}

/// Copies the sidecar track to its new sibling (source read, `create_new`
/// at the destination) and verifies in the COPY that each mark starts
/// exactly at its sample: non-null value at the onset and null just
/// before. The origin track is not touched.
fn copy_and_verify_sound(
    manifest: &MontageManifest,
    manifest_path: &Path,
    dest: &Path,
) -> Result<Option<SoundExport>, AssemblyError> {
    let Some(sound) = &manifest.sound else {
        return Ok(None);
    };
    let source = resolve_declared(manifest_path, &sound.path);
    let copied_to = sound_path_for(dest);
    let cleanup = |e: AssemblyError| {
        let _ = fs::remove_file(&copied_to);
        e
    };
    let bytes = fs::read(&source).map_err(|e| {
        cleanup(AssemblyError::new(
            INVALID_SOUND,
            format!("Cannot read the track {}: {e}", source.display()),
        ))
    })?;
    if blake3::hash(&bytes).to_hex().to_string() != sound.blake3 {
        return Err(cleanup(AssemblyError::new(
            HASH_MISMATCH,
            "The sidecar track no longer matches its manifest hash",
        )));
    }
    // Publication with no partials (SAI-040): if the destination already exists
    // it is rejected untouched —before, error cleanup deleted it—.
    crate::publish::publish_bytes(&copied_to, &bytes).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            AssemblyError::new(
                DESTINATION_EXISTS,
                format!(
                    "The destination {} already exists and is not touched",
                    copied_to.display()
                ),
            )
        } else {
            io_err(format!("Writing {}: {e}", copied_to.display()))
        }
    })?;
    let info = read_wav_info(&copied_to).map_err(cleanup)?;
    let copied = fs::read(&copied_to).map_err(|e| {
        cleanup(io_err(format!(
            "Re-reading the copy {} to verify it: {e}",
            copied_to.display()
        )))
    })?;
    let frame_bytes = usize::from(sound.channels.max(1)) * 2;
    let sample_at = |sample: u64| -> Option<i16> {
        let at = info.data_offset + (sample as usize) * frame_bytes;
        copied
            .get(at..at + 2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
    };
    let mut verified = 0usize;
    for mark in &sound.marks {
        let onset_ok = sample_at(mark.sample).is_some_and(|v| v != 0)
            && (mark.sample == 0 || sample_at(mark.sample - 1) == Some(0));
        if onset_ok {
            verified += 1;
        }
    }
    let synchronized = verified == sound.marks.len();
    if !synchronized {
        return Err(cleanup(AssemblyError::new(
            INVALID_SOUND,
            format!(
                "The track copy does not keep synchrony: {verified}/{} onsets at their exact sample",
                sound.marks.len()
            ),
        )));
    }
    Ok(Some(SoundExport {
        source: sound.path.clone(),
        copied_to: copied_to.display().to_string(),
        blake3: sound.blake3.clone(),
        samples_per_channel: sound.samples_per_channel,
        marks_verified: verified,
        marks_total: sound.marks.len(),
        synchronized,
    }))
}

/// Exports the assembly to a new MP4 with FFmpeg, never overwriting the
/// destination. Per segment: stream copy if the source is already
/// compatible (rate, geometry, duration and H.264 codec); re-encoded if
/// there is registered normalization or the codec is not copyable — the
/// reason stays in the report. The result is verified by counting decoded
/// frames before publishing, and the sidecar report is published without
/// overwriting. No source is opened for writing: temporaries live next to
/// the destination and are always removed.
/// destino y se retiran siempre.
pub fn export_montage(
    manifest: &MontageManifest,
    manifest_path: &Path,
    dest: &Path,
) -> Result<ExportReport, AssemblyError> {
    manifest.validate()?;
    if dest.exists() {
        return Err(AssemblyError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination {} already exists and is not touched",
                dest.display()
            ),
        ));
    }
    let report_path = report_path_for(dest);
    if report_path.exists() {
        return Err(AssemblyError::new(
            DESTINATION_EXISTS,
            format!(
                "The report {} already exists and is not touched",
                report_path.display()
            ),
        ));
    }
    if manifest.sound.is_some() && sound_path_for(dest).exists() {
        return Err(AssemblyError::new(
            DESTINATION_EXISTS,
            format!(
                "The sound destination {} already exists and is not touched",
                sound_path_for(dest).display()
            ),
        ));
    }
    // Verify each source against its hash before encoding anything.
    let mut resolved: Vec<PathBuf> = Vec::with_capacity(manifest.segments.len());
    for seg in &manifest.segments {
        let path = resolve_declared(manifest_path, &seg.source.path);
        let (hash, _) = hash_file(&path)?;
        if hash != seg.source.blake3 {
            return Err(AssemblyError::new(
                HASH_MISMATCH,
                format!(
                    "The source of {} ({}) no longer matches the manifest hash",
                    seg.shot, seg.source.file_name
                ),
            ));
        }
        resolved.push(path);
    }
    let dest_dir = dest
        .parent()
        .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    let mut tmp_dir: Option<PathBuf> = None;
    for i in 0..1000u32 {
        let candidate = dest_dir.join(format!(".assembly-tmp-{}-{i}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => {
                tmp_dir = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io_err(format!(
                    "Creating the temporary next to {}: {e}",
                    dest.display()
                )));
            }
        }
    }
    let Some(tmp_dir) = tmp_dir else {
        return Err(io_err(
            "No free temporary name remains next to the destination",
        ));
    };
    let outcome = export_inner(manifest, manifest_path, dest, &resolved, &tmp_dir);
    let _ = fs::remove_dir_all(&tmp_dir);
    outcome
}

fn rate_arg(num: u32, den: u32) -> String {
    format!("{num}/{}", den.max(1))
}

fn export_inner(
    manifest: &MontageManifest,
    manifest_path: &Path,
    dest: &Path,
    resolved: &[PathBuf],
    tmp_dir: &Path,
) -> Result<ExportReport, AssemblyError> {
    let mut seg_exports = Vec::with_capacity(manifest.segments.len());
    let mut list_lines: Vec<String> = Vec::with_capacity(manifest.segments.len());
    for (i, seg) in manifest.segments.iter().enumerate() {
        let found = incompatibilities(manifest, seg, &seg.measured);
        if seg.normalization.is_none() && !found.is_empty() {
            return Err(AssemblyError::new(
                NORMALIZATION_REQUIRED,
                format!(
                    "Segment {} breaches the assembly with no registered normalization decision: {}",
                    seg.shot,
                    found
                        .iter()
                        .map(|x| x.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            ));
        }
        let codec_ok = seg.measured.codec_name == "h264";
        let needs_temp = seg.normalization.is_some() || !codec_ok;
        let (disposition, motive) = if !needs_temp {
            (
                "reutilizado",
                format!(
                    "Stream copied without re-encoding: {} {}x{} at {}/{} fps with {} frames, compatible with the slot",
                    seg.measured.codec_name,
                    seg.measured.width,
                    seg.measured.height,
                    seg.measured.fps_num,
                    seg.measured.fps_den,
                    seg.measured.frames_counted
                ),
            )
        } else if let Some(n) = &seg.normalization {
            let mut parts: Vec<String> = Vec::new();
            if n.rate_resampled {
                parts.push(format!(
                    "rate resampling {}/{}→{}/{}",
                    n.fps_before_num, n.fps_before_den, manifest.fps_num, manifest.fps_den
                ));
            }
            if n.geometry_normalized {
                parts.push(format!(
                    "centered scale and crop {}x{}→{}x{}",
                    n.width_before, n.height_before, manifest.width, manifest.height
                ));
            }
            if n.duration_adjusted {
                parts.push(format!(
                    "duration adjustment {}→{} frames (trim or fill cloning the last)",
                    n.frames_before, n.frames_after
                ));
            }
            (
                "recodificado",
                format!(
                    "Normalization applied per {}'s decision ({}): {}",
                    n.declared_by,
                    n.reason,
                    parts.join(", ")
                ),
            )
        } else {
            (
                "recodificado",
                format!(
                    "Codec {} not copyable to the assembly's H.264 MP4; re-encoded without changing rate, geometry or duration",
                    seg.measured.codec_name
                ),
            )
        };
        let input_path = if needs_temp {
            let tmp_file = tmp_dir.join(format!("seg{i:02}.mp4"));
            normalize_segment(manifest, seg, &resolved[i], &tmp_file)?;
            let counted = received::frame_fingerprints(&tmp_file)
                .map_err(from_received)?
                .len() as u32;
            if counted != seg.frames {
                return Err(AssemblyError::new(
                    ENCODER_FAILED,
                    format!(
                        "The normalized segment {} has {counted} frames and the slot requires {}",
                        seg.shot, seg.frames
                    ),
                ));
            }
            tmp_file
        } else {
            resolved[i].clone()
        };
        let absolute = fs::canonicalize(&input_path).map_err(|e| {
            io_err(format!(
                "Resolving {} for concatenation: {e}",
                input_path.display()
            ))
        })?;
        list_lines.push(format!(
            "file '{}'",
            absolute.display().to_string().replace('\'', "'\\''")
        ));
        seg_exports.push(SegmentExport {
            shot: seg.shot.clone(),
            start: seg.start,
            end: seg.end,
            frames: seg.frames,
            source_identity: seg.source.identity.clone(),
            source_blake3: seg.source.blake3.clone(),
            disposition,
            motive,
            normalization: seg.normalization.clone(),
        });
    }
    let list_path = tmp_dir.join("concat.txt");
    fs::write(&list_path, format!("{}\n", list_lines.join("\n")))
        .map_err(|e| io_err(format!("Writing the concatenation list: {e}")))?;
    let tmp_final = tmp_dir.join("final.mp4");
    run_ffmpeg(
        &[
            "-y".into(),
            "-v".into(),
            "error".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list_path.as_os_str().into(),
            "-c".into(),
            "copy".into(),
            tmp_final.as_os_str().into(),
        ],
        "Concatenating the export by stream copy",
    )?;
    let counted = received::frame_fingerprints(&tmp_final)
        .map_err(from_received)?
        .len() as u32;
    if counted != manifest.total_frames {
        return Err(AssemblyError::new(
            ENCODER_FAILED,
            format!(
                "The temporary export has {counted} frames and the manifest declares {}",
                manifest.total_frames
            ),
        ));
    }
    // Sound before publishing the video: if the copy loses synchrony, no new
    // destination is left half-done.
    let sound_export = copy_and_verify_sound(manifest, manifest_path, dest)?;
    let dest_hash = hash_file(&tmp_final)?.0;
    match fs::hard_link(&tmp_final, dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if let Some(s) = &sound_export {
                let _ = fs::remove_file(&s.copied_to);
            }
            return Err(AssemblyError::new(
                DESTINATION_EXISTS,
                format!(
                    "The destination {} already exists and is not touched",
                    dest.display()
                ),
            ));
        }
        Err(e) => {
            if let Some(s) = &sound_export {
                let _ = fs::remove_file(&s.copied_to);
            }
            return Err(io_err(format!("Publishing {}: {e}", dest.display())));
        }
    }
    // Junctions of the changed shot against the previous version.
    let mut junctions = Vec::new();
    if let Some(prev) = &manifest.previous_manifest {
        let prev_path = resolve_declared(manifest_path, &prev.path);
        if let Ok(previous) = load_manifest(&prev_path)
            && previous.id == manifest.id
        {
            for seg in &manifest.segments {
                let before = previous.segment(&seg.shot);
                if before.is_some_and(|b| b.source.blake3 != seg.source.blake3) {
                    junctions = review_junctions(dest, manifest, &seg.shot)?;
                    break;
                }
            }
        }
    }
    let manifest_blake3 = hash_file(manifest_path)?.0;
    let report = ExportReport {
        schema: EXPORT_SCHEMA,
        manifest: manifest_path.display().to_string(),
        manifest_blake3,
        destination: dest.display().to_string(),
        destination_blake3: dest_hash,
        frames_counted: counted,
        total_frames: manifest.total_frames,
        segments: seg_exports,
        junctions,
        sound: sound_export,
        report_file: report_path_for(dest).display().to_string(),
    };
    let report_path = report_path_for(dest);
    let text = serde_json::to_string_pretty(&report).expect("serializable report");
    let mut contenido = text.into_bytes();
    contenido.push(b'\n');
    // With no partials (SAI-040): the report is published complete or does not
    // appear; if it fails, the already published video and sound are removed
    // so as not to announce a half-done result.
    if let Err(e) = crate::publish::publish_bytes(&report_path, &contenido) {
        let _ = fs::remove_file(dest);
        let _ = fs::remove_file(sound_path_for(dest));
        return Err(if e.kind() == std::io::ErrorKind::AlreadyExists {
            AssemblyError::new(
                DESTINATION_EXISTS,
                format!(
                    "The report {} already exists and is not touched",
                    report_path.display()
                ),
            )
        } else {
            io_err(format!("Writing {}: {e}", report_path.display()))
        });
    }
    Ok(report)
}

/// Encodes a normalized segment to the assembly parameters (the same ones
/// compatible sources are generated with, so copy concatenation
/// is homogeneous.
fn normalize_segment(
    manifest: &MontageManifest,
    seg: &Segment,
    source: &Path,
    out_file: &Path,
) -> Result<(), AssemblyError> {
    let mut filters: Vec<String> = Vec::new();
    if let Some(n) = &seg.normalization {
        if n.rate_resampled {
            filters.push(format!(
                "fps={}",
                rate_arg(manifest.fps_num, manifest.fps_den)
            ));
        }
        if n.geometry_normalized {
            filters.push(format!(
                "scale={}:{}:force_original_aspect_ratio=increase,crop={}:{}",
                manifest.width, manifest.height, manifest.width, manifest.height
            ));
        }
        if n.duration_adjusted && n.frames_after_resampling < seg.frames {
            filters.push("tpad=stop_mode=clone:stop=-1".to_string());
        }
    }
    let mut args: Vec<std::ffi::OsString> = vec![
        "-y".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        source.as_os_str().into(),
    ];
    if !filters.is_empty() {
        args.push("-vf".into());
        args.push(filters.join(",").into());
    }
    args.extend([
        "-frames:v".into(),
        seg.frames.to_string().into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "fast".into(),
        "-crf".into(),
        "18".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-r".into(),
        rate_arg(manifest.fps_num, manifest.fps_den).into(),
        out_file.as_os_str().into(),
    ]);
    run_ffmpeg(&args, &format!("Normalizing {}", seg.shot))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::FrameRate;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai035-assembly-{name}-{}-{n}", std::process::id()));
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

    fn hash_of(path: &Path) -> String {
        hash_file(path).unwrap().0
    }

    /// Synthetic segment with moving pattern (`testsrc2` with hue rotation):
    /// distinct adjacent frames and segments distinguishable by their hash.
    /// Same encoding parameters as `normalize_segment`, so copy concatenation
    /// is homogeneous.
    fn gen_segment(
        dir: &Path,
        name: &str,
        frames: u32,
        fps: u32,
        width: u32,
        height: u32,
        hue: i32,
    ) -> PathBuf {
        let dest = dir.join(name);
        let duration = f64::from(frames) / f64::from(fps.max(1));
        let filter =
            format!("testsrc2=size={width}x{height}:rate={fps}:duration={duration:.3},hue=h={hue}");
        let fps = fps.to_string();
        run_ok(
            "ffmpeg",
            &[
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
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
                &fps,
                dest.to_str().unwrap(),
            ],
            "generate synthetic segment",
        );
        dest
    }

    /// El paso intervals (fixtures/paso/guion.json): 13 shots, 960 frames at
    /// 24 fps; S09 occupies [576, 648) with 72.
    const PASO: [(&str, u32); 13] = [
        ("S01", 72),
        ("S02", 72),
        ("S03", 48),
        ("S04", 96),
        ("S05", 72),
        ("S06", 72),
        ("S07", 48),
        ("S08", 96),
        ("S09", 72),
        ("S10", 72),
        ("S11", 96),
        ("S12", 72),
        ("S13", 72),
    ];

    struct Fixture {
        manifest_path: PathBuf,
        seg_paths: Vec<PathBuf>,
        sound_path: Option<PathBuf>,
    }

    /// Synthetic mockup of the assembly: one MP4 per shot (256x144), manifest
    /// v1 and, if requested, `sound` sidecar WAV with marks at the cuts.
    /// None of this touches `evidence/`.
    fn build_fixture(dir: &Path, id: &str, specs: &[(&str, u32)], with_sound: bool) -> Fixture {
        let mut seg_paths = Vec::new();
        let mut measured_specs = Vec::new();
        for (idx, (shot, frames)) in specs.iter().enumerate() {
            let hue = 15 * idx as i32 - 90;
            let path = gen_segment(dir, &format!("{shot}.mp4"), *frames, 24, 256, 144, hue);
            let candidate =
                ApprovedSource::guide_clip(&path, format!("synthetic-step-guide:{shot}")).unwrap();
            measured_specs.push((
                shot.to_string(),
                measure_approved_source(&candidate).unwrap(),
            ));
            seg_paths.push(path);
        }
        let total: u32 = specs.iter().map(|s| s.1).sum();
        let mut cut_marks = Vec::new();
        let mut cursor = 0u32;
        for (_, frames) in specs.iter().take(specs.len().saturating_sub(1)) {
            cursor += *frames;
            cut_marks.push(cursor);
        }
        let sound_path = if with_sound {
            let path = dir.join("paso.sound.wav");
            let mut file = fs::File::create_new(&path).unwrap();
            sound::write_wav(
                &mut file,
                FrameRate {
                    numerator: 24,
                    denominator: 1,
                },
                total,
                &cut_marks,
            )
            .unwrap();
            Some(path)
        } else {
            None
        };
        let sound = sound_path
            .as_ref()
            .map(|path| sound_ref(path, 24, 1, total, &cut_marks).unwrap());
        let manifest = build_manifest(id, 24, 1, 256, 144, measured_specs, sound).unwrap();
        assert_eq!(manifest.total_frames, total);
        let manifest_path = dir.join("assembly-v1.json");
        write_manifest(&manifest, &manifest_path).unwrap();
        Fixture {
            manifest_path,
            seg_paths,
            sound_path,
        }
    }

    fn intervals(manifest: &MontageManifest) -> Vec<(String, u32, u32)> {
        manifest
            .segments
            .iter()
            .map(|s| (s.shot.clone(), s.start, s.end))
            .collect()
    }

    fn decision(remuestrear: bool, geometria: bool, duracion: bool) -> NormalizationDecision {
        NormalizationDecision {
            declared_by: "test-sai035".to_string(),
            reason: "synthetic exercise SAI-035".to_string(),
            resample_rate: remuestrear,
            scale_crop_geometry: geometria,
            adjust_duration: duracion,
        }
    }

    /// Main AC1+AC2+AC3: substituting S09 (72 frames) with a local result
    /// imported via `received` keeps 960 decoded frames, the cuts and the
    /// other twelve sources by hash; both junctions of the changed shot are
    /// reviewed; the sidecar sound keeps its onsets; every compatible stream is
    /// reused by copy and no original changes.
    #[test]
    fn ac1_substituting_s09_keeps_count_cuts_sources_and_synchrony() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("ac1");
        let fixture = build_fixture(&dir, "paso-40s", &PASO, true);
        let v1 = load_manifest(&fixture.manifest_path).unwrap();
        assert_eq!(v1.total_frames, 960);
        assert_eq!(v1.segments.len(), 13);
        let s09 = v1.segment("S09").unwrap();
        assert_eq!((s09.start, s09.end, s09.frames), (576, 648, 72));
        let hashes_before: Vec<String> = fixture.seg_paths.iter().map(|p| hash_of(p)).collect();
        let sound_path = fixture.sound_path.clone().unwrap();
        let sound_hash_before = hash_of(&sound_path);

        // The incoming approved result is a received take: it is imported with
        // `received` and its record rules.
        let candidate_file = gen_segment(&dir, "substitute-s09.mp4", 72, 24, 256, 144, 170);
        let candidate_hash = hash_of(&candidate_file);
        let record_dir = dir.join("record-s09");
        let provenance = received::DeclaredProvenance {
            origin: "synthetic local result SAI-035".to_string(),
            declared_by: "test-sai035".to_string(),
        };
        let guide = received::GuideRef {
            clip: fixture.seg_paths[8].clone(),
            manifest: None,
        };
        let imported =
            received::import_received(&candidate_file, &record_dir, &provenance, &guide).unwrap();
        assert_eq!(imported.frames_counted, 72);
        let candidate = ApprovedSource::from_received_record(&record_dir).unwrap();

        let v2_path = dir.join("assembly-v2.json");
        let report = substitute(&fixture.manifest_path, "S09", &candidate, None, &v2_path).unwrap();
        assert_eq!(report.previous_version, 1);
        assert_eq!(report.new_version, 2);
        assert!(report.incompatibilities.is_empty());
        assert!(report.normalization.is_none());
        assert_eq!(report.previous_source.blake3, hashes_before[8]);
        assert_eq!(report.new_source.kind, SourceKind::Received);
        assert_eq!(report.new_source.identity, imported.identity);
        assert_eq!(report.new_source.blake3, candidate_hash);

        let v2 = load_manifest(&v2_path).unwrap();
        assert_eq!(intervals(&v2), intervals(&v1));
        assert_eq!(v2.total_frames, 960);
        for (idx, seg) in v2.segments.iter().enumerate() {
            if seg.shot == "S09" {
                assert_eq!(seg.source.blake3, candidate_hash);
            } else {
                assert_eq!(
                    seg.source.blake3, hashes_before[idx],
                    "source of {}",
                    seg.shot
                );
            }
        }

        let dest = dir.join("export-v2.mp4");
        let export = export_montage(&v2, &v2_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        assert_eq!(export.total_frames, 960);
        assert_eq!(export.segments.len(), 13);
        assert!(
            export
                .segments
                .iter()
                .all(|s| s.disposition == "reutilizado")
        );
        assert!(
            export.segments[8]
                .motive
                .contains("copied without re-encoding")
        );
        // Independent count: decode the export.
        assert_eq!(received::frame_fingerprints(&dest).unwrap().len(), 960);

        // AC2: both S09 junctions, explicit in the report.
        assert_eq!(export.junctions.len(), 2);
        let entry = &export.junctions[0];
        assert_eq!(
            (entry.from_shot.as_str(), entry.to_shot.as_str()),
            ("S08", "S09")
        );
        assert_eq!((entry.before_frame, entry.after_frame), (575, 576));
        assert_eq!(entry.state, "revisada");
        assert!(!entry.identical_both_sides);
        let exit = &export.junctions[1];
        assert_eq!(
            (exit.from_shot.as_str(), exit.to_shot.as_str()),
            ("S09", "S10")
        );
        assert_eq!((exit.before_frame, exit.after_frame), (647, 648));
        assert_eq!(exit.state, "revisada");
        assert!(!exit.identical_both_sides);
        // And the independent public review matches.
        let again = review_junctions(&dest, &v2, "S09").unwrap();
        assert_eq!(again.len(), 2);
        assert_eq!(again[0].before_frame, 575);
        assert_eq!(again[1].after_frame, 648);

        // AC1 (audio): the sidecar WAV is copied and each onset stays at its
        // sample; the original does not change.
        let sound = export.sound.as_ref().unwrap();
        assert!(sound.synchronized);
        assert_eq!(sound.marks_verified, 12);
        assert_eq!(sound.marks_total, 12);
        assert_eq!(sound.samples_per_channel, 1_920_000);
        assert_eq!(hash_of(Path::new(&sound.copied_to)), sound_hash_before);
        assert_eq!(hash_of(&sound_path), sound_hash_before);

        // No original changed (content sealed by hash).
        for (path, before) in fixture.seg_paths.iter().zip(&hashes_before) {
            assert_eq!(&hash_of(path), before, "{}", path.display());
        }
        assert_eq!(hash_of(&candidate_file), candidate_hash);
        let _ = fs::remove_dir_all(&dir);
    }

    /// AC2: an incompatible source is not assembled silently. With no decision
    /// —or a decision not covering— there is rejection naming the clash; with a
    /// declared decision it is registered with its numbers and on export the
    /// segment stands re-encoded with the reason, keeping 960 frames.
    /// el motivo, conservando 960 fotogramas.
    #[test]
    fn ac2_incompatible_without_decision_rejected_and_with_decision_normalizes() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("ac2");
        let fixture = build_fixture(&dir, "paso-40s", &PASO, false);
        let hashes_before: Vec<String> = fixture.seg_paths.iter().map(|p| hash_of(p)).collect();

        // (c1) Another rate: 30 fps, 90 frames (= 3 s).
        let fps_candidate = gen_segment(&dir, "s09-30fps.mp4", 90, 30, 256, 144, 120);
        let fps_hash = hash_of(&fps_candidate);
        let src = ApprovedSource::local_clip(&fps_candidate);
        let err_path = dir.join("assembly-fps-without-decision.json");
        let err = substitute(&fixture.manifest_path, "S09", &src, None, &err_path).unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(
            err.message.contains("rate: the source measures 30/1 fps"),
            "{err}"
        );
        assert!(err.message.contains("assembly is 24/1 fps"), "{err}");
        assert!(err.message.contains("90 frames"), "{err}");
        assert!(
            !err_path.exists(),
            "with no decision no manifest is published"
        );
        let err = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(false, false, false)),
            &err_path,
        )
        .unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(err.message.contains("resample_rate"), "{err}");

        let v_fps_path = dir.join("assembly-v2-fps.json");
        let report = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(true, false, false)),
            &v_fps_path,
        )
        .unwrap();
        let n = report.normalization.as_ref().unwrap();
        assert_eq!((n.fps_before_num, n.fps_before_den), (30, 1));
        assert_eq!(n.frames_before, 90);
        assert_eq!(n.frames_after_resampling, 72);
        assert_eq!(n.frames_after, 72);
        assert_eq!(n.resulting_shift, 0);
        assert!(n.rate_resampled && !n.duration_adjusted && !n.geometry_normalized);
        assert_eq!(report.incompatibilities.len(), 2);

        let v_fps = load_manifest(&v_fps_path).unwrap();
        let dest = dir.join("export-fps.mp4");
        let export = export_montage(&v_fps, &v_fps_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        let seg = export.segments.iter().find(|s| s.shot == "S09").unwrap();
        assert_eq!(seg.disposition, "recodificado");
        assert!(
            seg.motive.contains("rate resampling 30/1\u{2192}24/1"),
            "{}",
            seg.motive
        );
        assert!(
            seg.motive.contains("test-sai035's decision"),
            "{}",
            seg.motive
        );
        assert_eq!(
            export
                .segments
                .iter()
                .filter(|s| s.disposition == "reutilizado")
                .count(),
            12
        );
        assert_eq!(export.junctions.len(), 2);

        // (c2) Another duration: 60 frames in a 72 slot.
        let dur_candidate = gen_segment(&dir, "s09-60f.mp4", 60, 24, 256, 144, -120);
        let dur_hash = hash_of(&dur_candidate);
        let src = ApprovedSource::local_clip(&dur_candidate);
        let v_dur_path = dir.join("assembly-v2-dur.json");
        let err = substitute(&fixture.manifest_path, "S09", &src, None, &v_dur_path).unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(err.message.contains("60 frames"), "{err}");
        let report = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(false, false, true)),
            &v_dur_path,
        )
        .unwrap();
        let n = report.normalization.as_ref().unwrap();
        assert_eq!(
            (n.frames_before, n.frames_after_resampling, n.frames_after),
            (60, 60, 72)
        );
        assert!(n.duration_adjusted && !n.rate_resampled);
        let v_dur = load_manifest(&v_dur_path).unwrap();
        let dest = dir.join("export-dur.mp4");
        let export = export_montage(&v_dur, &v_dur_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        let seg = export.segments.iter().find(|s| s.shot == "S09").unwrap();
        assert_eq!(seg.disposition, "recodificado");
        assert!(
            seg.motive.contains("duration adjustment 60→72"),
            "{}",
            seg.motive
        );

        // (c3) Another geometry: 128x72.
        let geo_candidate = gen_segment(&dir, "s09-geo.mp4", 72, 24, 128, 72, 60);
        let src = ApprovedSource::local_clip(&geo_candidate);
        let v_geo_path = dir.join("montaje-v2-geo.json");
        let err = substitute(&fixture.manifest_path, "S09", &src, None, &v_geo_path).unwrap_err();
        assert_eq!(err.code, NORMALIZATION_REQUIRED);
        assert!(err.message.contains("128x72"), "{err}");
        assert!(err.message.contains("256x144"), "{err}");
        let report = substitute(
            &fixture.manifest_path,
            "S09",
            &src,
            Some(&decision(false, true, false)),
            &v_geo_path,
        )
        .unwrap();
        let n = report.normalization.as_ref().unwrap();
        assert_eq!((n.width_before, n.height_before), (128, 72));
        assert!(n.geometry_normalized);
        let v_geo = load_manifest(&v_geo_path).unwrap();
        let dest = dir.join("export-geo.mp4");
        let export = export_montage(&v_geo, &v_geo_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        let seg = export.segments.iter().find(|s| s.shot == "S09").unwrap();
        assert_eq!(seg.disposition, "recodificado");
        assert!(seg.motive.contains("128x72→256x144"), "{}", seg.motive);

        // The incompatible candidates were not touched either.
        assert_eq!(hash_of(&fps_candidate), fps_hash);
        assert_eq!(hash_of(&dur_candidate), dur_hash);
        for (path, before) in fixture.seg_paths.iter().zip(&hashes_before) {
            assert_eq!(&hash_of(path), before);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// AC3 (reversion) and (f): reverting recovers the previous revision and
    /// source hashes without touching any original (previous and following
    /// manifests intact by hash), and an existing destination is never
    /// overwritten on any path.
    #[test]
    fn ac3_reverting_recovers_hashes_and_existing_destination_untouched() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("ac3");
        let fixture = build_fixture(&dir, "paso-40s", &PASO, false);
        let v1 = load_manifest(&fixture.manifest_path).unwrap();
        let hashes_before: Vec<String> = fixture.seg_paths.iter().map(|p| hash_of(p)).collect();
        let v1_hash = hash_of(&fixture.manifest_path);

        // With no previous version there is no reversion.
        let err = revert(&fixture.manifest_path, &dir.join("montaje-x.json")).unwrap_err();
        assert_eq!(err.code, INVALID_ARGUMENT);

        let candidate = gen_segment(&dir, "sustituta-local.mp4", 72, 24, 256, 144, -60);
        let candidate_hash = hash_of(&candidate);
        let v2_path = dir.join("assembly-v2.json");
        substitute(
            &fixture.manifest_path,
            "S09",
            &ApprovedSource::local_clip(&candidate),
            None,
            &v2_path,
        )
        .unwrap();
        assert_eq!(
            hash_of(&fixture.manifest_path),
            v1_hash,
            "v1 was not rewritten"
        );
        let v2_hash = hash_of(&v2_path);

        let v3_path = dir.join("montaje-v3.json");
        let report = revert(&v2_path, &v3_path).unwrap();
        assert_eq!(report.from_version, 2);
        assert_eq!(report.new_version, 3);
        assert_eq!(report.restored_revision, v1.revision);
        assert_eq!(
            hash_of(&v2_path),
            v2_hash,
            "v2 was not rewritten when reverting"
        );
        let v3 = load_manifest(&v3_path).unwrap();
        assert_eq!(v3.revision, v1.revision);
        for (idx, seg) in v3.segments.iter().enumerate() {
            assert_eq!(seg.source.blake3, hashes_before[idx], "{}", seg.shot);
            assert_eq!(seg.source.identity, v1.segments[idx].source.identity);
            assert!(seg.normalization.is_none());
        }
        // Re-exporting the reverted version: 960 again, all reused, and S09's
        // junctions reviewed against v2.
        let dest = dir.join("export-v3.mp4");
        let export = export_montage(&v3, &v3_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 960);
        assert!(
            export
                .segments
                .iter()
                .all(|s| s.disposition == "reutilizado")
        );
        assert_eq!(export.junctions.len(), 2);

        // (f) Existing destination: manifest, export and substitution never overwrite.
        let occupied = dir.join("occupied.json");
        fs::write(&occupied, b"previous content\n").unwrap();
        let occupied_hash = hash_of(&occupied);
        let err = write_manifest(&v1, &occupied).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&occupied), occupied_hash);
        let err = substitute(
            &v3_path,
            "S09",
            &ApprovedSource::local_clip(&candidate),
            None,
            &occupied,
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&occupied), occupied_hash);

        let occupied_mp4 = dir.join("ocupado.mp4");
        fs::write(&occupied_mp4, b"video previo").unwrap();
        let occupied_mp4_hash = hash_of(&occupied_mp4);
        let err = export_montage(&v3, &v3_path, &occupied_mp4).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&occupied_mp4), occupied_mp4_hash);
        assert!(!report_path_for(&occupied_mp4).exists());

        // And no original changed in the whole exercise.
        for (path, before) in fixture.seg_paths.iter().zip(&hashes_before) {
            assert_eq!(&hash_of(path), before);
        }
        assert_eq!(hash_of(&candidate), candidate_hash);
        assert_eq!(hash_of(&fixture.manifest_path), v1_hash);
        let _ = fs::remove_dir_all(&dir);
    }

    /// AC2 at the ends: a first or last shot has a single junction, and it
    /// stays named as such in the review.
    #[test]
    fn ac2_end_shot_has_single_junction() {
        if !ffmpeg_present() {
            return;
        }
        let dir = tmpdir("extremos");
        let specs = [("P1", 48), ("P2", 48), ("P3", 48)];
        let fixture = build_fixture(&dir, "mini-3", &specs, false);

        let first = gen_segment(&dir, "p1-nuevo.mp4", 48, 24, 256, 144, 170);
        let v2_path = dir.join("assembly-v2.json");
        substitute(
            &fixture.manifest_path,
            "P1",
            &ApprovedSource::local_clip(&first),
            None,
            &v2_path,
        )
        .unwrap();
        let v2 = load_manifest(&v2_path).unwrap();
        let dest = dir.join("export-p1.mp4");
        let export = export_montage(&v2, &v2_path, &dest).unwrap();
        assert_eq!(export.frames_counted, 144);
        assert_eq!(export.junctions.len(), 1);
        assert_eq!(
            (
                export.junctions[0].from_shot.as_str(),
                export.junctions[0].to_shot.as_str()
            ),
            ("P1", "P2")
        );
        assert_eq!(
            (
                export.junctions[0].before_frame,
                export.junctions[0].after_frame
            ),
            (47, 48)
        );

        let last = gen_segment(&dir, "p3-nuevo.mp4", 48, 24, 256, 144, -170);
        let v2b_path = dir.join("montaje-v2b.json");
        substitute(
            &fixture.manifest_path,
            "P3",
            &ApprovedSource::local_clip(&last),
            None,
            &v2b_path,
        )
        .unwrap();
        let v2b = load_manifest(&v2b_path).unwrap();
        let dest = dir.join("export-p3.mp4");
        let junctions = review_junctions(&dest, &v2b, "P3");
        assert!(junctions.is_err(), "sin exportar no se revisan uniones");
        let export = export_montage(&v2b, &v2b_path, &dest).unwrap();
        assert_eq!(export.junctions.len(), 1);
        assert_eq!(
            (
                export.junctions[0].from_shot.as_str(),
                export.junctions[0].to_shot.as_str()
            ),
            ("P2", "P3")
        );
        assert_eq!(
            (
                export.junctions[0].before_frame,
                export.junctions[0].after_frame
            ),
            (95, 96)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
