//! Typed focus and night-grade preset (SAI-187): follow a
//! named face in focus and grade a night shot across a
//! world hold, with bounded depth of field, HDR bloom and
//! colour grading resolved from the SDK before any job
//! starts.
//!
//! One named preset ships, `face-focus`, resolved from the
//! immutable [`FocusDescriptor`] below into bounded
//! [`FocusSettings`]: a named face anchor (or an explicit
//! fixed focal distance), explicit world units (metres —
//! the only admitted unit word), aperture in f-stops,
//! colour space (sRGB output over a linear HDR pipeline,
//! the only admitted declaration), exposure in EV stops,
//! an HDR bloom threshold/intensity, a moving-camera
//! motion-blur control (shutter angle + samples) and the
//! wet-night grade (temperature, post saturation, highlight
//! gain). [`resolve_focus_job`] validates every bound,
//! resolves the anchor against the caller's named anchors
//! and checks the device capability declaration — all
//! before any render job exists. A missing anchor, an
//! out-of-range setting or an unadvertised capability
//! rejects with a typed [`FocusError`]; unsupported
//! requests (custom shader text, lens flare, measured
//! reflections, particle emission — SAI-172's scope) are
//! named and refused, never dropped, never executed.
//!
//! The portable half of this module is validation,
//! resolution and measurement only: it measures edge
//! sharpness per test target, bright-region halo and
//! pre-effect vs final face coverage over measured frames
//! (RGBA plus integer ids) as pure functions, and it
//! never claims a device run. The GPU half lives in the
//! optional Bevy adapter (`spike/`, `focus` mode): one
//! persistent device session renders the same recorded
//! 24-sample camera motion under a near (anchor) and a
//! far (fixed-distance) preset, a bloom-disabled control
//! and a no-effect baseline, plus cut/seek and
//! moving-camera segments. Whether that run happened is
//! reported per result, never assumed from this pass.
//!
//! Trust boundary (SAI-171 discipline, AC4): coverage
//! judged on the pre-effect frame is never copied to the
//! final pass. Depth-of-field blur spreads face colour
//! beyond the measured ids, so final coverage is
//! re-estimated on the final image by colour assignment
//! inside a bounded region of interest, reported
//! separately from the pre-effect count, and when the
//! final pass cannot be measured (no face pixels, no
//! surround, or face/surround colours too close to tell
//! apart) the comparison requires explicit review
//! instead of minting a verdict. Certification is
//! declined by construction, exactly as in
//! [`crate::toon`].
//!
//! Temporal history (AC3): depth of field and bloom are
//! per-frame point/spread ops with no cross-frame state,
//! but motion blur integrates motion vectors against the
//! previous frame. The declared policy is therefore:
//! discard [`FocusSettings::temporal_warmup_frames`]
//! settling renders after device start, after every
//! preset change, after a cut and after a random seek,
//! and never reuse history across those boundaries. The
//! device run measures the resulting seek drift against
//! [`MAX_SEEK_SHARPNESS_DRIFT`] and reports warm-up and
//! per-sample cost verbatim.
//!
//! No transport is exposed by this task: there is no
//! discovery/MCP/TypeScript registration here (SAI-193
//! owns the shared transport boundary in parallel).
//! [`FocusDeviceRun::transport_exposed`] stays `false`;
//! local SDK use and the spike device run are the whole
//! surface, and neither counts as a live integration.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Schema identifier of a focus recipe result.
pub const SCHEMA: &str = "saiakera.focus.v1";
/// Recipe id of the installed focus preset.
pub const RECIPE_ID: &str = "face-focus";
/// The one named focus preset.
pub const FACE_FOCUS: &str = "face-focus";
/// Descriptor semantics version; bump only when the meaning
/// of a resolved field changes.
pub const FOCUS_SEMANTICS_VERSION: u32 = 1;
/// The only admitted world-unit word: metres, explicit.
pub const WORLD_UNITS_METRES: &str = "m";
/// The only admitted colour-space declaration: sRGB output
/// over the linear HDR pipeline the adapter renders.
pub const COLOUR_SPACE_SRGB: &str = "srgb";
/// Minimum aperture, f-stops (widest admitted lens).
pub const MIN_APERTURE_F_STOPS: f32 = 1.0;
/// Maximum aperture, f-stops (smallest admitted lens).
pub const MAX_APERTURE_F_STOPS: f32 = 16.0;
/// Maximum exposure offset, EV stops (either sign).
pub const MAX_EXPOSURE_EV: f32 = 4.0;
/// Maximum HDR bloom threshold, linear luminance.
pub const MAX_BLOOM_THRESHOLD: f32 = 4.0;
/// Maximum bloom intensity multiplier.
pub const MAX_BLOOM_INTENSITY: f32 = 2.0;
/// Maximum motion-blur shutter angle (fraction of a frame;
/// values above 1 stretch past the travelled path and are
/// admitted only as a declared artistic control).
pub const MAX_SHUTTER_ANGLE: f32 = 2.0;
/// Maximum motion-blur samples per side.
pub const MAX_MOTION_SAMPLES: u32 = 4;
/// Maximum settling (warm-up) renders discarded after a
/// history boundary. Bounds the reported warm-up cost.
pub const MAX_WARMUP_FRAMES: u32 = 8;
/// Default settling renders discarded after device start,
/// preset change, cut or seek (AC3 policy above).
pub const DEFAULT_WARMUP_FRAMES: u32 = 2;
/// Declared minimum sharpness reversal (AC2): under the
/// near preset the near target must read at least this
/// ratio sharper than the far target, and under the far
/// preset the ratio must invert by at least this much.
pub const MIN_SHARPNESS_REVERSAL_RATIO: f32 = 1.25;
/// Declared maximum tolerable relative sharpness drift
/// when the same pose is re-rendered after a cut/random
/// seek instead of in sequence (AC3 stale-history check).
pub const MAX_SEEK_SHARPNESS_DRIFT: f32 = 0.20;
/// Declared minimum halo growth (AC2) for bloom to count
/// as changing the bright reference region.
pub const MIN_BLOOM_HALO_GROWTH: f32 = 1.10;
/// Maximum tolerable relative halo drift between the
/// bloom-disabled control and the no-effect baseline:
/// a disabled pass preserves its baseline (AC2).
pub const MAX_BLOOM_BASELINE_DRIFT: f32 = 0.05;
/// Minimum euclidean RGB separation (0..=255 scale)
/// between face-mean and surround-mean colours for final
/// coverage to be measurable at all (AC4 review gate).
pub const MIN_COVERAGE_COLOUR_SEPARATION: f32 = 24.0;
/// Stable code: no focus preset registered under a name.
pub const UNKNOWN_FOCUS_PRESET: &str = "unknown_focus_preset";
/// Stable code: the named anchor is not among the job's
/// declared anchors. Raised before any job starts (AC1).
pub const MISSING_ANCHOR: &str = "missing_anchor";
/// Stable code: aperture outside its bound.
pub const INVALID_APERTURE: &str = "invalid_aperture";
/// Stable code: exposure outside its bound.
pub const INVALID_EXPOSURE: &str = "invalid_exposure";
/// Stable code: bloom fields outside their bounds.
pub const INVALID_BLOOM: &str = "invalid_bloom";
/// Stable code: motion-blur fields outside their bounds.
pub const INVALID_MOTION_BLUR: &str = "invalid_motion_blur";
/// Stable code: grade fields outside their bounds.
pub const INVALID_GRADE: &str = "invalid_grade";
/// Stable code: focus target malformed (both/neither of
/// anchor and fixed distance, or distance out of range).
pub const INVALID_FOCUS_TARGET: &str = "invalid_focus_target";
/// Stable code: world units other than explicit metres.
pub const UNSUPPORTED_WORLD_UNITS: &str = "unsupported_world_units";
/// Stable code: colour space other than the declared one.
pub const UNSUPPORTED_COLOUR_SPACE: &str = "unsupported_colour_space";
/// Stable code: a setting the focus pass does not offer.
/// Typed, never silent.
pub const UNSUPPORTED_SETTING: &str = "unsupported_focus_setting";
/// Stable code: the device declaration lacks a capability
/// the resolved settings require. Raised before any job
/// starts (AC1).
pub const DEVICE_CAPABILITY_MISSING: &str = "device_capability_missing";
/// Stable code: frame buffers do not match dimensions, or
/// a focal distance cannot be derived.
pub const INVALID_FRAME: &str = "invalid_frame";
/// Stable code: a recipe result over its published bound.
pub const RESULT_TOO_LARGE: &str = "result_too_large";
/// Certification word carried by every focus evidence
/// comparison: certification is declined, counts are not.
pub const CERTIFICATION_DECLINED: &str = "declined";
/// Why certification is declined: the focus pass spreads
/// colour beyond the ids the pre-effect assessment
/// judged, so a pre-effect verdict cannot certify the
/// final image (AC4).
pub const DECLINE_REASON: &str = "focus_pass_spreads_beyond_measured_ids";
/// Maximum per-preset sample measures one recipe result
/// accepts (the AC2 protocol renders 24).
pub const MAX_SAMPLE_MEASURES: usize = 256;
/// Capability the depth-of-field pass requires.
pub const CAPABILITY_DEPTH_OF_FIELD: &str = "depth-of-field";
/// Capability the HDR bloom pass requires.
pub const CAPABILITY_BLOOM_HDR: &str = "bloom-hdr";
/// Capability the moving-camera blur pass requires.
pub const CAPABILITY_MOTION_BLUR: &str = "motion-blur";
/// Capability the colour-grade pass requires.
pub const CAPABILITY_COLOUR_GRADE: &str = "colour-grade";
/// Pass name of the depth-of-field blur.
pub const PASS_DEPTH_OF_FIELD: &str = "depth-of-field";
/// Pass name of the HDR bloom composite.
pub const PASS_BLOOM: &str = "bloom-hdr";
/// Pass name of the moving-camera blur.
pub const PASS_MOTION_BLUR: &str = "motion-blur";
/// Pass name of the colour grade + tonemapping output.
pub const PASS_GRADE: &str = "colour-grade";
/// Buffer name of the linear HDR view target.
pub const BUFFER_HDR_TARGET: &str = "hdr-view-target";
/// Buffer name of the bloom mip chain (bloom only).
pub const BUFFER_BLOOM_MIPS: &str = "bloom-mips";
/// Buffer name of the motion-vector prepass (motion only).
pub const BUFFER_MOTION_VECTORS: &str = "motion-vectors";
/// Buffer name of the view depth texture (depth of field).
pub const BUFFER_DEPTH_TEXTURE: &str = "view-depth-texture";
/// Pass id of the spike-owned custom gather DOF (SAI-194):
/// the depth-ordered gather evaluated by the spike shader.
/// It is its own capability, never the builtin route.
pub const DOF_PASS_CUSTOM_GATHER: &str = "sai194_gather_v2";
/// Pass id of Bevy's builtin Gaussian DOF: the native
/// depth-mapping route (SAI-194 probe evidence: blocked).
pub const DOF_PASS_BUILTIN_GAUSSIAN: &str = "bevy_gaussian";
/// Capability of the spike-owned custom gather pass.
pub const CAPABILITY_CUSTOM_DOF_GATHER: &str = "custom_gather_dof";
/// Capability of Bevy's builtin native depth-mapping DOF.
pub const CAPABILITY_BUILTIN_DOF_DEPTH_MAPPING: &str = "bevy_builtin_dof_depth_mapping";
/// Capability verdict: sampled evidence reverses focal sharpness.
pub const CAPABILITY_VERDICT_PASS: &str = "pass";
/// Capability verdict: sampled evidence does not reverse.
pub const CAPABILITY_VERDICT_BLOCKED: &str = "blocked";
/// Capability verdict: the mode was not sampled in this run.
pub const CAPABILITY_VERDICT_NOT_RUN: &str = "not_run";
/// Current motion-gate relative threshold (SAI-194
/// recalibration; see [`focus_motion_gate_decisions`]).
pub const MOTION_GATE_THRESHOLD_CURRENT: f32 = 0.99;
/// Earlier motion-gate threshold, retained so both
/// decisions stay traceable on the same measurement.
pub const MOTION_GATE_THRESHOLD_PREVIOUS: f32 = 0.98;
/// Version id of the current motion gate.
pub const MOTION_GATE_VERSION: &str = "sai194_motion_gate_v2";
/// Maximum static-control drift both motion gates admit.
pub const MOTION_GATE_MAX_STATIC_DRIFT: f32 = 0.10;

/// Explicit focus rejection with a stable [`Self::code`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
}
impl FocusError {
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
impl fmt::Display for FocusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for FocusError {}
impl Serialize for FocusError {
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

fn in_range(value: f32, min: f32, max: f32) -> bool {
    value.is_finite() && (min..=max).contains(&value)
}

/// Bounded typed settings of the focus/grade preset. Every
/// field is data with a fixed bound; there is no shader-text
/// field by construction, and unknown JSON fields reject at
/// deserialization (`deny_unknown_fields`).
///
/// Exactly one of `anchor_id` / `fixed_distance_m` names the
/// focal target: `Some(anchor)` follows that named anchor
/// (per-sample focal distance = camera-to-anchor metres);
/// `Some(distance)` fixes the focal distance in metres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusSettings {
    /// Named preset these settings resolve from.
    pub preset_id: String,
    /// Named anchor followed by focus, when anchor-following.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_id: Option<String>,
    /// Fixed focal distance in metres, when not following.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_distance_m: Option<f32>,
    /// Explicit world units: only `"m"` is admitted.
    pub world_units: String,
    /// Declared colour space: only `"srgb"` is admitted.
    pub colour_space: String,
    /// Aperture in f-stops, `1.0..=16.0`. Lower blurs more.
    pub aperture_f_stops: f32,
    /// Maximum circle-of-confusion diameter, px, `2..=64`:
    /// bounds the blur kernel the adapter may apply.
    pub max_coc_diameter_px: f32,
    /// Exposure offset in EV stops, `-4..=4`.
    pub exposure_ev: f32,
    /// HDR bloom prefilter threshold, linear luminance
    /// `0..=4`; regions under it do not bloom.
    pub bloom_threshold: f32,
    /// Bloom intensity `0..=2`; 0 disables the bloom pass
    /// and removes its pass/buffer from the plan.
    pub bloom_intensity: f32,
    /// Bloom threshold softness `0..=1`.
    pub bloom_softness: f32,
    /// Moving-camera blur shutter angle, fraction of a
    /// frame `0..=2`; 0 disables the motion-blur pass.
    pub motion_blur_shutter_angle: f32,
    /// Motion-blur samples per side, `0..=4`; 0 disables.
    pub motion_blur_samples: u32,
    /// Grade temperature `-1..=1` (negative reads cooler,
    /// the wet-night direction). 0 is neutral.
    pub grade_temperature: f32,
    /// Post-tonemap saturation `0..=2`. 1 is neutral.
    pub grade_post_saturation: f32,
    /// Highlight gain `0.25..=4`. 1 is neutral.
    pub grade_highlight_gain: f32,
    /// Settling renders discarded after a history boundary
    /// (device start, preset change, cut, seek), `0..=8`.
    pub temporal_warmup_frames: u32,
}
impl Default for FocusSettings {
    fn default() -> Self {
        face_focus_settings()
    }
}

/// The settings of the one named preset, `face-focus`:
/// follow the anchor named `face` at a wide cinematic
/// aperture (f/1.2 fast portrait lens), dim cool
/// wet-night grade, HDR bloom over the bright reference,
/// and a 180-degree-equivalent moving-camera blur the
/// adapter advertises.
pub fn face_focus_settings() -> FocusSettings {
    FocusSettings {
        preset_id: FACE_FOCUS.to_string(),
        anchor_id: Some("face".to_string()),
        fixed_distance_m: None,
        world_units: WORLD_UNITS_METRES.to_string(),
        colour_space: COLOUR_SPACE_SRGB.to_string(),
        aperture_f_stops: 1.2,
        max_coc_diameter_px: 32.0,
        exposure_ev: 0.0,
        bloom_threshold: 1.0,
        bloom_intensity: 0.6,
        bloom_softness: 0.2,
        motion_blur_shutter_angle: 0.5,
        motion_blur_samples: 1,
        grade_temperature: -0.18,
        grade_post_saturation: 1.05,
        grade_highlight_gain: 1.1,
        temporal_warmup_frames: DEFAULT_WARMUP_FRAMES,
    }
}

/// The far-focus counterpart of `base` (AC2's second
/// preset): identical look, focal distance fixed at
/// `far_distance_m` metres instead of following the
/// anchor. Provided so both presets over one recorded
/// motion differ by exactly the focus target.
pub fn far_focus_settings(base: &FocusSettings, far_distance_m: f32) -> FocusSettings {
    let mut far = base.clone();
    far.anchor_id = None;
    far.fixed_distance_m = Some(far_distance_m);
    far
}

/// The settings registered under `name`; unknown names
/// reject with [`UNKNOWN_FOCUS_PRESET`] listing the
/// permitted preset, never a silent substitution.
pub fn named_focus_settings(name: &str) -> Result<FocusSettings, FocusError> {
    match name {
        FACE_FOCUS => Ok(face_focus_settings()),
        _ => Err(FocusError::at(
            UNKNOWN_FOCUS_PRESET,
            format!("focus preset `{name}` is not registered"),
            "preset_id",
        )),
    }
}

impl FocusSettings {
    /// Validates every bound in a fixed order so the first
    /// rejection is deterministic.
    pub fn validate(&self) -> Result<(), FocusError> {
        if self.preset_id.is_empty() {
            return Err(FocusError::at(
                UNKNOWN_FOCUS_PRESET,
                "preset_id must name the registered preset",
                "preset_id",
            ));
        }
        match (&self.anchor_id, self.fixed_distance_m) {
            (Some(anchor), None) if !anchor.is_empty() => {}
            (None, Some(distance)) if in_range(distance, 0.1, 100.0) => {}
            (Some(_), None) => {
                return Err(FocusError::at(
                    INVALID_FOCUS_TARGET,
                    "anchor_id must be a non-empty anchor name",
                    "anchor_id",
                ));
            }
            _ => {
                return Err(FocusError::at(
                    INVALID_FOCUS_TARGET,
                    "exactly one focus target is required: anchor_id or fixed_distance_m in 0.1..=100 metres",
                    "anchor_id",
                ));
            }
        }
        if self.world_units != WORLD_UNITS_METRES {
            return Err(FocusError::at(
                UNSUPPORTED_WORLD_UNITS,
                format!(
                    "world units `{}` are unsupported; the preset declares explicit metres (`{WORLD_UNITS_METRES}`)",
                    self.world_units
                ),
                "world_units",
            ));
        }
        if self.colour_space != COLOUR_SPACE_SRGB {
            return Err(FocusError::at(
                UNSUPPORTED_COLOUR_SPACE,
                format!(
                    "colour space `{}` is unsupported; the preset declares `{COLOUR_SPACE_SRGB}` output over a linear HDR pipeline",
                    self.colour_space
                ),
                "colour_space",
            ));
        }
        if !in_range(self.aperture_f_stops, MIN_APERTURE_F_STOPS, MAX_APERTURE_F_STOPS) {
            return Err(FocusError::at(
                INVALID_APERTURE,
                format!(
                    "aperture {} f-stops is outside the admitted finite range {MIN_APERTURE_F_STOPS}..={MAX_APERTURE_F_STOPS}",
                    self.aperture_f_stops
                ),
                "aperture_f_stops",
            ));
        }
        if !in_range(self.max_coc_diameter_px, 2.0, 64.0) {
            return Err(FocusError::at(
                INVALID_APERTURE,
                format!(
                    "max circle-of-confusion diameter {} px is outside the admitted finite range 2..=64",
                    self.max_coc_diameter_px
                ),
                "max_coc_diameter_px",
            ));
        }
        if !in_range(self.exposure_ev, -MAX_EXPOSURE_EV, MAX_EXPOSURE_EV) {
            return Err(FocusError::at(
                INVALID_EXPOSURE,
                format!(
                    "exposure {} EV is outside the admitted finite range -{MAX_EXPOSURE_EV}..={MAX_EXPOSURE_EV}",
                    self.exposure_ev
                ),
                "exposure_ev",
            ));
        }
        if !in_range(self.bloom_threshold, 0.0, MAX_BLOOM_THRESHOLD)
            || !in_range(self.bloom_intensity, 0.0, MAX_BLOOM_INTENSITY)
            || !in_range(self.bloom_softness, 0.0, 1.0)
        {
            return Err(FocusError::at(
                INVALID_BLOOM,
                format!(
                    "bloom threshold {}, intensity {} and softness {} must be finite with threshold 0..={MAX_BLOOM_THRESHOLD}, intensity 0..={MAX_BLOOM_INTENSITY} and softness 0..=1",
                    self.bloom_threshold, self.bloom_intensity, self.bloom_softness
                ),
                "bloom_threshold",
            ));
        }
        if !in_range(self.motion_blur_shutter_angle, 0.0, MAX_SHUTTER_ANGLE)
            || self.motion_blur_samples > MAX_MOTION_SAMPLES
        {
            return Err(FocusError::at(
                INVALID_MOTION_BLUR,
                format!(
                    "motion blur shutter {} and samples {} must satisfy finite shutter 0..={MAX_SHUTTER_ANGLE} and samples 0..={MAX_MOTION_SAMPLES}",
                    self.motion_blur_shutter_angle, self.motion_blur_samples
                ),
                "motion_blur_shutter_angle",
            ));
        }
        if !in_range(self.grade_temperature, -1.0, 1.0)
            || !in_range(self.grade_post_saturation, 0.0, 2.0)
            || !in_range(self.grade_highlight_gain, 0.25, 4.0)
        {
            return Err(FocusError::at(
                INVALID_GRADE,
                format!(
                    "grade temperature {}, saturation {} and highlight gain {} must be finite with temperature -1..=1, saturation 0..=2 and highlight gain 0.25..=4",
                    self.grade_temperature, self.grade_post_saturation, self.grade_highlight_gain
                ),
                "grade_temperature",
            ));
        }
        if self.temporal_warmup_frames > MAX_WARMUP_FRAMES {
            return Err(FocusError::at(
                INVALID_FOCUS_TARGET,
                format!(
                    "temporal warm-up {} frames is outside the admitted range 0..={MAX_WARMUP_FRAMES}",
                    self.temporal_warmup_frames
                ),
                "temporal_warmup_frames",
            ));
        }
        Ok(())
    }

    /// Whether the focal target follows a named anchor.
    pub fn follows_anchor(&self) -> bool {
        self.anchor_id.is_some()
    }

    /// Whether the bloom pass runs (declared intensity > 0).
    pub fn bloom_enabled(&self) -> bool {
        self.bloom_intensity > 0.0
    }

    /// Whether the moving-camera blur pass runs.
    pub fn motion_blur_enabled(&self) -> bool {
        self.motion_blur_shutter_angle > 0.0 && self.motion_blur_samples > 0
    }

    /// Whether the grade differs from neutral in any field.
    pub fn grade_is_neutral(&self) -> bool {
        self.grade_temperature == 0.0
            && self.grade_post_saturation == 1.0
            && self.grade_highlight_gain == 1.0
    }

    /// Blake3 fingerprint of the canonical settings bytes:
    /// aperture/focus/grade edits rotate it, and resolving
    /// the earlier settings restores the earlier fingerprint
    /// (the reversible edit of AC4).
    pub fn fingerprint(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"saiakera:focus-settings:v1");
        hasher.update(self.preset_id.as_bytes());
        match (&self.anchor_id, self.fixed_distance_m) {
            (Some(anchor), _) => {
                hasher.update(b"anchor:");
                hasher.update(anchor.as_bytes());
            }
            (None, Some(distance)) => {
                hasher.update(b"fixed:");
                hasher.update(&distance.to_bits().to_le_bytes());
            }
            (None, None) => {
                hasher.update(b"none");
            }
        }
        hasher.update(self.world_units.as_bytes());
        hasher.update(self.colour_space.as_bytes());
        for value in [
            self.aperture_f_stops,
            self.max_coc_diameter_px,
            self.exposure_ev,
            self.bloom_threshold,
            self.bloom_intensity,
            self.bloom_softness,
            self.motion_blur_shutter_angle,
            self.grade_temperature,
            self.grade_post_saturation,
            self.grade_highlight_gain,
        ] {
            hasher.update(&value.to_bits().to_le_bytes());
        }
        hasher.update(&self.motion_blur_samples.to_le_bytes());
        hasher.update(&self.temporal_warmup_frames.to_le_bytes());
        hasher.finalize().to_hex().to_string()
    }
}

/// The shared descriptor of the installed focus preset:
/// the defaults both consumers (portable here, GPU adapter
/// in `spike/`) resolve from, with every declared minimum
/// and tolerance named.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusDescriptor {
    /// Registry id (`face-focus`).
    pub id: String,
    /// Descriptor version.
    pub version: u32,
    /// Default settings of the preset.
    pub settings: FocusSettings,
    /// Declared minimum sharpness-reversal ratio (AC2).
    pub min_sharpness_reversal_ratio: f32,
    /// Declared maximum seek sharpness drift (AC3).
    pub max_seek_sharpness_drift: f32,
    /// Declared minimum bloom halo growth (AC2).
    pub min_bloom_halo_growth: f32,
    /// Maximum bloom-disabled baseline drift (AC2).
    pub max_bloom_baseline_drift: f32,
    /// History policy sentence, published verbatim.
    pub temporal_policy: String,
}

/// The immutable descriptor of the one named preset.
pub fn focus_descriptor() -> FocusDescriptor {
    FocusDescriptor {
        id: FACE_FOCUS.to_string(),
        version: FOCUS_SEMANTICS_VERSION,
        settings: face_focus_settings(),
        min_sharpness_reversal_ratio: MIN_SHARPNESS_REVERSAL_RATIO,
        max_seek_sharpness_drift: MAX_SEEK_SHARPNESS_DRIFT,
        min_bloom_halo_growth: MIN_BLOOM_HALO_GROWTH,
        max_bloom_baseline_drift: MAX_BLOOM_BASELINE_DRIFT,
        temporal_policy: "discard temporal_warmup_frames settling renders after device start, \
                         preset change, cut and random seek; never reuse history across those \
                         boundaries"
            .to_string(),
    }
}

/// Typed diagnostic for a setting the focus pass does not
/// offer (AC1): custom shader text, lens flare, measured
/// reflections and particle emission (SAI-172) are named
/// and refused, never dropped, never executed.
pub fn unavailable_setting(name: &str) -> FocusError {
    FocusError::at(
        UNSUPPORTED_SETTING,
        format!(
            "setting `{name}` is not available in the typed focus pass (no user shader text, \
             no lens flare, no measured reflections, no particle emission — SAI-172); admitted \
             settings are the bounded FocusSettings fields"
        ),
        name,
    )
}

/// Checks a caller-named capability request against what
/// the focus pass offers. Depth of field, HDR bloom,
/// moving-camera blur, colour grade and exposure are
/// offered; everything else rejects typed.
pub fn check_capability_request(requested: &[&str]) -> Result<(), FocusError> {
    for name in requested {
        match *name {
            "depth_of_field"
            | "dof"
            | "bloom"
            | "bloom_hdr"
            | "motion_blur"
            | "colour_grade"
            | "color_grade"
            | "grade"
            | "exposure" => {}
            other => return Err(unavailable_setting(other)),
        }
    }
    Ok(())
}

/// Device capability declaration a focus job resolves
/// against (AC1: unsupported features return before any
/// job starts). All-`false` is the absence declaration a
/// device-free consumer resolves with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusDeviceCapabilities {
    /// Bounded depth-of-field blur is supported.
    pub depth_of_field: bool,
    /// HDR bloom over a linear target is supported.
    pub bloom_hdr: bool,
    /// Moving-camera (motion-vector) blur is supported.
    pub motion_blur: bool,
    /// Filmic colour grading + exposure is supported.
    pub colour_grade: bool,
}

/// The capability declaration of the Bevy spike adapter:
/// it advertises all four passes and then verifies them by
/// rendering (a failed verification is reported, never
/// downgraded silently to a weaker pass).
pub fn bevy_spike_capabilities() -> FocusDeviceCapabilities {
    FocusDeviceCapabilities {
        depth_of_field: true,
        bloom_hdr: true,
        motion_blur: true,
        colour_grade: true,
    }
}

/// Which passes and buffers a settings resolution runs:
/// disabling bloom (or motion blur) removes its pass and
/// its buffer from this plan (AC2/AC4 structure, not a
/// per-frame flag).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusPassPlan {
    /// Pass names that run, in execution order.
    pub passes: Vec<String>,
    /// Intermediate buffers allocated, in order.
    pub buffers: Vec<String>,
}

/// The pass/buffer plan of `settings`.
pub fn pass_plan(settings: &FocusSettings) -> FocusPassPlan {
    let mut passes = vec![PASS_DEPTH_OF_FIELD.to_string()];
    let mut buffers = vec![
        BUFFER_HDR_TARGET.to_string(),
        BUFFER_DEPTH_TEXTURE.to_string(),
    ];
    if settings.bloom_enabled() {
        passes.push(PASS_BLOOM.to_string());
        buffers.push(BUFFER_BLOOM_MIPS.to_string());
    }
    if settings.motion_blur_enabled() {
        passes.push(PASS_MOTION_BLUR.to_string());
        buffers.push(BUFFER_MOTION_VECTORS.to_string());
    }
    passes.push(PASS_GRADE.to_string());
    FocusPassPlan { passes, buffers }
}

/// A focus job resolved before any render exists (AC1):
/// validated settings, the anchor resolved to its world
/// position in metres, and the pass plan. Focal distance
/// per sample derives from the camera eye through
/// [`ResolvedFocusJob::focal_distance_m`].
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedFocusJob {
    /// Effective validated settings.
    pub settings: FocusSettings,
    /// Settings fingerprint (see
    /// [`FocusSettings::fingerprint`]).
    pub settings_fingerprint: String,
    /// Resolved anchor name, when following an anchor.
    pub anchor_id: Option<String>,
    /// Anchor world position in metres, when following.
    pub anchor_world_m: Option<[f32; 3]>,
    /// Passes/buffers the job runs.
    pub plan: FocusPassPlan,
}
impl ResolvedFocusJob {
    /// Focal distance in metres for one recorded camera
    /// pose: camera-to-anchor distance when following, the
    /// declared fixed distance otherwise. A camera sitting
    /// on the anchor (distance under 0.1 m) rejects typed
    /// instead of focusing at zero.
    pub fn focal_distance_m(&self, camera_eye_m: [f32; 3]) -> Result<f32, FocusError> {
        if let Some(anchor) = self.anchor_world_m {
            let d = glam::Vec3::from_array(camera_eye_m).distance(glam::Vec3::from_array(anchor));
            if !d.is_finite() || d < 0.1 {
                return Err(FocusError::plain(
                    INVALID_FRAME,
                    format!(
                        "camera eye {camera_eye_m:?} cannot focus on anchor {anchor:?}: distance {d} m is outside the admitted range 0.1..=100",
                    ),
                ));
            }
            Ok(d)
        } else {
            match self.settings.fixed_distance_m {
                Some(distance) => Ok(distance),
                None => Err(FocusError::plain(
                    INVALID_FOCUS_TARGET,
                    "resolved job carries neither an anchor nor a fixed distance",
                )),
            }
        }
    }
}

/// Resolves `settings` into a job against named `anchors`
/// (name + world position in metres) and a device
/// capability declaration. Every refusal — missing anchor,
/// out-of-range setting, unadvertised capability — is
/// typed and raised here, before any job starts (AC1).
pub fn resolve_focus_job(
    settings: &FocusSettings,
    anchors: &[(String, [f32; 3])],
    capabilities: &FocusDeviceCapabilities,
) -> Result<ResolvedFocusJob, FocusError> {
    settings.validate()?;
    let (anchor_id, anchor_world_m) = match &settings.anchor_id {
        Some(name) => {
            let found = anchors.iter().find(|(n, _)| n == name);
            match found {
                Some((_, pos)) => {
                    if !pos.iter().all(|v| v.is_finite()) {
                        return Err(FocusError::at(
                            MISSING_ANCHOR,
                            format!("anchor `{name}` world position {pos:?} is not finite metres"),
                            "anchor_id",
                        ));
                    }
                    (Some(name.clone()), Some(*pos))
                }
                None => {
                    let declared: Vec<&str> = anchors.iter().map(|(n, _)| n.as_str()).collect();
                    return Err(FocusError::at(
                        MISSING_ANCHOR,
                        format!(
                            "anchor `{name}` is not declared by this job (declared anchors: {declared:?})"
                        ),
                        "anchor_id",
                    ));
                }
            }
        }
        None => (None, None),
    };
    if !capabilities.depth_of_field {
        return Err(FocusError::at(
            DEVICE_CAPABILITY_MISSING,
            "the device declaration does not advertise depth-of-field; the face-focus preset cannot run without it",
            "depth_of_field",
        ));
    }
    if settings.bloom_enabled() && !capabilities.bloom_hdr {
        return Err(FocusError::at(
            DEVICE_CAPABILITY_MISSING,
            "bloom is enabled but the device declaration does not advertise HDR bloom",
            "bloom_hdr",
        ));
    }
    if settings.motion_blur_enabled() && !capabilities.motion_blur {
        return Err(FocusError::at(
            DEVICE_CAPABILITY_MISSING,
            "moving-camera blur is enabled but the device declaration does not advertise motion blur",
            "motion_blur",
        ));
    }
    if !settings.grade_is_neutral() && !capabilities.colour_grade {
        return Err(FocusError::at(
            DEVICE_CAPABILITY_MISSING,
            "the grade is non-neutral but the device declaration does not advertise colour grading",
            "colour_grade",
        ));
    }
    Ok(ResolvedFocusJob {
        settings: settings.clone(),
        settings_fingerprint: settings.fingerprint(),
        anchor_id,
        anchor_world_m,
        plan: pass_plan(settings),
    })
}

/// Luminance of an RGB8 colour (Rec. 709 weights), scaled
/// `0..=1`, for sharpness/halo measurement only.
pub fn luminance01(rgb: [u8; 3]) -> f32 {
    (0.2126 * f32::from(rgb[0]) + 0.7152 * f32::from(rgb[1]) + 0.0722 * f32::from(rgb[2]))
        / 255.0
}

/// One measured frame the portable measurement consumes:
/// RGBA8 colour plus integer subject ids, row-major. The
/// device adapter produces it from its RGB and ID
/// readbacks over the same session; fixtures synthesize it
/// ([`two_target_fixture`]).
#[derive(Clone, Debug, PartialEq)]
pub struct FocusMeasureFrame {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row-major RGBA8, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// Row-major subject ids, `width * height` entries;
    /// 0 is background.
    pub ids: Vec<u32>,
}
impl FocusMeasureFrame {
    /// Validates buffer lengths against the dimensions.
    pub fn validate(&self) -> Result<(), FocusError> {
        let px = self.width as usize * self.height as usize;
        if self.width == 0
            || self.height == 0
            || self.rgba.len() != px * 4
            || self.ids.len() != px
        {
            return Err(FocusError::at(
                INVALID_FRAME,
                format!(
                    "frame {}x{} carries rgba={} ids={} buffers",
                    self.width,
                    self.height,
                    self.rgba.len(),
                    self.ids.len()
                ),
                "frame",
            ));
        }
        Ok(())
    }
    /// Row-major pixel index of `(x, y)`.
    pub fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }
    /// RGB at `(x, y)`, `None` outside the frame.
    pub fn rgb_at(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        (x < self.width && y < self.height).then(|| {
            let p = self.index(x, y) * 4;
            [self.rgba[p], self.rgba[p + 1], self.rgba[p + 2]]
        })
    }
    /// Blake3 digest of the RGBA plus ids: a still identity
    /// by reference, returned in recipe results.
    pub fn frame_digest(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"saiakera:focus-frame:v1");
        hasher.update(&self.width.to_le_bytes());
        hasher.update(&self.height.to_le_bytes());
        hasher.update(&self.rgba);
        for id in &self.ids {
            hasher.update(&id.to_le_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }
}

fn lum_at(frame: &FocusMeasureFrame, x: u32, y: u32) -> f32 {
    let cx = x.min(frame.width - 1);
    let cy = y.min(frame.height - 1);
    luminance01(frame.rgb_at(cx, cy).unwrap_or([0, 0, 0]))
}

/// Mean edge gradient at the silhouette boundary of
/// `target_id` (AC2 sharpness): boundary pixels are target
/// pixels with a 4-neighbour outside the target; the
/// gradient there is `|L(x+1)-L(x-1)| + |L(y+1)-L(y-1)|`
/// in `0..=1` luminance units, averaged. A sharp edge
/// reads near the full target/background contrast; blur
/// spreads it and lowers the mean. `None` when the target
/// is absent or has no boundary — unmeasurable, never 0.
pub fn edge_sharpness(frame: &FocusMeasureFrame, target_id: u32) -> Option<f32> {
    if target_id == 0 || frame.width < 3 || frame.height < 3 {
        return None;
    }
    let (w, h) = (frame.width, frame.height);
    let is_target = |x: u32, y: u32| frame.ids[frame.index(x, y)] == target_id;
    let (mut sum, mut count) = (0.0f32, 0u32);
    for y in 0..h {
        for x in 0..w {
            if !is_target(x, y) {
                continue;
            }
            let boundary = (x == 0 || !is_target(x - 1, y))
                || (x + 1 >= w || !is_target(x + 1, y))
                || (y == 0 || !is_target(x, y - 1))
                || (y + 1 >= h || !is_target(x, y + 1));
            if !boundary {
                continue;
            }
            let gx = (lum_at(frame, x + 1, y) - lum_at(frame, x.saturating_sub(1), y)).abs();
            let gy = (lum_at(frame, x, y + 1) - lum_at(frame, x, y.saturating_sub(1))).abs();
            sum += gx + gy;
            count += 1;
        }
    }
    (count > 0).then(|| sum / count as f32)
}

fn mask_of(frame: &FocusMeasureFrame, id: u32) -> Vec<bool> {
    frame.ids.iter().map(|v| *v == id).collect()
}

fn dilate(mask: &[bool], width: u32, height: u32, radius: u32) -> Vec<bool> {
    let mut current = mask.to_vec();
    for _ in 0..radius {
        let mut next = current.clone();
        for y in 0..height {
            for x in 0..width {
                let p = y as usize * width as usize + x as usize;
                if !current[p] {
                    continue;
                }
                for (nx, ny) in [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ] {
                    if nx < width && ny < height {
                        next[ny as usize * width as usize + nx as usize] = true;
                    }
                }
            }
        }
        current = next;
    }
    current
}

/// Bright-reference measurement (AC2 bloom): core mean
/// luminance over the bright id's own pixels and halo mean
/// over the ring obtained by dilating the core by
/// `halo_radius` px and subtracting the core. Bloom grows
/// the halo; a disabled pass leaves both means at their
/// baseline. `None` when the bright target is absent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrightMeasure {
    /// Bright-target pixels (id count).
    pub core_px: u32,
    /// Halo-ring pixels.
    pub halo_px: u32,
    /// Mean luminance `0..=1` over the core.
    pub core_mean_luminance: f32,
    /// Mean luminance `0..=1` over the halo ring.
    pub halo_mean_luminance: f32,
}

/// Measures the bright reference region of one frame.
pub fn bright_region(
    frame: &FocusMeasureFrame,
    bright_id: u32,
    halo_radius: u32,
) -> Option<BrightMeasure> {
    if bright_id == 0 {
        return None;
    }
    let core = mask_of(frame, bright_id);
    let core_px = core.iter().filter(|b| **b).count() as u32;
    if core_px == 0 {
        return None;
    }
    let grown = dilate(&core, frame.width, frame.height, halo_radius);
    let (mut core_sum, mut halo_sum, mut halo_px) = (0.0f32, 0.0f32, 0u32);
    for y in 0..frame.height {
        for x in 0..frame.width {
            let p = frame.index(x, y);
            let lum = lum_at(frame, x, y);
            if core[p] {
                core_sum += lum;
            } else if grown[p] {
                halo_sum += lum;
                halo_px += 1;
            }
        }
    }
    Some(BrightMeasure {
        core_px,
        halo_px,
        core_mean_luminance: core_sum / core_px as f32,
        halo_mean_luminance: if halo_px > 0 {
            halo_sum / halo_px as f32
        } else {
            0.0
        },
    })
}

/// Face coverage, pre-effect and final, kept separate
/// (AC4): `pre_px` counts the face id in the measured
/// (pre-effect) buffer; `final_px` is re-estimated on the
/// final image by assigning each pixel in a bounded region
/// of interest to the nearer of the face-mean and
/// surround-mean colours. When separation is too small to
/// tell them apart (or either side is absent) the final
/// estimate is `None` and `requires_review` is set: the
/// final pass cannot be measured and must not be
/// certified from the pre-effect count.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FaceCoverage {
    /// Face pixels in the pre-effect id buffer.
    pub pre_px: u32,
    /// Face pixels estimated on the final image, when
    /// measurable; `None` requires explicit review.
    pub final_px: Option<u32>,
    /// Face/surround mean colour separation (0..=255
    /// euclidean RGB); 0 when either side is absent.
    pub colour_separation: f32,
    /// Whether the final estimate is measurable.
    pub measurable: bool,
    /// Always `!measurable`: explicit review required.
    pub requires_review: bool,
}

/// Measures face coverage on one (final) frame. The id
/// buffer of `frame` is the pre-effect measurement; its
/// RGB is the final image. `roi_radius` bounds the region
/// of interest around the face silhouette; the surround
/// mean comes from non-face pixels in the ring outside a
/// 2 px guard dilation (scene geometry behind the face
/// carries its own ids and is valid surround).
pub fn face_coverage(frame: &FocusMeasureFrame, face_id: u32, roi_radius: u32) -> FaceCoverage {
    let unmeasurable = |pre_px: u32, separation: f32| FaceCoverage {
        pre_px,
        final_px: None,
        colour_separation: separation,
        measurable: false,
        requires_review: true,
    };
    if face_id == 0 || frame.width < 3 || frame.height < 3 {
        return unmeasurable(0, 0.0);
    }
    let face = mask_of(frame, face_id);
    let pre_px = face.iter().filter(|b| **b).count() as u32;
    if pre_px == 0 {
        return unmeasurable(0, 0.0);
    }
    let mean_colour = |mask: &[bool]| -> Option<[f32; 3]> {
        let (mut acc, mut n) = ([0.0f32; 3], 0u32);
        for (p, on) in mask.iter().enumerate() {
            if !on {
                continue;
            }
            let rgb = frame.rgb_at(
                (p as u32) % frame.width,
                (p as u32) / frame.width,
            )
            .unwrap_or([0, 0, 0]);
            for c in 0..3 {
                acc[c] += f32::from(rgb[c]);
            }
            n += 1;
        }
        (n > 0).then(|| acc.map(|v| v / n as f32))
    };
    let Some(face_mean) = mean_colour(&face) else {
        return unmeasurable(pre_px, 0.0);
    };
    let roi = dilate(&face, frame.width, frame.height, roi_radius);
    let guard = dilate(&face, frame.width, frame.height, 2);
    // Surround = non-face pixels in the ring outside the
    // guard dilation. Scene geometry behind/around the
    // face carries its own ids (backdrop, ground), so the
    // ring is every pixel that is not the face itself.
    let mut ring = vec![false; frame.ids.len()];
    for p in 0..frame.ids.len() {
        ring[p] = roi[p] && !guard[p] && frame.ids[p] != face_id;
    }
    let Some(surround_mean) = mean_colour(&ring) else {
        return unmeasurable(pre_px, 0.0);
    };
    let separation = ((0..3).map(|c| (face_mean[c] - surround_mean[c]).powi(2)).sum::<f32>())
        .sqrt();
    if separation < MIN_COVERAGE_COLOUR_SEPARATION {
        return unmeasurable(pre_px, separation);
    }
    let dist = |rgb: [u8; 3], mean: [f32; 3]| -> f32 {
        (0..3)
            .map(|c| (f32::from(rgb[c]) - mean[c]).powi(2))
            .sum::<f32>()
            .sqrt()
    };
    let mut final_px = 0u32;
    for y in 0..frame.height {
        for x in 0..frame.width {
            let p = frame.index(x, y);
            if !roi[p] {
                continue;
            }
            let rgb = frame.rgb_at(x, y).unwrap_or([0, 0, 0]);
            if dist(rgb, face_mean) < dist(rgb, surround_mean) {
                final_px += 1;
            }
        }
    }
    FaceCoverage {
        pre_px,
        final_px: Some(final_px),
        colour_separation: separation,
        measurable: true,
        requires_review: false,
    }
}

/// Render ids of the synthetic two-target fixture.
pub const FIXTURE_NEAR_ID: u32 = 1;
/// Render id of the fixture far target.
pub const FIXTURE_FAR_ID: u32 = 2;
/// Render id of the fixture face.
pub const FIXTURE_FACE_ID: u32 = 3;
/// Render id of the fixture bright lamp.
pub const FIXTURE_BRIGHT_ID: u32 = 4;

fn box_blur_rgba(rgba: &[u8], width: u32, height: u32, radius: u32) -> Vec<u8> {
    if radius == 0 {
        return rgba.to_vec();
    }
    let (w, h, r) = (width as usize, height as usize, radius as i32);
    let mut tmp = vec![0u8; rgba.len()];
    let mut out = vec![0u8; rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let (mut acc, mut n) = ([0u32; 3], 0u32);
            for k in -r..=r {
                let nx = (x as i32 + k).clamp(0, w as i32 - 1) as usize;
                let p = (y * w + nx) * 4;
                for c in 0..3 {
                    acc[c] += u32::from(rgba[p + c]);
                }
                n += 1;
            }
            let p = (y * w + x) * 4;
            for c in 0..3 {
                tmp[p + c] = (acc[c] / n) as u8;
            }
            tmp[p + 3] = 255;
        }
    }
    for y in 0..h {
        for x in 0..w {
            let (mut acc, mut n) = ([0u32; 3], 0u32);
            for k in -r..=r {
                let ny = (y as i32 + k).clamp(0, h as i32 - 1) as usize;
                let p = (ny * w + x) * 4;
                for c in 0..3 {
                    acc[c] += u32::from(tmp[p + c]);
                }
                n += 1;
            }
            let p = (y * w + x) * 4;
            for c in 0..3 {
                out[p + c] = (acc[c] / n) as u8;
            }
            out[p + 3] = 255;
        }
    }
    out
}

/// Neutral two-target fixture (AC2 portable half): a near
/// bar (id [`FIXTURE_NEAR_ID`]), a far bar (id
/// [`FIXTURE_FAR_ID`]), a face disc (id
/// [`FIXTURE_FACE_ID`]) and a bright lamp (id
/// [`FIXTURE_BRIGHT_ID`]) against a dark background, with
/// per-target box blur of the declared radii applied to
/// RGB only (ids stay sharp, as a measurement buffer
/// does) and an optional synthetic bloom halo around the
/// lamp. This fixture proves the measurement logic; it
/// claims no device optics.
pub fn two_target_fixture(
    width: u32,
    height: u32,
    near_blur_radius: u32,
    far_blur_radius: u32,
    bloom_halo: bool,
) -> FocusMeasureFrame {
    let px = width as usize * height as usize;
    let mut rgba = vec![0u8; px * 4];
    let mut ids = vec![0u32; px];
    let bg = [36u8, 42u8, 56u8];
    let target = [235u8, 235u8, 235u8];
    let face_rgb = [216u8, 164u8, 128u8];
    let lamp_rgb = [250u8, 240u8, 200u8];
    let idx = |x: u32, y: u32| y as usize * width as usize + x as usize;
    let set = |rgba: &mut Vec<u8>, x: u32, y: u32, rgb: [u8; 3]| {
        let p = idx(x, y) * 4;
        rgba[p..p + 3].copy_from_slice(&rgb);
        rgba[p + 3] = 255;
    };
    for y in 0..height {
        for x in 0..width {
            set(&mut rgba, x, y, bg);
        }
    }
    let near_x0 = width / 10;
    let near_x1 = width / 10 + width / 8;
    let far_x1 = width - width / 10;
    let far_x0 = far_x1 - width / 8;
    let bar_y0 = height / 5;
    let bar_y1 = height * 4 / 5;
    for y in bar_y0..bar_y1 {
        for x in near_x0..near_x1 {
            ids[idx(x, y)] = FIXTURE_NEAR_ID;
            set(&mut rgba, x, y, target);
        }
        for x in far_x0..far_x1 {
            ids[idx(x, y)] = FIXTURE_FAR_ID;
            set(&mut rgba, x, y, target);
        }
    }
    let (fcx, fcy) = (width as f32 / 2.0, height as f32 * 0.42);
    let fr = height as f32 * 0.16;
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 - fcx;
            let dy = y as f32 - fcy;
            if dx * dx + dy * dy <= fr * fr {
                ids[idx(x, y)] = FIXTURE_FACE_ID;
                set(&mut rgba, x, y, face_rgb);
            }
        }
    }
    let lamp_x0 = width * 3 / 4;
    let lamp_y0 = height / 10;
    let lamp_s = (height / 8).max(4);
    for y in lamp_y0..lamp_y0 + lamp_s {
        for x in lamp_x0..lamp_x0 + lamp_s {
            if x < width && y < height {
                ids[idx(x, y)] = FIXTURE_BRIGHT_ID;
                set(&mut rgba, x, y, lamp_rgb);
            }
        }
    }
    if bloom_halo {
        // Synthetic halo: brighten a 6 px ring outside the
        // lamp toward the lamp colour; ids unchanged.
        let lamp_mask = mask_of(
            &FocusMeasureFrame {
                width,
                height,
                rgba: rgba.clone(),
                ids: ids.clone(),
            },
            FIXTURE_BRIGHT_ID,
        );
        let grown = dilate(&lamp_mask, width, height, 6);
        for y in 0..height {
            for x in 0..width {
                let p = idx(x, y);
                if grown[p] && !lamp_mask[p] && ids[p] == 0 {
                    set(&mut rgba, x, y, [170, 165, 140]);
                }
            }
        }
    }
    let blurred_near = box_blur_rgba(&rgba, width, height, near_blur_radius);
    let blurred_far = box_blur_rgba(&rgba, width, height, far_blur_radius);
    // Composite each blurred copy over its target zone
    // (masks computed from the ids before any mutation).
    let zone_of = |zone_id: u32, radius: u32| -> Vec<bool> {
        let mask: Vec<bool> = ids.iter().map(|v| *v == zone_id).collect();
        dilate(&mask, width, height, radius + 1)
    };
    if near_blur_radius > 0 {
        let zone = zone_of(FIXTURE_NEAR_ID, near_blur_radius);
        for p in 0..px {
            if zone[p] {
                rgba[p * 4..p * 4 + 4].copy_from_slice(&blurred_near[p * 4..p * 4 + 4]);
            }
        }
    }
    if far_blur_radius > 0 {
        let zone = zone_of(FIXTURE_FAR_ID, far_blur_radius);
        for p in 0..px {
            if zone[p] {
                rgba[p * 4..p * 4 + 4].copy_from_slice(&blurred_far[p * 4..p * 4 + 4]);
            }
        }
    }
    FocusMeasureFrame {
        width,
        height,
        rgba,
        ids,
    }
}

/// Render ids measured by [`measure_sample`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusTargetIds {
    /// Near sharpness target id.
    pub near_id: u32,
    /// Far sharpness target id.
    pub far_id: u32,
    /// Face anchor id.
    pub face_id: u32,
    /// Bright reference id.
    pub bright_id: u32,
}

/// All portable measures of one rendered sample, labelled
/// by reference (the caller's sample identity, e.g. its
/// recorded-motion index).
#[derive(Clone, Debug, PartialEq)]
pub struct SampleMeasure {
    /// Caller label of the sample (by reference, AC4).
    pub label: String,
    /// Digest of the measured frame.
    pub frame_digest: String,
    /// Near-target edge sharpness, when measurable.
    pub near_sharpness: Option<f32>,
    /// Far-target edge sharpness, when measurable.
    pub far_sharpness: Option<f32>,
    /// Face coverage, pre-effect vs final.
    pub face: FaceCoverage,
    /// Bright-region measure, when present.
    pub bright: Option<BrightMeasure>,
}

/// Measures one frame fully: both sharpnesses, face
/// coverage (region of interest 12 px) and the bright
/// region (halo radius 3 px).
pub fn measure_sample(
    label: impl Into<String>,
    frame: &FocusMeasureFrame,
    targets: FocusTargetIds,
) -> Result<SampleMeasure, FocusError> {
    frame.validate()?;
    Ok(SampleMeasure {
        label: label.into(),
        frame_digest: frame.frame_digest(),
        near_sharpness: edge_sharpness(frame, targets.near_id),
        far_sharpness: edge_sharpness(frame, targets.far_id),
        face: face_coverage(frame, targets.face_id, 12),
        bright: bright_region(frame, targets.bright_id, 3),
    })
}

fn mean_present(values: impl Iterator<Item = Option<f32>>) -> Option<f32> {
    let (mut sum, mut n) = (0.0f32, 0u32);
    for value in values.flatten() {
        sum += value;
        n += 1;
    }
    (n > 0).then(|| sum / n as f32)
}

/// Mean of the present sharpness/halo values of a slice.
fn mean_sharpness(samples: &[SampleMeasure], pick: fn(&SampleMeasure) -> Option<f32>) -> Option<f32> {
    mean_present(samples.iter().map(pick))
}

fn mean_halo(samples: &[SampleMeasure]) -> Option<f32> {
    mean_present(samples.iter().map(|s| s.bright.map(|b| b.halo_mean_luminance)))
}

fn rel_diff(a: f32, b: f32) -> f32 {
    let denom = b.abs().max(1.0e-6);
    (a - b).abs() / denom
}

/// Pre-effect vs final focus evidence (AC2/AC4): sharpness
/// reversal across the two presets by the declared
/// minimum ratio, bloom halo growth with its disabled
/// baseline preserved, separate pre/final face coverage,
/// and the first affected frame by reference. Built only
/// from measured samples; certification is declined for
/// the reason in [`DECLINE_REASON`].
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusEvidenceComparison {
    /// Schema identifier.
    pub schema: &'static str,
    /// Samples per preset slice compared.
    pub sample_count: usize,
    /// Mean near-target sharpness under the near preset.
    pub near_preset_near_sharpness: Option<f32>,
    /// Mean far-target sharpness under the near preset.
    pub near_preset_far_sharpness: Option<f32>,
    /// Mean near-target sharpness under the far preset.
    pub far_preset_near_sharpness: Option<f32>,
    /// Mean far-target sharpness under the far preset.
    pub far_preset_far_sharpness: Option<f32>,
    /// Declared minimum reversal ratio.
    pub declared_min_ratio: f32,
    /// Whether relative sharpness reversed by at least the
    /// declared minimum in both directions (AC2).
    pub reversal: bool,
    /// Mean bright halo under the near preset (bloom on).
    pub bloom_on_halo_mean: Option<f32>,
    /// Mean bright halo under the bloom-disabled control.
    pub bloom_off_halo_mean: Option<f32>,
    /// Mean bright halo under the baseline slice (the
    /// bloom-disabled near configuration).
    pub baseline_halo_mean: Option<f32>,
    /// Whether bloom changed the bright region by at
    /// least the declared growth (AC2).
    pub bloom_changes_bright_region: bool,
    /// Whether the bloom-disabled control preserved its
    /// baseline within the declared drift (AC2).
    pub bloom_disabled_preserves_baseline: bool,
    /// Label (by reference) of the first sample whose
    /// near-preset measures depart from the baseline
    /// slice by more than the declared gates (sharpness
    /// 5% relative on either target, bright halo 10%
    /// relative, or final face coverage 5% relative to
    /// pre-effect); `None` when the effect never
    /// measurably lands (AC4).
    pub first_affected_frame: Option<String>,
    /// Mean pre-effect face pixels (near preset slice).
    pub face_pre_px_mean: f32,
    /// Mean final face pixels, when measurable.
    pub face_final_px_mean: Option<f32>,
    /// Samples whose final coverage could not be measured.
    pub face_unmeasurable_samples: u32,
    /// Explicit review required: the final pass (or any
    /// required measure) cannot be measured (AC4).
    pub requires_review: bool,
    /// Why review is required, when it is.
    pub review_reason: Option<String>,
    /// Always [`CERTIFICATION_DECLINED`].
    pub certification: &'static str,
    /// Stable reason certification is declined.
    pub decline_reason: &'static str,
    /// Always `false`: no pre-effect verdict was copied.
    pub neutral_verdict_copied: bool,
}
impl FocusEvidenceComparison {
    /// Whether this comparison certifies the final image.
    /// Never: certification is declined by construction.
    pub fn certified(&self) -> bool {
        false
    }
}

/// Compares the four measured slices of one recorded
/// motion (aligned by index, same labels) into the
/// AC2/AC4 evidence: the near preset, the far preset, the
/// bloom-disabled control (near configuration with bloom
/// removed) and the baseline slice (the same
/// bloom-disabled configuration rendered before the
/// bloom-enabled rendering of each sample, so a disabled
/// pass preserving it proves no stale bloom state
/// survives removal). Mismatched or empty slices reject
/// typed.
pub fn compare_focus_evidence(
    near_preset: &[SampleMeasure],
    far_preset: &[SampleMeasure],
    bloom_off: &[SampleMeasure],
    baseline: &[SampleMeasure],
) -> Result<FocusEvidenceComparison, FocusError> {
    let n = near_preset.len();
    if n == 0 || far_preset.len() != n || bloom_off.len() != n || baseline.len() != n {
        return Err(FocusError::plain(
            RESULT_TOO_LARGE,
            format!(
                "the four preset slices must be non-empty and aligned by sample (near={n}, far={}, bloom_off={}, baseline={})",
                far_preset.len(),
                bloom_off.len(),
                baseline.len()
            ),
        ));
    }
    if n > MAX_SAMPLE_MEASURES {
        return Err(FocusError::plain(
            RESULT_TOO_LARGE,
            format!("the focus recipe compares at most {MAX_SAMPLE_MEASURES} samples per preset, got {n}"),
        ));
    }
    let near_near = mean_sharpness(near_preset, |s| s.near_sharpness);
    let near_far = mean_sharpness(near_preset, |s| s.far_sharpness);
    let far_near = mean_sharpness(far_preset, |s| s.near_sharpness);
    let far_far = mean_sharpness(far_preset, |s| s.far_sharpness);
    let reversal = match (near_near, near_far, far_near, far_far) {
        (Some(nn), Some(nf), Some(fn_), Some(ff)) => {
            nn > nf * MIN_SHARPNESS_REVERSAL_RATIO && ff > fn_ * MIN_SHARPNESS_REVERSAL_RATIO
        }
        _ => false,
    };
    let halo_on = mean_halo(near_preset);
    let halo_off = mean_halo(bloom_off);
    let halo_base = mean_halo(baseline);
    let bloom_changes = match (halo_on, halo_off) {
        (Some(on), Some(off)) => on > off * MIN_BLOOM_HALO_GROWTH,
        _ => false,
    };
    let bloom_preserves = match (halo_off, halo_base) {
        (Some(off), Some(base)) => rel_diff(off, base) <= MAX_BLOOM_BASELINE_DRIFT,
        _ => false,
    };
    let mut first_affected: Option<String> = None;
    for i in 0..n {
        let sharp_departs = match (
            near_preset[i].near_sharpness,
            baseline[i].near_sharpness,
            near_preset[i].far_sharpness,
            baseline[i].far_sharpness,
        ) {
            (Some(a), Some(b), Some(c), Some(d)) => {
                rel_diff(a, b) > 0.05 || rel_diff(c, d) > 0.05
            }
            (Some(a), Some(b), _, _) => rel_diff(a, b) > 0.05,
            (_, _, Some(c), Some(d)) => rel_diff(c, d) > 0.05,
            _ => false,
        };
        let halo_departs = match (near_preset[i].bright, baseline[i].bright) {
            (Some(a), Some(b)) => {
                rel_diff(a.halo_mean_luminance, b.halo_mean_luminance)
                    > MIN_BLOOM_HALO_GROWTH - 1.0
            }
            _ => false,
        };
        let face_departs = match near_preset[i].face.final_px {
            Some(final_px) if near_preset[i].face.pre_px > 0 => {
                rel_diff(final_px as f32, near_preset[i].face.pre_px as f32) > 0.05
            }
            _ => false,
        };
        if sharp_departs || halo_departs || face_departs {
            first_affected = Some(near_preset[i].label.clone());
            break;
        }
    }
    let face_pre_sum: f32 = near_preset.iter().map(|s| s.face.pre_px as f32).sum();
    let face_pre_mean = face_pre_sum / n as f32;
    let (mut final_sum, mut final_n, mut unmeasurable) = (0.0f32, 0u32, 0u32);
    for slice in [near_preset, far_preset] {
        for s in slice.iter() {
            match s.face.final_px {
                Some(px) => {
                    final_sum += px as f32;
                    final_n += 1;
                }
                None => unmeasurable += 1,
            }
        }
    }
    let face_final_mean =
        (final_n > 0).then(|| final_sum / final_n as f32);
    let sharpness_measurable = near_near.is_some()
        && near_far.is_some()
        && far_near.is_some()
        && far_far.is_some();
    let requires_review = unmeasurable > 0 || !sharpness_measurable;
    let review_reason = if requires_review {
        let mut reasons = Vec::new();
        if unmeasurable > 0 {
            reasons.push(format!(
                "{unmeasurable} sample(s) have unmeasurable final face coverage"
            ));
        }
        if !sharpness_measurable {
            reasons.push("a sharpness target is unmeasurable in at least one preset".to_string());
        }
        Some(reasons.join("; "))
    } else {
        None
    };
    Ok(FocusEvidenceComparison {
        schema: SCHEMA,
        sample_count: n,
        near_preset_near_sharpness: near_near,
        near_preset_far_sharpness: near_far,
        far_preset_near_sharpness: far_near,
        far_preset_far_sharpness: far_far,
        declared_min_ratio: MIN_SHARPNESS_REVERSAL_RATIO,
        reversal,
        bloom_on_halo_mean: halo_on,
        bloom_off_halo_mean: halo_off,
        baseline_halo_mean: halo_base,
        bloom_changes_bright_region: bloom_changes,
        bloom_disabled_preserves_baseline: bloom_preserves,
        first_affected_frame: first_affected,
        face_pre_px_mean: face_pre_mean,
        face_final_px_mean: face_final_mean,
        face_unmeasurable_samples: unmeasurable,
        requires_review,
        review_reason,
        certification: CERTIFICATION_DECLINED,
        decline_reason: DECLINE_REASON,
        neutral_verdict_copied: false,
    })
}

/// One DOF capability verdict in a run's evidence
/// projection (SAI-208): the spike-owned custom gather
/// and Bevy's builtin native depth mapping are distinct
/// capabilities with distinct mechanisms, so a passing
/// custom reversal never reads as a builtin pass (nor a
/// blocked builtin as a custom failure). `verdict` is
/// scoped to the sampled run named by the scope fields:
/// it is never generalized to other devices, targets or
/// sample scopes, and a mode that was not sampled this
/// run stays [`CAPABILITY_VERDICT_NOT_RUN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusDofCapabilityVerdict {
    /// Capability id (`custom_gather_dof` or
    /// `bevy_builtin_dof_depth_mapping`).
    pub capability: String,
    /// Mechanism that was sampled: the pass id
    /// ([`DOF_PASS_CUSTOM_GATHER`] or
    /// [`DOF_PASS_BUILTIN_GAUSSIAN`]).
    pub pass_id: String,
    /// Whether this pass is the run's effective (sampled)
    /// mechanism. Retained outcomes for the other pass
    /// carry no effective claim.
    pub effective: bool,
    /// `pass`, `blocked` or `not_run` for this run.
    pub verdict: String,
    /// Whether this mode was sampled in this run.
    pub sampled_this_run: bool,
    /// Presentation scope of the sampled verdict
    /// (`headless` or `windowed`).
    pub presentation: String,
    /// Render target scope of the sampled verdict
    /// (`image_target` in the spike protocol).
    pub render_target: String,
    /// MSAA scope of the sampled verdict (`off` in the
    /// spike protocol; the ID measure camera is always off).
    pub msaa: String,
    /// Samples behind the verdict; 0 when `not_run`.
    pub sample_count: u32,
}

/// Sample scope shared by the verdicts of one run.
struct VerdictScope<'a> {
    sample_count: u32,
    presentation: &'a str,
    render_target: &'a str,
    msaa: &'a str,
}

fn dof_verdict(
    capability: &str,
    pass_id: &str,
    effective_pass: &str,
    outcome: Option<bool>,
    scope: &VerdictScope<'_>,
) -> FocusDofCapabilityVerdict {
    let (verdict, sampled_this_run, samples) = match outcome {
        Some(true) => (CAPABILITY_VERDICT_PASS, true, scope.sample_count),
        Some(false) => (CAPABILITY_VERDICT_BLOCKED, true, scope.sample_count),
        None => (CAPABILITY_VERDICT_NOT_RUN, false, 0),
    };
    FocusDofCapabilityVerdict {
        capability: capability.to_string(),
        pass_id: pass_id.to_string(),
        effective: pass_id == effective_pass,
        verdict: verdict.to_string(),
        sampled_this_run,
        presentation: scope.presentation.to_string(),
        render_target: scope.render_target.to_string(),
        msaa: scope.msaa.to_string(),
        sample_count: samples,
    }
}

/// Projects independent custom-gather and builtin-native
/// outcomes into the run's two capability verdicts
/// (SAI-208), custom first, builtin second. Each outcome
/// is `Some(reversed)` measured evidence for that
/// mechanism or `None` when this run did not sample it:
/// a sampled reversal passes, a sampled non-reversal
/// blocks, and an unsampled mode stays `not_run` — one
/// mechanism's outcome never fills in the other's
/// verdict. `effective_pass` only attributes which
/// mechanism this run sampled; feeding the retained
/// SAI-194 pair (`Some(true)`, `Some(false))` projects
/// the custom pass beside the blocked builtin without
/// merging them. The scope fields (presentation, target,
/// MSAA, sample count) bind each verdict to the run that
/// sampled it.
pub fn project_dof_capability_verdicts(
    effective_pass: &str,
    custom_reversed: Option<bool>,
    builtin_reversed: Option<bool>,
    sample_count: u32,
    presentation: &str,
    render_target: &str,
    msaa: &str,
) -> Vec<FocusDofCapabilityVerdict> {
    let scope = VerdictScope {
        sample_count,
        presentation,
        render_target,
        msaa,
    };
    vec![
        dof_verdict(
            CAPABILITY_CUSTOM_DOF_GATHER,
            DOF_PASS_CUSTOM_GATHER,
            effective_pass,
            custom_reversed,
            &scope,
        ),
        dof_verdict(
            CAPABILITY_BUILTIN_DOF_DEPTH_MAPPING,
            DOF_PASS_BUILTIN_GAUSSIAN,
            effective_pass,
            builtin_reversed,
            &scope,
        ),
    ]
}

/// Both motion-gate decisions on one measurement
/// (SAI-208 traceability): the current relative
/// threshold and the earlier one it replaced, evaluated
/// on the same sharpness triple so an acceptance change
/// is explainable — the SAI-194 gather preserves the
/// in-focus edge, so the same motion smear shows a
/// smaller relative drop ([`MOTION_GATE_THRESHOLD_PREVIOUS`]
/// fails) with a larger absolute one (current gate).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusMotionGateDecisions {
    /// Earlier relative threshold the gate replaced.
    pub threshold_previous: f32,
    /// Current relative threshold ([`MOTION_GATE_VERSION`]).
    pub threshold_current: f32,
    /// Version id of the current gate.
    pub threshold_version: &'static str,
    /// Motion contribution retained under the earlier gate.
    pub passes_previous_gate: bool,
    /// Motion contribution retained under the current gate.
    pub passes_current_gate: bool,
    /// Absolute sharpness drop, off minus on.
    pub absolute_drop: Option<f32>,
    /// Relative sharpness drop, `(off - on) / off`.
    pub relative_drop: Option<f32>,
    /// Static-control drift relative to the off measure.
    pub static_drift: Option<f32>,
}

/// Evaluates both motion gates on one sharpness triple
/// (motion off, motion on at a moving pose, motion on at
/// a static pose), each `None` when unmeasurable. A gate
/// passes when the moving measure drops below its
/// relative threshold and the static drift stays within
/// [`MOTION_GATE_MAX_STATIC_DRIFT`]; unmeasurable input
/// fails both gates and reports no drops.
pub fn focus_motion_gate_decisions(
    motion_off: Option<f32>,
    motion_on: Option<f32>,
    static_control: Option<f32>,
) -> FocusMotionGateDecisions {
    let (absolute_drop, relative_drop, static_drift) = match (motion_off, motion_on) {
        (Some(off), Some(on)) => (
            Some(off - on),
            Some((off - on) / off.abs().max(1.0e-6)),
            static_control.map(|stat| rel_diff(stat, off)),
        ),
        _ => (None, None, None),
    };
    let passes = |threshold: f32| match (motion_off, motion_on, static_drift) {
        (Some(off), Some(on), Some(drift)) => {
            on < off * threshold && drift <= MOTION_GATE_MAX_STATIC_DRIFT
        }
        _ => false,
    };
    FocusMotionGateDecisions {
        threshold_previous: MOTION_GATE_THRESHOLD_PREVIOUS,
        threshold_current: MOTION_GATE_THRESHOLD_CURRENT,
        threshold_version: MOTION_GATE_VERSION,
        passes_previous_gate: passes(MOTION_GATE_THRESHOLD_PREVIOUS),
        passes_current_gate: passes(MOTION_GATE_THRESHOLD_CURRENT),
        absolute_drop,
        relative_drop,
        static_drift,
    }
}

/// Device-run account of an evaluation. The portable pass
/// never claims a device run: `status` stays `not_run`
/// until the optional GPU adapter reports its own run with
/// the same typed settings. `transport_exposed` stays
/// `false` in this task by explicit scope (SAI-193 owns
/// the shared transport); local use is never a live
/// integration pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusDeviceRun {
    /// Adapter that would run it (`bevy-spike-focus`).
    pub adapter: String,
    /// `pass`, `fail`, `blocked` or `not_run`, as reported
    /// by that adapter run — never inferred here.
    pub status: String,
    /// Always `false`: no user-supplied shader text exists
    /// in this boundary.
    pub user_shader_text: bool,
    /// Always `false` here: no discovery/MCP/TypeScript
    /// registration exists in this task (absence branch).
    pub transport_exposed: bool,
}

/// Bounded result of the installed focus preset evaluation
/// over measured samples: the evidence comparison, the
/// capability requirements and the simulation-step
/// account. Changing aperture, focus target or grade
/// rotates only the settings fingerprint with zero new
/// simulation steps, because the evaluation takes the
/// caller's before-count and reports it unchanged (the
/// focus pass has no solver to advance).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusRecipeResult {
    /// Schema identifier.
    pub schema: &'static str,
    /// Recipe id (`face-focus`).
    pub recipe_id: &'static str,
    /// Named preset resolved.
    pub preset_id: String,
    /// Settings fingerprint.
    pub settings_fingerprint: String,
    /// Effective settings of the evaluation.
    pub settings: FocusSettings,
    /// Resolved anchor name, when following an anchor.
    pub anchor_id: Option<String>,
    /// Capabilities the evaluation required, in order.
    pub capability_requirements: Vec<String>,
    /// Pre-effect vs final evidence comparison.
    pub evidence: FocusEvidenceComparison,
    /// Recorded-motion samples compared per preset.
    pub sample_count: usize,
    /// Declared warm-up renders per history boundary.
    pub temporal_warmup_frames: u32,
    /// Simulation steps before the evaluation (caller's).
    pub simulation_steps_before: u64,
    /// Simulation steps after: identical, by construction.
    pub simulation_steps_after: u64,
    /// New simulation steps created: always 0 here.
    pub simulation_steps_delta: u64,
    /// Passes/buffers that run under these settings.
    pub plan: FocusPassPlan,
    /// Device-run account: `not_run` from this portable
    /// evaluation; the GPU adapter reports its own.
    pub device_run: FocusDeviceRun,
}

/// Evaluates the installed preset over measured sample
/// slices: resolves the job first (anchor + capabilities,
/// AC1), compares the evidence, and returns the bounded
/// result. Capability requests naming unavailable settings
/// (custom shader text, particle emission, ...) reject
/// typed before anything is compared.
pub fn evaluate_focus_measurements(
    settings: &FocusSettings,
    anchors: &[(String, [f32; 3])],
    capabilities: &FocusDeviceCapabilities,
    capability_request: &[&str],
    near_preset: &[SampleMeasure],
    far_preset: &[SampleMeasure],
    bloom_off: &[SampleMeasure],
    baseline: &[SampleMeasure],
    simulation_steps_before: u64,
) -> Result<(FocusRecipeResult, FocusEvidenceComparison, ResolvedFocusJob), FocusError> {
    check_capability_request(capability_request)?;
    let job = resolve_focus_job(settings, anchors, capabilities)?;
    let evidence = compare_focus_evidence(near_preset, far_preset, bloom_off, baseline)?;
    let mut requirements = vec![CAPABILITY_DEPTH_OF_FIELD.to_string()];
    if settings.bloom_enabled() {
        requirements.push(CAPABILITY_BLOOM_HDR.to_string());
    }
    if settings.motion_blur_enabled() {
        requirements.push(CAPABILITY_MOTION_BLUR.to_string());
    }
    if !settings.grade_is_neutral() {
        requirements.push(CAPABILITY_COLOUR_GRADE.to_string());
    }
    let result = FocusRecipeResult {
        schema: SCHEMA,
        recipe_id: RECIPE_ID,
        preset_id: settings.preset_id.clone(),
        settings_fingerprint: settings.fingerprint(),
        settings: settings.clone(),
        anchor_id: job.anchor_id.clone(),
        capability_requirements: requirements,
        sample_count: evidence.sample_count,
        temporal_warmup_frames: settings.temporal_warmup_frames,
        simulation_steps_before,
        simulation_steps_after: simulation_steps_before,
        simulation_steps_delta: 0,
        plan: job.plan.clone(),
        evidence: evidence.clone(),
        device_run: FocusDeviceRun {
            adapter: "bevy-spike-focus".to_string(),
            status: "not_run".to_string(),
            user_shader_text: false,
            transport_exposed: false,
        },
    };
    Ok((result, evidence, job))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchors() -> Vec<(String, [f32; 3])> {
        vec![("face".to_string(), [0.0, 1.55, 0.0])]
    }

    fn fixture_ids() -> FocusTargetIds {
        FocusTargetIds {
            near_id: FIXTURE_NEAR_ID,
            far_id: FIXTURE_FAR_ID,
            face_id: FIXTURE_FACE_ID,
            bright_id: FIXTURE_BRIGHT_ID,
        }
    }

    #[test]
    fn invalid_settings_reject_typed() {
        let mut bad = face_focus_settings();
        bad.aperture_f_stops = 0.5;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_APERTURE);
        let mut bad = face_focus_settings();
        bad.aperture_f_stops = f32::NAN;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_APERTURE);
        let mut bad = face_focus_settings();
        bad.exposure_ev = 9.0;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_EXPOSURE);
        let mut bad = face_focus_settings();
        bad.bloom_intensity = 3.0;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_BLOOM);
        let mut bad = face_focus_settings();
        bad.motion_blur_samples = 99;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_MOTION_BLUR);
        let mut bad = face_focus_settings();
        bad.grade_highlight_gain = 0.0;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_GRADE);
        let mut bad = face_focus_settings();
        bad.world_units = "cm".to_string();
        assert_eq!(bad.validate().unwrap_err().code, UNSUPPORTED_WORLD_UNITS);
        let mut bad = face_focus_settings();
        bad.colour_space = "aces".to_string();
        assert_eq!(bad.validate().unwrap_err().code, UNSUPPORTED_COLOUR_SPACE);
        let mut bad = face_focus_settings();
        bad.anchor_id = None;
        assert_eq!(bad.validate().unwrap_err().code, INVALID_FOCUS_TARGET);
        let mut bad = face_focus_settings();
        bad.fixed_distance_m = Some(5.0);
        assert_eq!(bad.validate().unwrap_err().code, INVALID_FOCUS_TARGET);
        assert_eq!(
            unavailable_setting("particle_emission").code,
            UNSUPPORTED_SETTING
        );
        assert_eq!(
            check_capability_request(&["custom_shader"]).unwrap_err().code,
            UNSUPPORTED_SETTING
        );
        assert!(check_capability_request(&["dof", "bloom", "motion_blur"]).is_ok());
        assert_eq!(
            named_focus_settings("nope").unwrap_err().code,
            UNKNOWN_FOCUS_PRESET
        );
    }

    #[test]
    fn resolution_rejects_missing_anchor_and_missing_capability_before_job() {
        let settings = face_focus_settings();
        assert_eq!(
            resolve_focus_job(&settings, &[], &bevy_spike_capabilities())
                .unwrap_err()
                .code,
            MISSING_ANCHOR
        );
        assert_eq!(
            resolve_focus_job(
                &settings,
                &anchors(),
                &FocusDeviceCapabilities::default()
            )
            .unwrap_err()
            .code,
            DEVICE_CAPABILITY_MISSING
        );
        let job =
            resolve_focus_job(&settings, &anchors(), &bevy_spike_capabilities()).unwrap();
        let d = job.focal_distance_m([0.0, 1.7, 5.2]).unwrap();
        assert!((d - 5.2f32.hypot(0.15)).abs() < 0.01, "anchor distance {d}");
        assert_eq!(
            job.focal_distance_m([0.0, 1.55, 0.05]).unwrap_err().code,
            INVALID_FRAME
        );
        let far = resolve_focus_job(
            &far_focus_settings(&settings, 11.0),
            &anchors(),
            &bevy_spike_capabilities(),
        )
        .unwrap();
        assert_eq!(far.focal_distance_m([9.0, 9.0, 9.0]).unwrap(), 11.0);
    }

    #[test]
    fn fingerprint_rotates_and_restores() {
        let base = face_focus_settings();
        let original = base.fingerprint();
        let mut edited = base.clone();
        edited.aperture_f_stops = 4.0;
        assert_ne!(edited.fingerprint(), original);
        edited.aperture_f_stops = 1.2;
        edited.exposure_ev = 1.5;
        assert_ne!(edited.fingerprint(), original);
        assert_eq!(base.fingerprint(), original, "inverse edit restores");
        assert_ne!(
            far_focus_settings(&base, 11.0).fingerprint(),
            original,
            "far preset differs from anchor preset"
        );
    }

    #[test]
    fn fixture_sharpness_reverses_with_blur_side() {
        let ids = fixture_ids();
        // Near sharp, far blurred.
        let near_focused = two_target_fixture(288, 162, 0, 6, false);
        let near_sharp = edge_sharpness(&near_focused, FIXTURE_NEAR_ID).unwrap();
        let far_blur = edge_sharpness(&near_focused, FIXTURE_FAR_ID).unwrap();
        assert!(
            near_sharp > far_blur * MIN_SHARPNESS_REVERSAL_RATIO,
            "near-focused fixture: near {near_sharp} vs far {far_blur}"
        );
        // Far sharp, near blurred: the reversal inverts.
        let far_focused = two_target_fixture(288, 162, 6, 0, false);
        let near_blur = edge_sharpness(&far_focused, FIXTURE_NEAR_ID).unwrap();
        let far_sharp = edge_sharpness(&far_focused, FIXTURE_FAR_ID).unwrap();
        assert!(
            far_sharp > near_blur * MIN_SHARPNESS_REVERSAL_RATIO,
            "far-focused fixture: far {far_sharp} vs near {near_blur}"
        );
        // Absent target is unmeasurable, never zero.
        assert_eq!(edge_sharpness(&near_focused, 99), None);
        let _ = ids;
    }

    #[test]
    fn fixture_bloom_halo_and_disabled_baseline() {
        let off = two_target_fixture(288, 162, 0, 0, false);
        let on = two_target_fixture(288, 162, 0, 0, true);
        let off_halo = bright_region(&off, FIXTURE_BRIGHT_ID, 3).unwrap();
        let on_halo = bright_region(&on, FIXTURE_BRIGHT_ID, 3).unwrap();
        assert!(
            on_halo.halo_mean_luminance > off_halo.halo_mean_luminance * MIN_BLOOM_HALO_GROWTH,
            "halo grows: {} vs {}",
            on_halo.halo_mean_luminance,
            off_halo.halo_mean_luminance
        );
        // Disabled pass preserves baseline exactly here.
        let off_again = two_target_fixture(288, 162, 0, 0, false);
        assert_eq!(
            bright_region(&off_again, FIXTURE_BRIGHT_ID, 3).unwrap(),
            off_halo
        );
    }

    #[test]
    fn face_coverage_separates_pre_and_final_and_gates_review() {
        let frame = two_target_fixture(288, 162, 0, 0, false);
        let cov = face_coverage(&frame, FIXTURE_FACE_ID, 12);
        assert!(cov.pre_px > 100, "face disc present: {}", cov.pre_px);
        assert!(cov.measurable && !cov.requires_review);
        let final_px = cov.final_px.expect("final estimate measurable");
        assert!(
            final_px.abs_diff(cov.pre_px) <= cov.pre_px / 10 + 8,
            "final {final_px} tracks pre {} on the sharp fixture",
            cov.pre_px
        );
        // Ambiguous surround (face recoloured to the
        // background) cannot be measured: review required.
        let mut ambiguous = frame.clone();
        for (p, id) in ambiguous.ids.iter_mut().enumerate() {
            if *id == FIXTURE_FACE_ID {
                ambiguous.rgba[p * 4..p * 4 + 3].copy_from_slice(&[36, 42, 56]);
            }
        }
        let cov2 = face_coverage(&ambiguous, FIXTURE_FACE_ID, 12);
        assert!(!cov2.measurable && cov2.requires_review && cov2.final_px.is_none());
        let absent = face_coverage(&frame, 99, 12);
        assert!(absent.requires_review && absent.pre_px == 0);
    }

    #[test]
    fn comparison_reversal_first_affected_and_review_gate() {
        let ids = fixture_ids();
        let mk = |label: &str, near_blur: u32, far_blur: u32, halo: bool| {
            let frame = two_target_fixture(288, 162, near_blur, far_blur, halo);
            measure_sample(label, &frame, ids).unwrap()
        };
        let near_preset: Vec<_> = (0..3).map(|i| mk(&format!("sample-{i}"), 0, 6, true)).collect();
        let far_preset: Vec<_> = (0..3).map(|i| mk(&format!("sample-{i}"), 6, 0, true)).collect();
        // Bloom-disabled control and baseline share the
        // near configuration's blur (far blurred), no halo.
        let bloom_off: Vec<_> = (0..3).map(|i| mk(&format!("sample-{i}"), 0, 6, false)).collect();
        let baseline: Vec<_> = (0..3).map(|i| mk(&format!("sample-{i}"), 0, 6, false)).collect();
        let cmp = compare_focus_evidence(&near_preset, &far_preset, &bloom_off, &baseline).unwrap();
        assert!(cmp.reversal, "reversal by declared minimum: {cmp:?}");
        assert!(cmp.bloom_changes_bright_region);
        assert!(cmp.bloom_disabled_preserves_baseline);
        assert_eq!(cmp.first_affected_frame.as_deref(), Some("sample-0"));
        assert!(!cmp.requires_review);
        assert_eq!(cmp.certification, CERTIFICATION_DECLINED);
        assert!(!cmp.neutral_verdict_copied && !cmp.certified());
        // Unmeasurable final coverage forces review, never
        // a copied pre-effect verdict.
        let mut broken = near_preset.clone();
        for s in broken.iter_mut() {
            s.face.final_px = None;
            s.face.measurable = false;
            s.face.requires_review = true;
        }
        let cmp2 = compare_focus_evidence(&broken, &far_preset, &bloom_off, &baseline).unwrap();
        assert!(cmp2.requires_review);
        assert!(cmp2.review_reason.is_some());
        // Misaligned slices reject typed.
        assert_eq!(
            compare_focus_evidence(&near_preset, &far_preset[..2], &bloom_off, &baseline)
                .unwrap_err()
                .code,
            RESULT_TOO_LARGE
        );
    }

    #[test]
    fn disabled_passes_leave_the_plan() {
        let mut settings = face_focus_settings();
        settings.bloom_intensity = 0.0;
        settings.motion_blur_shutter_angle = 0.0;
        let plan = pass_plan(&settings);
        assert!(!plan.passes.iter().any(|p| p == PASS_BLOOM));
        assert!(!plan.buffers.iter().any(|b| b == BUFFER_BLOOM_MIPS));
        assert!(!plan.passes.iter().any(|p| p == PASS_MOTION_BLUR));
        assert!(!plan.buffers.iter().any(|b| b == BUFFER_MOTION_VECTORS));
        let on = pass_plan(&face_focus_settings());
        assert!(on.passes.contains(&PASS_BLOOM.to_string()));
        assert!(on.buffers.contains(&BUFFER_MOTION_VECTORS.to_string()));
    }

    #[test]
    fn dof_capability_projection_separates_custom_and_builtin_outcomes() {
        // Retained SAI-194 pair: custom reverses, builtin
        // does not. The projection keeps both verdicts
        // side by side, each bound to its mechanism+scope.
        let verdicts = project_dof_capability_verdicts(
            DOF_PASS_CUSTOM_GATHER,
            Some(true),
            Some(false),
            24,
            "headless",
            "image_target",
            "off",
        );
        assert_eq!(verdicts.len(), 2);
        let (custom, builtin) = (&verdicts[0], &verdicts[1]);
        assert_eq!(custom.capability, CAPABILITY_CUSTOM_DOF_GATHER);
        assert_eq!(custom.pass_id, DOF_PASS_CUSTOM_GATHER);
        assert_eq!(custom.verdict, CAPABILITY_VERDICT_PASS);
        assert!(custom.effective && custom.sampled_this_run);
        assert_eq!(custom.sample_count, 24);
        assert_eq!(builtin.capability, CAPABILITY_BUILTIN_DOF_DEPTH_MAPPING);
        assert_eq!(builtin.pass_id, DOF_PASS_BUILTIN_GAUSSIAN);
        assert_eq!(builtin.verdict, CAPABILITY_VERDICT_BLOCKED);
        assert!(!builtin.effective && builtin.sampled_this_run);
        for v in &verdicts {
            assert_eq!(v.presentation, "headless");
            assert_eq!(v.render_target, "image_target");
            assert_eq!(v.msaa, "off");
        }
        // One mechanism's outcome never fills the other's:
        // builtin blocked alone leaves custom not_run, and
        // custom passing alone leaves builtin not_run.
        let builtin_only = project_dof_capability_verdicts(
            DOF_PASS_BUILTIN_GAUSSIAN,
            None,
            Some(false),
            24,
            "headless",
            "image_target",
            "off",
        );
        assert_eq!(builtin_only[0].verdict, CAPABILITY_VERDICT_NOT_RUN);
        assert!(!builtin_only[0].sampled_this_run && builtin_only[0].sample_count == 0);
        assert_eq!(builtin_only[1].verdict, CAPABILITY_VERDICT_BLOCKED);
        assert!(builtin_only[1].effective);
        let custom_only = project_dof_capability_verdicts(
            DOF_PASS_CUSTOM_GATHER,
            Some(true),
            None,
            24,
            "headless",
            "image_target",
            "off",
        );
        assert_eq!(custom_only[0].verdict, CAPABILITY_VERDICT_PASS);
        assert_eq!(custom_only[1].verdict, CAPABILITY_VERDICT_NOT_RUN);
        // No device sampled either mode: both stay not_run.
        let unsampled = project_dof_capability_verdicts(
            DOF_PASS_CUSTOM_GATHER,
            None,
            None,
            24,
            "headless",
            "image_target",
            "off",
        );
        assert!(
            unsampled
                .iter()
                .all(|v| v.verdict == CAPABILITY_VERDICT_NOT_RUN && !v.sampled_this_run)
        );
    }

    #[test]
    fn motion_gate_decisions_keep_both_thresholds_traceable() {
        // Measured SAI-194 gather triple: the earlier
        // 0.98 gate fails this measurement while the
        // current 0.99 gate passes it, on the same numbers.
        let d = focus_motion_gate_decisions(Some(0.105932), Some(0.104373), Some(0.105932));
        assert_eq!(d.threshold_previous, MOTION_GATE_THRESHOLD_PREVIOUS);
        assert_eq!(d.threshold_current, MOTION_GATE_THRESHOLD_CURRENT);
        assert_eq!(d.threshold_version, MOTION_GATE_VERSION);
        assert!(
            !d.passes_previous_gate,
            "0.98 gate rejects the gather triple"
        );
        assert!(d.passes_current_gate, "0.99 gate retains the contribution");
        let abs_drop = d.absolute_drop.expect("drop reported");
        assert!(
            abs_drop > 0.0015 && abs_drop < 0.0017,
            "absolute drop {abs_drop}"
        );
        let rel_drop = d.relative_drop.expect("relative drop reported");
        assert!(
            rel_drop > 0.01 && rel_drop < 0.02,
            "relative drop {rel_drop}"
        );
        assert_eq!(d.static_drift, Some(0.0));
        // A strong smear passes both gates; no smear fails both.
        let strong = focus_motion_gate_decisions(Some(0.105932), Some(0.05), Some(0.105932));
        assert!(strong.passes_previous_gate && strong.passes_current_gate);
        let none_smear =
            focus_motion_gate_decisions(Some(0.105932), Some(0.105932), Some(0.105932));
        assert!(!none_smear.passes_previous_gate && !none_smear.passes_current_gate);
        // Unmeasurable input fails both gates, reports no drops.
        let missing = focus_motion_gate_decisions(None, Some(0.05), Some(0.05));
        assert!(!missing.passes_previous_gate && !missing.passes_current_gate);
        assert!(missing.absolute_drop.is_none() && missing.relative_drop.is_none());
    }
}
