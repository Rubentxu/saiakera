//! MP4 guide with frame-to-shot correspondence manifest.
//!
//! The requested sequence is encoded with FFmpeg (libx264) writing to a
//! temporary file in the same directory; only when the encoder closes without
//! error is it published to the destination through the common mechanism
//! (`crate::publish`, SAI-049: synced hard link, never overwriting an existing
//! destination nor manifest). Manifest measures (cuts) come from pre-codec geometry
//! (`film::query`); never from decoded video, which only serves to compare pixels with tolerance.
use crate::film::{Film, FrameRate, Placement};
use crate::headless_encode::{
    AUDIO_ENCODER, FFMPEG_PROGRAM, FFPROBE_PROGRAM, GUIDE_ENCODER, RGB_ENCODER, ResolvedProvider,
    VERIFIER_UNAVAILABLE, probe_encoder_facts_at, probe_provider_facts_at, verify_synthetic_aac,
    verify_synthetic_guide, verify_synthetic_rgb_master,
};
use crate::operation::{OperationContext, OperationError};
use crate::planner::{Brief, Patch};
use crate::project::{
    GuideProviderProfile, LockedComponent, LockedResolution, guide_provider_profile,
    locked_ffmpeg_component, provider_pair_digest,
};
use crate::render;
use crate::scene::{H, View, W};
use crate::sound;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Identifier of the guide and its manifest schema.
pub const SCHEMA: &str = "saiakera.guide.v1";
/// Identifier of the provider resolution receipt schema
/// (SAI-214): the manifest/report record of the exact
/// provider pair and effective profile that encoded a guide.
pub const PROVIDER_RESOLUTION_SCHEMA: &str = "saiakera.provider-resolution.v1";
/// The destination or the manifest already exist and are not touched.
pub const DESTINATION_EXISTS: &str = "destination_exists";
/// The encoder cannot be launched (missing tool or no permission).
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// The encoder closed its input before receiving the whole sequence.
pub const ENCODER_CLOSED_EARLY: &str = "encoder_closed_early";
/// The encoder finished with error.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// The command arguments are not usable.
pub const INVALID_ARGUMENT: &str = "invalid_argument";
/// The scene or film does not meet the contract.
pub const INVALID_SCENE: &str = "invalid_scene";
/// The requested frame is outside the sequence.
pub const FRAME_OUT_OF_RANGE: &str = "frame_out_of_range";
/// The patch does not pass the v1 scene checks.
pub const PATCH_REJECTED: &str = "patch_rejected";
/// Input/output failure publishing the guide or manifest.
pub const IO_ERROR: &str = "io_error";
/// Byte cap of a scene, film or patch document read from disk
/// (SAI-048): mirrors the CLI boundary's 16 MiB (SAI-039). The
/// excess is rejected before parsing, with [`INPUT_TOO_LARGE`].
pub const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
/// Stable code: the input exceeds [`MAX_INPUT_BYTES`] and is
/// rejected before deserializing (same vocabulary as the CLI).
pub const INPUT_TOO_LARGE: &str = "input_too_large";

/// Guide error with stable client code.
#[derive(Debug, Clone)]
pub struct GuideError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}
impl GuideError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for GuideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl Error for GuideError {}

/// A shared-operation abort (SAI-048) surfaces with its own stable
/// code (`operation_cancelled` / `operation_budget_exceeded`); the
/// guide's temporaries are removed and nothing is published.
impl From<OperationError> for GuideError {
    fn from(e: OperationError) -> Self {
        Self::new(e.code, e.message)
    }
}

/// Reads a document bounded to `max_bytes` (SAI-048): at most one
/// byte past the limit is read and an excess is rejected with
/// [`INPUT_TOO_LARGE`] before parsing; a read failure keeps the
/// caller's input code, never the budget code.
fn read_bytes_bounded(
    path: &str,
    max_bytes: u64,
    io_code: &'static str,
) -> Result<Vec<u8>, GuideError> {
    let mut file = fs::File::open(path)
        .map_err(|e| GuideError::new(io_code, format!("No se puede leer {path}: {e}")))?;
    let mut raw = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| GuideError::new(io_code, format!("No se puede leer {path}: {e}")))?;
    if raw.len() as u64 > max_bytes {
        return Err(GuideError::new(
            INPUT_TOO_LARGE,
            format!("{path} exceeds the input maximum of {max_bytes} bytes"),
        ));
    }
    Ok(raw)
}
impl Serialize for GuideError {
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

/// Declared tolerance for comparing decoded video with pre-codec RGB pixels: mean
/// absolute error per channel, over `rgb24`.
pub const TOLERANCE_MAX_MEAN_ABS_ERROR: f64 = 8.0;
/// Declared minimum PSNR (dB) for that same comparison.
pub const TOLERANCE_MIN_PSNR_DB: f64 = 30.0;

/// Origin, identifier and destination of a finished guide.
#[derive(Clone, Debug, Serialize)]
pub struct GuideReport {
    /// Identifier of the guide schema.
    pub schema: &'static str,
    /// Path of the published MP4 guide.
    pub guide: String,
    /// Path of the published manifest.
    pub manifest: String,
    /// Kind of the origin document: `film` or `brief`.
    pub source_kind: &'static str,
    /// Identifier of the origin film or shot.
    pub source_id: String,
    /// Frames per second of the guide, v1 surface: the declared
    /// whole `fps` (0 when a film declares only `frame_rate`).
    pub fps: u16,
    /// Effective rational rate of the guide (SAI-135): the rate the
    /// encoder received, so the report clock and the container agree.
    pub frame_rate: FrameRate,
    /// Frames of the guide.
    pub frames: u32,
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Duration in seconds (`frames / fps`).
    pub duration_seconds: f64,
    /// Shots of the sequence, in output order.
    pub shots: Vec<ManifestShot>,
    /// Path of the published guide track; absent without `--sonido` (published v1 flag).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    /// Resolution receipt of the provider pair and
    /// effective profile that encoded this guide (SAI-214);
    /// the same receipt the manifest publishes.
    pub provider_resolution: ProviderResolutionReceipt,
}

/// One provider component of a resolution receipt
/// (SAI-214): path-free identity (program, verified version
/// line, size, Blake3). Never carries a host path.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderComponentReceipt {
    /// Trusted program name (`ffmpeg` or `ffprobe`).
    pub program: String,
    /// Verified `-version` line.
    pub version_line: String,
    /// File size in bytes when hashed.
    pub size_bytes: u64,
    /// Blake3 of the file bytes (64 lowercase hex).
    pub blake3_hex: String,
    /// Exact encoder provided, for the ffmpeg component.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoder: Option<String>,
}

/// Resolution receipt binding a guide to the exact provider
/// pair and effective profile that encoded it (SAI-214
/// AC4). In `locked` mode the pair is the project lock's
/// pair (`lock_digest` present) and a changed PATH cannot
/// substitute another encoder; in `path` mode it records
/// the PATH-derived pair actually used, for evidence. The
/// receipt never carries a host path or credential.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderResolutionReceipt {
    /// Receipt schema (`saiakera.provider-resolution.v1`).
    pub schema: &'static str,
    /// Guide target file name (`guide.mp4`).
    pub target: String,
    /// `locked` or `path`.
    pub mode: &'static str,
    /// Platform the resolution was made on.
    pub platform: String,
    /// Effective encode profile used.
    pub profile: GuideProviderProfile,
    /// Pair digest over profile + components.
    pub pair_digest: String,
    /// Lock fingerprint, only in `locked` mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_digest: Option<String>,
    /// Declared origin of the pair.
    pub origin: String,
    /// Observed ownership of the binaries.
    pub ownership: String,
    /// Whether a trusted artifact can restore this pair.
    pub restorable: bool,
    /// Why not, when observed-only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub non_restorable_reason: Option<String>,
    /// License text recorded for the ffmpeg component.
    pub license: String,
    /// Encoder component that ran.
    pub ffmpeg: ProviderComponentReceipt,
    /// Verified verifier component, when the pair has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ffprobe: Option<ProviderComponentReceipt>,
    /// Verifier absence/rejection status, when no verified
    /// ffprobe component exists (`absent:<reason>` or
    /// `rejected:<reason>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ffprobe_reason: Option<String>,
}

/// A shot of the sequence in the manifest.
#[derive(Clone, Debug, Serialize)]
pub struct ManifestShot {
    /// Identifier of the shot.
    pub id: String,
    /// First frame of the shot in the output.
    pub start: u32,
    /// Last frame of the shot in the output, exclusive.
    pub end: u32,
    /// Frames of the shot.
    pub frames: u32,
    /// World frame where the shot starts.
    pub world_origin: u32,
    /// World frame where the shot ends, exclusive.
    pub world_end: u32,
    /// Final travel of the shot's camera, in centimeters.
    pub camera_end_cm: u16,
}

/// Correspondence of an output frame with its shot and clocks.
#[derive(Clone, Debug, Serialize)]
pub struct FrameAttribution {
    /// Output frame (starting at 0; F59 is index 59).
    pub frame: u32,
    /// Shot it belongs to.
    pub shot: String,
    /// Frame inside the shot.
    pub local_frame: u32,
    /// World frame.
    pub world_frame: u32,
    /// Output time, in seconds.
    pub output_time: f64,
    /// World time, in seconds.
    pub world_time: f64,
}

/// Side of a cut in the manifest, with its pre-codec measure.
#[derive(Clone, Debug, Serialize)]
pub struct CutSide {
    /// Output frame.
    pub frame: u32,
    /// Shot it belongs to.
    pub shot: String,
    /// Geometric measure of the subject, computed before the codec.
    pub measurement: crate::film::ShotMeasurement,
}

/// Cut between two shots in the manifest.
#[derive(Clone, Debug, Serialize)]
pub struct ManifestCut {
    /// Identifier of the previous shot.
    pub from: String,
    /// Identifier of the next shot.
    pub to: String,
    /// Last frame of the previous shot, with its measure.
    pub before: CutSide,
    /// First frame of the next shot, with its measure.
    pub after: CutSide,
}

/// Correspondence manifest published next to the guide.
#[derive(Clone, Debug, Serialize)]
struct Manifest {
    schema: &'static str,
    source_kind: &'static str,
    source_id: String,
    fps: u16,
    frame_rate: FrameRate,
    width: usize,
    height: usize,
    frames: u32,
    duration_seconds: f64,
    codec: CodecInfo,
    /// Resolution receipt of the encoding pair (SAI-214).
    provider_resolution: ProviderResolutionReceipt,
    shots: Vec<ManifestShot>,
    frame_attribution: Vec<FrameAttribution>,
    cuts: Vec<ManifestCut>,
    measurement_note: &'static str,
    /// Sister guide track; absent without `--sonido` (v1 manifest intact).
    #[serde(skip_serializing_if = "Option::is_none")]
    sound: Option<ManifestSound>,
}

/// Guide PCM track published next to the MP4 (SAI-015, `--sonido`).
#[derive(Clone, Debug, Serialize)]
struct ManifestSound {
    /// Name of the sibling WAV file.
    track: String,
    /// Samples per second.
    sample_rate: u32,
    /// Channels.
    channels: u16,
    /// Bits per sample.
    bits_per_sample: u16,
    /// Samples per channel of the full track.
    samples_per_channel: u64,
    /// Frame → sample rounding policy.
    rounding_policy: &'static str,
    /// Events: mark at assembly frame and its onset sample.
    events: Vec<ManifestSoundEvent>,
}

#[derive(Clone, Debug, Serialize)]
struct ManifestSoundEvent {
    frame: u32,
    sample: u64,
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

/// Origin document: two-or-more-shot film, or single-shot v1 scene.
enum Source {
    Film(Film),
    Brief { brief: Brief, end_cm: u16 },
}

impl Source {
    fn kind(&self) -> &'static str {
        match self {
            Source::Film(_) => "film",
            Source::Brief { .. } => "brief",
        }
    }
    fn id(&self) -> String {
        match self {
            Source::Film(f) => f.film.to_string(),
            Source::Brief { brief, .. } => brief.shot.clone(),
        }
    }
    /// Declared whole `fps` (v1 surface): 0 for a rate-only film.
    /// Encoding and durations never consume it (SAI-135); they use
    /// [`Source::rate`].
    fn fps(&self) -> u16 {
        match self {
            Source::Film(f) => f.fps,
            Source::Brief { brief, .. } => brief.fps,
        }
    }
    /// Resolved rational rate of the whole sequence (SAI-135): a
    /// film's `frame_rate` when declared, its whole `fps` as a
    /// fraction over 1 otherwise (`Film::rate`, never 0 numerator
    /// for a validated film); a brief's whole `fps` over 1.
    fn rate(&self) -> FrameRate {
        match self {
            Source::Film(f) => f.rate(),
            Source::Brief { brief, .. } => FrameRate {
                numerator: u32::from(brief.fps.max(1)),
                denominator: 1,
            },
        }
    }
    /// Exact duration in seconds of the whole sequence at the
    /// resolved rate, through the rational clock (SAI-135).
    fn duration_seconds(&self) -> f64 {
        self.rate().time_at(u64::from(self.frames())).to_f64()
    }
    fn frames(&self) -> u32 {
        match self {
            Source::Film(f) => f.frames(),
            Source::Brief { brief, .. } => u32::from(brief.frames),
        }
    }
    fn shots(&self) -> Vec<ManifestShot> {
        match self {
            Source::Film(f) => f
                .shots
                .iter()
                .map(|s| ManifestShot {
                    id: s.id.to_string(),
                    start: u32::from(s.start),
                    end: u32::from(s.end),
                    frames: u32::from(s.end - s.start),
                    world_origin: s.world_origin,
                    // The film clock (SAI-114): under a time mapping
                    // this is the sampled interval end the shot
                    // actually reads, not the legacy identity shift.
                    world_end: s.world_interval().end,
                    camera_end_cm: s.camera_end_cm,
                })
                .collect(),
            Source::Brief { brief, end_cm } => vec![ManifestShot {
                id: brief.shot.clone(),
                start: 0,
                end: u32::from(brief.frames),
                frames: u32::from(brief.frames),
                world_origin: 0,
                world_end: u32::from(brief.frames),
                camera_end_cm: *end_cm,
            }],
        }
    }
    fn cuts(&self) -> Result<Vec<ManifestCut>, GuideError> {
        let Source::Film(f) = self else {
            return Ok(Vec::new());
        };
        let mut cuts = Vec::new();
        for pair in f.shots.windows(2) {
            let before_frame = u32::from(pair[0].end - 1);
            let after_frame = u32::from(pair[1].start);
            let before = f.query(before_frame).map_err(film_err)?;
            let after = f.query(after_frame).map_err(film_err)?;
            cuts.push(ManifestCut {
                from: pair[0].id.to_string(),
                to: pair[1].id.to_string(),
                before: CutSide {
                    frame: before_frame,
                    shot: before.shot.to_string(),
                    measurement: before.measurement,
                },
                after: CutSide {
                    frame: after_frame,
                    shot: after.shot.to_string(),
                    measurement: after.measurement,
                },
            });
        }
        Ok(cuts)
    }
    /// Rate, frames and marks for the guide track (SAI-015). A film uses its exact
    /// rational rate and, with no file, its cuts; a v1 scene uses its whole `fps` and
    /// with no file brings no marks.
    fn sound_source(
        &self,
        marks_path: Option<&Path>,
    ) -> Result<(FrameRate, u32, Vec<u32>), GuideError> {
        match self {
            Source::Film(film) => {
                let marks = match marks_path {
                    Some(path) => {
                        sound::parse_marks_file(path, film.frames()).map_err(sound_err)?
                    }
                    None => sound::cuts_marks(film),
                };
                Ok((film.rate(), film.frames(), marks))
            }
            Source::Brief { brief, .. } => {
                let frames = u32::from(brief.frames);
                let marks = match marks_path {
                    Some(path) => sound::parse_marks_file(path, frames).map_err(sound_err)?,
                    None => Vec::new(),
                };
                Ok((self.rate(), frames, marks))
            }
        }
    }
}

fn film_err(e: crate::film::FilmError) -> GuideError {
    GuideError::new(e.code, e.message)
}

fn sound_err(e: sound::SoundError) -> GuideError {
    GuideError::new(e.code, e.message)
}

/// Sister track of the guide: `guia.mp4` → `guia.sound.wav`.
fn sound_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.sound.wav")),
        None => dest.with_extension("sound.wav"),
    }
}

/// View of an assembly frame: the film clock itself (SAI-114).
/// Delegating to `Film::view_of` keeps the camera endpoint on the
/// local clock and the subject on the world clock at the declared
/// rational rate, with the world frame untruncated; the previous
/// replica narrowed it through `u16` and the whole `fps`.
fn film_view(film: &Film, p: &Placement) -> View {
    film.view_of(p)
}

/// Planned frame: view and correspondence already resolved.
struct Planned {
    attribution: FrameAttribution,
    view: View,
}

fn planned_at(source: &Source, frame: u32) -> Result<Planned, GuideError> {
    let fps = f64::from(source.fps());
    match source {
        Source::Film(f) => {
            let p = f.locate(frame).map_err(film_err)?;
            let view = film_view(f, &p);
            Ok(Planned {
                attribution: FrameAttribution {
                    frame,
                    shot: p.shot.id.to_string(),
                    local_frame: u32::from(p.local_frame),
                    world_frame: p.world_frame,
                    // The film clock (SAI-114): exact rational times
                    // at the declared rate; for a legacy `fps`-only
                    // film both coincide with the whole-rate reading.
                    output_time: f.time_at_frame(u64::from(frame)).to_f64(),
                    world_time: f.time_at_world_frame(u64::from(p.world_frame)).to_f64(),
                },
                view,
            })
        }
        Source::Brief { brief, end_cm } => {
            if frame >= u32::from(brief.frames) {
                return Err(GuideError::new(
                    FRAME_OUT_OF_RANGE,
                    format!(
                        "Frame {frame} is outside the sequence of {} frames",
                        brief.frames
                    ),
                ));
            }
            let view = brief.view(frame as u16, *end_cm);
            Ok(Planned {
                attribution: FrameAttribution {
                    frame,
                    shot: brief.shot.clone(),
                    local_frame: frame,
                    world_frame: frame,
                    output_time: f64::from(frame) / fps,
                    world_time: f64::from(frame) / fps,
                },
                view,
            })
        }
    }
}

/// Reads the origin document. A film is recognized by its `shots` key; any other
/// document is read as a single-shot v1 scene, with the same patch semantics as `rgb`
/// (must pass the rules).
#[allow(dead_code)]
fn load_source(path: &str, patch: Option<&str>) -> Result<Source, GuideError> {
    load_source_with_ctx(path, patch, &OperationContext::unlimited())
}

/// Like [`load_source`], reading both documents bounded (SAI-048)
/// and consulting the shared context for the v1 patch sweep: an
/// abort loads no source and encodes nothing.
fn load_source_with_ctx(
    path: &str,
    patch: Option<&str>,
    ctx: &OperationContext,
) -> Result<Source, GuideError> {
    let raw = read_bytes_bounded(path, MAX_INPUT_BYTES, INVALID_SCENE)?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        GuideError::new(
            INVALID_SCENE,
            format!("The document does not meet the contract: {e}"),
        )
    })?;
    if value.get("shots").is_some() {
        if patch.is_some() {
            return Err(GuideError::new(
                INVALID_ARGUMENT,
                "The patch only applies to a v1 scene; a film already declares each shot's camera",
            ));
        }
        let film: Film = serde_json::from_value(value).map_err(|e| {
            GuideError::new(
                INVALID_SCENE,
                format!("The film does not meet the contract: {e}"),
            )
        })?;
        film.validate().map_err(film_err)?;
        return Ok(Source::Film(film));
    }
    let brief: Brief = serde_json::from_value(value).map_err(|e| {
        GuideError::new(
            INVALID_SCENE,
            format!("The scene does not meet the contract: {e}"),
        )
    })?;
    brief
        .validate()
        .map_err(|e| GuideError::new(INVALID_SCENE, e))?;
    let end_cm = match patch {
        None => brief.camera_end_cm,
        Some(patch_path) => {
            let raw = read_bytes_bounded(patch_path, MAX_INPUT_BYTES, INVALID_SCENE)?;
            let patch: Patch = serde_json::from_slice(&raw).map_err(|e| {
                GuideError::new(
                    INVALID_SCENE,
                    format!("The patch does not meet the contract: {e}"),
                )
            })?;
            let evaluation = match brief.check_with_ctx(&patch, None, ctx) {
                Ok(Ok(evaluation)) => evaluation,
                Ok(Err(message)) => return Err(GuideError::new(INVALID_SCENE, message)),
                Err(op) => return Err(op.into()),
            };
            if !evaluation.passed {
                return Err(GuideError::new(
                    PATCH_REJECTED,
                    "The patch breaks the rules",
                ));
            }
            evaluation.end_cm
        }
    };
    Ok(Source::Brief { brief, end_cm })
}

/// Manifest next to the guide: `guia.mp4` publishes `guia.manifest.json`.
fn manifest_path_for(dest: &Path) -> PathBuf {
    match dest.file_stem().and_then(|s| s.to_str()) {
        Some(stem) => dest.with_file_name(format!("{stem}.manifest.json")),
        None => dest.with_extension("manifest.json"),
    }
}

/// Reserves a temporary name next to the destination, stepping on nothing
/// existing. Since SAI-049 this delegates to the common mechanism
/// (`crate::publish::reserve_temp_path`), which also registers the temp
/// live for stale-temp recovery; only the error mapping stays here.
fn reserve_temp(dest: &Path, suffix: &str) -> Result<PathBuf, GuideError> {
    let dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let prefix = format!(".guide.tmp-{}-", std::process::id());
    crate::publish::reserve_temp_path(dir, &prefix, suffix).map_err(|e| {
        GuideError::new(
            IO_ERROR,
            format!(
                "No se puede crear el temporal junto a {}: {e}",
                dest.display()
            ),
        )
    })
}

fn remove_quiet(path: &Path) {
    let _ = fs::remove_file(path);
}

fn remove_quiet_opt(path: &Option<PathBuf>) {
    if let Some(path) = path {
        remove_quiet(path);
    }
}

/// FFmpeg rate argument for a resolved rate (SAI-135): the exact
/// `numerator/denominator` when non-trivial, the plain integer for
/// a whole rate (the pre-SAI-135 argv at integer rates), and never
/// a zero component (a rate-only film used to pass `0`, which the
/// rawvideo demuxer rejects).
fn rate_arg(rate: FrameRate) -> String {
    let numerator = rate.numerator.max(1);
    let denominator = rate.denominator.max(1);
    if denominator == 1 {
        numerator.to_string()
    } else {
        format!("{numerator}/{denominator}")
    }
}

/// Arguments of the guide encoder for `temp` at `rate`, without a
/// program name (SAI-135): the raw input rate is the resolved
/// rational rate, so timestamps and the container rate follow the
/// same clock as the report. Buildable without encoding anything.
fn encoder_args(rate: FrameRate, temp: &Path) -> Vec<String> {
    [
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
        &rate_arg(rate),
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
    ]
    .into_iter()
    .map(str::to_string)
    .chain(std::iter::once(temp.display().to_string()))
    .collect()
}

/// Encodes the sequence to the temporary. Returns the correspondence only if the encoder
/// closes without error after receiving all frames.
fn encode(
    source: &Source,
    temp: &Path,
    provider: &ResolvedProvider,
    ctx: &OperationContext,
) -> Result<Vec<FrameAttribution>, GuideError> {
    // SAI-211: launch only from the trusted identity
    // resolved and verified once for this operation; a
    // replacement on disk since resolution fails closed
    // before anything is spawned.
    provider.check_unchanged().map_err(|r| {
        GuideError::new(ENCODER_UNAVAILABLE, format!("[{}] {}", r.reason, r.detail))
    })?;
    let mut child = Command::new(provider.path())
        .args(encoder_args(source.rate(), temp))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| {
            GuideError::new(
                ENCODER_UNAVAILABLE,
                format!(
                    "Cannot launch encoder {}: {e}. Install FFmpeg \
                     (libx264) or adjust PATH; RGB output stays available with `rgb`",
                    provider.path().display()
                ),
            )
        })?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let mut attribution = Vec::with_capacity(source.frames() as usize);
    for frame in 0..source.frames() {
        // SAI-048: charge before rendering this frame; an abort
        // stops the encoder and the caller removes the temporary,
        // so no partial guide is published.
        if let Err(op) = ctx.charge(1) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(op.into());
        }
        let planned = planned_at(source, frame)?;
        if let Err(e) = stdin.write_all(&render::rgb(&planned.view)) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            let code = if e.kind() == std::io::ErrorKind::BrokenPipe {
                ENCODER_CLOSED_EARLY
            } else {
                ENCODER_FAILED
            };
            return Err(GuideError::new(
                code,
                format!(
                    "The encoder closed while writing frame {frame}: {e}. \
                     No partial guide is published"
                ),
            ));
        }
        attribution.push(planned.attribution);
    }
    drop(stdin);
    // Wait with cleanup under the shared operation
    // deadline (SAI-211): polling keeps an expired deadline
    // from leaving the encoder running behind a finished
    // caller; on expiry the child is killed and reaped.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if let Err(op) = ctx.check() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(op.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => {
                return Err(GuideError::new(
                    ENCODER_FAILED,
                    format!("No se pudo esperar al codificador: {e}"),
                ));
            }
        }
    };
    if !status.success() {
        return Err(GuideError::new(
            ENCODER_FAILED,
            format!(
                "The encoder finished with {} after {} frames. \
                 No partial guide is published",
                status,
                attribution.len()
            ),
        ));
    }
    Ok(attribution)
}

/// Publishes a temporary at its destination without overwriting: the hard link fails if the
/// destination appeared meanwhile. Same directory, same volume. Since
/// SAI-049 this delegates to `crate::publish::publish_linked_temp`, which
/// also syncs the temporary before linking (the encoder-written MP4 was
/// previously linked unsynced) and consumes the temporary in every
/// outcome; only the error mapping stays here.
fn publish(temp: &Path, dest: &Path) -> Result<(), GuideError> {
    crate::publish::publish_linked_temp(temp, dest).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            GuideError::new(
                DESTINATION_EXISTS,
                format!("The destination already exists: {}", dest.display()),
            )
        } else {
            GuideError::new(
                IO_ERROR,
                format!("No se puede publicar {}: {e}", dest.display()),
            )
        }
    })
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
            note: "Compare each decoded frame (rgb24) with pre-codec RGB \
                   (`render::rgb` / `rgb` output); geometric measures are kept before the codec and \
                   never taken from the video",
        },
    }
}

/// Optional sister guide track request (SAI-015, `--sonido`).
pub struct SoundRequest {
    /// JSON marks file; without it the assembly cuts rule.
    pub marks: Option<PathBuf>,
}

/// Generates the MP4 guide of `source` at `dest` and its manifest (`<dest without .mp4>.manifest.json`).
/// Never overwrites existing destinations nor manifests; on any failure it publishes nothing.
pub fn run(source_path: &str, dest: &str, patch: Option<&str>) -> Result<GuideReport, GuideError> {
    run_with_ctx(source_path, dest, patch, &OperationContext::unlimited())
}

/// Like [`run`], charging every encoded frame to the shared
/// context (SAI-048): an abort publishes neither guide nor
/// manifest and removes every temporary.
pub fn run_with_ctx(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    ctx: &OperationContext,
) -> Result<GuideReport, GuideError> {
    run_with_program_ctx(source_path, dest, patch, Path::new("ffmpeg"), ctx)
}

/// Like [`run`], with the optional sound request. With no request the guide is the usual one:
/// MP4 with no audio (the `-an` track does not change) and manifest with no sound field. With a request the
/// sister WAV track `<guide>.sound.wav` is also published, never muxed into the MP4.
pub fn run_with_sound(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    sound: Option<&SoundRequest>,
) -> Result<GuideReport, GuideError> {
    run_with_sound_ctx(
        source_path,
        dest,
        patch,
        sound,
        &OperationContext::unlimited(),
    )
}

/// Like [`run_with_sound`], charging every encoded frame to the
/// shared context (SAI-048).
pub fn run_with_sound_ctx(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    sound: Option<&SoundRequest>,
    ctx: &OperationContext,
) -> Result<GuideReport, GuideError> {
    run_impl(source_path, dest, patch, sound, Path::new("ffmpeg"), ctx)
}

#[allow(dead_code)]
fn run_with_program(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    program: &Path,
) -> Result<GuideReport, GuideError> {
    run_with_program_ctx(
        source_path,
        dest,
        patch,
        program,
        &OperationContext::unlimited(),
    )
}

fn run_with_program_ctx(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    program: &Path,
    ctx: &OperationContext,
) -> Result<GuideReport, GuideError> {
    run_impl(source_path, dest, patch, None, program, ctx)
}

fn component_receipt(component: &LockedComponent) -> ProviderComponentReceipt {
    ProviderComponentReceipt {
        program: component.program.clone(),
        version_line: component.version_line.clone(),
        size_bytes: component.size_bytes,
        blake3_hex: component.blake3_hex.clone(),
        encoder: component.encoder.clone(),
    }
}

/// Resolution receipt for a locked resolution (SAI-214):
/// the lock's components, provenance and fingerprints,
/// verbatim. No host path is read into the receipt.
fn receipt_for_locked(resolution: &LockedResolution, target: &str) -> ProviderResolutionReceipt {
    let target_locked = &resolution.target;
    let ffmpeg =
        locked_ffmpeg_component(target_locked).expect("validated lock has an ffmpeg component");
    ProviderResolutionReceipt {
        schema: PROVIDER_RESOLUTION_SCHEMA,
        target: target.to_string(),
        mode: "locked",
        platform: target_locked.platform.clone(),
        profile: target_locked.profile.clone(),
        pair_digest: target_locked.pair_digest.clone(),
        lock_digest: Some(resolution.lock_digest.clone()),
        origin: target_locked.provenance.origin.clone(),
        ownership: target_locked.provenance.ownership.clone(),
        restorable: target_locked.provenance.restorable,
        non_restorable_reason: target_locked.provenance.non_restorable_reason.clone(),
        license: target_locked.provenance.license.clone(),
        ffmpeg: component_receipt(ffmpeg),
        ffprobe: resolution.verifier.as_ref().map(component_receipt),
        ffprobe_reason: (resolution.verifier.is_none())
            .then(|| target_locked.verifier_status.clone()),
    }
}

/// Resolution receipt for a PATH-derived resolution
/// (SAI-214): hashes the verified provider (and its
/// verified ffprobe sibling, when present) under the
/// SAI-211 identity, so the evidence names the exact bytes
/// that encoded. Observed-only: never restorable.
fn receipt_for_path(
    provider: &ResolvedProvider,
    target: &str,
) -> Result<ProviderResolutionReceipt, GuideError> {
    let (size, digest) = crate::project::file_identity_digest(provider.path()).map_err(|e| {
        GuideError::new(
            ENCODER_UNAVAILABLE,
            format!("[{}] {}: {e}", crate::project::IO_ERROR, e.message),
        )
    })?;
    provider.check_unchanged().map_err(|rejection| {
        GuideError::new(
            ENCODER_UNAVAILABLE,
            format!("[{}] {}", rejection.reason, rejection.detail),
        )
    })?;
    let ffmpeg_component = LockedComponent {
        program: provider.program().to_string(),
        version_line: provider.version_line().to_string(),
        size_bytes: size,
        blake3_hex: digest,
        encoder: Some(GUIDE_ENCODER.to_string()),
    };
    let sibling = provider
        .path()
        .parent()
        .and_then(|dir| crate::project::sibling_program(dir, FFPROBE_PROGRAM));
    let (verifier_component, verifier_status) = match sibling {
        None => (None, format!("absent:{VERIFIER_UNAVAILABLE}")),
        Some(path) => {
            let vfacts = probe_provider_facts_at(FFPROBE_PROGRAM, &path);
            match &vfacts.resolved {
                Some(vprovider) => match crate::project::file_identity_digest(vprovider.path()) {
                    Ok((vsize, vdigest)) => (
                        Some(LockedComponent {
                            program: FFPROBE_PROGRAM.to_string(),
                            version_line: vprovider.version_line().to_string(),
                            size_bytes: vsize,
                            blake3_hex: vdigest,
                            encoder: None,
                        }),
                        "verified".to_string(),
                    ),
                    Err(_) => (
                        None,
                        format!("rejected:{}", crate::headless_encode::PROVIDER_UNUSABLE),
                    ),
                },
                None => (
                    None,
                    format!("rejected:{}", vfacts.reason.unwrap_or("provider_not_found")),
                ),
            }
        }
    };
    let profile = guide_provider_profile();
    let pair_digest = provider_pair_digest(
        &profile,
        &ffmpeg_component,
        verifier_component.as_ref(),
        &verifier_status,
    );
    let (ownership, origin) = crate::project::classify_ownership(provider.path());
    Ok(ProviderResolutionReceipt {
        schema: PROVIDER_RESOLUTION_SCHEMA,
        target: target.to_string(),
        mode: "path",
        platform: crate::project::current_platform(),
        profile,
        pair_digest,
        lock_digest: None,
        origin: origin.to_string(),
        ownership: ownership.to_string(),
        restorable: false,
        non_restorable_reason: Some(crate::project::OBSERVED_ONLY_NO_TRUSTED_ARTIFACT.to_string()),
        license: "unknown".to_string(),
        ffmpeg: component_receipt(&ffmpeg_component),
        ffprobe_reason: (verifier_component.is_none()).then_some(verifier_status),
        ffprobe: verifier_component.as_ref().map(component_receipt),
    })
}

fn run_impl(
    source_path: &str,
    dest: &str,
    patch: Option<&str>,
    sound: Option<&SoundRequest>,
    program: &Path,
    ctx: &OperationContext,
) -> Result<GuideReport, GuideError> {
    let dest_path = Path::new(dest);
    let manifest_path = manifest_path_for(dest_path);
    // An occupied destination is not touched, as in the `lab` report.
    if dest_path.exists() {
        return Err(GuideError::new(
            DESTINATION_EXISTS,
            format!("The destination already exists: {dest}"),
        ));
    }
    if manifest_path.exists() {
        return Err(GuideError::new(
            DESTINATION_EXISTS,
            format!("The manifest already exists: {}", manifest_path.display()),
        ));
    }
    let sound_path = sound.map(|_| sound_path_for(dest_path));
    if let Some(path) = &sound_path
        && path.exists()
    {
        return Err(GuideError::new(
            DESTINATION_EXISTS,
            format!("The sound track already exists: {}", path.display()),
        ));
    }
    // Reclaim `.guide.tmp-*` leftovers from killed guide processes
    // (SAI-049): only provably stale temps go away — live in-process or
    // other-process temps are preserved (see `crate::publish`).
    let dest_dir = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let _ = crate::publish::recover_stale_temps(dest_dir, ".guide.tmp-");
    let source = load_source_with_ctx(source_path, patch, ctx)?;
    // SAI-048: a cancelled operation stops before reserving any
    // temporary or writing the sister track.
    ctx.check()?;
    // SAI-211 + SAI-214: verify the selected encoder before
    // promising (or spending) the encode. When the project
    // directory next to the source holds a lock for this
    // target, only the locked pair (matched by pair digest
    // on PATH, in any PATH order) may encode; a missing,
    // changed or wrong-platform pair stops with the exact
    // locked mismatch and no other encoder is substituted.
    // Without a lock, the trusted ffmpeg from `program` is
    // resolved once here as before; disallowed, failed,
    // mismatched or replacement-suspect providers are
    // rejected before any encode launch, with their stable
    // probe reason. The sister WAV track below still needs
    // no encoder at all: it is written natively once this
    // gate passes.
    let target_name = dest_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let project_dir = Path::new(source_path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    // An explicit non-bare program (the test seam) scans
    // only its own directory for the locked pair; the bare
    // `ffmpeg` program scans the process PATH.
    let lock_path_var: std::ffi::OsString = if program == Path::new("ffmpeg") {
        std::env::var_os("PATH").unwrap_or_default()
    } else {
        let dir = program
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::env::join_paths([dir.to_path_buf()]).unwrap_or_default()
    };
    let (provider, provider_resolution) = match crate::project::resolve_locked_provider_on(
        &project_dir,
        &target_name,
        &lock_path_var,
    ) {
        Ok(Some(locked)) => {
            let receipt = receipt_for_locked(&locked, &target_name);
            (locked.provider, receipt)
        }
        Ok(None) => {
            let encoder_facts =
                crate::headless_encode::probe_encoder_facts_at(GUIDE_ENCODER, program);
            let Some(provider) = encoder_facts.resolved else {
                return Err(GuideError::new(
                    ENCODER_UNAVAILABLE,
                    format!(
                        "[{}] {}. Install FFmpeg ({GUIDE_ENCODER}) or adjust PATH; \
                             RGB output stays available with `rgb`",
                        encoder_facts
                            .reason
                            .unwrap_or(crate::headless_encode::ENCODER_NOT_LISTED),
                        encoder_facts.detail
                    ),
                ));
            };
            let receipt = receipt_for_path(&provider, &target_name)?;
            (provider, receipt)
        }
        Err(e) => {
            // SAI-215: a `managed` lock whose pair is absent
            // from PATH is restored from the private user
            // cache and validated verbatim there (same lock
            // resolution, cache directory as the only PATH
            // entry). A missing cache fails with its own
            // explicit code; an observed-only lock never
            // falls back, and no other version is substituted.
            match resolve_managed_cache(&project_dir, &target_name, None) {
                Ok(Some(locked)) => {
                    let receipt = receipt_for_locked(&locked, &target_name);
                    (locked.provider, receipt)
                }
                Ok(None) => {
                    return Err(GuideError::new(
                        ENCODER_UNAVAILABLE,
                        format!("[{}] {}", e.code, e.message),
                    ));
                }
                Err(cache_error) => return Err(cache_error),
            }
        }
    };
    // The sister track is written and validated before encoding: an out-of-range mark
    // aborts without spending the encoding nor publishing anything.
    let mut temp_sound: Option<PathBuf> = None;
    let mut manifest_sound: Option<ManifestSound> = None;
    if let Some(request) = sound {
        let (rate, sound_frames, marks) = source.sound_source(request.marks.as_deref())?;
        let temp = reserve_temp(dest_path, ".sound.wav.part")?;
        let written = (|| -> Result<(u64, Vec<sound::ResolvedMark>), GuideError> {
            // `reserve_temp` already created the file empty; open it
            // write-only instead of truncating a fresh path (SAI-049).
            let mut file = fs::OpenOptions::new()
                .write(true)
                .open(&temp)
                .map_err(|e| {
                    GuideError::new(
                        IO_ERROR,
                        format!("No se puede crear el temporal de sonido: {e}"),
                    )
                })?;
            let outcome =
                sound::write_wav(&mut file, rate, sound_frames, &marks).map_err(sound_err);
            let synced = file.sync_all().map_err(|e| {
                GuideError::new(
                    IO_ERROR,
                    format!("No se puede cerrar la pista de sonido: {e}"),
                )
            });
            match (outcome, synced) {
                (Ok(pair), Ok(())) => Ok(pair),
                (Err(e), _) => Err(e),
                (Ok(_), Err(e)) => Err(e),
            }
        })();
        match written {
            Ok((total, resolved)) => {
                temp_sound = Some(temp);
                manifest_sound = Some(ManifestSound {
                    track: sound_path_for(dest_path)
                        .file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
                    sample_rate: sound::SAMPLE_RATE,
                    channels: sound::CHANNELS,
                    bits_per_sample: sound::BITS_PER_SAMPLE,
                    samples_per_channel: total,
                    rounding_policy: sound::ROUNDING_POLICY,
                    events: resolved
                        .iter()
                        .map(|mark| ManifestSoundEvent {
                            frame: mark.frame,
                            sample: mark.sample,
                        })
                        .collect(),
                });
            }
            Err(e) => {
                remove_quiet(&temp);
                return Err(e);
            }
        }
    }
    let temp_video = match reserve_temp(dest_path, ".mp4.part") {
        Ok(p) => p,
        Err(e) => {
            remove_quiet_opt(&temp_sound);
            return Err(e);
        }
    };
    let attribution = match encode(&source, &temp_video, &provider, ctx) {
        Ok(a) => a,
        Err(e) => {
            remove_quiet(&temp_video);
            remove_quiet_opt(&temp_sound);
            return Err(e);
        }
    };
    let frames = source.frames();
    let fps = source.fps();
    let frame_rate = source.rate();
    let manifest = Manifest {
        schema: SCHEMA,
        source_kind: source.kind(),
        source_id: source.id(),
        fps,
        frame_rate,
        width: W,
        height: H,
        frames,
        duration_seconds: source.duration_seconds(),
        codec: codec_info(),
        provider_resolution: provider_resolution.clone(),
        shots: source.shots(),
        frame_attribution: attribution,
        cuts: Vec::new(),
        measurement_note: "Cut measures come from pre-codec geometry; decoded video is not used to measure",
        sound: manifest_sound.clone(),
    };
    let manifest = match source.cuts() {
        Ok(cuts) => Manifest { cuts, ..manifest },
        Err(e) => {
            remove_quiet(&temp_video);
            remove_quiet_opt(&temp_sound);
            return Err(e);
        }
    };
    let temp_manifest = match reserve_temp(dest_path, ".manifest.json.part") {
        Ok(p) => p,
        Err(e) => {
            remove_quiet(&temp_video);
            remove_quiet_opt(&temp_sound);
            return Err(e);
        }
    };
    let written = (|| -> Result<(), GuideError> {
        // The temporary was already reserved (created empty) by
        // `reserve_temp`; open it write-only, without truncating (SAI-049).
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(&temp_manifest)
            .map_err(|e| {
                GuideError::new(
                    IO_ERROR,
                    format!("No se puede crear el manifiesto temporal: {e}"),
                )
            })?;
        serde_json::to_writer_pretty(&mut file, &manifest).map_err(|e| {
            GuideError::new(IO_ERROR, format!("No se puede escribir el manifiesto: {e}"))
        })?;
        file.write_all(b"\n").map_err(|e| {
            GuideError::new(IO_ERROR, format!("No se puede escribir el manifiesto: {e}"))
        })?;
        file.sync_all().map_err(|e| {
            GuideError::new(IO_ERROR, format!("No se puede cerrar el manifiesto: {e}"))
        })
    })();
    if let Err(e) = written {
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        remove_quiet_opt(&temp_sound);
        return Err(e);
    }
    if let Err(e) = publish(&temp_video, dest_path) {
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        remove_quiet_opt(&temp_sound);
        return Err(e);
    }
    if let Err(e) = publish(&temp_manifest, &manifest_path) {
        // The guide is already published but the manifest is not: remove the guide so as not
        // to announce a half-done result.
        remove_quiet(dest_path);
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        remove_quiet_opt(&temp_sound);
        return Err(e);
    }
    if let (Some(temp), Some(dest_sound)) = (&temp_sound, &sound_path)
        && let Err(e) = publish(temp, dest_sound)
    {
        // Guide and manifest already published but the track is not: remove both so as not
        // to announce a half-done result.
        remove_quiet(dest_path);
        remove_quiet(&manifest_path);
        remove_quiet(&temp_video);
        remove_quiet(&temp_manifest);
        remove_quiet_opt(&temp_sound);
        return Err(e);
    }
    Ok(GuideReport {
        schema: SCHEMA,
        guide: dest.to_string(),
        manifest: manifest_path.display().to_string(),
        source_kind: source.kind(),
        source_id: source.id(),
        fps,
        frame_rate,
        frames,
        width: W,
        height: H,
        duration_seconds: source.duration_seconds(),
        shots: source.shots(),
        sound: sound_path.as_ref().map(|path| path.display().to_string()),
        provider_resolution,
    })
}

// ---------------------------------------------------------------------------
// Managed FFmpeg provider install (SAI-215).
//
// A private, verified, recoverable installation of the
// ffmpeg/ffprobe pair into a per-user cache: an operator
// supplies a trusted catalog (the trust root, named
// explicitly with `--catalog`) pinning one bundle by
// origin, metadata digest and bundle digest; the bundle
// (a local directory, a local `.tar`, a `file://` source or
// a loopback `http://` fixture source in this increment)
// is verified end to end — authenticated metadata, archive
// entries, component digests — before any staged binary is
// launched. Staging is private (0700) inside the cache,
// the staged pair must pass the real SAI-211 profile probe
// (exact `libx264` listing plus a synthetic encode/decode),
// and commit order is version directory (atomic rename),
// active selection (atomic rename), then the portable
// project lock through the SAI-214 adoption, so a crash at
// any point leaves either the previous working selection
// or a complete-but-inactive version that a re-run of the
// same install activates — never a partial executable or
// two competing selections. No shell, sudo, global PATH
// change or write to external providers happens anywhere:
// the cache is the only write, beside the project lock.
// ---------------------------------------------------------------------------

/// Schema of the managed-tools catalog document.
pub const MANAGED_CATALOG_SCHEMA: &str = "saiakera.managed-catalog.v1";
/// Schema of a managed bundle's metadata document.
pub const MANAGED_BUNDLE_SCHEMA: &str = "saiakera.managed-bundle.v1";
/// Schema of the active-selection file inside the cache.
pub const MANAGED_ACTIVE_SCHEMA: &str = "saiakera.managed-active.v1";
/// Schema of the `tools install` report.
pub const MANAGED_INSTALL_SCHEMA: &str = "saiakera.tools-install.v1";
/// Environment variable naming the managed tools cache root.
pub const MANAGED_CACHE_ENV: &str = "SAIAKERA_TOOLS_CACHE";
/// Stable code: the source is not the catalog-approved origin.
pub const MANAGED_SOURCE_NOT_APPROVED: &str = "managed_source_not_approved";
/// Stable code: the catalog document is invalid.
pub const MANAGED_CATALOG_INVALID: &str = "managed_catalog_invalid";
/// Stable code: the bundle metadata is invalid.
pub const MANAGED_METADATA_INVALID: &str = "managed_metadata_invalid";
/// Stable code: the bundle metadata (or catalog entry) expired.
pub const MANAGED_METADATA_EXPIRED: &str = "managed_metadata_expired";
/// Stable code: the bundle metadata (or catalog entry) was revoked.
pub const MANAGED_METADATA_REVOKED: &str = "managed_metadata_revoked";
/// Stable code: the bundle platform is not this host's.
pub const MANAGED_PLATFORM_MISMATCH: &str = "managed_platform_mismatch";
/// Stable code: the bundle license is outside the trusted policy.
pub const MANAGED_LICENSE_UNSUPPORTED: &str = "unsupported_license";
/// Stable code: a digest (metadata, bundle or component) differs.
pub const MANAGED_DIGEST_MISMATCH: &str = "managed_digest_mismatch";
/// Stable code: an archive entry escapes, links or is unexpected.
pub const MANAGED_ARCHIVE_UNSAFE: &str = "managed_archive_unsafe";
/// Stable code: expansion exceeds the declared bound.
pub const MANAGED_EXPANSION_EXCEEDED: &str = "managed_expansion_exceeded";
/// Stable code: the project tried to supply catalog/bundle/hooks.
pub const MANAGED_PROJECT_HOOK_REJECTED: &str = "managed_project_hook_rejected";
/// Stable code: the managed cache does not hold the locked bundle.
pub const MANAGED_CACHE_MISSING: &str = "managed_cache_missing";
/// Stable code: another install holds the cache lock.
pub const MANAGED_INSTALL_IN_PROGRESS: &str = "managed_install_in_progress";
/// Stable code: the declared space budget cannot hold the bundle.
pub const MANAGED_INSUFFICIENT_SPACE: &str = "managed_insufficient_space";
/// Stable code: the staged pair failed the real profile probe.
pub const MANAGED_PROBE_FAILED: &str = "managed_probe_failed";
/// Stable code: a simulated crash aborted the install at a seam.
pub const MANAGED_INJECTED_CRASH: &str = "managed_injected_crash";
/// Stable code (SAI-216): the reviewed update plan no longer
/// matches the current inputs (candidate, catalog, active
/// selection or a project lock changed since `--plan`).
pub const MANAGED_PLAN_STALE: &str = "managed_plan_stale";
/// Stable code (SAI-216): the candidate loses a capability
/// that a required capability edge needs and the current
/// pair provides; applying it would break a promised
/// operation, so it is refused before staging.
pub const MANAGED_CAPABILITY_LOST: &str = "managed_capability_lost";
/// Stable code (SAI-216): the candidate version is not newer
/// than the active selection; updates never downgrade (the
/// explicit rollback path is the only way back).
pub const MANAGED_DOWNGRADE_UNSUPPORTED: &str = "managed_downgrade_unsupported";
/// Stable code (SAI-216): no earlier bundle is recorded for
/// a rollback (no history receipt names a previous digest
/// and no explicit `--to` digest was given).
pub const MANAGED_NO_ROLLBACK_TARGET: &str = "managed_no_rollback_target";
/// Stable code (SAI-216): the cache history document exists
/// but does not parse; failing closed beats guessing a
/// previous selection.
pub const MANAGED_HISTORY_INVALID: &str = "managed_history_invalid";
/// Schema of the `tools outdated` report (SAI-216).
pub const MANAGED_OUTDATED_SCHEMA: &str = "saiakera.tools-outdated.v1";
/// Schema of the `tools update ffmpeg --plan` report (SAI-216).
pub const MANAGED_UPDATE_PLAN_SCHEMA: &str = "saiakera.tools-update-plan.v1";
/// Schema of the `tools update ffmpeg --apply` report (SAI-216).
pub const MANAGED_UPDATE_SCHEMA: &str = "saiakera.tools-update.v1";
/// Schema of the `tools update ffmpeg --rollback` report (SAI-216).
pub const MANAGED_ROLLBACK_SCHEMA: &str = "saiakera.tools-rollback.v1";
/// Schema of one cache history receipt (SAI-216): the record
/// later jobs bind to and rollback resolves from.
pub const MANAGED_RECEIPT_SCHEMA: &str = "saiakera.managed-update-receipt.v1";
/// Schema of the cache history document (SAI-216).
pub const MANAGED_HISTORY_SCHEMA: &str = "saiakera.managed-history.v1";
/// Schema of the `tools remove ffmpeg --plan` report (SAI-217).
pub const MANAGED_REMOVE_PLAN_SCHEMA: &str = "saiakera.tools-remove-plan.v1";
/// Schema of the `tools remove ffmpeg --apply` report (SAI-217).
pub const MANAGED_REMOVE_SCHEMA: &str = "saiakera.tools-remove.v1";
/// Schema of the `tools gc --dry-run` report (SAI-217).
pub const MANAGED_GC_PLAN_SCHEMA: &str = "saiakera.tools-gc-plan.v1";
/// Schema of the `tools gc --apply` report (SAI-217).
pub const MANAGED_GC_SCHEMA: &str = "saiakera.tools-gc.v1";
/// Stable code (SAI-217): the selected version is still
/// referenced (active, rollback target, project pin, job
/// lease or unverifiable) and removal was refused.
pub const MANAGED_VERSION_RETAINED: &str = "managed_version_retained";
/// Stable code (SAI-217): the selected version is not in the
/// managed cache (and no removal receipt records it).
pub const MANAGED_VERSION_NOT_FOUND: &str = "managed_version_not_found";
/// Stable code (SAI-217): a version path escapes the managed
/// cache root (symlinked root, version or component).
pub const MANAGED_PATH_OUTSIDE_ROOT: &str = "managed_path_outside_root";
/// Byte cap of a catalog document read from disk.
pub const MANAGED_CATALOG_MAX_BYTES: u64 = 1024 * 1024;
/// Byte cap of a bundle metadata document.
pub const MANAGED_METADATA_MAX_BYTES: u64 = 256 * 1024;
/// Byte cap of one bundle component file.
pub const MANAGED_FILE_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Byte cap of a fetched/stored archive.
pub const MANAGED_ARCHIVE_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Byte cap of the total expanded bundle (all entries).
pub const MANAGED_EXPANDED_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Entry-count cap of a bundle archive.
pub const MANAGED_ENTRIES_MAX: usize = 64;
/// Licenses the trusted catalog policy admits for a managed
/// bundle; anything else is rejected before staging.
pub const MANAGED_ALLOWED_LICENSES: &[&str] = &[
    "GPL-3.0-or-later",
    "LGPL-2.1-or-later",
    "LGPL-3.0-or-later",
    "BSD-3-Clause",
];

fn managed_valid_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn managed_read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, GuideError> {
    let mut file = fs::File::open(path)
        .map_err(|e| GuideError::new(IO_ERROR, format!("cannot read {}: {e}", path.display())))?;
    let mut raw = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| GuideError::new(IO_ERROR, format!("cannot read {}: {e}", path.display())))?;
    if raw.len() as u64 > max_bytes {
        return Err(GuideError::new(
            INPUT_TOO_LARGE,
            format!(
                "{} exceeds the {max_bytes} byte managed-provider bound; it was not fully read",
                path.display()
            ),
        ));
    }
    Ok(raw)
}

/// One component identity inside bundle metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedComponent {
    /// Program name (`ffmpeg` or `ffprobe`).
    pub program: String,
    /// Component size in bytes.
    pub size_bytes: u64,
    /// Blake3 of the component bytes (64 lowercase hex).
    pub blake3_hex: String,
}

/// The bundle metadata document (`metadata.json` inside the
/// bundle): identity, policy fields and component digests.
/// It authenticates only against the metadata digest a
/// trusted catalog entry pins for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedBundleMetadata {
    /// Metadata schema identifier.
    pub schema: String,
    /// Bundle version (for example `9.0.2`).
    pub version: String,
    /// License identifier from the trusted policy list.
    pub license: String,
    /// Platform identity (`x86_64-unknown-linux-gnu` shape).
    pub platform: String,
    /// Expiry date (`YYYY-MM-DD`, inclusive).
    pub expires_on: String,
    /// Revocation flag; revoked bundles are always refused.
    pub revoked: bool,
    /// Approved origin this bundle was published for.
    pub origin: String,
    /// Paired components: exactly `ffmpeg` and `ffprobe`.
    pub components: Vec<ManagedComponent>,
}

/// The canonical bundle digest: Blake3 over the metadata
/// digest, version, platform and license, then one
/// `program:size:blake3` line per component in metadata
/// order. A catalog entry pins this digest, so any change
/// to metadata or components changes the bundle identity.
pub fn managed_bundle_digest(metadata_digest: &str, metadata: &ManagedBundleMetadata) -> String {
    let mut canonical = format!(
        "{metadata_digest}\n{}\n{}\n{}\n",
        metadata.version, metadata.platform, metadata.license
    );
    for component in &metadata.components {
        canonical.push_str(&format!(
            "{}:{}:{}\n",
            component.program, component.size_bytes, component.blake3_hex
        ));
    }
    blake3::hash(canonical.as_bytes()).to_hex().to_string()
}

/// One trusted catalog entry: the operator-supplied trust
/// root pins origin, metadata digest and bundle digest for
/// one target. Project files can never supply a catalog.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedCatalogEntry {
    id: String,
    target: String,
    origin: String,
    version: String,
    license: String,
    platform: String,
    metadata_digest: String,
    bundle_digest: String,
    expires_on: String,
    #[serde(default)]
    revoked: bool,
}

/// The managed-tools catalog document.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedCatalog {
    schema: String,
    entries: Vec<ManagedCatalogEntry>,
}

/// The verified install plan, shown before activation:
/// origin, version, license, size, bundle identity,
/// affected operations and the recovery path.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedInstallPlan {
    /// Locked target (`guide.mp4`).
    pub target: String,
    /// Approved origin the bundle was fetched/imported from.
    pub origin: String,
    /// Bundle version.
    pub version: String,
    /// Bundle license.
    pub license: String,
    /// Bundle platform.
    pub platform: String,
    /// Total expanded bundle size in bytes (components + metadata).
    pub size_bytes: u64,
    /// Blake3 of the authenticated metadata bytes.
    pub metadata_digest: String,
    /// Canonical bundle digest (see [`managed_bundle_digest`]).
    pub bundle_digest: String,
    /// Bundle expiry date.
    pub expires_on: String,
    /// Operations this provider will serve once active.
    pub affected_operations: Vec<&'static str>,
    /// How a failed or interrupted install recovers.
    pub recovery: String,
    /// Network/file requests the verification itself made.
    pub requests_made: u32,
}

/// Work counters of one managed verification/install.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedInstallCounters {
    /// Archive entries inspected and admitted.
    pub entries_verified: usize,
    /// Bytes hashed while verifying components.
    pub bytes_verified: u64,
    /// Requests made to the approved source (0 for local).
    pub requests_made: u32,
}

/// Simulated crash seams for install tests (SAI-215 AC3):
/// returning at a seam leaves exactly the files a real
/// crash there would leave, so recovery can be exercised.
/// The CLI never sets one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagedCrashPoint {
    /// Crash after staging is fully written (nothing committed).
    AfterStage,
    /// Crash after the version rename (active file untouched).
    AfterVersionCommit,
    /// Crash after the active-selection write (lock untouched).
    AfterActiveWrite,
}

/// One managed install request. `today` is injected
/// (`YYYY-MM-DD`) so expiry checks are deterministic;
/// `space_budget_bytes` bounds the expanded bundle the
/// cache may accept (the simulated low-space seam).
#[derive(Clone, Debug)]
pub struct ManagedInstallRequest {
    /// Project directory that receives the SAI-214 lock.
    pub project_dir: PathBuf,
    /// Target to lock (`guide.mp4`).
    pub target: String,
    /// Approved source: local directory, local `.tar`,
    /// `file://` URL or loopback `http://` URL. `None` asks
    /// for the catalog's sole entry for the target.
    pub source: Option<String>,
    /// Trusted catalog file (explicit operator trust root).
    pub catalog_path: PathBuf,
    /// Managed cache root override; `None` resolves the
    /// default per-user cache (see [`managed_cache_root`]).
    pub cache_dir: Option<PathBuf>,
    /// Maintenance grant covering the install.
    pub grant: crate::jobs::MaintenanceGrant,
    /// Reference date (`YYYY-MM-DD`) for expiry checks.
    pub today: String,
    /// Expanded-size budget in bytes; `None` is the cap.
    pub space_budget_bytes: Option<u64>,
    /// Simulated crash seam (tests only; CLI never sets it).
    pub crash_after: Option<ManagedCrashPoint>,
}

/// Successful managed install report (path-free, like the
/// SAI-214 reports): the plan plus the committed pair and
/// lock identities and the observed counters.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedInstallReport {
    /// Report schema (`saiakera.tools-install.v1`).
    pub schema: &'static str,
    /// The plan shown before activation.
    #[serde(flatten)]
    pub plan: ManagedInstallPlan,
    /// Pair digest of the adopted locked pair.
    pub pair_digest: String,
    /// Lock fingerprint of the committed project entry.
    pub lock_digest: String,
    /// Whether the cache active selection names this bundle.
    pub active: bool,
    /// Path-free locked components of the adopted pair.
    pub components: Vec<LockedComponent>,
    /// Observed work counters.
    pub counters: ManagedInstallCounters,
}

/// The per-user managed tools cache root: the explicit
/// override, else `$SAIAKERA_TOOLS_CACHE`, else
/// `$XDG_CACHE_HOME/saiakera/tools`, else
/// `$HOME/.cache/saiakera/tools`. Resolving the root
/// writes nothing and never consults `PATH`.
pub fn managed_cache_root(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }
    if let Ok(value) = std::env::var(MANAGED_CACHE_ENV)
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("saiakera").join("tools");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home)
            .join(".cache")
            .join("saiakera")
            .join("tools");
    }
    PathBuf::from(".cache").join("saiakera").join("tools")
}

/// Directory of one committed bundle version inside the cache.
pub fn managed_version_dir(cache_root: &Path, bundle_digest: &str) -> PathBuf {
    cache_root.join("versions").join(bundle_digest)
}

/// The active-selection document inside the cache.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedActive {
    schema: String,
    bundle_digest: String,
    version: String,
    pair_digest: String,
}

/// Reads the cache active selection; `Ok(None)` when no
/// bundle was ever committed. A present but unparseable
/// selection fails closed (SAI-216): guessing a previous
/// working pair is how a crash becomes a wrong encoder.
fn managed_read_active(root: &Path) -> Result<Option<ManagedActive>, GuideError> {
    let path = root.join("active.json");
    if !path.exists() {
        return Ok(None);
    }
    let raw = managed_read_bounded(&path, MANAGED_CATALOG_MAX_BYTES)?;
    let active: ManagedActive = serde_json::from_slice(&raw).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!(
                "managed active selection {} does not parse: {e}",
                path.display()
            ),
        )
    })?;
    if active.schema != MANAGED_ACTIVE_SCHEMA || !managed_valid_hex(&active.bundle_digest) {
        return Err(managed_err(
            IO_ERROR,
            format!(
                "managed active selection {} is not a {MANAGED_ACTIVE_SCHEMA} document naming a bundle digest",
                path.display()
            ),
        ));
    }
    Ok(Some(active))
}

/// Commits the active selection atomically (synced temp
/// file plus rename), shared by install (SAI-215), update
/// and rollback (SAI-216) so every switch has one mechanism.
fn managed_write_active(
    root: &Path,
    bundle_digest: &str,
    version: &str,
    pair_digest: &str,
) -> Result<(), GuideError> {
    let doc = ManagedActive {
        schema: MANAGED_ACTIVE_SCHEMA.to_string(),
        bundle_digest: bundle_digest.to_string(),
        version: version.to_string(),
        pair_digest: pair_digest.to_string(),
    };
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| managed_err(IO_ERROR, format!("cannot serialize active selection: {e}")))?;
    let active_path = root.join("active.json");
    let temp = root.join(format!(
        ".active-{}-{}.tmp",
        std::process::id(),
        &bundle_digest[..bundle_digest.len().min(8)]
    ));
    let _ = fs::remove_file(&temp);
    managed_write_synced(&temp, text.as_bytes(), 0o644)?;
    fs::rename(&temp, &active_path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        managed_err(IO_ERROR, format!("cannot commit active selection: {e}"))
    })?;
    let _ = crate::publish::sync_dir(root);
    Ok(())
}

/// One project lock receipt inside a history record
/// (SAI-216): path-free project label plus the lock
/// fingerprint the commit produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedLockReceipt {
    /// Path-free project label (digest prefix of the
    /// canonical project path; never the path itself).
    pub project: String,
    /// Lock fingerprint of the committed target entry.
    pub lock_digest: String,
    /// Bundle digest the lock now names.
    pub bundle_digest: String,
}

/// One cache history receipt (SAI-216): what was activated,
/// what it replaced, which project locks moved, and the
/// work evidence of the switch. Subsequent jobs bind to
/// `pair_digest` through the existing provider binding, so
/// a receipt is the record a new job's evidence resolves
/// against; rollback resolves its target from
/// `previous_bundle_digest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedHistoryReceipt {
    /// Receipt schema (`saiakera.managed-update-receipt.v1`).
    pub schema: String,
    /// `install`, `update`, `rollback` or `remove` (SAI-217:
    /// one receipt per retired version).
    pub kind: String,
    /// Injected commit date (`YYYY-MM-DD`).
    pub date: String,
    /// Bundle digest activated by this receipt.
    pub bundle_digest: String,
    /// Bundle version activated.
    pub version: String,
    /// Bundle digest this receipt replaced, when any.
    pub previous_bundle_digest: Option<String>,
    /// Pair digest of the activated pair.
    pub pair_digest: String,
    /// Project locks committed with this activation.
    pub locks: Vec<ManagedLockReceipt>,
    /// Operations gained by this activation (SAI-216).
    pub gained_operations: Vec<String>,
    /// Operations lost by this activation (SAI-216).
    pub lost_operations: Vec<String>,
    /// Requests made to the approved source (0 offline).
    pub requests_made: u32,
    /// Project world samples rendered by the switch: always
    /// zero — activation probes synthetic media only.
    pub new_world_samples: u64,
}

/// The cache history document (SAI-216): append-only
/// receipts in commit order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedHistory {
    schema: String,
    receipts: Vec<ManagedHistoryReceipt>,
}

fn managed_history_path(root: &Path) -> PathBuf {
    root.join("history.json")
}

/// Loads the cache history; a missing document is an empty
/// history (a cache installed before SAI-216), a corrupt
/// one fails closed with [`MANAGED_HISTORY_INVALID`].
fn managed_load_history(root: &Path) -> Result<Vec<ManagedHistoryReceipt>, GuideError> {
    let path = managed_history_path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = managed_read_bounded(&path, MANAGED_CATALOG_MAX_BYTES)?;
    let history: ManagedHistory = serde_json::from_slice(&raw).map_err(|e| {
        managed_err(
            MANAGED_HISTORY_INVALID,
            format!(
                "managed history {} does not parse: {e}; refusing to guess a previous selection",
                path.display()
            ),
        )
    })?;
    if history.schema != MANAGED_HISTORY_SCHEMA {
        return Err(managed_err(
            MANAGED_HISTORY_INVALID,
            format!(
                "managed history {} is not a {MANAGED_HISTORY_SCHEMA} document",
                path.display()
            ),
        ));
    }
    Ok(history.receipts)
}

/// Appends one receipt and commits the history atomically.
/// Callers hold the cache lock, so appends never interleave.
fn managed_append_history(
    root: &Path,
    receipt: ManagedHistoryReceipt,
) -> Result<String, GuideError> {
    let mut receipts = managed_load_history(root)?;
    receipts.push(receipt);
    let doc = ManagedHistory {
        schema: MANAGED_HISTORY_SCHEMA.to_string(),
        receipts,
    };
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| managed_err(IO_ERROR, format!("cannot serialize managed history: {e}")))?;
    let digest = blake3::hash(text.as_bytes()).to_hex().to_string();
    let path = managed_history_path(root);
    let temp = root.join(format!(".history-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temp);
    managed_write_synced(&temp, text.as_bytes(), 0o644)?;
    fs::rename(&temp, &path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        managed_err(IO_ERROR, format!("cannot commit managed history: {e}"))
    })?;
    let _ = crate::publish::sync_dir(root);
    Ok(digest)
}

/// Path-free label for one project in update reports and
/// receipts: a digest prefix of its canonical path, so two
/// projects stay distinguishable without publishing paths.
fn managed_project_label(project_dir: &Path) -> String {
    let canonical = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let digest = blake3::hash(canonical.to_string_lossy().as_bytes())
        .to_hex()
        .to_string();
    format!("project-{}", &digest[..16])
}

fn managed_err(code: &'static str, message: String) -> GuideError {
    GuideError::new(code, message)
}

fn managed_allowlisted_entry(name: &str) -> bool {
    matches!(name, "ffmpeg" | "ffprobe" | "metadata.json") || name.starts_with("LICENSE")
}

/// Normalizes an origin for the approved-source comparison:
/// URLs compare verbatim; local paths compare canonically
/// when they exist (a missing local path simply never
/// matches a catalog origin that exists, and vice versa).
fn managed_normalize_origin(origin: &str) -> String {
    if origin.contains("://") {
        return origin.to_string();
    }
    match fs::canonicalize(origin) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => origin.to_string(),
    }
}

/// True when this host is a Linux x86_64 target a managed
/// bundle may serve (the SAI-215 platform scope).
fn managed_host_supported() -> bool {
    let platform = crate::project::current_platform();
    platform.starts_with("x86_64-") && platform.contains("-linux-")
}

fn managed_check_expiry(expires_on: &str, today: &str, what: &str) -> Result<(), GuideError> {
    if !crate::calendar::is_valid_date(expires_on) {
        return Err(managed_err(
            MANAGED_METADATA_INVALID,
            format!("{what} expiry `{expires_on}` is not a YYYY-MM-DD date"),
        ));
    }
    if expires_on < today {
        return Err(managed_err(
            MANAGED_METADATA_EXPIRED,
            format!(
                "{what} expired on {expires_on} (today is {today}); refusing to install expired metadata — obtain a renewed catalog entry"
            ),
        ));
    }
    Ok(())
}

/// Fetches one approved loopback HTTP source (the controlled
/// network fixture of this increment). Only `127.0.0.1` and
/// `localhost` authorities are approved; any other host or
/// scheme is refused before connecting. No redirect is
/// followed and the body is bounded by
/// [`MANAGED_ARCHIVE_MAX_BYTES`].
fn managed_fetch_http_loopback(url: &str) -> Result<Vec<u8>, GuideError> {
    use std::io::{Read as _, Write as _};
    use std::net::ToSocketAddrs as _;
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        managed_err(
            MANAGED_SOURCE_NOT_APPROVED,
            format!(
                "source `{url}` uses an unsupported scheme; this increment approves only local imports and loopback http:// fixtures (real https sources are NOT_RUN)"
            ),
        )
    })?;
    let (authority, path) = match rest.split_once('/') {
        Some((authority, tail)) => (authority, format!("/{tail}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.split_once(':') {
        Some((host, port_text)) => {
            let port: u16 = port_text.parse().map_err(|_| {
                managed_err(
                    MANAGED_SOURCE_NOT_APPROVED,
                    format!("source `{url}` carries an invalid port"),
                )
            })?;
            (host.to_string(), port)
        }
        None => (authority.to_string(), 80),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return Err(managed_err(
            MANAGED_SOURCE_NOT_APPROVED,
            format!(
                "source host `{host}` is not an approved loopback fixture origin; refusing to connect"
            ),
        ));
    }
    let mut addrs = (host.as_str(), port).to_socket_addrs().map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot resolve approved source `{url}`: {e}"),
        )
    })?;
    let addr = addrs
        .next()
        .ok_or_else(|| managed_err(IO_ERROR, format!("cannot resolve approved source `{url}`")))?;
    let mut stream =
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(10))
            .map_err(|e| managed_err(IO_ERROR, format!("cannot connect to `{url}`: {e}")))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(30)));
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| managed_err(IO_ERROR, format!("cannot fetch `{url}`: {e}")))?;
    // Read the header first (bounded), then exactly the body.
    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if raw.len() > 64 * 1024 {
            return Err(managed_err(
                MANAGED_ARCHIVE_UNSAFE,
                "approved source sent an oversized HTTP header; refusing it".to_string(),
            ));
        }
        let read = stream
            .read(&mut chunk)
            .map_err(|e| managed_err(IO_ERROR, format!("cannot fetch `{url}`: {e}")))?;
        if read == 0 {
            return Err(managed_err(
                IO_ERROR,
                format!("approved source `{url}` closed before sending a complete response"),
            ));
        }
        raw.extend_from_slice(&chunk[..read]);
    };
    let header = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let mut lines = header.lines();
    let status_line = lines.next().unwrap_or_default();
    if !status_line.starts_with("HTTP/1.1 200") && !status_line.starts_with("HTTP/1.0 200") {
        return Err(managed_err(
            IO_ERROR,
            format!(
                "approved source `{url}` answered `{status_line}`; only a 200 bundle is accepted"
            ),
        ));
    }
    let mut content_length: Option<u64> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
                return Err(managed_err(
                    MANAGED_SOURCE_NOT_APPROVED,
                    "approved source used chunked transfer encoding, which this increment does not accept; serve the bundle with a Content-Length".to_string(),
                ));
            }
            if name == "content-length" {
                content_length = value.parse().ok();
            }
        }
    }
    if let Some(length) = content_length
        && length > MANAGED_ARCHIVE_MAX_BYTES
    {
        return Err(managed_err(
            MANAGED_EXPANSION_EXCEEDED,
            format!(
                "approved source declares {length} bytes, above the {MANAGED_ARCHIVE_MAX_BYTES} byte archive bound; refusing to read it"
            ),
        ));
    }
    let mut body = raw[header_end..].to_vec();
    let limit = content_length.unwrap_or(MANAGED_ARCHIVE_MAX_BYTES);
    while (body.len() as u64) < limit {
        let want = ((limit - body.len() as u64).min(chunk.len() as u64)) as usize;
        let read = stream
            .read(&mut chunk[..want])
            .map_err(|e| managed_err(IO_ERROR, format!("cannot fetch `{url}`: {e}")))?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    if let Some(length) = content_length
        && body.len() as u64 != length
    {
        return Err(managed_err(
            IO_ERROR,
            format!(
                "approved source sent {} of {length} declared bytes; a truncated bundle is refused",
                body.len()
            ),
        ));
    }
    if body.len() as u64 > MANAGED_ARCHIVE_MAX_BYTES {
        return Err(managed_err(
            MANAGED_EXPANSION_EXCEEDED,
            format!(
                "approved source sent {} bytes, above the {MANAGED_ARCHIVE_MAX_BYTES} byte archive bound",
                body.len()
            ),
        ));
    }
    Ok(body)
}

fn managed_tar_octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field)
        .ok()?
        .trim_matches(|c| c == '\0' || c == ' ');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

/// Parses an uncompressed tar archive into named regular
/// files. Every header is validated before its content is
/// trusted: checksum, no absolute or escaping names, no
/// links or special entries (only regular files and
/// directories plus the allowlisted names), declared sizes
/// counted against the expansion bound before extraction.
fn managed_parse_tar(
    bytes: &[u8],
) -> Result<std::collections::BTreeMap<String, Vec<u8>>, GuideError> {
    use std::collections::BTreeMap;
    let unsafe_err = |detail: String| managed_err(MANAGED_ARCHIVE_UNSAFE, detail);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut offset = 0usize;
    let mut entries = 0usize;
    let mut total: u64 = 0;
    loop {
        if offset + 512 > bytes.len() {
            if bytes[offset..].iter().all(|b| *b == 0) {
                break;
            }
            return Err(unsafe_err(
                "tar archive ends mid-header; a truncated bundle is refused".to_string(),
            ));
        }
        let block = &bytes[offset..offset + 512];
        if block.iter().all(|b| *b == 0) {
            break;
        }
        entries += 1;
        if entries > MANAGED_ENTRIES_MAX {
            return Err(managed_err(
                MANAGED_EXPANSION_EXCEEDED,
                format!(
                    "tar archive exceeds the {MANAGED_ENTRIES_MAX} entry bound; refusing unbounded expansion"
                ),
            ));
        }
        // Header checksum: sum with the checksum field blanked.
        let stored = managed_tar_octal(&block[148..156])
            .ok_or_else(|| unsafe_err("tar header checksum field is not octal".to_string()))?;
        let computed: u64 = block
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    32
                } else {
                    u64::from(*b)
                }
            })
            .sum();
        if stored != computed {
            return Err(unsafe_err(format!(
                "tar header checksum mismatch (stored {stored}, computed {computed}); tampered archives are refused"
            )));
        }
        let name_bytes = &block[0..100];
        let name_end = name_bytes.iter().position(|b| *b == 0).unwrap_or(100);
        let mut name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
        let magic = &block[257..263];
        if magic == b"ustar\0" || magic == b"ustar " {
            let prefix = &block[345..500];
            let prefix_end = prefix.iter().position(|b| *b == 0).unwrap_or(prefix.len());
            let prefix = String::from_utf8_lossy(&prefix[..prefix_end]).into_owned();
            if !prefix.is_empty() {
                if name.is_empty() {
                    name = prefix;
                } else {
                    name = format!("{prefix}/{name}");
                }
            }
        }
        if name.is_empty() {
            return Err(unsafe_err("tar entry with an empty name".to_string()));
        }
        if name.starts_with('/') || name.split('/').any(|part| part == "..") {
            return Err(unsafe_err(format!(
                "tar entry `{name}` escapes the bundle root; refusing it"
            )));
        }
        let typeflag = block[156];
        let size = managed_tar_octal(&block[124..136])
            .ok_or_else(|| unsafe_err(format!("tar entry `{name}` size field is not octal")))?;
        if size > MANAGED_FILE_MAX_BYTES {
            return Err(managed_err(
                MANAGED_EXPANSION_EXCEEDED,
                format!(
                    "tar entry `{name}` declares {size} bytes, above the {MANAGED_FILE_MAX_BYTES} byte per-file bound"
                ),
            ));
        }
        total = total.saturating_add(size);
        if total > MANAGED_EXPANDED_MAX_BYTES {
            return Err(managed_err(
                MANAGED_EXPANSION_EXCEEDED,
                format!(
                    "tar archive expands beyond the {MANAGED_EXPANDED_MAX_BYTES} byte bound at entry `{name}`; refusing unbounded expansion"
                ),
            ));
        }
        let padded = size.div_ceil(512).saturating_mul(512) as usize;
        let data_start = offset + 512;
        if data_start + padded > bytes.len() {
            return Err(unsafe_err(format!(
                "tar entry `{name}` declares {size} bytes but the archive ends early"
            )));
        }
        match typeflag {
            b'0' | 0 => {
                let key = name.trim_end_matches('/').to_string();
                if !managed_allowlisted_entry(&key) {
                    return Err(unsafe_err(format!(
                        "tar entry `{key}` is not an allowlisted bundle file (ffmpeg, ffprobe, metadata.json, LICENSE*)"
                    )));
                }
                if files.contains_key(&key) {
                    return Err(unsafe_err(format!("duplicate tar entry `{key}`")));
                }
                files.insert(key, bytes[data_start..data_start + size as usize].to_vec());
            }
            b'5' => {
                // Directory entries carry no content; only
                // flat bundle files are expected, so a
                // directory is admitted only as a no-op.
            }
            other => {
                return Err(unsafe_err(format!(
                    "tar entry `{name}` has unsafe typeflag `{}` (links and special files are refused)",
                    other as char
                )));
            }
        }
        offset = data_start + padded;
    }
    Ok(files)
}

/// Reads a local directory bundle: flat regular files only
/// (no symlinks, no subdirectories), every entry
/// allowlisted, sizes bounded before any byte is read.
fn managed_read_dir_bundle(
    dir: &Path,
) -> Result<std::collections::BTreeMap<String, Vec<u8>>, GuideError> {
    use std::collections::BTreeMap;
    let unsafe_err = |detail: String| managed_err(MANAGED_ARCHIVE_UNSAFE, detail);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total: u64 = 0;
    let mut seen = 0usize;
    let entries = fs::read_dir(dir).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot read bundle directory {}: {e}", dir.display()),
        )
    })?;
    let mut paths: Vec<(String, PathBuf, u64)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            managed_err(
                IO_ERROR,
                format!("cannot list bundle directory {}: {e}", dir.display()),
            )
        })?;
        seen += 1;
        if seen > MANAGED_ENTRIES_MAX {
            return Err(managed_err(
                MANAGED_EXPANSION_EXCEEDED,
                format!("bundle directory exceeds the {MANAGED_ENTRIES_MAX} entry bound"),
            ));
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().map_err(|e| {
            managed_err(IO_ERROR, format!("cannot stat bundle entry `{name}`: {e}"))
        })?;
        if meta.file_type().is_symlink() {
            return Err(unsafe_err(format!(
                "bundle entry `{name}` is a symbolic link; refusing unsafe links"
            )));
        }
        if !meta.is_file() {
            return Err(unsafe_err(format!(
                "bundle entry `{name}` is not a regular file; subdirectories and special files are refused"
            )));
        }
        if !managed_allowlisted_entry(&name) {
            return Err(unsafe_err(format!(
                "bundle entry `{name}` is not an allowlisted bundle file (ffmpeg, ffprobe, metadata.json, LICENSE*)"
            )));
        }
        if meta.len() > MANAGED_FILE_MAX_BYTES {
            return Err(managed_err(
                MANAGED_EXPANSION_EXCEEDED,
                format!(
                    "bundle entry `{name}` is {} bytes, above the {MANAGED_FILE_MAX_BYTES} byte per-file bound",
                    meta.len()
                ),
            ));
        }
        total = total.saturating_add(meta.len());
        if total > MANAGED_EXPANDED_MAX_BYTES {
            return Err(managed_err(
                MANAGED_EXPANSION_EXCEEDED,
                format!(
                    "bundle expands beyond the {MANAGED_EXPANDED_MAX_BYTES} byte bound at entry `{name}`"
                ),
            ));
        }
        paths.push((name, entry.path(), meta.len()));
    }
    for (name, path, len) in paths {
        let cap = if name == "metadata.json" {
            MANAGED_METADATA_MAX_BYTES
        } else {
            MANAGED_FILE_MAX_BYTES
        };
        let bytes = managed_read_bounded(&path, cap.max(len))?;
        if bytes.len() as u64 != len {
            return Err(unsafe_err(format!(
                "bundle entry `{name}` changed size while being read"
            )));
        }
        files.insert(name, bytes);
    }
    Ok(files)
}

/// A bundle verified end to end but not yet activated:
/// plan, payload files and counters, ready to stage.
struct ManagedVerified {
    plan: ManagedInstallPlan,
    metadata: ManagedBundleMetadata,
    files: std::collections::BTreeMap<String, Vec<u8>>,
    counters: ManagedInstallCounters,
}

/// Runs every read-only verification of a managed install
/// (grant, catalog, approval, metadata authentication,
/// archive safety, component digests, space budget) and
/// returns the plan. Shared by `--plan` and activation, so
/// the plan shown before activation is exactly what stages.
fn managed_verify_bundle(request: &ManagedInstallRequest) -> Result<ManagedVerified, GuideError> {
    managed_verify_bundle_inner(request, true)
}

/// SAI-216: the same verification with the maintenance-grant
/// check factored out, so the read-only `outdated`/`--plan`
/// checks (AC1) can verify a candidate without granting
/// maintenance, while activation and rollback still require
/// it. Every other verification is identical.
fn managed_verify_bundle_inner(
    request: &ManagedInstallRequest,
    require_grant: bool,
) -> Result<ManagedVerified, GuideError> {
    use std::collections::BTreeMap;
    if require_grant {
        request
            .grant
            .require_maintenance()
            .map_err(|e| GuideError::new(e.code, e.message))?;
    }
    if request.target != crate::project::GUIDE_TARGET {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!(
                "tools install only supports --for {} in this increment; got `{}`",
                crate::project::GUIDE_TARGET,
                request.target
            ),
        ));
    }
    if !crate::calendar::is_valid_date(&request.today) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("today `{}` is not a YYYY-MM-DD date", request.today),
        ));
    }
    let project_dir = &request.project_dir;
    let project_canonical = fs::canonicalize(project_dir).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!(
                "project directory {} is not usable: {e}",
                project_dir.display()
            ),
        )
    })?;
    if !project_canonical.is_dir() {
        return Err(managed_err(
            IO_ERROR,
            format!(
                "project directory {} is not a directory",
                project_dir.display()
            ),
        ));
    }
    // Project hooks: neither the catalog nor a local bundle
    // source may live inside the project directory. Project
    // files are data (SAI-214); they never supply the trust
    // root or the code to install.
    let catalog_canonical = fs::canonicalize(&request.catalog_path).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!(
                "catalog {} is not readable: {e}",
                request.catalog_path.display()
            ),
        )
    })?;
    if catalog_canonical.starts_with(&project_canonical) {
        return Err(managed_err(
            MANAGED_PROJECT_HOOK_REJECTED,
            "the catalog lives inside the project directory; projects never supply their own trust root — move the catalog outside the project and name it with --catalog".to_string(),
        ));
    }
    if let Some(source) = &request.source
        && !source.contains("://")
        && let Ok(source_canonical) = fs::canonicalize(source)
        && source_canonical.starts_with(&project_canonical)
    {
        return Err(managed_err(
            MANAGED_PROJECT_HOOK_REJECTED,
            "the bundle source lives inside the project directory; projects never supply installable code — import the bundle from outside the project".to_string(),
        ));
    }
    if !managed_host_supported() {
        return Err(managed_err(
            MANAGED_PLATFORM_MISMATCH,
            format!(
                "managed install supports Linux x86_64 hosts only; this host is `{}`",
                crate::project::current_platform()
            ),
        ));
    }
    let catalog_bytes = managed_read_bounded(&request.catalog_path, MANAGED_CATALOG_MAX_BYTES)?;
    let catalog: ManagedCatalog = serde_json::from_slice(&catalog_bytes).map_err(|e| {
        managed_err(
            MANAGED_CATALOG_INVALID,
            format!("catalog does not parse as a managed catalog: {e}"),
        )
    })?;
    if catalog.schema != MANAGED_CATALOG_SCHEMA {
        return Err(managed_err(
            MANAGED_CATALOG_INVALID,
            format!(
                "catalog schema is `{}`; expected `{MANAGED_CATALOG_SCHEMA}`",
                catalog.schema
            ),
        ));
    }
    // Select the entry: by approved origin when a source was
    // named, else the sole entry for the target.
    let wanted = request.source.as_deref().map(managed_normalize_origin);
    let mut matches: Vec<&ManagedCatalogEntry> = catalog
        .entries
        .iter()
        .filter(|entry| entry.target == request.target)
        .filter(|entry| {
            wanted
                .as_deref()
                .is_none_or(|want| managed_normalize_origin(&entry.origin) == want)
        })
        .collect();
    if matches.len() != 1 {
        let detail = if request.source.is_some() {
            format!(
                "source `{}` is not an approved origin for `{}` in this catalog; refusing it (approved sources are exactly the catalog origins)",
                request.source.as_deref().unwrap_or_default(),
                request.target
            )
        } else {
            format!(
                "catalog holds {} entries for `{}`; name one approved source with --from",
                matches.len(),
                request.target
            )
        };
        return Err(managed_err(MANAGED_SOURCE_NOT_APPROVED, detail));
    }
    let entry = matches.pop().expect("exactly one match");
    if entry.revoked {
        return Err(managed_err(
            MANAGED_METADATA_REVOKED,
            format!(
                "catalog entry `{}` is revoked; refusing its bundle {}",
                entry.id, entry.version
            ),
        ));
    }
    managed_check_expiry(&entry.expires_on, &request.today, "catalog entry")?;
    if !managed_valid_hex(&entry.metadata_digest) || !managed_valid_hex(&entry.bundle_digest) {
        return Err(managed_err(
            MANAGED_CATALOG_INVALID,
            format!(
                "catalog entry `{}` pins a malformed digest (64 lowercase hex required)",
                entry.id
            ),
        ));
    }
    if entry.platform != crate::project::current_platform() {
        return Err(managed_err(
            MANAGED_PLATFORM_MISMATCH,
            format!(
                "catalog entry `{}` targets platform `{}` but this host is `{}`; refusing a wrong-platform bundle",
                entry.id,
                entry.platform,
                crate::project::current_platform()
            ),
        ));
    }
    if !MANAGED_ALLOWED_LICENSES.contains(&entry.license.as_str()) {
        return Err(managed_err(
            MANAGED_LICENSE_UNSUPPORTED,
            format!(
                "catalog entry `{}` license `{}` is outside the trusted policy {:?}; refusing it",
                entry.id, entry.license, MANAGED_ALLOWED_LICENSES
            ),
        ));
    }
    let source = request
        .source
        .clone()
        .unwrap_or_else(|| entry.origin.clone());
    if managed_normalize_origin(&source) != managed_normalize_origin(&entry.origin) {
        return Err(managed_err(
            MANAGED_SOURCE_NOT_APPROVED,
            format!(
                "source `{source}` does not match the approved origin `{}` for catalog entry `{}`",
                entry.origin, entry.id
            ),
        ));
    }
    // Load the bundle payload (still nothing launched).
    let mut requests_made: u32 = 0;
    let files: BTreeMap<String, Vec<u8>> = if let Some(url) = source.strip_prefix("http://") {
        let _ = url;
        requests_made += 1;
        let tar = managed_fetch_http_loopback(&source)?;
        managed_parse_tar(&tar)?
    } else if let Some(path_text) = source.strip_prefix("file://") {
        let path = PathBuf::from(path_text);
        managed_load_local_bundle(&path)?
    } else if source.starts_with("https://") {
        return Err(managed_err(
            MANAGED_SOURCE_NOT_APPROVED,
            format!(
                "source `{source}` uses https, which this increment does not implement (NOT_RUN for real network sources); use an approved local import or the loopback http fixture"
            ),
        ));
    } else {
        managed_load_local_bundle(Path::new(&source))?
    };
    let metadata_bytes = files.get("metadata.json").cloned().ok_or_else(|| {
        managed_err(
            MANAGED_METADATA_INVALID,
            "bundle holds no metadata.json; refusing an unidentified bundle".to_string(),
        )
    })?;
    if metadata_bytes.len() as u64 > MANAGED_METADATA_MAX_BYTES {
        return Err(managed_err(
            MANAGED_METADATA_INVALID,
            "bundle metadata exceeds the managed metadata bound".to_string(),
        ));
    }
    let metadata_digest = blake3::hash(&metadata_bytes).to_hex().to_string();
    if metadata_digest != entry.metadata_digest {
        return Err(managed_err(
            MANAGED_DIGEST_MISMATCH,
            format!(
                "bundle metadata digest {metadata_digest} does not match the catalog-pinned {} for entry `{}`; unauthenticated metadata is refused",
                entry.metadata_digest, entry.id
            ),
        ));
    }
    let metadata: ManagedBundleMetadata = serde_json::from_slice(&metadata_bytes).map_err(|e| {
        managed_err(
            MANAGED_METADATA_INVALID,
            format!("bundle metadata does not parse: {e}"),
        )
    })?;
    if metadata.schema != MANAGED_BUNDLE_SCHEMA {
        return Err(managed_err(
            MANAGED_METADATA_INVALID,
            format!(
                "bundle metadata schema is `{}`; expected `{MANAGED_BUNDLE_SCHEMA}`",
                metadata.schema
            ),
        ));
    }
    if metadata.revoked {
        return Err(managed_err(
            MANAGED_METADATA_REVOKED,
            format!(
                "bundle metadata for version {} is revoked; refusing it regardless of the catalog",
                metadata.version
            ),
        ));
    }
    managed_check_expiry(&metadata.expires_on, &request.today, "bundle metadata")?;
    if metadata.version != entry.version
        || metadata.license != entry.license
        || metadata.platform != entry.platform
        || metadata.expires_on != entry.expires_on
        || managed_normalize_origin(&metadata.origin) != managed_normalize_origin(&entry.origin)
    {
        return Err(managed_err(
            MANAGED_METADATA_INVALID,
            format!(
                "bundle metadata (version/license/platform/expiry/origin) disagrees with catalog entry `{}`; refusing inconsistent metadata",
                entry.id
            ),
        ));
    }
    if !MANAGED_ALLOWED_LICENSES.contains(&metadata.license.as_str()) {
        return Err(managed_err(
            MANAGED_LICENSE_UNSUPPORTED,
            format!(
                "bundle license `{}` is outside the trusted policy {:?}",
                metadata.license, MANAGED_ALLOWED_LICENSES
            ),
        ));
    }
    // Component shape: exactly the ffmpeg/ffprobe pair.
    let mut programs: Vec<&str> = metadata
        .components
        .iter()
        .map(|c| c.program.as_str())
        .collect();
    programs.sort_unstable();
    if programs != [FFMPEG_PROGRAM, FFPROBE_PROGRAM] {
        return Err(managed_err(
            MANAGED_METADATA_INVALID,
            format!(
                "bundle components {programs:?} are not exactly the {FFMPEG_PROGRAM}/{FFPROBE_PROGRAM} pair"
            ),
        ));
    }
    for component in &metadata.components {
        if component.size_bytes == 0 || !managed_valid_hex(&component.blake3_hex) {
            return Err(managed_err(
                MANAGED_METADATA_INVALID,
                format!(
                    "component `{}` identity is malformed (positive size and 64-hex digest required)",
                    component.program
                ),
            ));
        }
    }
    let expanded: u64 = metadata
        .components
        .iter()
        .map(|c| c.size_bytes)
        .sum::<u64>()
        .saturating_add(metadata_bytes.len() as u64);
    let budget = request
        .space_budget_bytes
        .unwrap_or(MANAGED_EXPANDED_MAX_BYTES);
    if expanded > budget {
        return Err(managed_err(
            MANAGED_INSUFFICIENT_SPACE,
            format!(
                "bundle needs {expanded} bytes expanded but the space budget allows {budget}; refusing to stage into insufficient space (no partial install was written)"
            ),
        ));
    }
    // Component bytes against the authenticated metadata.
    let mut bytes_verified: u64 = 0;
    for component in &metadata.components {
        let Some(bytes) = files.get(&component.program) else {
            return Err(managed_err(
                MANAGED_DIGEST_MISMATCH,
                format!(
                    "bundle is missing component `{}` named by its authenticated metadata",
                    component.program
                ),
            ));
        };
        if bytes.len() as u64 != component.size_bytes {
            return Err(managed_err(
                MANAGED_DIGEST_MISMATCH,
                format!(
                    "component `{}` is {} bytes, metadata declares {}; tampered bytes are refused",
                    component.program,
                    bytes.len(),
                    component.size_bytes
                ),
            ));
        }
        let digest = blake3::hash(bytes).to_hex().to_string();
        bytes_verified += bytes.len() as u64;
        if digest != component.blake3_hex {
            return Err(managed_err(
                MANAGED_DIGEST_MISMATCH,
                format!(
                    "component `{}` digest {digest} does not match authenticated metadata {}; tampered bytes are refused",
                    component.program, component.blake3_hex
                ),
            ));
        }
    }
    let bundle_digest = managed_bundle_digest(&metadata_digest, &metadata);
    if bundle_digest != entry.bundle_digest {
        return Err(managed_err(
            MANAGED_DIGEST_MISMATCH,
            format!(
                "bundle digest {bundle_digest} does not match the catalog-pinned {} for entry `{}`",
                entry.bundle_digest, entry.id
            ),
        ));
    }
    let entries_verified = files.len();
    let plan = ManagedInstallPlan {
        target: request.target.clone(),
        origin: entry.origin.clone(),
        version: metadata.version.clone(),
        license: metadata.license.clone(),
        platform: metadata.platform.clone(),
        size_bytes: expanded,
        metadata_digest,
        bundle_digest,
        expires_on: metadata.expires_on.clone(),
        affected_operations: vec![
            "guide.mp4 encode (libx264/fast/crf 17/yuv420p/mp4) through the managed pair",
        ],
        recovery: "re-running the same `tools install` completes the commit idempotently; the previous active selection keeps working until the new version, active file and project lock are all committed, and no partial executable is ever reachable".to_string(),
        requests_made,
    };
    Ok(ManagedVerified {
        plan,
        metadata,
        files,
        counters: ManagedInstallCounters {
            entries_verified,
            bytes_verified,
            requests_made,
        },
    })
}

fn managed_load_local_bundle(
    path: &Path,
) -> Result<std::collections::BTreeMap<String, Vec<u8>>, GuideError> {
    if path.is_dir() {
        return managed_read_dir_bundle(path);
    }
    if path.is_file() {
        let tar = managed_read_bounded(path, MANAGED_ARCHIVE_MAX_BYTES)?;
        return managed_parse_tar(&tar);
    }
    Err(managed_err(
        IO_ERROR,
        format!(
            "approved local source {} is neither a bundle directory nor a .tar file",
            path.display()
        ),
    ))
}

/// Read-only managed install plan (SAI-215 AC1): every
/// verification that does not activate, writes nothing and
/// launches no bundle binary. Requires the same
/// maintenance grant as activation.
pub fn plan_managed_install(
    request: &ManagedInstallRequest,
) -> Result<ManagedInstallPlan, GuideError> {
    Ok(managed_verify_bundle(request)?.plan)
}

fn managed_hashed_file(path: &Path) -> Result<(u64, String), GuideError> {
    crate::project::file_identity_digest(path).map_err(|e| GuideError::new(e.code, e.message))
}

pub(crate) fn managed_write_synced(path: &Path, bytes: &[u8], mode: u32) -> Result<(), GuideError> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| managed_err(IO_ERROR, format!("cannot stage {}: {e}", path.display())))?;
    file.write_all(bytes)
        .map_err(|e| managed_err(IO_ERROR, format!("cannot stage {}: {e}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| managed_err(IO_ERROR, format!("cannot chmod {}: {e}", path.display())))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    file.sync_all()
        .map_err(|e| managed_err(IO_ERROR, format!("cannot sync {}: {e}", path.display())))?;
    Ok(())
}

fn managed_crash(point: ManagedCrashPoint) -> GuideError {
    managed_err(
        MANAGED_INJECTED_CRASH,
        format!(
            "simulated crash injected after {point:?}; the install stopped exactly there, leaving the on-disk state a real crash would leave"
        ),
    )
}

/// Takes the per-cache install lock (SAI-215, reused by
/// SAI-216 update/rollback): one activation at a time per
/// cache; a concurrent request is refused before staging.
pub(crate) fn managed_acquire_cache_lock(root: &Path) -> Result<fs::File, GuideError> {
    let lock_path = root.join("install.lock");
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| {
            managed_err(
                IO_ERROR,
                format!("cannot open cache lock {}: {e}", lock_path.display()),
            )
        })?;
    match lock_file.try_lock() {
        Ok(()) => Ok(lock_file),
        Err(std::fs::TryLockError::WouldBlock) => Err(managed_err(
            MANAGED_INSTALL_IN_PROGRESS,
            format!(
                "another managed install holds {}; refusing a concurrent install (the active selection is untouched)",
                lock_path.display()
            ),
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(managed_err(
            IO_ERROR,
            format!("cannot lock the managed cache {}: {e}", lock_path.display()),
        )),
    }
}

/// Clears staging leftovers from crashed activations:
/// staged trees are never referenced by the active
/// selection, so removing them cannot break a live pair.
pub(crate) fn managed_clear_stale_stages(root: &Path) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".staging-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Stages verified bundle files privately (0700 directory,
/// synced files) under the cache. On ordinary failure the
/// stage is removed and nothing was published; a simulated
/// crash deliberately leaves it behind (caller decides).
fn managed_stage_verified(
    root: &Path,
    bundle_digest: &str,
    files: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<PathBuf, GuideError> {
    let stage = root.join(format!(
        ".staging-{}-{}",
        std::process::id(),
        &bundle_digest[..bundle_digest.len().min(16)]
    ));
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir(&stage).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot create staging {}: {e}", stage.display()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&stage, fs::Permissions::from_mode(0o700));
    }
    let staged = (|| -> Result<(), GuideError> {
        for (name, bytes) in files {
            let mode = if matches!(name.as_str(), FFMPEG_PROGRAM | FFPROBE_PROGRAM) {
                0o755
            } else {
                0o644
            };
            managed_write_synced(&stage.join(name), bytes, mode)?;
        }
        crate::publish::sync_dir(&stage).map_err(|e| {
            managed_err(
                IO_ERROR,
                format!("cannot sync staging {}: {e}", stage.display()),
            )
        })?;
        Ok(())
    })();
    if let Err(e) = staged {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    Ok(stage)
}

/// The real profile probe on a staged pair (SAI-215):
/// exact `libx264` listing under the staged ffmpeg
/// identity, a verified sibling ffprobe, and a synthetic
/// encode/decode round trip through both. Returns the
/// verified providers; on failure the error already carries
/// [`MANAGED_PROBE_FAILED`] and the caller removes the
/// stage.
fn managed_probe_staged_pair(
    stage: &Path,
) -> Result<(ResolvedProvider, ResolvedProvider), GuideError> {
    let probe_failed = |detail: String| -> GuideError {
        managed_err(
            MANAGED_PROBE_FAILED,
            format!("staged managed pair failed the real profile probe: {detail}"),
        )
    };
    let ffmpeg_facts = probe_encoder_facts_at(GUIDE_ENCODER, &stage.join(FFMPEG_PROGRAM));
    let Some(provider) = ffmpeg_facts.resolved else {
        return Err(probe_failed(format!(
            "[{}] {}",
            ffmpeg_facts
                .reason
                .unwrap_or(crate::headless_encode::ENCODER_NOT_LISTED),
            ffmpeg_facts.detail
        )));
    };
    let verifier_facts = probe_provider_facts_at(FFPROBE_PROGRAM, &stage.join(FFPROBE_PROGRAM));
    let Some(verifier) = verifier_facts.resolved else {
        return Err(probe_failed(format!(
            "sibling ffprobe rejected: [{}] {}",
            verifier_facts.reason.unwrap_or("provider_not_found"),
            verifier_facts.detail
        )));
    };
    let probe_movie = stage.join(".probe-guide.mp4");
    let synthetic = verify_synthetic_guide(&provider, Some(&verifier), &probe_movie);
    let _ = fs::remove_file(&probe_movie);
    if !synthetic.passed {
        return Err(probe_failed(format!(
            "[{}] {}",
            synthetic.reason.unwrap_or("verification_failed"),
            synthetic.detail
        )));
    }
    Ok((provider, verifier))
}

/// Staged bytes must still be the verified bytes after the
/// probe ran them (SAI-215).
fn managed_check_staged_bytes(
    stage: &Path,
    metadata: &ManagedBundleMetadata,
) -> Result<(), GuideError> {
    for component in &metadata.components {
        let (size, digest) = managed_hashed_file(&stage.join(&component.program))?;
        if size != component.size_bytes || digest != component.blake3_hex {
            return Err(managed_err(
                MANAGED_PROBE_FAILED,
                format!(
                    "staged managed pair failed the real profile probe: staged component `{}` changed after verification (size {size}, digest {digest})",
                    component.program
                ),
            ));
        }
    }
    Ok(())
}

/// Installs a verified managed FFmpeg bundle under a
/// maintenance grant (SAI-215 AC1-AC3): verifies the
/// catalog-approved bundle end to end, shows the plan to
/// `on_plan` before activation, stages privately in the
/// user cache, runs the real profile probe on the staged
/// pair, then commits in recoverable order — version
/// directory, active selection, project lock. Failures
/// before the version rename publish nothing and keep the
/// previous working selection; a crash between commits is
/// completed idempotently by re-running the same install.
pub fn install_managed_provider(
    request: &ManagedInstallRequest,
    on_plan: Option<&dyn Fn(&ManagedInstallPlan)>,
) -> Result<ManagedInstallReport, GuideError> {
    let verified = managed_verify_bundle(request)?;
    if let Some(show) = on_plan {
        show(&verified.plan);
    }
    let root = managed_cache_root(request.cache_dir.as_deref());
    let versions = root.join("versions");
    fs::create_dir_all(&versions).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot create managed cache {}: {e}", versions.display()),
        )
    })?;
    // One install at a time per cache: a second concurrent
    // request is refused before staging anything.
    let lock_file = managed_acquire_cache_lock(&root)?;
    // SAI-216: remember the selection being replaced so the
    // install receipt can name it for a later rollback.
    let previous_bundle_digest = managed_read_active(&root)?
        .map(|active| active.bundle_digest)
        .filter(|digest| digest != &verified.plan.bundle_digest);
    managed_clear_stale_stages(&root);
    let bundle_digest = verified.plan.bundle_digest.clone();
    // Stage privately; on any ordinary failure the stage is
    // removed and nothing was published. A simulated crash
    // deliberately leaves the stage behind.
    let stage = managed_stage_verified(&root, &bundle_digest, &verified.files)?;
    if request.crash_after == Some(ManagedCrashPoint::AfterStage) {
        return Err(managed_crash(ManagedCrashPoint::AfterStage));
    }
    // Real profile probe on the staged pair before commit.
    if let Err(e) = managed_probe_staged_pair(&stage) {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    // Staged bytes must still be the verified bytes.
    if let Err(e) = managed_check_staged_bytes(&stage, &verified.metadata) {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    // Commit 1: the immutable version directory (rename).
    let dest = managed_version_dir(&root, &bundle_digest);
    if dest.exists() {
        for component in &verified.metadata.components {
            let (size, digest) = managed_hashed_file(&dest.join(&component.program))?;
            if size != component.size_bytes || digest != component.blake3_hex {
                let _ = fs::remove_dir_all(&stage);
                return Err(managed_err(
                    MANAGED_DIGEST_MISMATCH,
                    format!(
                        "cached version {} component `{}` no longer matches its bundle digest; refusing to overwrite it — remove the corrupted cache version manually",
                        &bundle_digest[..16],
                        component.program
                    ),
                ));
            }
        }
        let _ = fs::remove_dir_all(&stage);
    } else {
        fs::rename(&stage, &dest).map_err(|e| {
            let _ = fs::remove_dir_all(&stage);
            managed_err(
                IO_ERROR,
                format!("cannot commit managed version {}: {e}", dest.display()),
            )
        })?;
        let _ = crate::publish::sync_dir(&versions);
        let _ = crate::publish::sync_dir(&root);
    }
    if request.crash_after == Some(ManagedCrashPoint::AfterVersionCommit) {
        return Err(managed_crash(ManagedCrashPoint::AfterVersionCommit));
    }
    // Commit 2: the active selection (atomic rename). The
    // pair digest is only known after adoption probes the
    // pair; write the selection now with the bundle identity
    // and rewrite it after adoption below.
    managed_write_active(&root, &bundle_digest, &verified.plan.version, "")?;
    if request.crash_after == Some(ManagedCrashPoint::AfterActiveWrite) {
        return Err(managed_crash(ManagedCrashPoint::AfterActiveWrite));
    }
    // Commit 3: the portable project lock (SAI-214 adoption
    // of the cached pair as `managed` with the bundle digest
    // as its trusted artifact).
    let adopted = crate::project::adopt_provider(&crate::project::AdoptRequest {
        project_dir: request.project_dir.clone(),
        target: request.target.clone(),
        ffmpeg: dest.join(FFMPEG_PROGRAM),
        ffprobe: Some(dest.join(FFPROBE_PROGRAM)),
        origin: Some("managed".to_string()),
        artifact_digest: Some(bundle_digest.clone()),
    })
    .map_err(|e| GuideError::new(e.code, e.message))?;
    // Record the committed pair digest in the selection.
    managed_write_active(
        &root,
        &bundle_digest,
        &verified.plan.version,
        &adopted.pair_digest,
    )?;
    // SAI-216: record the install receipt later jobs and
    // rollback resolve from. A history failure surfaces as
    // an install failure; the selection stays committed and
    // a re-run of the same install completes idempotently.
    managed_append_history(
        &root,
        ManagedHistoryReceipt {
            schema: MANAGED_RECEIPT_SCHEMA.to_string(),
            kind: "install".to_string(),
            date: request.today.clone(),
            bundle_digest: bundle_digest.clone(),
            version: verified.plan.version.clone(),
            previous_bundle_digest,
            pair_digest: adopted.pair_digest.clone(),
            locks: vec![ManagedLockReceipt {
                project: managed_project_label(&request.project_dir),
                lock_digest: adopted.lock_digest.clone(),
                bundle_digest: bundle_digest.clone(),
            }],
            gained_operations: Vec::new(),
            lost_operations: Vec::new(),
            requests_made: verified.counters.requests_made,
            new_world_samples: 0,
        },
    )?;
    drop(lock_file);
    Ok(ManagedInstallReport {
        schema: MANAGED_INSTALL_SCHEMA,
        plan: verified.plan,
        pair_digest: adopted.pair_digest,
        lock_digest: adopted.lock_digest,
        active: true,
        components: adopted.components,
        counters: verified.counters,
    })
}

/// Resolves a `managed` project lock from the private user
/// cache (SAI-215 AC4): the locked pair verbatim inside its
/// cache version directory, through the same SAI-214 locked
/// resolution with that directory as the only PATH entry.
/// `Ok(None)` when no lock (or a non-managed lock) applies —
/// the caller keeps its existing PATH behaviour. A managed
/// lock whose cache version is absent fails explicitly with
/// [`MANAGED_CACHE_MISSING`]; nothing is downloaded and no
/// other provider is substituted.
pub fn resolve_managed_cache(
    project_dir: &Path,
    target: &str,
    cache_dir: Option<&Path>,
) -> Result<Option<crate::project::LockedResolution>, GuideError> {
    let lock = crate::project::load_provider_lock(project_dir)
        .map_err(|e| GuideError::new(e.code, e.message))?;
    let Some(lock) = lock else {
        return Ok(None);
    };
    let Some(locked) = crate::project::locked_target(&lock, target) else {
        return Ok(None);
    };
    if locked.provenance.origin != "managed" {
        return Ok(None);
    }
    let digest = locked
        .provenance
        .trusted_artifact_digest
        .clone()
        .filter(|d| managed_valid_hex(d));
    let root = managed_cache_root(cache_dir);
    let Some(digest) = digest else {
        return Err(managed_err(
            MANAGED_CACHE_MISSING,
            format!(
                "managed lock for `{target}` names no trusted bundle digest; the pair cannot be restored from cache — re-run `tools install --for {target} --catalog <catalog> --maintenance-grant`"
            ),
        ));
    };
    let dir = managed_version_dir(&root, &digest);
    if !dir.is_dir() {
        return Err(managed_err(
            MANAGED_CACHE_MISSING,
            format!(
                "managed cache {} does not hold locked bundle {} for `{target}`; restore it with `tools install --for {target} --catalog <catalog> --maintenance-grant` — no other provider will be substituted and nothing was downloaded",
                root.display(),
                &digest[..digest.len().min(16)]
            ),
        ));
    }
    let path_var = std::env::join_paths([dir])
        .map_err(|e| managed_err(IO_ERROR, format!("cannot build managed cache path: {e}")))?;
    match crate::project::resolve_locked_provider_on(project_dir, target, &path_var) {
        Ok(Some(resolution)) => Ok(Some(resolution)),
        Ok(None) => Err(managed_err(
            MANAGED_CACHE_MISSING,
            format!(
                "managed cache {} holds no usable locked pair for `{target}`; restore it with `tools install --for {target} --catalog <catalog> --maintenance-grant`",
                root.display()
            ),
        )),
        Err(e) => Err(GuideError::new(e.code, e.message)),
    }
}

/// Validates a `managed` project lock against the private
/// user cache, offline (SAI-215 AC4): the same SAI-214
/// locked sync with the cache version directory as the
/// only PATH entry — zero requests, zero project writes.
/// A missing cache version fails explicitly with
/// [`MANAGED_CACHE_MISSING`].
pub fn sync_managed_locked(
    project_dir: &Path,
    target: &str,
    cache_dir: Option<&Path>,
) -> Result<crate::project::ToolsSyncReport, GuideError> {
    let lock = crate::project::load_provider_lock(project_dir)
        .map_err(|e| GuideError::new(e.code, e.message))?;
    let Some(lock) = lock else {
        return Err(managed_err(
            crate::project::TOOLS_LOCK_MISSING,
            format!(
                "no {} locks `{target}` in this project. Next action: install a managed provider first (`tools install --for {target} --catalog <catalog> --maintenance-grant`); sync never resolves one implicitly",
                crate::project::TOOLS_LOCK_FILE
            ),
        ));
    };
    let Some(locked) = crate::project::locked_target(&lock, target) else {
        return Err(managed_err(
            crate::project::TOOLS_LOCK_MISSING,
            format!(
                "the lock holds no entry for `{target}`. Next action: install a managed provider first (`tools install --for {target} --catalog <catalog> --maintenance-grant`)"
            ),
        ));
    };
    if locked.provenance.origin != "managed" {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!(
                "locked `{target}` pair is not managed (origin `{}`); sync it from PATH with the existing locked sync instead",
                locked.provenance.origin
            ),
        ));
    }
    let digest = locked
        .provenance
        .trusted_artifact_digest
        .clone()
        .filter(|d| managed_valid_hex(d))
        .ok_or_else(|| {
            managed_err(
                MANAGED_CACHE_MISSING,
                format!(
                    "managed lock for `{target}` names no trusted bundle digest; restore it with `tools install --for {target} --catalog <catalog> --maintenance-grant`"
                ),
            )
        })?;
    let root = managed_cache_root(cache_dir);
    let dir = managed_version_dir(&root, &digest);
    if !dir.is_dir() {
        return Err(managed_err(
            MANAGED_CACHE_MISSING,
            format!(
                "managed cache {} does not hold locked bundle {}; restore it with `tools install --for {target} --catalog <catalog> --maintenance-grant` — sync made no request and changed nothing",
                root.display(),
                &digest[..digest.len().min(16)]
            ),
        ));
    }
    let path_var = std::env::join_paths([dir])
        .map_err(|e| managed_err(IO_ERROR, format!("cannot build managed cache path: {e}")))?;
    crate::project::sync_tools_locked_on(project_dir, target, &path_var)
        .map_err(|e| GuideError::new(e.code, e.message))
}

// ---------------------------------------------------------------------------
// Managed update planning, activation and rollback (SAI-216).
//
// On top of the SAI-215 provider store: `tools outdated` and
// `tools update ffmpeg --plan` verify a catalog candidate
// exactly like an install (authenticated metadata, digests,
// revocation, expiry, platform, license — still launching no
// bundle binary for the verification itself), then inventory
// the current cached pair and the candidate through the
// shared SAI-212 capability probe cache. The inventory probe
// runs only `-version`/`-encoders` on digest-verified bytes
// (in place for a local directory source, from a private
// temporary copy for archive sources, removed afterwards);
// a read-only check never writes a lock, the active
// selection or any binary. `--apply` requires the reviewed
// plan digest over unchanged inputs (candidate, catalog,
// active selection, project locks, date), refuses a lost
// required capability, a non-newer candidate and revoked
// content, then reuses the SAI-215 private staging and
// probes every promised profile (guide default, rgb-master,
// narration AAC) on the staged pair before switching the
// version directory, active selection and project locks in
// recoverable order, recording a history receipt subsequent
// jobs bind to. Rollback re-activates a previously committed
// cache version offline — cached metadata is its trust
// basis, so a revoked or expired target is refused — and
// re-locks the named projects. Old version directories are
// never deleted, so a job bound to the previous pair keeps
// resolving its exact pair while new jobs bind the new one.
// No update path renders a project frame: the only encodes
// are the synthetic probes, and every report counts
// `new_world_samples: 0`.
// ---------------------------------------------------------------------------

/// One capability of a pair inventory (SAI-216): the
/// registry capability name and whether the exact encoder /
/// verifier is conclusively present under that identity.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedCapabilityInventory {
    /// Registry capability name (`ffmpeg.libx264`, ...).
    pub capability: String,
    /// Whether the capability conclusively passed its probe.
    pub present: bool,
    /// Stable probe rejection reason when absent.
    pub reason: Option<&'static str>,
}

/// Work counters of one update check/activation (SAI-216).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedUpdateCounters {
    /// Inventory answers served from the shared capability
    /// cache without launching anything (SAI-212 targeted
    /// reuse: only a changed provider re-probes).
    pub capability_cache_hits: u64,
    /// Inventory capabilities actually probed (cache misses).
    pub capability_probes_run: u32,
    /// Requests made to the approved source (0 for local).
    pub requests_made: u32,
    /// Project world samples rendered: always zero, the
    /// update path encodes synthetic probes only.
    pub new_world_samples: u64,
}

/// The currently active managed bundle, when any (SAI-216).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedCurrentInfo {
    /// Active bundle digest.
    pub bundle_digest: String,
    /// Active bundle version.
    pub version: String,
    /// Pair digest recorded at activation (may be empty
    /// after a crash between the two active writes).
    pub pair_digest: String,
}

/// Per-project impact of one update plan (SAI-216): a
/// project is affected when its managed lock names a bundle
/// other than the candidate; its gained/lost operations are
/// the plan delta (empty for non-managed locks).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedProjectImpact {
    /// Path-free project label (see `managed_project_label`).
    pub project: String,
    /// Lock provenance origin (`managed`, `system`,
    /// `user-local`, or `none` without a lock).
    pub origin: String,
    /// Whether applying this plan would re-lock it.
    pub affected: bool,
    /// Bundle digest its lock currently names, when managed.
    pub current_bundle_digest: Option<String>,
    /// That bundle's version, when its cache metadata reads.
    pub current_version: Option<String>,
    /// Lock fingerprint of its current target entry.
    pub lock_digest: Option<String>,
    /// Operations gained for this project.
    pub gained_operations: Vec<String>,
    /// Operations lost for this project.
    pub lost_operations: Vec<String>,
}

/// The update plan shared by `tools outdated` and
/// `tools update ffmpeg --plan` (SAI-216 AC1): version,
/// source, download, trust changes and gained/lost
/// operations per affected project, plus the digest
/// `--apply` must present unchanged.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedUpdatePlan {
    /// Report schema (`saiakera.tools-outdated.v1` or
    /// `saiakera.tools-update-plan.v1`).
    pub schema: String,
    /// Locked target (`guide.mp4`).
    pub target: String,
    /// `outdated`, `up_to_date`, `downgrade_unsupported` or
    /// `no_current`.
    pub status: String,
    /// Active selection before the update, when any.
    pub current: Option<ManagedCurrentInfo>,
    /// Whether the current pair inventory was probed from
    /// the cache (false when no current bundle is cached).
    pub current_known: bool,
    /// Candidate bundle version.
    pub candidate_version: String,
    /// Approved origin the candidate resolves from.
    pub candidate_origin: String,
    /// Candidate license.
    pub candidate_license: String,
    /// Candidate platform.
    pub candidate_platform: String,
    /// Candidate expiry date.
    pub candidate_expires_on: String,
    /// Canonical candidate bundle digest.
    pub candidate_bundle_digest: String,
    /// Blake3 of the candidate metadata bytes.
    pub candidate_metadata_digest: String,
    /// Expanded bytes an apply would stage (the download /
    /// import size for this source kind).
    pub download_bytes: u64,
    /// Requests the verification itself made (0 for local).
    pub download_requests: u32,
    /// Human-readable trust-field changes current -> candidate.
    pub trust_changes: Vec<String>,
    /// Capability inventory of the current pair.
    pub capabilities_before: Vec<ManagedCapabilityInventory>,
    /// Capability inventory of the candidate pair.
    pub capabilities_after: Vec<ManagedCapabilityInventory>,
    /// Capabilities present after but not before.
    pub gained_capabilities: Vec<String>,
    /// Capabilities present before but not after.
    pub lost_capabilities: Vec<String>,
    /// Lost capabilities a required edge needs (apply refuses).
    pub lost_required_capabilities: Vec<String>,
    /// Operation profiles available after but not before.
    pub gained_operations: Vec<String>,
    /// Operation profiles available before but not after.
    pub lost_operations: Vec<String>,
    /// Per-project impact, in request order.
    pub projects: Vec<ManagedProjectImpact>,
    /// Digest over candidate, catalog, active selection,
    /// project locks and date: what `--apply` re-derives and
    /// compares (a mismatch is a stale plan).
    pub plan_digest: String,
    /// How a failed or interrupted apply recovers.
    pub recovery: String,
    /// Observed work counters.
    pub counters: ManagedUpdateCounters,
}

/// One managed update request (SAI-216). `projects` are the
/// registered projects the update restructures: each named
/// project with a managed lock is re-locked on apply and
/// rolled back on rollback; the list is never empty (the
/// CLI defaults it to the current directory).
#[derive(Clone, Debug)]
pub struct ManagedUpdateRequest {
    /// Projects whose managed locks the update moves.
    pub projects: Vec<PathBuf>,
    /// Target to lock (`guide.mp4`).
    pub target: String,
    /// Approved candidate source; `None` asks for the
    /// catalog's sole entry for the target.
    pub source: Option<String>,
    /// Trusted catalog file (explicit operator trust root).
    pub catalog_path: PathBuf,
    /// Managed cache root override; `None` resolves the
    /// default per-user cache.
    pub cache_dir: Option<PathBuf>,
    /// Maintenance grant covering activation/rollback.
    /// Read-only checks (`outdated`, `--plan`) do not
    /// require it; the library ignores it there.
    pub grant: crate::jobs::MaintenanceGrant,
    /// Reference date (`YYYY-MM-DD`) for expiry checks and
    /// the plan digest.
    pub today: String,
    /// Simulated crash seam (tests only; CLI never sets it).
    pub crash_after: Option<ManagedCrashPoint>,
}

/// Successful `tools update ffmpeg --apply` report (SAI-216).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedUpdateReport {
    /// Report schema (`saiakera.tools-update.v1`).
    pub schema: &'static str,
    /// The reviewed plan this activation discharged.
    pub plan: ManagedUpdatePlan,
    /// Bundle digest replaced, when any.
    pub previous_bundle_digest: Option<String>,
    /// Pair digest of the newly active pair: the binding
    /// subsequent jobs mint their backend names from.
    pub pair_digest: String,
    /// Project locks committed with the activation.
    pub locks: Vec<ManagedLockReceipt>,
    /// Blake3 of the committed history document (the new
    /// receipt is its last entry).
    pub receipt_digest: String,
    /// Verification work counters of the staged candidate.
    pub counters: ManagedInstallCounters,
}

/// One managed rollback request (SAI-216): offline by
/// construction — no catalog, no source, zero requests.
#[derive(Clone, Debug)]
pub struct ManagedRollbackRequest {
    /// Projects whose managed locks the rollback restores.
    pub projects: Vec<PathBuf>,
    /// Target to lock (`guide.mp4`).
    pub target: String,
    /// Explicit cached bundle to restore; `None` resolves
    /// the previous digest from the history receipts.
    pub to_bundle_digest: Option<String>,
    /// Managed cache root override.
    pub cache_dir: Option<PathBuf>,
    /// Maintenance grant covering the rollback.
    pub grant: crate::jobs::MaintenanceGrant,
    /// Reference date (`YYYY-MM-DD`) for the target expiry.
    pub today: String,
    /// Simulated crash seam (tests only; CLI never sets it).
    pub crash_after: Option<ManagedCrashPoint>,
}

/// Successful `tools update ffmpeg --rollback` report (SAI-216).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedRollbackReport {
    /// Report schema (`saiakera.tools-rollback.v1`).
    pub schema: &'static str,
    /// Bundle digest active before the rollback, when any.
    pub from_bundle_digest: Option<String>,
    /// Bundle digest restored.
    pub to_bundle_digest: String,
    /// Restored bundle version.
    pub version: String,
    /// Pair digest of the restored pair.
    pub pair_digest: String,
    /// Project locks committed with the rollback.
    pub locks: Vec<ManagedLockReceipt>,
    /// Blake3 of the committed history document.
    pub receipt_digest: String,
    /// Requests made: rollback is offline, always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// Inventories one ffmpeg/ffprobe pair through the shared
/// SAI-212 capability cache: exact `libx264`, `libx264rgb`
/// and `aac` listings plus the ffprobe verifier. Returns
/// the inventory and `(cache_hits, probes_run)` for the call.
fn managed_capability_inventory(
    ffmpeg: &Path,
    ffprobe: &Path,
) -> (Vec<ManagedCapabilityInventory>, u64, u32) {
    let cache = crate::headless_encode::shared_capability_cache();
    let mut hits = 0u64;
    let mut misses = 0u32;
    let mut inventory = Vec::new();
    for (capability, encoder, profile) in [
        (
            crate::discovery::CAPABILITY_LIBX264,
            GUIDE_ENCODER,
            "default",
        ),
        (
            crate::discovery::CAPABILITY_LIBX264RGB,
            RGB_ENCODER,
            "rgb-master",
        ),
        (crate::discovery::CAPABILITY_AAC, AUDIO_ENCODER, "default"),
    ] {
        let (evidence, hit) = cache.encoder_evidence(capability, encoder, ffmpeg, profile);
        if hit {
            hits += 1;
        } else {
            misses += 1;
        }
        inventory.push(ManagedCapabilityInventory {
            capability: capability.to_string(),
            present: evidence.present,
            reason: evidence.reason,
        });
    }
    let (evidence, hit) = cache.provider_evidence(
        crate::discovery::CAPABILITY_FFPROBE,
        FFPROBE_PROGRAM,
        ffprobe,
        "default",
    );
    if hit {
        hits += 1;
    } else {
        misses += 1;
    }
    inventory.push(ManagedCapabilityInventory {
        capability: crate::discovery::CAPABILITY_FFPROBE.to_string(),
        present: evidence.present,
        reason: evidence.reason,
    });
    (inventory, hits, misses)
}

/// Operation-profile labels available under one inventory
/// (SAI-216): a profile is available when every *required*
/// edge constraining it is present; alternative and
/// optional edges never gate availability (SAI-212).
fn managed_available_operations(
    inventory: &[ManagedCapabilityInventory],
) -> std::collections::BTreeSet<String> {
    let present = |capability: &str| {
        inventory
            .iter()
            .find(|item| item.capability == capability)
            .is_some_and(|item| item.present)
    };
    let mut pairs: Vec<(&'static str, &'static str)> = Vec::new();
    for edge in crate::discovery::CAPABILITY_EDGES {
        let pair = (edge.operation, edge.profile.unwrap_or("default"));
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    let mut available = std::collections::BTreeSet::new();
    for (operation, profile) in pairs {
        let blocked = crate::discovery::CAPABILITY_EDGES
            .iter()
            .filter(|edge| {
                edge.operation == operation
                    && edge.profile.unwrap_or("default") == profile
                    && edge.kind == crate::discovery::CapabilityEdgeKind::Required
            })
            .any(|edge| !present(edge.capability));
        if !blocked {
            available.insert(if profile == "default" {
                operation.to_string()
            } else {
                format!("{operation}:{profile}")
            });
        }
    }
    available
}

/// Projects one managed capability inventory onto the
/// shared lifecycle observation (SAI-248): only
/// conclusively present capabilities count as observed,
/// exactly like the inventory's own `present` flag, so
/// the shared diff sees the same sets the managed plan
/// reported before this consolidation.
fn managed_inventory_observed(
    inventory: &[ManagedCapabilityInventory],
    instance_id: &str,
) -> crate::provider_lifecycle::ObservedInstance {
    crate::provider_lifecycle::ObservedInstance {
        provider_id: "ffmpeg".to_string(),
        instance_id: instance_id.to_string(),
        version: String::new(),
        platform: String::new(),
        capabilities: inventory
            .iter()
            .filter(|item| item.present)
            .map(|item| item.capability.clone())
            .collect(),
        size_bytes: 0,
        origin: "managed".to_string(),
        ownership: "user".to_string(),
        license: "unknown".to_string(),
        revoked: false,
        expires_on: None,
    }
}

/// The required capability set the managed update gate
/// refuses to lose (SAI-216 AC2): every capability a
/// `Required` capability edge needs (SAI-212), derived
/// from the registry so the gate tracks it. This is
/// deliberately wider than the single-profile
/// [`crate::provider_lifecycle::DesiredProfile::ffmpeg_guide`]
/// requirement: losing `libx264rgb` breaks the promised
/// rgb-master profile even though the default guide
/// profile does not need it, so the shared diff must be
/// fed this union — never the narrower profile — or the
/// refusal would silently weaken.
fn managed_required_capabilities() -> Vec<String> {
    let mut required: Vec<String> = Vec::new();
    for edge in crate::discovery::CAPABILITY_EDGES {
        if edge.kind == crate::discovery::CapabilityEdgeKind::Required
            && !required
                .iter()
                .any(|capability| capability == edge.capability)
        {
            required.push(edge.capability.to_string());
        }
    }
    required
}

/// Numeric dotted-version comparison (`9.0.10` > `9.0.2`):
/// each segment's leading digits as a number, shorter
/// versions padded with zeros.
fn managed_version_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let segment = |text: &str| -> u64 {
        text.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    };
    let a: Vec<u64> = left.split('.').map(segment).collect();
    let b: Vec<u64> = right.split('.').map(segment).collect();
    for index in 0..a.len().max(b.len()) {
        let ordering = a
            .get(index)
            .copied()
            .unwrap_or(0)
            .cmp(&b.get(index).copied().unwrap_or(0));
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    std::cmp::Ordering::Equal
}

/// Reads one committed version's metadata from the cache,
/// when present and parseable (SAI-216 trust comparison).
fn managed_cached_metadata(root: &Path, bundle_digest: &str) -> Option<ManagedBundleMetadata> {
    let path = managed_version_dir(root, bundle_digest).join("metadata.json");
    let raw = managed_read_bounded(&path, MANAGED_METADATA_MAX_BYTES).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Locates the candidate pair for the read-only inventory
/// probe (SAI-216): in place when the approved source is a
/// local bundle directory (digest-verified bytes, stable
/// path for the capability cache); otherwise a private
/// temporary copy of the verified bytes the caller removes.
/// Returns `(ffmpeg, ffprobe, temp_dir_to_remove)`.
fn managed_candidate_probe_paths(
    request: &ManagedUpdateRequest,
    verified: &ManagedVerified,
) -> Result<(PathBuf, PathBuf, Option<PathBuf>), GuideError> {
    let source = request
        .source
        .clone()
        .unwrap_or_else(|| verified.plan.origin.clone());
    let local_dir = source
        .strip_prefix("file://")
        .map(PathBuf::from)
        .or_else(|| {
            if source.contains("://") {
                None
            } else {
                Some(PathBuf::from(&source))
            }
        });
    if let Some(dir) = local_dir
        && dir.join(FFMPEG_PROGRAM).is_file()
        && dir.join(FFPROBE_PROGRAM).is_file()
    {
        return Ok((dir.join(FFMPEG_PROGRAM), dir.join(FFPROBE_PROGRAM), None));
    }
    let temp = std::env::temp_dir().join(format!(
        "saiakera-inventory-{}-{}",
        std::process::id(),
        &verified.plan.bundle_digest[..16]
    ));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir(&temp).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot create inventory probe dir {}: {e}", temp.display()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o700));
    }
    for program in [FFMPEG_PROGRAM, FFPROBE_PROGRAM] {
        let Some(bytes) = verified.files.get(program) else {
            let _ = fs::remove_dir_all(&temp);
            return Err(managed_err(
                MANAGED_METADATA_INVALID,
                format!("verified candidate holds no `{program}` bytes to inventory"),
            ));
        };
        if let Err(e) = managed_write_synced(&temp.join(program), bytes, 0o755) {
            let _ = fs::remove_dir_all(&temp);
            return Err(e);
        }
    }
    Ok((
        temp.join(FFMPEG_PROGRAM),
        temp.join(FFPROBE_PROGRAM),
        Some(temp),
    ))
}

/// Computes the update plan and keeps the verified
/// candidate for `--apply` (SAI-216): one verification path
/// for the read-only checks and activation, so the reviewed
/// plan is exactly what stages. Writes nothing: no lock, no
/// active selection, no cache entry (the inventory temp
/// copy for archive sources is removed before returning).
fn managed_compute_update_plan(
    request: &ManagedUpdateRequest,
    require_grant: bool,
    schema: &str,
) -> Result<(ManagedUpdatePlan, ManagedVerified), GuideError> {
    if request.projects.is_empty() {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "a managed update names at least one project (the CLI defaults to the current directory)".to_string(),
        ));
    }
    if !crate::calendar::is_valid_date(&request.today) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("today `{}` is not a YYYY-MM-DD date", request.today),
        ));
    }
    // Project-hook check for every named project (the
    // single-project verification repeats it for the first).
    let catalog_canonical = fs::canonicalize(&request.catalog_path).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!(
                "catalog {} is not readable: {e}",
                request.catalog_path.display()
            ),
        )
    })?;
    for project in &request.projects {
        let canonical = fs::canonicalize(project).map_err(|e| {
            managed_err(
                IO_ERROR,
                format!("project directory {} is not usable: {e}", project.display()),
            )
        })?;
        if catalog_canonical.starts_with(&canonical) {
            return Err(managed_err(
                MANAGED_PROJECT_HOOK_REJECTED,
                "the catalog lives inside a named project directory; projects never supply their own trust root — move the catalog outside the projects and name it with --catalog".to_string(),
            ));
        }
    }
    let install_request = ManagedInstallRequest {
        project_dir: request.projects[0].clone(),
        target: request.target.clone(),
        source: request.source.clone(),
        catalog_path: request.catalog_path.clone(),
        cache_dir: request.cache_dir.clone(),
        grant: request.grant.clone(),
        today: request.today.clone(),
        space_budget_bytes: None,
        crash_after: None,
    };
    let verified = managed_verify_bundle_inner(&install_request, require_grant)?;
    let root = managed_cache_root(request.cache_dir.as_deref());
    let active = managed_read_active(&root)?;
    let current_metadata = active
        .as_ref()
        .and_then(|item| managed_cached_metadata(&root, &item.bundle_digest));
    let status = match &active {
        None => "no_current".to_string(),
        Some(item) if item.bundle_digest == verified.plan.bundle_digest => "up_to_date".to_string(),
        Some(item) => {
            let current_version = current_metadata
                .as_ref()
                .map(|metadata| metadata.version.clone())
                .unwrap_or_else(|| item.version.clone());
            if managed_version_cmp(&verified.plan.version, &current_version)
                == std::cmp::Ordering::Greater
            {
                "outdated".to_string()
            } else {
                "downgrade_unsupported".to_string()
            }
        }
    };
    // Current inventory from the cached pair (when present).
    let mut cache_hits = 0u64;
    let mut probes_run = 0u32;
    let mut capabilities_before = Vec::new();
    let mut current_known = false;
    if let Some(item) = &active {
        let dir = managed_version_dir(&root, &item.bundle_digest);
        if dir.join(FFMPEG_PROGRAM).is_file() {
            let (inventory, hits, misses) =
                managed_capability_inventory(&dir.join(FFMPEG_PROGRAM), &dir.join(FFPROBE_PROGRAM));
            capabilities_before = inventory;
            cache_hits += hits;
            probes_run += misses;
            current_known = true;
        }
    }
    // Candidate inventory on the digest-verified bytes.
    let (candidate_ffmpeg, candidate_ffprobe, temp_dir) =
        managed_candidate_probe_paths(request, &verified)?;
    let (capabilities_after, hits, misses) =
        managed_capability_inventory(&candidate_ffmpeg, &candidate_ffprobe);
    if let Some(dir) = &temp_dir {
        let _ = fs::remove_dir_all(dir);
    }
    cache_hits += hits;
    probes_run += misses;
    // Shared capability diff (SAI-226/234 seam, SAI-248):
    // the managed gate refuses exactly when the shared
    // diff reports a lost required capability, with the
    // required set fed to it being every `Required` edge
    // capability (see `managed_required_capabilities`).
    // An unknown current inventory diffs from nothing,
    // like a first activation: nothing can be lost. The
    // diff reports sorted sets; the inventories keep
    // their probe order in the plan's inventory fields.
    let desired = crate::provider_lifecycle::DesiredProfile {
        provider_id: "ffmpeg".to_string(),
        target: request.target.clone(),
        required_capabilities: managed_required_capabilities(),
        platform: None,
        space_budget_bytes: None,
    };
    let current_observed = if current_known {
        Some(managed_inventory_observed(
            &capabilities_before,
            active
                .as_ref()
                .map(|item| item.bundle_digest.as_str())
                .unwrap_or_default(),
        ))
    } else {
        None
    };
    let candidate_observed =
        managed_inventory_observed(&capabilities_after, &verified.plan.bundle_digest);
    let diff = crate::provider_lifecycle::capability_diff(
        current_observed.as_ref(),
        &candidate_observed,
        &desired,
    );
    let gained_capabilities = diff.gained_capabilities;
    let lost_capabilities = diff.lost_capabilities;
    let lost_required_capabilities = diff.lost_required_capabilities;
    let operations_before = managed_available_operations(&capabilities_before);
    let operations_after = managed_available_operations(&capabilities_after);
    let gained_operations: Vec<String> = if current_known {
        operations_after
            .difference(&operations_before)
            .cloned()
            .collect()
    } else {
        operations_after.iter().cloned().collect()
    };
    let lost_operations: Vec<String> = if current_known {
        operations_before
            .difference(&operations_after)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    // Trust changes current -> candidate.
    let mut trust_changes = Vec::new();
    match &current_metadata {
        Some(current) => {
            let mut diff = |field: &str, before: &str, after: &str| {
                if before != after {
                    trust_changes.push(format!("{field}: {before} -> {after}"));
                }
            };
            diff("version", &current.version, &verified.metadata.version);
            diff("license", &current.license, &verified.metadata.license);
            diff("platform", &current.platform, &verified.metadata.platform);
            diff(
                "expires_on",
                &current.expires_on,
                &verified.metadata.expires_on,
            );
            diff("origin", &current.origin, &verified.metadata.origin);
            if active
                .as_ref()
                .is_some_and(|item| item.bundle_digest != verified.plan.bundle_digest)
            {
                trust_changes.push(format!(
                    "bundle digest changes (metadata {})",
                    &verified.plan.metadata_digest[..16]
                ));
            }
        }
        None => {
            trust_changes.push(
                "no current managed bundle metadata in cache; the candidate becomes the first managed selection"
                    .to_string(),
            );
            trust_changes.push(format!(
                "candidate license {} expires {}",
                verified.metadata.license, verified.metadata.expires_on
            ));
        }
    }
    if trust_changes.is_empty() {
        trust_changes.push("trust fields unchanged".to_string());
    }
    // Per-project impact.
    let mut projects = Vec::new();
    for project in &request.projects {
        let label = managed_project_label(project);
        let lock = crate::project::load_provider_lock(project)
            .map_err(|e| GuideError::new(e.code, e.message))?;
        let locked = lock
            .as_ref()
            .and_then(|lock| crate::project::locked_target(lock, &request.target));
        match locked {
            Some(locked) if locked.provenance.origin == "managed" => {
                let current_digest = locked.provenance.trusted_artifact_digest.clone();
                let affected =
                    current_digest.as_deref() != Some(verified.plan.bundle_digest.as_str());
                projects.push(ManagedProjectImpact {
                    project: label,
                    origin: locked.provenance.origin.clone(),
                    affected,
                    current_version: current_digest
                        .as_ref()
                        .and_then(|digest| managed_cached_metadata(&root, digest))
                        .map(|metadata| metadata.version),
                    current_bundle_digest: current_digest,
                    lock_digest: Some(crate::project::locked_target_digest(locked)),
                    gained_operations: if affected {
                        gained_operations.clone()
                    } else {
                        Vec::new()
                    },
                    lost_operations: if affected {
                        lost_operations.clone()
                    } else {
                        Vec::new()
                    },
                });
            }
            Some(locked) => projects.push(ManagedProjectImpact {
                project: label,
                origin: locked.provenance.origin.clone(),
                affected: false,
                current_bundle_digest: None,
                current_version: None,
                lock_digest: Some(crate::project::locked_target_digest(locked)),
                gained_operations: Vec::new(),
                lost_operations: Vec::new(),
            }),
            None => projects.push(ManagedProjectImpact {
                project: label,
                origin: "none".to_string(),
                affected: false,
                current_bundle_digest: None,
                current_version: None,
                lock_digest: None,
                gained_operations: Vec::new(),
                lost_operations: Vec::new(),
            }),
        }
    }
    let catalog_bytes = managed_read_bounded(&request.catalog_path, MANAGED_CATALOG_MAX_BYTES)?;
    let catalog_digest = blake3::hash(&catalog_bytes).to_hex().to_string();
    let plan_basis = serde_json::json!([
        "saiakera.managed-update-plan-digest.v1",
        request.target,
        verified.plan.bundle_digest,
        catalog_digest,
        active
            .as_ref()
            .map(|item| item.bundle_digest.clone())
            .unwrap_or_default(),
        request.today,
        projects
            .iter()
            .map(|item| serde_json::json!([
                item.project,
                item.lock_digest.clone().unwrap_or_default(),
                item.current_bundle_digest.clone().unwrap_or_default(),
            ]))
            .collect::<Vec<_>>(),
    ]);
    let plan_digest = blake3::hash(plan_basis.to_string().as_bytes())
        .to_hex()
        .to_string();
    let plan = ManagedUpdatePlan {
        schema: schema.to_string(),
        target: request.target.clone(),
        status,
        current: active.as_ref().map(|item| ManagedCurrentInfo {
            bundle_digest: item.bundle_digest.clone(),
            version: item.version.clone(),
            pair_digest: item.pair_digest.clone(),
        }),
        current_known,
        candidate_version: verified.plan.version.clone(),
        candidate_origin: verified.plan.origin.clone(),
        candidate_license: verified.plan.license.clone(),
        candidate_platform: verified.plan.platform.clone(),
        candidate_expires_on: verified.plan.expires_on.clone(),
        candidate_bundle_digest: verified.plan.bundle_digest.clone(),
        candidate_metadata_digest: verified.plan.metadata_digest.clone(),
        download_bytes: verified.plan.size_bytes,
        download_requests: verified.counters.requests_made,
        trust_changes,
        capabilities_before,
        capabilities_after,
        gained_capabilities,
        lost_capabilities,
        lost_required_capabilities,
        gained_operations,
        lost_operations,
        projects,
        plan_digest,
        recovery: "a failed or interrupted apply keeps the previous active selection (old version directories are never deleted); re-running --plan and --apply with the fresh digest completes the switch, and `tools update ffmpeg --rollback` restores the prior authorized lock and artifact offline".to_string(),
        counters: ManagedUpdateCounters {
            capability_cache_hits: cache_hits,
            capability_probes_run: probes_run,
            requests_made: verified.counters.requests_made,
            new_world_samples: 0,
        },
    };
    Ok((plan, verified))
}

/// Read-only managed outdated check (SAI-216 AC1): the
/// candidate from the trusted catalog against the active
/// managed selection and every named project. Requires no
/// maintenance grant and writes nothing — no lock, no
/// active selection, no binary is updated by checking.
pub fn plan_managed_outdated(
    request: &ManagedUpdateRequest,
) -> Result<ManagedUpdatePlan, GuideError> {
    Ok(managed_compute_update_plan(request, false, MANAGED_OUTDATED_SCHEMA)?.0)
}

/// Read-only managed update plan (SAI-216 AC1): same facts
/// as [`plan_managed_outdated`] under the update-plan
/// schema, carrying the `plan_digest` `--apply` must
/// present. Writes nothing.
pub fn plan_managed_update(
    request: &ManagedUpdateRequest,
) -> Result<ManagedUpdatePlan, GuideError> {
    Ok(managed_compute_update_plan(request, false, MANAGED_UPDATE_PLAN_SCHEMA)?.0)
}

/// Applies a reviewed managed update (SAI-216 AC2/AC3):
/// requires the maintenance grant and the exact plan digest
/// from `--plan` over unchanged inputs, refuses a lost
/// required capability and any non-newer candidate, stages
/// privately, probes every promised profile on the staged
/// pair (guide default always; rgb-master and narration AAC
/// when the candidate lists them), then commits version
/// directory, active selection and every named project's
/// lock in recoverable order and records the history
/// receipt subsequent jobs bind to. Failures before the
/// version rename publish nothing and keep the previous
/// working selection; old version directories stay.
pub fn apply_managed_update(
    request: &ManagedUpdateRequest,
    expected_plan_digest: &str,
) -> Result<ManagedUpdateReport, GuideError> {
    let (plan, verified) = managed_compute_update_plan(request, true, MANAGED_UPDATE_PLAN_SCHEMA)?;
    if plan.plan_digest != expected_plan_digest {
        return Err(managed_err(
            MANAGED_PLAN_STALE,
            format!(
                "the reviewed plan digest {expected_plan_digest} does not match the current inputs (digest {}): the candidate, catalog, active selection, a project lock or the date changed since --plan; re-run `tools update ffmpeg --plan` and apply with its fresh digest — nothing was staged or switched",
                plan.plan_digest
            ),
        ));
    }
    match plan.status.as_str() {
        "outdated" | "no_current" => {}
        "up_to_date" => {
            return Err(managed_err(
                MANAGED_DOWNGRADE_UNSUPPORTED,
                format!(
                    "candidate {} is already the active managed bundle {}; there is nothing newer to apply (updates never reinstall sideways — use --rollback to return to a previous bundle)",
                    plan.candidate_version,
                    &plan.candidate_bundle_digest[..16]
                ),
            ));
        }
        _ => {
            return Err(managed_err(
                MANAGED_DOWNGRADE_UNSUPPORTED,
                format!(
                    "candidate version {} is not newer than the active managed version {}; downgrades are not supported by update — use `tools update ffmpeg --rollback` to return to a previously authorized bundle offline",
                    plan.candidate_version,
                    plan.current
                        .as_ref()
                        .map(|c| c.version.as_str())
                        .unwrap_or("unknown")
                ),
            ));
        }
    }
    if !plan.lost_required_capabilities.is_empty() {
        return Err(managed_err(
            MANAGED_CAPABILITY_LOST,
            format!(
                "candidate {} loses required capabilit{} {:?} (lost operations: {:?}); applying it would break a promised profile — keep the current managed pair or choose a candidate bundle that retains them; nothing was staged or switched",
                plan.candidate_version,
                if plan.lost_required_capabilities.len() == 1 {
                    "y"
                } else {
                    "ies"
                },
                plan.lost_required_capabilities,
                plan.lost_operations
            ),
        ));
    }
    let root = managed_cache_root(request.cache_dir.as_deref());
    let versions = root.join("versions");
    fs::create_dir_all(&versions).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot create managed cache {}: {e}", versions.display()),
        )
    })?;
    let lock_file = managed_acquire_cache_lock(&root)?;
    let previous_active = managed_read_active(&root)?;
    let previous_bundle_digest = previous_active
        .as_ref()
        .map(|active| active.bundle_digest.clone())
        .filter(|digest| digest != &plan.candidate_bundle_digest);
    managed_clear_stale_stages(&root);
    let bundle_digest = verified.plan.bundle_digest.clone();
    let stage = managed_stage_verified(&root, &bundle_digest, &verified.files)?;
    if request.crash_after == Some(ManagedCrashPoint::AfterStage) {
        return Err(managed_crash(ManagedCrashPoint::AfterStage));
    }
    // Probe every promised profile on the staged pair
    // before switching anything.
    let staged_probe = (|| -> Result<(), GuideError> {
        let (provider, verifier) = managed_probe_staged_pair(&stage)?;
        let present_after = |capability: &str| {
            plan.capabilities_after
                .iter()
                .find(|item| item.capability == capability)
                .is_some_and(|item| item.present)
        };
        if present_after(crate::discovery::CAPABILITY_LIBX264RGB) {
            let movie = stage.join(".probe-rgb.mp4");
            let outcome = verify_synthetic_rgb_master(&provider, Some(&verifier), &movie);
            let _ = fs::remove_file(&movie);
            if !outcome.passed {
                return Err(managed_err(
                    MANAGED_PROBE_FAILED,
                    format!(
                        "staged managed pair failed the real profile probe for the promised rgb-master profile: [{}] {}",
                        outcome.reason.unwrap_or("verification_failed"),
                        outcome.detail
                    ),
                ));
            }
        }
        if present_after(crate::discovery::CAPABILITY_AAC) {
            let movie = stage.join(".probe-aac.m4a");
            let outcome = verify_synthetic_aac(&provider, Some(&verifier), &movie);
            let _ = fs::remove_file(&movie);
            if !outcome.passed {
                return Err(managed_err(
                    MANAGED_PROBE_FAILED,
                    format!(
                        "staged managed pair failed the real profile probe for the promised narration-mix (AAC) profile: [{}] {}",
                        outcome.reason.unwrap_or("verification_failed"),
                        outcome.detail
                    ),
                ));
            }
        }
        Ok(())
    })();
    if let Err(e) = staged_probe {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    if let Err(e) = managed_check_staged_bytes(&stage, &verified.metadata) {
        let _ = fs::remove_dir_all(&stage);
        return Err(e);
    }
    // Commit 1: the immutable version directory (rename).
    let dest = managed_version_dir(&root, &bundle_digest);
    if dest.exists() {
        for component in &verified.metadata.components {
            let (size, digest) = managed_hashed_file(&dest.join(&component.program))?;
            if size != component.size_bytes || digest != component.blake3_hex {
                let _ = fs::remove_dir_all(&stage);
                return Err(managed_err(
                    MANAGED_DIGEST_MISMATCH,
                    format!(
                        "cached version {} component `{}` no longer matches its bundle digest; refusing to overwrite it — remove the corrupted cache version manually",
                        &bundle_digest[..16],
                        component.program
                    ),
                ));
            }
        }
        let _ = fs::remove_dir_all(&stage);
    } else {
        fs::rename(&stage, &dest).map_err(|e| {
            let _ = fs::remove_dir_all(&stage);
            managed_err(
                IO_ERROR,
                format!("cannot commit managed version {}: {e}", dest.display()),
            )
        })?;
        let _ = crate::publish::sync_dir(&versions);
        let _ = crate::publish::sync_dir(&root);
    }
    if request.crash_after == Some(ManagedCrashPoint::AfterVersionCommit) {
        return Err(managed_crash(ManagedCrashPoint::AfterVersionCommit));
    }
    // Commit 2: the active selection (atomic rename), then
    // the pair digest rewrite after adoption (as in install).
    managed_write_active(&root, &bundle_digest, &verified.plan.version, "")?;
    if request.crash_after == Some(ManagedCrashPoint::AfterActiveWrite) {
        return Err(managed_crash(ManagedCrashPoint::AfterActiveWrite));
    }
    // Commit 3: every named project's portable lock.
    let mut locks = Vec::new();
    let mut pair_digest = String::new();
    for project in &request.projects {
        let adopted = crate::project::adopt_provider(&crate::project::AdoptRequest {
            project_dir: project.clone(),
            target: request.target.clone(),
            ffmpeg: dest.join(FFMPEG_PROGRAM),
            ffprobe: Some(dest.join(FFPROBE_PROGRAM)),
            origin: Some("managed".to_string()),
            artifact_digest: Some(bundle_digest.clone()),
        })
        .map_err(|e| GuideError::new(e.code, e.message))?;
        pair_digest = adopted.pair_digest.clone();
        locks.push(ManagedLockReceipt {
            project: managed_project_label(project),
            lock_digest: adopted.lock_digest,
            bundle_digest: bundle_digest.clone(),
        });
    }
    managed_write_active(&root, &bundle_digest, &verified.plan.version, &pair_digest)?;
    let receipt_digest = managed_append_history(
        &root,
        ManagedHistoryReceipt {
            schema: MANAGED_RECEIPT_SCHEMA.to_string(),
            kind: "update".to_string(),
            date: request.today.clone(),
            bundle_digest: bundle_digest.clone(),
            version: verified.plan.version.clone(),
            previous_bundle_digest: previous_bundle_digest.clone(),
            pair_digest: pair_digest.clone(),
            locks: locks.clone(),
            gained_operations: plan.gained_operations.clone(),
            lost_operations: plan.lost_operations.clone(),
            requests_made: verified.counters.requests_made,
            new_world_samples: 0,
        },
    )?;
    drop(lock_file);
    Ok(ManagedUpdateReport {
        schema: MANAGED_UPDATE_SCHEMA,
        plan,
        previous_bundle_digest,
        pair_digest,
        locks,
        receipt_digest,
        counters: verified.counters,
    })
}

/// Rolls a managed update back offline (SAI-216 AC3):
/// re-activates a previously committed cache version and
/// restores every named project's prior authorized lock and
/// artifact, with zero requests. The target resolves from
/// `to_bundle_digest` or from the history receipts; its
/// cached metadata is the trust basis, so a revoked or
/// expired target is refused with the active selection
/// untouched. The restored pair must pass the real guide
/// probe before anything switches.
pub fn rollback_managed_update(
    request: &ManagedRollbackRequest,
) -> Result<ManagedRollbackReport, GuideError> {
    request
        .grant
        .require_maintenance()
        .map_err(|e| GuideError::new(e.code, e.message))?;
    if request.projects.is_empty() {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "a managed rollback names at least one project (the CLI defaults to the current directory)".to_string(),
        ));
    }
    if !crate::calendar::is_valid_date(&request.today) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("today `{}` is not a YYYY-MM-DD date", request.today),
        ));
    }
    if let Some(digest) = &request.to_bundle_digest
        && !managed_valid_hex(digest)
    {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("rollback target `{digest}` is not a 64 lowercase hex bundle digest"),
        ));
    }
    let root = managed_cache_root(request.cache_dir.as_deref());
    fs::create_dir_all(root.join("versions")).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot create managed cache {}: {e}", root.display()),
        )
    })?;
    let lock_file = managed_acquire_cache_lock(&root)?;
    let active = managed_read_active(&root)?;
    let from_bundle_digest = active.as_ref().map(|item| item.bundle_digest.clone());
    let target_digest = match &request.to_bundle_digest {
        Some(digest) => digest.clone(),
        None => {
            let receipts = managed_load_history(&root)?;
            let resolved = receipts
                .iter()
                .rev()
                .find_map(|receipt| {
                    if from_bundle_digest.as_deref() == Some(receipt.bundle_digest.as_str()) {
                        receipt.previous_bundle_digest.clone()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    receipts
                        .iter()
                        .rev()
                        .find_map(|receipt| receipt.previous_bundle_digest.clone())
                });
            resolved.ok_or_else(|| {
                managed_err(
                    MANAGED_NO_ROLLBACK_TARGET,
                    "no earlier managed bundle is recorded for this cache: install or update first, or name a cached bundle with --to=<bundle-digest>; the active selection is untouched".to_string(),
                )
            })?
        }
    };
    if from_bundle_digest.as_deref() == Some(target_digest.as_str()) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!(
                "rollback target {} is already the active managed bundle; nothing to roll back",
                &target_digest[..16]
            ),
        ));
    }
    let dir = managed_version_dir(&root, &target_digest);
    if !dir.is_dir() {
        return Err(managed_err(
            MANAGED_CACHE_MISSING,
            format!(
                "managed cache {} does not hold rollback bundle {}; it cannot be restored offline — choose another cached bundle with --to=<bundle-digest> or install an authorized bundle first; the active selection is untouched",
                root.display(),
                &target_digest[..16]
            ),
        ));
    }
    let metadata_path = dir.join("metadata.json");
    let metadata_raw = managed_read_bounded(&metadata_path, MANAGED_METADATA_MAX_BYTES)
        .map_err(|e| {
            managed_err(
                MANAGED_CACHE_MISSING,
                format!(
                    "cached rollback bundle {} has no readable metadata ({}); refusing to activate an unidentified pair — restore it with `tools install` first",
                    &target_digest[..16],
                    e.message
                ),
            )
        })?;
    let metadata: ManagedBundleMetadata = serde_json::from_slice(&metadata_raw).map_err(|e| {
        managed_err(
            MANAGED_METADATA_INVALID,
            format!(
                "cached rollback bundle {} metadata does not parse: {e}; refusing to activate it",
                &target_digest[..16]
            ),
        )
    })?;
    if metadata.revoked {
        return Err(managed_err(
            MANAGED_METADATA_REVOKED,
            format!(
                "rollback target bundle {} (version {}) is revoked: its cached metadata declares revoked=true, so rolling back to it is refused and the active selection is untouched — actionable next steps: keep the current authorized bundle, choose the last non-revoked cached bundle with --to=<bundle-digest>, or install an authorized bundle from the operator catalog",
                &target_digest[..16],
                metadata.version
            ),
        ));
    }
    managed_check_expiry(
        &metadata.expires_on,
        &request.today,
        "rollback target bundle metadata",
    )?;
    // Offline media check on the restored pair before switching.
    {
        let ffmpeg_facts = probe_encoder_facts_at(GUIDE_ENCODER, &dir.join(FFMPEG_PROGRAM));
        let Some(provider) = ffmpeg_facts.resolved else {
            return Err(managed_err(
                MANAGED_PROBE_FAILED,
                format!(
                    "rollback target pair failed the real profile probe: [{}] {} — the active selection is untouched",
                    ffmpeg_facts
                        .reason
                        .unwrap_or(crate::headless_encode::ENCODER_NOT_LISTED),
                    ffmpeg_facts.detail
                ),
            ));
        };
        let verifier_facts = probe_provider_facts_at(FFPROBE_PROGRAM, &dir.join(FFPROBE_PROGRAM));
        let Some(verifier) = verifier_facts.resolved else {
            return Err(managed_err(
                MANAGED_PROBE_FAILED,
                format!(
                    "rollback target pair failed the real profile probe: sibling ffprobe rejected: [{}] {} — the active selection is untouched",
                    verifier_facts.reason.unwrap_or("provider_not_found"),
                    verifier_facts.detail
                ),
            ));
        };
        let probe_movie = dir.join(".probe-rollback.mp4");
        let synthetic = verify_synthetic_guide(&provider, Some(&verifier), &probe_movie);
        let _ = fs::remove_file(&probe_movie);
        if !synthetic.passed {
            return Err(managed_err(
                MANAGED_PROBE_FAILED,
                format!(
                    "rollback target pair failed the real profile probe: [{}] {} — the active selection is untouched",
                    synthetic.reason.unwrap_or("verification_failed"),
                    synthetic.detail
                ),
            ));
        }
    }
    // Operation delta for the receipt (cache hits only).
    let (gained_operations, lost_operations) = {
        let (to_inventory, _, _) =
            managed_capability_inventory(&dir.join(FFMPEG_PROGRAM), &dir.join(FFPROBE_PROGRAM));
        let from_operations = match &from_bundle_digest {
            Some(digest) => {
                let from_dir = managed_version_dir(&root, digest);
                if from_dir.join(FFMPEG_PROGRAM).is_file() {
                    let (inventory, _, _) = managed_capability_inventory(
                        &from_dir.join(FFMPEG_PROGRAM),
                        &from_dir.join(FFPROBE_PROGRAM),
                    );
                    managed_available_operations(&inventory)
                } else {
                    std::collections::BTreeSet::new()
                }
            }
            None => std::collections::BTreeSet::new(),
        };
        let to_operations = managed_available_operations(&to_inventory);
        (
            to_operations
                .difference(&from_operations)
                .cloned()
                .collect::<Vec<String>>(),
            from_operations
                .difference(&to_operations)
                .cloned()
                .collect::<Vec<String>>(),
        )
    };
    managed_write_active(&root, &target_digest, &metadata.version, "")?;
    if request.crash_after == Some(ManagedCrashPoint::AfterActiveWrite) {
        return Err(managed_crash(ManagedCrashPoint::AfterActiveWrite));
    }
    let mut locks = Vec::new();
    let mut pair_digest = String::new();
    for project in &request.projects {
        let adopted = crate::project::adopt_provider(&crate::project::AdoptRequest {
            project_dir: project.clone(),
            target: request.target.clone(),
            ffmpeg: dir.join(FFMPEG_PROGRAM),
            ffprobe: Some(dir.join(FFPROBE_PROGRAM)),
            origin: Some("managed".to_string()),
            artifact_digest: Some(target_digest.clone()),
        })
        .map_err(|e| GuideError::new(e.code, e.message))?;
        pair_digest = adopted.pair_digest.clone();
        locks.push(ManagedLockReceipt {
            project: managed_project_label(project),
            lock_digest: adopted.lock_digest,
            bundle_digest: target_digest.clone(),
        });
    }
    managed_write_active(&root, &target_digest, &metadata.version, &pair_digest)?;
    let receipt_digest = managed_append_history(
        &root,
        ManagedHistoryReceipt {
            schema: MANAGED_RECEIPT_SCHEMA.to_string(),
            kind: "rollback".to_string(),
            date: request.today.clone(),
            bundle_digest: target_digest.clone(),
            version: metadata.version.clone(),
            previous_bundle_digest: from_bundle_digest.clone(),
            pair_digest: pair_digest.clone(),
            locks: locks.clone(),
            gained_operations,
            lost_operations,
            requests_made: 0,
            new_world_samples: 0,
        },
    )?;
    drop(lock_file);
    Ok(ManagedRollbackReport {
        schema: MANAGED_ROLLBACK_SCHEMA,
        from_bundle_digest,
        to_bundle_digest: target_digest,
        version: metadata.version,
        pair_digest,
        locks,
        receipt_digest,
        requests_made: 0,
        new_world_samples: 0,
    })
}

// ---------------------------------------------------------------------------
// Managed version retirement: remove and garbage collection (SAI-217).
//
// On top of the SAI-215/216 store: a version directory is
// garbage only when nothing references it — not the active
// selection, not the rollback target the next rollback would
// restore, not a registered project's managed pin, and not a
// live job lease (a non-terminal provider-bound job; stale
// `unknown`/expired leases protect exactly like active ones).
// Unknown ownership (no receipt/lock/active record names the
// pair), unreachable projects or job stores, symlinked or
// substituted contents and paths outside the managed root
// all stay retained until reconciled: planning fails closed
// rather than guessing. Plans are read-only and carry a
// `plan_digest` over versions, pins, leases, active/rollback
// selection, unreachable references, history and date;
// `--apply` requires the maintenance grant and that digest,
// rechecks every reference under the cache lock, and only
// then deletes the selected version(s), recording one
// `remove` history receipt per version. Repeating a completed
// removal reports `already_removed` instead of failing.
// ---------------------------------------------------------------------------

/// Work counters of one retirement plan or apply (SAI-217).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedRetireCounters {
    /// Version entries scanned in the managed cache.
    pub versions_scanned: usize,
    /// Registered projects scanned for pins.
    pub projects_scanned: usize,
    /// Job stores actually read for leases.
    pub job_stores_scanned: usize,
    /// Live job leases found across the scanned stores.
    pub leases_found: usize,
    /// Inventory answers served from the shared capability
    /// cache without launching anything.
    pub capability_cache_hits: u64,
    /// Inventory capabilities actually probed.
    pub capability_probes_run: u32,
    /// Requests made: retirement is offline, always zero.
    pub requests_made: u32,
    /// Project world samples rendered: always zero.
    pub new_world_samples: u64,
}

/// One cached version as a retirement plan sees it
/// (SAI-217): `retained` with every blocking reason, or
/// `removable` (reason `unused`) with its exact byte size.
/// Reason tokens: `active_selection`, `rollback_target`,
/// `project_pin`, `job_lease_active`, `job_lease_stale`,
/// `unknown_ownership`, `unreachable_reference`,
/// `unverified_contents`, `path_outside_root`, `unused`.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedVersionEntry {
    /// Cache version directory name (bundle digest, or the
    /// raw entry name for non-bundle entries).
    pub bundle_digest: String,
    /// Bundle version from verified cache metadata, when read.
    pub version: Option<String>,
    /// Bundle license from verified cache metadata, when read.
    pub license: Option<String>,
    /// Total regular-file bytes inside the version directory.
    pub size_bytes: u64,
    /// `retained` or `removable`.
    pub status: String,
    /// Every reason for that status, in check order.
    pub reasons: Vec<String>,
    /// Operation profiles this version's pair provides
    /// (empty when its contents did not verify).
    pub affected_operations: Vec<String>,
    /// Path-free labels of projects pinning this version.
    pub project_labels: Vec<String>,
    /// Live job leases bound to this version's pair.
    pub job_refs: Vec<crate::jobs::ProviderLeaseRef>,
    /// Pair digest naming this bundle, when any record does.
    pub pair_digest: Option<String>,
    /// Whether this is the active managed selection.
    pub active: bool,
    /// Whether a rollback now would restore this version.
    pub rollback_target: bool,
}

/// The retirement plan shared by `tools remove ffmpeg --plan`
/// and `tools gc --dry-run` (SAI-217 AC1): retained and
/// removable versions with reasons, affected operations and
/// expected recoverable bytes, plus the digest `--apply`
/// must present unchanged. Read-only: writes nothing.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedRetirePlan {
    /// Report schema (`saiakera.tools-remove-plan.v1` or
    /// `saiakera.tools-gc-plan.v1`).
    pub schema: String,
    /// Provider being retired (`ffmpeg`).
    pub provider: String,
    /// Selected bundle digest for a remove-one plan, when
    /// a selector was given (resolved from `--version`).
    pub selector_bundle_digest: Option<String>,
    /// Every version entry in the cache, name order.
    pub versions: Vec<ManagedVersionEntry>,
    /// Entries whose status is `retained`.
    pub retained_count: usize,
    /// Entries whose status is `removable`.
    pub removable_count: usize,
    /// Bytes an apply would reclaim from the removable set.
    pub expected_recoverable_bytes: u64,
    /// Active bundle digest, when any.
    pub active_bundle_digest: Option<String>,
    /// Bundle digest a rollback now would restore, when any.
    pub rollback_bundle_digest: Option<String>,
    /// Labels of named projects that were unreachable.
    pub unreachable_projects: Vec<String>,
    /// Labels of named job stores that were unreachable.
    pub unreachable_job_stores: Vec<String>,
    /// Digest over versions, pins, leases, selection,
    /// unreachable references, history and date: what
    /// `--apply` re-derives and compares.
    pub plan_digest: String,
    /// How retained versions become removable, and how a
    /// removed version is restored.
    pub recovery: String,
    /// Observed work counters.
    pub counters: ManagedRetireCounters,
}

/// One managed retirement request (SAI-217). `projects` are
/// the registered projects whose managed pins protect
/// versions; `job_stores` are the registered job-store
/// directories whose live provider-bound jobs lease
/// versions. At most one selector (`bundle_selector` or
/// `version_selector`) names a single version for
/// `tools remove`; both `None` plans the whole cache (gc).
#[derive(Clone, Debug)]
pub struct ManagedRetireRequest {
    /// Projects whose managed locks may pin a version.
    pub projects: Vec<PathBuf>,
    /// Job-store directories scanned for live leases.
    pub job_stores: Vec<PathBuf>,
    /// Exact bundle digest to select, when removing one.
    pub bundle_selector: Option<String>,
    /// Exact cached bundle version to select, when removing
    /// one (must match exactly one cached version).
    pub version_selector: Option<String>,
    /// Managed cache root override; `None` resolves the
    /// default per-user cache.
    pub cache_dir: Option<PathBuf>,
    /// Maintenance grant covering removal. Read-only plans
    /// do not require it; the library ignores it there.
    pub grant: crate::jobs::MaintenanceGrant,
    /// Reference date (`YYYY-MM-DD`) for stale-lease checks
    /// and the plan digest.
    pub today: String,
}

/// One version a retirement apply actually removed (SAI-217).
#[derive(Clone, Debug, Serialize)]
pub struct ManagedRemovedVersion {
    /// Bundle digest removed.
    pub bundle_digest: String,
    /// Bundle version recorded in its cached metadata.
    pub version: Option<String>,
    /// Bytes actually deleted for this version.
    pub size_bytes: u64,
}

/// Successful `tools remove` / `tools gc` apply report
/// (SAI-217 AC3): what was removed, the actual bytes
/// reclaimed against the reviewed expectation, and whether
/// the active selection survived untouched.
#[derive(Clone, Debug, Serialize)]
pub struct ManagedRetireReport {
    /// Report schema (`saiakera.tools-remove.v1` or
    /// `saiakera.tools-gc.v1`).
    pub schema: &'static str,
    /// Versions removed by this call, in name order.
    pub removed: Vec<ManagedRemovedVersion>,
    /// Bundle digests already removed by an earlier apply
    /// (the safe repeat: nothing was deleted again).
    pub already_removed: Vec<String>,
    /// Bytes actually reclaimed by this call.
    pub bytes_reclaimed: u64,
    /// Recoverable bytes of the rechecked reviewed plan.
    pub expected_recoverable_bytes: u64,
    /// Active bundle digest after the removal, when any.
    pub active_bundle_digest: Option<String>,
    /// Whether the active selection and its version
    /// directory are intact after the removal.
    pub active_preserved: bool,
    /// Blake3 of the committed history document (the new
    /// `remove` receipt is its last entry, when any ran).
    pub receipt_digest: String,
    /// Observed work counters of the rechecked plan.
    pub counters: ManagedRetireCounters,
}

/// Path-free label for one job store in retirement reports:
/// a digest prefix of its canonical path, like project
/// labels (see `managed_project_label`).
fn managed_job_store_label(store_dir: &Path) -> String {
    let canonical = fs::canonicalize(store_dir).unwrap_or_else(|_| store_dir.to_path_buf());
    let digest = blake3::hash(canonical.to_string_lossy().as_bytes())
        .to_hex()
        .to_string();
    format!("job-store-{}", &digest[..16])
}

/// Blake3 of the committed history document bytes (the
/// empty hash when no history exists yet).
fn managed_history_digest(root: &Path) -> String {
    match managed_read_bounded(&managed_history_path(root), MANAGED_CATALOG_MAX_BYTES) {
        Ok(raw) => blake3::hash(&raw).to_hex().to_string(),
        Err(_) => blake3::hash(b"").to_hex().to_string(),
    }
}

/// Computes the retirement plan (SAI-217 AC1): scans every
/// version directory in the cache, every registered
/// project's managed pin and every registered job store's
/// live leases, and classifies each version retained or
/// removable. Writes nothing, launches no unverified binary
/// (inventory probes run only on digest-verified cached
/// bytes) and makes zero requests.
fn managed_compute_retire_plan(
    request: &ManagedRetireRequest,
    schema: &str,
) -> Result<ManagedRetirePlan, GuideError> {
    use std::collections::BTreeMap;
    if !crate::calendar::is_valid_date(&request.today) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("today `{}` is not a YYYY-MM-DD date", request.today),
        ));
    }
    if request.bundle_selector.is_some() && request.version_selector.is_some() {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "select at most one of a bundle digest or a version".to_string(),
        ));
    }
    if let Some(digest) = &request.bundle_selector
        && !managed_valid_hex(digest)
    {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("bundle selector `{digest}` is not a 64 lowercase hex bundle digest"),
        ));
    }
    if request
        .version_selector
        .as_ref()
        .is_some_and(|version| version.is_empty())
    {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "version selector must not be empty".to_string(),
        ));
    }
    let root = managed_cache_root(request.cache_dir.as_deref());
    let versions_root = root.join("versions");
    // The versions root itself must never be a symlink: every
    // later path check assumes this root is the real cache.
    let mut version_names: Vec<String> = Vec::new();
    let mut versions_root_canonical: Option<PathBuf> = None;
    match fs::symlink_metadata(&versions_root) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(managed_err(
                MANAGED_PATH_OUTSIDE_ROOT,
                format!(
                    "managed versions root {} is a symbolic link; refusing to scan or delete through it so nothing outside the managed root can be reached",
                    versions_root.display()
                ),
            ));
        }
        Ok(_) => {
            if let Ok(canonical) = fs::canonicalize(&versions_root) {
                versions_root_canonical = Some(canonical.clone());
                let entries = fs::read_dir(&versions_root).map_err(|e| {
                    managed_err(
                        IO_ERROR,
                        format!("cannot list managed cache {}: {e}", versions_root.display()),
                    )
                })?;
                for entry in entries.flatten() {
                    version_names.push(entry.file_name().to_string_lossy().into_owned());
                }
                version_names.sort();
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(managed_err(
                IO_ERROR,
                format!("cannot stat managed cache {}: {e}", versions_root.display()),
            ));
        }
    }
    let active = managed_read_active(&root)?;
    let active_digest = active.as_ref().map(|item| item.bundle_digest.clone());
    let receipts = managed_load_history(&root)?;
    // Bundle -> pair mapping from every record that names one:
    // history receipts, the active selection and project pins.
    let mut pair_by_bundle: BTreeMap<String, String> = BTreeMap::new();
    for receipt in &receipts {
        if managed_valid_hex(&receipt.bundle_digest) && managed_valid_hex(&receipt.pair_digest) {
            pair_by_bundle.insert(receipt.bundle_digest.clone(), receipt.pair_digest.clone());
        }
    }
    if let Some(item) = &active
        && managed_valid_hex(&item.pair_digest)
    {
        pair_by_bundle.insert(item.bundle_digest.clone(), item.pair_digest.clone());
    }
    // Rollback protection: the version a rollback now would
    // restore, resolved exactly like `rollback_managed_update`.
    let rollback_digest = active_digest
        .as_ref()
        .and_then(|current| {
            receipts
                .iter()
                .rev()
                .find_map(|receipt| {
                    if &receipt.bundle_digest == current {
                        receipt.previous_bundle_digest.clone()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    receipts
                        .iter()
                        .rev()
                        .find_map(|receipt| receipt.previous_bundle_digest.clone())
                })
        })
        .filter(|digest| Some(digest) != active_digest.as_ref());
    // Registered project pins.
    let mut unreachable_projects: Vec<String> = Vec::new();
    let mut pin_labels: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut pin_basis: Vec<serde_json::Value> = Vec::new();
    for project in &request.projects {
        let label = managed_project_label(project);
        let scan = crate::project::scan_provider_pin(project, crate::project::GUIDE_TARGET);
        if !scan.reachable {
            unreachable_projects.push(label.clone());
            pin_basis.push(serde_json::json!([label, "unreachable"]));
            continue;
        }
        if let (Some(bundle), Some(pair)) = (&scan.bundle_digest, &scan.pair_digest) {
            pair_by_bundle
                .entry(bundle.clone())
                .or_insert_with(|| pair.clone());
            pin_labels
                .entry(bundle.clone())
                .or_default()
                .push(label.clone());
        }
        pin_basis.push(serde_json::json!([
            label,
            scan.lock_digest.clone().unwrap_or_default(),
            scan.bundle_digest.clone().unwrap_or_default(),
        ]));
    }
    // Registered job-store leases, keyed by pair prefix.
    let mut prefixes: Vec<String> = pair_by_bundle
        .values()
        .map(|pair| pair[..16].to_string())
        .collect();
    prefixes.sort();
    prefixes.dedup();
    let mut leases_by_prefix: BTreeMap<String, Vec<crate::jobs::ProviderLeaseRef>> =
        BTreeMap::new();
    let mut unreachable_job_stores: Vec<String> = Vec::new();
    let mut job_stores_scanned = 0usize;
    let mut leases_found = 0usize;
    for store_dir in &request.job_stores {
        let label = managed_job_store_label(store_dir);
        if !store_dir.is_dir() {
            unreachable_job_stores.push(label);
            continue;
        }
        match crate::jobs::load_ledger_readonly(store_dir) {
            Ok(Some(ledger)) => {
                job_stores_scanned += 1;
                let leases = crate::jobs::provider_leases(&ledger, &prefixes, &request.today);
                leases_found += leases.len();
                for lease in leases {
                    leases_by_prefix
                        .entry(lease.pair_prefix.clone())
                        .or_default()
                        .push(lease);
                }
            }
            Ok(None) => {
                // Never opened: the directory cannot hold a job.
                job_stores_scanned += 1;
            }
            Err(_) => unreachable_job_stores.push(label),
        }
    }
    let any_unreachable = !unreachable_projects.is_empty() || !unreachable_job_stores.is_empty();
    // Version entries.
    let mut cache_hits = 0u64;
    let mut probes_run = 0u32;
    let mut versions: Vec<ManagedVersionEntry> = Vec::new();
    for name in &version_names {
        let path = versions_root.join(name);
        let mut entry = ManagedVersionEntry {
            bundle_digest: name.clone(),
            version: None,
            license: None,
            size_bytes: 0,
            status: "retained".to_string(),
            reasons: Vec::new(),
            affected_operations: Vec::new(),
            project_labels: Vec::new(),
            job_refs: Vec::new(),
            pair_digest: None,
            active: false,
            rollback_target: false,
        };
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                entry.reasons.push("unknown_ownership".to_string());
                versions.push(entry);
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            entry.reasons.push("path_outside_root".to_string());
            versions.push(entry);
            continue;
        }
        if !metadata.is_dir() || !managed_valid_hex(name) {
            entry.reasons.push("unknown_ownership".to_string());
            versions.push(entry);
            continue;
        }
        let inside_root = match (&versions_root_canonical, fs::canonicalize(&path)) {
            (Some(expected), Ok(canonical)) => canonical.parent() == Some(expected.as_path()),
            _ => false,
        };
        if !inside_root {
            entry.reasons.push("path_outside_root".to_string());
            versions.push(entry);
            continue;
        }
        // Regular allowlisted files only, with their total size.
        let mut entries_ok = true;
        let mut dir_size = 0u64;
        match fs::read_dir(&path) {
            Ok(read_dir) => {
                for child in read_dir.flatten() {
                    let child_name = child.file_name().to_string_lossy().into_owned();
                    match fs::symlink_metadata(child.path()) {
                        Ok(child_meta)
                            if child_meta.is_file()
                                && !child_meta.file_type().is_symlink()
                                && managed_allowlisted_entry(&child_name) =>
                        {
                            dir_size += child_meta.len();
                        }
                        _ => entries_ok = false,
                    }
                }
            }
            Err(_) => entries_ok = false,
        }
        entry.size_bytes = dir_size;
        // Contents authenticate against the directory name: the
        // metadata bytes hash to the metadata digest the bundle
        // digest was computed over, and every component file
        // still hashes to its metadata entry.
        let mut verified_contents = false;
        if let Ok(raw) =
            managed_read_bounded(&path.join("metadata.json"), MANAGED_METADATA_MAX_BYTES)
        {
            let metadata_digest = blake3::hash(&raw).to_hex().to_string();
            if let Ok(meta) = serde_json::from_slice::<ManagedBundleMetadata>(&raw)
                && meta.schema == MANAGED_BUNDLE_SCHEMA
                && managed_bundle_digest(&metadata_digest, &meta) == *name
            {
                entry.version = Some(meta.version.clone());
                entry.license = Some(meta.license.clone());
                let mut programs: Vec<&str> =
                    meta.components.iter().map(|c| c.program.as_str()).collect();
                programs.sort_unstable();
                let shape_ok = programs == vec![FFMPEG_PROGRAM, FFPROBE_PROGRAM];
                verified_contents = shape_ok
                    && entries_ok
                    && meta.components.iter().all(|component| {
                        managed_hashed_file(&path.join(&component.program))
                            .map(|(size, digest)| {
                                size == component.size_bytes && digest == component.blake3_hex
                            })
                            .unwrap_or(false)
                    });
            }
        }
        if verified_contents {
            let (inventory, hits, misses) = managed_capability_inventory(
                &path.join(FFMPEG_PROGRAM),
                &path.join(FFPROBE_PROGRAM),
            );
            cache_hits += hits;
            probes_run += misses;
            entry.affected_operations = managed_available_operations(&inventory)
                .into_iter()
                .collect();
        }
        entry.pair_digest = pair_by_bundle.get(name).cloned();
        entry.active = active_digest.as_deref() == Some(name.as_str());
        entry.rollback_target = rollback_digest.as_deref() == Some(name.as_str());
        if let Some(labels) = pin_labels.get(name) {
            entry.project_labels = labels.clone();
        }
        if let Some(pair) = &entry.pair_digest
            && let Some(leases) = leases_by_prefix.get(&pair[..16])
        {
            entry.job_refs = leases.clone();
        }
        if entry.active {
            entry.reasons.push("active_selection".to_string());
        }
        if entry.rollback_target {
            entry.reasons.push("rollback_target".to_string());
        }
        if !entry.project_labels.is_empty() {
            entry.reasons.push("project_pin".to_string());
        }
        if entry.job_refs.iter().any(|lease| !lease.stale) {
            entry.reasons.push("job_lease_active".to_string());
        }
        if entry.job_refs.iter().any(|lease| lease.stale) {
            entry.reasons.push("job_lease_stale".to_string());
        }
        if entry.pair_digest.is_none() {
            entry.reasons.push("unknown_ownership".to_string());
        }
        if !verified_contents {
            entry.reasons.push("unverified_contents".to_string());
        }
        if any_unreachable {
            entry.reasons.push("unreachable_reference".to_string());
        }
        if entry.reasons.is_empty() {
            entry.status = "removable".to_string();
            entry.reasons.push("unused".to_string());
        }
        versions.push(entry);
    }
    // Selector resolution (`--version` must name exactly one).
    let mut selector_digest = request.bundle_selector.clone();
    if let Some(wanted) = &request.version_selector {
        let matches: Vec<String> = versions
            .iter()
            .filter(|entry| entry.version.as_deref() == Some(wanted.as_str()))
            .map(|entry| entry.bundle_digest.clone())
            .collect();
        match matches.len() {
            1 => selector_digest = Some(matches.into_iter().next().expect("one match")),
            0 => {
                return Err(managed_err(
                    MANAGED_VERSION_NOT_FOUND,
                    format!(
                        "no cached managed version `{wanted}` exists in {}; nothing was selected — re-run the plan to list cached versions",
                        versions_root.display()
                    ),
                ));
            }
            _ => {
                let named: Vec<String> = matches
                    .iter()
                    .map(|d| d[..d.len().min(16)].to_string())
                    .collect();
                return Err(managed_err(
                    INVALID_ARGUMENT,
                    format!(
                        "version selector `{wanted}` is ambiguous: it matches {} cached bundles {:?}; select one by --bundle=HEX instead",
                        matches.len(),
                        named
                    ),
                ));
            }
        }
    }
    let retained_count = versions.iter().filter(|e| e.status == "retained").count();
    let removable_count = versions.iter().filter(|e| e.status == "removable").count();
    let expected_recoverable_bytes: u64 = versions
        .iter()
        .filter(|e| e.status == "removable")
        .map(|e| e.size_bytes)
        .sum();
    let lease_basis: Vec<serde_json::Value> = versions
        .iter()
        .flat_map(|entry| &entry.job_refs)
        .map(|lease| {
            serde_json::json!([
                lease.job_id.clone(),
                lease.state,
                lease.stale,
                lease.generation,
                lease.pair_prefix.clone(),
            ])
        })
        .collect();
    let plan_basis = serde_json::json!([
        "saiakera.managed-retire-plan-digest.v1",
        "ffmpeg",
        selector_digest.clone().unwrap_or_default(),
        request.today,
        active_digest.clone().unwrap_or_default(),
        rollback_digest.clone().unwrap_or_default(),
        managed_history_digest(&root),
        versions
            .iter()
            .map(|entry| serde_json::json!([
                entry.bundle_digest.clone(),
                entry.status.clone(),
                entry.size_bytes,
                entry.reasons.clone(),
                entry.pair_digest.clone().unwrap_or_default(),
                entry.version.clone().unwrap_or_default(),
                entry.project_labels.clone(),
            ]))
            .collect::<Vec<_>>(),
        pin_basis,
        lease_basis,
        unreachable_projects.clone(),
        unreachable_job_stores.clone(),
    ]);
    let plan_digest = blake3::hash(plan_basis.to_string().as_bytes())
        .to_hex()
        .to_string();
    Ok(ManagedRetirePlan {
        schema: schema.to_string(),
        provider: "ffmpeg".to_string(),
        selector_bundle_digest: selector_digest,
        retained_count,
        removable_count,
        expected_recoverable_bytes,
        active_bundle_digest: active_digest,
        rollback_bundle_digest: rollback_digest,
        unreachable_projects,
        unreachable_job_stores,
        versions,
        plan_digest,
        recovery: "release every listed reference (re-lock pinning projects onto a current bundle, finish or cancel leased jobs, move past the rollback target by activating a newer bundle), reconcile unreachable projects/job stores and unknown or unverified cache entries, then apply with the reviewed plan_digest under --maintenance-grant; a removed version is restored by reinstalling its approved bundle with `tools install`".to_string(),
        counters: ManagedRetireCounters {
            versions_scanned: version_names.len(),
            projects_scanned: request.projects.len(),
            job_stores_scanned,
            leases_found,
            capability_cache_hits: cache_hits,
            capability_probes_run: probes_run,
            requests_made: 0,
            new_world_samples: 0,
        },
    })
}

/// Read-only managed remove plan (SAI-217 AC1): retained
/// and removable versions with reasons and affected
/// operations. Requires no maintenance grant and writes
/// nothing; unknown ownership, stale leases and unreachable
/// references stay retained until reconciled.
pub fn plan_managed_remove(
    request: &ManagedRetireRequest,
) -> Result<ManagedRetirePlan, GuideError> {
    managed_compute_retire_plan(request, MANAGED_REMOVE_PLAN_SCHEMA)
}

/// Read-only garbage-collection dry run (SAI-217 AC1): the
/// same plan under the gc schema. Default behaviour of
/// `tools gc`; writes nothing.
pub fn plan_managed_gc(request: &ManagedRetireRequest) -> Result<ManagedRetirePlan, GuideError> {
    if request.bundle_selector.is_some() || request.version_selector.is_some() {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "tools gc plans the whole cache and admits no version selector (use `tools remove ffmpeg --plan --bundle=HEX)` for one version)".to_string(),
        ));
    }
    managed_compute_retire_plan(request, MANAGED_GC_PLAN_SCHEMA)
}

/// Deletes one verified version directory inside the managed
/// root (SAI-217 AC2): the directory and every entry are
/// re-checked immediately before deletion (real directory
/// directly under the canonical versions root, regular
/// allowlisted files only, no symlinks), then the files are
/// removed and the actual bytes counted. Any substituted or
/// escaping path fails closed before anything is deleted in
/// the verification pass. Returns `(bytes_deleted, version)`.
fn managed_delete_version(
    root: &Path,
    bundle_digest: &str,
) -> Result<(u64, Option<String>), GuideError> {
    if !managed_valid_hex(bundle_digest) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            format!("bundle selector `{bundle_digest}` is not a 64 lowercase hex bundle digest"),
        ));
    }
    let versions_root = root.join("versions");
    let dir = managed_version_dir(root, bundle_digest);
    let metadata = fs::symlink_metadata(&dir).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot stat managed version {}: {e}", dir.display()),
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(managed_err(
            MANAGED_PATH_OUTSIDE_ROOT,
            format!(
                "managed version {} is not a real directory inside the managed root; refusing to delete through it",
                &bundle_digest[..16]
            ),
        ));
    }
    let expected_parent = fs::canonicalize(&versions_root).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!(
                "cannot resolve managed cache {}: {e}",
                versions_root.display()
            ),
        )
    })?;
    let canonical_dir = fs::canonicalize(&dir).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot resolve managed version {}: {e}", dir.display()),
        )
    })?;
    if canonical_dir.parent() != Some(expected_parent.as_path()) {
        return Err(managed_err(
            MANAGED_PATH_OUTSIDE_ROOT,
            format!(
                "managed version {} resolves outside the managed cache root; refusing to delete anything outside it",
                &bundle_digest[..16]
            ),
        ));
    }
    // Verification pass: collect every entry before deleting any.
    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    let read_dir = fs::read_dir(&dir).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot list managed version {}: {e}", dir.display()),
        )
    })?;
    for child in read_dir.flatten() {
        let child_name = child.file_name().to_string_lossy().into_owned();
        let child_meta = fs::symlink_metadata(child.path()).map_err(|e| {
            managed_err(
                IO_ERROR,
                format!(
                    "cannot stat managed version entry {}: {e}",
                    child.path().display()
                ),
            )
        })?;
        if child_meta.file_type().is_symlink() {
            return Err(managed_err(
                MANAGED_PATH_OUTSIDE_ROOT,
                format!(
                    "managed version {} entry `{child_name}` is a symbolic link; refusing to delete through it (nothing was removed)",
                    &bundle_digest[..16]
                ),
            ));
        }
        if !child_meta.is_file() || !managed_allowlisted_entry(&child_name) {
            return Err(managed_err(
                MANAGED_DIGEST_MISMATCH,
                format!(
                    "managed version {} entry `{child_name}` is not a verified bundle file; the version changed during removal, refusing to delete part of it (nothing was removed)",
                    &bundle_digest[..16]
                ),
            ));
        }
        files.push((child.path(), child_meta.len()));
    }
    let version = managed_read_bounded(&dir.join("metadata.json"), MANAGED_METADATA_MAX_BYTES)
        .ok()
        .and_then(|raw| serde_json::from_slice::<ManagedBundleMetadata>(&raw).ok())
        .map(|meta| meta.version);
    // Deletion pass: only the verified regular files above.
    let mut deleted = 0u64;
    for (path, size) in &files {
        fs::remove_file(path).map_err(|e| {
            managed_err(
                IO_ERROR,
                format!("cannot remove managed version file {}: {e}", path.display()),
            )
        })?;
        deleted += *size;
    }
    fs::remove_dir(&dir).map_err(|e| {
        managed_err(
            IO_ERROR,
            format!("cannot remove managed version {}: {e}", dir.display()),
        )
    })?;
    let _ = crate::publish::sync_dir(&versions_root);
    Ok((deleted, version))
}

/// Whether the active selection still names a present
/// version directory (SAI-217 AC3 survival check).
fn managed_active_preserved(root: &Path, expected: &Option<String>) -> bool {
    match managed_read_active(root) {
        Ok(active) => {
            let current = active.as_ref().map(|item| item.bundle_digest.clone());
            if &current != expected {
                return false;
            }
            match &current {
                None => true,
                Some(digest) => managed_version_dir(root, digest).is_dir(),
            }
        }
        Err(_) => false,
    }
}

/// Shared apply core for remove-one and gc (SAI-217 AC2):
/// requires the maintenance grant and the reviewed plan
/// digest, rechecks every reference under the cache lock
/// (a concurrent maintenance holder, a newly acquired job
/// lease, a moved pin, rollback or active selection, or any
/// other changed input makes the reviewed digest stale and
/// prevents removal), then deletes only the target
/// version(s) and records one `remove` receipt per version.
fn managed_apply_retire(
    request: &ManagedRetireRequest,
    expected_plan_digest: &str,
    remove_one: bool,
    plan_schema: &str,
    report_schema: &'static str,
) -> Result<ManagedRetireReport, GuideError> {
    request
        .grant
        .require_maintenance()
        .map_err(|e| GuideError::new(e.code, e.message))?;
    if remove_one && request.bundle_selector.is_none() && request.version_selector.is_none() {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "tools remove --apply requires --bundle=HEX or --version=VER (the selected unused version); plan first with `tools remove ffmpeg --plan`".to_string(),
        ));
    }
    if !remove_one && (request.bundle_selector.is_some() || request.version_selector.is_some()) {
        return Err(managed_err(
            INVALID_ARGUMENT,
            "tools gc applies to the whole cache and admits no version selector (use `tools remove ffmpeg --apply` for one version)".to_string(),
        ));
    }
    let root = managed_cache_root(request.cache_dir.as_deref());
    let plan = managed_compute_retire_plan(request, plan_schema)?;
    // Safe repeat (remove-one): a version already retired
    // under a `remove` receipt reports already_removed with
    // zero bytes instead of failing or deleting again.
    if remove_one {
        let target = plan
            .selector_bundle_digest
            .clone()
            .expect("compute resolves a remove-one selector");
        let present = plan
            .versions
            .iter()
            .any(|entry| entry.bundle_digest == target);
        if !present {
            let receipts = managed_load_history(&root)?;
            if receipts
                .iter()
                .any(|receipt| receipt.kind == "remove" && receipt.bundle_digest == target)
            {
                return Ok(ManagedRetireReport {
                    schema: report_schema,
                    removed: Vec::new(),
                    already_removed: vec![target],
                    bytes_reclaimed: 0,
                    expected_recoverable_bytes: 0,
                    active_bundle_digest: plan.active_bundle_digest.clone(),
                    active_preserved: managed_active_preserved(&root, &plan.active_bundle_digest),
                    receipt_digest: managed_history_digest(&root),
                    counters: plan.counters.clone(),
                });
            }
            return Err(managed_err(
                MANAGED_VERSION_NOT_FOUND,
                format!(
                    "managed cache {} does not hold bundle {}; nothing was removed — re-run `tools remove ffmpeg --plan` to list cached versions",
                    root.display(),
                    &target[..target.len().min(16)]
                ),
            ));
        }
    }
    if plan.plan_digest != expected_plan_digest {
        return Err(managed_err(
            MANAGED_PLAN_STALE,
            format!(
                "the reviewed plan digest {expected_plan_digest} does not match the current references (digest {}): a version, project pin, job lease, the active or rollback selection, an unreachable reference or the date changed since --plan; re-run the plan and apply with its fresh digest — nothing was removed",
                plan.plan_digest
            ),
        ));
    }
    let targets: Vec<String> = if remove_one {
        let target = plan
            .selector_bundle_digest
            .clone()
            .expect("compute resolves a remove-one selector");
        let entry = plan
            .versions
            .iter()
            .find(|entry| entry.bundle_digest == target)
            .expect("present checked above");
        if entry.status != "removable" {
            return Err(managed_err(
                MANAGED_VERSION_RETAINED,
                format!(
                    "bundle {} (version {}) is retained for {:?}; release every reference first (see the --plan reasons) — nothing was removed",
                    &target[..target.len().min(16)],
                    entry.version.as_deref().unwrap_or("unknown"),
                    entry.reasons
                ),
            ));
        }
        vec![target]
    } else {
        plan.versions
            .iter()
            .filter(|entry| entry.status == "removable")
            .map(|entry| entry.bundle_digest.clone())
            .collect()
    };
    if targets.is_empty() {
        // Gc over a cache with nothing removable: a safe no-op.
        return Ok(ManagedRetireReport {
            schema: report_schema,
            removed: Vec::new(),
            already_removed: Vec::new(),
            bytes_reclaimed: 0,
            expected_recoverable_bytes: plan.expected_recoverable_bytes,
            active_bundle_digest: plan.active_bundle_digest.clone(),
            active_preserved: managed_active_preserved(&root, &plan.active_bundle_digest),
            receipt_digest: managed_history_digest(&root),
            counters: plan.counters.clone(),
        });
    }
    // One maintenance action at a time per cache: a concurrent
    // install/update/rollback/removal holding the lock refuses
    // this apply before anything is rechecked or deleted.
    let lock_file = managed_acquire_cache_lock(&root)?;
    // Recheck every reference under the store lock: a job
    // acquired, a pin moved or a selection switched since the
    // reviewed plan changes the digest and prevents removal.
    let recheck = managed_compute_retire_plan(request, plan_schema)?;
    if recheck.plan_digest != expected_plan_digest {
        return Err(managed_err(
            MANAGED_PLAN_STALE,
            format!(
                "references changed under the managed cache lock since the reviewed plan (digest {}): a concurrent job, pin or selection move prevents removal; re-run the plan and apply with its fresh digest — nothing was removed",
                recheck.plan_digest
            ),
        ));
    }
    for target in &targets {
        let entry = recheck
            .versions
            .iter()
            .find(|entry| &entry.bundle_digest == target)
            .expect("digest equality keeps the target set");
        if entry.status != "removable" {
            return Err(managed_err(
                MANAGED_VERSION_RETAINED,
                format!(
                    "bundle {} became retained for {:?} under the cache lock; nothing was removed",
                    &target[..target.len().min(16)],
                    entry.reasons
                ),
            ));
        }
    }
    let mut removed: Vec<ManagedRemovedVersion> = Vec::new();
    let mut bytes_reclaimed = 0u64;
    let mut receipt_digest = managed_history_digest(&root);
    for target in &targets {
        let pair_digest = recheck
            .versions
            .iter()
            .find(|entry| &entry.bundle_digest == target)
            .and_then(|entry| entry.pair_digest.clone())
            .unwrap_or_default();
        let (deleted, version) = managed_delete_version(&root, target)?;
        bytes_reclaimed += deleted;
        removed.push(ManagedRemovedVersion {
            bundle_digest: target.clone(),
            version: version.clone(),
            size_bytes: deleted,
        });
        receipt_digest = managed_append_history(
            &root,
            ManagedHistoryReceipt {
                schema: MANAGED_RECEIPT_SCHEMA.to_string(),
                kind: "remove".to_string(),
                date: request.today.clone(),
                bundle_digest: target.clone(),
                version: version.unwrap_or_default(),
                previous_bundle_digest: recheck.active_bundle_digest.clone(),
                pair_digest,
                locks: Vec::new(),
                gained_operations: Vec::new(),
                lost_operations: Vec::new(),
                requests_made: 0,
                new_world_samples: 0,
            },
        )?;
    }
    drop(lock_file);
    Ok(ManagedRetireReport {
        schema: report_schema,
        removed,
        already_removed: Vec::new(),
        bytes_reclaimed,
        expected_recoverable_bytes: recheck.expected_recoverable_bytes,
        active_bundle_digest: recheck.active_bundle_digest.clone(),
        active_preserved: managed_active_preserved(&root, &recheck.active_bundle_digest),
        receipt_digest,
        counters: recheck.counters.clone(),
    })
}

/// Applies a reviewed remove-one retirement (SAI-217 AC2):
/// requires the maintenance grant, the exact plan digest
/// and a bundle/version selector; rechecks references under
/// the cache lock and removes only the selected version.
/// Repeating a completed removal reports `already_removed`.
pub fn apply_managed_remove(
    request: &ManagedRetireRequest,
    expected_plan_digest: &str,
) -> Result<ManagedRetireReport, GuideError> {
    managed_apply_retire(
        request,
        expected_plan_digest,
        true,
        MANAGED_REMOVE_PLAN_SCHEMA,
        MANAGED_REMOVE_SCHEMA,
    )
}

/// Applies a reviewed garbage collection (SAI-217 AC2):
/// requires the maintenance grant and the exact plan
/// digest; rechecks references under the cache lock and
/// removes every version still removable at the recheck.
/// Retained versions are left untouched.
pub fn apply_managed_gc(
    request: &ManagedRetireRequest,
    expected_plan_digest: &str,
) -> Result<ManagedRetireReport, GuideError> {
    managed_apply_retire(
        request,
        expected_plan_digest,
        false,
        MANAGED_GC_PLAN_SCHEMA,
        MANAGED_GC_SCHEMA,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static SEQ: AtomicU32 = AtomicU32::new(0);

    fn tmpdir(name: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai009-guide-{name}-{}-{n}", std::process::id()));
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

    fn two_views() -> Source {
        load_source("examples/two-views.json", None).unwrap()
    }

    #[test]
    fn the_manifest_attributes_f59_to_a_and_f60_to_b() {
        let source = two_views();
        assert_eq!(source.frames(), 120);
        let f59 = planned_at(&source, 59).unwrap().attribution;
        assert_eq!(f59.shot, "A");
        assert_eq!(f59.local_frame, 59);
        assert_eq!(f59.world_frame, 59);
        let f60 = planned_at(&source, 60).unwrap().attribution;
        assert_eq!(f60.shot, "B");
        assert_eq!(f60.local_frame, 0);
        assert_eq!(f60.world_frame, 60);
        let shots = source.shots();
        assert_eq!(shots[0].id, "A");
        assert_eq!(shots[1].id, "B");
        let cuts = source.cuts().unwrap();
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0].before.frame, 59);
        assert_eq!(cuts[0].after.frame, 60);
    }

    fn film_source(doc: &str) -> Source {
        let film: Film = serde_json::from_str(doc).unwrap();
        film.validate().unwrap();
        Source::Film(film)
    }

    /// SAI-114: the guide reads the film clock — manifest world
    /// ends, attributions, camera endpoints and view seconds all
    /// follow the validated mapping at the declared rational rate.
    /// Table-driven over legacy identity, freeze, bullet-time
    /// half-rate, the `u16` world boundary and a rational rate;
    /// no rendering is involved.
    #[test]
    fn sai114_guide_uses_the_film_clock() {
        // Legacy identity (two-views): ends are the identity shift.
        let legacy = two_views();
        let ends: Vec<u32> = legacy.shots().iter().map(|s| s.world_end).collect();
        assert_eq!(ends, [60, 120]);

        // Freeze: B reads worlds 30..53, so its end is 54, not the
        // identity 90 the manifest used to record.
        let freeze = film_source(
            r#"{"version": 1, "film": "sai114", "fps": 24, "subject": "probe",
                "shots": [
                  {"id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200},
                  {"id": "B", "start": 60, "end": 120, "world_origin": 30, "camera_end_cm": 400,
                   "time_mapping": {"interpolation": "hold", "segments": [
                     {"local_start": 0, "local_end": 12, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 30},
                     {"local_start": 12, "local_end": 48, "rate": {"numerator": 0, "denominator": 1}, "world_at_start": 42},
                     {"local_start": 48, "local_end": 60, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 42}]}}
                ]}"#,
        );
        assert_eq!(freeze.shots()[1].world_end, 54);
        let critical = planned_at(&freeze, 90).unwrap();
        assert_eq!(critical.attribution.world_frame, 42);

        // Bullet time: 72 output frames over worlds 48..=83.
        let bullet = film_source(
            r#"{"version": 1, "film": "sai114", "fps": 24, "subject": "probe",
                "shots": [
                  {"id": "A", "start": 0, "end": 48, "world_origin": 0, "camera_end_cm": 200},
                  {"id": "B", "start": 48, "end": 120, "world_origin": 48, "camera_end_cm": 400,
                   "time_mapping": {"interpolation": "hold", "segments": [
                     {"local_start": 0, "local_end": 72, "rate": {"numerator": 1, "denominator": 2}, "world_at_start": 48}]}}
                ]}"#,
        );
        assert_eq!(bullet.shots()[1].world_end, 84);
        for (frame, want_world) in [(59, 53), (60, 54), (95, 71), (96, 72), (119, 83)] {
            let planned = planned_at(&bullet, frame).unwrap();
            assert_eq!(planned.attribution.world_frame, want_world, "frame {frame}");
        }
        // Camera endpoint: the last local frame sits at the declared
        // travel (400 cm = 4 m), on the local clock.
        let tail = planned_at(&bullet, 119).unwrap();
        assert!(
            (tail.view.eye.x - 4.0).abs() < 1.0e-6,
            "eye {:?}",
            tail.view.eye
        );
        assert!(
            (tail.view.seconds - 83.0 / 24.0).abs() < 1.0e-4,
            "seconds {}",
            tail.view.seconds
        );

        // World boundary: 65535/65536 must not narrow through `u16`.
        let boundary = film_source(
            r#"{"version": 1, "film": "sai114", "fps": 24, "subject": "probe",
                "shots": [
                  {"id": "A", "start": 0, "end": 12, "world_origin": 65530, "camera_end_cm": 300}
                ]}"#,
        );
        for (frame, want_world) in [(5, 65535), (6, 65536), (11, 65541)] {
            let planned = planned_at(&boundary, frame).unwrap();
            assert_eq!(planned.attribution.world_frame, want_world, "frame {frame}");
            let want_seconds = want_world as f32 / 24.0;
            assert!(
                (planned.view.seconds - want_seconds).abs() < 0.01,
                "frame {frame} seconds {} want {want_seconds}",
                planned.view.seconds
            );
        }
        let end = planned_at(&boundary, 11).unwrap();
        assert!(
            (end.view.eye.x - 3.0).abs() < 1.0e-6,
            "eye {:?}",
            end.view.eye
        );
        assert_eq!(boundary.shots()[0].world_end, 65542);

        // Rational rate: times come from 24000/1001, not whole fps.
        let rational = film_source(
            r#"{"version": 1, "film": "sai114", "fps": 24,
                "frame_rate": {"numerator": 24000, "denominator": 1001},
                "subject": "probe",
                "shots": [
                  {"id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200},
                  {"id": "B", "start": 60, "end": 120, "world_origin": 60, "camera_end_cm": 400}
                ]}"#,
        );
        let at60 = planned_at(&rational, 60).unwrap();
        let want_time = 60.0 * 1001.0 / 24000.0;
        assert!(
            (at60.attribution.output_time - want_time).abs() < 1.0e-12,
            "output_time {}",
            at60.attribution.output_time
        );
        assert!(
            (at60.attribution.world_time - want_time).abs() < 1.0e-12,
            "world_time {}",
            at60.attribution.world_time
        );
        assert!(
            (at60.view.seconds - want_time as f32).abs() < 1.0e-4,
            "seconds {}",
            at60.view.seconds
        );
    }

    /// SAI-135: rate selection and the encoder argument builder,
    /// without encoding. The resolved rational rate rules with and
    /// without the legacy whole `fps`; a rate-only film never
    /// resolves to 0; integer rates keep the plain-integer argv.
    #[test]
    fn sai135_rate_selection_and_encoder_args() {
        let shots = r#""shots": [
                  {"id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200},
                  {"id": "B", "start": 60, "end": 120, "world_origin": 60, "camera_end_cm": 400}
                ]"#;
        // Declared rational with the legacy whole `fps` alongside.
        let declared = film_source(&format!(
            r#"{{"version": 1, "film": "sai135", "fps": 24,
                "frame_rate": {{"numerator": 24000, "denominator": 1001}},
                "subject": "probe", {shots}}}"#
        ));
        // Rate-only: no legacy `fps` at all (used to reach the
        // encoder as 0).
        let rate_only = film_source(&format!(
            r#"{{"version": 1, "film": "sai135",
                "frame_rate": {{"numerator": 24000, "denominator": 1001}},
                "subject": "probe", {shots}}}"#
        ));
        for source in [&declared, &rate_only] {
            assert_eq!(
                source.rate(),
                FrameRate {
                    numerator: 24000,
                    denominator: 1001
                }
            );
            assert_eq!(rate_arg(source.rate()), "24000/1001");
            let exact = source.rate().time_at(120);
            assert_eq!((exact.numerator, exact.denominator), (1001, 200));
            assert!((source.duration_seconds() - 5.005).abs() < 1.0e-12);
            let at60 = planned_at(source, 60).unwrap();
            assert!((at60.attribution.output_time - 2.5025).abs() < 1.0e-12);
        }
        assert_eq!(declared.fps(), 24);
        assert_eq!(rate_only.fps(), 0);

        // Integer fallbacks: whole `fps` as a fraction over 1.
        let at24 = film_source(&format!(
            r#"{{"version": 1, "film": "sai135", "fps": 24,
                "subject": "probe", {shots}}}"#
        ));
        assert_eq!(
            at24.rate(),
            FrameRate {
                numerator: 24,
                denominator: 1
            }
        );
        assert_eq!(rate_arg(at24.rate()), "24");
        assert_eq!(at24.duration_seconds(), 5.0);
        let at25 = film_source(&format!(
            r#"{{"version": 1, "film": "sai135", "fps": 25,
                "subject": "probe", {shots}}}"#
        ));
        assert_eq!(rate_arg(at25.rate()), "25");
        assert!((at25.duration_seconds() - 4.8).abs() < 1.0e-12);

        // The builder, without encoding: exact rational after
        // `-framerate`, destination last, never a bare `0`.
        let temp = Path::new("guide.mp4");
        let args = encoder_args(declared.rate(), temp);
        let at = args.iter().position(|a| a == "-framerate").unwrap();
        assert_eq!(args[at + 1], "24000/1001");
        assert_eq!(args.last().unwrap(), "guide.mp4");
        assert!(!args.iter().any(|a| a == "0"), "{args:?}");
        assert_eq!(
            rate_arg(FrameRate {
                numerator: 0,
                denominator: 0
            }),
            "1"
        );
    }

    fn ffprobe_present() -> bool {
        Command::new("ffprobe")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// SAI-135: one small real encode per rate shape, measured with
    /// ffprobe — container rate, frame count, duration and the
    /// frame-60 timestamp follow the resolved rational rate, and
    /// the integer 24 fps control still lasts exactly 5 s. Absent
    /// media tooling is reported as NOT_RUN, never as a pass.
    #[test]
    fn sai135_encoded_guide_matches_the_rational_clock() {
        if !ffmpeg_present() || !ffprobe_present() {
            eprintln!(
                "NOT_RUN sai135_encoded_guide_matches_the_rational_clock: ffmpeg/ffprobe absent"
            );
            return;
        }
        let shots = r#""shots": [
                  {"id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200},
                  {"id": "B", "start": 60, "end": 120, "world_origin": 60, "camera_end_cm": 400}
                ]"#;
        let cases = [
            (
                "declared",
                format!(
                    r#"{{"version": 1, "film": "sai135", "fps": 24,
                        "frame_rate": {{"numerator": 24000, "denominator": 1001}},
                        "subject": "probe", {shots}}}"#
                ),
                "24000/1001",
                5.005,
                2.5025,
            ),
            (
                "rate-only",
                format!(
                    r#"{{"version": 1, "film": "sai135",
                        "frame_rate": {{"numerator": 24000, "denominator": 1001}},
                        "subject": "probe", {shots}}}"#
                ),
                "24000/1001",
                5.005,
                2.5025,
            ),
            (
                "integer24",
                format!(
                    r#"{{"version": 1, "film": "sai135", "fps": 24,
                        "subject": "probe", {shots}}}"#
                ),
                "24/1",
                5.0,
                2.5,
            ),
        ];
        for (name, doc, want_rate, want_duration, want_at60) in cases {
            let dir = tmpdir(&format!("sai135-{name}"));
            let film_path = dir.join("film.json");
            fs::write(&film_path, &doc).unwrap();
            let dest = dir.join("guia.mp4");
            let report = run_with_program(
                film_path.to_str().unwrap(),
                dest.to_str().unwrap(),
                None,
                Path::new("ffmpeg"),
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(report.frames, 120, "{name}");
            assert!(
                (report.duration_seconds - want_duration).abs() < 1.0e-9,
                "{name} report duration {}",
                report.duration_seconds
            );
            let (want_num, want_den) = want_rate.split_once('/').unwrap();
            assert_eq!(report.frame_rate.numerator.to_string(), want_num, "{name}");
            assert_eq!(
                report.frame_rate.denominator.to_string(),
                want_den,
                "{name}"
            );
            let manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
            assert_eq!(
                manifest["frame_rate"],
                serde_json::json!({
                    "numerator": report.frame_rate.numerator,
                    "denominator": report.frame_rate.denominator
                }),
                "{name} manifest frame_rate"
            );
            assert!(
                (manifest["duration_seconds"].as_f64().unwrap() - want_duration).abs() < 1.0e-9,
                "{name} manifest duration"
            );
            assert!(
                (manifest["frame_attribution"][60]["output_time"]
                    .as_f64()
                    .unwrap()
                    - want_at60)
                    .abs()
                    < 1.0e-9,
                "{name} manifest frame-60 time"
            );
            let probe = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=avg_frame_rate,duration,nb_frames:frame=pts_time",
                    "-of",
                    "json",
                ])
                .arg(&dest)
                .output()
                .unwrap();
            assert!(probe.status.success(), "{name} ffprobe");
            let value: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
            let stream = &value["streams"][0];
            assert_eq!(stream["avg_frame_rate"], want_rate, "{name} container rate");
            assert_eq!(stream["nb_frames"], "120", "{name} frame count");
            let duration: f64 = stream["duration"].as_str().unwrap().parse().unwrap();
            assert!(
                (duration - want_duration).abs() < 1.0e-3,
                "{name} container duration {duration}"
            );
            let frames = value["frames"].as_array().unwrap();
            assert_eq!(frames.len(), 120, "{name} probed frames");
            let at60: f64 = frames[60]["pts_time"].as_str().unwrap().parse().unwrap();
            let tick =
                f64::from(report.frame_rate.denominator) / f64::from(report.frame_rate.numerator);
            assert!(
                (at60 - want_at60).abs() <= tick,
                "{name} frame-60 pts {at60} want {want_at60} within one tick {tick}"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn destino_ocupado_queda_intacto() {
        let dir = tmpdir("ocupado");
        let dest = dir.join("guia.mp4");
        fs::write(&dest, b"original").unwrap();
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("ffmpeg"),
        )
        .unwrap_err();
        assert_eq!(err.code, DESTINATION_EXISTS);
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        assert_eq!(leftovers(&dir), ["guia.mp4"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_encoder_publishes_nothing() {
        let dir = tmpdir("ausente");
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("/nonexistent/ffmpeg-sai009-xyz"),
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE);
        assert!(!dest.exists());
        assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn premature_encoder_close_publishes_no_partial() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("cierre");
        // SAI-211: the stub must first pass the bounded probe
        // (trusted name `ffmpeg`, successful -version with
        // matching identity, exact libx264 listing) and only
        // then close early on the encode launch itself.
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("ffmpeg");
        fs::write(
            &stub,
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V....D libx264 stub listing\\n\"; exit 0;; \
             esac; done\n\
             exit 3\n",
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            &stub,
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_CLOSED_EARLY, "{err}");
        assert!(!dest.exists());
        let rest: Vec<String> = leftovers(&dir).into_iter().filter(|n| n != "bin").collect();
        assert!(rest.is_empty(), "{rest:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn write_stub(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("ffmpeg");
        fs::write(&stub, body).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        stub
    }

    /// SAI-211 first check through the guide path: a
    /// provider printing a plausible version and exiting 7
    /// is rejected at the probe, publishing nothing.
    #[cfg(unix)]
    #[test]
    fn failed_provider_version_publishes_nothing() {
        let dir = tmpdir("sai211-exit7");
        let stub = write_stub(
            &dir,
            "#!/bin/sh\necho \"ffmpeg version 9.9.9-stub Copyright (c) test\"; exit 7\n",
        );
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            &stub,
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE, "{err}");
        assert!(err.message.contains("provider_exit_failed"), "{err}");
        assert!(!dest.exists());
        let rest: Vec<String> = leftovers(&dir).into_iter().filter(|n| n != "bin").collect();
        assert!(rest.is_empty(), "{rest:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-211: libx264 mentioned only in descriptive text,
    /// beside the longer libx264rgb name, is not the exact
    /// encoder; the guide publishes nothing.
    #[cfg(unix)]
    #[test]
    fn descriptive_listing_publishes_nothing() {
        let dir = tmpdir("sai211-descripcion");
        let stub = write_stub(
            &dir,
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V..... = Video (the libx264 encoder family)\\n V....D libx264rgb RGB variant of libx264\\n A..... description mentioning libx264 here\\n\"; exit 0;; \
             esac; done\n\
             cat >/dev/null; exit 0\n",
        );
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            &stub,
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE, "{err}");
        assert!(err.message.contains("encoder_not_listed"), "{err}");
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-211: a disallowed provider name is rejected
    /// before launch (the marker proves nothing ran).
    #[cfg(unix)]
    #[test]
    fn disallowed_provider_rejected_before_launch() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("sai211-no-permitido");
        let marker = dir.join("launched-marker");
        let stub = dir.join("notffmpeg");
        fs::write(
            &stub,
            format!(
                "#!/bin/sh\ntouch \"{}\"\ncat >/dev/null\nexit 0\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let dest = dir.join("guia.mp4");
        let err = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            &stub,
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE, "{err}");
        assert!(err.message.contains("provider_not_allowed"), "{err}");
        assert!(!marker.exists(), "disallowed provider was launched");
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-211: replacing the trusted executable after
    /// resolution fails the encode closed before spawning.
    #[cfg(unix)]
    #[test]
    fn replaced_provider_fails_closed_at_encode() {
        let dir = tmpdir("sai211-reemplazo");
        let stub = write_stub(
            &dir,
            "#!/bin/sh\necho \"ffmpeg version 9.9.9-stub Copyright\"; exit 0\n",
        );
        let provider =
            crate::headless_encode::probe_provider_at("ffmpeg", &stub).expect("provider verifies");
        // Replacement with a different length after resolution.
        fs::write(&stub, "#!/bin/sh\nexit 9 # replacement\n").unwrap();
        let source = two_views();
        let temp = dir.join("temp.mp4.part");
        let err = encode(&source, &temp, &provider, &OperationContext::unlimited()).unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE, "{err}");
        assert!(err.message.contains("provider_replaced"), "{err}");
        assert!(!temp.exists());
        let _ = fs::remove_dir_all(&dir);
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

    /// Decodes a guide frame to rgb24 with FFmpeg.
    fn decode_frame(guide: &Path, frame: u32) -> Vec<u8> {
        let out = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-i",
                guide.to_str().unwrap(),
                "-vf",
                &format!("select=eq(n\\,{frame})"),
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "ffmpeg decode F{frame}");
        assert_eq!(out.stdout.len(), W * H * 3, "F{frame} rgb24 size");
        out.stdout
    }

    fn compare(name: &str, expected: &[u8], actual: &[u8]) -> (f64, u8, f64) {
        assert_eq!(expected.len(), actual.len());
        let mut abs_sum = 0u64;
        let mut sq_sum = 0u64;
        let mut max = 0u8;
        for (&e, &a) in expected.iter().zip(actual) {
            let d = i32::from(e) - i32::from(a);
            abs_sum += d.unsigned_abs() as u64;
            sq_sum += (d * d) as u64;
            max = max.max(d.unsigned_abs() as u8);
        }
        let n = expected.len() as f64;
        let mae = abs_sum as f64 / n;
        let mse = sq_sum as f64 / n;
        let psnr = if mse == 0.0 {
            f64::INFINITY
        } else {
            10.0 * (255.0 * 255.0 / mse).log10()
        };
        eprintln!("F{name}: MAE={mae:.3} max={max} PSNR={psnr:.2} dB");
        (mae, max, psnr)
    }

    #[test]
    fn decoded_guide_respects_the_declared_tolerance() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: comparativa omitida");
            return;
        }
        let dir = tmpdir("roundtrip");
        let dest = dir.join("guia.mp4");
        let report = run_with_program(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report.frames, 120);
        assert_eq!(report.duration_seconds, 5.0);
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        let attribution = manifest["frame_attribution"].as_array().unwrap();
        assert_eq!(attribution.len(), 120);
        assert_eq!(attribution[59]["frame"], 59);
        assert_eq!(attribution[59]["shot"], "A");
        assert_eq!(attribution[60]["frame"], 60);
        assert_eq!(attribution[60]["shot"], "B");
        let source = two_views();
        for frame in [59u32, 60, 72] {
            let planned = planned_at(&source, frame).unwrap();
            let expected = render::rgb(&planned.view);
            let actual = decode_frame(&dest, frame);
            let (mae, _max, psnr) = compare(&frame.to_string(), &expected, &actual);
            assert!(
                mae <= TOLERANCE_MAX_MEAN_ABS_ERROR,
                "F{frame} MAE {mae} > {TOLERANCE_MAX_MEAN_ABS_ERROR}"
            );
            assert!(
                psnr >= TOLERANCE_MIN_PSNR_DB,
                "F{frame} PSNR {psnr} < {TOLERANCE_MIN_PSNR_DB}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-015: with no request there is no track nor sound field; with `SoundRequest` the sibling WAV is
    /// published; an out-of-range mark aborts publishing nothing. Stub encoder swallowing the input and exiting well,
    /// so as not to depend on FFmpeg here. SAI-211: the stub
    /// first passes the bounded probe under the trusted
    /// `ffmpeg` name, and the published WAV stays a sibling
    /// file, never a track muxed into the MP4.
    #[cfg(unix)]
    #[test]
    fn sound_optional_only_on_request() {
        let dir = tmpdir("sonido");
        let stub = write_stub(
            &dir,
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V....D libx264 stub listing\\n\"; exit 0;; \
             esac; done\n\
             cat >/dev/null; exit 0\n",
        );

        let dest = dir.join("sin.mp4");
        let report = run_impl(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            None,
            &stub,
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(report.sound, None);
        assert!(!dir.join("sin.sound.wav").exists());
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        assert!(manifest.get("sound").is_none());

        let marks = dir.join("marcas.json");
        fs::write(&marks, "[120]").unwrap();
        let dest = dir.join("fuera.mp4");
        let err = run_impl(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Some(&SoundRequest {
                marks: Some(marks.clone()),
            }),
            &stub,
            &OperationContext::unlimited(),
        )
        .unwrap_err();
        assert_eq!(err.code, sound::MARK_OUT_OF_RANGE, "{err}");
        assert!(!dest.exists());
        assert!(!dir.join("fuera.sound.wav").exists());
        assert!(!dir.join("fuera.manifest.json").exists());

        let dest = dir.join("con.mp4");
        let report = run_impl(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Some(&SoundRequest { marks: None }),
            &stub,
            &OperationContext::unlimited(),
        )
        .unwrap();
        let sound = report.sound.clone().unwrap();
        assert!(Path::new(&sound).exists());
        let bytes = fs::read(&sound).unwrap();
        assert_eq!(bytes.len(), 44 + 240_000 * 4);
        assert_eq!(&bytes[36..40], b"data");
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        assert_eq!(manifest["sound"]["samples_per_channel"], 240_000);
        assert_eq!(manifest["sound"]["events"][0]["frame"], 60);
        assert_eq!(manifest["sound"]["events"][0]["sample"], 120_000);
        // SAI-211: the WAV is a sibling file named in the
        // manifest sound section, never a muxed MP4 track.
        assert_eq!(manifest["sound"]["track"], "con.sound.wav");
        assert!(manifest.get("muxed_track").is_none(), "{manifest}");
        assert_ne!(report.guide, report.sound.clone().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-048: a budget exhausted mid-encode aborts with the
    /// budget code and publishes nothing: no guide, no manifest and
    /// no temporary left behind.
    #[test]
    fn over_budget_guide_publishes_nothing() {
        if !ffmpeg_present() {
            eprintln!("ffmpeg ausente: codificacion omitida");
            return;
        }
        let dir = tmpdir("sai048-presupuesto");
        let dest = dir.join("guia.mp4");
        let ctx = OperationContext::new(10);
        let err = run_with_program_ctx(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("ffmpeg"),
            &ctx,
        )
        .expect_err("120 frames do not fit a budget of 10");
        assert_eq!(
            err.code,
            crate::operation::OPERATION_BUDGET_EXCEEDED,
            "{err}"
        );
        assert_eq!(ctx.used(), 10);
        assert!(!dest.exists(), "no partial guide is published");
        assert!(!manifest_path_for(&dest).exists(), "no manifest either");
        assert!(
            leftovers(&dir).iter().all(|n| !n.contains(".part")),
            "no temporaries remain: {:?}",
            leftovers(&dir)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-048: a pre-cancelled token stops the guide before any
    /// temporary is reserved; nothing is published.
    #[test]
    fn cancelled_guide_publishes_nothing() {
        let dir = tmpdir("sai048-cancelada");
        let dest = dir.join("guia.mp4");
        let ctx = OperationContext::new(1_000_000);
        ctx.token().cancel();
        let err = run_with_program_ctx(
            "examples/two-views.json",
            dest.to_str().unwrap(),
            None,
            Path::new("ffmpeg"),
            &ctx,
        )
        .expect_err("a cancelled operation encodes nothing");
        assert_eq!(err.code, crate::operation::OPERATION_CANCELLED, "{err}");
        assert!(!dest.exists());
        assert!(
            leftovers(&dir).is_empty(),
            "nothing reserved: {:?}",
            leftovers(&dir)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-214 stub pair: ffmpeg that passes the bounded
    /// probe and, on the encode launch, consumes stdin and
    /// creates the output file named last; ffprobe sibling
    /// that verifies. Each version string is distinct bytes.
    #[cfg(unix)]
    fn write_encoding_pair(dir: &Path, version: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let ffmpeg = bin.join("ffmpeg");
        fs::write(
            &ffmpeg,
            format!(
                "#!/bin/sh\n\
                 for a in \"$@\"; do case \"$a\" in \\\n                 -version) echo \"ffmpeg version {version} Copyright test\"; exit 0;; \\\n                 -encoders) printf \"Encoders:\\n V....D libx264 stub listing\\n\"; exit 0;; \\\n                 esac; done\n\
                 cat >/dev/null\nfor a in \"$@\"; do last=$a; done\n: > \"$last\"\nexit 0\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let ffprobe = bin.join("ffprobe");
        fs::write(
            &ffprobe,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in \\\n                 -version) echo \"ffprobe version {version} Copyright test\"; exit 0;; \\\n                 esac; done\nexit 0\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&ffprobe, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    /// SAI-214 AC4: the same guide encoded by two different
    /// pairs keeps identical pre-codec geometry (shots,
    /// attribution, cuts) while the resolution receipt —
    /// the codec-dependent evidence — names each pair.
    #[cfg(unix)]
    #[test]
    fn sai214_receipt_separates_encoder_from_geometry() {
        let dir = tmpdir("sai214-receipt-geometry");
        let bin_a = write_encoding_pair(&dir.join("a"), "9.9.9-a");
        let bin_b = write_encoding_pair(&dir.join("b"), "9.9.9-b");
        let dest_a = dir.join("guide-a.mp4");
        let dest_b = dir.join("guide-b.mp4");
        let report_a = run_with_program(
            "examples/two-views.json",
            dest_a.to_str().unwrap(),
            None,
            &bin_a.join("ffmpeg"),
        )
        .unwrap();
        let report_b = run_with_program(
            "examples/two-views.json",
            dest_b.to_str().unwrap(),
            None,
            &bin_b.join("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report_a.provider_resolution.mode, "path");
        assert_eq!(
            report_a.provider_resolution.schema,
            PROVIDER_RESOLUTION_SCHEMA
        );
        assert!(report_a.provider_resolution.lock_digest.is_none());
        assert!(
            report_a.provider_resolution.ffprobe.is_some(),
            "verified sibling"
        );
        assert_ne!(
            report_a.provider_resolution.pair_digest, report_b.provider_resolution.pair_digest,
            "different encoders, different receipts"
        );
        let (_, digest_a) = crate::project::file_identity_digest(&bin_a.join("ffmpeg")).unwrap();
        assert_eq!(report_a.provider_resolution.ffmpeg.blake3_hex, digest_a);
        let serialized = serde_json::to_string(&report_a.provider_resolution).unwrap();
        assert!(
            !serialized.contains(&dir.display().to_string()),
            "receipt carries no host path: {serialized}"
        );

        let manifest_a: serde_json::Value =
            serde_json::from_slice(&fs::read(&report_a.manifest).unwrap()).unwrap();
        let manifest_b: serde_json::Value =
            serde_json::from_slice(&fs::read(&report_b.manifest).unwrap()).unwrap();
        for field in [
            "shots",
            "frame_attribution",
            "cuts",
            "frames",
            "duration_seconds",
        ] {
            assert_eq!(
                manifest_a[field], manifest_b[field],
                "pre-codec geometry unchanged by encoder change: {field}"
            );
        }
        assert_eq!(
            manifest_a["provider_resolution"]["pair_digest"],
            report_a.provider_resolution.pair_digest
        );
        assert_eq!(manifest_a["codec"], manifest_b["codec"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// SAI-214 AC4/first check at the guide path: with pair
    /// A adopted next to the source, the guide encodes
    /// through A and publishes the locked receipt; pointing
    /// the same guide at pair B stops with the exact locked
    /// mismatch and publishes nothing.
    #[cfg(unix)]
    #[test]
    fn sai214_locked_guide_reproduces_selected_pair_and_stops_on_mismatch() {
        let dir = tmpdir("sai214-locked-guide");
        let project = dir.join("project");
        fs::create_dir_all(&project).unwrap();
        let scene = project.join("scene.json");
        fs::copy("examples/two-views.json", &scene).unwrap();
        let bin_a = write_encoding_pair(&dir.join("a"), "9.9.9-a");
        let bin_b = write_encoding_pair(&dir.join("b"), "9.9.9-b");
        let adopted = crate::project::adopt_provider(&crate::project::AdoptRequest {
            project_dir: project.clone(),
            target: "guide.mp4".to_string(),
            ffmpeg: bin_a.join("ffmpeg"),
            ffprobe: None,
            origin: None,
            artifact_digest: None,
        })
        .unwrap();

        let dest = project.join("guide.mp4");
        let report = run_with_program(
            scene.to_str().unwrap(),
            dest.to_str().unwrap(),
            None,
            &bin_a.join("ffmpeg"),
        )
        .unwrap();
        assert_eq!(report.provider_resolution.mode, "locked");
        assert_eq!(
            report.provider_resolution.lock_digest.as_deref(),
            Some(adopted.lock_digest.as_str())
        );
        assert_eq!(report.provider_resolution.pair_digest, adopted.pair_digest);
        assert!(report.provider_resolution.ffprobe.is_some());
        assert!(dest.is_file());
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&report.manifest).unwrap()).unwrap();
        assert_eq!(manifest["provider_resolution"]["mode"], "locked");
        assert_eq!(
            manifest["provider_resolution"]["lock_digest"],
            adopted.lock_digest
        );

        // Mismatch control: pair B is not the locked pair.
        let dest_b = project.join("guide.mp4");
        let _ = fs::remove_file(&dest_b);
        let _ = fs::remove_file(project.join("guide.manifest.json"));
        let err = run_with_program(
            scene.to_str().unwrap(),
            dest_b.to_str().unwrap(),
            None,
            &bin_b.join("ffmpeg"),
        )
        .unwrap_err();
        assert_eq!(err.code, ENCODER_UNAVAILABLE, "{err}");
        assert!(
            err.message.contains("locked_provider_mismatch"),
            "exact mismatch stops the guide: {err}"
        );
        assert!(!dest_b.exists(), "nothing published on mismatch");
        assert!(!project.join("guide.manifest.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Optional dump (SAI009_DUMP_DIR) of pre-codec RGBs of F59/F60/F72 for external verification with FFmpeg/python.
    #[test]
    fn dump_rgb_before_the_codec() {
        let Ok(dir) = std::env::var("SAI009_DUMP_DIR") else {
            return;
        };
        let source = two_views();
        for frame in [59u32, 60, 72] {
            let planned = planned_at(&source, frame).unwrap();
            fs::write(
                Path::new(&dir).join(format!("F{frame}.rgb")),
                render::rgb(&planned.view),
            )
            .unwrap();
        }
    }

    // ---- SAI-215: managed FFmpeg bundle install ----

    #[cfg(unix)]
    fn sai215_real_pair() -> Option<(PathBuf, PathBuf)> {
        let find = |program: &str| -> Option<PathBuf> {
            let path_var = std::env::var_os("PATH")?;
            std::env::split_paths(&path_var)
                .map(|dir| dir.join(program))
                .find(|candidate| candidate.is_file())
        };
        let ffmpeg = find("ffmpeg")?;
        let ffprobe = find("ffprobe")?;
        let ok = Command::new(&ffmpeg)
            .arg("-version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false);
        if !ok {
            return None;
        }
        Some((ffmpeg, ffprobe))
    }

    #[cfg(unix)]
    fn sai215_chmod_exec(path: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct Sai215Fixture {
        root: PathBuf,
        bundle: PathBuf,
        catalog: PathBuf,
        project: PathBuf,
        cache: PathBuf,
        origin: String,
        bundle_digest: String,
    }

    /// Recomputes metadata + catalog digests from whatever
    /// component bytes currently sit in the bundle directory.
    #[cfg(unix)]
    fn sai215_finalize(
        bundle: &Path,
        catalog: &Path,
        origin: &str,
        license: &str,
        expires_on: &str,
        metadata_revoked: bool,
    ) -> String {
        let mut components = Vec::new();
        for program in ["ffmpeg", "ffprobe"] {
            let (size, digest) =
                crate::project::file_identity_digest(&bundle.join(program)).unwrap();
            components.push(ManagedComponent {
                program: program.to_string(),
                size_bytes: size,
                blake3_hex: digest,
            });
        }
        let metadata = ManagedBundleMetadata {
            schema: MANAGED_BUNDLE_SCHEMA.to_string(),
            version: "9.0.2".to_string(),
            license: license.to_string(),
            platform: crate::project::current_platform(),
            expires_on: expires_on.to_string(),
            revoked: metadata_revoked,
            origin: origin.to_string(),
            components,
        };
        let metadata_bytes = serde_json::to_vec(&metadata).unwrap();
        fs::write(bundle.join("metadata.json"), &metadata_bytes).unwrap();
        let metadata_digest = blake3::hash(&metadata_bytes).to_hex().to_string();
        let bundle_digest = managed_bundle_digest(&metadata_digest, &metadata);
        let catalog_doc = serde_json::json!({
            "schema": MANAGED_CATALOG_SCHEMA,
            "entries": [{
                "id": "ffmpeg-9.0.2-linux-x86_64",
                "target": "guide.mp4",
                "origin": origin,
                "version": metadata.version,
                "license": metadata.license,
                "platform": metadata.platform,
                "metadata_digest": metadata_digest,
                "bundle_digest": bundle_digest,
                "expires_on": metadata.expires_on,
            }],
        });
        fs::write(catalog, serde_json::to_vec_pretty(&catalog_doc).unwrap()).unwrap();
        bundle_digest
    }

    #[cfg(unix)]
    fn sai215_fixture(name: &str, origin: Option<String>) -> Option<Sai215Fixture> {
        let (ffmpeg, ffprobe) = sai215_real_pair()?;
        let root = tmpdir(name);
        let bundle = root.join("bundle");
        fs::create_dir_all(&bundle).unwrap();
        fs::copy(&ffmpeg, bundle.join("ffmpeg")).unwrap();
        fs::copy(&ffprobe, bundle.join("ffprobe")).unwrap();
        sai215_chmod_exec(&bundle.join("ffmpeg"));
        sai215_chmod_exec(&bundle.join("ffprobe"));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::copy("examples/two-views.json", project.join("scene.json")).unwrap();
        let origin = origin.unwrap_or_else(|| {
            fs::canonicalize(&bundle)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        });
        let catalog = root.join("catalog.json");
        let bundle_digest = sai215_finalize(
            &bundle,
            &catalog,
            &origin,
            "GPL-3.0-or-later",
            "2030-01-01",
            false,
        );
        Some(Sai215Fixture {
            cache: root.join("cache"),
            root,
            bundle,
            catalog,
            project,
            origin,
            bundle_digest,
        })
    }

    #[cfg(unix)]
    fn sai215_request(fx: &Sai215Fixture) -> ManagedInstallRequest {
        ManagedInstallRequest {
            project_dir: fx.project.clone(),
            target: "guide.mp4".to_string(),
            source: Some(fx.origin.clone()),
            catalog_path: fx.catalog.clone(),
            cache_dir: Some(fx.cache.clone()),
            grant: crate::jobs::MaintenanceGrant::owner("local-owner"),
            today: "2026-12-23".to_string(),
            space_budget_bytes: None,
            crash_after: None,
        }
    }

    #[cfg(unix)]
    fn sai215_snapshot(roots: &[&Path]) -> Vec<(String, u64, String)> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, u64, String)>) {
            let mut entries: Vec<PathBuf> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let bytes = fs::read(&path).unwrap();
                    out.push((
                        path.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        bytes.len() as u64,
                        blake3::hash(&bytes).to_hex().to_string(),
                    ));
                }
            }
        }
        let mut out = Vec::new();
        for root in roots {
            if root.exists() {
                walk(root, root, &mut out);
            }
        }
        out.sort();
        out
    }

    #[cfg(unix)]
    fn sai215_tar(entries: &[(&str, u8, Option<u64>, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, typeflag, declared, body) in entries {
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name.as_bytes());
            let size = declared.unwrap_or(body.len() as u64);
            let size_field = format!("{:011o}\0", size);
            header[124..124 + size_field.len()].copy_from_slice(size_field.as_bytes());
            header[156] = *typeflag;
            for byte in &mut header[148..156] {
                *byte = b' ';
            }
            let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
            let sum_field = format!("{:06o}\0 ", sum);
            header[148..148 + sum_field.len()].copy_from_slice(sum_field.as_bytes());
            out.extend_from_slice(&header);
            out.extend_from_slice(body);
            let pad = (512 - body.len() % 512) % 512;
            out.extend(std::iter::repeat_n(0, pad));
        }
        out.extend(std::iter::repeat_n(0, 1024));
        out
    }

    /// SAI-215 first check + AC4: from an empty cache, plan
    /// (no writes), local import, managed lock, cache
    /// resolution, a real decoded guide, and a repeated
    /// offline sync that changes nothing.
    #[cfg(unix)]
    #[test]
    fn sai215_local_import_from_empty_cache_installs_and_encodes() {
        let Some(fx) = sai215_fixture("sai215-local", None) else {
            eprintln!("NOT_RUN sai215_local_import: no real ffmpeg/ffprobe on PATH");
            return;
        };
        let request = sai215_request(&fx);
        let plan = plan_managed_install(&request).unwrap();
        assert_eq!(plan.origin, fx.origin);
        assert_eq!(plan.version, "9.0.2");
        assert_eq!(plan.license, "GPL-3.0-or-later");
        assert!(plan.size_bytes > 0);
        assert!(!plan.affected_operations.is_empty());
        assert!(plan.recovery.contains("re-running"));
        assert_eq!(plan.requests_made, 0);
        assert!(!fx.cache.exists(), "plan writes nothing");
        assert!(
            crate::project::load_provider_lock(&fx.project)
                .unwrap()
                .is_none(),
            "plan locks nothing"
        );

        let report = install_managed_provider(&request, None).unwrap();
        assert_eq!(report.schema, MANAGED_INSTALL_SCHEMA);
        assert!(report.active);
        assert_eq!(report.counters.requests_made, 0);
        assert!(report.counters.bytes_verified > 0);
        let version_dir = managed_version_dir(&fx.cache, &fx.bundle_digest);
        assert!(version_dir.join("ffmpeg").exists());
        assert!(version_dir.join("ffprobe").exists());
        let active: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fx.cache.join("active.json")).unwrap())
                .unwrap();
        assert_eq!(active["bundle_digest"], fx.bundle_digest);
        let lock = crate::project::load_provider_lock(&fx.project)
            .unwrap()
            .expect("managed lock committed");
        let locked = crate::project::locked_target(&lock, "guide.mp4").unwrap();
        assert_eq!(locked.provenance.origin, "managed");
        assert!(locked.provenance.restorable);
        assert_eq!(
            locked.provenance.trusted_artifact_digest.as_deref(),
            Some(fx.bundle_digest.as_str())
        );

        // Cache resolution names the exact cached pair.
        let resolved = resolve_managed_cache(&fx.project, "guide.mp4", Some(&fx.cache))
            .unwrap()
            .expect("managed cache resolves");
        assert_eq!(
            resolved.provider.path(),
            version_dir.join("ffmpeg").as_path()
        );
        resolved.provider.check_unchanged().unwrap();

        // A real guide through the managed pair, decoded
        // frame count verified independently by its ffprobe.
        let dest = fx.project.join("guide.mp4");
        let report = run_with_program_ctx(
            fx.project.join("scene.json").to_str().unwrap(),
            dest.to_str().unwrap(),
            None,
            &version_dir.join("ffmpeg"),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(report.provider_resolution.origin, "managed");
        assert_eq!(report.provider_resolution.mode, "locked");
        let probe = Command::new(version_dir.join("ffprobe"))
            .args([
                "-v",
                "error",
                "-count_frames",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "json",
            ])
            .arg(&dest)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let doc: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(doc["streams"][0]["nb_read_frames"], "120");

        // Warm-cache repeated locked sync: zero changes.
        let before = sai215_snapshot(&[&fx.project, &fx.cache]);
        for _ in 0..2 {
            let sync = sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap();
            assert_eq!(sync.status, "locked_ok");
            assert!(!sync.network && sync.locked && !sync.resolved_other_version);
        }
        assert_eq!(sai215_snapshot(&[&fx.project, &fx.cache]), before);
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-215 AC1/AC4: the approved network source is
    /// exercised through a controlled loopback fixture
    /// server; exactly one request installs, repeated
    /// locked syncs make zero further requests.
    #[cfg(unix)]
    #[test]
    fn sai215_loopback_network_fixture_installs_once_sync_offline() {
        use std::io::{Read as _, Write as _};
        let Some((ffmpeg, ffprobe)) = sai215_real_pair() else {
            eprintln!("NOT_RUN sai215_loopback: no real ffmpeg/ffprobe on PATH");
            return;
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = format!("http://127.0.0.1:{port}/bundle.tar");
        let Some(fx) = sai215_fixture("sai215-net", Some(origin.clone())) else {
            eprintln!("NOT_RUN sai215_loopback: no real pair");
            return;
        };
        // Build the tar payload from the fixture bytes.
        let mut entries: Vec<(String, u8, Option<u64>, Vec<u8>)> = Vec::new();
        for name in ["ffmpeg", "ffprobe", "metadata.json"] {
            entries.push((
                name.to_string(),
                b'0',
                None,
                fs::read(fx.bundle.join(name)).unwrap(),
            ));
        }
        let _ = (ffmpeg, ffprobe);
        let tar: Vec<u8> = entries
            .iter()
            .fold(Vec::new(), |mut acc, (name, flag, size, body)| {
                let one = sai215_tar(&[(name, *flag, *size, body)]);
                acc.extend_from_slice(&one[..one.len() - 1024]);
                acc
            });
        let mut tar = tar;
        tar.extend(std::iter::repeat_n(0, 1024));

        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server_hits = hits.clone();
        let server_stop = stop.clone();
        let server_tar = tar.clone();
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !server_stop.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                        let mut buf = [0u8; 4096];
                        let _ = stream.read(&mut buf);
                        server_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            server_tar.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&server_tar);
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let request = sai215_request(&fx);
        let report = install_managed_provider(&request, None).unwrap();
        assert_eq!(report.counters.requests_made, 1);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(report.active);

        let before = sai215_snapshot(&[&fx.project, &fx.cache]);
        for _ in 0..2 {
            sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap();
        }
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "locked offline sync makes zero requests"
        );
        assert_eq!(sai215_snapshot(&[&fx.project, &fx.cache]), before);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = server.join();
        let _ = fs::remove_dir_all(&fx.root);
    }

    #[cfg(unix)]
    type Sai215RejectCase = (
        &'static str,
        Box<dyn Fn(&Sai215Fixture, &mut ManagedInstallRequest)>,
        &'static str,
    );

    /// SAI-215 AC1/AC2 negative controls: grant, approval,
    /// expiry, revocation, platform, license, tampered bytes
    /// and project hooks are each refused with their stable
    /// code, leaving no cache selection and no lock.
    #[cfg(unix)]
    #[test]
    fn sai215_rejections_leave_no_selection_or_lock() {
        let cases: Vec<Sai215RejectCase> = vec![
            (
                "readonly-grant",
                Box::new(|_fx, req| {
                    req.grant = crate::jobs::MaintenanceGrant::read_only("guest");
                }),
                crate::jobs::PERMISSION_DENIED,
            ),
            (
                "unapproved-source",
                Box::new(|fx, req| {
                    req.source = Some(format!("{}/other", fx.origin));
                }),
                MANAGED_SOURCE_NOT_APPROVED,
            ),
            (
                "expired",
                Box::new(|fx, _req| {
                    sai215_finalize(
                        &fx.bundle,
                        &fx.catalog,
                        &fx.origin.clone(),
                        "GPL-3.0-or-later",
                        "2020-01-01",
                        false,
                    );
                }),
                MANAGED_METADATA_EXPIRED,
            ),
            (
                "revoked",
                Box::new(|fx, _req| {
                    sai215_finalize(
                        &fx.bundle,
                        &fx.catalog,
                        &fx.origin.clone(),
                        "GPL-3.0-or-later",
                        "2030-01-01",
                        true,
                    );
                }),
                MANAGED_METADATA_REVOKED,
            ),
            (
                "license",
                Box::new(|fx, _req| {
                    sai215_finalize(
                        &fx.bundle,
                        &fx.catalog,
                        &fx.origin.clone(),
                        "Proprietary",
                        "2030-01-01",
                        false,
                    );
                }),
                MANAGED_LICENSE_UNSUPPORTED,
            ),
            (
                "tampered",
                Box::new(|fx, _req| {
                    let mut bytes = fs::read(fx.bundle.join("ffmpeg")).unwrap();
                    bytes.push(0xFF);
                    fs::write(fx.bundle.join("ffmpeg"), bytes).unwrap();
                }),
                MANAGED_DIGEST_MISMATCH,
            ),
            (
                "project-hook",
                Box::new(|fx, req| {
                    let inside = fx.project.join("catalog.json");
                    fs::copy(&fx.catalog, &inside).unwrap();
                    req.catalog_path = inside;
                }),
                MANAGED_PROJECT_HOOK_REJECTED,
            ),
        ];
        for (name, mutate, expected) in cases {
            let Some(fx) = sai215_fixture(&format!("sai215-reject-{name}"), None) else {
                eprintln!("NOT_RUN sai215_rejections: no real pair");
                return;
            };
            let mut request = sai215_request(&fx);
            mutate(&fx, &mut request);
            let err = install_managed_provider(&request, None).unwrap_err();
            assert_eq!(err.code, expected, "case {name}: {err}");
            assert!(
                !fx.cache.join("active.json").exists(),
                "case {name}: no active selection"
            );
            assert!(
                crate::project::load_provider_lock(&fx.project)
                    .unwrap()
                    .is_none(),
                "case {name}: no lock"
            );
            let _ = fs::remove_dir_all(&fx.root);
        }
        // Wrong platform is a catalog-only mutation (entry
        // platform disagrees with this host).
        let Some(fx) = sai215_fixture("sai215-reject-platform", None) else {
            eprintln!("NOT_RUN sai215_rejections: no real pair");
            return;
        };
        let mut doc: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&fx.catalog).unwrap()).unwrap();
        doc["entries"][0]["platform"] = serde_json::json!("aarch64-unknown-linux-gnu");
        fs::write(&fx.catalog, serde_json::to_vec(&doc).unwrap()).unwrap();
        let err = install_managed_provider(&sai215_request(&fx), None).unwrap_err();
        assert_eq!(err.code, MANAGED_PLATFORM_MISMATCH, "{err}");
        assert!(!fx.cache.join("active.json").exists());
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-215 AC2 archive safety: escaping entries, unsafe
    /// link typeflags and unbounded declared expansion in a
    /// tar bundle are refused before extraction completes.
    #[cfg(unix)]
    #[test]
    fn sai215_tar_unsafe_entries_are_rejected() {
        let Some(fx) = sai215_fixture("sai215-tar", None) else {
            eprintln!("NOT_RUN sai215_tar: no real pair");
            return;
        };
        let cases: Vec<(&str, Vec<u8>, &'static str)> = vec![
            (
                "escape",
                sai215_tar(&[("../evil", b'0', None, b"x")]),
                MANAGED_ARCHIVE_UNSAFE,
            ),
            (
                "symlink",
                sai215_tar(&[("ffmpeg", b'2', None, b"")]),
                MANAGED_ARCHIVE_UNSAFE,
            ),
            (
                "expansion",
                sai215_tar(&[("ffmpeg", b'0', Some(MANAGED_FILE_MAX_BYTES + 1), b"")]),
                MANAGED_EXPANSION_EXCEEDED,
            ),
        ];
        for (name, tar, expected) in cases {
            let tar_path = fx.root.join(format!("bundle-{name}.tar"));
            fs::write(&tar_path, &tar).unwrap();
            let origin = fs::canonicalize(&tar_path)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mut doc: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&fx.catalog).unwrap()).unwrap();
            doc["entries"][0]["origin"] = serde_json::json!(origin);
            let catalog = fx.root.join(format!("catalog-{name}.json"));
            fs::write(&catalog, serde_json::to_vec(&doc).unwrap()).unwrap();
            let mut request = sai215_request(&fx);
            request.source = Some(origin);
            request.catalog_path = catalog;
            request.cache_dir = Some(fx.root.join(format!("cache-{name}")));
            let err = install_managed_provider(&request, None).unwrap_err();
            assert_eq!(err.code, expected, "case {name}: {err}");
            assert!(
                !request
                    .cache_dir
                    .clone()
                    .unwrap()
                    .join("active.json")
                    .exists(),
                "case {name}: nothing activated"
            );
        }
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-215 AC3: crash after staging, after the version
    /// commit and after the active write each retain one
    /// working selection (or none, never a partial one), and
    /// a recovery install completes the commit.
    #[cfg(unix)]
    #[test]
    fn sai215_crash_recovery_keeps_one_working_selection() {
        let Some(fx) = sai215_fixture("sai215-crash", None) else {
            eprintln!("NOT_RUN sai215_crash: no real pair");
            return;
        };
        let version_dir = managed_version_dir(&fx.cache, &fx.bundle_digest);
        // Crash after staging: nothing committed.
        let mut request = sai215_request(&fx);
        request.crash_after = Some(ManagedCrashPoint::AfterStage);
        let err = install_managed_provider(&request, None).unwrap_err();
        assert_eq!(err.code, MANAGED_INJECTED_CRASH, "{err}");
        assert!(!version_dir.exists(), "no version committed at stage crash");
        assert!(!fx.cache.join("active.json").exists());
        assert!(
            fs::read_dir(&fx.cache)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".staging-")),
            "simulated crash leaves the stage a real crash would leave"
        );
        // Recovery completes and clears the leftover stage.
        let ok = sai215_request(&fx);
        install_managed_provider(&ok, None).unwrap();
        assert!(version_dir.join("ffmpeg").exists());
        assert!(
            !fs::read_dir(&fx.cache)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".staging-")),
            "recovery cleared stale staging"
        );
        let active_before = fs::read(fx.cache.join("active.json")).unwrap();
        // Crash after the active write on a fresh fixture:
        // selection complete, lock not yet committed.
        let Some(fx2) = sai215_fixture("sai215-crash2", None) else {
            eprintln!("NOT_RUN sai215_crash: no real pair");
            return;
        };
        let mut request2 = sai215_request(&fx2);
        request2.crash_after = Some(ManagedCrashPoint::AfterActiveWrite);
        let err = install_managed_provider(&request2, None).unwrap_err();
        assert_eq!(err.code, MANAGED_INJECTED_CRASH, "{err}");
        assert!(fx2.cache.join("active.json").exists());
        assert!(
            crate::project::load_provider_lock(&fx2.project)
                .unwrap()
                .is_none(),
            "lock commit had not happened at the crash"
        );
        install_managed_provider(&sai215_request(&fx2), None).unwrap();
        sync_managed_locked(&fx2.project, "guide.mp4", Some(&fx2.cache)).unwrap();
        assert_eq!(
            fs::read(fx.cache.join("active.json")).unwrap(),
            active_before,
            "first fixture selection untouched by the second"
        );
        let _ = fs::remove_dir_all(&fx.root);
        let _ = fs::remove_dir_all(&fx2.root);
    }

    /// SAI-215 AC3: low space (injected budget) and a failed
    /// staged probe retain the previous working selection
    /// and publish no partial executable.
    #[cfg(unix)]
    #[test]
    fn sai215_low_space_and_probe_failure_keep_selection() {
        let Some(fx) = sai215_fixture("sai215-space", None) else {
            eprintln!("NOT_RUN sai215_space: no real pair");
            return;
        };
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let active_before = fs::read(fx.cache.join("active.json")).unwrap();

        let mut low = sai215_request(&fx);
        low.space_budget_bytes = Some(1);
        let err = install_managed_provider(&low, None).unwrap_err();
        assert_eq!(err.code, MANAGED_INSUFFICIENT_SPACE, "{err}");
        assert_eq!(
            fs::read(fx.cache.join("active.json")).unwrap(),
            active_before
        );
        sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap();

        // Probe failure: ffprobe stub that prints a plausible
        // version and exits 7 (metadata digests match the
        // stub, so only the real probe can refuse it).
        let stub = fx.root.join("stub-bundle");
        fs::create_dir_all(&stub).unwrap();
        fs::copy(fx.bundle.join("ffmpeg"), stub.join("ffmpeg")).unwrap();
        fs::write(
            stub.join("ffprobe"),
            "#!/bin/sh\necho \"ffprobe version 9.0.2-stub\"\nexit 7\n",
        )
        .unwrap();
        sai215_chmod_exec(&stub.join("ffmpeg"));
        sai215_chmod_exec(&stub.join("ffprobe"));
        let origin = fs::canonicalize(&stub)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let catalog = fx.root.join("catalog-stub.json");
        let stub_digest = sai215_finalize(
            &stub,
            &catalog,
            &origin,
            "GPL-3.0-or-later",
            "2030-01-01",
            false,
        );
        let mut request = sai215_request(&fx);
        request.source = Some(origin);
        request.catalog_path = catalog;
        let err = install_managed_provider(&request, None).unwrap_err();
        assert_eq!(err.code, MANAGED_PROBE_FAILED, "{err}");
        assert_eq!(
            fs::read(fx.cache.join("active.json")).unwrap(),
            active_before
        );
        assert!(
            !managed_version_dir(&fx.cache, &stub_digest).exists(),
            "failed probe publishes no version directory"
        );
        sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap();
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-215 AC3: a concurrent install holding the cache
    /// lock refuses the next request; after release the same
    /// install proceeds.
    #[cfg(unix)]
    #[test]
    fn sai215_concurrent_install_is_refused() {
        let Some(fx) = sai215_fixture("sai215-concurrent", None) else {
            eprintln!("NOT_RUN sai215_concurrent: no real pair");
            return;
        };
        fs::create_dir_all(&fx.cache).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(fx.cache.join("install.lock"))
            .unwrap();
        held.try_lock().unwrap();
        let err = install_managed_provider(&sai215_request(&fx), None).unwrap_err();
        assert_eq!(err.code, MANAGED_INSTALL_IN_PROGRESS, "{err}");
        assert!(!fx.cache.join("active.json").exists());
        drop(held);
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-215 AC4: with the cache gone, managed sync and
    /// cache resolution fail explicitly — no download, no
    /// substitution.
    #[cfg(unix)]
    #[test]
    fn sai215_missing_cache_fails_explicitly() {
        let Some(fx) = sai215_fixture("sai215-missing", None) else {
            eprintln!("NOT_RUN sai215_missing: no real pair");
            return;
        };
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let empty = fx.root.join("empty-cache");
        let err = sync_managed_locked(&fx.project, "guide.mp4", Some(&empty)).unwrap_err();
        assert_eq!(err.code, MANAGED_CACHE_MISSING, "{err}");
        assert!(err.message.contains("tools install"), "{err}");
        let err = match resolve_managed_cache(&fx.project, "guide.mp4", Some(&empty)) {
            Err(e) => e,
            Ok(_) => panic!("missing cache must fail explicitly"),
        };
        assert_eq!(err.code, MANAGED_CACHE_MISSING, "{err}");
        // And with the version removed from the real cache.
        fs::remove_dir_all(managed_version_dir(&fx.cache, &fx.bundle_digest)).unwrap();
        let err = sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap_err();
        assert_eq!(err.code, MANAGED_CACHE_MISSING, "{err}");
        let _ = fs::remove_dir_all(&fx.root);
    }

    // ---- SAI-216: managed update planning, capability loss, rollback ----

    #[cfg(unix)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Sai216Stub {
        /// `-encoders` listing filtered: libx264rgb absent.
        NoRgb,
        /// Listing complete, RGB encode exits 1.
        FailRgb,
        /// Plain delegating stub: distinct component bytes
        /// (hence a distinct pair digest) over real encodes.
        Delegate,
    }

    /// Like `sai215_finalize` with an explicit version/id,
    /// so several candidate bundles can coexist in one cache.
    #[cfg(unix)]
    fn sai216_finalize(
        bundle: &Path,
        catalog: &Path,
        origin: &str,
        version: &str,
        id: &str,
        metadata_revoked: bool,
    ) -> String {
        let mut components = Vec::new();
        for program in ["ffmpeg", "ffprobe"] {
            let (size, digest) =
                crate::project::file_identity_digest(&bundle.join(program)).unwrap();
            components.push(ManagedComponent {
                program: program.to_string(),
                size_bytes: size,
                blake3_hex: digest,
            });
        }
        let metadata = ManagedBundleMetadata {
            schema: MANAGED_BUNDLE_SCHEMA.to_string(),
            version: version.to_string(),
            license: "GPL-3.0-or-later".to_string(),
            platform: crate::project::current_platform(),
            expires_on: "2030-01-01".to_string(),
            revoked: metadata_revoked,
            origin: origin.to_string(),
            components,
        };
        let metadata_bytes = serde_json::to_vec(&metadata).unwrap();
        fs::write(bundle.join("metadata.json"), &metadata_bytes).unwrap();
        let metadata_digest = blake3::hash(&metadata_bytes).to_hex().to_string();
        let bundle_digest = managed_bundle_digest(&metadata_digest, &metadata);
        let catalog_doc = serde_json::json!({
            "schema": MANAGED_CATALOG_SCHEMA,
            "entries": [{
                "id": id,
                "target": "guide.mp4",
                "origin": origin,
                "version": metadata.version,
                "license": metadata.license,
                "platform": metadata.platform,
                "metadata_digest": metadata_digest,
                "bundle_digest": bundle_digest,
                "expires_on": metadata.expires_on,
            }],
        });
        fs::write(catalog, serde_json::to_vec_pretty(&catalog_doc).unwrap()).unwrap();
        bundle_digest
    }

    /// Builds one candidate bundle directory (real system
    /// pair, or a delegating stub ffmpeg) plus its catalog
    /// under `root`. Returns `(bundle, catalog, origin, digest)`.
    /// Stub honesty (SAI-216 first check): the system ffmpeg
    /// *has* libx264rgb, so a bundle "without libx264rgb" is
    /// a delegating stub whose `-encoders` listing omits the
    /// exact name — the same fake-provider style as SAI-211 —
    /// while the binary still really encodes through the
    /// delegated system ffmpeg for every other profile.
    #[cfg(unix)]
    fn sai216_bundle(
        root: &Path,
        name: &str,
        version: &str,
        stub: Option<Sai216Stub>,
        metadata_revoked: bool,
    ) -> Option<(PathBuf, PathBuf, String, String)> {
        let (ffmpeg, ffprobe) = sai215_real_pair()?;
        let bundle = root.join(format!("{name}-bundle"));
        fs::create_dir_all(&bundle).unwrap();
        match stub {
            None => {
                fs::copy(&ffmpeg, bundle.join("ffmpeg")).unwrap();
            }
            Some(kind) => {
                let real = fs::canonicalize(&ffmpeg).unwrap();
                let filter = if kind == Sai216Stub::NoRgb {
                    "\"$REAL\" \"$@\" | grep -v 'libx264rgb'\n             exit 0;; \\\n             "
                } else {
                    "\"$REAL\" \"$@\";; \\\n             "
                };
                let fail_rgb = if kind == Sai216Stub::FailRgb {
                    "prev=\"\"; for a in \"$@\"; do if [ \"$prev\" = \"-c:v\" ] && [ \"$a\" = \"libx264rgb\" ]; then cat >/dev/null 2>/dev/null; exit 1; fi; prev=\"$a\"; done\n             "
                } else {
                    ""
                };
                let script = if kind == Sai216Stub::Delegate {
                    format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", real.display())
                } else {
                    format!(
                        "#!/bin/sh\n\
                         REAL=\"{}\"\n\
                         {fail_rgb}for a in \"$@\"; do case \"$a\" in \\\n                         -encoders) {filter}esac; done\n\
                         exec \"$REAL\" \"$@\"\n",
                        real.display()
                    )
                };
                fs::write(bundle.join("ffmpeg"), script).unwrap();
            }
        }
        fs::copy(&ffprobe, bundle.join("ffprobe")).unwrap();
        sai215_chmod_exec(&bundle.join("ffmpeg"));
        sai215_chmod_exec(&bundle.join("ffprobe"));
        let origin = fs::canonicalize(&bundle)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let catalog = root.join(format!("{name}-catalog.json"));
        let digest = sai216_finalize(
            &bundle,
            &catalog,
            &origin,
            version,
            &format!("ffmpeg-{version}-linux-x86_64"),
            metadata_revoked,
        );
        Some((bundle, catalog, origin, digest))
    }

    #[cfg(unix)]
    fn sai216_request(
        projects: Vec<PathBuf>,
        catalog: &Path,
        origin: &str,
        cache: &Path,
    ) -> ManagedUpdateRequest {
        ManagedUpdateRequest {
            projects,
            target: "guide.mp4".to_string(),
            source: Some(origin.to_string()),
            catalog_path: catalog.to_path_buf(),
            cache_dir: Some(cache.to_path_buf()),
            grant: crate::jobs::MaintenanceGrant::owner("local-owner"),
            today: "2026-12-23".to_string(),
            crash_after: None,
        }
    }

    #[cfg(unix)]
    fn sai216_active_digest(cache: &Path) -> String {
        let active: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(cache.join("active.json")).unwrap()).unwrap();
        active["bundle_digest"].as_str().unwrap().to_string()
    }

    #[cfg(unix)]
    fn sai216_lock_bundle_digest(project: &Path) -> Option<String> {
        let lock = crate::project::load_provider_lock(project).unwrap()?;
        crate::project::locked_target(&lock, "guide.mp4")?
            .provenance
            .trusted_artifact_digest
            .clone()
    }

    /// SAI-216 first check + AC1: a newer candidate without
    /// libx264rgb (stub listing) while the installed pair
    /// still provides it. Outdated and plan show version,
    /// source, download, trust changes and the lost
    /// operation per affected project, write nothing, keep a
    /// stable plan digest, and serve the second check from
    /// the capability cache (only changed providers probe).
    #[cfg(unix)]
    #[test]
    fn sai216_outdated_and_plan_show_capability_loss_readonly() {
        let Some(fx) = sai215_fixture("sai216-first", None) else {
            eprintln!("NOT_RUN sai216_first: no real ffmpeg/ffprobe on PATH");
            return;
        };
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let Some((_bundle, catalog, origin, _digest)) = sai216_bundle(
            &fx.root,
            "cand-norgb",
            "9.0.3",
            Some(Sai216Stub::NoRgb),
            false,
        ) else {
            eprintln!("NOT_RUN sai216_first: no real pair");
            return;
        };
        let request = sai216_request(vec![fx.project.clone()], &catalog, &origin, &fx.cache);
        let before = sai215_snapshot(&[&fx.project, &fx.cache]);

        let outdated = plan_managed_outdated(&request).unwrap();
        assert_eq!(outdated.schema, MANAGED_OUTDATED_SCHEMA);
        assert_eq!(outdated.status, "outdated");
        assert_eq!(outdated.candidate_version, "9.0.3");
        assert_eq!(outdated.current.as_ref().unwrap().version, "9.0.2");
        assert!(outdated.current_known);
        assert_eq!(outdated.candidate_origin, origin);
        assert!(outdated.download_bytes > 0);
        assert_eq!(outdated.download_requests, 0);
        assert!(
            outdated
                .trust_changes
                .iter()
                .any(|change| change.starts_with("version:")),
            "{:?}",
            outdated.trust_changes
        );
        assert_eq!(
            outdated.lost_capabilities,
            vec!["ffmpeg.libx264rgb".to_string()]
        );
        assert_eq!(
            outdated.lost_required_capabilities,
            vec!["ffmpeg.libx264rgb".to_string()]
        );
        assert!(
            outdated
                .lost_operations
                .iter()
                .any(|op| op == "guide:rgb-master"),
            "{:?}",
            outdated.lost_operations
        );
        assert!(outdated.gained_operations.is_empty());
        assert_eq!(outdated.projects.len(), 1);
        let impact = &outdated.projects[0];
        assert_eq!(impact.origin, "managed");
        assert!(impact.affected);
        assert_eq!(impact.current_version.as_deref(), Some("9.0.2"));
        assert!(
            impact
                .lost_operations
                .iter()
                .any(|op| op == "guide:rgb-master")
        );
        assert_eq!(outdated.counters.new_world_samples, 0);
        assert_eq!(
            sai215_snapshot(&[&fx.project, &fx.cache]),
            before,
            "outdated writes nothing"
        );

        let plan = plan_managed_update(&request).unwrap();
        assert_eq!(plan.schema, MANAGED_UPDATE_PLAN_SCHEMA);
        assert_eq!(
            plan.plan_digest, outdated.plan_digest,
            "stable reviewed digest"
        );
        // Warm second check: every inventory answer is a
        // targeted cache hit; zero new probes, zero samples.
        assert_eq!(
            plan.counters.capability_probes_run, 0,
            "{:?}",
            plan.counters
        );
        assert!(
            plan.counters.capability_cache_hits >= 8,
            "{:?}",
            plan.counters
        );
        assert_eq!(plan.counters.new_world_samples, 0);
        assert_eq!(
            sai215_snapshot(&[&fx.project, &fx.cache]),
            before,
            "plan writes nothing"
        );
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-216 AC2 negative controls: stale plan, capability
    /// loss, downgrade, revoked candidate and a read-only
    /// grant are each refused with their stable code and the
    /// active selection untouched.
    #[cfg(unix)]
    #[test]
    fn sai216_apply_refusals_keep_selection() {
        let Some(fx) = sai215_fixture("sai216-refuse", None) else {
            eprintln!("NOT_RUN sai216_refuse: no real pair");
            return;
        };
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let active_before = fs::read(fx.cache.join("active.json")).unwrap();
        let Some((_b, catalog, origin, _d)) =
            sai216_bundle(&fx.root, "cand-good", "9.0.3", None, false)
        else {
            eprintln!("NOT_RUN sai216_refuse: no real pair");
            return;
        };
        let good = sai216_request(vec![fx.project.clone()], &catalog, &origin, &fx.cache);
        let plan = plan_managed_update(&good).unwrap();
        assert_eq!(plan.status, "outdated");

        // Stale: the catalog changes after review (entry id
        // is not authenticated elsewhere, so only the plan
        // digest over the catalog bytes can catch it).
        let mut doc: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&catalog).unwrap()).unwrap();
        doc["entries"][0]["id"] = serde_json::json!("ffmpeg-9.0.3-tampered");
        fs::write(&catalog, serde_json::to_vec(&doc).unwrap()).unwrap();
        let err = apply_managed_update(&good, &plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_PLAN_STALE, "{err}");
        // Restore the reviewed catalog bytes.
        let Some((_b2, _c2, _o2, _d2)) = sai216_bundle(&fx.root, "cand-good", "9.0.3", None, false)
        else {
            return;
        };
        let plan = plan_managed_update(&good).unwrap();

        // Read-only grant cannot apply.
        let mut no_grant = good.clone();
        no_grant.grant = crate::jobs::MaintenanceGrant::read_only("guest");
        let err = apply_managed_update(&no_grant, &plan.plan_digest).unwrap_err();
        assert_eq!(err.code, crate::jobs::PERMISSION_DENIED, "{err}");

        // Capability loss (the SAI-216 first-check candidate).
        let Some((_b3, cat3, org3, _d3)) = sai216_bundle(
            &fx.root,
            "cand-norgb",
            "9.0.3",
            Some(Sai216Stub::NoRgb),
            false,
        ) else {
            return;
        };
        let lossy = sai216_request(vec![fx.project.clone()], &cat3, &org3, &fx.cache);
        let lossy_plan = plan_managed_update(&lossy).unwrap();
        let err = apply_managed_update(&lossy, &lossy_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_CAPABILITY_LOST, "{err}");
        assert!(err.message.contains("libx264rgb"), "{err}");

        // Downgrade: 9.0.1 < active 9.0.2.
        let Some((_b4, cat4, org4, _d4)) =
            sai216_bundle(&fx.root, "cand-old", "9.0.1", None, false)
        else {
            return;
        };
        let down = sai216_request(vec![fx.project.clone()], &cat4, &org4, &fx.cache);
        let down_plan = plan_managed_update(&down).unwrap();
        assert_eq!(down_plan.status, "downgrade_unsupported");
        let err = apply_managed_update(&down, &down_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_DOWNGRADE_UNSUPPORTED, "{err}");

        // Revoked candidate content: refused at verification.
        let Some((_b5, cat5, org5, _d5)) =
            sai216_bundle(&fx.root, "cand-revoked", "9.0.4", None, true)
        else {
            return;
        };
        let revoked = sai216_request(vec![fx.project.clone()], &cat5, &org5, &fx.cache);
        let err = plan_managed_update(&revoked).unwrap_err();
        assert_eq!(err.code, MANAGED_METADATA_REVOKED, "{err}");

        assert_eq!(
            fs::read(fx.cache.join("active.json")).unwrap(),
            active_before,
            "every refusal keeps the previous selection"
        );
        assert_eq!(
            sai216_lock_bundle_digest(&fx.project).as_deref(),
            Some(fx.bundle_digest.as_str())
        );
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-248: the managed gate's required set is the
    /// `Required`-edge union (including `libx264rgb`,
    /// which the default guide profile does not require),
    /// and the shared diff fed with it classifies a
    /// `libx264rgb` loss as required — the refusal the
    /// pre-consolidation `managed_lost_required_capabilities`
    /// produced. A first activation loses nothing.
    #[test]
    fn sai248_managed_required_union_and_shared_diff_classification() {
        let required = managed_required_capabilities();
        for capability in [
            crate::discovery::CAPABILITY_LIBX264,
            crate::discovery::CAPABILITY_LIBX264RGB,
            crate::discovery::CAPABILITY_AAC,
            crate::discovery::CAPABILITY_FFPROBE,
        ] {
            assert!(
                required.iter().any(|seen| seen == capability),
                "{capability} must be in the required union: {required:?}"
            );
        }
        assert!(
            !required
                .iter()
                .any(|seen| seen == crate::discovery::CAPABILITY_BEVY),
            "alternative-edge capabilities never refuse: {required:?}"
        );
        let mut deduped = required.clone();
        deduped.sort();
        deduped.dedup();
        assert_eq!(deduped.len(), required.len(), "union carries no duplicates");

        let inventory = |present: &[&str]| -> Vec<ManagedCapabilityInventory> {
            [
                crate::discovery::CAPABILITY_LIBX264,
                crate::discovery::CAPABILITY_LIBX264RGB,
                crate::discovery::CAPABILITY_AAC,
                crate::discovery::CAPABILITY_FFPROBE,
            ]
            .iter()
            .map(|capability| ManagedCapabilityInventory {
                capability: capability.to_string(),
                present: present.iter().any(|seen| seen == capability),
                reason: None,
            })
            .collect()
        };
        let desired = crate::provider_lifecycle::DesiredProfile {
            provider_id: "ffmpeg".to_string(),
            target: "guide.mp4".to_string(),
            required_capabilities: required,
            platform: None,
            space_budget_bytes: None,
        };
        let full = [
            crate::discovery::CAPABILITY_LIBX264,
            crate::discovery::CAPABILITY_LIBX264RGB,
            crate::discovery::CAPABILITY_AAC,
            crate::discovery::CAPABILITY_FFPROBE,
        ];
        let current = managed_inventory_observed(&inventory(&full), "current-bundle");
        let without_rgb = [
            crate::discovery::CAPABILITY_LIBX264,
            crate::discovery::CAPABILITY_AAC,
            crate::discovery::CAPABILITY_FFPROBE,
        ];
        let candidate = managed_inventory_observed(&inventory(&without_rgb), "next-bundle");
        let diff = crate::provider_lifecycle::capability_diff(Some(&current), &candidate, &desired);
        assert_eq!(
            diff.lost_required_capabilities,
            vec![crate::discovery::CAPABILITY_LIBX264RGB.to_string()]
        );
        assert!(diff.lost_optional_capabilities.is_empty());
        // First activation: no current inventory, nothing lost.
        let first = crate::provider_lifecycle::capability_diff(None, &candidate, &desired);
        assert!(first.lost_capabilities.is_empty());
        assert!(first.lost_required_capabilities.is_empty());
        assert_eq!(first.gained_capabilities.len(), without_rgb.len());
    }

    /// SAI-216 AC3: apply records a receipt, a job holding
    /// the old pair completes through it after the switch, a
    /// new job binds the new pair, and rollback restores the
    /// prior authorized lock+artifact offline — while a
    /// revoked rollback target is refused actionably.
    #[cfg(unix)]
    #[test]
    fn sai216_apply_job_interleave_and_offline_rollback() {
        use crate::jobs::{
            FAKE_BACKEND, JobGrant, JobIntention, JobStore, RenderInput, backend_by_name,
            provider_binding_of_backend, provider_bound_backend_name, verify_receipt,
        };
        let Some(fx) = sai215_fixture("sai216-apply", None) else {
            eprintln!("NOT_RUN sai216_apply: no real pair");
            return;
        };
        let installed = install_managed_provider(&sai215_request(&fx), None).unwrap();
        let old_pair = installed.pair_digest.clone();
        let profile_digest =
            crate::project::guide_profile_digest(&crate::project::guide_provider_profile());
        let make_intention = |backend: String, key: &str| JobIntention {
            project_id: "project-sai216".to_string(),
            owner: "alice".to_string(),
            idempotency_key: key.to_string(),
            base_revision: "revision-sai216-v1".to_string(),
            backend,
            input: RenderInput {
                seed: None,
                frame: 0,
                count: 12,
                fps: 24,
                end_cm: 100,
            },
            input_digest: crate::jobs::input_digest(&RenderInput {
                seed: None,
                frame: 0,
                count: 12,
                fps: 24,
                end_cm: 100,
            }),
            quota: crate::budget::Amount {
                amount_value: 100,
                unit: "frames".to_string(),
            },
            expires_on: "2026-12-31".to_string(),
        };
        let store = JobStore::open(
            fx.root.join("jobs"),
            "project-sai216",
            crate::budget::Amount {
                amount_value: 100_000,
                unit: "frames".to_string(),
            },
        )
        .unwrap();
        let grant = JobGrant::owner("alice");
        let old_backend =
            provider_bound_backend_name(FAKE_BACKEND, &old_pair, &profile_digest).unwrap();
        let old_submitted = store
            .submit(
                &make_intention(old_backend.clone(), "key-old"),
                &grant,
                "2026-12-23",
            )
            .unwrap();
        let old_job = old_submitted.view.job_id.clone();

        let Some((_b, catalog, origin, new_digest)) = sai216_bundle(
            &fx.root,
            "cand-good",
            "9.0.3",
            Some(Sai216Stub::Delegate),
            false,
        ) else {
            eprintln!("NOT_RUN sai216_apply: no real pair");
            return;
        };
        let request = sai216_request(vec![fx.project.clone()], &catalog, &origin, &fx.cache);
        let plan = plan_managed_update(&request).unwrap();
        let report = apply_managed_update(&request, &plan.plan_digest).unwrap();
        assert_eq!(report.schema, MANAGED_UPDATE_SCHEMA);
        assert_eq!(
            report.previous_bundle_digest.as_deref(),
            Some(fx.bundle_digest.as_str())
        );
        assert_ne!(report.pair_digest, old_pair);
        assert_eq!(sai216_active_digest(&fx.cache), new_digest);
        assert_eq!(
            sai216_lock_bundle_digest(&fx.project).as_deref(),
            Some(new_digest.as_str())
        );
        assert_eq!(report.plan.counters.new_world_samples, 0);
        let receipts = managed_load_history(&fx.cache).unwrap();
        assert_eq!(receipts.len(), 2, "install + update receipts");
        assert_eq!(receipts[1].kind, "update");
        assert_eq!(
            receipts[1].previous_bundle_digest.as_deref(),
            Some(fx.bundle_digest.as_str())
        );
        assert_eq!(receipts[1].pair_digest, report.pair_digest);
        assert_eq!(receipts[1].new_world_samples, 0);

        // The job submitted on the old pair completes with
        // the old pair after the switch.
        let mut backend = backend_by_name(&old_backend).unwrap();
        let ctx = OperationContext::with_default_budget();
        let mut hook = |_: crate::jobs::ExecPoint| Ok(());
        let done = store
            .execute(
                &old_job,
                &grant,
                &mut *backend,
                &ctx,
                "2026-12-23",
                &mut hook,
            )
            .unwrap();
        let old_tail = provider_binding_of_backend(&old_backend)
            .unwrap()
            .fingerprint;
        assert_eq!(
            done.receipt.provider_binding.as_deref(),
            Some(old_tail.as_str())
        );
        verify_receipt(&done.receipt, &done.handle).unwrap();

        // A new job binds the new pair.
        let new_backend =
            provider_bound_backend_name(FAKE_BACKEND, &report.pair_digest, &profile_digest)
                .unwrap();
        let new_submitted = store
            .submit(
                &make_intention(new_backend.clone(), "key-new"),
                &grant,
                "2026-12-23",
            )
            .unwrap();
        let mut backend = backend_by_name(&new_backend).unwrap();
        let done_new = store
            .execute(
                &new_submitted.view.job_id,
                &grant,
                &mut *backend,
                &ctx,
                "2026-12-23",
                &mut hook,
            )
            .unwrap();
        let new_tail = provider_binding_of_backend(&new_backend)
            .unwrap()
            .fingerprint;
        assert_eq!(
            done_new.receipt.provider_binding.as_deref(),
            Some(new_tail.as_str())
        );
        assert_ne!(old_tail, new_tail);
        verify_receipt(&done_new.receipt, &done_new.handle).unwrap();

        // Offline rollback to the prior authorized bundle.
        let rollback_request = ManagedRollbackRequest {
            projects: vec![fx.project.clone()],
            target: "guide.mp4".to_string(),
            to_bundle_digest: None,
            cache_dir: Some(fx.cache.clone()),
            grant: crate::jobs::MaintenanceGrant::owner("local-owner"),
            today: "2026-12-23".to_string(),
            crash_after: None,
        };
        let rolled = rollback_managed_update(&rollback_request).unwrap();
        assert_eq!(rolled.schema, MANAGED_ROLLBACK_SCHEMA);
        assert_eq!(rolled.to_bundle_digest, fx.bundle_digest);
        assert_eq!(rolled.requests_made, 0);
        assert_eq!(rolled.new_world_samples, 0);
        assert_eq!(sai216_active_digest(&fx.cache), fx.bundle_digest);
        assert_eq!(
            sai216_lock_bundle_digest(&fx.project).as_deref(),
            Some(fx.bundle_digest.as_str())
        );
        sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap();
        let receipts = managed_load_history(&fx.cache).unwrap();
        assert_eq!(receipts.last().unwrap().kind, "rollback");

        // Revoked rollback target: tamper the cached old
        // metadata, re-apply, then rollback must refuse.
        let old_meta = managed_version_dir(&fx.cache, &fx.bundle_digest).join("metadata.json");
        let mut doc: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&old_meta).unwrap()).unwrap();
        doc["revoked"] = serde_json::json!(true);
        fs::write(&old_meta, serde_json::to_vec(&doc).unwrap()).unwrap();
        let plan = plan_managed_update(&request).unwrap();
        apply_managed_update(&request, &plan.plan_digest).unwrap();
        let mut to_old = rollback_request.clone();
        to_old.to_bundle_digest = Some(fx.bundle_digest.clone());
        let err = rollback_managed_update(&to_old).unwrap_err();
        assert_eq!(err.code, MANAGED_METADATA_REVOKED, "{err}");
        assert!(err.message.contains("--to="), "{err}");
        assert_eq!(
            sai216_active_digest(&fx.cache),
            new_digest,
            "refusal keeps the new selection"
        );
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-216 AC4: concurrent apply refused, interruption
    /// recovers through a re-run, and a candidate whose
    /// promised RGB media check fails keeps the previous
    /// selection; the recovery check re-runs only warm-cache
    /// inventory (zero probes) and zero world samples.
    #[cfg(unix)]
    #[test]
    fn sai216_interruption_concurrent_and_media_check_recovery() {
        let Some(fx) = sai215_fixture("sai216-recover", None) else {
            eprintln!("NOT_RUN sai216_recover: no real pair");
            return;
        };
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let Some((_b, catalog, origin, new_digest)) =
            sai216_bundle(&fx.root, "cand-good", "9.0.3", None, false)
        else {
            eprintln!("NOT_RUN sai216_recover: no real pair");
            return;
        };
        let request = sai216_request(vec![fx.project.clone()], &catalog, &origin, &fx.cache);
        let plan = plan_managed_update(&request).unwrap();

        // Concurrent update: cache lock held elsewhere.
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(fx.cache.join("install.lock"))
            .unwrap();
        held.try_lock().unwrap();
        let err = apply_managed_update(&request, &plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_INSTALL_IN_PROGRESS, "{err}");
        assert_eq!(sai216_active_digest(&fx.cache), fx.bundle_digest);
        drop(held);

        // Interruption after staging: nothing switched, the
        // stage a real crash would leave is there, and the
        // same reviewed apply completes on re-run.
        let mut crashing = request.clone();
        crashing.crash_after = Some(ManagedCrashPoint::AfterStage);
        let err = apply_managed_update(&crashing, &plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_INJECTED_CRASH, "{err}");
        assert_eq!(sai216_active_digest(&fx.cache), fx.bundle_digest);
        assert!(
            fs::read_dir(&fx.cache)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".staging-"))
        );
        let applied = apply_managed_update(&request, &plan.plan_digest).unwrap();
        assert_eq!(
            applied.previous_bundle_digest.as_deref(),
            Some(fx.bundle_digest.as_str())
        );
        assert_eq!(sai216_active_digest(&fx.cache), new_digest);
        assert!(
            !fs::read_dir(&fx.cache)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".staging-"))
        );

        // Failing media check: the candidate lists
        // libx264rgb but cannot encode it.
        let Some((_b2, cat2, org2, fail_digest)) = sai216_bundle(
            &fx.root,
            "cand-failrgb",
            "9.0.4",
            Some(Sai216Stub::FailRgb),
            false,
        ) else {
            eprintln!("NOT_RUN sai216_recover: no real pair");
            return;
        };
        let failing = sai216_request(vec![fx.project.clone()], &cat2, &org2, &fx.cache);
        let fail_plan = plan_managed_update(&failing).unwrap();
        assert!(fail_plan.lost_required_capabilities.is_empty());
        let before = sai215_snapshot(&[&fx.project, &fx.cache]);
        let err = apply_managed_update(&failing, &fail_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_PROBE_FAILED, "{err}");
        assert!(err.message.contains("rgb-master"), "{err}");
        assert_eq!(sai216_active_digest(&fx.cache), new_digest);
        assert!(!managed_version_dir(&fx.cache, &fail_digest).exists());
        assert_eq!(
            sai215_snapshot(&[&fx.project, &fx.cache]),
            before,
            "failed media check publishes nothing"
        );

        // Recovery check: warm inventory only, zero samples.
        let recheck = plan_managed_outdated(&failing).unwrap();
        assert_eq!(
            recheck.counters.capability_probes_run, 0,
            "{:?}",
            recheck.counters
        );
        assert!(
            recheck.counters.capability_cache_hits >= 8,
            "{:?}",
            recheck.counters
        );
        assert_eq!(recheck.counters.new_world_samples, 0);
        assert_eq!(sai215_snapshot(&[&fx.project, &fx.cache]), before);
        let _ = fs::remove_dir_all(&fx.root);
    }

    // ---- SAI-217: managed version retirement (remove/gc) ----

    #[cfg(unix)]
    fn sai217_request(
        projects: Vec<PathBuf>,
        job_stores: Vec<PathBuf>,
        cache: &Path,
        bundle_selector: Option<String>,
    ) -> ManagedRetireRequest {
        ManagedRetireRequest {
            projects,
            job_stores,
            bundle_selector,
            version_selector: None,
            cache_dir: Some(cache.to_path_buf()),
            grant: crate::jobs::MaintenanceGrant::owner("local-owner"),
            today: "2026-12-23".to_string(),
        }
    }

    #[cfg(unix)]
    fn sai217_entry<'a>(
        plan: &'a ManagedRetirePlan,
        bundle_digest: &str,
    ) -> &'a ManagedVersionEntry {
        plan.versions
            .iter()
            .find(|entry| entry.bundle_digest == bundle_digest)
            .unwrap_or_else(|| panic!("plan lists bundle {bundle_digest}"))
    }

    #[cfg(unix)]
    fn sai217_install_for(
        fx: &Sai215Fixture,
        project: &Path,
        catalog: &Path,
        origin: &str,
    ) -> ManagedInstallReport {
        install_managed_provider(
            &ManagedInstallRequest {
                project_dir: project.to_path_buf(),
                target: "guide.mp4".to_string(),
                source: Some(origin.to_string()),
                catalog_path: catalog.to_path_buf(),
                cache_dir: Some(fx.cache.clone()),
                grant: crate::jobs::MaintenanceGrant::owner("local-owner"),
                today: "2026-12-23".to_string(),
                space_budget_bytes: None,
                crash_after: None,
            },
            None,
        )
        .unwrap()
    }

    /// SAI-217 first check + AC1/AC3: one version shared by
    /// two registered projects, a live job bound to it, and
    /// removal requested with a third unreachable project.
    /// The plan retains the shared version for pin, lease
    /// and unreachable-reference reasons (and the new active
    /// for the active selection) and writes nothing. After
    /// the job completes, both projects re-lock onto newer
    /// bundles and the active moves past the rollback
    /// target, the old version becomes the only removable
    /// one; a job acquired after review makes the plan
    /// stale, cancelling it restores the reviewed digest,
    /// and apply removes only that version (actual bytes =
    /// expected), repeats safely as `already_removed`, and
    /// leaves a surviving guide on the current provider —
    /// after which the previously pinned project restores
    /// the removed version from its approved bundle.
    #[cfg(unix)]
    #[test]
    fn sai217_shared_version_unreachable_lease_then_remove_and_restore() {
        use crate::jobs::{
            FAKE_BACKEND, JobGrant, JobIntention, JobStore, RenderInput, backend_by_name,
            provider_bound_backend_name,
        };
        let Some(fx) = sai215_fixture("sai217-first", None) else {
            eprintln!("NOT_RUN sai217_first: no real ffmpeg/ffprobe on PATH");
            return;
        };
        let project2 = fx.root.join("project2");
        fs::create_dir_all(&project2).unwrap();
        let a_digest = fx.bundle_digest.clone();
        let installed_a = install_managed_provider(&sai215_request(&fx), None).unwrap();
        let pair_a = installed_a.pair_digest.clone();
        // Share A across the second registered project.
        let mut request_p2 = sai215_request(&fx);
        request_p2.project_dir = project2.clone();
        install_managed_provider(&request_p2, None).unwrap();
        assert_eq!(
            sai216_lock_bundle_digest(&fx.project).as_deref(),
            Some(a_digest.as_str())
        );
        assert_eq!(
            sai216_lock_bundle_digest(&project2).as_deref(),
            Some(a_digest.as_str())
        );

        // A live job bound to A's pair (accepted lease).
        let profile_digest =
            crate::project::guide_profile_digest(&crate::project::guide_provider_profile());
        let make_intention = |backend: String, key: &str, revision: &str| JobIntention {
            project_id: "project-sai217".to_string(),
            owner: "alice".to_string(),
            idempotency_key: key.to_string(),
            base_revision: revision.to_string(),
            backend,
            input: RenderInput {
                seed: None,
                frame: 0,
                count: 12,
                fps: 24,
                end_cm: 100,
            },
            input_digest: crate::jobs::input_digest(&RenderInput {
                seed: None,
                frame: 0,
                count: 12,
                fps: 24,
                end_cm: 100,
            }),
            quota: crate::budget::Amount {
                amount_value: 100,
                unit: "frames".to_string(),
            },
            expires_on: "2026-12-31".to_string(),
        };
        let store_dir = fx.root.join("jobs217");
        let store = JobStore::open(
            &store_dir,
            "project-sai217",
            crate::budget::Amount {
                amount_value: 100_000,
                unit: "frames".to_string(),
            },
        )
        .unwrap();
        let grant = JobGrant::owner("alice");
        let backend_a =
            provider_bound_backend_name(FAKE_BACKEND, &pair_a, &profile_digest).unwrap();
        let submitted_a = store
            .submit(
                &make_intention(backend_a.clone(), "key-a", "revision-sai217-v1"),
                &grant,
                "2026-12-23",
            )
            .unwrap();
        let job_a = submitted_a.view.job_id.clone();

        // Update only the first project to B: P2 still pins A
        // and A is now the rollback target.
        let Some((_bb, b_catalog, b_origin, b_digest)) = sai216_bundle(
            &fx.root,
            "cand-b",
            "9.0.3",
            Some(Sai216Stub::Delegate),
            false,
        ) else {
            eprintln!("NOT_RUN sai217_first: no real pair");
            return;
        };
        let update_b = sai216_request(vec![fx.project.clone()], &b_catalog, &b_origin, &fx.cache);
        let plan_b = plan_managed_update(&update_b).unwrap();
        apply_managed_update(&update_b, &plan_b.plan_digest).unwrap();
        assert_eq!(sai216_active_digest(&fx.cache), b_digest);

        // First-check plan: shared A retained (pin + lease +
        // rollback + unreachable), B retained (active).
        let missing = fx.root.join("missing-project");
        let first_request = sai217_request(
            vec![fx.project.clone(), project2.clone(), missing],
            vec![store_dir.clone()],
            &fx.cache,
            None,
        );
        let before = sai215_snapshot(&[&fx.project, &project2, &fx.cache, &store_dir]);
        let first_plan = plan_managed_gc(&first_request).unwrap();
        assert_eq!(first_plan.schema, MANAGED_GC_PLAN_SCHEMA);
        assert_eq!(first_plan.provider, "ffmpeg");
        assert_eq!(first_plan.versions.len(), 2);
        assert_eq!(first_plan.unreachable_projects.len(), 1);
        assert_eq!(first_plan.expected_recoverable_bytes, 0);
        let entry_a = sai217_entry(&first_plan, &a_digest);
        assert_eq!(entry_a.status, "retained");
        for reason in [
            "project_pin",
            "job_lease_active",
            "rollback_target",
            "unreachable_reference",
        ] {
            assert!(
                entry_a.reasons.contains(&reason.to_string()),
                "{reason} in {:?}",
                entry_a.reasons
            );
        }
        assert_eq!(entry_a.project_labels.len(), 1);
        assert_eq!(entry_a.job_refs.len(), 1);
        assert_eq!(entry_a.job_refs[0].job_id, job_a);
        assert_eq!(entry_a.job_refs[0].state, "accepted");
        assert!(!entry_a.job_refs[0].stale);
        assert!(
            entry_a.affected_operations.contains(&"guide".to_string()),
            "{:?}",
            entry_a.affected_operations
        );
        let entry_b = sai217_entry(&first_plan, &b_digest);
        assert_eq!(entry_b.status, "retained");
        assert!(entry_b.reasons.contains(&"active_selection".to_string()));
        assert_eq!(first_plan.counters.leases_found, 1);
        assert_eq!(first_plan.counters.requests_made, 0);
        assert_eq!(first_plan.counters.new_world_samples, 0);
        assert_eq!(
            sai215_snapshot(&[&fx.project, &project2, &fx.cache, &store_dir]),
            before,
            "dry-run plan writes nothing"
        );

        // Release the lease: the bound job completes.
        let mut backend = backend_by_name(&backend_a).unwrap();
        let ctx = OperationContext::with_default_budget();
        let mut hook = |_: crate::jobs::ExecPoint| Ok(());
        store
            .execute(&job_a, &grant, &mut *backend, &ctx, "2026-12-23", &mut hook)
            .unwrap();
        // Release the P2 pin: install B into P2.
        sai217_install_for(&fx, &project2, &b_catalog, &b_origin);
        assert_eq!(
            sai216_lock_bundle_digest(&project2).as_deref(),
            Some(b_digest.as_str())
        );
        // Move the active past B (update to C): B becomes the
        // rollback target and A loses that protection too.
        let Some((_bc, c_catalog, c_origin, c_digest)) = sai216_bundle(
            &fx.root,
            "cand-c",
            "9.0.4",
            Some(Sai216Stub::Delegate),
            false,
        ) else {
            eprintln!("NOT_RUN sai217_first: no real pair");
            return;
        };
        let update_c = sai216_request(
            vec![fx.project.clone(), project2.clone()],
            &c_catalog,
            &c_origin,
            &fx.cache,
        );
        let plan_c = plan_managed_update(&update_c).unwrap();
        apply_managed_update(&update_c, &plan_c.plan_digest).unwrap();
        assert_eq!(sai216_active_digest(&fx.cache), c_digest);

        // A is now the only removable version.
        let gc_request = sai217_request(
            vec![fx.project.clone(), project2.clone()],
            vec![store_dir.clone()],
            &fx.cache,
            None,
        );
        let gc_plan = plan_managed_gc(&gc_request).unwrap();
        let removable_a = sai217_entry(&gc_plan, &a_digest);
        assert_eq!(removable_a.status, "removable");
        assert_eq!(removable_a.reasons, vec!["unused".to_string()]);
        assert!(removable_a.size_bytes > 0);
        assert_eq!(gc_plan.expected_recoverable_bytes, removable_a.size_bytes);
        assert_eq!(gc_plan.removable_count, 1);
        assert_eq!(gc_plan.retained_count, 2);
        assert!(
            sai217_entry(&gc_plan, &b_digest)
                .reasons
                .contains(&"rollback_target".to_string())
        );
        assert!(
            sai217_entry(&gc_plan, &c_digest)
                .reasons
                .contains(&"active_selection".to_string())
        );
        assert_eq!(
            gc_plan.rollback_bundle_digest.as_deref(),
            Some(b_digest.as_str())
        );

        // The remove-one plan digest binds the selector, so
        // it differs from the gc digest over the same cache.
        let remove_request = sai217_request(
            vec![fx.project.clone(), project2.clone()],
            vec![store_dir.clone()],
            &fx.cache,
            Some(a_digest.clone()),
        );
        let remove_plan = plan_managed_remove(&remove_request).unwrap();
        assert_ne!(remove_plan.plan_digest, gc_plan.plan_digest);
        // Concurrent acquisition: a new job bound to A after
        // review makes the reviewed plan stale.
        let late = store
            .submit(
                &make_intention(backend_a.clone(), "key-a-late", "revision-sai217-v2"),
                &grant,
                "2026-12-23",
            )
            .unwrap();
        let late_job = late.view.job_id.clone();
        let err = apply_managed_remove(&remove_request, &remove_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_PLAN_STALE, "{err}");
        assert!(managed_version_dir(&fx.cache, &a_digest).exists());
        // Cancelling the late job releases the lease and the
        // reviewed digest is exactly the current one again.
        store
            .cancel(&late_job, &grant, "2026-12-23", "superseded")
            .unwrap();
        let replanned = plan_managed_remove(&remove_request).unwrap();
        assert_eq!(replanned.plan_digest, remove_plan.plan_digest);
        assert_eq!(replanned.counters.leases_found, 0);

        // Apply: only A removed, actual bytes = expected.
        let report = apply_managed_remove(&remove_request, &remove_plan.plan_digest).unwrap();
        assert_eq!(report.schema, MANAGED_REMOVE_SCHEMA);
        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].bundle_digest, a_digest);
        assert_eq!(report.removed[0].version.as_deref(), Some("9.0.2"));
        assert_eq!(
            report.removed[0].size_bytes,
            gc_plan.expected_recoverable_bytes
        );
        assert_eq!(report.bytes_reclaimed, gc_plan.expected_recoverable_bytes);
        assert_eq!(
            report.expected_recoverable_bytes,
            gc_plan.expected_recoverable_bytes
        );
        assert!(report.already_removed.is_empty());
        assert!(report.active_preserved);
        assert_eq!(
            report.active_bundle_digest.as_deref(),
            Some(c_digest.as_str())
        );
        assert!(!managed_version_dir(&fx.cache, &a_digest).exists());
        assert!(managed_version_dir(&fx.cache, &b_digest).exists());
        assert!(managed_version_dir(&fx.cache, &c_digest).exists());
        let receipts = managed_load_history(&fx.cache).unwrap();
        assert_eq!(receipts.last().unwrap().kind, "remove");
        assert_eq!(receipts.last().unwrap().bundle_digest, a_digest);

        // Safe repeat: already_removed, zero bytes, no error.
        let repeated = apply_managed_remove(&remove_request, &remove_plan.plan_digest).unwrap();
        assert_eq!(repeated.already_removed, vec![a_digest.clone()]);
        assert!(repeated.removed.is_empty());
        assert_eq!(repeated.bytes_reclaimed, 0);
        assert!(repeated.active_preserved);
        // A fresh gc dry-run now has nothing removable.
        let after_gc = plan_managed_gc(&gc_request).unwrap();
        assert_eq!(after_gc.removable_count, 0);
        assert_eq!(after_gc.expected_recoverable_bytes, 0);

        // Surviving guide on the current (C) provider.
        let sync = sync_managed_locked(&fx.project, "guide.mp4", Some(&fx.cache)).unwrap();
        assert_eq!(sync.status, "locked_ok");
        let c_dir = managed_version_dir(&fx.cache, &c_digest);
        let dest = fx.project.join("guide.mp4");
        let guide_report = run_with_program_ctx(
            fx.project.join("scene.json").to_str().unwrap(),
            dest.to_str().unwrap(),
            None,
            &c_dir.join("ffmpeg"),
            &OperationContext::unlimited(),
        )
        .unwrap();
        assert_eq!(guide_report.provider_resolution.origin, "managed");
        let probe = Command::new(c_dir.join("ffprobe"))
            .args([
                "-v",
                "error",
                "-count_frames",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=nb_read_frames",
                "-of",
                "json",
            ])
            .arg(&dest)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let doc: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(doc["streams"][0]["nb_read_frames"], "120");

        // The previously pinned project restores the removed
        // version from its approved bundle.
        sai217_install_for(&fx, &project2, &fx.catalog, &fx.origin);
        assert_eq!(
            sai216_lock_bundle_digest(&project2).as_deref(),
            Some(a_digest.as_str())
        );
        assert!(
            managed_version_dir(&fx.cache, &a_digest)
                .join("ffmpeg")
                .exists()
        );
        let sync2 = sync_managed_locked(&project2, "guide.mp4", Some(&fx.cache)).unwrap();
        assert_eq!(sync2.status, "locked_ok");
        let resolved = resolve_managed_cache(&project2, "guide.mp4", Some(&fx.cache))
            .unwrap()
            .expect("restored version resolves");
        assert_eq!(
            resolved.provider.path(),
            managed_version_dir(&fx.cache, &a_digest)
                .join("ffmpeg")
                .as_path()
        );
        let _ = fs::remove_dir_all(&fx.root);
    }

    /// SAI-217 AC2 negative controls: removing the active
    /// version, a read-only grant and a wrong plan digest
    /// are refused; unknown, substituted and symlinked
    /// cache entries are retained and never deleted (the
    /// symlink target outside the root is untouched); a
    /// concurrent cache-lock holder refuses gc apply; and
    /// gc then removes only the one unused version.
    #[cfg(unix)]
    #[test]
    fn sai217_refusals_unknown_substituted_and_concurrent_gc() {
        let Some(fx) = sai215_fixture("sai217-refuse", None) else {
            eprintln!("NOT_RUN sai217_refuse: no real ffmpeg/ffprobe on PATH");
            return;
        };
        let a_digest = fx.bundle_digest.clone();
        install_managed_provider(&sai215_request(&fx), None).unwrap();
        let only_a = sai217_request(
            vec![fx.project.clone()],
            Vec::new(),
            &fx.cache,
            Some(a_digest.clone()),
        );
        let active_plan = plan_managed_remove(&only_a).unwrap();
        assert_eq!(active_plan.schema, MANAGED_REMOVE_PLAN_SCHEMA);
        let entry_a = sai217_entry(&active_plan, &a_digest);
        assert_eq!(entry_a.status, "retained");
        assert!(entry_a.reasons.contains(&"active_selection".to_string()));

        let err = apply_managed_remove(&only_a, &active_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_VERSION_RETAINED, "{err}");
        let mut no_grant = only_a.clone();
        no_grant.grant = crate::jobs::MaintenanceGrant::read_only("guest");
        let err = apply_managed_remove(&no_grant, &active_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, crate::jobs::PERMISSION_DENIED, "{err}");
        let err = apply_managed_remove(&only_a, &"0".repeat(64)).unwrap_err();
        assert_eq!(err.code, MANAGED_PLAN_STALE, "{err}");
        assert!(managed_version_dir(&fx.cache, &a_digest).exists());

        // Unknown, substituted and escaping cache entries.
        let versions = fx.cache.join("versions");
        let unknown_dir = versions.join("not-a-bundle");
        fs::create_dir_all(&unknown_dir).unwrap();
        fs::write(unknown_dir.join("keep.txt"), b"keep").unwrap();
        let fake_digest = "d".repeat(64);
        let fake_dir = managed_version_dir(&fx.cache, &fake_digest);
        fs::create_dir_all(&fake_dir).unwrap();
        for name in ["ffmpeg", "ffprobe", "metadata.json"] {
            fs::copy(
                managed_version_dir(&fx.cache, &a_digest).join(name),
                fake_dir.join(name),
            )
            .unwrap();
        }
        let mut tampered = fs::read(fake_dir.join("ffmpeg")).unwrap();
        tampered.push(0xFF);
        fs::write(fake_dir.join("ffmpeg"), tampered).unwrap();
        let outside = fx.root.join("outside.txt");
        fs::write(&outside, b"outside").unwrap();
        let link_digest = "e".repeat(64);
        std::os::unix::fs::symlink(&outside, managed_version_dir(&fx.cache, &link_digest)).unwrap();

        let gc_request = sai217_request(vec![fx.project.clone()], Vec::new(), &fx.cache, None);
        let dirty_plan = plan_managed_gc(&gc_request).unwrap();
        assert_eq!(dirty_plan.expected_recoverable_bytes, 0);
        let unknown = sai217_entry(&dirty_plan, "not-a-bundle");
        assert_eq!(unknown.status, "retained");
        assert!(unknown.reasons.contains(&"unknown_ownership".to_string()));
        let fake = sai217_entry(&dirty_plan, &fake_digest);
        assert_eq!(fake.status, "retained");
        assert!(fake.reasons.contains(&"unverified_contents".to_string()));
        let link = sai217_entry(&dirty_plan, &link_digest);
        assert_eq!(link.status, "retained");
        assert!(link.reasons.contains(&"path_outside_root".to_string()));

        // Move the active to C (via B) so A becomes unused;
        // the dirty entries stay retained throughout.
        for (name, version) in [("cand-b", "9.0.3"), ("cand-c", "9.0.4")] {
            let Some((_b, catalog, origin, _d)) =
                sai216_bundle(&fx.root, name, version, Some(Sai216Stub::Delegate), false)
            else {
                eprintln!("NOT_RUN sai217_refuse: no real pair");
                return;
            };
            let update = sai216_request(vec![fx.project.clone()], &catalog, &origin, &fx.cache);
            let update_plan = plan_managed_update(&update).unwrap();
            apply_managed_update(&update, &update_plan.plan_digest).unwrap();
        }
        let gc_plan = plan_managed_gc(&gc_request).unwrap();
        let removable_a = sai217_entry(&gc_plan, &a_digest);
        assert_eq!(removable_a.status, "removable", "{:?}", removable_a.reasons);
        assert_eq!(gc_plan.removable_count, 1);
        assert_eq!(gc_plan.expected_recoverable_bytes, removable_a.size_bytes);

        // Concurrent maintenance holder refuses the apply.
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(fx.cache.join("install.lock"))
            .unwrap();
        held.try_lock().unwrap();
        let err = apply_managed_gc(&gc_request, &gc_plan.plan_digest).unwrap_err();
        assert_eq!(err.code, MANAGED_INSTALL_IN_PROGRESS, "{err}");
        drop(held);
        assert!(managed_version_dir(&fx.cache, &a_digest).exists());

        // Gc removes only A; everything else survives intact.
        let report = apply_managed_gc(&gc_request, &gc_plan.plan_digest).unwrap();
        assert_eq!(report.schema, MANAGED_GC_SCHEMA);
        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].bundle_digest, a_digest);
        assert_eq!(report.bytes_reclaimed, gc_plan.expected_recoverable_bytes);
        assert!(report.active_preserved);
        assert!(!managed_version_dir(&fx.cache, &a_digest).exists());
        assert!(unknown_dir.join("keep.txt").exists());
        assert!(fake_dir.join("ffmpeg").exists());
        assert!(managed_version_dir(&fx.cache, &link_digest).is_symlink());
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        let _ = fs::remove_dir_all(&fx.root);
    }
}
