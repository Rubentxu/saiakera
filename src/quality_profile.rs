//! Native quality-profile measurement (SAI-173): choose
//! between the two native profiles — the portable CPU
//! analysis path and the optional Bevy 3D GPU path — from
//! measured latency and memory on one declared workload,
//! never from a universal speed claim.
//!
//! This module owns the device-free half: the declared
//! [`ProfileSpec`] (fixed output size, gallery workload,
//! camera, quality settings, warmup/sample counts), the
//! measurement record ([`ProfileMeasurement`]) with
//! per-phase samples kept separate (render/submit, queue
//! wait, readback, encode), declared percentiles
//! (nearest-rank), framing/stability/parity facts, memory
//! facts with unknown counters named explicitly, the
//! capacity-bounded [`recommend`] rule, and the registry
//! of unsupported / NOT_RUN cases. The portable driver
//! ([`measure_portable`]) measures the CPU path over the
//! SAI-167 gallery through the native mesh view
//! (`Gallery::render_native`, SAI-167) and the discovered
//! external ffmpeg encoder (SAI-178 core). The Bevy driver
//! lives in the optional spike adapter (`spike/src/
//! profile.rs`, SAI-072 lineage) and produces the same
//! record shape for the GPU 3D capability.
//!
//! Trust boundary, stated once: a timing row grants no
//! publication authority and no universal speed claim.
//! [`recommend`] returns an advisory choice bounded to
//! the verified envelope it prints (workload, geometry,
//! settings, device, sample counts); outside that envelope
//! the portable path stays the preserved fallback and the
//! GPU comparison is NOT_RUN, exactly as in the SAI-105
//! separate-guarantees framing. RGB shading parity between
//! the profiles is never claimed (flat mesh-view color vs
//! lit PBR are different declared settings); the parity
//! claimed here is subject identity (ID/framing), measured
//! per pixel.

use crate::geometry::Budget;
use crate::geometry::ShapeDescriptor;
use crate::headless_encode::{
    ColorRange, DeviceInfo, EncodeProfile, FfmpegEncoder, PixelFormat, discover_encoder,
};
use crate::modules::meshview::MeshViewLimits;
use crate::modules::transforms::Affine3;
use crate::modules::{Camera, CameraMode, ResolvedCamera};
use crate::operation::OperationContext;
use crate::procedural::gallery::{
    Gallery, GalleryFrame, GalleryNaming, GallerySpec, MaterialBinding,
};
use crate::scene::Meter;
use glam::{Mat3, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::time::Instant;

/// Identifier of the measurement-record schema.
pub const QUALITY_PROFILE_SCHEMA: &str = "saiakera.quality-profile.v1";
/// The declared spec is not usable.
pub const INVALID_SPEC: &str = "invalid_quality_profile_spec";
/// The portable measurement could not run.
pub const MEASUREMENT_FAILED: &str = "quality_measurement_failed";

/// Quality error with stable code, message and path.
#[derive(Clone, Debug)]
pub struct QualityError {
    /// Stable code.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum.
    pub path: Option<String>,
}
impl QualityError {
    fn at(code: &'static str, message: impl Into<String>, path: &str) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.to_string()),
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
impl fmt::Display for QualityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for QualityError {}

/// One of the two native profiles under comparison. The
/// comparison is exactly these two; a future GPU 2D path
/// is a separate capability under a separate workload and
/// is never ordered against them here (see
/// [`unsupported_cases`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum QualityProfile {
    /// Portable CPU analysis: the device-free native mesh
    /// view over the core gallery (SAI-167).
    #[serde(rename = "portable-cpu")]
    PortableCpu,
    /// Optional Bevy 3D GPU path: the headless spike
    /// session (SAI-072 lineage) on a hardware device.
    #[serde(rename = "bevy-gpu-3d")]
    BevyGpu3d,
}
impl QualityProfile {
    /// Stable published name.
    pub fn name(self) -> &'static str {
        match self {
            Self::PortableCpu => "portable-cpu",
            Self::BevyGpu3d => "bevy-gpu-3d",
        }
    }
    /// Capability axis this profile is identified by, kept
    /// separate from workload and device (SAI-105 framing):
    /// CPU analysis here, GPU 3D there, GPU 2D elsewhere.
    pub fn capability(self) -> &'static str {
        match self {
            Self::PortableCpu => "cpu-analysis",
            Self::BevyGpu3d => "gpu-3d",
        }
    }
}

/// The declared measurement spec: one fixed output size,
/// one gallery workload, one camera, declared quality
/// settings and sample counts. Both profiles are measured
/// under the same spec; every field enters the digest, so
/// a changed setting rotates it and a comparison across
/// digests is refused by construction (the drivers print
/// the digest on every measurement row).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileSpec {
    /// Frame width in pixels (fixed declared output size).
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Gallery instance count (the SAI-167 workload).
    pub instances: u32,
    /// Gallery seed (part of the gallery identity).
    pub seed: u64,
    /// Radial gallery radius in meters.
    pub radius_m: f32,
    /// Camera eye in meters.
    pub eye: [f32; 3],
    /// Camera target in meters.
    pub target: [f32; 3],
    /// Vertical field of view in degrees.
    pub fov_deg: f32,
    /// Discarded warmup frames before sampling (declared).
    pub warmup: u32,
    /// Timed hot samples per profile (declared sample size).
    pub samples: u32,
    /// External encoder name (discovered, never linked).
    pub encoder: String,
    /// Encoder quality (x264-style CRF, 0..=51).
    pub crf: u8,
}
impl ProfileSpec {
    /// The SAI-173 acceptance spec: 576x324 (the adapter's
    /// established frame, and the native mesh view's fixed
    /// frame), the 256-instance radial gallery of SAI-167
    /// as driven by SAI-178 (seed 178, radius 6 m), the
    /// SAI-178 session camera, 2 warmup + 15 hot samples,
    /// limited-range YUV 4:2:0 through the discovered
    /// external ffmpeg `libx264` at CRF 20. Both dimensions
    /// are even, as 4:2:0 requires.
    pub fn gallery_256() -> Self {
        Self {
            width: 576,
            height: 324,
            instances: 256,
            seed: 178,
            radius_m: 6.0,
            eye: [0.0, 3.4, 12.5],
            target: [0.0, 0.8, 0.0],
            fov_deg: 38.0,
            warmup: 2,
            samples: 15,
            encoder: "libx264".to_string(),
            crf: 20,
        }
    }
    /// Validates the declared spec in a fixed order.
    pub fn validate(&self) -> Result<(), QualityError> {
        if self.width == 0 || self.height == 0 {
            return Err(QualityError::at(
                INVALID_SPEC,
                "output dimensions must be positive",
                "spec.width/spec.height",
            ));
        }
        if self.instances == 0 || self.instances > crate::procedural::gallery::MAX_GALLERY_INSTANCES
        {
            return Err(QualityError::at(
                INVALID_SPEC,
                format!(
                    "instances {} is outside 1..={}",
                    self.instances,
                    crate::procedural::gallery::MAX_GALLERY_INSTANCES
                ),
                "spec.instances",
            ));
        }
        if self.samples == 0 || self.samples > 600 {
            return Err(QualityError::at(
                INVALID_SPEC,
                format!("samples {} is outside 1..=600", self.samples),
                "spec.samples",
            ));
        }
        if self.warmup > 60 {
            return Err(QualityError::at(
                INVALID_SPEC,
                format!("warmup {} exceeds the declared bound 60", self.warmup),
                "spec.warmup",
            ));
        }
        if !(1.0..=120.0).contains(&self.fov_deg) {
            return Err(QualityError::at(
                INVALID_SPEC,
                format!("fov_deg {} is outside 1..=120", self.fov_deg),
                "spec.fov_deg",
            ));
        }
        if self.crf > 51 {
            return Err(QualityError::at(
                INVALID_SPEC,
                format!("crf {} is outside 0..=51", self.crf),
                "spec.crf",
            ));
        }
        if self.encoder.is_empty()
            || self.encoder.len() > 64
            || self
                .encoder
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(QualityError::at(
                INVALID_SPEC,
                format!("encoder `{}` is not a usable encoder name", self.encoder),
                "spec.encoder",
            ));
        }
        Ok(())
    }
    /// Blake3 (lowercase hex) of the canonical spec JSON.
    pub fn digest(&self) -> String {
        let canonical = serde_json::json!({
            "width": self.width,
            "height": self.height,
            "instances": self.instances,
            "seed": self.seed,
            "radius_m": self.radius_m,
            "eye": self.eye,
            "target": self.target,
            "fov_deg": self.fov_deg,
            "warmup": self.warmup,
            "samples": self.samples,
            "encoder": self.encoder,
            "crf": self.crf,
        });
        blake3::hash(canonical.to_string().as_bytes())
            .to_hex()
            .to_string()
    }
    /// The resolved camera of this spec (the one camera
    /// both profiles declare).
    pub fn resolved_camera(&self) -> Result<ResolvedCamera, QualityError> {
        ResolvedCamera::new(&Camera {
            eye: self.eye,
            eye_end: None,
            target: self.target,
            target_actor: None,
            fov_deg: self.fov_deg,
            up: Some([0.0, 1.0, 0.0]),
            mode: CameraMode::Fixed,
        })
        .map_err(|e| QualityError::at(MEASUREMENT_FAILED, e.message.clone(), "spec.camera"))
    }
    /// The encode profile of the encode phase: the same
    /// declared encoder/settings for both profiles, with
    /// the frame count set to the timed sample count.
    pub fn encode_profile(&self, frames: u32) -> EncodeProfile {
        EncodeProfile {
            width: self.width,
            height: self.height,
            fps: 24,
            frames,
            range: ColorRange::Limited,
            pixel_format: PixelFormat::Yuv420p,
            encoder: self.encoder.clone(),
            crf: self.crf,
        }
    }
}

/// One timed hot frame, phases kept separate. `None` means
/// the phase was not measured on this profile (no queue on
/// the portable path, encoder absent, …) and is reported
/// as an unknown counter — never as zero.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameSample {
    /// Render/submit phase in ms: the whole native render
    /// on the portable path; `SubApps::update` submission
    /// on the Bevy path.
    pub render_ms: f64,
    /// Queue/GPU-wait phase in ms (device poll). Portable:
    /// `None` (no queue exists there).
    pub queue_ms: Option<f64>,
    /// Readback phase in ms (copy + map + row strip).
    /// Portable: `None` (frames already live in RAM).
    pub readback_ms: Option<f64>,
    /// Encode-feed phase in ms for this frame (stdin write
    /// to the external encoder; the final drain is
    /// reported once as `encode_finish_ms`).
    pub encode_ms: Option<f64>,
}
impl FrameSample {
    /// Production time of this frame (render + queue +
    /// readback, missing phases contributing nothing and
    /// named in the measurement's unknown counters).
    pub fn production_ms(&self) -> f64 {
        self.render_ms + self.queue_ms.unwrap_or(0.0) + self.readback_ms.unwrap_or(0.0)
    }
    /// Total time of this frame (production + encode feed
    /// when measured).
    pub fn total_ms(&self) -> f64 {
        self.production_ms() + self.encode_ms.unwrap_or(0.0)
    }
}

/// Declared percentile over sorted samples: nearest-rank,
/// index `ceil(pct/100 * n) - 1` clamped into range. With
/// the declared 15 samples the p95 therefore sits at the
/// maximum — stated so nobody reads more into it than the
/// sample size supports. Empty input is `None` (unknown),
/// never zero.
pub fn percentile(sorted: &[f64], pct: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (pct / 100.0 * sorted.len() as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted.get(index).copied()
}

/// Per-phase summary: sample size plus p50/p95/min/max.
/// Missing phases summarize to zero samples and `None`
/// percentiles (reported unknown).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PhaseStats {
    /// Number of frames that measured this phase.
    pub n: usize,
    /// Median (nearest-rank p50) in ms.
    pub p50_ms: Option<f64>,
    /// Nearest-rank p95 in ms.
    pub p95_ms: Option<f64>,
    /// Minimum in ms.
    pub min_ms: Option<f64>,
    /// Maximum in ms.
    pub max_ms: Option<f64>,
}
impl PhaseStats {
    /// The unknown summary of an unmeasured phase.
    pub fn unknown() -> Self {
        Self {
            n: 0,
            p50_ms: None,
            p95_ms: None,
            min_ms: None,
            max_ms: None,
        }
    }
}

/// Summarizes one optional phase over the samples.
pub fn phase_stats(values: Vec<Option<f64>>) -> PhaseStats {
    let mut present: Vec<f64> = values
        .into_iter()
        .flatten()
        .filter(|v| v.is_finite())
        .collect();
    present.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    PhaseStats {
        n: present.len(),
        p50_ms: percentile(&present, 50.0),
        p95_ms: percentile(&present, 95.0),
        min_ms: present.first().copied(),
        max_ms: present.last().copied(),
    }
}

/// The per-phase summaries of one measurement plus its
/// production/total summaries.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeasurementSummary {
    /// Render/submit phase.
    pub render: PhaseStats,
    /// Queue-wait phase (unknown on the portable path).
    pub queue: PhaseStats,
    /// Readback phase (unknown on the portable path).
    pub readback: PhaseStats,
    /// Encode-feed phase.
    pub encode: PhaseStats,
    /// Render + queue + readback per frame.
    pub production: PhaseStats,
    /// Production + encode feed per frame.
    pub total: PhaseStats,
}

/// Summarizes timed samples into per-phase statistics.
pub fn summarize(samples: &[FrameSample]) -> MeasurementSummary {
    let pick = |f: fn(&FrameSample) -> Option<f64>| samples.iter().map(f).collect::<Vec<_>>();
    let production: Vec<Option<f64>> = samples.iter().map(|s| Some(s.production_ms())).collect();
    let total: Vec<Option<f64>> = samples.iter().map(|s| Some(s.total_ms())).collect();
    MeasurementSummary {
        render: phase_stats(samples.iter().map(|s| Some(s.render_ms)).collect()),
        queue: phase_stats(pick(|s| s.queue_ms)),
        readback: phase_stats(pick(|s| s.readback_ms)),
        encode: phase_stats(pick(|s| s.encode_ms)),
        production: phase_stats(production),
        total: phase_stats(total),
    }
}

/// Geometry facts of the measured workload, stated once
/// per measurement so a comparison never mixes workloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryFacts {
    /// Gallery instances offered per frame.
    pub instances: u32,
    /// Triangles of the one resident prototype.
    pub resident_triangles: u32,
    /// Logical triangles offered (resident × instances).
    pub logical_triangles: u64,
    /// Vertices of the one resident prototype.
    pub resident_vertices: u32,
}

/// Memory facts. Every field is optional: an unavailable
/// counter is `None` and named in
/// [`ProfileMeasurement::unknown_counters`], never zero.
/// RAM peak is the process `VmHWM` high-water mark read
/// from `/proc/self/status` (Linux); VRAM is the host-wide
/// `nvidia-smi` total-used delta sampled while the device
/// session is alive (declared method, host-wide — not a
/// per-process driver accounting).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryFacts {
    /// Process peak resident set (VmHWM) in KiB.
    pub ram_peak_kib: Option<u64>,
    /// Where the RAM figure came from, or why it is absent.
    pub ram_source: String,
    /// GPU memory used while the session was alive, MiB
    /// total on the device (host-wide reading).
    pub vram_used_mib: Option<f64>,
    /// Host total before the session, MiB (baseline).
    pub vram_baseline_mib: Option<f64>,
    /// Where the VRAM figures came from, or why absent.
    pub vram_source: String,
}

/// Framing fact: projected instance centres sampled in the
/// profile's own ID observation (the SAI-178 selection
/// rule: nearest in-frame centre plus a second centre more
/// than 80 px away), with the centroid error of each
/// instance's ID pixels against its projected centre.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FramingCheck {
    /// Picks attempted (declared: 2).
    pub picks_checked: usize,
    /// Picks whose sampled identity matches the projection.
    pub picks_matched: usize,
    /// Largest centroid-vs-projection error in pixels.
    pub max_centre_error_px: Option<f64>,
    /// Declared tolerance in pixels (SAI-178 precedent: 8).
    pub tolerance_px: f64,
    /// Whether the check passed within tolerance.
    pub passed: bool,
}

/// Temporal-stability fact: the same static pose rendered
/// repeatedly must produce byte-identical frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StabilityCheck {
    /// Hot repeats hashed.
    pub repeats: usize,
    /// Distinct frame hashes observed.
    pub distinct_hashes: usize,
    /// Whether every repeat was identical.
    pub stable: bool,
}

/// One verified pick, shared by both drivers so the
/// combined parity row can compare identities at the same
/// pixels (instance identity, never position).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PickFact {
    /// 0-based gallery copy index.
    pub instance_index: u32,
    /// Stable instance key.
    pub instance_key: String,
    /// Pixel sampled, `[x, y]`.
    pub pixel: [u32; 2],
}

/// Subject-parity fact (combined run only): per-pixel
/// agreement of the two profiles' ID observations of the
/// same workload under the same declared camera. RGB is
/// deliberately not compared (different declared shading
/// settings); identity is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParityCheck {
    /// Frame pixels compared.
    pub total_px: usize,
    /// Pixels agreeing (both background or same instance).
    pub agree_px: usize,
    /// Pixels disagreeing.
    pub disagree_px: usize,
    /// Disagreement ratio (`disagree/total`).
    pub disagree_ratio: f64,
    /// Declared tolerance ratio (combined-run constant).
    pub tolerance_ratio: f64,
    /// Cross-profile picks attempted at shared pixels.
    pub picks_checked: usize,
    /// Cross-profile picks agreeing on instance identity.
    pub picks_matched: usize,
    /// Whether parity passed within tolerance.
    pub passed: bool,
}

/// One profile's full measurement record under one
/// [`ProfileSpec`]. Serialized as one JSONL evidence row
/// per driver run (schema [`QUALITY_PROFILE_SCHEMA`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileMeasurement {
    /// Schema identifier of this record.
    pub schema: String,
    /// Profile measured.
    pub profile: QualityProfile,
    /// Capability axis (`cpu-analysis` / `gpu-3d`).
    pub capability: &'static str,
    /// Digest of the spec this measurement ran under.
    pub spec_digest: String,
    /// Declared frame width of the spec.
    pub width: u32,
    /// Declared frame height of the spec.
    pub height: u32,
    /// Real backend that produced the frames.
    pub backend: String,
    /// Live device facts (GPU profile only; `None` on the
    /// portable path, which creates no device).
    pub device: Option<DeviceInfo>,
    /// Whether a hardware device was assessed before
    /// rendering (SAI-178 `assess_hardware_device`).
    pub hardware_assessed: bool,
    /// Declared fallback posture, stated per profile.
    pub fallback: String,
    /// Declared quality settings of this run (the
    /// non-comparable axes are named here, e.g. shading
    /// model and per-frame surface resolution).
    pub settings: Vec<String>,
    /// Geometry facts of the workload.
    pub geometry: GeometryFacts,
    /// Cold load in ms (build/construct + first frame).
    pub cold_load_ms: Option<f64>,
    /// Cold-load breakdown entries `(phase, ms)`; `None`
    /// ms means the sub-phase was not separately timed.
    pub cold_breakdown: Vec<(String, Option<f64>)>,
    /// Timed hot samples (phases separate).
    pub samples: Vec<FrameSample>,
    /// Per-phase summaries of `samples`.
    pub summary: MeasurementSummary,
    /// Final encoder drain in ms (once, after the feed).
    pub encode_finish_ms: Option<f64>,
    /// Encoder facts when discovered.
    pub encoder: Option<crate::headless_encode::EncoderInfo>,
    /// Memory facts (unknowns named, never zero-filled).
    pub memory: MemoryFacts,
    /// Framing fact.
    pub framing: Option<FramingCheck>,
    /// Temporal-stability fact.
    pub stability: Option<StabilityCheck>,
    /// Counters that are unknown on this run, each named
    /// with the reason (AC: report unknowns as unknown).
    pub unknown_counters: Vec<String>,
    /// NOT_RUN items of this run, each named.
    pub not_run: Vec<String>,
}

/// Process peak resident set (`VmHWM`, KiB) from
/// `/proc/self/status`; `None` where unavailable (non-Linux
/// hosts, unreadable status) — the caller reports it as
/// unknown, never as zero.
pub fn peak_ram_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

/// Projects a world point through a resolved camera to
/// pixel coordinates plus forward depth — the same rule
/// `ResolvedCamera` samples by, stated here so both
/// drivers (and the parity row) share one selection math.
pub fn project_point(
    camera: &ResolvedCamera,
    point: Vec3,
    width: u32,
    height: u32,
) -> Option<(f32, f32, f32)> {
    let v = point - camera.eye;
    let z = v.dot(camera.forward);
    if !z.is_finite() || z <= 0.1 {
        return None;
    }
    let aspect = width as f32 / height as f32;
    let sx = v.dot(camera.right) / (z * camera.k * aspect);
    let sy = v.dot(camera.up) / (z * camera.k);
    Some((
        (sx + 1.0) * 0.5 * width as f32,
        (1.0 - sy) * 0.5 * height as f32,
        z,
    ))
}

/// Centroid `(x, y, count)` of the pixels whose subject id
/// equals `render_id` in a row-major ID buffer.
pub fn id_centroid(ids: &[u32], width: u32, render_id: u32) -> Option<(f64, f64, u64)> {
    let mut sum_x = 0.0_f64;
    let mut sum_y = 0.0_f64;
    let mut count = 0_u64;
    for (index, id) in ids.iter().enumerate() {
        if *id == render_id {
            sum_x += (index % width as usize) as f64;
            sum_y += (index / width as usize) as f64;
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some((sum_x / count as f64, sum_y / count as f64, count))
    }
}

/// Declared capacity limits a recommendation may be issued
/// within. All bounds are caller-declared for the run;
/// nothing here is a universal constant.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapacityLimits {
    /// Maximum instances of the verified envelope.
    pub max_instances: u32,
    /// Maximum logical triangles of the envelope.
    pub max_logical_triangles: u64,
    /// Total-frame (production + encode feed) nearest-rank
    /// p95 budget in ms (declared headless budget).
    pub max_total_p95_ms: f64,
    /// Optional process RAM-peak budget in KiB.
    pub max_ram_peak_kib: Option<u64>,
    /// Cross-profile ID disagreement tolerance ratio.
    pub parity_tolerance_ratio: f64,
    /// Framing centroid tolerance in pixels.
    pub framing_tolerance_px: f64,
}
impl CapacityLimits {
    /// The declared headless limits of the SAI-173 runs:
    /// the measured envelope itself (256 instances, the
    /// one prototype's logical triangles), a 1000 ms
    /// total-frame p95 headless budget, no RAM budget, and
    /// the declared parity/framing tolerances. These are
    /// run declarations, not universal limits.
    pub fn declared_headless(spec: &ProfileSpec, resident_triangles: u32) -> Self {
        Self {
            max_instances: spec.instances,
            max_logical_triangles: u64::from(resident_triangles) * u64::from(spec.instances),
            max_total_p95_ms: 1000.0,
            max_ram_peak_kib: None,
            parity_tolerance_ratio: 0.01,
            framing_tolerance_px: 8.0,
        }
    }
    fn within(&self, m: &ProfileMeasurement) -> Vec<String> {
        let mut reasons = Vec::new();
        if m.geometry.instances > self.max_instances {
            reasons.push(format!(
                "instances {} exceed limit {}",
                m.geometry.instances, self.max_instances
            ));
        }
        if m.geometry.logical_triangles > self.max_logical_triangles {
            reasons.push(format!(
                "logical triangles {} exceed limit {}",
                m.geometry.logical_triangles, self.max_logical_triangles
            ));
        }
        match m.summary.total.p95_ms {
            Some(p95) if p95 <= self.max_total_p95_ms => {}
            Some(p95) => reasons.push(format!(
                "total p95 {p95:.3} ms exceeds budget {} ms",
                self.max_total_p95_ms
            )),
            None => reasons.push("total p95 unknown (no timed samples)".to_string()),
        }
        if let (Some(budget), Some(peak)) = (self.max_ram_peak_kib, m.memory.ram_peak_kib)
            && peak > budget
        {
            reasons.push(format!("RAM peak {peak} KiB exceeds budget {budget} KiB"));
        }
        if let Some(framing) = &m.framing
            && !framing.passed
        {
            reasons.push("framing check failed".to_string());
        }
        if let Some(stability) = &m.stability
            && !stability.stable
        {
            reasons.push("temporal stability check failed".to_string());
        }
        reasons
    }
}

/// The advisory recommendation over one combined run.
/// Carries no authority: no publication right, no router,
/// no automatic promotion (the portable path is never
/// replaced by a measurement).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recommendation {
    /// Schema identifier of this record.
    pub schema: String,
    /// Recommended profile within the verified envelope,
    /// or `None` when no profile fits the declared limits
    /// (the portable path is still preserved as fallback).
    pub chosen: Option<QualityProfile>,
    /// Why this choice (or none), each clause auditable.
    pub basis: Vec<String>,
    /// The verified envelope the choice is bounded to.
    pub verified_envelope: Vec<String>,
    /// NOT_RUN items bounding the choice.
    pub not_run: Vec<String>,
    /// Comparisons deliberately excluded (e.g. GPU 2D).
    pub excluded: Vec<String>,
}

/// Recommends a profile only within verified limits:
/// the Bevy GPU 3D profile wins only when a hardware
/// device was assessed, its framing/stability checks
/// passed, cross-profile subject parity passed (when a
/// parity fact is supplied), it fits the declared limits,
/// and its production p95 (render + queue + readback)
/// beats the portable path's on the same spec/device
/// run. Otherwise the portable profile
/// is recommended when it fits; when neither fits the
/// choice is `None` with the portable path preserved.
/// Unequal or digest-mismatched measurements are never
/// ordered (their basis says so and no choice is made
/// from them).
pub fn recommend(
    measurements: &[ProfileMeasurement],
    parity: Option<&ParityCheck>,
    limits: &CapacityLimits,
) -> Recommendation {
    let mut basis: Vec<String> = Vec::new();
    let mut not_run: Vec<String> = Vec::new();
    let excluded = vec![
        "gpu-2d: separate capability and workload; not measured and not ordered against cpu-analysis/gpu-3d here".to_string(),
    ];
    let portable = measurements
        .iter()
        .find(|m| m.profile == QualityProfile::PortableCpu);
    let bevy = measurements
        .iter()
        .find(|m| m.profile == QualityProfile::BevyGpu3d);
    if portable.is_none() {
        not_run.push("portable-cpu: NOT_RUN (no portable measurement supplied)".to_string());
    }
    if bevy.is_none() {
        not_run.push(
            "bevy-gpu-3d: NOT_RUN (no hardware-device measurement; GPU-missing comparisons stay NOT_RUN)"
                .to_string(),
        );
    }
    let digests_match = match (portable, bevy) {
        (Some(p), Some(b)) => p.spec_digest == b.spec_digest,
        _ => true,
    };
    if !digests_match {
        basis.push(
            "spec digests differ between profiles; unequal outputs are not ordered".to_string(),
        );
        return Recommendation {
            schema: QUALITY_PROFILE_SCHEMA.to_string(),
            chosen: None,
            basis,
            verified_envelope: Vec::new(),
            not_run,
            excluded,
        };
    }
    let envelope_of = |m: &ProfileMeasurement| {
        vec![
            format!("workload=radial-gallery instances={}", m.geometry.instances),
            format!("resident_triangles={}", m.geometry.resident_triangles),
            format!("logical_triangles={}", m.geometry.logical_triangles),
            format!("output={}x{}", m.width, m.height),
            format!("spec_digest={}", m.spec_digest),
            format!("samples={}", m.summary.production.n.max(m.summary.render.n)),
            match &m.device {
                Some(d) => format!("device={} ({}, {})", d.name, d.driver, d.device_type),
                None => "device=none (portable path)".to_string(),
            },
        ]
    };
    let bevy_exclusions: Vec<String> = match bevy {
        Some(b) => {
            let mut v = limits.within(b);
            if !b.hardware_assessed {
                v.push("no hardware device was assessed for the GPU profile".to_string());
            }
            if let Some(device) = &b.device
                && is_software_device(device)
            {
                v.push("live device is a software rasterizer; refused".to_string());
            }
            if let Some(p) = parity
                && !p.passed
            {
                v.push(format!(
                    "subject parity failed (disagree ratio {:.6} > tolerance {})",
                    p.disagree_ratio, p.tolerance_ratio
                ));
            }
            v
        }
        None => Vec::new(),
    };
    let portable_exclusions: Vec<String> = match portable {
        Some(p) => limits.within(p),
        None => Vec::new(),
    };
    // The choice axis is production p95 (render + queue +
    // readback): the encode feed runs through the identical
    // declared encoder on both profiles, and its first-frame
    // startup drain would otherwise swamp the production
    // difference at the declared sample size. Total p95
    // (incl. encode) still gates the capacity limits above.
    let chosen = if let (Some(b), Some(p)) = (bevy, portable) {
        if bevy_exclusions.is_empty()
            && portable_exclusions.is_empty()
            && let (Some(bt), Some(pt)) = (b.summary.production.p95_ms, p.summary.production.p95_ms)
            && bt < pt
        {
            basis.push(format!(
                "bevy-gpu-3d production p95 {bt:.3} ms < portable-cpu production p95 {pt:.3} ms on the same spec, hardware device assessed, framing/stability/parity within declared tolerances, both within declared limits (encode feed uses the identical declared encoder on both profiles and is reported separately)"
            ));
            Some(QualityProfile::BevyGpu3d)
        } else {
            if !bevy_exclusions.is_empty() {
                basis.push(format!(
                    "bevy-gpu-3d excluded within declared limits: {}",
                    bevy_exclusions.join("; ")
                ));
            } else if let (Some(bt), Some(pt)) =
                (b.summary.production.p95_ms, p.summary.production.p95_ms)
                && bt >= pt
            {
                basis.push(format!(
                    "bevy-gpu-3d production p95 {bt:.3} ms does not beat portable-cpu production p95 {pt:.3} ms on this run; no speed claim beyond the measured device/workload"
                ));
            }
            if portable_exclusions.is_empty() {
                basis.push(
                    "portable-cpu is within declared limits on the measured workload; it remains the preserved path"
                        .to_string(),
                );
                Some(QualityProfile::PortableCpu)
            } else {
                basis.push(format!(
                    "no profile fits the declared limits (portable excluded: {}); portable path preserved as fallback, no recommendation issued",
                    portable_exclusions.join("; ")
                ));
                None
            }
        }
    } else if let Some(_p) = portable {
        if portable_exclusions.is_empty() {
            basis.push(
                "only portable-cpu was measured within declared limits; GPU comparison NOT_RUN where no hardware device was available"
                    .to_string(),
            );
            Some(QualityProfile::PortableCpu)
        } else {
            basis.push(format!(
                "portable-cpu exceeds declared limits ({}); portable path preserved as fallback, no recommendation issued",
                portable_exclusions.join("; ")
            ));
            None
        }
    } else {
        basis.push("no measurement supplied; no recommendation issued".to_string());
        None
    };
    let verified_envelope = match chosen {
        Some(QualityProfile::BevyGpu3d) => envelope_of(bevy.expect("bevy present when chosen")),
        Some(QualityProfile::PortableCpu) => {
            envelope_of(portable.expect("portable present when chosen"))
        }
        None => Vec::new(),
    };
    if let Some(b) = bevy
        && b.memory.vram_used_mib.is_none()
    {
        not_run.push(
            "vram: UNKNOWN on this run (counter unavailable); recommendation carries no VRAM figure"
                .to_string(),
        );
    }
    not_run.push(
        "cross-device: NOT_RUN (recommendation is bound to the measured device and workload above)"
            .to_string(),
    );
    Recommendation {
        schema: QUALITY_PROFILE_SCHEMA.to_string(),
        chosen,
        basis,
        verified_envelope,
        not_run,
        excluded,
    }
}

fn is_software_device(device: &DeviceInfo) -> bool {
    device.is_software()
}

/// One declared unsupported / NOT_RUN case, identified by
/// capability, workload and the real condition that
/// bounds it — never by a hoped-for future path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnsupportedCase {
    /// Stable case id.
    pub id: &'static str,
    /// Capability axis (`cpu-analysis`, `gpu-3d`, `gpu-2d`, …).
    pub capability: &'static str,
    /// Workload the case belongs to.
    pub workload: &'static str,
    /// `not_run` (not executed here), `unsupported`
    /// (refused by construction) or `unknown` (counter
    /// unavailable on this host).
    pub status: &'static str,
    /// Why, in one auditable sentence.
    pub detail: &'static str,
}

/// The declared registry of unsupported and NOT_RUN cases
/// for this comparison. Drivers print it verbatim and
/// append the run's observed `not_run` items; a case
/// leaving the registry requires new evidence, not an
/// edit here alone.
pub fn unsupported_cases() -> Vec<UnsupportedCase> {
    vec![
        UnsupportedCase {
            id: "gpu-absent-bevy-comparison",
            capability: "gpu-3d",
            workload: "radial-gallery-256",
            status: "not_run",
            detail: "where no hardware GPU is available the Bevy comparison stays NOT_RUN; the portable path is preserved and no GPU timing is claimed",
        },
        UnsupportedCase {
            id: "software-adapter",
            capability: "gpu-3d",
            workload: "radial-gallery-256",
            status: "unsupported",
            detail: "a software rasterizer (Cpu/llvmpipe) is refused by assess_hardware_device before rendering; never a silent fallback",
        },
        UnsupportedCase {
            id: "gpu-2d-comparison",
            capability: "gpu-2d",
            workload: "vector-title-cards",
            status: "not_run",
            detail: "GPU 2D is a separate capability under a separate workload; it is available only as its own result where measured and is never ordered against cpu-analysis or gpu-3d here",
        },
        UnsupportedCase {
            id: "universal-speed-or-publication-claim",
            capability: "cpu-analysis+gpu-3d",
            workload: "radial-gallery-256",
            status: "unsupported",
            detail: "a timing result grants no publication authority and no universal speed claim; the recommendation is bound to the measured device, workload and settings",
        },
        UnsupportedCase {
            id: "vram-counter-unavailable",
            capability: "gpu-3d",
            workload: "radial-gallery-256",
            status: "unknown",
            detail: "where no VRAM reading is available (no nvidia-smi, non-NVIDIA device) the counter is reported unknown, never zero",
        },
        UnsupportedCase {
            id: "out-of-order-readback-live",
            capability: "gpu-3d",
            workload: "radial-gallery-256",
            status: "not_run",
            detail: "genuine out-of-order GPU readback completion timing is NOT_RUN (single queue is FIFO by construction); the reassembly logic is unit-proven in headless_encode (SAI-178)",
        },
        UnsupportedCase {
            id: "transparent-actor-id-parity",
            capability: "gpu-3d+cpu-analysis",
            workload: "radial-gallery-256",
            status: "unsupported",
            detail: "the integer ID parity pass requires opaque actors; a transparent actor is an explicit limitation, never a verdict (adapter guard, SAI-025 lineage)",
        },
        UnsupportedCase {
            id: "encoder-absent",
            capability: "cpu-analysis+gpu-3d",
            workload: "radial-gallery-256",
            status: "not_run",
            detail: "where the declared external ffmpeg encoder is absent the encode phase is NOT_RUN with encoder_unavailable; no substitute encoder is attempted",
        },
        UnsupportedCase {
            id: "cross-device-transfer",
            capability: "cpu-analysis+gpu-3d",
            workload: "radial-gallery-256",
            status: "not_run",
            detail: "transfer of the measured envelope to another device, driver or workload is NOT_RUN until re-measured there",
        },
    ]
}

/// One framing candidate: an instance centre projected
/// through the declared camera.
#[derive(Clone, Debug)]
pub struct PickCandidate {
    /// 0-based gallery copy index.
    pub instance_index: u32,
    /// Stable instance key.
    pub instance_key: String,
    /// Position in declaration order (render-id basis).
    pub position: usize,
    /// Projected centre in pixels (continuous).
    pub projected: (f32, f32),
}

/// The declared pick-selection rule shared by both
/// drivers (SAI-178 precedent): in-frame centres (2 px
/// margin) sorted by depth; the nearest, plus the nearest
/// centre more than 80 px away from it. Fewer than two
/// candidates is a framing limitation the caller reports,
/// never a silent single-pick pass.
pub fn select_pick_candidates(
    gallery: &Gallery,
    camera: &ResolvedCamera,
    width: u32,
    height: u32,
) -> Vec<PickCandidate> {
    let mut candidates: Vec<(PickCandidate, f32)> = Vec::new();
    for (position, inst) in gallery.instances().iter().enumerate() {
        let world = inst.world_point(
            &Affine3 {
                linear: Mat3::IDENTITY,
                translation: Vec3::ZERO,
            },
            Vec3::ZERO,
        );
        if let Some((px, py, vz)) = project_point(camera, world, width, height)
            && px >= 2.0
            && px < width as f32 - 2.0
            && py >= 2.0
            && py < height as f32 - 2.0
        {
            candidates.push((
                PickCandidate {
                    instance_index: inst.index,
                    instance_key: inst.key.clone(),
                    position,
                    projected: (px, py),
                },
                vz,
            ));
        }
    }
    candidates.sort_by(|a, b| a.1.partial_cmp(&b.1).expect("finite depths"));
    let mut picked: Vec<PickCandidate> = Vec::new();
    if let Some((first, _)) = candidates.first() {
        picked.push(first.clone());
        if let Some((second, _)) = candidates.iter().find(|(c, _)| {
            let dx = c.projected.0 - first.projected.0;
            let dy = c.projected.1 - first.projected.1;
            dx * dx + dy * dy > 80.0 * 80.0
        }) {
            picked.push(second.clone());
        }
    }
    picked
}

/// Result of the shared encode phase.
pub struct EncodePhase {
    /// Per-frame stdin-write times in ms (aligned with the
    /// input frames; `None` when encoding did not run).
    pub per_frame_ms: Vec<Option<f64>>,
    /// Final drain (`finish`) in ms, once.
    pub finish_ms: Option<f64>,
    /// Discovered encoder facts.
    pub encoder: Option<crate::headless_encode::EncoderInfo>,
    /// Problems found (absence named, never substituted).
    pub problems: Vec<String>,
}

/// Times the shared encode phase: feeds tight RGBA frames
/// in order to the discovered external encoder, timing
/// each write separately from the final drain. Both
/// profiles encode through this one phase, so the encode
/// axis is comparable; production axes stay separate.
pub fn time_encode_phase(
    spec: &ProfileSpec,
    rgba_frames: &[Vec<u8>],
) -> Result<EncodePhase, QualityError> {
    let profile = spec.encode_profile(rgba_frames.len() as u32);
    let Some(info) = discover_encoder(&spec.encoder) else {
        return Ok(EncodePhase {
            per_frame_ms: vec![None; rgba_frames.len()],
            finish_ms: None,
            encoder: None,
            problems: vec![format!(
                "encoder_unavailable: declared encoder `{}` was not discovered in the external ffmpeg; encode phase NOT_RUN, no substitute attempted",
                spec.encoder
            )],
        });
    };
    let mut encoder = FfmpegEncoder::start(&profile).map_err(|e| {
        QualityError::plain(MEASUREMENT_FAILED, format!("encoder start failed: {e}"))
    })?;
    let mut per_frame_ms = Vec::with_capacity(rgba_frames.len());
    for frame in rgba_frames {
        let t0 = Instant::now();
        encoder.write_frame(frame).map_err(|e| {
            QualityError::plain(MEASUREMENT_FAILED, format!("encoder write failed: {e}"))
        })?;
        per_frame_ms.push(Some(t0.elapsed().as_secs_f64() * 1000.0));
    }
    let t0 = Instant::now();
    let _movie = encoder.finish().map_err(|e| {
        QualityError::plain(MEASUREMENT_FAILED, format!("encoder finish failed: {e}"))
    })?;
    Ok(EncodePhase {
        per_frame_ms,
        finish_ms: Some(t0.elapsed().as_secs_f64() * 1000.0),
        encoder: Some(info),
        problems: Vec::new(),
    })
}

/// SRGB8 tight rows to RGBA8 tight frames (alpha 255), the
/// shared feed format of the encode phase.
pub fn rgb_to_rgba_frames(rgb_frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    rgb_frames
        .iter()
        .map(|rgb| {
            let mut rgba = Vec::with_capacity(rgb.len() / 3 * 4);
            for px in rgb.as_chunks::<3>().0 {
                rgba.extend_from_slice(px);
                rgba.push(255);
            }
            rgba
        })
        .collect()
}

/// Output of [`measure_portable`]: the measurement record
/// plus the first sampled frame's subject ids and the
/// framing picks, kept for the combined parity row.
pub struct PortableRun {
    /// The measurement record.
    pub measurement: ProfileMeasurement,
    /// Row-major subject render ids of the first hot frame
    /// (0 = background, else declaration position + 1).
    pub frame_ids: Vec<u32>,
    /// Instance index per declaration position.
    pub instance_order: Vec<u32>,
    /// Framing picks verified on the first hot frame.
    pub picks: Vec<PickFact>,
}

/// The acceptance spec with optional declared env
/// overrides (`SAI173_SAMPLES`, `SAI173_WARMUP`). The
/// effective digest is always printed by the drivers, so
/// an override never masquerades as the acceptance spec.
pub fn spec_from_env() -> ProfileSpec {
    let mut spec = ProfileSpec::gallery_256();
    if let Ok(v) = std::env::var("SAI173_SAMPLES")
        && let Ok(n) = v.parse::<u32>()
    {
        spec.samples = n;
    }
    if let Ok(v) = std::env::var("SAI173_WARMUP")
        && let Ok(n) = v.parse::<u32>()
    {
        spec.warmup = n;
    }
    spec
}

/// Builds the declared gallery workload of a spec (the
/// SAI-178 construction: one box prototype, radial
/// placement, one shared material binding).
pub fn build_gallery(spec: &ProfileSpec) -> Result<Gallery, QualityError> {
    let descriptor = ShapeDescriptor::Box {
        size: [Meter(0.18), Meter(0.7), Meter(0.18)],
    };
    Gallery::from_descriptor(
        GallerySpec::radial(spec.seed, spec.instances, Meter(spec.radius_m)),
        GalleryNaming::root("bay", "gallery"),
        descriptor,
        MaterialBinding::new("bay-steel", [96, 144, 204]),
        &Budget::default(),
        &OperationContext::unlimited(),
    )
    .map_err(|e| QualityError::at(MEASUREMENT_FAILED, e.message.clone(), "gallery"))
}

/// Measures the portable CPU profile under `spec`: cold
/// gallery build + first native render, declared warmup,
/// timed hot repeats of the static pose (temporal
/// stability by hash, framing by projected picks), then
/// the shared encode phase over the stored frames. The
/// native render time includes the mesh view's per-call
/// surface resolution — declared in `settings` as a
/// non-comparable axis against the resident GPU session.
pub fn measure_portable(spec: &ProfileSpec) -> Result<PortableRun, QualityError> {
    spec.validate()?;
    let camera = spec.resolved_camera()?;
    let mut unknown_counters: Vec<String> = vec![
        "queue_ms: no queue on the portable path".to_string(),
        "readback_ms: no device readback on the portable path (frames live in RAM)".to_string(),
        "upload_ms: prototype is resident in RAM from build (see cold_breakdown build_gallery_ms)"
            .to_string(),
        "vram_used: no device is created on the portable path".to_string(),
    ];
    let mut not_run: Vec<String> = vec![
        "bevy-gpu-3d comparison: NOT_RUN in this portable-only run (see spike profile mode)"
            .to_string(),
        "cross-device transfer: NOT_RUN (bound to this host/run)".to_string(),
    ];
    // Cold load: gallery build, then the first render.
    let t0 = Instant::now();
    let gallery = build_gallery(spec)?;
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let resolved = gallery.to_resolved(
        &Affine3 {
            linear: Mat3::IDENTITY,
            translation: Vec3::ZERO,
        },
        None,
    );
    let limits = MeshViewLimits::default();
    let t0 = Instant::now();
    let first = gallery
        .render_native(&resolved, &camera, &limits)
        .map_err(|e| QualityError::at(MEASUREMENT_FAILED, e.message.clone(), "render_native"))?;
    let first_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let resident_triangles = gallery.prototype().triangles() as u32;
    let declared = CapacityLimits::declared_headless(spec, resident_triangles);
    // Declared warmup (discarded), then timed hot repeats.
    for _ in 0..spec.warmup {
        let _ = gallery
            .render_native(&resolved, &camera, &limits)
            .map_err(|e| QualityError::at(MEASUREMENT_FAILED, e.message.clone(), "warmup"))?;
    }
    let mut samples: Vec<FrameSample> = Vec::new();
    let mut rgb_frames: Vec<Vec<u8>> = Vec::new();
    let mut hashes: Vec<String> = Vec::new();
    let mut first_hot: Option<GalleryFrame> = None;
    for _ in 0..spec.samples {
        let t0 = Instant::now();
        let frame = gallery
            .render_native(&resolved, &camera, &limits)
            .map_err(|e| QualityError::at(MEASUREMENT_FAILED, e.message.clone(), "render"))?;
        let render_ms = t0.elapsed().as_secs_f64() * 1000.0;
        hashes.push(blake3::hash(&frame.frame.rgb).to_hex().to_string());
        rgb_frames.push(frame.frame.rgb.clone());
        if first_hot.is_none() {
            first_hot = Some(frame);
        }
        samples.push(FrameSample {
            render_ms,
            queue_ms: None,
            readback_ms: None,
            encode_ms: None,
        });
    }
    let first_hot = first_hot.expect("samples >= 1 validated");
    // Framing: projected centres sampled in the native ID
    // observation, centroid error within declared tolerance.
    let candidates = select_pick_candidates(&gallery, &camera, spec.width, spec.height);
    let mut picks: Vec<PickFact> = Vec::new();
    let mut matched = 0_usize;
    let mut max_error: Option<f64> = None;
    for cand in &candidates {
        let (x, y) = (
            cand.projected.0.round() as usize,
            cand.projected.1.round() as usize,
        );
        let sampled = first_hot.pick(x, y);
        let is_match = sampled.as_deref() == Some(cand.instance_key.as_str());
        if is_match {
            matched += 1;
            picks.push(PickFact {
                instance_index: cand.instance_index,
                instance_key: cand.instance_key.clone(),
                pixel: [x as u32, y as u32],
            });
        }
        let render_id = (cand.position + 1) as u32;
        if let Some((cx, cy, _)) = id_centroid(&first_hot.frame.ids, spec.width, render_id) {
            let err = ((cx - f64::from(cand.projected.0)).powi(2)
                + (cy - f64::from(cand.projected.1)).powi(2))
            .sqrt();
            max_error = Some(max_error.map_or(err, |m: f64| m.max(err)));
        }
    }
    let framing_passed = candidates.len() == 2
        && matched == 2
        && max_error.is_some_and(|e| e <= declared.framing_tolerance_px);
    let distinct = {
        let mut sorted = hashes.clone();
        sorted.sort();
        sorted.dedup();
        sorted.len()
    };
    // Encode phase over the stored hot frames (shared axis).
    let rgba_frames = rgb_to_rgba_frames(&rgb_frames);
    let encode = time_encode_phase(spec, &rgba_frames)?;
    for (sample, encode_ms) in samples.iter_mut().zip(encode.per_frame_ms.iter()) {
        sample.encode_ms = *encode_ms;
    }
    if !encode.problems.is_empty() {
        unknown_counters.push("encode_ms: not measured (see not_run)".to_string());
        not_run.extend(encode.problems.iter().cloned());
    }
    let ram = peak_ram_kib();
    if ram.is_none() {
        unknown_counters.push("ram_peak: /proc/self/status unavailable on this host".to_string());
    }
    let geometry = GeometryFacts {
        instances: gallery.instances().len() as u32,
        resident_triangles,
        logical_triangles: u64::from(resident_triangles) * gallery.instances().len() as u64,
        resident_vertices: gallery.prototype().vertices.len() as u32,
    };
    let instance_order: Vec<u32> = gallery.instances().iter().map(|i| i.index).collect();
    let frame_ids = first.frame.ids.clone();
    let measurement = ProfileMeasurement {
        schema: QUALITY_PROFILE_SCHEMA.to_string(),
        profile: QualityProfile::PortableCpu,
        capability: QualityProfile::PortableCpu.capability(),
        spec_digest: spec.digest(),
        width: spec.width,
        height: spec.height,
        backend: "native_cpu_meshview".to_string(),
        device: None,
        hardware_assessed: false,
        fallback: "portable path is primary; no device fallback is implied or taken".to_string(),
        settings: vec![
            format!("output={}x{} fixed mesh-view frame", spec.width, spec.height),
            "backend=native_cpu_meshview (device-free)".to_string(),
            "shading=flat material color (meshview); NOT comparable to lit PBR RGB".to_string(),
            "surface_resolution=performed per render call and included in render_ms (declared non-comparable axis vs resident GPU session)".to_string(),
            format!("limits=MeshViewLimits::default max_subjects={}", limits.max_subjects),
            format!("pose=static identity parent, camera eye={:?} target={:?} fov={}deg", spec.eye, spec.target, spec.fov_deg),
            format!("encoder={} crf={} limited yuv420p via external ffmpeg", spec.encoder, spec.crf),
            format!("warmup={} discarded, samples={} timed", spec.warmup, spec.samples),
        ],
        geometry,
        cold_load_ms: Some(build_ms + first_ms),
        cold_breakdown: vec![
            ("build_gallery_ms".to_string(), Some(build_ms)),
            ("first_render_ms".to_string(), Some(first_ms)),
        ],
        summary: summarize(&samples),
        encode_finish_ms: encode.finish_ms,
        encoder: encode.encoder,
        memory: MemoryFacts {
            ram_peak_kib: ram,
            ram_source: "/proc/self/status VmHWM (process peak)".to_string(),
            vram_used_mib: None,
            vram_baseline_mib: None,
            vram_source: "no device on the portable path; counter not applicable".to_string(),
        },
        framing: Some(FramingCheck {
            picks_checked: candidates.len(),
            picks_matched: matched,
            max_centre_error_px: max_error,
            tolerance_px: declared.framing_tolerance_px,
            passed: framing_passed,
        }),
        stability: Some(StabilityCheck {
            repeats: hashes.len(),
            distinct_hashes: distinct,
            stable: distinct == 1,
        }),
        unknown_counters,
        not_run,
        samples,
    };
    Ok(PortableRun {
        measurement,
        frame_ids,
        instance_order,
        picks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurement(profile: QualityProfile, total_p95: f64) -> ProfileMeasurement {
        let spec = ProfileSpec::gallery_256();
        let samples = vec![FrameSample {
            render_ms: total_p95,
            queue_ms: None,
            readback_ms: None,
            encode_ms: Some(0.0),
        }];
        ProfileMeasurement {
            schema: QUALITY_PROFILE_SCHEMA.to_string(),
            profile,
            capability: profile.capability(),
            spec_digest: spec.digest(),
            width: spec.width,
            height: spec.height,
            backend: "test".to_string(),
            device: (profile == QualityProfile::BevyGpu3d).then(|| DeviceInfo {
                name: "Test GPU".to_string(),
                device_type: "DiscreteGpu".to_string(),
                driver: "test".to_string(),
            }),
            hardware_assessed: profile == QualityProfile::BevyGpu3d,
            fallback: "test".to_string(),
            settings: Vec::new(),
            geometry: GeometryFacts {
                instances: 256,
                resident_triangles: 12,
                logical_triangles: 3072,
                resident_vertices: 24,
            },
            cold_load_ms: Some(1.0),
            cold_breakdown: Vec::new(),
            summary: summarize(&samples),
            encode_finish_ms: None,
            encoder: None,
            memory: MemoryFacts {
                ram_peak_kib: Some(1024),
                ram_source: "test".to_string(),
                vram_used_mib: Some(100.0),
                vram_baseline_mib: Some(90.0),
                vram_source: "test".to_string(),
            },
            framing: Some(FramingCheck {
                picks_checked: 2,
                picks_matched: 2,
                max_centre_error_px: Some(1.0),
                tolerance_px: 8.0,
                passed: true,
            }),
            stability: Some(StabilityCheck {
                repeats: 15,
                distinct_hashes: 1,
                stable: true,
            }),
            unknown_counters: Vec::new(),
            not_run: Vec::new(),
            samples,
        }
    }

    #[test]
    fn percentile_nearest_rank_declared() {
        let sorted: Vec<f64> = (1..=15).map(f64::from).collect();
        assert_eq!(percentile(&sorted, 50.0), Some(8.0));
        assert_eq!(percentile(&sorted, 95.0), Some(15.0));
        assert_eq!(percentile(&[], 95.0), None);
        assert_eq!(percentile(&[7.0], 95.0), Some(7.0));
    }

    #[test]
    fn unknown_phase_summarizes_to_unknown_never_zero() {
        let stats = phase_stats(vec![None, None]);
        assert_eq!(stats.n, 0);
        assert_eq!(stats.p95_ms, None);
    }

    #[test]
    fn spec_digest_rotates_on_declared_fields() {
        let base = ProfileSpec::gallery_256();
        let mut changed = base.clone();
        changed.instances = 128;
        assert_ne!(base.digest(), changed.digest());
        let mut changed = base.clone();
        changed.crf = 23;
        assert_ne!(base.digest(), changed.digest());
        let mut changed = base.clone();
        changed.samples = 9;
        assert_ne!(base.digest(), changed.digest());
        assert!(base.validate().is_ok());
        let mut bad = base.clone();
        bad.instances = 0;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_SPEC);
        let mut bad = base.clone();
        bad.samples = 0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn recommend_picks_faster_hardware_bevy_within_limits() {
        let portable = measurement(QualityProfile::PortableCpu, 300.0);
        let bevy = measurement(QualityProfile::BevyGpu3d, 20.0);
        let limits = CapacityLimits::declared_headless(&ProfileSpec::gallery_256(), 12);
        let rec = recommend(&[portable, bevy], None, &limits);
        assert_eq!(rec.chosen, Some(QualityProfile::BevyGpu3d));
        assert!(!rec.verified_envelope.is_empty());
        assert!(rec.excluded.iter().any(|e| e.contains("gpu-2d")));
    }

    #[test]
    fn recommend_keeps_portable_when_gpu_not_run() {
        let portable = measurement(QualityProfile::PortableCpu, 300.0);
        let limits = CapacityLimits::declared_headless(&ProfileSpec::gallery_256(), 12);
        let rec = recommend(&[portable], None, &limits);
        assert_eq!(rec.chosen, Some(QualityProfile::PortableCpu));
        assert!(
            rec.not_run
                .iter()
                .any(|n| n.contains("bevy-gpu-3d: NOT_RUN"))
        );
    }

    #[test]
    fn recommend_refuses_software_device_and_failed_parity() {
        let portable = measurement(QualityProfile::PortableCpu, 300.0);
        let mut bevy = measurement(QualityProfile::BevyGpu3d, 20.0);
        bevy.device = Some(DeviceInfo {
            name: "llvmpipe (LLVMpipe)".to_string(),
            device_type: "Cpu".to_string(),
            driver: "llvmpipe".to_string(),
        });
        let limits = CapacityLimits::declared_headless(&ProfileSpec::gallery_256(), 12);
        let rec = recommend(&[portable.clone(), bevy], None, &limits);
        assert_eq!(rec.chosen, Some(QualityProfile::PortableCpu));
        let mut bevy = measurement(QualityProfile::BevyGpu3d, 20.0);
        let parity = ParityCheck {
            total_px: 4,
            agree_px: 4,
            disagree_px: 0,
            disagree_ratio: 0.0,
            tolerance_ratio: 0.01,
            picks_checked: 2,
            picks_matched: 2,
            passed: false,
        };
        let _ = &mut bevy;
        let rec = recommend(&[portable, bevy], Some(&parity), &limits);
        assert_eq!(rec.chosen, Some(QualityProfile::PortableCpu));
    }

    #[test]
    fn recommend_none_when_portable_exceeds_budget_and_gpu_slower() {
        let portable = measurement(QualityProfile::PortableCpu, 300.0);
        let bevy = measurement(QualityProfile::BevyGpu3d, 400.0);
        let mut limits = CapacityLimits::declared_headless(&ProfileSpec::gallery_256(), 12);
        limits.max_total_p95_ms = 250.0;
        let rec = recommend(&[portable, bevy], None, &limits);
        assert_eq!(rec.chosen, None);
        assert!(rec.basis.iter().any(|b| b.contains("no profile fits")));
    }

    #[test]
    fn recommend_never_orders_unequal_digests() {
        let mut portable = measurement(QualityProfile::PortableCpu, 300.0);
        portable.spec_digest = "aaaa".to_string();
        let bevy = measurement(QualityProfile::BevyGpu3d, 20.0);
        let limits = CapacityLimits::declared_headless(&ProfileSpec::gallery_256(), 12);
        let rec = recommend(&[portable, bevy], None, &limits);
        assert_eq!(rec.chosen, None);
        assert!(rec.basis.iter().any(|b| b.contains("not ordered")));
    }

    #[test]
    fn unsupported_registry_declares_the_boundaries() {
        let cases = unsupported_cases();
        let ids: Vec<&str> = cases.iter().map(|c| c.id).collect();
        for expected in [
            "gpu-absent-bevy-comparison",
            "software-adapter",
            "gpu-2d-comparison",
            "universal-speed-or-publication-claim",
            "vram-counter-unavailable",
            "cross-device-transfer",
        ] {
            assert!(ids.contains(&expected), "missing {expected}");
        }
        let gpu2d = cases
            .iter()
            .find(|c| c.id == "gpu-2d-comparison")
            .expect("gpu2d");
        assert_eq!(gpu2d.capability, "gpu-2d");
        assert_eq!(gpu2d.status, "not_run");
    }

    #[test]
    fn portable_measurement_runs_and_is_stable() {
        let mut spec = ProfileSpec::gallery_256();
        spec.samples = 3;
        spec.warmup = 1;
        let run = measure_portable(&spec).expect("portable measurement");
        let m = &run.measurement;
        assert_eq!(m.profile, QualityProfile::PortableCpu);
        assert_eq!(m.geometry.instances, 256);
        assert!(m.geometry.resident_triangles > 0);
        assert_eq!(m.summary.render.n, 3);
        assert_eq!(m.summary.queue.n, 0);
        assert!(m.stability.expect("stability").stable);
        assert_eq!(run.frame_ids.len(), 576 * 324);
        assert_eq!(run.instance_order.len(), 256);
    }
}
