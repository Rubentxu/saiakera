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
use crate::jobs::{JobError, JobIntention, RenderInput, input_digest};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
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
    input: RenderInput,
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
        input_digest: input_digest(&input),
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

/// Encoder facts discovered from the external ffmpeg: the
/// declared encoder name and the ffmpeg version line. The
/// encoder is an external executable found on `PATH`, never
/// a linked crate, so the portable build carries no codec
/// dependency and no library license enters the binary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncoderInfo {
    /// Declared encoder name found in `ffmpeg -encoders`.
    pub name: String,
    /// First line of `ffmpeg -version`.
    pub ffmpeg_version: String,
}

/// Discovers `encoder` in the external ffmpeg, if ffmpeg is
/// on `PATH` and lists it. `None` is an explicit absence the
/// caller must surface (`encoder_unavailable`), never a
/// reason to substitute a different encoder silently.
pub fn discover_encoder(encoder: &str) -> Option<EncoderInfo> {
    let listing = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()?;
    let listing = String::from_utf8_lossy(&listing.stdout);
    let found = listing
        .lines()
        .any(|line| line.split_whitespace().any(|token| token == encoder));
    if !found {
        return None;
    }
    let version = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .ok()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    Some(EncoderInfo {
        name: encoder.to_string(),
        ffmpeg_version: version,
    })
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
        if discover_encoder(&profile.encoder).is_none() {
            return Err(EncodeError::at(
                ENCODER_UNAVAILABLE,
                format!(
                    "encoder `{}` was not discovered in the external ffmpeg",
                    profile.encoder
                ),
                "profile.encoder",
            ));
        }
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
        let mut child = Command::new("ffmpeg")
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
pub fn decode_all_frames(
    movie: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Vec<u8>>, EncodeError> {
    if discover_encoder("libx264").is_none()
        && Command::new("ffmpeg").arg("-version").output().is_err()
    {
        return Err(EncodeError::plain(
            ENCODER_UNAVAILABLE,
            "the external ffmpeg needed to decode was not discovered",
        ));
    }
    let input_path = temp_movie_path("headless-decode-input");
    std::fs::write(&input_path, movie).map_err(|e| {
        EncodeError::plain(
            ENCODER_FAILED,
            format!("could not stage the movie for decoding: {e}"),
        )
    })?;
    let output = Command::new("ffmpeg")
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let input = RenderInput {
            frame: 0,
            count: 24,
            fps: 24,
            end_cm: 500,
        };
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
        assert_eq!(intention.input_digest, input_digest(&input));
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
