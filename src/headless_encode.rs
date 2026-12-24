//! Bounded headless encode job binding (SAI-178): the portable
//! half of "encode a bounded headless Bevy shot from a single
//! live session".
//!
//! This module owns everything that must hold before, around
//! and after a device session, and nothing that needs a
//! device: the typed [`EncodeProfile`] (range, pixel format,
//! dimensions, frame clock, encoder), its digest and the job
//! backend name derived from it, hardware-device assessment
//! (a software rasterizer is refused, never silently used),
//! encoder discovery over the external `ffmpeg` executable,
//! bounded async-readback slots (count and bytes), padded-row
//! stripping, even-dimension validation for 4:2:0, in-order
//! reassembly of out-of-order completions, observed counters
//! and the bounded [`EncodeReport`] result.
//!
//! The device half lives in the optional Bevy adapter
//! (`spike/src/encode.rs`, SAI-072 lineage): one application
//! and device initialization renders every frame of one live
//! session, readbacks land in the bounded slots declared
//! here, frames feed the discovered encoder, and the whole
//! movie returns as the bytes of one [`crate::jobs`] job
//! execution. Publication, cancellation fencing, quota and
//! retry-after-cancel are therefore the existing job
//! contracts, reused rather than replaced: a changed profile
//! under a reused idempotency key conflicts at submit time
//! (before any render), because the profile digest is bound
//! into the backend name and hence into the job identity.
//!
//! Trust boundary, stated once: a CPU-only run of this module
//! proves the binding logic only. It never certifies GPU
//! output. Certification requires the adapter evidence row
//! naming a hardware device (see [`assess_hardware_device`]);
//! without a device the adapter reports `device_absent` and
//! issues no movie. There is no MCP tool for this surface
//! (encoding is a long-running write, and the MCP surface is
//! read-only): the typed local entry points here and in the
//! adapter are the whole interface, and [`EncodeReport`]
//! carries the schema a future transport would serialize.
use crate::budget::Amount;
use crate::jobs::{JobError, JobInput, JobIntention, job_input_digest};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Identifier of the bounded encode-report schema.
pub const ENCODE_REPORT_SCHEMA: &str = "saiakera.headless-encode-report.v1";
/// Prefix of the backend name every encode profile binds into
/// the job identity (followed by 16 hex of the profile digest).
pub const ENCODE_BACKEND_PREFIX: &str = "bevy-encode-v1-";

/// The encode profile is not usable.
pub const INVALID_PROFILE: &str = "invalid_encode_profile";
/// The discovered device is a software rasterizer: refused,
/// never used as a silent fallback.
pub const SOFTWARE_FALLBACK_REJECTED: &str = "software_fallback_rejected";
/// The declared encoder is not available in the discovered
/// external `ffmpeg` (or ffmpeg itself is absent).
pub const ENCODER_UNAVAILABLE: &str = "encoder_unavailable";
/// Encoding or decoding through the external encoder failed.
pub const ENCODER_FAILED: &str = "encoder_failed";
/// All bounded readback slots are resident.
pub const READBACK_SLOTS_FULL: &str = "readback_slots_full";
/// The readback byte bound would be exceeded.
pub const READBACK_BYTES_EXCEEDED: &str = "readback_bytes_exceeded";
/// A frame sequence was completed twice.
pub const DUPLICATE_FRAME: &str = "duplicate_frame";
/// A frame sequence never completed (a gap remains).
pub const FRAME_GAP: &str = "frame_gap";
/// The padded readback buffer does not match the geometry.
pub const PADDED_BUFFER_MISMATCH: &str = "padded_buffer_mismatch";
/// A bounded decode stream exceeded its total deadline; the
/// decoder child was killed and cleaned up.
pub const DECODE_DEADLINE_EXCEEDED: &str = "decode_deadline_exceeded";
/// A decode stream ended mid-frame or the decoder died before
/// a clean end of stream (a physically truncated movie).
pub const TRUNCATED_STREAM: &str = "truncated_stream";
/// A decode stream produced a frame beyond the declared bound;
/// it was rejected as soon as it arrived, without draining or
/// collecting the rest of the movie.
pub const EXTRA_OUTPUT: &str = "extra_output";
/// Fixed capacity of the read pipe buffer a bounded decode
/// stream carries beside its single in-flight frame buffer.
/// The resident bound of a stream is therefore
/// `width*height*4 + STREAM_READER_CAPACITY` bytes at any
/// duration: the bound is declared here, not measured after
/// the fact from an unbounded collection.
pub const STREAM_READER_CAPACITY: usize = 64 * 1024;

/// Encode error with stable code, message and path of the
/// failing datum, in the shape of the library's other errors.
#[derive(Clone, Debug)]
pub struct EncodeError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `profile.width`.
    pub path: Option<String>,
}
impl EncodeError {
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
impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for EncodeError {}
impl Serialize for EncodeError {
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
impl From<EncodeError> for JobError {
    /// Encode failures cross into the job ledger with their
    /// code unchanged, so a failed encode is terminal with the
    /// encode code recorded — never a silent retry elsewhere.
    fn from(err: EncodeError) -> Self {
        JobError {
            code: err.code,
            message: err.message,
            path: err.path,
        }
    }
}

/// Color range declared for the encoded output. `limited` is
/// the conventional TV range of 4:2:0 delivery;
/// `full` (PC range) is declared explicitly, never assumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ColorRange {
    /// Studio-swing limited range.
    Limited,
    /// Full PC range.
    Full,
}
impl ColorRange {
    /// Stable published name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Limited => "limited",
            Self::Full => "full",
        }
    }
}

/// Pixel format fed to the encoder and produced by it.
/// `yuv420p` requires even dimensions (4:2:0 chroma subsampling
/// halves both axes); `rgba8` admits any width, including odd
/// widths whose padded readback rows are stripped before use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    /// Tight RGBA8 frames (any dimensions).
    Rgba8,
    /// YUV 4:2:0 planar (even dimensions only).
    Yuv420p,
}
impl PixelFormat {
    /// Stable published name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rgba8 => "rgba8",
            Self::Yuv420p => "yuv420p",
        }
    }
    /// Whether the format subsamples chroma on both axes.
    pub fn requires_even_dimensions(self) -> bool {
        matches!(self, Self::Yuv420p)
    }
}

/// The typed encode profile one live session renders to one
/// movie: dimensions, frame clock, range, pixel format,
/// encoder name and quality. Every field is bound into the
/// profile digest, and the digest into the job identity (see
/// [`EncodeProfile::backend_name`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncodeProfile {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Declared frame rate.
    pub fps: u16,
    /// Frames in the bounded session.
    pub frames: u32,
    /// Declared color range.
    pub range: ColorRange,
    /// Declared pixel format.
    pub pixel_format: PixelFormat,
    /// Encoder name as discovered in the external ffmpeg
    /// (for example `libx264`); never a linked dependency.
    pub encoder: String,
    /// Encoder quality (x264-style CRF, 0..=51).
    pub crf: u8,
}
impl EncodeProfile {
    /// The SAI-178 acceptance profile: 576x324 (the adapter's
    /// established frame), 24 frames at 24 fps, limited-range
    /// YUV 4:2:0 through libx264 at CRF 20. Both dimensions
    /// are even, as 4:2:0 requires.
    pub fn h264_broadcast_24() -> Self {
        Self {
            width: 576,
            height: 324,
            fps: 24,
            frames: 24,
            range: ColorRange::Limited,
            pixel_format: PixelFormat::Yuv420p,
            encoder: "libx264".to_string(),
            crf: 20,
        }
    }
    /// Validates dimensions, clock, encoder name and the
    /// 4:2:0 even-dimension rule, in a fixed order.
    pub fn validate(&self) -> Result<(), EncodeError> {
        if self.width == 0 || self.width > 8192 {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                format!("width {} is outside 1..=8192", self.width),
                "profile.width",
            ));
        }
        if self.height == 0 || self.height > 8192 {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                format!("height {} is outside 1..=8192", self.height),
                "profile.height",
            ));
        }
        if self.pixel_format.requires_even_dimensions()
            && (!self.width.is_multiple_of(2) || !self.height.is_multiple_of(2))
        {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                format!(
                    "pixel format {} requires even dimensions, got {}x{}",
                    self.pixel_format.name(),
                    self.width,
                    self.height
                ),
                "profile.pixel_format",
            ));
        }
        if self.fps == 0 {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                "fps cannot be zero",
                "profile.fps",
            ));
        }
        if self.frames == 0 || self.frames > 3600 {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                format!("frames {} is outside 1..=3600", self.frames),
                "profile.frames",
            ));
        }
        if self.encoder.is_empty()
            || self.encoder.len() > 64
            || self
                .encoder
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                format!("encoder `{}` is not a usable encoder name", self.encoder),
                "profile.encoder",
            ));
        }
        if self.crf > 51 {
            return Err(EncodeError::at(
                INVALID_PROFILE,
                format!("crf {} is outside 0..=51", self.crf),
                "profile.crf",
            ));
        }
        Ok(())
    }
    /// Blake3 (lowercase hex) of the canonical profile JSON:
    /// range, pixel format, encoder, dimensions, clock and
    /// quality all enter the digest, so any profile change
    /// rotates it.
    pub fn digest(&self) -> String {
        let canonical = serde_json::json!({
            "width": self.width,
            "height": self.height,
            "fps": self.fps,
            "frames": self.frames,
            "range": self.range.name(),
            "pixel_format": self.pixel_format.name(),
            "encoder": self.encoder,
            "crf": self.crf,
        });
        blake3::hash(canonical.to_string().as_bytes())
            .to_hex()
            .to_string()
    }
    /// Backend name bound into the job intention: the profile
    /// digest prefix makes range, profile and encoder part of
    /// the existing job identity, so a changed profile under
    /// a reused idempotency key is an `idempotency_conflict`
    /// at submit, before any render.
    pub fn backend_name(&self) -> String {
        format!("{ENCODE_BACKEND_PREFIX}{}", &self.digest()[..16])
    }
    /// Tight RGBA bytes of one frame at this profile's size.
    pub fn frame_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// Builds the job intention binding `profile`: the backend
/// name carries the profile digest, so range, profile and
/// encoder are covered by the existing job identity
/// (`job_id_for` hashes the backend among the bound fields)
/// and a changed profile under a reused idempotency key
/// conflicts at submit — before any render. The render input
/// must declare the same clock the profile declares
/// (`count == frames`, `fps` equal); the adapter backend
/// refuses a mismatch at render time.
#[allow(clippy::too_many_arguments)]
pub fn encode_intention(
    project_id: impl Into<String>,
    owner: impl Into<String>,
    idempotency_key: impl Into<String>,
    base_revision: impl Into<String>,
    profile: &EncodeProfile,
    input: JobInput,
    quota: Amount,
    expires_on: impl Into<String>,
) -> JobIntention {
    JobIntention {
        project_id: project_id.into(),
        owner: owner.into(),
        idempotency_key: idempotency_key.into(),
        base_revision: base_revision.into(),
        backend: profile.backend_name(),
        input,
        input_digest: job_input_digest(&input),
        quota,
        expires_on: expires_on.into(),
    }
}

/// Device facts discovered from the live adapter (plain
/// strings, so no renderer type crosses this seam).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceInfo {
    /// Adapter name reported by the device layer.
    pub name: String,
    /// Device type string (`DiscreteGpu`, `IntegratedGpu`,
    /// `VirtualGpu`, `Cpu`, …).
    pub device_type: String,
    /// Driver name reported by the device layer.
    pub driver: String,
}
impl DeviceInfo {
    /// Whether these facts describe a software rasterizer:
    /// a CPU device type, or a known software adapter name.
    pub fn is_software(&self) -> bool {
        let name = self.name.to_ascii_lowercase();
        self.device_type.eq_ignore_ascii_case("Cpu")
            || name.contains("llvmpipe")
            || name.contains("software")
    }
}

/// Refuses a software device explicitly. The adapter calls
/// this on the live adapter facts before rendering a single
/// frame: a `Cpu`/llvmpipe device is an error the caller
/// sees, never a silent fallback behind a GPU claim.
pub fn assess_hardware_device(device: &DeviceInfo) -> Result<(), EncodeError> {
    if device.is_software() {
        return Err(EncodeError::plain(
            SOFTWARE_FALLBACK_REJECTED,
            format!(
                "device `{}` (type {}) is a software rasterizer; refusing to certify GPU output on it",
                device.name, device.device_type
            ),
        ));
    }
    if device.name.is_empty() || device.device_type.is_empty() {
        return Err(EncodeError::plain(
            SOFTWARE_FALLBACK_REJECTED,
            "the device facts are empty; no hardware device was discovered",
        ));
    }
    Ok(())
}

/// Encoder the guide movie promises (SAI-211): the exact
/// encoder name the guide path requires from the external
/// ffmpeg. A listing that only mentions this name in a
/// description, or as part of a longer name, is not this
/// encoder.
pub const GUIDE_ENCODER: &str = "libx264";
/// Lossless RGB master encoder (SAI-212): the exact name a
/// `rgb-master` guide request needs; `libx264` never counts
/// for it and it never counts for the ordinary guide.
pub const RGB_ENCODER: &str = "libx264rgb";
/// Native AAC audio encoder (SAI-212): the exact name the
/// narration mux (`-c:a aac`) needs; a silent guide never
/// needs it.
pub const AUDIO_ENCODER: &str = "aac";
/// Trusted ffmpeg program name (SAI-211): the only encoder
/// provider name a probe may resolve and launch.
pub const FFMPEG_PROGRAM: &str = "ffmpeg";
/// Trusted ffprobe program name (SAI-211): the independent
/// verifier provider name a probe may resolve and launch.
pub const FFPROBE_PROGRAM: &str = "ffprobe";
/// Stable probe rejection reasons (SAI-211). A rejection
/// always names exactly one of these so an operator (and
/// `doctor`) can tell a failed process from a lying listing.
pub const PROVIDER_NOT_FOUND: &str = "provider_not_found";
/// The requested executable name is not an allowed provider.
pub const PROVIDER_NOT_ALLOWED: &str = "provider_not_allowed";
/// The provider could not be run for an OS reason.
pub const PROVIDER_UNUSABLE: &str = "provider_unusable";
/// The provider exited non-zero; its printed output, however
/// plausible, is not trusted.
pub const PROVIDER_EXIT_FAILED: &str = "provider_exit_failed";
/// The provider's first line is not its own version line.
pub const PROVIDER_IDENTITY_MISMATCH: &str = "provider_identity_mismatch";
/// The provider produced no usable output at all.
pub const PROVIDER_OUTPUT_MISSING: &str = "provider_output_missing";
/// The provider output is not parseable as claimed.
pub const PROVIDER_OUTPUT_MALFORMED: &str = "provider_output_malformed";
/// The provider output ended mid-line without completing.
pub const PROVIDER_OUTPUT_TRUNCATED: &str = "provider_output_truncated";
/// The provider produced more output than the probe bound.
pub const PROVIDER_OUTPUT_EXCESSIVE: &str = "provider_output_excessive";
/// The provider exceeded the probe deadline and was killed.
pub const PROVIDER_TIMEOUT: &str = "provider_timeout";
/// The trusted executable changed after it was resolved.
pub const PROVIDER_REPLACED: &str = "provider_replaced";
/// The exact encoder name is absent from the listing.
pub const ENCODER_NOT_LISTED: &str = "encoder_not_listed";
/// The encoder listing has no parseable encoder lines.
pub const ENCODER_LISTING_MALFORMED: &str = "encoder_listing_malformed";
/// Encoding with the verified provider failed.
pub const PROVIDER_ENCODE_FAILED: &str = "encoder_failed";
/// The encoded synthetic guide did not inspect as promised.
pub const VERIFICATION_FAILED: &str = "verification_failed";
/// No independent verifier (ffprobe) was available.
pub const VERIFIER_UNAVAILABLE: &str = "verifier_unavailable";
/// Maximum bytes taken from each probe output stream: past
/// this bound the output is excessive and rejected whole.
pub const PROBE_MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Deadline of one bounded probe run, killed and reaped on
/// expiry.
pub const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Deadline of the synthetic verification encode.
pub const SYNTHETIC_ENCODE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Width of the tiny synthetic guide `doctor --verify`
/// encodes in private temporary storage.
pub const SYNTHETIC_GUIDE_WIDTH: u32 = 64;
/// Height of the tiny synthetic guide.
pub const SYNTHETIC_GUIDE_HEIGHT: u32 = 64;
/// Frame count of the tiny synthetic guide.
pub const SYNTHETIC_GUIDE_FRAMES: u64 = 12;
/// Frame rate of the tiny synthetic guide.
pub const SYNTHETIC_GUIDE_FPS: u32 = 24;
/// Probe policy bound into every capability fingerprint
/// (SAI-212): changing the bounded-probe policy (trusted
/// programs, bounds, deadlines) must invalidate cached
/// capability evidence, so the policy name is part of the
/// cache key beside provider identity, build, device and
/// requested profile.
pub const CAPABILITY_PROBE_POLICY: &str = "bounded-provider-probe-v1";
/// Evidence scope: the exact encoder name was listed under
/// one verified provider identity (SAI-212).
pub const EVIDENCE_SCOPE_LISTED: &str = "listed";
/// Evidence scope: the provider itself verified, with no
/// encoder listing claimed (SAI-212).
pub const EVIDENCE_SCOPE_PROVIDER: &str = "provider_verified";
/// Evidence scope: no conclusive probe evidence (SAI-212).
pub const EVIDENCE_SCOPE_NONE: &str = "none";
/// Evidence scope: attested by a qualified caller, never by
/// a process probe of this build (SAI-212).
pub const EVIDENCE_SCOPE_ATTESTED: &str = "attested";

/// Why a bounded provider probe was rejected, with a stable
/// `reason` (one of the `PROVIDER_*` / `ENCODER_*`
/// constants) and a human-readable detail. A failed process
/// that prints a convincing version is rejected with
/// [`PROVIDER_EXIT_FAILED`]: success requires both a
/// successful exit and a matching provider identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRejection {
    /// Stable rejection reason, readable without
    /// interpreting the human-readable detail.
    pub reason: &'static str,
    /// Explanation for the person reading the rejection.
    pub detail: String,
}
impl ProviderRejection {
    fn new(reason: &'static str, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
    /// The same rejection in the encode error shape every
    /// encoder caller already surfaces (`encoder_unavailable`
    /// with the stable reason inside the message).
    pub fn to_encode_error(&self) -> EncodeError {
        EncodeError::plain(
            ENCODER_UNAVAILABLE,
            format!("[{}] {}", self.reason, self.detail),
        )
    }
}
impl fmt::Display for ProviderRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.reason, self.detail)
    }
}
impl Error for ProviderRejection {}

/// Counters of the bounded probe runs one counted probe
/// completed (SAI-212): how many provider processes ran to
/// completion and how many output bytes they produced in
/// total. A run that fails before producing bounded output
/// (spawn failure, timeout kill) is not counted as a
/// completed run; the counters are evidence of work done,
/// never a claim about work attempted.
#[derive(Default)]
pub struct ProbeCounters {
    runs: std::cell::Cell<u32>,
    output_bytes: std::cell::Cell<usize>,
}

impl ProbeCounters {
    /// Fresh zeroed counters for one counted probe.
    pub fn new() -> Self {
        Self::default()
    }
    fn record(&self, out: &BoundedOutput) {
        self.runs.set(self.runs.get() + 1);
        self.output_bytes
            .set(self.output_bytes.get() + out.stdout.len() + out.stderr.len());
    }
    /// `(completed_runs, output_bytes)` recorded so far.
    pub fn snapshot(&self) -> (u32, usize) {
        (self.runs.get(), self.output_bytes.get())
    }
}

/// Encoder facts discovered from the external ffmpeg: the
/// declared encoder name and the ffmpeg version line. The
/// encoder is an external executable found on `PATH`, never
/// a linked crate, so the portable build carries no codec
/// dependency and no library license enters the binary.
/// File identity of the trusted executable captured at
/// resolution time: a replacement on disk (new length or
/// modification time, or a new inode/device where the
/// platform reports them) is detected before the next launch.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProviderFileIdentity {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

fn provider_file_identity(path: &Path) -> Result<ProviderFileIdentity, ProviderRejection> {
    let metadata = std::fs::metadata(path).map_err(|e| {
        let reason = if e.kind() == std::io::ErrorKind::NotFound {
            PROVIDER_NOT_FOUND
        } else {
            PROVIDER_UNUSABLE
        };
        ProviderRejection::new(reason, format!("trusted provider {}: {e}", path.display()))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(ProviderFileIdentity {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        Ok(ProviderFileIdentity {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn allowed_program(program: &str) -> bool {
    matches!(program, FFMPEG_PROGRAM | FFPROBE_PROGRAM)
}

fn program_name_matches(program: &str, file_name: &str) -> bool {
    file_name == program || file_name.strip_suffix(".exe") == Some(program)
}

/// Finds the first executable named `program` on `PATH`.
/// Only called for allowed program names.
pub fn find_provider_on_path(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        let exe_candidate = dir.join(format!("{program}.exe"));
        if is_executable_file(&exe_candidate) {
            return Some(exe_candidate);
        }
    }
    None
}

/// Resolves the trusted executable for `program` without
/// launching anything: the name must be an allowed provider,
/// the file name must be exactly that program, and the file
/// must be an executable regular file. A bare program name
/// is looked up on `PATH`; any other candidate is taken as
/// an explicit path. Returns the canonical path and the
/// file identity captured now.
fn resolve_provider_candidate(
    program: &str,
    candidate: &Path,
) -> Result<(PathBuf, ProviderFileIdentity), ProviderRejection> {
    if !allowed_program(program) {
        return Err(ProviderRejection::new(
            PROVIDER_NOT_ALLOWED,
            format!(
                "provider program `{program}` is not allowed; only {FFMPEG_PROGRAM} and {FFPROBE_PROGRAM} may be launched"
            ),
        ));
    }
    let found = if candidate == Path::new(program) {
        find_provider_on_path(program).ok_or_else(|| {
            ProviderRejection::new(
                PROVIDER_NOT_FOUND,
                format!("{program} was not found on PATH"),
            )
        })?
    } else {
        candidate.to_path_buf()
    };
    let file_name = found
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !program_name_matches(program, &file_name) {
        return Err(ProviderRejection::new(
            PROVIDER_NOT_ALLOWED,
            format!(
                "provider executable {} is not the trusted `{program}` program; refusing to launch it",
                found.display()
            ),
        ));
    }
    if !is_executable_file(&found) {
        let reason = if found.exists() {
            PROVIDER_UNUSABLE
        } else {
            PROVIDER_NOT_FOUND
        };
        return Err(ProviderRejection::new(
            reason,
            format!(
                "trusted provider {} is not an executable file",
                found.display()
            ),
        ));
    }
    let canonical = found.canonicalize().map_err(|e| {
        ProviderRejection::new(
            PROVIDER_UNUSABLE,
            format!(
                "trusted provider {} could not be resolved: {e}",
                found.display()
            ),
        )
    })?;
    let identity = provider_file_identity(&canonical)?;
    Ok((canonical, identity))
}

/// A media provider resolved once and verified by a bounded
/// `-version` probe (SAI-211): the canonical executable
/// path, its identity at resolution time and the version
/// line its successful run printed. Callers pass this
/// identity to every launch of the operation and call
/// [`Self::check_unchanged`] before launching, so a
/// replacement of the executable on disk fails closed
/// instead of running the replacement.
#[derive(Clone, Debug)]
pub struct ResolvedProvider {
    program: String,
    path: PathBuf,
    version_line: String,
    identity: ProviderFileIdentity,
}
impl ResolvedProvider {
    /// Trusted program name (`ffmpeg` or `ffprobe`).
    pub fn program(&self) -> &str {
        &self.program
    }
    /// Canonical path of the trusted executable.
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Version line printed by the verified `-version` run.
    pub fn version_line(&self) -> &str {
        &self.version_line
    }
    /// Fails closed with [`PROVIDER_REPLACED`] when the
    /// trusted executable no longer resolves to the same
    /// file captured at resolution time.
    pub fn check_unchanged(&self) -> Result<(), ProviderRejection> {
        let replaced = |detail: String| ProviderRejection::new(PROVIDER_REPLACED, detail);
        let canonical = self.path.canonicalize().map_err(|e| {
            replaced(format!(
                "trusted provider {} disappeared or changed since it was resolved: {e}; refusing to launch a replacement",
                self.path.display()
            ))
        })?;
        if canonical != self.path {
            return Err(replaced(format!(
                "trusted provider {} now resolves to {}; refusing to launch the replacement",
                self.path.display(),
                canonical.display()
            )));
        }
        let now = provider_file_identity(&self.path).map_err(|r| {
            replaced(format!(
                "trusted provider {} changed since it was resolved: {}; refusing to launch a replacement",
                self.path.display(),
                r.detail
            ))
        })?;
        if now != self.identity {
            return Err(replaced(format!(
                "trusted provider {} changed since it was resolved (length or modification time differ); refusing to launch the replacement",
                self.path.display()
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncoderInfo {
    /// Declared encoder name found in `ffmpeg -encoders`.
    pub name: String,
    /// First line of `ffmpeg -version`.
    pub ffmpeg_version: String,
}

/// Output of one bounded provider run: the exit status and
/// at most the bounded bytes taken from each stream.
struct BoundedOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Runs `program_path` with `args` (argv, never a shell),
/// stdin closed, both output streams drained by reader
/// threads that each keep at most `max_bytes + 1` bytes, and
/// a wall-clock `timeout` after which the child is killed
/// and reaped. More than `max_bytes` on either stream is
/// [`PROVIDER_OUTPUT_EXCESSIVE`]; expiry is
/// [`PROVIDER_TIMEOUT`]. The child never outlives this call.
fn run_bounded_output(
    program_path: &Path,
    args: &[&str],
    max_bytes: usize,
    timeout: std::time::Duration,
) -> Result<BoundedOutput, ProviderRejection> {
    let mut child = Command::new(program_path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let reason = if e.kind() == std::io::ErrorKind::NotFound {
                PROVIDER_NOT_FOUND
            } else {
                PROVIDER_UNUSABLE
            };
            ProviderRejection::new(
                reason,
                format!("could not start {}: {e}", program_path.display()),
            )
        })?;
    let Some(stdout_pipe) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ProviderRejection::new(
            PROVIDER_UNUSABLE,
            format!("the stdout of {} is unavailable", program_path.display()),
        ));
    };
    let Some(stderr_pipe) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ProviderRejection::new(
            PROVIDER_UNUSABLE,
            format!("the stderr of {} is unavailable", program_path.display()),
        ));
    };
    let deadline = std::time::Instant::now() + timeout;
    std::thread::scope(|scope| -> Result<BoundedOutput, ProviderRejection> {
        let stdout_reader = scope.spawn(move || {
            let mut buf = Vec::new();
            let mut limited = stdout_pipe.take((max_bytes + 1) as u64);
            let _ = limited.read_to_end(&mut buf);
            buf
        });
        let stderr_reader = scope.spawn(move || {
            let mut buf = Vec::new();
            let mut limited = stderr_pipe.take((max_bytes + 1) as u64);
            let _ = limited.read_to_end(&mut buf);
            buf
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(ProviderRejection::new(
                            PROVIDER_TIMEOUT,
                            format!(
                                "{} exceeded the probe deadline of {} ms and was killed; its output is not trusted",
                                program_path.display(),
                                timeout.as_millis()
                            ),
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ProviderRejection::new(
                        PROVIDER_UNUSABLE,
                        format!("waiting for {} failed: {e}", program_path.display()),
                    ));
                }
            }
        };
        let stdout = stdout_reader.join().map_err(|_| {
            ProviderRejection::new(
                PROVIDER_UNUSABLE,
                format!("reading the stdout of {} failed", program_path.display()),
            )
        })?;
        let stderr = stderr_reader.join().map_err(|_| {
            ProviderRejection::new(
                PROVIDER_UNUSABLE,
                format!("reading the stderr of {} failed", program_path.display()),
            )
        })?;
        if stdout.len() > max_bytes || stderr.len() > max_bytes {
            return Err(ProviderRejection::new(
                PROVIDER_OUTPUT_EXCESSIVE,
                format!(
                    "{} produced more than {max_bytes} bytes of probe output; the excess is rejected, not read",
                    program_path.display()
                ),
            ));
        }
        Ok(BoundedOutput {
            status,
            stdout,
            stderr,
        })
    })
}

fn parse_version_line(
    program: &str,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<String, ProviderRejection> {
    for stream in [stdout, stderr] {
        if stream.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(stream).map_err(|_| {
            ProviderRejection::new(
                PROVIDER_OUTPUT_MALFORMED,
                format!("provider `{program}` produced output that is not valid UTF-8"),
            )
        })?;
        if text.trim().is_empty() {
            continue;
        }
        if !text.contains('\n') {
            return Err(ProviderRejection::new(
                PROVIDER_OUTPUT_TRUNCATED,
                format!("provider `{program}` output ended without a complete version line"),
            ));
        }
        if let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) {
            let prefix = format!("{program} version ");
            return match line.strip_prefix(&prefix) {
                Some(rest) if !rest.trim().is_empty() => Ok(line.to_string()),
                _ => Err(ProviderRejection::new(
                    PROVIDER_IDENTITY_MISMATCH,
                    format!(
                        "provider `{program}` printed `{line}`, which is not a `{program} version ...` line"
                    ),
                )),
            };
        }
    }
    Err(ProviderRejection::new(
        PROVIDER_OUTPUT_MISSING,
        format!("provider `{program}` produced no version output"),
    ))
}

/// Reads the provider identity from bounded `-version`
/// output: the first complete non-empty line must start
/// with `{program} version `. `None` covers missing,
/// malformed, truncated and mismatched output alike; the
/// probing entry points name the exact stable reason. Exit
/// success is judged by the caller, never here: printed
/// plausibility alone never passes a probe.
pub fn parse_provider_version_line(program: &str, stdout: &[u8], stderr: &[u8]) -> Option<String> {
    parse_version_line(program, stdout, stderr).ok()
}

fn probe_provider_with_limits(
    program: &str,
    candidate: &Path,
    max_bytes: usize,
    timeout: std::time::Duration,
    counters: Option<&ProbeCounters>,
) -> Result<ResolvedProvider, ProviderRejection> {
    let (path, identity) = resolve_provider_candidate(program, candidate)?;
    let out = run_bounded_output(&path, &["-version"], max_bytes, timeout)?;
    if let Some(counters) = counters {
        counters.record(&out);
    }
    if !out.status.success() {
        return Err(ProviderRejection::new(
            PROVIDER_EXIT_FAILED,
            format!(
                "provider `{program}` at {} exited with {} on -version; a printed version from a failed process is not trusted",
                path.display(),
                out.status
            ),
        ));
    }
    let version_line = parse_version_line(program, &out.stdout, &out.stderr)?;
    let provider = ResolvedProvider {
        program: program.to_string(),
        path,
        version_line,
        identity,
    };
    provider.check_unchanged()?;
    Ok(provider)
}

/// Resolves and verifies the provider named `program`
/// (`ffmpeg` or `ffprobe`) on `PATH` with the bounded
/// probe defaults: the trusted executable is resolved
/// once, `-version` must exit successfully within the
/// deadline and bounded output, and its first complete
/// line must be that program's own version line.
pub fn probe_provider(program: &str) -> Result<ResolvedProvider, ProviderRejection> {
    probe_provider_with_limits(
        program,
        Path::new(program),
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
        None,
    )
}

/// Like [`probe_provider`], taking the candidate from an
/// explicit path instead of `PATH` (a bare program name
/// still resolves on `PATH`). Disallowed executable names
/// are rejected before anything is launched.
pub fn probe_provider_at(
    program: &str,
    candidate: &Path,
) -> Result<ResolvedProvider, ProviderRejection> {
    probe_provider_with_limits(
        program,
        candidate,
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
        None,
    )
}

/// Facts of one provider probe, kept on rejection so
/// `doctor` can publish the stable reason as data.
#[derive(Clone, Debug)]
pub struct ProviderFacts {
    /// Trusted program name.
    pub program: String,
    /// Canonical path when the provider verified.
    pub resolved_path: Option<PathBuf>,
    /// Verified version line, when the provider passed.
    pub version_line: Option<String>,
    /// Stable rejection reason; `None` only on a pass.
    pub reason: Option<&'static str>,
    /// Explanation, also on a pass.
    pub detail: String,
    /// The verified provider, when the probe passed: the
    /// identity every later launch of the operation reuses.
    pub resolved: Option<ResolvedProvider>,
}

fn provider_facts_from_counted(
    program: &str,
    candidate: &Path,
    counters: Option<&ProbeCounters>,
) -> ProviderFacts {
    match probe_provider_with_limits(
        program,
        candidate,
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
        counters,
    ) {
        Ok(provider) => ProviderFacts {
            program: program.to_string(),
            resolved_path: Some(provider.path().to_path_buf()),
            version_line: Some(provider.version_line().to_string()),
            reason: None,
            detail: format!(
                "{program} verified at {} ({})",
                provider.path().display(),
                provider.version_line()
            ),
            resolved: Some(provider),
        },
        Err(rejection) => ProviderFacts {
            program: program.to_string(),
            resolved_path: None,
            version_line: None,
            reason: Some(rejection.reason),
            detail: rejection.detail.clone(),
            resolved: None,
        },
    }
}

fn provider_facts_from(program: &str, candidate: &Path) -> ProviderFacts {
    provider_facts_from_counted(program, candidate, None)
}

/// Probes the provider named `program` on `PATH`, keeping
/// the facts on rejection instead of failing.
pub fn probe_provider_facts(program: &str) -> ProviderFacts {
    provider_facts_from(program, Path::new(program))
}

/// Like [`probe_provider_facts`], from an explicit candidate
/// path (a bare program name still resolves on `PATH`).
pub fn probe_provider_facts_at(program: &str, candidate: &Path) -> ProviderFacts {
    provider_facts_from(program, candidate)
}

/// Like [`probe_provider_facts_at`], also returning the
/// `(completed_runs, output_bytes)` counters of the probe
/// (SAI-212): one completed `-version` run on a pass.
pub fn probe_provider_facts_counted_at(
    program: &str,
    candidate: &Path,
) -> (ProviderFacts, (u32, usize)) {
    let counters = ProbeCounters::new();
    let facts = provider_facts_from_counted(program, candidate, Some(&counters));
    (facts, counters.snapshot())
}

/// Whether a `-encoders` flags field looks like ffmpeg's
/// six-character code (`V....D`, `.F....`, `......` and kin):
/// three stream letters in the first position family and
/// flag letters or dots elsewhere.
fn is_encoder_flags_token(token: &str) -> bool {
    token.len() == 6
        && token
            .chars()
            .next()
            .is_some_and(|c| matches!(c, 'V' | 'A' | 'S' | '.'))
        && token.chars().all(|c| c.is_ascii_alphabetic() || c == '.')
}

/// Encoder names in an `ffmpeg -encoders` listing, in order:
/// only the second whitespace-separated field of a line
/// whose first field is an encoder flags code counts as a
/// name. Header explanations (`V..... = Video`), the
/// separator, and every descriptive token after the name
/// never count, so a description that merely mentions an
/// encoder does not list it.
pub fn parse_encoder_listing(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let mut tokens = line.split_whitespace();
            let flags = tokens.next()?;
            let name = tokens.next()?;
            if is_encoder_flags_token(flags) && name != "=" && !name.starts_with('=') {
                Some(name.to_string())
            } else {
                None
            }
        })
        .collect()
}

/// Whether `encoder` appears as an exact encoder name in
/// the listing: token equality on the name field only, so
/// `libx264rgb` never counts as `libx264` and a mention in
/// the descriptive tail of a line never counts either.
pub fn encoder_listed_exact(listing: &str, encoder: &str) -> bool {
    parse_encoder_listing(listing)
        .iter()
        .any(|name| name == encoder)
}

fn probe_listing_with_limits(
    provider: &ResolvedProvider,
    encoder: &str,
    max_bytes: usize,
    timeout: std::time::Duration,
    counters: Option<&ProbeCounters>,
) -> Result<(), ProviderRejection> {
    provider.check_unchanged()?;
    let out = run_bounded_output(
        provider.path(),
        &["-hide_banner", "-encoders"],
        max_bytes,
        timeout,
    )?;
    if let Some(counters) = counters {
        counters.record(&out);
    }
    if !out.status.success() {
        return Err(ProviderRejection::new(
            PROVIDER_EXIT_FAILED,
            format!(
                "provider `{}` at {} exited with {} on -encoders; a printed listing from a failed process is not trusted",
                provider.program(),
                provider.path().display(),
                out.status
            ),
        ));
    }
    if out.stdout.is_empty() && out.stderr.is_empty() {
        return Err(ProviderRejection::new(
            PROVIDER_OUTPUT_MISSING,
            format!(
                "provider `{}` produced no -encoders listing",
                provider.program()
            ),
        ));
    }
    let text = std::str::from_utf8(&out.stdout).map_err(|_| {
        ProviderRejection::new(
            ENCODER_LISTING_MALFORMED,
            format!(
                "provider `{}` -encoders output is not valid UTF-8",
                provider.program()
            ),
        )
    })?;
    if !text.ends_with('\n') {
        return Err(ProviderRejection::new(
            PROVIDER_OUTPUT_TRUNCATED,
            format!(
                "provider `{}` encoder listing ended without a complete final line",
                provider.program()
            ),
        ));
    }
    let names = parse_encoder_listing(text);
    if names.is_empty() {
        return Err(ProviderRejection::new(
            ENCODER_LISTING_MALFORMED,
            format!(
                "provider `{}` -encoders output has no encoder lines the probe can parse",
                provider.program()
            ),
        ));
    }
    if !names.iter().any(|name| name == encoder) {
        return Err(ProviderRejection::new(
            ENCODER_NOT_LISTED,
            format!(
                "encoder `{encoder}` is not listed under its exact name in ffmpeg -encoders; descriptions and longer names do not count"
            ),
        ));
    }
    provider.check_unchanged()?;
    Ok(())
}

/// Verifies that the already-resolved `provider` (an
/// ffmpeg) lists `encoder` under its exact name, with the
/// bounded probe defaults. The provider identity is
/// re-checked before and after the listing run, so a
/// replacement between resolution and listing fails closed.
pub fn probe_encoder_listing(
    provider: &ResolvedProvider,
    encoder: &str,
) -> Result<(), ProviderRejection> {
    probe_listing_with_limits(
        provider,
        encoder,
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
        None,
    )
}

/// Like [`probe_encoder_listing`], recording the completed
/// `-encoders` run into `counters` (SAI-212).
pub fn probe_encoder_listing_counted(
    provider: &ResolvedProvider,
    encoder: &str,
    counters: &ProbeCounters,
) -> Result<(), ProviderRejection> {
    probe_listing_with_limits(
        provider,
        encoder,
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
        Some(counters),
    )
}

/// Facts of one encoder probe, kept on rejection so callers
/// can publish the stable reason as data. `resolved` is
/// present only when the provider verified AND the exact
/// encoder is listed under that same identity.
#[derive(Clone, Debug)]
pub struct EncoderProbeFacts {
    /// Requested exact encoder name.
    pub encoder: String,
    /// Canonical ffmpeg path when it verified.
    pub resolved_path: Option<PathBuf>,
    /// Verified ffmpeg version line, when it passed.
    pub version_line: Option<String>,
    /// Whether the exact encoder name is listed.
    pub listed: bool,
    /// Stable rejection reason; `None` only on a pass.
    pub reason: Option<&'static str>,
    /// Explanation, also on a pass.
    pub detail: String,
    /// The verified provider identity, only on a full pass.
    pub resolved: Option<ResolvedProvider>,
}

fn encoder_facts_from_counted(
    provider_facts: &ProviderFacts,
    encoder: &str,
    counters: Option<&ProbeCounters>,
) -> EncoderProbeFacts {
    let Some(provider) = &provider_facts.resolved else {
        return EncoderProbeFacts {
            encoder: encoder.to_string(),
            resolved_path: None,
            version_line: None,
            listed: false,
            reason: provider_facts.reason.or(Some(PROVIDER_NOT_FOUND)),
            detail: provider_facts.detail.clone(),
            resolved: None,
        };
    };
    let listing = match counters {
        Some(counters) => probe_encoder_listing_counted(provider, encoder, counters),
        None => probe_encoder_listing(provider, encoder),
    };
    match listing {
        Ok(()) => EncoderProbeFacts {
            encoder: encoder.to_string(),
            resolved_path: Some(provider.path().to_path_buf()),
            version_line: Some(provider.version_line().to_string()),
            listed: true,
            reason: None,
            detail: format!(
                "ffmpeg at {} provides the exact encoder `{encoder}`",
                provider.path().display()
            ),
            resolved: Some(provider.clone()),
        },
        Err(rejection) => EncoderProbeFacts {
            encoder: encoder.to_string(),
            resolved_path: None,
            version_line: Some(provider.version_line().to_string()),
            listed: false,
            reason: Some(rejection.reason),
            detail: rejection.detail.clone(),
            resolved: None,
        },
    }
}

/// Probes `encoder` on the ffmpeg found on `PATH`: resolves
/// the trusted executable once, requires a successful
/// `-version` with a matching identity, then requires the
/// exact encoder name in the parseable `-encoders` listing
/// under that same identity. Facts are kept on rejection.
fn encoder_facts_from(provider_facts: &ProviderFacts, encoder: &str) -> EncoderProbeFacts {
    encoder_facts_from_counted(provider_facts, encoder, None)
}

pub fn probe_encoder_facts(encoder: &str) -> EncoderProbeFacts {
    let provider_facts = probe_provider_facts(FFMPEG_PROGRAM);
    encoder_facts_from(&provider_facts, encoder)
}

/// Like [`probe_encoder_facts`], from an explicit candidate
/// path (a bare program name still resolves on `PATH`).
pub fn probe_encoder_facts_at(encoder: &str, candidate: &Path) -> EncoderProbeFacts {
    let provider_facts = probe_provider_facts_at(FFMPEG_PROGRAM, candidate);
    encoder_facts_from(&provider_facts, encoder)
}

/// Like [`probe_encoder_facts_at`], also returning the
/// `(completed_runs, output_bytes)` counters of the probe
/// (SAI-212): two completed runs on a full pass (`-version`
/// plus `-encoders`), one when the provider itself fails.
pub fn probe_encoder_facts_counted_at(
    encoder: &str,
    candidate: &Path,
) -> (EncoderProbeFacts, (u32, usize)) {
    let counters = ProbeCounters::new();
    let provider_facts = provider_facts_from_counted(FFMPEG_PROGRAM, candidate, Some(&counters));
    let facts = encoder_facts_from_counted(&provider_facts, encoder, Some(&counters));
    (facts, counters.snapshot())
}

/// Discovers `encoder` in the external ffmpeg, if ffmpeg is
/// on `PATH` and lists it under its exact name. The probe
/// is bounded and requires a successful exit with a
/// matching provider identity on both runs (SAI-211): a
/// failed process printing a plausible version, or a
/// listing mentioning the encoder only in descriptive
/// text, discovers nothing. `None` is an explicit absence
/// the caller must surface (`encoder_unavailable`), never
/// a reason to substitute a different encoder silently.
pub fn discover_encoder(encoder: &str) -> Option<EncoderInfo> {
    let facts = probe_encoder_facts(encoder);
    facts.resolved.map(|provider| EncoderInfo {
        name: encoder.to_string(),
        ffmpeg_version: provider.version_line().to_string(),
    })
}

/// Container facts inspected from an encoded movie by one
/// selected verifier (SAI-211): the format name, codec and
/// pixel format the verifier declares, the coded geometry
/// and the decoded frame count it observed.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct MovieInspectFacts {
    /// Container format name as declared (for example the
    /// `mov,mp4,...` family of an MP4 file).
    pub format_name: Option<String>,
    /// Video codec name as declared (`h264` for libx264).
    pub codec_name: Option<String>,
    /// Pixel format as declared (`yuv420p` for the guide).
    pub pixel_format: Option<String>,
    /// Coded width in pixels.
    pub width: Option<u32>,
    /// Coded height in pixels.
    pub height: Option<u32>,
    /// Frames the verifier actually decoded (or counted by
    /// decoding), never a container claim alone.
    pub frames_decoded: Option<u64>,
}

/// Outcome of [`verify_synthetic_guide`]: a listing alone
/// can never produce a pass here, because the pass requires
/// a real encode through the verified provider and a real
/// decode inspection by the selected verifier.
#[derive(Clone, Debug)]
pub struct SyntheticVerification {
    /// Whether encode plus inspection matched the promise.
    pub passed: bool,
    /// Stable rejection reason; `None` only on a pass.
    pub reason: Option<&'static str>,
    /// Explanation, also on a pass.
    pub detail: String,
    /// Selected verifier program (`ffprobe` or `ffmpeg`).
    pub verifier: Option<String>,
    /// Whether the verifier is a different executable than
    /// the encoder (an independent verification).
    pub independent: bool,
    /// Inspected container format name, when inspected.
    pub format_name: Option<String>,
    /// Inspected codec name, when inspected.
    pub codec_name: Option<String>,
    /// Inspected pixel format, when inspected.
    pub pixel_format: Option<String>,
    /// Inspected coded width, when inspected.
    pub width: Option<u32>,
    /// Inspected coded height, when inspected.
    pub height: Option<u32>,
    /// Frames the synthetic guide was encoded with.
    pub expected_frames: u64,
    /// Frames the verifier decoded, when inspected.
    pub frames_decoded: Option<u64>,
}

fn encode_tiny_synthetic_guide(
    provider: &ResolvedProvider,
    dest: &Path,
    encoder_name: &str,
    out_pixel_format: &str,
    crf: &str,
) -> Result<(), ProviderRejection> {
    provider.check_unchanged()?;
    let size = format!("{SYNTHETIC_GUIDE_WIDTH}x{SYNTHETIC_GUIDE_HEIGHT}");
    let args: Vec<String> = [
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pixel_format".into(),
        "rgb24".into(),
        "-video_size".into(),
        size,
        "-framerate".into(),
        SYNTHETIC_GUIDE_FPS.to_string(),
        "-i".into(),
        "pipe:0".into(),
        "-an".into(),
        "-c:v".into(),
        encoder_name.into(),
        "-preset".into(),
        "fast".into(),
        "-crf".into(),
        crf.into(),
        "-pix_fmt".into(),
        out_pixel_format.into(),
        "-movflags".into(),
        "+faststart".into(),
        "-f".into(),
        "mp4".into(),
        dest.to_string_lossy().into_owned(),
    ]
    .into_iter()
    .collect();
    let mut child = Command::new(provider.path())
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            ProviderRejection::new(
                PROVIDER_UNUSABLE,
                format!("could not start {}: {e}", provider.path().display()),
            )
        })?;
    let mut stdin = child.stdin.take().ok_or_else(|| {
        ProviderRejection::new(
            PROVIDER_UNUSABLE,
            format!("the stdin of {} is unavailable", provider.path().display()),
        )
    })?;
    let frame_bytes = (SYNTHETIC_GUIDE_WIDTH * SYNTHETIC_GUIDE_HEIGHT * 3) as usize;
    let mut failed: Option<ProviderRejection> = None;
    for frame in 0..SYNTHETIC_GUIDE_FRAMES {
        let shade = (16 + frame * 16).min(255) as u8;
        let pixels = vec![shade; frame_bytes];
        if let Err(e) = stdin.write_all(&pixels) {
            failed = Some(ProviderRejection::new(
                PROVIDER_ENCODE_FAILED,
                format!("the synthetic guide encoder closed while receiving frame {frame}: {e}"),
            ));
            break;
        }
    }
    drop(stdin);
    if let Some(rejection) = failed {
        let _ = child.kill();
        let _ = child.wait();
        return Err(rejection);
    }
    let deadline = std::time::Instant::now() + SYNTHETIC_ENCODE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ProviderRejection::new(
                        PROVIDER_TIMEOUT,
                        format!(
                            "the synthetic guide encode exceeded {} ms and was killed",
                            SYNTHETIC_ENCODE_TIMEOUT.as_millis()
                        ),
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProviderRejection::new(
                    PROVIDER_UNUSABLE,
                    format!("waiting for the synthetic guide encoder failed: {e}"),
                ));
            }
        }
    };
    if !status.success() {
        return Err(ProviderRejection::new(
            PROVIDER_ENCODE_FAILED,
            format!(
                "the synthetic guide encode with {} exited with {status}; no verified movie exists",
                provider.path().display()
            ),
        ));
    }
    provider.check_unchanged()?;
    Ok(())
}

/// Parses one ffprobe JSON inspection report into
/// [`MovieInspectFacts`]; `None` when the report lacks the
/// declared stream or its identifying fields.
pub fn parse_movie_inspect_json(text: &str) -> Option<MovieInspectFacts> {
    let doc: serde_json::Value = serde_json::from_str(text).ok()?;
    let stream = doc
        .get("streams")
        .and_then(|streams| streams.as_array())
        .and_then(|streams| streams.first())?;
    let string_field = |key: &str| -> Option<String> {
        match stream.get(key) {
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(serde_json::Value::Number(n)) => Some(n.to_string()),
            _ => None,
        }
    };
    let format_name = doc
        .get("format")
        .and_then(|format| format.get("format_name"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    Some(MovieInspectFacts {
        format_name,
        codec_name: string_field("codec_name"),
        pixel_format: string_field("pix_fmt"),
        width: string_field("width").and_then(|s| s.parse().ok()),
        height: string_field("height").and_then(|s| s.parse().ok()),
        frames_decoded: string_field("nb_read_frames").and_then(|s| s.parse().ok()),
    })
}

fn inspect_movie_ffprobe(
    provider: &ResolvedProvider,
    movie: &Path,
) -> Result<MovieInspectFacts, ProviderRejection> {
    provider.check_unchanged()?;
    let movie_arg = movie.to_string_lossy().into_owned();
    let out = run_bounded_output(
        provider.path(),
        &[
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,pix_fmt,nb_read_frames:format=format_name",
            "-of",
            "json",
            &movie_arg,
        ],
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
    )?;
    if !out.status.success() {
        return Err(ProviderRejection::new(
            PROVIDER_EXIT_FAILED,
            format!(
                "the verifier {} exited with {} while inspecting {}; its report is not trusted",
                provider.path().display(),
                out.status,
                movie.display()
            ),
        ));
    }
    let text = std::str::from_utf8(&out.stdout).map_err(|_| {
        ProviderRejection::new(
            PROVIDER_OUTPUT_MALFORMED,
            format!(
                "the ffprobe report for {} is not valid UTF-8",
                movie.display()
            ),
        )
    })?;
    parse_movie_inspect_json(text).ok_or_else(|| {
        ProviderRejection::new(
            PROVIDER_OUTPUT_MALFORMED,
            format!(
                "the ffprobe report for {} declares no readable video stream",
                movie.display()
            ),
        )
    })
}

fn parse_ffmpeg_banner(text: &str) -> Option<MovieInspectFacts> {
    let mut facts = MovieInspectFacts::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Input #0,") {
            facts.format_name = rest
                .split_whitespace()
                .next()
                .map(|token| token.trim_end_matches(',').to_string());
        }
        if let Some(video) = trimmed.split("Video: ").nth(1) {
            let mut parts = video.split(", ");
            let codec_part = parts.next()?;
            facts.codec_name = codec_part
                .split_whitespace()
                .next()
                .map(|token| token.to_string());
            for part in parts.by_ref() {
                let part = part.trim();
                if facts.pixel_format.is_none()
                    && part.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                    && part.contains(|c: char| c.is_ascii_digit() || c == '(' || c == ',')
                    && !part.chars().next().unwrap().is_ascii_digit()
                {
                    // The first comma segment after the codec
                    // segment names the pixel format, possibly
                    // followed by a parenthesised range note.
                    let candidate = part.split('(').next().unwrap_or(part).trim();
                    if !candidate.is_empty()
                        && candidate
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && candidate.chars().any(|c| c.is_ascii_digit())
                    {
                        facts.pixel_format = Some(candidate.to_string());
                        continue;
                    }
                }
                if facts.width.is_none()
                    && let Some((w, h)) = part
                        .split_whitespace()
                        .next()
                        .and_then(|token| token.split_once('x'))
                    && let (Ok(width), Ok(height)) = (
                        w.parse::<u32>(),
                        h.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u32>(),
                    )
                {
                    facts.width = Some(width);
                    facts.height = Some(height);
                }
            }
        }
    }
    if facts.format_name.is_some()
        && facts.codec_name.is_some()
        && facts.pixel_format.is_some()
        && facts.width.is_some()
    {
        Some(facts)
    } else {
        None
    }
}

fn inspect_movie_ffmpeg(
    provider: &ResolvedProvider,
    movie: &Path,
) -> Result<MovieInspectFacts, ProviderRejection> {
    provider.check_unchanged()?;
    let movie_arg = movie.to_string_lossy().into_owned();
    // `ffmpeg -i` with no output prints the banner and exits
    // non-zero by design; only the parsed banner counts, so
    // the exit status is deliberately not judged here. The
    // decode below judges its own exit strictly.
    let banner = run_bounded_output(
        provider.path(),
        &["-hide_banner", "-i", &movie_arg],
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
    )?;
    let banner_text = format!(
        "{}{}",
        String::from_utf8_lossy(&banner.stdout),
        String::from_utf8_lossy(&banner.stderr)
    );
    let mut facts = parse_ffmpeg_banner(&banner_text).ok_or_else(|| {
        ProviderRejection::new(
            PROVIDER_OUTPUT_MALFORMED,
            format!(
                "the ffmpeg banner for {} declares no readable format, codec, pixel format and size",
                movie.display()
            ),
        )
    })?;
    let width = facts.width.unwrap_or_default();
    let height = facts.height.unwrap_or_default();
    let frame_bytes = (width * height * 3) as usize;
    if frame_bytes == 0 {
        return Err(ProviderRejection::new(
            PROVIDER_OUTPUT_MALFORMED,
            format!(
                "the ffmpeg banner for {} declares empty geometry",
                movie.display()
            ),
        ));
    }
    let expected_bytes = frame_bytes * SYNTHETIC_GUIDE_FRAMES as usize;
    let decoded = run_bounded_output(
        provider.path(),
        &[
            "-v", "error", "-i", &movie_arg, "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
        ],
        expected_bytes,
        SYNTHETIC_ENCODE_TIMEOUT,
    )?;
    if !decoded.status.success() {
        return Err(ProviderRejection::new(
            VERIFICATION_FAILED,
            format!(
                "decoding {} with {} exited with {}; no frame count is trusted",
                movie.display(),
                provider.path().display(),
                decoded.status
            ),
        ));
    }
    if decoded.stdout.len() % frame_bytes != 0 {
        return Err(ProviderRejection::new(
            PROVIDER_OUTPUT_TRUNCATED,
            format!(
                "decoding {} ended mid-frame ({} bytes is not a whole number of {}-byte frames)",
                movie.display(),
                decoded.stdout.len(),
                frame_bytes
            ),
        ));
    }
    facts.frames_decoded = Some((decoded.stdout.len() / frame_bytes) as u64);
    Ok(facts)
}

/// Encodes the tiny synthetic guide (64x64, 12 frames,
/// libx264, `yuv420p`, MP4) through the verified `encoder`
/// into `movie` and inspects format, codec, pixel profile,
/// geometry and decoded frame count with the selected
/// verifier: `verifier` when given (ffprobe is independent
/// of the encoder), otherwise the encoder provider itself
/// decoding. The caller owns `movie` storage and removes it
/// on every exit. A listing alone never passes: the pass
/// requires the encode to succeed and the inspection to
/// match `mp4` / `h264` / `yuv420p` / 64x64 / 12 frames.
pub fn verify_synthetic_guide(
    encoder: &ResolvedProvider,
    verifier: Option<&ResolvedProvider>,
    movie: &Path,
) -> SyntheticVerification {
    let mut outcome = SyntheticVerification {
        passed: false,
        reason: Some(VERIFICATION_FAILED),
        detail: String::new(),
        verifier: None,
        independent: false,
        format_name: None,
        codec_name: None,
        pixel_format: None,
        width: None,
        height: None,
        expected_frames: SYNTHETIC_GUIDE_FRAMES,
        frames_decoded: None,
    };
    if let Err(rejection) =
        encode_tiny_synthetic_guide(encoder, movie, GUIDE_ENCODER, "yuv420p", "17")
    {
        outcome.reason = Some(rejection.reason);
        outcome.detail = rejection.detail;
        return outcome;
    }
    let (facts, verifier_name, independent) = match verifier {
        Some(v) if v.program() == FFPROBE_PROGRAM => match inspect_movie_ffprobe(v, movie) {
            Ok(facts) => (facts, FFPROBE_PROGRAM, true),
            Err(rejection) => {
                outcome.verifier = Some(FFPROBE_PROGRAM.to_string());
                outcome.independent = true;
                outcome.reason = Some(rejection.reason);
                outcome.detail = rejection.detail;
                return outcome;
            }
        },
        _ => match inspect_movie_ffmpeg(encoder, movie) {
            Ok(facts) => (facts, FFMPEG_PROGRAM, false),
            Err(rejection) => {
                outcome.verifier = Some(FFMPEG_PROGRAM.to_string());
                outcome.reason = Some(rejection.reason);
                outcome.detail = rejection.detail;
                return outcome;
            }
        },
    };
    outcome.verifier = Some(verifier_name.to_string());
    outcome.independent = independent;
    outcome.format_name = facts.format_name.clone();
    outcome.codec_name = facts.codec_name.clone();
    outcome.pixel_format = facts.pixel_format.clone();
    outcome.width = facts.width;
    outcome.height = facts.height;
    outcome.frames_decoded = facts.frames_decoded;
    let mismatches: Vec<String> = [
        (
            facts
                .format_name
                .as_deref()
                .is_some_and(|f| f.contains("mp4")),
            format!("format {:?} is not an MP4 container", facts.format_name),
        ),
        (
            facts.codec_name.as_deref() == Some("h264"),
            format!("codec {:?} is not h264 (libx264)", facts.codec_name),
        ),
        (
            facts.pixel_format.as_deref() == Some("yuv420p"),
            format!("pixel format {:?} is not yuv420p", facts.pixel_format),
        ),
        (
            facts.width == Some(SYNTHETIC_GUIDE_WIDTH)
                && facts.height == Some(SYNTHETIC_GUIDE_HEIGHT),
            format!(
                "geometry {}x{} is not {}x{}",
                facts.width.unwrap_or_default(),
                facts.height.unwrap_or_default(),
                SYNTHETIC_GUIDE_WIDTH,
                SYNTHETIC_GUIDE_HEIGHT
            ),
        ),
        (
            facts.frames_decoded == Some(SYNTHETIC_GUIDE_FRAMES),
            format!(
                "decoded frame count {:?} is not {SYNTHETIC_GUIDE_FRAMES}",
                facts.frames_decoded
            ),
        ),
    ]
    .into_iter()
    .filter(|(ok, _)| !ok)
    .map(|(_, detail)| detail)
    .collect();
    if mismatches.is_empty() {
        outcome.passed = true;
        outcome.reason = None;
        outcome.detail = format!(
            "synthetic guide encoded with exact encoder {GUIDE_ENCODER} and inspected by {verifier_name}: mp4/h264/yuv420p, {}x{}, {} decoded frames",
            SYNTHETIC_GUIDE_WIDTH, SYNTHETIC_GUIDE_HEIGHT, SYNTHETIC_GUIDE_FRAMES
        );
    } else {
        outcome.reason = Some(VERIFICATION_FAILED);
        outcome.detail = format!(
            "synthetic guide inspected by {verifier_name} did not match the guide promise: {}",
            mismatches.join("; ")
        );
    }
    outcome
}

/// Encodes the tiny synthetic RGB master (64x64, 12 frames,
/// exact `libx264rgb`, lossless `crf 0`, MP4) through the
/// verified `encoder` into `movie` and inspects it like
/// [`verify_synthetic_guide`], additionally requiring an RGB
/// pixel format (`gbrp`/`rgb24` as ffprobe reports the coded
/// RGB planes). The `rgb-master` edge of the capability
/// registry (SAI-212) is *required*, so a managed update that
/// promises it must prove a real encode, never a listing
/// alone (SAI-216). The caller owns `movie` storage.
pub fn verify_synthetic_rgb_master(
    encoder: &ResolvedProvider,
    verifier: Option<&ResolvedProvider>,
    movie: &Path,
) -> SyntheticVerification {
    let mut outcome = SyntheticVerification {
        passed: false,
        reason: Some(VERIFICATION_FAILED),
        detail: String::new(),
        verifier: None,
        independent: false,
        format_name: None,
        codec_name: None,
        pixel_format: None,
        width: None,
        height: None,
        expected_frames: SYNTHETIC_GUIDE_FRAMES,
        frames_decoded: None,
    };
    if let Err(rejection) = encode_tiny_synthetic_guide(encoder, movie, RGB_ENCODER, "rgb24", "0") {
        outcome.reason = Some(rejection.reason);
        outcome.detail = rejection.detail;
        return outcome;
    }
    let (facts, verifier_name, independent) = match verifier {
        Some(v) if v.program() == FFPROBE_PROGRAM => match inspect_movie_ffprobe(v, movie) {
            Ok(facts) => (facts, FFPROBE_PROGRAM, true),
            Err(rejection) => {
                outcome.verifier = Some(FFPROBE_PROGRAM.to_string());
                outcome.independent = true;
                outcome.reason = Some(rejection.reason);
                outcome.detail = rejection.detail;
                return outcome;
            }
        },
        _ => match inspect_movie_ffmpeg(encoder, movie) {
            Ok(facts) => (facts, FFMPEG_PROGRAM, false),
            Err(rejection) => {
                outcome.verifier = Some(FFMPEG_PROGRAM.to_string());
                outcome.reason = Some(rejection.reason);
                outcome.detail = rejection.detail;
                return outcome;
            }
        },
    };
    outcome.verifier = Some(verifier_name.to_string());
    outcome.independent = independent;
    outcome.format_name = facts.format_name.clone();
    outcome.codec_name = facts.codec_name.clone();
    outcome.pixel_format = facts.pixel_format.clone();
    outcome.width = facts.width;
    outcome.height = facts.height;
    outcome.frames_decoded = facts.frames_decoded;
    let rgb_pixel = matches!(facts.pixel_format.as_deref(), Some("gbrp" | "rgb24"));
    let mismatches: Vec<String> = [
        (
            facts
                .format_name
                .as_deref()
                .is_some_and(|f| f.contains("mp4")),
            format!("format {:?} is not an MP4 container", facts.format_name),
        ),
        (
            facts.codec_name.as_deref() == Some("h264"),
            format!("codec {:?} is not h264 (libx264rgb)", facts.codec_name),
        ),
        (
            rgb_pixel,
            format!(
                "pixel format {:?} is not an RGB format (gbrp/rgb24)",
                facts.pixel_format
            ),
        ),
        (
            facts.width == Some(SYNTHETIC_GUIDE_WIDTH)
                && facts.height == Some(SYNTHETIC_GUIDE_HEIGHT),
            format!(
                "geometry {}x{} is not {}x{}",
                facts.width.unwrap_or_default(),
                facts.height.unwrap_or_default(),
                SYNTHETIC_GUIDE_WIDTH,
                SYNTHETIC_GUIDE_HEIGHT
            ),
        ),
        (
            facts.frames_decoded == Some(SYNTHETIC_GUIDE_FRAMES),
            format!(
                "decoded frame count {:?} is not {SYNTHETIC_GUIDE_FRAMES}",
                facts.frames_decoded
            ),
        ),
    ]
    .into_iter()
    .filter(|(ok, _)| !ok)
    .map(|(_, detail)| detail)
    .collect();
    if mismatches.is_empty() {
        outcome.passed = true;
        outcome.reason = None;
        outcome.detail = format!(
            "synthetic RGB master encoded with exact encoder {RGB_ENCODER} and inspected by {verifier_name}: mp4/h264/rgb, {}x{}, {} decoded frames",
            SYNTHETIC_GUIDE_WIDTH, SYNTHETIC_GUIDE_HEIGHT, SYNTHETIC_GUIDE_FRAMES
        );
    } else {
        outcome.reason = Some(VERIFICATION_FAILED);
        outcome.detail = format!(
            "synthetic RGB master inspected by {verifier_name} did not match the rgb-master promise: {}",
            mismatches.join("; ")
        );
    }
    outcome
}

/// Encodes one second of synthetic sine through the exact
/// native `aac` encoder into `movie` (an `.m4a` path the
/// caller owns) and inspects the audio stream codec with the
/// selected verifier (SAI-216): the `narration-mix` edge is
/// *required*, so an update promising it proves a real AAC
/// encode, never a listing alone.
pub fn verify_synthetic_aac(
    encoder: &ResolvedProvider,
    verifier: Option<&ResolvedProvider>,
    movie: &Path,
) -> SyntheticVerification {
    let mut outcome = SyntheticVerification {
        passed: false,
        reason: Some(VERIFICATION_FAILED),
        detail: String::new(),
        verifier: None,
        independent: false,
        format_name: None,
        codec_name: None,
        pixel_format: None,
        width: None,
        height: None,
        expected_frames: 1,
        frames_decoded: None,
    };
    if let Err(rejection) = encoder.check_unchanged() {
        outcome.reason = Some(rejection.reason);
        outcome.detail = rejection.detail;
        return outcome;
    }
    let movie_arg = movie.to_string_lossy().into_owned();
    let out = run_bounded_output(
        encoder.path(),
        &[
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1:sample_rate=48000",
            "-c:a",
            AUDIO_ENCODER,
            &movie_arg,
        ],
        PROBE_MAX_OUTPUT_BYTES,
        SYNTHETIC_ENCODE_TIMEOUT,
    );
    let out = match out {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            outcome.reason = Some(PROVIDER_ENCODE_FAILED);
            outcome.detail = format!(
                "the synthetic AAC encode with {} exited with {}; no verified movie exists",
                encoder.path().display(),
                out.status
            );
            return outcome;
        }
        Err(rejection) => {
            outcome.reason = Some(rejection.reason);
            outcome.detail = rejection.detail;
            return outcome;
        }
    };
    let _ = out;
    let (codec, verifier_name, independent) = match verifier {
        Some(v) if v.program() == FFPROBE_PROGRAM => {
            let inspected = run_bounded_output(
                v.path(),
                &[
                    "-v",
                    "error",
                    "-select_streams",
                    "a:0",
                    "-show_entries",
                    "stream=codec_name",
                    "-of",
                    "json",
                    &movie_arg,
                ],
                PROBE_MAX_OUTPUT_BYTES,
                PROBE_TIMEOUT,
            );
            match inspected {
                Ok(report) if report.status.success() => {
                    let text = String::from_utf8_lossy(&report.stdout).into_owned();
                    let parsed: Option<String> = serde_json::from_str::<serde_json::Value>(&text)
                        .ok()
                        .and_then(|doc| {
                            doc.get("streams")?
                                .as_array()?
                                .first()?
                                .get("codec_name")?
                                .as_str()
                                .map(str::to_string)
                        });
                    (parsed, FFPROBE_PROGRAM, true)
                }
                _ => {
                    outcome.verifier = Some(FFPROBE_PROGRAM.to_string());
                    outcome.independent = true;
                    outcome.reason = Some(VERIFICATION_FAILED);
                    outcome.detail =
                        "the verifier could not inspect the synthetic AAC movie".to_string();
                    return outcome;
                }
            }
        }
        _ => {
            let banner = run_bounded_output(
                encoder.path(),
                &["-hide_banner", "-i", &movie_arg],
                PROBE_MAX_OUTPUT_BYTES,
                PROBE_TIMEOUT,
            );
            let codec = banner.ok().and_then(|report| {
                let text = String::from_utf8_lossy(&report.stdout);
                let text = format!("{text}{}", String::from_utf8_lossy(&report.stderr));
                text.lines()
                    .find_map(|line| line.split("Audio: ").nth(1))
                    .and_then(|rest| rest.split_whitespace().next())
                    .map(str::to_string)
            });
            (codec, FFMPEG_PROGRAM, false)
        }
    };
    outcome.verifier = Some(verifier_name.to_string());
    outcome.independent = independent;
    outcome.codec_name = codec.clone();
    if codec.as_deref() == Some(AUDIO_ENCODER) {
        outcome.passed = true;
        outcome.reason = None;
        outcome.detail = format!(
            "synthetic AAC encoded with exact encoder {AUDIO_ENCODER} and inspected by {verifier_name}: codec aac"
        );
    } else {
        outcome.reason = Some(VERIFICATION_FAILED);
        outcome.detail =
            format!("synthetic AAC inspected by {verifier_name} declares codec {codec:?}, not aac");
    }
    outcome
}

/// Padded copy bytes per row for RGBA8 texture readback: the
/// row byte count aligned up to the 256-byte copy alignment
/// device layers require. At width 577 the tight row is 2308
/// bytes and the padded row 2560; the padding is stripped by
/// [`strip_padded_rows`] before any frame is encoded.
pub fn padded_row_bytes(width: u32) -> usize {
    let tight = width as usize * 4;
    tight.div_ceil(256) * 256
}

/// Strips per-row padding from a copied readback buffer:
/// `padded` holds `height` rows of `padded_row` bytes each;
/// the result is the tight `width*4*height` RGBA bytes in
/// order. A buffer that does not match the declared geometry
/// is refused rather than truncated into a shifted image.
pub fn strip_padded_rows(
    padded: &[u8],
    width: u32,
    height: u32,
    padded_row: usize,
) -> Result<Vec<u8>, EncodeError> {
    let tight_row = width as usize * 4;
    if padded_row < tight_row {
        return Err(EncodeError::at(
            PADDED_BUFFER_MISMATCH,
            format!("padded row {padded_row} is below the tight row {tight_row} for width {width}"),
            "readback.padded_row_bytes",
        ));
    }
    let expected = padded_row.saturating_mul(height as usize);
    if padded.len() != expected {
        return Err(EncodeError::at(
            PADDED_BUFFER_MISMATCH,
            format!(
                "padded buffer holds {} bytes, expected {expected} ({height} rows of {padded_row})",
                padded.len()
            ),
            "readback.buffer_bytes",
        ));
    }
    let mut out = Vec::with_capacity(tight_row * height as usize);
    for row in padded.chunks(padded_row) {
        out.extend_from_slice(&row[..tight_row]);
    }
    Ok(out)
}

#[derive(Debug)]
struct SlotState {
    resident: usize,
    resident_bytes: u64,
    peak_resident: usize,
    peak_bytes: u64,
    admitted: u64,
    released: u64,
}

/// Observed bound state of a [`ReadbackSlots`] pool: resident
/// frames and bytes are live counts; peaks and totals are the
/// evidence that the bound held under a slow consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SlotStats {
    /// Resident frames right now.
    pub resident: usize,
    /// Resident bytes right now.
    pub resident_bytes: u64,
    /// Peak resident frames observed.
    pub peak_resident: usize,
    /// Peak resident bytes observed.
    pub peak_bytes: u64,
    /// Frames ever admitted.
    pub admitted: u64,
    /// Frames ever released.
    pub released: u64,
}

/// RAII permit for one readback slot: dropping it releases the
/// slot and its bytes. A frame is resident exactly while its
/// permit lives, so resident counts cannot drift from the
/// frames actually held.
#[derive(Debug)]
pub struct SlotPermit {
    state: Arc<Mutex<SlotState>>,
    bytes: u64,
    released: bool,
}
impl SlotPermit {
    /// Bytes this permit accounts for.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}
impl Drop for SlotPermit {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            if let Ok(mut state) = self.state.lock() {
                state.resident = state.resident.saturating_sub(1);
                state.resident_bytes = state.resident_bytes.saturating_sub(self.bytes);
                state.released += 1;
            }
        }
    }
}

/// Bounded pool of async-readback slots: at most `slots`
/// frames and at most `max_bytes` resident bytes, ever. A
/// slow consumer cannot admit a further frame — admission is
/// refused (`readback_slots_full` /
/// `readback_bytes_exceeded`), so the producer must encode
/// and release an older frame first. That refusal, not a
/// larger hidden buffer, is the backpressure contract.
#[derive(Clone, Debug)]
pub struct ReadbackSlots {
    state: Arc<Mutex<SlotState>>,
    slots: usize,
    max_bytes: u64,
}
impl ReadbackSlots {
    /// A pool admitting at most `slots` frames totalling at
    /// most `max_bytes` resident bytes.
    pub fn new(slots: usize, max_bytes: u64) -> Self {
        Self {
            state: Arc::new(Mutex::new(SlotState {
                resident: 0,
                resident_bytes: 0,
                peak_resident: 0,
                peak_bytes: 0,
                admitted: 0,
                released: 0,
            })),
            slots,
            max_bytes,
        }
    }
    /// Maximum resident frames the pool admits.
    pub fn slots(&self) -> usize {
        self.slots
    }
    /// Admits one frame of `bytes` resident bytes, or refuses
    /// it when the slot count or the byte bound is reached.
    pub fn try_acquire(&self, bytes: u64) -> Result<SlotPermit, EncodeError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| EncodeError::plain(INVALID_PROFILE, "readback slot lock poisoned"))?;
        if state.resident >= self.slots {
            return Err(EncodeError::plain(
                READBACK_SLOTS_FULL,
                format!(
                    "{} readback slots are resident (bound {}); encode and release a frame first",
                    state.resident, self.slots
                ),
            ));
        }
        if state.resident_bytes.saturating_add(bytes) > self.max_bytes {
            return Err(EncodeError::plain(
                READBACK_BYTES_EXCEEDED,
                format!(
                    "readback residency {} + {bytes} bytes exceeds the bound {}",
                    state.resident_bytes, self.max_bytes
                ),
            ));
        }
        state.resident += 1;
        state.resident_bytes += bytes;
        state.peak_resident = state.peak_resident.max(state.resident);
        state.peak_bytes = state.peak_bytes.max(state.resident_bytes);
        state.admitted += 1;
        Ok(SlotPermit {
            state: Arc::clone(&self.state),
            bytes,
            released: false,
        })
    }
    /// Current observed bound state.
    pub fn stats(&self) -> SlotStats {
        let state = self.state.lock().expect("slot lock not poisoned");
        SlotStats {
            resident: state.resident,
            resident_bytes: state.resident_bytes,
            peak_resident: state.peak_resident,
            peak_bytes: state.peak_bytes,
            admitted: state.admitted,
            released: state.released,
        }
    }
}

/// In-order reassembly of frame completions: completions may
/// arrive out of order, delivery is always the contiguous
/// prefix `0, 1, 2, ...`. A repeated sequence is
/// `duplicate_frame`; finishing with a hole is `frame_gap` —
/// a successful finish therefore guarantees no duplicates and
/// no gaps in the delivered order.
#[derive(Debug)]
pub struct Reassembler<T> {
    expected: u32,
    next: u32,
    buffered: BTreeMap<u32, T>,
}
impl<T> Reassembler<T> {
    /// A reassembler expecting exactly `expected` frames,
    /// sequences `0..expected`.
    pub fn new(expected: u32) -> Self {
        Self {
            expected,
            next: 0,
            buffered: BTreeMap::new(),
        }
    }
    /// Frames delivered so far (the contiguous prefix length).
    pub fn delivered(&self) -> u32 {
        self.next
    }
    /// Frames buffered out of order, waiting for their prefix.
    pub fn buffered(&self) -> usize {
        self.buffered.len()
    }
    /// Whether every expected frame has been delivered.
    pub fn is_complete(&self) -> bool {
        self.next == self.expected && self.buffered.is_empty()
    }
    /// Accepts one completion and returns the newly deliverable
    /// contiguous frames in sequence order (possibly none).
    pub fn push(&mut self, sequence: u32, payload: T) -> Result<Vec<(u32, T)>, EncodeError> {
        if sequence >= self.expected {
            return Err(EncodeError::at(
                FRAME_GAP,
                format!(
                    "frame sequence {sequence} is outside the expected 0..{}",
                    self.expected
                ),
                "frames.sequence",
            ));
        }
        if sequence < self.next || self.buffered.contains_key(&sequence) {
            return Err(EncodeError::at(
                DUPLICATE_FRAME,
                format!("frame sequence {sequence} completed twice"),
                "frames.sequence",
            ));
        }
        self.buffered.insert(sequence, payload);
        let mut ready = Vec::new();
        while let Some(payload) = self.buffered.remove(&self.next) {
            ready.push((self.next, payload));
            self.next += 1;
        }
        Ok(ready)
    }
    /// Verifies the completed set is exactly `0..expected`:
    /// a hole is `frame_gap` naming the first missing sequence.
    pub fn finish(&self) -> Result<(), EncodeError> {
        if self.is_complete() {
            return Ok(());
        }
        Err(EncodeError::at(
            FRAME_GAP,
            format!(
                "frames incomplete: delivered 0..{}, buffered out of order {:?}; first missing sequence is {}",
                self.next,
                self.buffered.keys().collect::<Vec<_>>(),
                self.next
            ),
            "frames.sequence",
        ))
    }
}

/// Observed counters of one encode session, kept on separate
/// axes and never folded into one another: allocations,
/// uploads, submitted draws, transform updates, rendered and
/// encoded frames, readback residency peaks and encoder
/// backlog peak are each reported as observed at the adapter
/// seam. A counter the adapter did not observe stays zero; a
/// CPU-only run claims none of the device axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncodeCounters {
    /// Gallery-style instances submitted per frame.
    pub instances: u64,
    /// Mesh assets allocated (one shared prototype counts once).
    pub mesh_allocations: u64,
    /// Mesh uploads to the device (one shared prototype uploads once).
    pub mesh_uploads: u64,
    /// Distinct RGB materials allocated (equal bindings share one).
    pub rgb_material_allocations: u64,
    /// RGB material uploads observed.
    pub rgb_material_uploads: u64,
    /// Distinct ID-pass materials allocated (one per picked identity).
    pub id_material_allocations: u64,
    /// RGB draws submitted across the session (entities per pass).
    pub draws_rgb_submitted: u64,
    /// ID-pass draws submitted across the session.
    pub draws_id_submitted: u64,
    /// Changed transforms updated after the initial upload.
    pub transform_updates: u64,
    /// Frames rendered (including on a cancelled attempt).
    pub frames_rendered: u64,
    /// Frames fed to the encoder in order.
    pub frames_encoded: u64,
    /// Peak resident readback frames (the slot bound evidence).
    pub readback_peak_resident_frames: u64,
    /// Peak resident readback bytes.
    pub readback_peak_bytes: u64,
    /// Peak frames queued ahead of the encoder (its backlog).
    pub encoder_backlog_peak: u64,
    /// Application/device initializations in the live session.
    pub session_initializations: u64,
}

/// Bounded result descriptor of one encode job: the profile
/// identity, the discovered device and encoder facts, and the
/// observed counters. Serializes under
/// [`ENCODE_REPORT_SCHEMA`]; it carries no host path and no
/// frame payload — the movie itself is the job artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncodeReport {
    /// Report schema (`saiakera.headless-encode-report.v1`).
    #[serde(default = "encode_report_schema")]
    pub schema: String,
    /// Job backend name binding this profile.
    pub backend: String,
    /// Profile digest (see [`EncodeProfile::digest`]).
    pub profile_digest: String,
    /// Declared profile.
    pub profile: EncodeProfile,
    /// Discovered hardware device, when a session ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
    /// Discovered encoder, when discovery ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoder: Option<EncoderInfo>,
    /// Observed counters, on their separate axes.
    pub counters: EncodeCounters,
}
fn encode_report_schema() -> String {
    ENCODE_REPORT_SCHEMA.to_string()
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn temp_movie_path(tag: &str) -> PathBuf {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "saiakera-{tag}-{}-{sequence}.mp4",
        std::process::id()
    ))
}

/// Streaming encoder over the external ffmpeg executable:
/// tight RGBA frames in, one movie file out. The child writes
/// to a temporary movie file (never a pipe the caller must
/// drain concurrently); [`Self::finish`] closes stdin, waits,
/// reads the bytes and removes the file. Dropping or aborting
/// kills the child and removes the partial file, so a
/// cancelled session surfaces no partial movie bytes.
#[derive(Debug)]
pub struct FfmpegEncoder {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    output_path: PathBuf,
    profile: EncodeProfile,
    frames_written: u64,
}
impl FfmpegEncoder {
    /// Starts the declared encoder after discovering it;
    /// an absent encoder is `encoder_unavailable`, never a
    /// substitution.
    pub fn start(profile: &EncodeProfile) -> Result<Self, EncodeError> {
        profile.validate()?;
        // SAI-211: resolve the trusted ffmpeg once and pass
        // that identity to the spawn below; a provider that
        // fails its bounded probe, or one replaced after
        // resolution, never launches an encode.
        let facts = probe_encoder_facts(&profile.encoder);
        let Some(provider) = facts.resolved else {
            return Err(EncodeError::at(
                ENCODER_UNAVAILABLE,
                format!(
                    "encoder `{}` was not discovered in the external ffmpeg: [{}] {}",
                    profile.encoder,
                    facts.reason.unwrap_or(ENCODER_NOT_LISTED),
                    facts.detail
                ),
                "profile.encoder",
            ));
        };
        provider
            .check_unchanged()
            .map_err(|r| r.to_encode_error())?;
        let output_path = temp_movie_path("headless-encode");
        let size = format!("{}x{}", profile.width, profile.height);
        let framerate = profile.fps.to_string();
        let mut args: Vec<String> = vec![
            "-y".into(),
            "-f".into(),
            "rawvideo".into(),
            "-pixel_format".into(),
            "rgba".into(),
            "-video_size".into(),
            size,
            "-framerate".into(),
            framerate,
            "-i".into(),
            "pipe:0".into(),
            "-an".into(),
            "-c:v".into(),
            profile.encoder.clone(),
            "-pix_fmt".into(),
            profile.pixel_format.name().into(),
            "-crf".into(),
            profile.crf.to_string(),
        ];
        if profile.range == ColorRange::Limited && profile.pixel_format == PixelFormat::Yuv420p {
            args.extend([
                "-vf".into(),
                "scale=in_range=pc:out_range=tv".into(),
                "-color_range".into(),
                "tv".into(),
            ]);
        }
        args.push(output_path.to_string_lossy().into_owned());
        let mut child = Command::new(provider.path())
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                EncodeError::plain(
                    ENCODER_UNAVAILABLE,
                    format!("could not start the external ffmpeg: {e}"),
                )
            })?;
        let stdin = child.stdin.take();
        Ok(Self {
            child: Some(child),
            stdin,
            output_path,
            profile: profile.clone(),
            frames_written: 0,
        })
    }

    /// Frames fed to the encoder so far.
    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }

    /// Feeds one tight RGBA frame (`profile.frame_bytes()`),
    /// in session order. A wrong-sized frame is refused
    /// before it reaches the encoder.
    pub fn write_frame(&mut self, rgba: &[u8]) -> Result<(), EncodeError> {
        if rgba.len() != self.profile.frame_bytes() {
            return Err(EncodeError::at(
                ENCODER_FAILED,
                format!(
                    "frame holds {} bytes, expected {} for {}x{} rgba",
                    rgba.len(),
                    self.profile.frame_bytes(),
                    self.profile.width,
                    self.profile.height
                ),
                "frames.bytes",
            ));
        }
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| EncodeError::plain(ENCODER_FAILED, "encoder stdin is closed"))?;
        stdin.write_all(rgba).map_err(|e| {
            EncodeError::plain(ENCODER_FAILED, format!("could not feed the encoder: {e}"))
        })?;
        self.frames_written += 1;
        Ok(())
    }

    /// Kills the encoder child and removes its partial output
    /// file. Used on cancellation: no partial movie survives.
    pub fn abort(&mut self) {
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.output_path);
    }

    /// Closes stdin, waits for the encoder, and returns the
    /// movie bytes (removing the temporary file). A non-zero
    /// encoder exit is `encoder_failed` and returns no bytes.
    pub fn finish(mut self) -> Result<Vec<u8>, EncodeError> {
        self.stdin = None;
        let Some(mut child) = self.child.take() else {
            return Err(EncodeError::plain(
                ENCODER_FAILED,
                "encoder already finished",
            ));
        };
        let status = child.wait().map_err(|e| {
            EncodeError::plain(
                ENCODER_FAILED,
                format!("could not wait for the encoder: {e}"),
            )
        })?;
        if !status.success() {
            let _ = std::fs::remove_file(&self.output_path);
            return Err(EncodeError::plain(
                ENCODER_FAILED,
                format!("the encoder exited with {status}; no movie bytes returned"),
            ));
        }
        let bytes = std::fs::read(&self.output_path).map_err(|e| {
            EncodeError::plain(
                ENCODER_FAILED,
                format!("could not read the encoded movie: {e}"),
            )
        });
        let _ = std::fs::remove_file(&self.output_path);
        bytes
    }
}
impl Drop for FfmpegEncoder {
    fn drop(&mut self) {
        // Never leak a running encoder or its partial file:
        // an unfinished encoder is aborted exactly like an
        // explicit cancellation.
        self.abort();
    }
}

/// Decodes every frame of `movie` to tight RGBA through the
/// external ffmpeg, in presentation order. The consumer
/// contract: the returned vector has one entry per encoded
/// frame, in order, so callers can hash, count and compare
/// markers frame by frame. A decode failure is
/// `encoder_failed` and returns no frames.
///
/// This collects the whole movie in memory. Callers that only
/// need bounded evidence per frame (digests, sampled pixels,
/// counts) must use [`stream_decode_frames`] instead, whose
/// resident bound is one frame plus the fixed reader capacity
/// at any duration (SAI-198).
pub fn decode_all_frames(
    movie: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Vec<u8>>, EncodeError> {
    // SAI-211: decode through the one verified provider
    // identity (successful -version, matching identity);
    // decoding needs no encoder listing, only that provider.
    let provider = probe_provider(FFMPEG_PROGRAM).map_err(|r| r.to_encode_error())?;
    provider
        .check_unchanged()
        .map_err(|r| r.to_encode_error())?;
    let input_path = temp_movie_path("headless-decode-input");
    std::fs::write(&input_path, movie).map_err(|e| {
        EncodeError::plain(
            ENCODER_FAILED,
            format!("could not stage the movie for decoding: {e}"),
        )
    })?;
    let output = Command::new(provider.path())
        .args([
            "-v",
            "error",
            "-i",
            &input_path.to_string_lossy(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .output();
    let _ = std::fs::remove_file(&input_path);
    let output = output.map_err(|e| {
        EncodeError::plain(
            ENCODER_UNAVAILABLE,
            format!("could not start the external ffmpeg decoder: {e}"),
        )
    })?;
    if !output.status.success() {
        return Err(EncodeError::plain(
            ENCODER_FAILED,
            format!("decoding failed with {}; no frames returned", output.status),
        ));
    }
    let frame_bytes = width as usize * height as usize * 4;
    if frame_bytes == 0 || output.stdout.len() % frame_bytes != 0 {
        return Err(EncodeError::plain(
            ENCODER_FAILED,
            format!(
                "decoded {} bytes is not a whole number of {}x{} rgba frames",
                output.stdout.len(),
                width,
                height
            ),
        ));
    }
    Ok(output
        .stdout
        .chunks(frame_bytes)
        .map(|chunk| chunk.to_vec())
        .collect())
}

/// Container facts of one movie, read from its metadata
/// through the external `ffprobe` before any frame is decoded
/// (SAI-198): dimensions, frame rate (reduced
/// numerator/denominator), the declared frame count when the
/// container carries one, and the duration in seconds. A
/// metadata probe decodes no pixels, so a dimension or rate
/// mismatch is refused before a decoder is launched.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MovieProbe {
    /// Coded frame width in pixels.
    pub width: u32,
    /// Coded frame height in pixels.
    pub height: u32,
    /// Average frame rate, reduced to lowest terms.
    pub fps_num: u32,
    /// Average frame rate denominator.
    pub fps_den: u32,
    /// Declared frame count (`nb_frames`), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<u64>,
    /// Stream duration in seconds, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f64>,
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

fn parse_rate(text: &str) -> Option<(u32, u32)> {
    let (num, den) = text.split_once('/')?;
    let num: u32 = num.trim().parse().ok()?;
    let den: u32 = den.trim().parse().ok()?;
    if num == 0 || den == 0 {
        return None;
    }
    let g = gcd(num, den);
    Some((num / g, den / g))
}

/// Probes `movie` metadata through the external `ffprobe`.
/// A missing `ffprobe` is `encoder_unavailable` (the same
/// explicit absence as a missing encoder, never a silent
/// substitute); an unreadable or video-less file is
/// `encoder_failed` naming the probe outcome.
pub fn probe_movie(movie: &Path) -> Result<MovieProbe, EncodeError> {
    // SAI-211: one verified ffprobe identity for the whole
    // operation, bounded output and a deadline; a missing or
    // disallowed ffprobe stays `encoder_unavailable`, every
    // other probe rejection stays `encoder_failed` naming
    // its stable reason.
    let probe_failure = |r: ProviderRejection| {
        let code = if matches!(r.reason, PROVIDER_NOT_FOUND | PROVIDER_NOT_ALLOWED) {
            ENCODER_UNAVAILABLE
        } else {
            ENCODER_FAILED
        };
        EncodeError::plain(code, format!("[{}] {}", r.reason, r.detail))
    };
    let provider = probe_provider(FFPROBE_PROGRAM).map_err(probe_failure)?;
    provider.check_unchanged().map_err(probe_failure)?;
    let movie_arg = movie.to_string_lossy().into_owned();
    let output = run_bounded_output(
        provider.path(),
        &[
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,avg_frame_rate,r_frame_rate,nb_frames,duration",
            "-of",
            "json",
            &movie_arg,
        ],
        PROBE_MAX_OUTPUT_BYTES,
        PROBE_TIMEOUT,
    )
    .map_err(probe_failure)?;
    if !output.status.success() {
        return Err(EncodeError::plain(
            ENCODER_FAILED,
            format!(
                "probing {} failed with {}; no video stream was read",
                movie.display(),
                output.status
            ),
        ));
    }
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|e| {
        EncodeError::plain(
            ENCODER_FAILED,
            format!(
                "the ffprobe report for {} did not parse: {e}",
                movie.display()
            ),
        )
    })?;
    let stream = doc
        .get("streams")
        .and_then(|streams| streams.as_array())
        .and_then(|streams| streams.first())
        .ok_or_else(|| {
            EncodeError::plain(
                ENCODER_FAILED,
                format!("{} carries no video stream", movie.display()),
            )
        })?;
    // ffprobe reports dimensions as JSON numbers and the
    // rate/count/duration as strings; read both shapes.
    let text = |key: &str| -> String {
        match stream.get(key) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            _ => String::new(),
        }
    };
    let width: u32 = text("width").parse().map_err(|_| {
        EncodeError::plain(
            ENCODER_FAILED,
            format!("{} declares no readable width", movie.display()),
        )
    })?;
    let height: u32 = text("height").parse().map_err(|_| {
        EncodeError::plain(
            ENCODER_FAILED,
            format!("{} declares no readable height", movie.display()),
        )
    })?;
    let (fps_num, fps_den) = parse_rate(&text("avg_frame_rate"))
        .or_else(|| parse_rate(&text("r_frame_rate")))
        .ok_or_else(|| {
            EncodeError::plain(
                ENCODER_FAILED,
                format!("{} declares no readable frame rate", movie.display()),
            )
        })?;
    Ok(MovieProbe {
        width,
        height,
        fps_num,
        fps_den,
        frames: text("nb_frames").parse().ok(),
        duration_s: text("duration").parse().ok(),
    })
}

/// Observed counters of one bounded decode stream: frames
/// delivered to the consumer, raw RGBA bytes streamed, the
/// peak frames in flight (one reusable buffer, so the peak
/// is 1 from the first frame on), the peak resident bytes
/// (that buffer plus the fixed [`STREAM_READER_CAPACITY`]),
/// and the wall-clock milliseconds the stream ran. The peak
/// is a declared bound, identical at any duration: only
/// `bytes_decoded` grows with the movie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StreamStats {
    /// Frames delivered to the consumer callback.
    pub frames_decoded: u64,
    /// Tight RGBA bytes streamed for those frames.
    pub bytes_decoded: u64,
    /// Peak decoded frames resident at once (the bound is 1).
    pub peak_in_flight_frames: u64,
    /// Peak resident bytes: one frame buffer plus the fixed
    /// reader capacity, at any duration.
    pub peak_resident_bytes: u64,
    /// Wall-clock time of the stream, in milliseconds.
    pub elapsed_ms: u64,
}

/// Outcome of [`stream_decode_frames`]: the observed counters
/// always stand (also under failure, so a rejection report
/// still carries the bounded-streaming evidence), beside the
/// failure when the stream did not end cleanly.
#[derive(Clone, Debug)]
pub struct StreamOutcome {
    /// Observed stream counters.
    pub stats: StreamStats,
    /// The stream failure, when it did not end cleanly.
    pub error: Option<EncodeError>,
}

struct ChildGuard(Option<Child>);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        // Cleanup on every exit path: a still-running decoder
        // is killed and reaped, never left behind.
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Fills `buf` from `reader` until full or end of stream and
/// returns the byte count (0 only at a clean end of stream at
/// a frame boundary).
fn read_frame_into(reader: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut got = 0usize;
    while got < buf.len() {
        match reader.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// Streams the frames of `movie` through the external ffmpeg
/// decoder to tight RGBA at `width`x`height`, one frame at a
/// time, invoking `on_frame(index, rgba)` per frame in
/// presentation order (SAI-198). Memory is bounded by
/// construction: a single reusable frame buffer plus the
/// fixed [`STREAM_READER_CAPACITY`] reader buffer are ever
/// resident, whatever the movie's duration; the consumer
/// receives each frame only for the duration of its callback
/// and any evidence it keeps must be smaller than a frame
/// (digests, sampled pixels, counters).
///
/// The stream carries a total `deadline`: once it passes,
/// the decoder child is killed and cleaned up and the
/// outcome carries `decode_deadline_exceeded`. At most
/// `max_frames` frames are delivered; a further frame is
/// rejected (`extra_output`) the moment its first bytes
/// arrive, without draining or collecting the rest of the
/// movie. A stream ending mid-frame, or a decoder exiting
/// non-zero, is `truncated_stream`. The decoder child is
/// killed and reaped on every exit path, failure included.
pub fn stream_decode_frames<F>(
    movie: &Path,
    width: u32,
    height: u32,
    max_frames: u64,
    deadline: std::time::Duration,
    mut on_frame: F,
) -> StreamOutcome
where
    F: FnMut(u32, &[u8]) -> Result<(), EncodeError>,
{
    let started = std::time::Instant::now();
    let frame_bytes = width as usize * height as usize * 4;
    let mut stats = StreamStats {
        peak_resident_bytes: (frame_bytes + STREAM_READER_CAPACITY) as u64,
        ..StreamStats::default()
    };
    let fail = |stats: &mut StreamStats, error: EncodeError| StreamOutcome {
        stats: StreamStats {
            elapsed_ms: started.elapsed().as_millis() as u64,
            ..*stats
        },
        error: Some(error),
    };
    if frame_bytes == 0 {
        return fail(
            &mut stats,
            EncodeError::plain(
                INVALID_PROFILE,
                format!("stream frame size {width}x{height} is empty"),
            ),
        );
    }
    // SAI-211: the decoder launches from the one verified
    // provider identity for this operation, never a fresh
    // PATH lookup; a failed or replaced provider is
    // `encoder_unavailable` before any frame is read.
    let provider = match probe_provider(FFMPEG_PROGRAM) {
        Ok(provider) => provider,
        Err(rejection) => {
            return fail(&mut stats, rejection.to_encode_error());
        }
    };
    if let Err(rejection) = provider.check_unchanged() {
        return fail(&mut stats, rejection.to_encode_error());
    }
    let spawned = Command::new(provider.path())
        .args([
            "-v",
            "error",
            "-i",
            &movie.to_string_lossy(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let child = match spawned {
        Ok(child) => child,
        Err(e) => {
            return fail(
                &mut stats,
                EncodeError::plain(
                    ENCODER_UNAVAILABLE,
                    format!("could not start the external ffmpeg decoder: {e}"),
                ),
            );
        }
    };
    let mut guard = ChildGuard(Some(child));
    let Some(stdout) = guard.0.as_mut().and_then(|c| c.stdout.take()) else {
        return fail(
            &mut stats,
            EncodeError::plain(ENCODER_FAILED, "the decoder stdout is unavailable"),
        );
    };
    let mut reader = std::io::BufReader::with_capacity(STREAM_READER_CAPACITY, stdout);
    let mut buf = vec![0u8; frame_bytes];
    let mut index: u64 = 0;
    loop {
        if started.elapsed() > deadline {
            return fail(
                &mut stats,
                EncodeError::at(
                    DECODE_DEADLINE_EXCEEDED,
                    format!(
                        "decoding exceeded the total deadline of {} ms after {index} frames; the decoder was stopped",
                        deadline.as_millis()
                    ),
                    "frames.deadline",
                ),
            );
        }
        match read_frame_into(&mut reader, &mut buf) {
            Ok(0) => break,
            Ok(got) if got < frame_bytes => {
                return fail(
                    &mut stats,
                    EncodeError::at(
                        TRUNCATED_STREAM,
                        format!(
                            "the stream ended mid-frame at frame {index} ({got} of {frame_bytes} bytes); the movie is truncated"
                        ),
                        "frames.bytes",
                    ),
                );
            }
            Ok(_) => {}
            Err(e) => {
                return fail(
                    &mut stats,
                    EncodeError::plain(
                        ENCODER_FAILED,
                        format!("reading the decoded stream failed at frame {index}: {e}"),
                    ),
                );
            }
        }
        if index >= max_frames {
            return fail(
                &mut stats,
                EncodeError::at(
                    EXTRA_OUTPUT,
                    format!(
                        "frame {index} exceeds the declared bound of {max_frames} frames; rejected without collecting the rest of the movie"
                    ),
                    "frames.count",
                ),
            );
        }
        stats.peak_in_flight_frames = stats.peak_in_flight_frames.max(1);
        if let Err(error) = on_frame(index as u32, &buf) {
            return fail(&mut stats, error);
        }
        // The frame buffer is reused for the next frame: no
        // second frame is ever resident beside it.
        stats.frames_decoded += 1;
        stats.bytes_decoded += frame_bytes as u64;
        index += 1;
    }
    drop(reader);
    let mut child = guard.0.take().expect("child held by the guard");
    match child.wait() {
        Ok(status) if status.success() => StreamOutcome {
            stats: StreamStats {
                elapsed_ms: started.elapsed().as_millis() as u64,
                ..stats
            },
            error: None,
        },
        Ok(status) => fail(
            &mut stats,
            EncodeError::plain(
                TRUNCATED_STREAM,
                format!(
                    "the decoder exited with {status} after {index} clean frames; the movie is truncated"
                ),
            ),
        ),
        Err(e) => fail(
            &mut stats,
            EncodeError::plain(
                ENCODER_FAILED,
                format!("could not wait for the decoder: {e}"),
            ),
        ),
    }
}

/// Seconds since the Unix epoch, or 0 before it (SAI-212).
fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Fingerprint of the trusted provider file behind
/// `candidate` for `program` (SAI-212): the canonical path
/// and file identity captured without launching anything, or
/// `None` when the candidate does not resolve today. The
/// path enters only the hash; publishing the fingerprint
/// never publishes a host path.
pub fn provider_identity_fingerprint(program: &str, candidate: &Path) -> Option<String> {
    let (canonical, identity) = resolve_provider_candidate(program, candidate).ok()?;
    #[cfg(unix)]
    let device_inode = (identity.device, identity.inode);
    #[cfg(not(unix))]
    let device_inode = (0u64, 0u64);
    let basis = serde_json::json!([
        program,
        canonical.to_string_lossy(),
        identity.len,
        identity
            .modified
            .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs(), d.subsec_nanos())),
        device_inode,
    ]);
    Some(
        blake3::hash(basis.to_string().as_bytes())
            .to_hex()
            .to_string(),
    )
}

/// Cache key of one capability probe (SAI-212): capability
/// name, provider identity fingerprint, probe policy, build
/// revision, device identity and requested profile.
/// Changing any one
/// component yields a different key, so only the affected
/// capability is re-probed; every other cached entry stays a
/// warm hit. A `None` provider identity fingerprints the
/// absence itself, so a provider that appears later (or
/// disappears) invalidates exactly its own entries.
pub fn capability_fingerprint(
    capability: &str,
    provider_identity: Option<&str>,
    policy: &str,
    build_revision: &str,
    device: Option<&str>,
    profile: &str,
) -> String {
    let basis = serde_json::json!([
        "saiakera.capability-probe.v1",
        capability,
        provider_identity,
        policy,
        build_revision,
        device,
        profile,
    ]);
    blake3::hash(basis.to_string().as_bytes())
        .to_hex()
        .to_string()
}

/// Evidence of one capability probe (SAI-212), reusable
/// across consumers of one process through
/// [`CapabilityProbeCache`]. `resolved` keeps the verified
/// provider identity for the recheck on execution; it is
/// never serialized by the discovery view, which publishes
/// only the stable reason, scope and fingerprint — never a
/// host path or a credential. A failed probe is conclusive
/// evidence of absence (`present: false` with the stable
/// probe `reason`); `conclusive: false` means no probe ran
/// and the capability is unknown, which can never authorize
/// production.
#[derive(Clone, Debug)]
pub struct CapabilityEvidence {
    /// Registry capability name (`ffmpeg.libx264`, ...).
    pub capability: String,
    /// Requested profile the probe ran for (`default`, ...).
    pub profile: String,
    /// Whether the capability conclusively passed.
    pub present: bool,
    /// Whether a probe (or attestation) actually ran.
    pub conclusive: bool,
    /// Stable rejection reason when conclusively absent.
    pub reason: Option<&'static str>,
    /// Evidence scope (one of the `EVIDENCE_SCOPE_*` codes).
    pub scope: &'static str,
    /// Fingerprint binding provider, policy, build, device
    /// and profile for this evidence.
    pub fingerprint: String,
    /// Probe time, seconds since the Unix epoch.
    pub probed_unix_secs: u64,
    /// Completed bounded runs of the producing probe.
    pub runs: u32,
    /// Output bytes of the producing probe.
    pub output_bytes: usize,
    /// Verified provider identity for the on-execution
    /// recheck; never serialized.
    pub resolved: Option<ResolvedProvider>,
    program: String,
    candidate: PathBuf,
}

impl CapabilityEvidence {
    /// No evidence: nothing probed, capability unknown.
    pub fn absent(capability: &str, profile: &str, fingerprint: String) -> Self {
        Self {
            capability: capability.to_string(),
            profile: profile.to_string(),
            present: false,
            conclusive: false,
            reason: None,
            scope: EVIDENCE_SCOPE_NONE,
            fingerprint,
            probed_unix_secs: now_unix_secs(),
            runs: 0,
            output_bytes: 0,
            resolved: None,
            program: String::new(),
            candidate: PathBuf::new(),
        }
    }

    /// Caller-attested evidence (SAI-212), for capabilities
    /// no process probe of this build can settle — the
    /// qualified Bevy pass is the registry's example. The
    /// attestation is conclusive only as far as its caller:
    /// it still goes stale by time like probe evidence.
    pub fn attested(
        capability: &str,
        profile: &str,
        present: bool,
        reason: Option<&'static str>,
        fingerprint: String,
    ) -> Self {
        Self {
            capability: capability.to_string(),
            profile: profile.to_string(),
            present,
            conclusive: true,
            reason,
            scope: EVIDENCE_SCOPE_ATTESTED,
            fingerprint,
            probed_unix_secs: now_unix_secs(),
            runs: 0,
            output_bytes: 0,
            resolved: None,
            program: String::new(),
            candidate: PathBuf::new(),
        }
    }

    /// Whether this evidence is stale at `now_unix_secs`
    /// under `ttl_secs` (or timestamped in the future).
    pub fn is_stale(&self, now_unix_secs: u64, ttl_secs: u64) -> bool {
        self.probed_unix_secs > now_unix_secs.saturating_add(300)
            || now_unix_secs.saturating_sub(self.probed_unix_secs) > ttl_secs
    }

    /// Recheck on execution (SAI-212): a probed provider
    /// must still be the same file captured at probe time.
    /// Attested or absent evidence has no provider to
    /// recheck and passes; staleness is judged separately
    /// with [`Self::is_stale`].
    pub fn recheck(&self) -> Result<(), ProviderRejection> {
        match &self.resolved {
            Some(provider) => provider.check_unchanged(),
            None => Ok(()),
        }
    }

    /// Trusted program this evidence probed, when any.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Candidate path this evidence probed from, when any.
    /// Internal to the recheck and fingerprint paths; the
    /// discovery view never publishes it.
    pub fn candidate(&self) -> &Path {
        &self.candidate
    }
}

/// Cumulative counters of one [`CapabilityProbeCache`]
/// (SAI-212): cache hits served without launching anything,
/// misses that probed, and the completed runs and output
/// bytes those misses spent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeTotals {
    /// Answers served from a matching cached entry.
    pub hits: u64,
    /// Probes executed for a missing or mismatched entry.
    pub misses: u64,
    /// Completed bounded runs across the misses.
    pub runs: u32,
    /// Output bytes across the misses.
    pub output_bytes: usize,
}

#[derive(Default)]
struct CapabilityCacheState {
    entries: std::collections::HashMap<String, CapabilityEvidence>,
    totals: ProbeTotals,
}

/// Process-local reuse of capability probe results
/// (SAI-212): the first consumer to ask for a capability
/// pays the bounded probe; every later consumer in the same
/// process with a matching fingerprint reuses the evidence
/// and launches nothing. The fingerprint binds provider
/// identity, [`CAPABILITY_PROBE_POLICY`], build revision,
/// device and requested profile, so a change in any of them
/// re-probes exactly the affected capability. Nothing is
/// installed implicitly and no process runs per frame: the
/// probe runs once per fingerprint per process.
#[derive(Default)]
pub struct CapabilityProbeCache {
    state: std::sync::Mutex<CapabilityCacheState>,
}

impl CapabilityProbeCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cumulative cold/warm counters of this cache.
    pub fn totals(&self) -> ProbeTotals {
        self.state.lock().expect("capability cache lock").totals
    }

    /// Cached evidence for `fingerprint`, when present.
    pub fn get(&self, fingerprint: &str) -> Option<CapabilityEvidence> {
        self.state
            .lock()
            .expect("capability cache lock")
            .entries
            .get(fingerprint)
            .cloned()
    }

    /// Store caller-attested evidence under its own
    /// fingerprint (SAI-212); does not touch the probe
    /// counters, because no process ran.
    pub fn put(&self, evidence: CapabilityEvidence) {
        let key = evidence.fingerprint.clone();
        self.state
            .lock()
            .expect("capability cache lock")
            .entries
            .insert(key, evidence);
    }

    fn claim(&self, fingerprint: &str) -> Option<CapabilityEvidence> {
        let mut state = self.state.lock().expect("capability cache lock");
        let hit = state.entries.get(fingerprint).cloned();
        if let Some(hit) = hit {
            state.totals.hits += 1;
            return Some(hit);
        }
        state.totals.misses += 1;
        None
    }

    fn store(&self, evidence: CapabilityEvidence, runs: u32, output_bytes: usize) {
        let key = evidence.fingerprint.clone();
        let mut state = self.state.lock().expect("capability cache lock");
        state.totals.runs += runs;
        state.totals.output_bytes += output_bytes;
        state.entries.insert(key, evidence);
    }

    /// Evidence for the exact `encoder` listing on the
    /// ffmpeg at `candidate`, probing cold on a fingerprint
    /// miss and reusing the matching entry warm. The boolean
    /// is the hit flag; the evidence carries the producing
    /// probe's own run and byte counts either way.
    pub fn encoder_evidence(
        &self,
        capability: &str,
        encoder: &str,
        candidate: &Path,
        profile: &str,
    ) -> (CapabilityEvidence, bool) {
        let identity = provider_identity_fingerprint(FFMPEG_PROGRAM, candidate);
        let fingerprint = capability_fingerprint(
            capability,
            identity.as_deref(),
            CAPABILITY_PROBE_POLICY,
            crate::discovery::BUILD_REVISION,
            None,
            profile,
        );
        if let Some(hit) = self.claim(&fingerprint) {
            return (hit, true);
        }
        let (facts, (runs, output_bytes)) = probe_encoder_facts_counted_at(encoder, candidate);
        let present = facts.listed && facts.resolved.is_some();
        let evidence = CapabilityEvidence {
            capability: capability.to_string(),
            profile: profile.to_string(),
            present,
            conclusive: true,
            reason: facts.reason,
            scope: if present {
                EVIDENCE_SCOPE_LISTED
            } else {
                EVIDENCE_SCOPE_NONE
            },
            fingerprint: fingerprint.clone(),
            probed_unix_secs: now_unix_secs(),
            runs,
            output_bytes,
            resolved: facts.resolved,
            program: FFMPEG_PROGRAM.to_string(),
            candidate: candidate.to_path_buf(),
        };
        self.store(evidence.clone(), runs, output_bytes);
        (evidence, false)
    }

    /// Evidence for the trusted verifier `program` itself
    /// (SAI-212), probing cold on a fingerprint miss with
    /// the same reuse contract as [`Self::encoder_evidence`].
    pub fn provider_evidence(
        &self,
        capability: &str,
        program: &str,
        candidate: &Path,
        profile: &str,
    ) -> (CapabilityEvidence, bool) {
        let identity = provider_identity_fingerprint(program, candidate);
        let fingerprint = capability_fingerprint(
            capability,
            identity.as_deref(),
            CAPABILITY_PROBE_POLICY,
            crate::discovery::BUILD_REVISION,
            None,
            profile,
        );
        if let Some(hit) = self.claim(&fingerprint) {
            return (hit, true);
        }
        let (facts, (runs, output_bytes)) = probe_provider_facts_counted_at(program, candidate);
        let present = facts.resolved.is_some();
        let evidence = CapabilityEvidence {
            capability: capability.to_string(),
            profile: profile.to_string(),
            present,
            conclusive: true,
            reason: facts.reason,
            scope: if present {
                EVIDENCE_SCOPE_PROVIDER
            } else {
                EVIDENCE_SCOPE_NONE
            },
            fingerprint: fingerprint.clone(),
            probed_unix_secs: now_unix_secs(),
            runs,
            output_bytes,
            resolved: facts.resolved,
            program: program.to_string(),
            candidate: candidate.to_path_buf(),
        };
        self.store(evidence.clone(), runs, output_bytes);
        (evidence, false)
    }
}

/// The process-shared capability cache (SAI-212): every
/// consumer of one process — CLI library calls, the MCP
/// stdio session, an embedding host — reuses the same
/// matching probe evidence instead of re-launching providers.
pub fn shared_capability_cache() -> &'static CapabilityProbeCache {
    static CACHE: std::sync::OnceLock<CapabilityProbeCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(CapabilityProbeCache::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static STUB_SEQ: AtomicU32 = AtomicU32::new(0);

    fn stub_dir(name: &str) -> PathBuf {
        let n = STUB_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("sai211-probe-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn write_provider(dir: &Path, program: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(program);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn version_identity_requires_the_providers_own_complete_line() {
        assert_eq!(
            parse_provider_version_line(
                "ffmpeg",
                b"ffmpeg version 9.9.9-stub Copyright\nbuilt with gcc\n",
                b""
            )
            .as_deref(),
            Some("ffmpeg version 9.9.9-stub Copyright")
        );
        assert!(
            parse_provider_version_line("ffmpeg", b"", b"ffprobe version 9.9.9\n").is_none(),
            "another program identity never counts"
        );
        assert!(
            parse_provider_version_line("ffmpeg", b"ffmpeg 9.9.9\n", b"").is_none(),
            "the version word is part of the identity"
        );
        assert!(
            parse_provider_version_line("ffmpeg", b"ffmpeg version 9.9.9", b"").is_none(),
            "an unterminated line is truncated, not an identity"
        );
        assert!(parse_provider_version_line("ffmpeg", b"", b"").is_none());
        let stderr_line =
            parse_provider_version_line("ffprobe", b"", b"ffprobe version 9.9.9-stub Copyright\n");
        assert_eq!(
            stderr_line.as_deref(),
            Some("ffprobe version 9.9.9-stub Copyright")
        );
    }

    #[test]
    fn encoder_listing_counts_only_the_exact_name_field() {
        let listing = "Encoders:\n \
                       V..... = Video (the libx264 encoder family)\n \
                       V....D libx264rgb RGB variant of libx264\n \
                       A..... description mentioning libx264 here\n \
                       ------\n";
        assert!(
            !encoder_listed_exact(listing, "libx264"),
            "descriptions and longer names never list the encoder"
        );
        assert!(encoder_listed_exact(listing, "libx264rgb"));
        let exact = format!("{listing} V....D libx264 libx264 H.264 / AVC\n");
        assert!(encoder_listed_exact(&exact, "libx264"));
        assert_eq!(
            parse_encoder_listing(&exact),
            vec![
                "libx264rgb".to_string(),
                "description".to_string(),
                "libx264".to_string()
            ]
        );
    }

    #[test]
    fn movie_inspect_parsers_read_declared_facts() {
        let json = r#"{"streams":[{"codec_name":"h264","width":64,"height":64,"pix_fmt":"yuv420p","nb_read_frames":"12"}],"format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2"}}"#;
        let facts = parse_movie_inspect_json(json).expect("ffprobe facts parse");
        assert_eq!(facts.codec_name.as_deref(), Some("h264"));
        assert_eq!(facts.pixel_format.as_deref(), Some("yuv420p"));
        assert_eq!(facts.width, Some(64));
        assert_eq!(facts.frames_decoded, Some(12));
        assert!(facts.format_name.unwrap().contains("mp4"));

        let banner = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'guide.mp4':\n\
                      Stream #0:0(und): Video: h264 (High) (dcb), yuv420p(tv, progressive), 64x64 [SAR 1:1 DAR 1:1], 24 fps, 24 tbr, 12k tbn\n";
        let facts = parse_ffmpeg_banner(banner).expect("banner facts parse");
        assert!(facts.format_name.unwrap().contains("mp4"));
        assert_eq!(facts.codec_name.as_deref(), Some("h264"));
        assert_eq!(facts.pixel_format.as_deref(), Some("yuv420p"));
        assert_eq!((facts.width, facts.height), (Some(64), Some(64)));
    }

    /// SAI-211 first check: a plausible version with exit 7
    /// is rejected with the stable exit reason.
    #[cfg(unix)]
    #[test]
    fn probe_rejects_failed_exit_despite_plausible_version() {
        let dir = stub_dir("exit7");
        let stub = write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\necho \"ffmpeg version 9.9.9-stub Copyright (c) test\"; exit 7\n",
        );
        let rejection = probe_provider_at("ffmpeg", &stub).unwrap_err();
        assert_eq!(rejection.reason, PROVIDER_EXIT_FAILED, "{rejection}");
        let facts = probe_provider_facts_at("ffmpeg", &stub);
        assert_eq!(facts.reason, Some(PROVIDER_EXIT_FAILED));
        assert!(facts.version_line.is_none());
        assert!(facts.resolved.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn probe_rejects_missing_malformed_truncated_excessive_and_timeout() {
        let dir = stub_dir("reasons");
        let stub = dir.join("ffmpeg");
        let probe = |max_bytes: usize, timeout: std::time::Duration| {
            let rejection =
                probe_provider_with_limits("ffmpeg", &stub, max_bytes, timeout, None).unwrap_err();
            assert!(
                rejection.reason != PROVIDER_UNUSABLE,
                "unexpectedly unusable: {}",
                rejection.detail
            );
            rejection.reason
        };
        // Missing output.
        write_provider(&dir, "ffmpeg", "#!/bin/sh\nexit 0\n");
        assert_eq!(
            probe(PROBE_MAX_OUTPUT_BYTES, PROBE_TIMEOUT),
            PROVIDER_OUTPUT_MISSING
        );
        // Malformed (not UTF-8).
        write_provider(&dir, "ffmpeg", "#!/bin/sh\nprintf '\\377\\376\\n'\n");
        assert_eq!(
            probe(PROBE_MAX_OUTPUT_BYTES, PROBE_TIMEOUT),
            PROVIDER_OUTPUT_MALFORMED
        );
        // Identity mismatch on a complete line.
        write_provider(&dir, "ffmpeg", "#!/bin/sh\necho \"hello version 1\"\n");
        assert_eq!(
            probe(PROBE_MAX_OUTPUT_BYTES, PROBE_TIMEOUT),
            PROVIDER_IDENTITY_MISMATCH
        );
        // Truncated: no newline terminates the line.
        write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\nprintf \"ffmpeg version 9.9.9-stub\"",
        );
        assert_eq!(
            probe(PROBE_MAX_OUTPUT_BYTES, PROBE_TIMEOUT),
            PROVIDER_OUTPUT_TRUNCATED
        );
        // Excessive under a small injected bound.
        write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\ni=0; while [ $i -lt 200 ]; do printf x; i=$((i+1)); done; echo\n",
        );
        assert_eq!(probe(64, PROBE_TIMEOUT), PROVIDER_OUTPUT_EXCESSIVE);
        // Timeout under a short injected deadline (the child
        // is killed and reaped by the probe).
        write_provider(&dir, "ffmpeg", "#!/bin/sh\nsleep 1\n");
        assert_eq!(
            probe(
                PROBE_MAX_OUTPUT_BYTES,
                std::time::Duration::from_millis(100)
            ),
            PROVIDER_TIMEOUT
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn probe_rejects_disallowed_name_before_launch_and_detects_replacement() {
        let dir = stub_dir("allowed");
        let marker = dir.join("launched");
        let stub = write_provider(
            &dir,
            "notffmpeg",
            &format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", marker.display()),
        );
        let rejection = probe_provider_at("ffmpeg", &stub).unwrap_err();
        assert_eq!(rejection.reason, PROVIDER_NOT_ALLOWED, "{rejection}");
        assert!(!marker.exists(), "disallowed provider was launched");
        assert_eq!(
            probe_provider("evil-provider").unwrap_err().reason,
            PROVIDER_NOT_ALLOWED
        );
        // A verified provider replaced on disk fails closed.
        let good = write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\necho \"ffmpeg version 9.9.9-stub Copyright\"\n",
        );
        let provider = probe_provider_at("ffmpeg", &good).expect("provider verifies");
        provider.check_unchanged().expect("unchanged so far");
        std::fs::write(
            &good,
            "#!/bin/sh\nexit 9 # replaced with different length\n",
        )
        .unwrap();
        assert_eq!(
            provider.check_unchanged().unwrap_err().reason,
            PROVIDER_REPLACED
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn encoder_probe_distinguishes_descriptive_and_longer_names() {
        let dir = stub_dir("listing");
        let stub = write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V..... = Video (the libx264 encoder family)\\n V....D libx264rgb RGB variant\\n\"; exit 0;; \
             esac; done\n\
             exit 3\n",
        );
        let facts = probe_encoder_facts_at("libx264", &stub);
        assert!(!facts.listed);
        assert_eq!(facts.reason, Some(ENCODER_NOT_LISTED), "{facts:?}");
        assert!(facts.resolved.is_none());
        // The exact name under the same identity passes.
        write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V....D libx264 libx264 H.264\\n\"; exit 0;; \
             esac; done\n\
             exit 3\n",
        );
        let facts = probe_encoder_facts_at("libx264", &stub);
        assert!(facts.listed, "{facts:?}");
        assert_eq!(facts.reason, None);
        assert!(facts.resolved.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn synthetic_verification_needs_a_real_encode_and_decode() {
        // Listing passes, encode fails: no pass.
        let dir = stub_dir("synthetic-fake");
        let stub = write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V....D libx264 libx264 H.264\\n\"; exit 0;; \
             esac; done\n\
             cat >/dev/null; exit 3\n",
        );
        let provider = probe_encoder_facts_at("libx264", &stub)
            .resolved
            .expect("listing passes");
        let outcome = verify_synthetic_guide(&provider, None, &dir.join("guide.mp4"));
        assert!(!outcome.passed, "{outcome:?}");
        assert_eq!(outcome.reason, Some(PROVIDER_ENCODE_FAILED));
        assert!(outcome.frames_decoded.is_none());
        let _ = std::fs::remove_dir_all(&dir);
        // Real provider, when present: the tiny synthetic
        // guide verifies end to end.
        let real = probe_encoder_facts("libx264");
        let Some(real_provider) = real.resolved else {
            eprintln!(
                "NOT_RUN synthetic_verification: ffmpeg/libx264 unavailable ({})",
                real.detail
            );
            return;
        };
        let ffprobe = probe_provider("ffprobe").ok();
        let dir = stub_dir("synthetic-real");
        let outcome =
            verify_synthetic_guide(&real_provider, ffprobe.as_ref(), &dir.join("guide.mp4"));
        assert!(outcome.passed, "{outcome:?}: {}", outcome.detail);
        assert_eq!(outcome.frames_decoded, Some(SYNTHETIC_GUIDE_FRAMES));
        assert_eq!(outcome.pixel_format.as_deref(), Some("yuv420p"));
        assert_eq!(outcome.codec_name.as_deref(), Some("h264"));
        assert!(outcome.format_name.unwrap_or_default().contains("mp4"));
        assert_eq!(outcome.independent, ffprobe.is_some());
        assert_eq!(
            outcome.verifier.as_deref(),
            Some(if ffprobe.is_some() {
                "ffprobe"
            } else {
                "ffmpeg"
            })
        );
        assert!(dir.join("guide.mp4").exists(), "caller owns removal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SAI-216: the rgb-master and AAC synthetic verifiers
    /// pass only on a real encode+inspect through a real
    /// provider, and fail closed on a stub that lists well
    /// but cannot encode.
    #[cfg(unix)]
    #[test]
    fn sai216_rgb_and_aac_verifiers_need_real_encodes() {
        let dir = stub_dir("sai216-synthetic-fake");
        let stub = write_provider(
            &dir,
            "ffmpeg",
            "#!/bin/sh\n\
             for a in \"$@\"; do case \"$a\" in \
             -version) echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \
             -encoders) printf \"Encoders:\\n V....D libx264rgb libx264rgb RGB\\n A....D aac AAC\\n\"; exit 0;; \
             esac; done\n\
             cat >/dev/null; exit 3\n",
        );
        let provider = probe_encoder_facts_at("libx264rgb", &stub)
            .resolved
            .expect("listing passes");
        let rgb = verify_synthetic_rgb_master(&provider, None, &dir.join("rgb.mp4"));
        assert!(!rgb.passed, "{rgb:?}");
        assert_eq!(rgb.reason, Some(PROVIDER_ENCODE_FAILED));
        let aac = verify_synthetic_aac(&provider, None, &dir.join("tone.m4a"));
        assert!(!aac.passed, "{aac:?}");
        assert!(matches!(
            aac.reason,
            Some(PROVIDER_ENCODE_FAILED | VERIFICATION_FAILED)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        // Real provider, when present and listing both
        // encoders: both verifiers pass end to end.
        let rgb_facts = probe_encoder_facts("libx264rgb");
        let aac_facts = probe_encoder_facts("aac");
        let (Some(rgb_provider), Some(aac_provider)) = (rgb_facts.resolved, aac_facts.resolved)
        else {
            eprintln!("NOT_RUN sai216_rgb_aac: libx264rgb/aac unavailable on PATH");
            return;
        };
        let ffprobe = probe_provider("ffprobe").ok();
        let dir = stub_dir("sai216-synthetic-real");
        let rgb =
            verify_synthetic_rgb_master(&rgb_provider, ffprobe.as_ref(), &dir.join("rgb.mp4"));
        assert!(rgb.passed, "{rgb:?}: {}", rgb.detail);
        assert_eq!(rgb.codec_name.as_deref(), Some("h264"));
        assert_eq!(rgb.frames_decoded, Some(SYNTHETIC_GUIDE_FRAMES));
        assert!(matches!(
            rgb.pixel_format.as_deref(),
            Some("gbrp" | "rgb24")
        ));
        let aac = verify_synthetic_aac(&aac_provider, ffprobe.as_ref(), &dir.join("tone.m4a"));
        assert!(aac.passed, "{aac:?}: {}", aac.detail);
        assert_eq!(aac.codec_name.as_deref(), Some("aac"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn counting_stub(dir: &Path, marker: &Path, listing: &str) -> PathBuf {
        let bump = format!(
            "c=$(cat \"{}\" 2>/dev/null || echo 0); echo $((c+1)) > \"{}\"; ",
            marker.display(),
            marker.display()
        );
        write_provider(
            dir,
            "ffmpeg",
            &format!(
                "#!/bin/sh\n\
                 for a in \"$@\"; do case \"$a\" in \\\n                 -version) {bump} echo \"ffmpeg version 9.9.9-stub Copyright\"; exit 0;; \\\n                 -encoders) {bump} printf \"{listing}\"; exit 0;; \\\n                 esac; done\n\
                 exit 3\n"
            ),
        )
    }

    #[cfg(unix)]
    #[test]
    fn capability_cache_counts_cold_and_warm_and_invalidates_targeted() {
        // SAI-212 FIRST CHECK at the probe layer: the stub
        // lists only the ordinary `libx264`; the RGB master
        // encoder name is absent under its exact name.
        let dir = stub_dir("capability-cache");
        let marker = dir.join("launched");
        let stub = counting_stub(
            &dir,
            &marker,
            "Encoders:\\n V....D libx264 libx264 H.264\\n",
        );
        let cache = CapabilityProbeCache::new();
        let launched = |marker: &Path| {
            std::fs::read_to_string(marker)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
                .unwrap_or(0)
        };
        // Cold: one miss, two completed runs, marker = 2.
        let (ordinary, hit) = cache.encoder_evidence("ffmpeg.libx264", "libx264", &stub, "default");
        assert!(!hit, "first ask probes cold");
        assert!(ordinary.present && ordinary.conclusive, "{ordinary:?}");
        assert_eq!(ordinary.reason, None);
        assert_eq!(ordinary.runs, 2, "version plus encoders: {ordinary:?}");
        assert!(ordinary.output_bytes > 0);
        assert_eq!(launched(&marker), 2);
        let totals = cache.totals();
        assert_eq!(
            (totals.hits, totals.misses, totals.runs),
            (0, 1, 2),
            "{totals:?}"
        );
        assert_eq!(totals.output_bytes, ordinary.output_bytes);
        // Warm: same fingerprint reuses, launching nothing.
        let (again, hit) = cache.encoder_evidence("ffmpeg.libx264", "libx264", &stub, "default");
        assert!(hit, "matching fingerprint reuses across consumers");
        assert_eq!(again.fingerprint, ordinary.fingerprint);
        assert_eq!(launched(&marker), 2, "warm hit launches no process");
        assert_eq!(cache.totals().hits, 1);
        assert_eq!(cache.totals().runs, 2, "warm hit spends no runs");
        // Targeted invalidation: the rgb-master profile is a
        // different fingerprint and probes cold, conclusively
        // absent with the stable reason; the ordinary entry
        // stays warm afterwards.
        let (rgb, hit) =
            cache.encoder_evidence("ffmpeg.libx264rgb", "libx264rgb", &stub, "rgb-master");
        assert!(!hit, "changed profile invalidates its own entry");
        assert!(!rgb.present && rgb.conclusive, "{rgb:?}");
        assert_eq!(rgb.reason, Some(ENCODER_NOT_LISTED));
        assert_eq!(launched(&marker), 4);
        let (_, hit) = cache.encoder_evidence("ffmpeg.libx264", "libx264", &stub, "default");
        assert!(hit, "unrelated entry survives targeted invalidation");
        assert_eq!(launched(&marker), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn capability_evidence_recheck_detects_provider_replacement() {
        let dir = stub_dir("capability-recheck");
        let marker = dir.join("launched");
        let stub = counting_stub(
            &dir,
            &marker,
            "Encoders:\\n V....D libx264 libx264 H.264\\n",
        );
        let cache = CapabilityProbeCache::new();
        let (evidence, _) = cache.encoder_evidence("ffmpeg.libx264", "libx264", &stub, "default");
        assert!(evidence.present, "{evidence:?}");
        evidence.recheck().expect("fresh evidence rechecks clean");
        let before = provider_identity_fingerprint(FFMPEG_PROGRAM, &stub).expect("stub resolves");
        std::fs::write(&stub, "#!/bin/sh\nexit 9 # replaced, different length\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&stub).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&stub, perms).unwrap();
        }
        assert_eq!(
            evidence.recheck().unwrap_err().reason,
            PROVIDER_REPLACED,
            "replaced provider fails the on-execution recheck closed"
        );
        let after =
            provider_identity_fingerprint(FFMPEG_PROGRAM, &stub).expect("stub still resolves");
        assert_ne!(before, after, "identity fingerprint tracks the replacement");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capability_fingerprint_binds_provider_policy_build_device_profile() {
        let base = capability_fingerprint(
            "ffmpeg.libx264",
            Some("provider-1"),
            CAPABILITY_PROBE_POLICY,
            "rev-1",
            None,
            "default",
        );
        assert_eq!(base.len(), 64);
        for changed in [
            capability_fingerprint(
                "ffmpeg.libx264",
                Some("provider-2"),
                CAPABILITY_PROBE_POLICY,
                "rev-1",
                None,
                "default",
            ),
            capability_fingerprint(
                "ffmpeg.libx264",
                None,
                CAPABILITY_PROBE_POLICY,
                "rev-1",
                None,
                "default",
            ),
            capability_fingerprint(
                "ffmpeg.aac",
                Some("provider-1"),
                CAPABILITY_PROBE_POLICY,
                "rev-1",
                None,
                "default",
            ),
            capability_fingerprint(
                "ffmpeg.libx264",
                Some("provider-1"),
                "other-policy",
                "rev-1",
                None,
                "default",
            ),
            capability_fingerprint(
                "ffmpeg.libx264",
                Some("provider-1"),
                CAPABILITY_PROBE_POLICY,
                "rev-2",
                None,
                "default",
            ),
            capability_fingerprint(
                "ffmpeg.libx264",
                Some("provider-1"),
                CAPABILITY_PROBE_POLICY,
                "rev-1",
                Some("gpu-device-1"),
                "default",
            ),
            capability_fingerprint(
                "ffmpeg.libx264",
                Some("provider-1"),
                CAPABILITY_PROBE_POLICY,
                "rev-1",
                None,
                "rgb-master",
            ),
        ] {
            assert_ne!(changed, base, "every component enters the fingerprint");
        }
    }

    #[test]
    fn profile_digest_binds_range_profile_and_encoder() {
        let base = EncodeProfile::h264_broadcast_24();
        base.validate().unwrap();
        let digest = base.digest();
        assert_eq!(digest.len(), 64);
        let mut changed_range = base.clone();
        changed_range.range = ColorRange::Full;
        assert_ne!(changed_range.digest(), digest, "range enters the digest");
        let mut changed_encoder = base.clone();
        changed_encoder.encoder = "libopenh264".to_string();
        assert_ne!(
            changed_encoder.digest(),
            digest,
            "encoder enters the digest"
        );
        let mut changed_crf = base.clone();
        changed_crf.crf = 28;
        assert_ne!(changed_crf.digest(), digest, "quality enters the digest");
        let mut changed_size = base.clone();
        changed_size.width = 640;
        assert_ne!(changed_size.digest(), digest, "dimensions enter the digest");
        assert_ne!(changed_range.backend_name(), base.backend_name());
        assert!(base.backend_name().starts_with(ENCODE_BACKEND_PREFIX));
    }

    #[test]
    fn odd_dimensions_are_refused_for_420_but_admitted_for_rgba() {
        let mut odd = EncodeProfile::h264_broadcast_24();
        odd.width = 577;
        let err = odd.validate().unwrap_err();
        assert_eq!(err.code, INVALID_PROFILE);
        assert_eq!(err.path.as_deref(), Some("profile.pixel_format"));
        odd.pixel_format = PixelFormat::Rgba8;
        odd.validate().unwrap();
    }

    #[test]
    fn padded_rows_at_width_577_strip_before_encode() {
        // Width 577: tight row 2308 bytes, padded row 2560.
        assert_eq!(padded_row_bytes(577), 2560);
        assert_eq!(padded_row_bytes(576), 2304);
        let (width, height) = (577_u32, 3_u32);
        let padded_row = padded_row_bytes(width);
        let tight_row = width as usize * 4;
        let mut padded = vec![0xEE_u8; padded_row * height as usize];
        for row in 0..height as usize {
            for col in 0..tight_row {
                padded[row * padded_row + col] = ((row * tight_row + col) % 251) as u8;
            }
        }
        let tight = strip_padded_rows(&padded, width, height, padded_row).unwrap();
        assert_eq!(tight.len(), tight_row * height as usize);
        for row in 0..height as usize {
            assert_eq!(
                &tight[row * tight_row..(row + 1) * tight_row],
                &padded[row * padded_row..row * padded_row + tight_row],
                "row {row} survives stripping byte for byte"
            );
        }
        // A short buffer is refused, never truncated into shift.
        let err =
            strip_padded_rows(&padded[..padded.len() - 1], width, height, padded_row).unwrap_err();
        assert_eq!(err.code, PADDED_BUFFER_MISMATCH);
    }

    #[test]
    fn three_slots_never_admit_a_fourth_frame_for_a_slow_consumer() {
        let pool = ReadbackSlots::new(3, 300);
        let _a = pool.try_acquire(100).unwrap();
        let _b = pool.try_acquire(100).unwrap();
        let _c = pool.try_acquire(100).unwrap();
        let err = pool.try_acquire(100).unwrap_err();
        assert_eq!(err.code, READBACK_SLOTS_FULL);
        let stats = pool.stats();
        assert_eq!(stats.resident, 3);
        assert_eq!(
            stats.peak_resident, 3,
            "peak stops at the bound, never above"
        );
        assert_eq!(stats.peak_bytes, 300);
        drop(_a);
        assert_eq!(pool.stats().resident, 2);
        let _d = pool.try_acquire(100).unwrap();
        assert_eq!(pool.stats().peak_resident, 3);
        assert_eq!(pool.stats().admitted, 4);
        // The byte bound refuses independently of the slot count.
        let bytes_pool = ReadbackSlots::new(8, 150);
        let _x = bytes_pool.try_acquire(100).unwrap();
        let err = bytes_pool.try_acquire(100).unwrap_err();
        assert_eq!(err.code, READBACK_BYTES_EXCEEDED);
    }

    #[test]
    fn out_of_order_completions_reassemble_without_duplicates_or_gaps() {
        let mut reassembler: Reassembler<&str> = Reassembler::new(5);
        assert!(reassembler.push(2, "c").unwrap().is_empty());
        assert_eq!(reassembler.push(0, "a").unwrap(), vec![(0, "a")]);
        assert!(reassembler.push(4, "e").unwrap().is_empty());
        assert_eq!(reassembler.push(1, "b").unwrap(), vec![(1, "b"), (2, "c")]);
        assert_eq!(reassembler.push(3, "d").unwrap(), vec![(3, "d"), (4, "e")]);
        reassembler.finish().unwrap();
        // A repeated completion is a duplicate, never a second delivery.
        let err = reassembler.push(3, "d-again").unwrap_err();
        assert_eq!(err.code, DUPLICATE_FRAME);
        // A hole at finish is a gap naming the first missing sequence.
        let mut holed: Reassembler<u32> = Reassembler::new(3);
        holed.push(0, 10).unwrap();
        holed.push(2, 30).unwrap();
        let err = holed.finish().unwrap_err();
        assert_eq!(err.code, FRAME_GAP);
        assert!(err.message.contains("first missing sequence is 1"));
    }

    #[test]
    fn software_devices_are_rejected_and_hardware_admitted() {
        let cpu = DeviceInfo {
            name: "llvmpipe (LLVM 23.1.5, 256 bits)".to_string(),
            device_type: "Cpu".to_string(),
            driver: "llvmpipe".to_string(),
        };
        assert!(cpu.is_software());
        assert_eq!(
            assess_hardware_device(&cpu).unwrap_err().code,
            SOFTWARE_FALLBACK_REJECTED
        );
        let gpu = DeviceInfo {
            name: "NVIDIA GeForce RTX 4060 Ti".to_string(),
            device_type: "DiscreteGpu".to_string(),
            driver: "NVIDIA".to_string(),
        };
        assess_hardware_device(&gpu).unwrap();
    }

    #[test]
    fn encode_intention_binds_the_profile_into_the_job_backend() {
        let profile = EncodeProfile::h264_broadcast_24();
        let input = JobInput::Cinematic(crate::jobs::CinematicInput {
            frame: 0,
            count: 24,
            fps: 24,
            end_cm: 500,
        });
        let quota = Amount {
            amount_value: 24,
            unit: "frames".to_string(),
        };
        let intention = encode_intention(
            "sai178-encode",
            "director",
            "key-1",
            "rev-1",
            &profile,
            input,
            quota,
            "2027-06-30",
        );
        assert_eq!(intention.backend, profile.backend_name());
        assert_eq!(intention.input_digest, job_input_digest(&input));
        let mut other_profile = profile.clone();
        other_profile.range = ColorRange::Full;
        let other = encode_intention(
            "sai178-encode",
            "director",
            "key-1",
            "rev-1",
            &other_profile,
            input,
            Amount {
                amount_value: 24,
                unit: "frames".to_string(),
            },
            "2027-06-30",
        );
        assert_ne!(
            crate::jobs::job_id_for(&intention),
            crate::jobs::job_id_for(&other),
            "a changed profile derives a different job identity"
        );
    }
}
