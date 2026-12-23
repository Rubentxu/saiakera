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
    FFPROBE_PROGRAM, GUIDE_ENCODER, ResolvedProvider, VERIFIER_UNAVAILABLE, probe_provider_facts_at,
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
use serde::Serialize;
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
            return Err(GuideError::new(
                ENCODER_UNAVAILABLE,
                format!("[{}] {}", e.code, e.message),
            ));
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
}
