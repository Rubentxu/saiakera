//! Environment replacement keeping the interior (SAI-030).
//!
//! The name follows the project vocabulary: in `render` and in
//! `modules` the *environment* is what surrounds the subject/lens, so
//! replacing the environment means keeping the source's interior and
//! putting another background outside a declared selection. This module is
//! declared from `modules.rs`, like `assembly` and `blind`; the
//! `environment` command in `main.rs` wires it (compose/export)
//! over this API.
//!
//! Model: the source material is registered with declared provenance
//! and license/use permission as explicit material data (the
//! permission belongs to the material, not to the operation). The mask is
//! provided by whoever operates —a grayscale video of the same size as
//! the source: pixel >= [`MASK_INTERIOR_THRESHOLD`] is opaque interior
//! that is kept, below is exterior replaced by the new background—;
//! there is no automatic segmentation nor any identification. Composition
//! decodes source, mask and background with FFmpeg to raw frames,
//! composes pixel by pixel in memory (source interior, background exterior)
//! and only encodes at the end: the interior region is exact before
//! compression by construction, and the output is encoded losslessly
//! (`libx264rgb`, qp 0) and reverified by decoding it before publishing,
//! so post-decode drift is also measured (and required zero in this
//! increment). No source is opened for writing: it is read, sealed with
//! Blake3 before and after, and every destination (clip, report, export)
//! is created new.
//!
//! Synchrony (AC1/AC2): the output frame-to-frame correspondence is an
//! explicit table. If source, mask and background already come at the
//! output rate, the table is the identity and its count/geometry are
//! validated (a mask of another duration or geometry is rejected naming
//! both values). If any input comes at another rate, composing without a
//! registered [`TemporalCorrespondence`] —declarant, reason and full index
//! table, validated in range, monotonicity and maximum temporal error of
//! half an interval— is rejected: nothing is resampled silently. Content
//! alignment is additionally checked (centers of the mask's interior box
//! versus the detectable subject's in the source, with bounded temporal
//! shift search): a mask shifted N frames is rejected naming the measured
//! shift; when content is not measurable this way, the report declares it
//! `no_medible` instead of hiding it and geometry+count rule.
//!
//! External export (AC3): local composition always produces a marked
//! internal artifact (`composicion_local_interna`); whether it may leave
//! the local environment is decided by the material's license.
//! [`export_for_external_use`] refuses by construction without a license
//! or with a license not allowing external use (no output file, with
//! reason), and with authorization copies the composite to a new
//! destination verifying its hash and publishes its report citing
//! provenance and license. Video-only scope in this increment: no audio
//! track is read nor kept (NOT_RUN audio; the exercised synchrony is the
//! table's frame-to-frame temporal one). Everything is local with external
//! FFmpeg/ffprobe: no network, no upload, no biometrics.
use crate::received;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identifier of the material/environment registration schema.
pub const SCHEMA: &str = "saiakera.entorno.v1";
/// Identifier of the local composition report.
pub const COMPOSITION_SCHEMA: &str = "saiakera.entorno-composition.v1";
/// Identifier of the external-use export report.
pub const EXPORT_SCHEMA: &str = "saiakera.entorno-export.v1";
/// Classification of the locally composed artifact: it does not leave
/// the local environment until external export creates it.
pub const LOCAL_CLASSIFICATION: &str = "composicion_local_interna";
/// Classification of the copy created by external export.
pub const EXTERNAL_CLASSIFICATION: &str = "exportacion_externa";
/// The destination (clip or report) already exists and is not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The arguments or the material declaration are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The explicit temporal correspondence for a different rate is missing.
pub const TEMPORAL_CORRESPONDENCE_REQUIRED: &str = "temporal_correspondence_required";
/// The declared temporal correspondence does not meet its contract.
pub const INVALID_CORRESPONDENCE: &str = "invalid_correspondence";
/// The mask does not have the source's duration (frames).
pub const MASK_DURATION_MISMATCH: &str = "mask_duration_mismatch";
/// The mask does not have the source's geometry.
pub const MASK_GEOMETRY_MISMATCH: &str = "mask_geometry_mismatch";
/// The mask is misaligned in time with respect to the source.
pub const MASK_MISALIGNED: &str = "mask_misaligned";
/// The background does not have the source's duration (with no correspondence).
pub const BACKGROUND_DURATION_MISMATCH: &str = "background_duration_mismatch";
/// The background does not have the source's geometry.
pub const BACKGROUND_GEOMETRY_MISMATCH: &str = "background_geometry_mismatch";
/// The preserved interior does not match the source when reverified.
pub const INTERIOR_NOT_PRESERVED: &str = "interior_not_preserved";
/// External-use export is not authorized by the material.
pub const EXTERNAL_EXPORT_NOT_AUTHORIZED: &str = "external_export_not_authorized";
/// A hash does not match the registered one: the piece changed.
pub const HASH_MISMATCH: &str = "hash_mismatch";
/// The external decoder/encoder cannot be launched.
pub const DECODER_UNAVAILABLE: &str = "decoder_unavailable";
/// The clip cannot be measured with the external probe.
pub const PROBE_UNAVAILABLE: &str = "probe_unavailable";
/// The encoder failed or the result does not match the composite.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// Input/output failure publishing clip or report.
pub const IO_ERROR: &str = "io_error";

/// Mask grayscale threshold: >= is opaque interior (the source pixel is
/// kept), < is exterior (the new background rules).
pub const MASK_INTERIOR_THRESHOLD: u8 = 128;
/// Declared tolerance, in pixels, of the mean center error between the
/// mask's interior box and the detectable subject's.
pub const ALIGNMENT_CENTER_TOLERANCE_PX: f64 = 2.0;
/// Temporal shifts tried when searching a mask offset (same bound as
/// `received`'s resync).
pub const ALIGNMENT_SHIFT_MAX: i64 = 12;
/// Minimum distance (sum of absolute differences per RGB channel,
/// 0..765) of a source pixel to the corner reference to count as a
/// detectable subject in content alignment.
pub const SUBJECT_COLOR_DISTANCE_MIN: u32 = 90;

/// Environment error with stable client code.
#[derive(Debug, Clone)]
pub struct EnvironmentError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl EnvironmentError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for EnvironmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for EnvironmentError {}
impl Serialize for EnvironmentError {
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

fn io_err(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(IO_ERROR, message)
}
fn invalid(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(INVALID_ARGUMENT, message)
}
fn from_received(e: received::ReceivedError) -> EnvironmentError {
    EnvironmentError::new(e.code, e.message)
}

/// Blake3 hash of a file's full content, with its size.
/// The source is only read; never opened for writing.
fn hash_file(path: &Path) -> Result<(String, u64), EnvironmentError> {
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

/// Readable `num/den` of a rational rate.
fn rate_text(num: u32, den: u32) -> String {
    format!("{num}/{} fps", den.max(1))
}

/// Rational rate equality by cross-multiplication
/// (`24/1` and `48/2` are the same rate).
fn same_rate(a_num: u32, a_den: u32, b_num: u32, b_den: u32) -> bool {
    u64::from(a_num) * u64::from(b_den.max(1)) == u64::from(b_num) * u64::from(a_den.max(1))
}

/// Declared provenance of the material, no machine paths
/// (same contract as the `received` record).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    /// Origin declared by whoever registers the material
    /// (for example `sintetico-propio`); nobody invents it silently.
    pub origin: String,
    /// Who declares it.
    pub declared_by: String,
}

/// License and use permission of the material: material data, not
/// operation data. Without this record (or with `allows_external_use`
/// false) external-use export stays disabled.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct License {
    /// Declared license/permission text (for example
    /// `sintetico-propio; uso externo permitido`).
    pub license: String,
    /// Whether the registered permission authorizes external use of the
    /// material (leaving the local environment). When false: local use only.
    #[serde(rename = "permite_uso_externo", alias = "allows_external_use")]
    pub allows_external_use: bool,
    /// Who declares the license.
    pub declared_by: String,
}

/// Registered source material to compose from: local path, declared
/// provenance and optional explicit license. Without a license the
/// local composition may exist (marked internal), but external export
/// is refused by construction.
#[derive(Clone, Debug)]
pub struct Material {
    /// Local path of the source clip (read only).
    pub path: PathBuf,
    /// Declared provenance of the material.
    pub provenance: Provenance,
    /// Registered license/permission, if any.
    pub license: Option<License>,
}
impl Material {
    /// Registers a material with its provenance and license.
    pub fn new(
        path: impl Into<PathBuf>,
        provenance: Provenance,
        license: Option<License>,
    ) -> Result<Self, EnvironmentError> {
        let material = Self {
            path: path.into(),
            provenance,
            license,
        };
        material.validate()?;
        Ok(material)
    }

    /// Validates that no declared datum stays empty silently.
    pub fn validate(&self) -> Result<(), EnvironmentError> {
        if self.provenance.origin.trim().is_empty() {
            return Err(invalid(
                "The material requires a declared provenance (non-empty origin)",
            ));
        }
        if self.provenance.declared_by.trim().is_empty() {
            return Err(invalid(
                "The material provenance requires who declares it (non-empty declared_by)",
            ));
        }
        if let Some(license) = &self.license {
            if license.license.trim().is_empty() {
                return Err(invalid("The material's registered license cannot be empty"));
            }
            if license.declared_by.trim().is_empty() {
                return Err(invalid(
                    "The material license requires who declares it (non-empty declared_by)",
                ));
            }
        }
        Ok(())
    }

    /// Whether the registered license authorizes external use.
    pub fn external_use_authorized(&self) -> bool {
        self.license.as_ref().is_some_and(|l| l.allows_external_use)
    }
}

/// Already measured material: hash, probe and count by decoding with
/// `received`'s method, plus the declaration as registered.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredMaterial {
    /// Only the source file name.
    pub file_name: String,
    /// Blake3 hash of the source file content.
    pub blake3: String,
    /// Size in bytes of the source file.
    pub bytes: u64,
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
    /// Registered declared provenance.
    pub provenance: Provenance,
    /// Registered license, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<License>,
}

/// Measured auxiliary piece (mask or background) for the report.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasuredClip {
    /// Only the file name.
    pub file_name: String,
    /// Blake3 hash of the content.
    pub blake3: String,
    /// Size in bytes.
    pub bytes: u64,
    /// Measured width in pixels.
    pub width: u32,
    /// Measured height in pixels.
    pub height: u32,
    /// Numerator of the measured fps.
    pub fps_num: u32,
    /// Denominator of the measured fps.
    pub fps_den: u32,
    /// Frames counted by decoding the piece.
    pub frames_counted: u32,
}

/// Probe fps rational: `24/1`, `30000/1001` and similar.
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

fn probe_clip(path: &Path) -> Result<Probed, EnvironmentError> {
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
            EnvironmentError::new(
                PROBE_UNAVAILABLE,
                format!("Cannot launch the external probe: {e}"),
            )
        })?;
    if !out.status.success() {
        return Err(EnvironmentError::new(
            PROBE_UNAVAILABLE,
            format!("The probe could not measure {}", path.display()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        EnvironmentError::new(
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
            EnvironmentError::new(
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

/// Decodes a clip to raw frames (`rgb24` or `gray`) with FFmpeg:
/// each read frame is a counted frame, never the container's declared
/// `nb_frames`.
fn decode_frames(
    path: &Path,
    width: u32,
    height: u32,
    pixel_format: &str,
    label: &str,
) -> Result<Vec<Vec<u8>>, EnvironmentError> {
    if width == 0 || height == 0 {
        return Err(EnvironmentError::new(
            PROBE_UNAVAILABLE,
            format!("{label} {} declares no usable geometry", path.display()),
        ));
    }
    let channels = if pixel_format == "gray" { 1 } else { 3 };
    let frame_bytes = width as usize * height as usize * channels;
    let filter = format!("format={pixel_format}");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-vf",
            &filter,
            "-f",
            "rawvideo",
            "-pix_fmt",
            pixel_format,
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            EnvironmentError::new(
                DECODER_UNAVAILABLE,
                format!("Cannot launch the external decoder: {e}"),
            )
        })?;
    let mut stdout = child.stdout.take().expect("decoder stdout");
    let mut frames = Vec::new();
    let mut buf = vec![0u8; frame_bytes];
    loop {
        match stdout.read_exact(&mut buf) {
            Ok(()) => frames.push(buf.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                let _ = child.kill();
                return Err(io_err(format!(
                    "Reading frames of {label} {}: {e}",
                    path.display()
                )));
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| io_err(format!("Waiting for the decoder: {e}")))?;
    if !status.success() || frames.is_empty() {
        return Err(EnvironmentError::new(
            DECODER_UNAVAILABLE,
            format!(
                "The decoder could not read frames of {label} {}",
                path.display()
            ),
        ));
    }
    Ok(frames)
}

/// Measures the registered material without touching it: content hash,
/// geometry/rate probe and frame count by decoding with `received`'s
/// comparator (each hash is one frame).
pub fn measure_material(material: &Material) -> Result<MeasuredMaterial, EnvironmentError> {
    material.validate()?;
    if !material.path.is_file() {
        return Err(invalid(format!(
            "The source material {} is not a file",
            material.path.display()
        )));
    }
    let (hash, bytes) = hash_file(&material.path)?;
    let probed = probe_clip(&material.path)?;
    let frames = received::frame_fingerprints(&material.path).map_err(from_received)?;
    Ok(MeasuredMaterial {
        file_name: file_name(&material.path),
        blake3: hash,
        bytes,
        width: probed.width,
        height: probed.height,
        fps_num: probed.fps_num,
        fps_den: probed.fps_den,
        frames_counted: frames.len() as u32,
        provenance: material.provenance.clone(),
        license: material.license.clone(),
    })
}

/// Measure of an auxiliary piece during composition: probe, hash and
/// the count of already decoded frames.
fn measured_clip(
    path: &Path,
    probed: &Probed,
    frames_counted: u32,
) -> Result<MeasuredClip, EnvironmentError> {
    let (hash, bytes) = hash_file(path)?;
    Ok(MeasuredClip {
        file_name: file_name(path),
        blake3: hash,
        bytes,
        width: probed.width,
        height: probed.height,
        fps_num: probed.fps_num,
        fps_den: probed.fps_den,
        frames_counted,
    })
}

/// A row of the temporal correspondence declared by the operator:
/// which frame of each input goes with each output frame. Without
/// this table, a different rate is not resampled.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrespondenceEntryInput {
    /// Output frame (starting at 0).
    pub output_frame: u32,
    /// Source frame composing it.
    pub source_frame: u32,
    /// Mask frame composing it.
    pub mask_frame: u32,
    /// Background frame composing it.
    pub background_frame: u32,
}

/// Explicit reviewable temporal correspondence decision: who declares
/// it, why, at what output rate and with what frame-by-frame table.
/// Composing without it at different rates is rejected; with it, the
/// table stays in the report.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporalCorrespondence {
    /// Who declares the correspondence; nobody invents it silently.
    pub declared_by: String,
    /// Why this correspondence between rates is accepted.
    pub reason: String,
    /// Numerator of the declared output rate.
    pub output_fps_num: u32,
    /// Denominator of the declared output rate.
    pub output_fps_den: u32,
    /// Full table, one index per output frame.
    pub entries: Vec<CorrespondenceEntryInput>,
}
impl TemporalCorrespondence {
    fn validate_header(&self) -> Result<(), EnvironmentError> {
        if self.declared_by.trim().is_empty() {
            return Err(EnvironmentError::new(
                INVALID_CORRESPONDENCE,
                "The temporal correspondence requires declared_by",
            ));
        }
        if self.reason.trim().is_empty() {
            return Err(EnvironmentError::new(
                INVALID_CORRESPONDENCE,
                "The temporal correspondence requires a reason",
            ));
        }
        if self.output_fps_num == 0 || self.output_fps_den == 0 {
            return Err(EnvironmentError::new(
                INVALID_CORRESPONDENCE,
                "The temporal correspondence declares a zero output rate",
            ));
        }
        if self.entries.is_empty() {
            return Err(EnvironmentError::new(
                INVALID_CORRESPONDENCE,
                "The temporal correspondence covers no output frame",
            ));
        }
        Ok(())
    }

    /// Builds the correspondence table by nearest time: output frame `i`
    /// (at `i`/`output_fps`) takes from each input the frame whose instant
    /// is closest. The resulting table is explicit and reviewable: whoever
    /// registers it declares it with their name and reason, and composing
    /// still requires passing it —nothing is resampled without it—.
    /// sigue exigiendo pasarla —nada se remuestrea sin ella—.
    #[allow(clippy::too_many_arguments)]
    pub fn nearest(
        declared_by: impl Into<String>,
        reason: impl Into<String>,
        output_fps_num: u32,
        output_fps_den: u32,
        output_frames: u32,
        source_num: u32,
        source_den: u32,
        source_frames: u32,
        mask_num: u32,
        mask_den: u32,
        mask_frames: u32,
        background_num: u32,
        background_den: u32,
        background_frames: u32,
    ) -> Result<Self, EnvironmentError> {
        let rates = [
            ("source", source_num, source_den, source_frames),
            ("mask", mask_num, mask_den, mask_frames),
            (
                "background",
                background_num,
                background_den,
                background_frames,
            ),
        ];
        if output_fps_num == 0 || output_fps_den == 0 || output_frames == 0 {
            return Err(EnvironmentError::new(
                INVALID_CORRESPONDENCE,
                "The nearest-time correspondence requires positive rate and output frames",
            ));
        }
        for (label, num, den, count) in rates {
            if num == 0 || den == 0 || count == 0 {
                return Err(EnvironmentError::new(
                    INVALID_CORRESPONDENCE,
                    format!(
                        "The nearest-time correspondence cannot point at {label} with no rate nor frames ({num}/{den} fps, {count} frames)"
                    ),
                ));
            }
        }
        let nearest_index = |output: u32, in_num: u32, in_den: u32, count: u32, label: &str| {
            let time = f64::from(output) * f64::from(output_fps_den) / f64::from(output_fps_num);
            let exact = time * f64::from(in_num) / f64::from(in_den.max(1));
            let index = exact.round();
            if index < 0.0 || index >= f64::from(count) {
                return Err(EnvironmentError::new(
                    INVALID_CORRESPONDENCE,
                    format!(
                        "The nearest-time correspondence overflows {label}: output frame {output} would need its frame {} and there are only {count}",
                        index as i64
                    ),
                ));
            }
            Ok(index as u32)
        };
        let mut entries = Vec::with_capacity(output_frames as usize);
        for output in 0..output_frames {
            entries.push(CorrespondenceEntryInput {
                output_frame: output,
                source_frame: nearest_index(
                    output,
                    source_num,
                    source_den,
                    source_frames,
                    "source",
                )?,
                mask_frame: nearest_index(output, mask_num, mask_den, mask_frames, "mask")?,
                background_frame: nearest_index(
                    output,
                    background_num,
                    background_den,
                    background_frames,
                    "background",
                )?,
            });
        }
        let correspondence = Self {
            declared_by: declared_by.into(),
            reason: reason.into(),
            output_fps_num,
            output_fps_den,
            entries,
        };
        correspondence.validate_header()?;
        Ok(correspondence)
    }
}

/// A row of the applied correspondence, with each input's instants:
/// synchrony stays in numbers, not in words.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrespondenceEntry {
    /// Output frame.
    pub output_frame: u32,
    /// Source frame composed at that output.
    pub source_frame: u32,
    /// Mask frame applied at that output.
    pub mask_frame: u32,
    /// Background frame composed at that output.
    pub background_frame: u32,
    /// Output instant, in seconds.
    pub output_time_seconds: f64,
    /// Source frame instant, in seconds.
    pub source_time_seconds: f64,
    /// Mask frame instant, in seconds.
    pub mask_time_seconds: f64,
    /// Background frame instant, in seconds.
    pub background_time_seconds: f64,
}

/// Correspondence applied in the report: identity (no decision needed)
/// or the operator's declared table as is.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CorrespondenceRecord {
    /// `identity` if every input already came at the output rate;
    /// `declared` if the operator's table rules.
    pub kind: String,
    /// Who declared the table (`declared`); absent in identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_by: Option<String>,
    /// Declared reason; absent in identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Applied frame-by-frame table.
    pub entries: Vec<CorrespondenceEntry>,
}

fn seconds(frame: u32, fps_num: u32, fps_den: u32) -> f64 {
    f64::from(frame) * f64::from(fps_den.max(1)) / f64::from(fps_num.max(1))
}

fn invalid_correspondence(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(INVALID_CORRESPONDENCE, message)
}

/// Resolves the correspondence to apply or rejects naming the clash.
/// With no declared table, any rate different from the output is
/// rejected and counts must agree between pieces; with a table, each
/// index must exist, the sequence must not go backwards and no instant
/// may stray from its output by more than half an interval of its own
/// rate (the table is "the nearest" or it is not valid).
#[allow(clippy::too_many_arguments)]
fn resolve_correspondence(
    source: &MeasuredMaterial,
    mask: &MeasuredClip,
    background: &MeasuredClip,
    output_fps_num: u32,
    output_fps_den: u32,
    correspondence: Option<&TemporalCorrespondence>,
) -> Result<CorrespondenceRecord, EnvironmentError> {
    let Some(declared) = correspondence else {
        let mut mismatches: Vec<String> = Vec::new();
        for (label, num, den) in [
            ("the source", source.fps_num, source.fps_den),
            ("the mask", mask.fps_num, mask.fps_den),
            ("the background", background.fps_num, background.fps_den),
        ] {
            if !same_rate(num, den, output_fps_num, output_fps_den) {
                mismatches.push(format!(
                    "{label} comes at {} and the requested output is {}",
                    rate_text(num, den),
                    rate_text(output_fps_num, output_fps_den)
                ));
            }
        }
        if !mismatches.is_empty() {
            return Err(EnvironmentError::new(
                TEMPORAL_CORRESPONDENCE_REQUIRED,
                format!(
                    "With no explicit temporal correspondence there is no resampling: {}",
                    mismatches.join("; ")
                ),
            ));
        }
        if mask.frames_counted != source.frames_counted {
            return Err(EnvironmentError::new(
                MASK_DURATION_MISMATCH,
                format!(
                    "The mask has {} frames and the source {}: different durations",
                    mask.frames_counted, source.frames_counted
                ),
            ));
        }
        if background.frames_counted != source.frames_counted {
            return Err(EnvironmentError::new(
                BACKGROUND_DURATION_MISMATCH,
                format!(
                    "The background has {} frames and the source {}: different durations",
                    background.frames_counted, source.frames_counted
                ),
            ));
        }
        let entries = (0..source.frames_counted)
            .map(|i| CorrespondenceEntry {
                output_frame: i,
                source_frame: i,
                mask_frame: i,
                background_frame: i,
                output_time_seconds: seconds(i, output_fps_num, output_fps_den),
                source_time_seconds: seconds(i, source.fps_num, source.fps_den),
                mask_time_seconds: seconds(i, mask.fps_num, mask.fps_den),
                background_time_seconds: seconds(i, background.fps_num, background.fps_den),
            })
            .collect();
        return Ok(CorrespondenceRecord {
            kind: "identity".to_string(),
            declared_by: None,
            reason: None,
            entries,
        });
    };
    declared.validate_header()?;
    if !same_rate(
        declared.output_fps_num,
        declared.output_fps_den,
        output_fps_num,
        output_fps_den,
    ) {
        return Err(invalid_correspondence(format!(
            "The correspondence declares output at {} and the requested one is {}",
            rate_text(declared.output_fps_num, declared.output_fps_den),
            rate_text(output_fps_num, output_fps_den)
        )));
    }
    struct CorrespondenceInput {
        label: &'static str,
        fps_num: u32,
        fps_den: u32,
        frames: u32,
        pick: fn(&CorrespondenceEntryInput) -> u32,
    }
    let inputs = [
        CorrespondenceInput {
            label: "source",
            fps_num: source.fps_num,
            fps_den: source.fps_den,
            frames: source.frames_counted,
            pick: |e| e.source_frame,
        },
        CorrespondenceInput {
            label: "mask",
            fps_num: mask.fps_num,
            fps_den: mask.fps_den,
            frames: mask.frames_counted,
            pick: |e| e.mask_frame,
        },
        CorrespondenceInput {
            label: "background",
            fps_num: background.fps_num,
            fps_den: background.fps_den,
            frames: background.frames_counted,
            pick: |e| e.background_frame,
        },
    ];
    let mut previous: [Option<u32>; 3] = [None; 3];
    for (position, entry) in declared.entries.iter().enumerate() {
        if entry.output_frame != position as u32 {
            return Err(invalid_correspondence(format!(
                "The correspondence is not contiguous: row {position} declares output_frame {}",
                entry.output_frame
            )));
        }
        for (slot, input) in inputs.iter().enumerate() {
            let label = input.label;
            let index = (input.pick)(entry);
            if index >= input.frames {
                return Err(invalid_correspondence(format!(
                    "The correspondence points outside {label}: \
                     output_frame {} asks for its frame {index} and there are only {}",
                    entry.output_frame, input.frames
                )));
            }
            if previous[slot].is_some_and(|prev| index < prev) {
                return Err(invalid_correspondence(format!(
                    "The correspondence goes backwards in {label}: \
                     output_frame {} asks for its frame {index} after {}",
                    entry.output_frame,
                    previous[slot].unwrap()
                )));
            }
            previous[slot] = Some(index);
            let error = (seconds(index, input.fps_num, input.fps_den)
                - seconds(entry.output_frame, output_fps_num, output_fps_den))
            .abs();
            let tolerance =
                0.5 * f64::from(input.fps_den.max(1)) / f64::from(input.fps_num.max(1)) + 1e-9;
            if error > tolerance {
                return Err(invalid_correspondence(format!(
                    "The correspondence strays {label} from the output: \
                     output_frame {} ({} s) takes its frame {index} ({} s), \
                     error {error:.6} s over the half-interval tolerance {tolerance:.6} s",
                    entry.output_frame,
                    seconds(entry.output_frame, output_fps_num, output_fps_den),
                    seconds(index, input.fps_num, input.fps_den)
                )));
            }
        }
    }
    let entries = declared
        .entries
        .iter()
        .map(|e| CorrespondenceEntry {
            output_frame: e.output_frame,
            source_frame: e.source_frame,
            mask_frame: e.mask_frame,
            background_frame: e.background_frame,
            output_time_seconds: seconds(e.output_frame, output_fps_num, output_fps_den),
            source_time_seconds: seconds(e.source_frame, source.fps_num, source.fps_den),
            mask_time_seconds: seconds(e.mask_frame, mask.fps_num, mask.fps_den),
            background_time_seconds: seconds(
                e.background_frame,
                background.fps_num,
                background.fps_den,
            ),
        })
        .collect();
    Ok(CorrespondenceRecord {
        kind: "declared".to_string(),
        declared_by: Some(declared.declared_by.clone()),
        reason: Some(declared.reason.clone()),
        entries,
    })
}

/// Mask content-alignment check applied.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlignmentCheck {
    /// `alineada` if measured and matching; `no_medible` if the content
    /// is not measurable this way (geometry+count rule, declared).
    pub status: String,
    /// Frames with measurable center in source and mask.
    pub frames_measured: u32,
    /// Mean center error (px) at the declared shift (the correspondence's
    /// pairs as is).
    pub mean_center_error_px_at_declared_pairing: Option<f64>,
    /// Declared tolerance of the mean error, in pixels.
    pub tolerance_px: f64,
    /// Searched shift `s` in `mask[i+s]` best matching `source[i]`;
    /// 0 when the declared pair is already the best.
    pub best_shift: i64,
}

fn bbox_of(width: u32, height: u32, inside: impl Fn(usize, usize) -> bool) -> Option<(f64, f64)> {
    let mut min_x = width;
    let mut max_x = 0u32;
    let mut min_y = height;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            if inside(x as usize, y as usize) {
                found = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    found.then(|| {
        (
            (f64::from(min_x) + f64::from(max_x)) / 2.0,
            (f64::from(min_y) + f64::from(max_y)) / 2.0,
        )
    })
}

/// Center of the detectable subject: pixels far from the reference of
/// the source's four corners (its background in this material).
fn subject_center(frame: &[u8], width: u32, height: u32) -> Option<(f64, f64)> {
    let w = width as usize;
    let h = height as usize;
    let corner = |x: usize, y: usize| -> [u32; 3] {
        let at = (y * w + x) * 3;
        [
            u32::from(frame[at]),
            u32::from(frame[at + 1]),
            u32::from(frame[at + 2]),
        ]
    };
    let corners = [
        corner(0, 0),
        corner(w - 1, 0),
        corner(0, h - 1),
        corner(w - 1, h - 1),
    ];
    let reference: [u32; 3] =
        std::array::from_fn(|c| corners.iter().map(|px| px[c]).sum::<u32>() / 4);
    bbox_of(width, height, |x, y| {
        let at = (y * w + x) * 3;
        let distance: u32 = (0..3)
            .map(|c| u32::from(frame[at + c]).abs_diff(reference[c]))
            .sum();
        distance > SUBJECT_COLOR_DISTANCE_MIN
    })
}

/// Center of the interior box (gray >= threshold) of a mask frame.
fn mask_center(frame: &[u8], width: u32, height: u32) -> Option<(f64, f64)> {
    let w = width as usize;
    bbox_of(width, height, |x, y| {
        frame[y * w + x] >= MASK_INTERIOR_THRESHOLD
    })
}

/// Mean center error for the correspondence pairs shifting the mask
/// index by `shift`, over frames measurable on both sides. `None` if
/// there is no pair.
fn mean_center_error(
    pairs: &[(u32, u32)],
    source_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    width: u32,
    height: u32,
    shift: i64,
) -> Option<(f64, u32)> {
    let mut total = 0.0f64;
    let mut measured = 0u32;
    for &(source_index, mask_index) in pairs {
        let shifted = i64::from(mask_index) + shift;
        if shifted < 0 || shifted as usize >= mask_frames.len() {
            continue;
        }
        let Some(subject) = subject_center(&source_frames[source_index as usize], width, height)
        else {
            continue;
        };
        let Some(mask) = mask_center(&mask_frames[shifted as usize], width, height) else {
            continue;
        };
        total += ((subject.0 - mask.0).powi(2) + (subject.1 - mask.1).powi(2)).sqrt();
        measured += 1;
    }
    (measured > 0).then(|| (total / f64::from(measured), measured))
}

/// Checks the mask's temporal alignment by content. If the declared
/// shift does not match but another searched shift does (or none
/// matches), it rejects naming the measured shift. If the content is
/// not measurable in any frame, it declares it and invents no verdict.
/// declara y no inventa un veredicto.
fn check_mask_alignment(
    record: &CorrespondenceRecord,
    source_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    width: u32,
    height: u32,
) -> Result<AlignmentCheck, EnvironmentError> {
    let pairs: Vec<(u32, u32)> = record
        .entries
        .iter()
        .map(|e| (e.source_frame, e.mask_frame))
        .collect();
    let Some((error_zero, measured)) =
        mean_center_error(&pairs, source_frames, mask_frames, width, height, 0)
    else {
        return Ok(AlignmentCheck {
            status: "no_medible".to_string(),
            frames_measured: 0,
            mean_center_error_px_at_declared_pairing: None,
            tolerance_px: ALIGNMENT_CENTER_TOLERANCE_PX,
            best_shift: 0,
        });
    };
    if error_zero <= ALIGNMENT_CENTER_TOLERANCE_PX {
        return Ok(AlignmentCheck {
            status: "alineada".to_string(),
            frames_measured: measured,
            mean_center_error_px_at_declared_pairing: Some(error_zero),
            tolerance_px: ALIGNMENT_CENTER_TOLERANCE_PX,
            best_shift: 0,
        });
    }
    let mut best: Option<(f64, i64)> = None;
    for shift in -ALIGNMENT_SHIFT_MAX..=ALIGNMENT_SHIFT_MAX {
        if shift == 0 {
            continue;
        }
        if let Some((error, _)) =
            mean_center_error(&pairs, source_frames, mask_frames, width, height, shift)
            && best.is_none_or(|(best_error, _)| error < best_error)
        {
            best = Some((error, shift));
        }
    }
    let (best_error, best_shift) = best.unwrap_or((f64::INFINITY, 0));
    let pairing = if best_shift < 0 {
        format!(
            "mask[i{best_shift}] matches source[i]; that is, the content of mask[i] corresponds to source[i+{}]",
            -best_shift
        )
    } else if best_shift > 0 {
        format!(
            "mask[i+{best_shift}] matches source[i]; that is, the content of mask[i] corresponds to source[i-{best_shift}]"
        )
    } else {
        "no searched shift matches better than the declared one".to_string()
    };
    Err(EnvironmentError::new(
        MASK_MISALIGNED,
        format!(
            "The mask is misaligned with respect to the source: mean center error \
             in the declared pair {error_zero:.2} px (declared tolerance \
             {ALIGNMENT_CENTER_TOLERANCE_PX:.2} px, {measured} measurable frames); \
             best searched shift s={best_shift} with error {best_error:.2} px ({pairing})"
        ),
    ))
}

/// Region comparison of candidate frames against the source and the
/// background ruled by the correspondence: interior (opaque mask)
/// against the source and exterior against both.
#[derive(Clone, Debug, Default)]
struct RegionStats {
    interior_pixels: u64,
    interior_not_source: u64,
    interior_abs_sum_vs_source: u64,
    interior_max_abs_vs_source: u32,
    exterior_pixels: u64,
    exterior_not_source: u64,
    exterior_abs_sum_vs_source: u64,
    exterior_not_background: u64,
    exterior_abs_sum_vs_background: u64,
}

fn region_stats(
    candidate: &[Vec<u8>],
    source_frames: &[Vec<u8>],
    background_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    record: &CorrespondenceRecord,
) -> RegionStats {
    let mut stats = RegionStats::default();
    for (position, entry) in record.entries.iter().enumerate() {
        let candidate_frame = &candidate[position];
        let source_frame = &source_frames[entry.source_frame as usize];
        let background_frame = &background_frames[entry.background_frame as usize];
        let mask_frame = &mask_frames[entry.mask_frame as usize];
        for (pixel, &mask_value) in mask_frame.iter().enumerate() {
            let at = pixel * 3;
            let cand = [
                candidate_frame[at],
                candidate_frame[at + 1],
                candidate_frame[at + 2],
            ];
            let differs = |other: &[u8]| {
                let mut sum = 0u64;
                let mut max = 0u32;
                let mut any = false;
                for c in 0..3 {
                    let diff = u32::from(cand[c].abs_diff(other[at + c]));
                    sum += u64::from(diff);
                    max = max.max(diff);
                    any |= diff != 0;
                }
                (any, sum, max)
            };
            if mask_value >= MASK_INTERIOR_THRESHOLD {
                stats.interior_pixels += 1;
                let (any, sum, max) = differs(source_frame);
                if any {
                    stats.interior_not_source += 1;
                }
                stats.interior_abs_sum_vs_source += sum;
                stats.interior_max_abs_vs_source = stats.interior_max_abs_vs_source.max(max);
            } else {
                stats.exterior_pixels += 1;
                let (any_source, sum_source, _) = differs(source_frame);
                if any_source {
                    stats.exterior_not_source += 1;
                }
                stats.exterior_abs_sum_vs_source += sum_source;
                let (any_background, sum_background, _) = differs(background_frame);
                if any_background {
                    stats.exterior_not_background += 1;
                }
                stats.exterior_abs_sum_vs_background += sum_background;
            }
        }
    }
    stats
}

fn mae(abs_sum: u64, pixels: u64) -> f64 {
    if pixels == 0 {
        0.0
    } else {
        abs_sum as f64 / (pixels as f64 * 3.0)
    }
}

/// Composition verification in numbers: exact interior before compression
/// and after decoding the output; exterior changed with respect to the
/// source and faithful to the new background after decoding; output
/// count and mask alignment.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    /// Output frames counted by decoding the result.
    pub frames_output_counted: u32,
    /// Interior pixels compared (the three channels summed separately in
    /// the MAEs: per-channel mean over those pixels).
    pub interior_pixels_compared: u64,
    /// Exact interior before compression (composed in memory against the
    /// decoded source).
    pub interior_exact_before_compression: bool,
    /// Interior pixels differing from the source before compression.
    pub interior_pixels_differing_before_compression: u64,
    /// Exact interior after decoding the encoded output.
    pub interior_exact_after_decode: bool,
    /// Interior pixels differing from the source after decoding.
    pub interior_pixels_differing_after_decode: u64,
    /// Per-channel MAE of the interior after decoding (0..255).
    pub interior_mae_after_decode: f64,
    /// Maximum per-channel difference of the interior after decoding.
    pub interior_max_abs_channel_diff_after_decode: u32,
    /// Exterior pixels compared.
    pub exterior_pixels_compared: u64,
    /// Exterior differing from the source after decoding: the background
    /// really changed (full count in the synthetic material).
    pub exterior_pixels_differing_from_source_after_decode: u64,
    /// Per-channel MAE of the exterior against the source after decoding.
    pub exterior_mae_vs_source_after_decode: f64,
    /// Exterior faithful to the new background after decoding.
    pub exterior_exact_vs_background_after_decode: bool,
    /// Exterior pixels differing from the new background after decoding.
    pub exterior_pixels_differing_from_background_after_decode: u64,
    /// Per-channel MAE of the exterior against the background after decoding.
    pub exterior_mae_vs_background_after_decode: f64,
    /// Measurable background change happened (some exterior pixel differs).
    pub background_changed: bool,
    /// Mask content-alignment check.
    pub alignment: AlignmentCheck,
}

/// Local composition report: always cites source material provenance
/// and license, the applied correspondence with its numbers and the
/// region verification. The artifact is internal
/// (`composicion_local_interna`): leaving to the exterior requires the
/// export operation and its permission.
#[derive(Clone, Debug, Serialize)]
pub struct CompositionReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Artifact classification: always internal locally.
    pub classification: &'static str,
    /// Whether the material's license authorizes external use (the local
    /// composition exists anyway, marked internal).
    pub external_export_authorized: bool,
    /// Measured source material, with provenance and license.
    pub source: MeasuredMaterial,
    /// Blake3 hash of the source before composing.
    pub source_blake3_before: String,
    /// Blake3 hash of the source after composing.
    pub source_blake3_after: String,
    /// The original stayed intact (identical hashes).
    pub original_intact: bool,
    /// Measured provided mask.
    pub mask: MeasuredClip,
    /// Measured new background.
    pub background: MeasuredClip,
    /// Width of the composition in pixels.
    pub width: u32,
    /// Height of the composition in pixels.
    pub height: u32,
    /// Numerator of the output rate.
    pub output_fps_num: u32,
    /// Denominator of the output rate.
    pub output_fps_den: u32,
    /// Codec of the losslessly encoded output (`h264` RGB).
    pub output_codec_name: String,
    /// Only the name of the published composite clip.
    pub output_file_name: String,
    /// Blake3 hash of the published composite clip.
    pub output_blake3: String,
    /// Only the name of the sidecar report published next to the clip.
    pub sidecar_file_name: String,
    /// Applied frame-by-frame correspondence.
    pub correspondence: CorrespondenceRecord,
    /// Region verification with counts and MAE.
    pub verification: Verification,
    /// Path of the composite clip for the export operation;
    /// not in the JSON (no machine paths in reports).
    #[serde(skip)]
    pub output_path: PathBuf,
}

/// Composition sidecar report: `<destination>.entorno.json`.
fn composition_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.entorno.json")),
        None => dest.with_extension("entorno.json"),
    }
}

/// Export sidecar report: `<destination>.entorno-export.json`.
fn export_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.entorno-export.json")),
        None => dest.with_extension("entorno-export.json"),
    }
}

/// Copy to a new destination with no partials (SAI-040): copy onto a
/// temporary in the same directory and publication by link
/// (`crate::publish`), so a mid-copy failure leaves no incomplete copy
/// occupying the final name.
fn copy_create_new(src: &Path, dest: &Path) -> Result<(), EnvironmentError> {
    let mut input = fs::File::open(src)
        .map_err(|e| io_err(format!("Cannot read {} to copy it: {e}", src.display())))?;
    crate::publish::publish_new(dest, |out| {
        std::io::copy(&mut input, out)?;
        Ok(())
    })
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            EnvironmentError::new(
                DESTINATION_EXISTS,
                format!(
                    "The destination {} already exists and is not touched",
                    dest.display()
                ),
            )
        } else {
            io_err(format!("Writing {}: {e}", dest.display()))
        }
    })
}

/// Publishes a JSON report to a new destination with no partials
/// (SAI-040, via `crate::publish`): a mid-write failure removes the
/// temporary and never leaves a broken report occupying the name.
fn write_json_create_new(path: &Path, value: &impl Serialize) -> Result<(), EnvironmentError> {
    crate::publish::publish_new(path, |out| {
        serde_json::to_writer_pretty(&mut *out, value).map_err(std::io::Error::from)?;
        out.write_all(b"\n")
    })
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            EnvironmentError::new(
                DESTINATION_EXISTS,
                format!(
                    "The report {} already exists and is not touched",
                    path.display()
                ),
            )
        } else {
            io_err(format!("Writing {}: {e}", path.display()))
        }
    })
}

/// Encodes raw RGB frames to a lossless MP4 (`libx264rgb`, qp 0):
/// decoding it reproduces the composed pixels as is, with no drift
/// to declare.
#[allow(clippy::too_many_arguments)]
fn encode_rgb_frames(
    frames: &[Vec<u8>],
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    dest: &Path,
) -> Result<(), EnvironmentError> {
    let rate = format!("{fps_num}/{}", fps_den.max(1));
    let size = format!("{width}x{height}");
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
            &size,
            "-framerate",
            &rate,
            "-i",
            "-",
            "-c:v",
            "libx264rgb",
            "-qp",
            "0",
            "-pix_fmt",
            "gbrp",
            "-r",
            &rate,
        ])
        .arg(dest)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            EnvironmentError::new(
                DECODER_UNAVAILABLE,
                format!("Cannot launch the external encoder: {e}"),
            )
        })?;
    {
        let mut stdin = child.stdin.take().expect("encoder stdin");
        for frame in frames {
            if let Err(e) = stdin.write_all(frame) {
                let _ = child.kill();
                return Err(EnvironmentError::new(
                    ENCODER_FAILED,
                    format!("The encoder closed its input early: {e}"),
                ));
            }
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| io_err(format!("Waiting for the external encoder: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        return Err(EnvironmentError::new(
            ENCODER_FAILED,
            format!(
                "The lossless encoder failed: {}",
                tail.iter().rev().cloned().collect::<Vec<_>>().join(" | ")
            ),
        ));
    }
    Ok(())
}

/// Encodes the composite, reverifies it by decoding and only then
/// publishes clip and report to new destinations. The temporary lives
/// next to the destination and the caller always removes it.
#[allow(clippy::too_many_arguments)]
fn encode_verify_publish(
    composed: &[Vec<u8>],
    before: &RegionStats,
    source_path: &Path,
    source_before: &str,
    source_measured: MeasuredMaterial,
    mask_measured: MeasuredClip,
    background_measured: MeasuredClip,
    source_frames: &[Vec<u8>],
    background_frames: &[Vec<u8>],
    mask_frames: &[Vec<u8>],
    record: CorrespondenceRecord,
    alignment: AlignmentCheck,
    dest: &Path,
    sidecar_path: &Path,
    output_fps_num: u32,
    output_fps_den: u32,
    tmp_clip: &Path,
) -> Result<CompositionReport, EnvironmentError> {
    if before.interior_not_source != 0 {
        return Err(EnvironmentError::new(
            INTERIOR_NOT_PRESERVED,
            format!(
                "The in-memory composition already differs from the source in {} interior pixels",
                before.interior_not_source
            ),
        ));
    }
    encode_rgb_frames(
        composed,
        source_measured.width,
        source_measured.height,
        output_fps_num,
        output_fps_den.max(1),
        tmp_clip,
    )?;
    let probed = probe_clip(tmp_clip)?;
    if probed.width != source_measured.width
        || probed.height != source_measured.height
        || !same_rate(
            probed.fps_num,
            probed.fps_den,
            output_fps_num,
            output_fps_den,
        )
    {
        return Err(EnvironmentError::new(
            ENCODER_FAILED,
            format!(
                "The encoded output does not match the composite: {}x{} at {} against {}x{} at {}",
                probed.width,
                probed.height,
                rate_text(probed.fps_num, probed.fps_den),
                source_measured.width,
                source_measured.height,
                rate_text(output_fps_num, output_fps_den)
            ),
        ));
    }
    let decoded = decode_frames(tmp_clip, probed.width, probed.height, "rgb24", "the output")?;
    if decoded.len() != record.entries.len() {
        return Err(EnvironmentError::new(
            ENCODER_FAILED,
            format!(
                "The encoded output has {} frames and the correspondence {}",
                decoded.len(),
                record.entries.len()
            ),
        ));
    }
    let after = region_stats(
        &decoded,
        source_frames,
        background_frames,
        mask_frames,
        &record,
    );
    if after.interior_not_source != 0 {
        return Err(EnvironmentError::new(
            INTERIOR_NOT_PRESERVED,
            format!(
                "After decoding the output, {} interior pixels differ from the source \
                 (per-channel MAE {:.6}, maximum {}): the declared lossless encoding was not met",
                after.interior_not_source,
                mae(after.interior_abs_sum_vs_source, after.interior_pixels),
                after.interior_max_abs_vs_source
            ),
        ));
    }
    if after.exterior_not_background != 0 {
        return Err(EnvironmentError::new(
            ENCODER_FAILED,
            format!(
                "After decoding the output, {} exterior pixels differ from the new background \
                 (per-channel MAE {:.6}): the declared lossless encoding was not met",
                after.exterior_not_background,
                mae(after.exterior_abs_sum_vs_background, after.exterior_pixels)
            ),
        ));
    }
    let (source_after, _) = hash_file(source_path)?;
    if source_after != source_before {
        return Err(EnvironmentError::new(
            HASH_MISMATCH,
            "The source changed during composition: its final hash does not match the initial one",
        ));
    }
    let (output_blake3, _) = hash_file(tmp_clip)?;
    let report = CompositionReport {
        schema: COMPOSITION_SCHEMA,
        classification: LOCAL_CLASSIFICATION,
        external_export_authorized: source_measured.external_authorized(),
        source: source_measured,
        source_blake3_before: source_before.to_string(),
        source_blake3_after: source_after.clone(),
        original_intact: source_after == source_before,
        mask: mask_measured,
        background: background_measured,
        width: probed.width,
        height: probed.height,
        output_fps_num,
        output_fps_den: output_fps_den.max(1),
        output_codec_name: probed.codec_name.clone(),
        output_file_name: file_name(dest),
        output_blake3,
        sidecar_file_name: file_name(sidecar_path),
        correspondence: record,
        verification: Verification {
            frames_output_counted: decoded.len() as u32,
            interior_pixels_compared: after.interior_pixels,
            interior_exact_before_compression: before.interior_not_source == 0,
            interior_pixels_differing_before_compression: before.interior_not_source,
            interior_exact_after_decode: after.interior_not_source == 0,
            interior_pixels_differing_after_decode: after.interior_not_source,
            interior_mae_after_decode: mae(after.interior_abs_sum_vs_source, after.interior_pixels),
            interior_max_abs_channel_diff_after_decode: after.interior_max_abs_vs_source,
            exterior_pixels_compared: after.exterior_pixels,
            exterior_pixels_differing_from_source_after_decode: after.exterior_not_source,
            exterior_mae_vs_source_after_decode: mae(
                after.exterior_abs_sum_vs_source,
                after.exterior_pixels,
            ),
            exterior_exact_vs_background_after_decode: after.exterior_not_background == 0,
            exterior_pixels_differing_from_background_after_decode: after.exterior_not_background,
            exterior_mae_vs_background_after_decode: mae(
                after.exterior_abs_sum_vs_background,
                after.exterior_pixels,
            ),
            background_changed: after.exterior_not_source > 0,
            alignment,
        },
        output_path: dest.to_path_buf(),
    };
    copy_create_new(tmp_clip, dest)?;
    if let Err(e) = write_json_create_new(sidecar_path, &report) {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    Ok(report)
}

impl MeasuredMaterial {
    fn external_authorized(&self) -> bool {
        self.license.as_ref().is_some_and(|l| l.allows_external_use)
    }
}

/// Composes locally keeping the source's opaque interior (defined by the
/// provided mask) over a new background. Reads source, mask and
/// background; never writes them. Publishes the composite clip and its
/// report to new destinations, verified before publishing (exact
/// interior before compression and after decoding, exterior faithful to
/// the background, count and synchrony per the correspondence). Every
/// rejection names what clashes with what and leaves no output file.
/// no deja fichero de salida.
pub fn compose(
    source: &Material,
    mask_path: &Path,
    background_path: &Path,
    dest: &Path,
    output_fps_num: u32,
    output_fps_den: u32,
    correspondence: Option<&TemporalCorrespondence>,
) -> Result<CompositionReport, EnvironmentError> {
    source.validate()?;
    if output_fps_num == 0 || output_fps_den == 0 {
        return Err(invalid("The output rate must be positive"));
    }
    if dest.exists() {
        return Err(EnvironmentError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination {} already exists and is not touched",
                dest.display()
            ),
        ));
    }
    let sidecar_path = composition_path_for(dest);
    if sidecar_path.exists() {
        return Err(EnvironmentError::new(
            DESTINATION_EXISTS,
            format!(
                "The report {} already exists and is not touched",
                sidecar_path.display()
            ),
        ));
    }
    for (label, path) in [
        ("The source", source.path.as_path()),
        ("The mask", mask_path),
        ("The background", background_path),
    ] {
        if !path.is_file() {
            return Err(invalid(format!("{label} {} is not a file", path.display())));
        }
    }
    let (source_before, source_bytes) = hash_file(&source.path)?;
    let source_probed = probe_clip(&source.path)?;
    let (width, height) = (source_probed.width, source_probed.height);
    let source_frames = decode_frames(&source.path, width, height, "rgb24", "the source")?;
    let source_measured = MeasuredMaterial {
        file_name: file_name(&source.path),
        blake3: source_before.clone(),
        bytes: source_bytes,
        width,
        height,
        fps_num: source_probed.fps_num,
        fps_den: source_probed.fps_den,
        frames_counted: source_frames.len() as u32,
        provenance: source.provenance.clone(),
        license: source.license.clone(),
    };
    let mask_probed = probe_clip(mask_path)?;
    if mask_probed.width != width || mask_probed.height != height {
        return Err(EnvironmentError::new(
            MASK_GEOMETRY_MISMATCH,
            format!(
                "The mask measures {}x{} and the source {}x{}: different geometries",
                mask_probed.width, mask_probed.height, width, height
            ),
        ));
    }
    let mask_frames = decode_frames(mask_path, width, height, "gray", "the mask")?;
    let mask_measured = measured_clip(mask_path, &mask_probed, mask_frames.len() as u32)?;
    let background_probed = probe_clip(background_path)?;
    if background_probed.width != width || background_probed.height != height {
        return Err(EnvironmentError::new(
            BACKGROUND_GEOMETRY_MISMATCH,
            format!(
                "The background measures {}x{} and the source {}x{}: different geometries",
                background_probed.width, background_probed.height, width, height
            ),
        ));
    }
    let background_frames =
        decode_frames(background_path, width, height, "rgb24", "the background")?;
    let background_measured = measured_clip(
        background_path,
        &background_probed,
        background_frames.len() as u32,
    )?;
    let record = resolve_correspondence(
        &source_measured,
        &mask_measured,
        &background_measured,
        output_fps_num,
        output_fps_den,
        correspondence,
    )?;
    let alignment = check_mask_alignment(&record, &source_frames, &mask_frames, width, height)?;
    // In-memory composition, pixel by pixel: opaque interior of the
    // source, exterior of the background. Exact before compression by
    // construction; the verification below measures it equally.
    let mut composed: Vec<Vec<u8>> = Vec::with_capacity(record.entries.len());
    for entry in &record.entries {
        let source_frame = &source_frames[entry.source_frame as usize];
        let background_frame = &background_frames[entry.background_frame as usize];
        let mask_frame = &mask_frames[entry.mask_frame as usize];
        let mut out = vec![0u8; source_frame.len()];
        for (pixel, &mask_value) in mask_frame.iter().enumerate() {
            let chosen = if mask_value >= MASK_INTERIOR_THRESHOLD {
                source_frame
            } else {
                background_frame
            };
            let at = pixel * 3;
            out[at..at + 3].copy_from_slice(&chosen[at..at + 3]);
        }
        composed.push(out);
    }
    let before = region_stats(
        &composed,
        &source_frames,
        &background_frames,
        &mask_frames,
        &record,
    );
    let dest_dir = dest
        .parent()
        .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf);
    let mut tmp_dir: Option<PathBuf> = None;
    for i in 0..1000u32 {
        let candidate = dest_dir.join(format!(".environment-tmp-{}-{i}", std::process::id()));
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
    let tmp_clip = tmp_dir.join("composite.mp4");
    let outcome = encode_verify_publish(
        &composed,
        &before,
        &source.path,
        &source_before,
        source_measured,
        mask_measured,
        background_measured,
        &source_frames,
        &background_frames,
        &mask_frames,
        record,
        alignment,
        dest,
        &sidecar_path,
        output_fps_num,
        output_fps_den,
        &tmp_clip,
    );
    let _ = fs::remove_dir_all(&tmp_dir);
    outcome
}

/// External-use export report: cites source material provenance and
/// license as registered in the composition, with the composite's
/// and the copy's hashes.
#[derive(Clone, Debug, Serialize)]
pub struct ExternalExportReport {
    /// Identifier of the report schema.
    pub schema: &'static str,
    /// Artifact classification: external export.
    pub classification: &'static str,
    /// Only the source material file name.
    pub source_file_name: String,
    /// Declared provenance of the material.
    pub provenance: Provenance,
    /// Registered license authorizing this export.
    pub license: License,
    /// Only the name of the locally composed clip.
    pub composition_file_name: String,
    /// Blake3 hash of the exported composite clip.
    pub composition_blake3: String,
    /// Only the exported file name.
    pub exported_file_name: String,
    /// Blake3 hash of the exported file (the same copy).
    pub exported_blake3: String,
    /// Frames counted by decoding the exported copy.
    pub frames_counted: u32,
    /// Width of the exported material in pixels.
    pub width: u32,
    /// Height of the exported material in pixels.
    pub height: u32,
    /// Numerator of the exported material's rate.
    pub fps_num: u32,
    /// Denominator of the exported material's rate.
    pub fps_den: u32,
    /// Only the name of the published sidecar report.
    pub sidecar_file_name: String,
}

/// Exports the composite for external use if the material's registered
/// license authorizes it. With no license, or local-only permission, it
/// refuses with reason and creates no file. With authorization, it
/// verifies the composite's hash, copies to a new destination
/// (`create_new`), counts the copy's frames with `received`'s method
/// and publishes the report citing provenance and license.
/// procedencia y licencia.
pub fn export_for_external_use(
    report: &CompositionReport,
    dest: &Path,
) -> Result<ExternalExportReport, EnvironmentError> {
    let Some(license) = &report.source.license else {
        return Err(EnvironmentError::new(
            EXTERNAL_EXPORT_NOT_AUTHORIZED,
            format!(
                "The source {} has no registered license/authorization: \
                 external-use export is disabled; \
                 the composition stays for internal local use only",
                report.source.file_name
            ),
        ));
    };
    if !license.allows_external_use {
        return Err(EnvironmentError::new(
            EXTERNAL_EXPORT_NOT_AUTHORIZED,
            format!(
                "The registered license of the source {} (\"{}\", declared by {}) \
                 does not authorize external use: export is disabled; \
                 the composition stays for internal local use only",
                report.source.file_name, license.license, license.declared_by
            ),
        ));
    }
    if dest.exists() {
        return Err(EnvironmentError::new(
            DESTINATION_EXISTS,
            format!(
                "The destination {} already exists and is not touched",
                dest.display()
            ),
        ));
    }
    let sidecar_path = export_path_for(dest);
    if sidecar_path.exists() {
        return Err(EnvironmentError::new(
            DESTINATION_EXISTS,
            format!(
                "The report {} already exists and is not touched",
                sidecar_path.display()
            ),
        ));
    }
    if !report.output_path.is_file() {
        return Err(invalid(format!(
            "The composite {} is not a file: there is nothing to export",
            report.output_path.display()
        )));
    }
    let (composition_hash, _) = hash_file(&report.output_path)?;
    if composition_hash != report.output_blake3 {
        return Err(EnvironmentError::new(
            HASH_MISMATCH,
            format!(
                "The composite {} no longer matches its report's hash ({})",
                report.output_file_name, report.output_blake3
            ),
        ));
    }
    copy_create_new(&report.output_path, dest)?;
    let rollback = |e: EnvironmentError| {
        let _ = fs::remove_file(dest);
        e
    };
    let (exported_blake3, _) = hash_file(dest).map_err(rollback)?;
    if exported_blake3 != report.output_blake3 {
        return Err(rollback(EnvironmentError::new(
            HASH_MISMATCH,
            "The exported copy does not match the composite's hash",
        )));
    }
    let counted = received::frame_fingerprints(dest)
        .map_err(|e| rollback(from_received(e)))?
        .len() as u32;
    if counted != report.verification.frames_output_counted {
        return Err(rollback(EnvironmentError::new(
            ENCODER_FAILED,
            format!(
                "The exported copy has {counted} frames and the composite {}",
                report.verification.frames_output_counted
            ),
        )));
    }
    let exported = ExternalExportReport {
        schema: EXPORT_SCHEMA,
        classification: EXTERNAL_CLASSIFICATION,
        source_file_name: report.source.file_name.clone(),
        provenance: report.source.provenance.clone(),
        license: license.clone(),
        composition_file_name: report.output_file_name.clone(),
        composition_blake3: report.output_blake3.clone(),
        exported_file_name: file_name(dest),
        exported_blake3,
        frames_counted: counted,
        width: report.width,
        height: report.height,
        fps_num: report.output_fps_num,
        fps_den: report.output_fps_den,
        sidecar_file_name: file_name(&sidecar_path),
    };
    if let Err(e) = write_json_create_new(&sidecar_path, &exported) {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    Ok(exported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    /// Test temporary inside the worktree (under `target/`, ignored by
    /// git): `/tmp` is not touched and on scope close the folder is
    /// always removed, also if an assertion fails.
    struct TestDir {
        path: PathBuf,
    }
    impl TestDir {
        fn new(name: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::SeqCst);
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("sai030-{name}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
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

    const W: u32 = 192;
    const H: u32 = 96;
    const SUBJ_W: u32 = 48;
    const SUBJ_H: u32 = 36;
    const SUBJ_Y: u32 = 30;

    /// X of the subject rectangle in its own frame `index`: it shifts
    /// 1 px per frame, so a mask offset reads as center pixels.
    fn subj_x(index: usize) -> u32 {
        8 + index as u32
    }

    /// Synthetic source: uniform gray background and a moving subject
    /// rectangle with its own pattern over it.
    fn source_frame(index: usize) -> Vec<u8> {
        let mut frame = vec![0u8; (W * H * 3) as usize];
        for y in 0..H {
            for x in 0..W {
                let at = ((y * W + x) * 3) as usize;
                if (subj_x(index)..subj_x(index) + SUBJ_W).contains(&x)
                    && (SUBJ_Y..SUBJ_Y + SUBJ_H).contains(&y)
                {
                    frame[at] = (200 + (x + index as u32) % 30) as u8;
                    frame[at + 1] = (70 + (2 * y + index as u32) % 40) as u8;
                    frame[at + 2] = (50 + (x + y) % 30) as u8;
                } else {
                    frame[at] = 32;
                    frame[at + 1] = 32;
                    frame[at + 2] = 32;
                }
            }
        }
        frame
    }

    fn source_frames(count: usize) -> Vec<Vec<u8>> {
        (0..count).map(source_frame).collect()
    }

    /// Provided mask: exact white over the subject (with the `shift`
    /// displacement if requested), black outside.
    fn mask_frame(index: usize, shift: i64, count: usize) -> Vec<u8> {
        let effective = (index as i64 + shift).clamp(0, count.saturating_sub(1) as i64) as usize;
        let mut frame = vec![0u8; (W * H * 3) as usize];
        for y in SUBJ_Y..SUBJ_Y + SUBJ_H {
            for x in subj_x(effective)..subj_x(effective) + SUBJ_W {
                let at = ((y * W + x) * 3) as usize;
                frame[at] = 255;
                frame[at + 1] = 255;
                frame[at + 2] = 255;
            }
        }
        frame
    }

    fn mask_frames(count: usize, shift: i64) -> Vec<Vec<u8>> {
        (0..count).map(|i| mask_frame(i, shift, count)).collect()
    }

    /// New background: teal with per-pixel and per-time variation,
    /// different from the source in every exterior pixel.
    fn background_frame(index: usize) -> Vec<u8> {
        let mut frame = vec![0u8; (W * H * 3) as usize];
        for y in 0..H {
            for x in 0..W {
                let at = ((y * W + x) * 3) as usize;
                frame[at] = (30 + x % 20) as u8;
                frame[at + 1] = (140 + (x + index as u32) % 30) as u8;
                frame[at + 2] = (200 + y % 20) as u8;
            }
        }
        frame
    }

    fn background_frames(count: usize) -> Vec<Vec<u8>> {
        (0..count).map(background_frame).collect()
    }

    /// Writes RGB frames as lossless MP4 with real FFmpeg.
    fn write_video(path: &Path, frames: &[Vec<u8>], width: u32, height: u32, fps: u32) {
        let rate = fps.to_string();
        let size = format!("{width}x{height}");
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
                &size,
                "-r",
                &rate,
                "-i",
                "-",
                "-c:v",
                "libx264rgb",
                "-qp",
                "0",
                "-pix_fmt",
                "gbrp",
                "-r",
                &rate,
            ])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            for frame in frames {
                stdin.write_all(frame).unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "ffmpeg writing {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn hash_of(path: &Path) -> String {
        hash_file(path).unwrap().0
    }

    fn read_json(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn license_local() -> License {
        License {
            license: "own-synthetic; local use only".to_string(),
            allows_external_use: false,
            declared_by: "prueba-sai030".to_string(),
        }
    }

    fn license_external() -> License {
        License {
            license: "own-synthetic; external use allowed".to_string(),
            allows_external_use: true,
            declared_by: "prueba-sai030".to_string(),
        }
    }

    fn material(path: &Path, license: Option<License>) -> Material {
        Material::new(
            path,
            Provenance {
                origin: "own-synthetic-sai030".to_string(),
                declared_by: "prueba-sai030".to_string(),
            },
            license,
        )
        .unwrap()
    }

    /// Independent oracle of the report: decodes the output and compares
    /// it pixel by pixel against the arrays generated by the test
    /// (interior against the generated source, exterior against the
    /// generated background), with the table's index ruling.
    fn assert_output_pixels(
        dest: &Path,
        source: &[Vec<u8>],
        background: &[Vec<u8>],
        mapping: &[usize],
    ) {
        let decoded = decode_frames(dest, W, H, "rgb24", "the output (test)").unwrap();
        assert_eq!(decoded.len(), mapping.len(), "decoded output count");
        for (position, &source_index) in mapping.iter().enumerate() {
            for y in 0..H {
                for x in 0..W {
                    let at = ((y * W + x) * 3) as usize;
                    let interior = (subj_x(source_index)..subj_x(source_index) + SUBJ_W)
                        .contains(&x)
                        && (SUBJ_Y..SUBJ_Y + SUBJ_H).contains(&y);
                    let expected = if interior {
                        &source[source_index][at..at + 3]
                    } else {
                        &background[source_index][at..at + 3]
                    };
                    assert_eq!(
                        &decoded[position][at..at + 3],
                        expected,
                        "output F{position} pixel ({x},{y}) interior={interior}"
                    );
                }
            }
        }
    }

    /// Happy AC1+AC3: 72 frames at 24 fps with identity synchrony, exact
    /// opaque interior before compression and after decoding the lossless
    /// output, background changed in every exterior pixel and faithful to
    /// the new background, provenance and license cited, and all three
    /// inputs intact.
    #[test]
    fn ac1_exact_interior_changed_background_72_at_24fps() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac1");
        let source_path = dir.path.join("source.mp4");
        let mask_path = dir.path.join("mask.mp4");
        let background_path = dir.path.join("background.mp4");
        let source = source_frames(72);
        let background = background_frames(72);
        write_video(&source_path, &source, W, H, 24);
        write_video(&mask_path, &mask_frames(72, 0), W, H, 24);
        write_video(&background_path, &background, W, H, 24);
        let hashes_before = (
            hash_of(&source_path),
            hash_of(&mask_path),
            hash_of(&background_path),
        );
        let mat = material(&source_path, Some(license_local()));
        let measured = measure_material(&mat).unwrap();
        assert_eq!(measured.frames_counted, 72);
        assert_eq!((measured.width, measured.height), (W, H));
        assert_eq!((measured.fps_num, measured.fps_den), (24, 1));
        assert_eq!(measured.provenance.origin, "own-synthetic-sai030");
        assert_eq!(
            measured.license.as_ref().unwrap().license,
            "own-synthetic; local use only"
        );

        let dest = dir.path.join("composite.mp4");
        let report = compose(&mat, &mask_path, &background_path, &dest, 24, 1, None).unwrap();
        assert_eq!(report.schema, COMPOSITION_SCHEMA);
        assert_eq!(report.classification, LOCAL_CLASSIFICATION);
        assert!(!report.external_export_authorized);
        assert!(report.original_intact);
        assert_eq!(report.source_blake3_before, hashes_before.0);
        assert_eq!(report.source_blake3_after, hashes_before.0);
        assert_eq!(report.output_codec_name, "h264");
        assert_eq!(report.correspondence.kind, "identity");
        assert_eq!(report.correspondence.entries.len(), 72);
        for (i, entry) in report.correspondence.entries.iter().enumerate() {
            let i = i as u32;
            assert_eq!(entry.output_frame, i);
            assert_eq!(entry.source_frame, i);
            assert_eq!(entry.mask_frame, i);
            assert_eq!(entry.background_frame, i);
            assert_eq!(entry.output_time_seconds, f64::from(i) / 24.0);
            assert_eq!(entry.source_time_seconds, f64::from(i) / 24.0);
        }
        let v = &report.verification;
        assert_eq!(v.frames_output_counted, 72);
        assert_eq!(v.interior_pixels_compared, 72 * u64::from(SUBJ_W * SUBJ_H));
        assert!(v.interior_exact_before_compression);
        assert_eq!(v.interior_pixels_differing_before_compression, 0);
        assert!(v.interior_exact_after_decode);
        assert_eq!(v.interior_pixels_differing_after_decode, 0);
        assert_eq!(v.interior_mae_after_decode, 0.0);
        assert_eq!(v.interior_max_abs_channel_diff_after_decode, 0);
        let exterior = 72 * (u64::from(W * H) - u64::from(SUBJ_W * SUBJ_H));
        assert_eq!(v.exterior_pixels_compared, exterior);
        assert_eq!(
            v.exterior_pixels_differing_from_source_after_decode,
            exterior
        );
        assert!(v.exterior_mae_vs_source_after_decode > 50.0);
        assert!(v.exterior_exact_vs_background_after_decode);
        assert_eq!(v.exterior_pixels_differing_from_background_after_decode, 0);
        assert_eq!(v.exterior_mae_vs_background_after_decode, 0.0);
        assert!(v.background_changed);
        assert_eq!(v.alignment.status, "alineada");
        assert_eq!(v.alignment.frames_measured, 72);
        assert_eq!(
            v.alignment.mean_center_error_px_at_declared_pairing,
            Some(0.0)
        );
        assert_eq!(v.alignment.best_shift, 0);

        // Independent oracle: pixels against the generated arrays.
        let identity: Vec<usize> = (0..72).collect();
        assert_output_pixels(&dest, &source, &background, &identity);
        assert_eq!(received::frame_fingerprints(&dest).unwrap().len(), 72);

        // The sidecar report cites provenance and license.
        let sidecar = composition_path_for(&dest);
        let informe = read_json(&sidecar);
        assert_eq!(informe["schema"], COMPOSITION_SCHEMA);
        assert_eq!(informe["classification"], LOCAL_CLASSIFICATION);
        assert_eq!(informe["external_export_authorized"], false);
        assert_eq!(
            informe["source"]["provenance"]["origin"],
            "own-synthetic-sai030"
        );
        assert_eq!(
            informe["source"]["license"]["license"],
            "own-synthetic; local use only"
        );
        assert_eq!(informe["verification"]["frames_output_counted"], 72);
        assert_eq!(informe["correspondence"]["kind"], "identity");

        // Nothing read changed, and a second attempt at the same destination
        // is refused without touching the already published composite.
        assert_eq!(hash_of(&source_path), hashes_before.0);
        assert_eq!(hash_of(&mask_path), hashes_before.1);
        assert_eq!(hash_of(&background_path), hashes_before.2);
        let dest_hash = hash_of(&dest);
        let err = compose(&mat, &mask_path, &background_path, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(hash_of(&dest), dest_hash);
        assert_eq!(hash_of(&source_path), hashes_before.0);
    }

    /// AC2: mask of another duration, of another geometry and shifted in
    /// time are each rejected with their code and measure, with no output
    /// nor report, and with the original intact.
    #[test]
    fn ac2_mask_duration_geometry_and_shift_rejected() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac2");
        let source_path = dir.path.join("source.mp4");
        let background_path = dir.path.join("background.mp4");
        write_video(&source_path, &source_frames(72), W, H, 24);
        write_video(&background_path, &background_frames(72), W, H, 24);
        let source_hash = hash_of(&source_path);
        let mat = material(&source_path, Some(license_local()));

        // (a) Another duration: 60 mask frames against 72.
        let mask60 = dir.path.join("mask60.mp4");
        write_video(&mask60, &mask_frames(60, 0), W, H, 24);
        let dest = dir.path.join("output-duration.mp4");
        let err = compose(&mat, &mask60, &background_path, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, MASK_DURATION_MISMATCH, "{err}");
        assert!(err.message.contains("60 frames"), "{}", err.message);
        assert!(err.message.contains("72"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&source_path), source_hash);

        // (b) Another geometry: 96x48 mask against 192x96 source.
        let mask_geo = dir.path.join("mask-geo.mp4");
        let frames_geo: Vec<Vec<u8>> = (0..72).map(|_| vec![0u8; 96 * 48 * 3]).collect();
        write_video(&mask_geo, &frames_geo, 96, 48, 24);
        let dest = dir.path.join("salida-geometria.mp4");
        let err = compose(&mat, &mask_geo, &background_path, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, MASK_GEOMETRY_MISMATCH, "{err}");
        assert!(err.message.contains("96x48"), "{}", err.message);
        assert!(err.message.contains("192x96"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&source_path), source_hash);

        // (c) Shifted in time: mask[i] is source[i+5]'s, with the same count
        // and the same geometry; only the content gives it away, with the
        // measured shift (s=-5).
        let mask_shifted = dir.path.join("mask-desplazada.mp4");
        write_video(&mask_shifted, &mask_frames(72, 5), W, H, 24);
        let dest = dir.path.join("salida-desfase.mp4");
        let err = compose(&mat, &mask_shifted, &background_path, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, MASK_MISALIGNED, "{err}");
        assert!(err.message.contains("s=-5"), "{}", err.message);
        assert!(err.message.contains("[i+5]"), "{}", err.message);
        assert!(err.message.contains("4.79 px"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&source_path), source_hash);

        // (d) The background is also validated: another geometry and another
        // duration are rejected naming both values.
        let mask_path = dir.path.join("mask.mp4");
        write_video(&mask_path, &mask_frames(72, 0), W, H, 24);
        let background_geo = dir.path.join("background-geo.mp4");
        write_video(&background_geo, &frames_geo, 96, 48, 24);
        let dest = dir.path.join("salida-background-geo.mp4");
        let err = compose(&mat, &mask_path, &background_geo, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, BACKGROUND_GEOMETRY_MISMATCH, "{err}");
        assert!(err.message.contains("96x48"), "{}", err.message);
        assert!(err.message.contains("192x96"), "{}", err.message);
        assert!(!dest.exists());
        let background60 = dir.path.join("background60.mp4");
        write_video(&background60, &background_frames(60), W, H, 24);
        let dest = dir.path.join("salida-background60.mp4");
        let err = compose(&mat, &mask_path, &background60, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, BACKGROUND_DURATION_MISMATCH, "{err}");
        assert!(err.message.contains("60 frames"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&source_path), source_hash);
    }

    /// Declared AC2: when the content is not measurable (uniform source,
    /// no subject detectable against the corners), alignment stays
    /// `no_medible` in the report —geometry and count already validated—
    /// instead of inventing a verdict, and the composition is still
    /// verified pixel by pixel.
    #[test]
    fn ac2_alineacion_no_medible_se_declara() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac2-nomedible");
        let source_path = dir.path.join("source-flat_frames.mp4");
        let mask_path = dir.path.join("mask.mp4");
        let background_path = dir.path.join("background.mp4");
        let flat_frames: Vec<Vec<u8>> = (0..72).map(|_| vec![32u8; (W * H * 3) as usize]).collect();
        write_video(&source_path, &flat_frames, W, H, 24);
        write_video(&mask_path, &mask_frames(72, 0), W, H, 24);
        write_video(&background_path, &background_frames(72), W, H, 24);
        let source_hash = hash_of(&source_path);
        let mat = material(&source_path, Some(license_local()));
        let dest = dir.path.join("compuesto-plano.mp4");
        let report = compose(&mat, &mask_path, &background_path, &dest, 24, 1, None).unwrap();
        assert_eq!(report.verification.alignment.status, "no_medible");
        assert_eq!(report.verification.alignment.frames_measured, 0);
        assert_eq!(
            report
                .verification
                .alignment
                .mean_center_error_px_at_declared_pairing,
            None
        );
        assert!(report.verification.interior_exact_before_compression);
        assert!(report.verification.interior_exact_after_decode);
        assert!(
            report
                .verification
                .exterior_exact_vs_background_after_decode
        );
        assert_eq!(report.verification.frames_output_counted, 72);
        assert_eq!(hash_of(&source_path), source_hash);
    }

    /// Rate AC2: 30 fps inputs with no correspondence are rejected naming
    /// each rate; a fake table is rejected by its temporal error; with the
    /// explicit registered correspondence, 72 frames at 24 fps come out with
    /// the table in the report and the exact interior per mapped frame.
    /// informe y el interior exacto por fotograma mapeado.
    #[test]
    fn ac2_different_rate_requires_explicit_correspondence() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac2-tasa");
        let source_path = dir.path.join("fuente30.mp4");
        let mask_path = dir.path.join("mascara30.mp4");
        let background_path = dir.path.join("fondo30.mp4");
        let source = source_frames(90);
        let background = background_frames(90);
        write_video(&source_path, &source, W, H, 30);
        write_video(&mask_path, &mask_frames(90, 0), W, H, 30);
        write_video(&background_path, &background, W, H, 30);
        let hashes_before = (
            hash_of(&source_path),
            hash_of(&mask_path),
            hash_of(&background_path),
        );
        let mat = material(&source_path, Some(license_local()));

        // (a) With no correspondence: rejection naming the three rates.
        let dest = dir.path.join("salida-sin-correspondencia.mp4");
        let err = compose(&mat, &mask_path, &background_path, &dest, 24, 1, None).unwrap_err();
        assert_eq!(err.code, TEMPORAL_CORRESPONDENCE_REQUIRED, "{err}");
        assert!(err.message.contains("30/1 fps"), "{}", err.message);
        assert!(err.message.contains("24/1 fps"), "{}", err.message);
        assert!(err.message.contains("source"), "{}", err.message);
        assert!(err.message.contains("mask"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());
        assert_eq!(hash_of(&source_path), hashes_before.0);

        // (b) Fake table: everything to frame 0; the temporal error against
        // the output invalidates it at the second frame.
        let bogus = TemporalCorrespondence {
            declared_by: "operador-prueba-sai030".to_string(),
            reason: "tabla falsa de prueba".to_string(),
            output_fps_num: 24,
            output_fps_den: 1,
            entries: (0..72)
                .map(|i| CorrespondenceEntryInput {
                    output_frame: i,
                    source_frame: 0,
                    mask_frame: 0,
                    background_frame: 0,
                })
                .collect(),
        };
        let dest = dir.path.join("output-fake-table.mp4");
        let err = compose(
            &mat,
            &mask_path,
            &background_path,
            &dest,
            24,
            1,
            Some(&bogus),
        )
        .unwrap_err();
        assert_eq!(err.code, INVALID_CORRESPONDENCE, "{err}");
        assert!(err.message.contains("strays"), "{}", err.message);
        assert!(!dest.exists());
        assert!(!composition_path_for(&dest).exists());

        // (c) Explicit correspondence by nearest time.
        let correspondence = TemporalCorrespondence::nearest(
            "operador-prueba-sai030",
            "entradas a 30 fps para salida a 24 fps: tiempo mas cercano",
            24,
            1,
            72,
            30,
            1,
            90,
            30,
            1,
            90,
            30,
            1,
            90,
        )
        .unwrap();
        let dest = dir.path.join("composite30.mp4");
        let report = compose(
            &mat,
            &mask_path,
            &background_path,
            &dest,
            24,
            1,
            Some(&correspondence),
        )
        .unwrap();
        assert_eq!(report.correspondence.kind, "declared");
        assert_eq!(
            report.correspondence.declared_by.as_deref(),
            Some("operador-prueba-sai030")
        );
        assert_eq!(report.correspondence.entries.len(), 72);
        let at = |i: usize| &report.correspondence.entries[i];
        assert_eq!(
            (at(0).source_frame, at(0).mask_frame, at(0).background_frame),
            (0, 0, 0)
        );
        assert_eq!(at(1).source_frame, 1);
        assert_eq!(at(2).source_frame, 3);
        assert_eq!(at(3).source_frame, 4);
        assert_eq!(at(71).source_frame, 89);
        assert_eq!(at(71).mask_frame, 89);
        assert_eq!(at(71).background_frame, 89);
        assert_eq!(at(2).output_time_seconds, 2.0 / 24.0);
        assert_eq!(at(2).source_time_seconds, 3.0 / 30.0);
        let v = &report.verification;
        assert_eq!(v.frames_output_counted, 72);
        assert!(v.interior_exact_before_compression);
        assert!(v.interior_exact_after_decode);
        assert_eq!(v.interior_pixels_differing_after_decode, 0);
        assert_eq!(v.interior_mae_after_decode, 0.0);
        assert!(v.exterior_exact_vs_background_after_decode);
        assert_eq!(
            v.exterior_pixels_differing_from_source_after_decode,
            v.exterior_pixels_compared
        );
        assert_eq!(v.alignment.status, "alineada");
        assert_eq!(v.alignment.frames_measured, 72);
        assert_eq!(v.alignment.best_shift, 0);
        assert!(report.original_intact);

        // Independent oracle with the table's mapping.
        let mapping: Vec<usize> = report
            .correspondence
            .entries
            .iter()
            .map(|e| e.source_frame as usize)
            .collect();
        assert_output_pixels(&dest, &source, &background, &mapping);
        assert_eq!(received::frame_fingerprints(&dest).unwrap().len(), 72);

        let informe = read_json(&composition_path_for(&dest));
        assert_eq!(informe["correspondence"]["kind"], "declared");
        assert_eq!(
            informe["correspondence"]["declared_by"],
            "operador-prueba-sai030"
        );
        assert_eq!(informe["correspondence"]["entries"][2]["source_frame"], 3);
        assert_eq!(informe["correspondence"]["entries"][71]["source_frame"], 89);
        assert_eq!(hash_of(&source_path), hashes_before.0);
        assert_eq!(hash_of(&mask_path), hashes_before.1);
        assert_eq!(hash_of(&background_path), hashes_before.2);
    }

    /// AC3: with no registered license and with local-only license, external
    /// export is refused with no file nor report; with a license allowing
    /// external use the verified copy is published and its report cites
    /// provenance and license. The original stays intact in all three cases.
    /// original queda intacto en los tres casos.
    #[test]
    fn ac3_external_export_requires_material_authorization() {
        if !ffmpeg_present() {
            return;
        }
        let dir = TestDir::new("ac3");
        // Nobody registers material with no declared provenance.
        let sin_origen = Material::new(
            dir.path.join("source.mp4"),
            Provenance {
                origin: "  ".to_string(),
                declared_by: "prueba-sai030".to_string(),
            },
            None,
        )
        .unwrap_err();
        assert_eq!(sin_origen.code, INVALID_ARGUMENT, "{sin_origen}");
        let source_path = dir.path.join("source.mp4");
        let mask_path = dir.path.join("mask.mp4");
        let background_path = dir.path.join("background.mp4");
        write_video(&source_path, &source_frames(72), W, H, 24);
        write_video(&mask_path, &mask_frames(72, 0), W, H, 24);
        write_video(&background_path, &background_frames(72), W, H, 24);
        let source_hash = hash_of(&source_path);

        // (a) With no license: the local composition exists (internal), external
        // export does not.
        let mat_sin = material(&source_path, None);
        let dest_sin = dir.path.join("compuesto-sin-licencia.mp4");
        let report_sin = compose(
            &mat_sin,
            &mask_path,
            &background_path,
            &dest_sin,
            24,
            1,
            None,
        )
        .unwrap();
        assert!(report_sin.source.license.is_none());
        assert!(!report_sin.external_export_authorized);
        assert_eq!(report_sin.classification, LOCAL_CLASSIFICATION);
        let informe_sin = read_json(&composition_path_for(&dest_sin));
        assert!(
            informe_sin["source"].get("license").is_none(),
            "sin licencia registrada el informe no inventa ninguna: {informe_sin}"
        );
        assert_eq!(
            informe_sin["source"]["provenance"]["origin"],
            "own-synthetic-sai030"
        );
        let externa = dir.path.join("external-without.mp4");
        let err = export_for_external_use(&report_sin, &externa).unwrap_err();
        assert_eq!(err.code, EXTERNAL_EXPORT_NOT_AUTHORIZED, "{err}");
        assert!(
            err.message.contains("has no registered license"),
            "{}",
            err.message
        );
        assert!(!externa.exists());
        assert!(!export_path_for(&externa).exists());
        assert_eq!(hash_of(&source_path), source_hash);

        // (b) Local-only license: same denied destination, with the license
        // text in the reason.
        let mat_local = material(&source_path, Some(license_local()));
        let dest_local = dir.path.join("compuesto-local.mp4");
        let report_local = compose(
            &mat_local,
            &mask_path,
            &background_path,
            &dest_local,
            24,
            1,
            None,
        )
        .unwrap();
        assert!(!report_local.external_export_authorized);
        let externa = dir.path.join("external-local.mp4");
        let err = export_for_external_use(&report_local, &externa).unwrap_err();
        assert_eq!(err.code, EXTERNAL_EXPORT_NOT_AUTHORIZED, "{err}");
        assert!(err.message.contains("local use only"), "{}", err.message);
        assert!(!externa.exists());
        assert!(!export_path_for(&externa).exists());
        assert_eq!(hash_of(&source_path), source_hash);

        // (c) License with external use: verified copy and report citing the
        // material's provenance and license.
        let mat_ext = material(&source_path, Some(license_external()));
        let dest_ext = dir.path.join("compuesto-externo.mp4");
        let report_ext = compose(
            &mat_ext,
            &mask_path,
            &background_path,
            &dest_ext,
            24,
            1,
            None,
        )
        .unwrap();
        assert!(report_ext.external_export_authorized);
        let externa = dir.path.join("externa.mp4");
        let exported = export_for_external_use(&report_ext, &externa).unwrap();
        assert_eq!(exported.schema, EXPORT_SCHEMA);
        assert_eq!(exported.classification, EXTERNAL_CLASSIFICATION);
        assert_eq!(exported.frames_counted, 72);
        assert_eq!(exported.provenance.origin, "own-synthetic-sai030");
        assert_eq!(
            exported.license.license,
            "own-synthetic; external use allowed"
        );
        assert!(exported.license.allows_external_use);
        assert_eq!(exported.exported_blake3, exported.composition_blake3);
        assert_eq!(hash_of(&externa), exported.exported_blake3);
        assert_eq!(hash_of(&externa), hash_of(&dest_ext));
        let informe_ext = read_json(&export_path_for(&externa));
        assert_eq!(informe_ext["classification"], EXTERNAL_CLASSIFICATION);
        assert_eq!(informe_ext["provenance"]["origin"], "own-synthetic-sai030");
        assert_eq!(
            informe_ext["license"]["license"],
            "own-synthetic; external use allowed"
        );
        assert_eq!(informe_ext["license"]["declared_by"], "prueba-sai030");
        assert_eq!(informe_ext["frames_counted"], 72);
        assert_eq!(hash_of(&source_path), source_hash);

        // (d) Re-exporting to the same destination is refused untouched.
        let externa_hash = hash_of(&externa);
        let err = export_for_external_use(&report_ext, &externa).unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS, "{err}");
        assert_eq!(hash_of(&externa), externa_hash);
    }
}
