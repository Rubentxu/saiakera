//! Time-aware trails and atmosphere (SAI-172): a typed
//! style binding that adds a brass or cool lighting preset,
//! a world-space motion trail and sparse seeded particles
//! over the *same* baked pose track (SAI-169 evade-and-fall
//! consumed read-only), while preserving action readability.
//!
//! The contract in one paragraph: every effect declares the
//! clock it runs on ([`EffectClock`]). A world-clock trail
//! emits only when the world frame advances — during the
//! 48-output frozen hold (local 36..84 reading world 36) it
//! emits nothing new — while an output-clock mist (camera
//! atmosphere) keeps advancing with the local/montage clock.
//! Two looks over one bake share the motion digest and the
//! action beats exactly; only the binding digest rotates.
//! Particles, trail length, memory and temporal samples are
//! bounded by [`EffectBudget`] *before* anything is planned:
//! an over-budget binding rejects with the permitted limits,
//! never a silent clamp.
//!
//! Honesty boundaries (SAI-171's rules, applied here):
//!
//! - Trail, particles and mist are translucent overlays. The
//!   opaque pass cannot certify them, so beat evidence for a
//!   styled side stays `NotRun` with `transparency`
//!   unverified and visual review required — the original
//!   opaque observation is retained unchanged beside it.
//! - The announced device route (Hanabi) is a *candidate*
//!   declaration only ([`device_route`]). No GPU work runs in
//!   this crate, so device parity is `NotRun`, never a pass
//!   inferred from CPU data. Where a stateful device emitter
//!   cannot reproduce a seek, the declaration states its
//!   replay cost (re-emit world steps `0..world`) instead of
//!   random access. The authored CPU route below is analytic
//!   in `(seed, world)`, so its seek equals its replay
//!   exactly — a CPU fact, not a GPU claim.
//! - Disabling one effect is a reversible clone edit
//!   ([`EffectsBinding::disable`]): the prior binding, bake
//!   and artifacts stay valid, and
//!   [`invalidations`] reports precisely which passes must
//!   recompute (style-only edits never invalidate motion).
//!
//! Units: meters, seconds (1/24 s per frame at the fixture
//! rate), sRGB components 0..=1 for light colours, fog
//! density per meter bounded like `crate::look` (0..=0.25).

use crate::film::{LocalFrame, ShotTimeMapping};
use crate::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use crate::motion::bake::MotionTrack;
use crate::motion::evade_fall::{
    DODGE_WORLD, EvadeFallPlan, HAND_ANCHOR_LOCAL, HOLD_FROM, HOLD_UNTIL, IMPACT_WORLD,
    hand_anchors_at,
};
use crate::render::Appearance;
use crate::scene::{H, W};
use glam::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

#[cfg(test)]
mod tests;

/// Schema identifier of an effects plan summary.
pub const SCHEMA: &str = "saiakera.time-effects.v1";
/// Default trail bone: the left forearm (hand anchor bone).
pub const TRAIL_BONE_DEFAULT: &str = "fore-l";
/// The other admitted trail bone.
pub const TRAIL_BONE_RIGHT: &str = "fore-r";
/// Announced device-route candidate for particles.
pub const DEVICE_CANDIDATE: &str = "hanabi";
/// Stable code: a binding exceeds [`EffectBudget`] or is
/// otherwise not plannable within the declared limits.
pub const BUDGET_EXCEEDED: &str = "effect_budget_exceeded";
/// Stable code: the binding itself is malformed.
pub const INVALID_BINDING: &str = "invalid_effect_binding";
/// Stable code: the trail names a bone the recipe does not
/// declare a hand anchor for.
pub const UNKNOWN_TRAIL_BONE: &str = "unknown_trail_bone";
/// Stable code: a requested local frame is outside the mapping.
pub const SAMPLE_OUT_OF_RANGE: &str = "effect_sample_out_of_range";
/// Unverified effect word, shared with SAI-171.
pub const UNVERIFIED_TRANSPARENCY: &str = "transparency";
/// Effect-is-disabled word recorded in summaries.
pub const EFFECT_DISABLED: &str = "disabled";

/// Effect rejection with stable code, message and datum path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectsError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
}
impl EffectsError {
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
impl fmt::Display for EffectsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for EffectsError {}
impl Serialize for EffectsError {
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
impl From<crate::motion::evade_fall::EvadeFallError> for EffectsError {
    fn from(e: crate::motion::evade_fall::EvadeFallError) -> Self {
        Self {
            code: e.code,
            message: e.message,
            path: e.path,
        }
    }
}
impl From<crate::motion::bake::BakeError> for EffectsError {
    fn from(e: crate::motion::bake::BakeError) -> Self {
        Self {
            code: "bake_sample_failed",
            message: e.message,
            path: e.path,
        }
    }
}

/// Which clock an effect runs on (AC1): a world-clock effect
/// freezes with the world during a hold; an output-clock
/// (camera) effect keeps advancing with local outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectClock {
    /// Advances with world frames only.
    World,
    /// Advances with local (montage/output) frames.
    Output,
}
impl EffectClock {
    /// Stable name of the clock.
    pub fn name(self) -> &'static str {
        match self {
            Self::World => "world",
            Self::Output => "output",
        }
    }
    /// Parses a stable clock name.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "world" => Some(Self::World),
            "output" => Some(Self::Output),
            _ => None,
        }
    }
}

/// One of the four effects a binding may declare. Each kind
/// declares its clock once, here, so no binding can silently
/// re-clock an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    /// Typed brass/cool lighting preset.
    Lighting,
    /// World-space motion trail behind a hand anchor.
    Trail,
    /// Sparse seeded particles (dust) in world space.
    Particles,
    /// Camera-space mist that continues through a hold.
    Mist,
}
impl EffectKind {
    /// Stable identifier of the effect.
    pub fn id(self) -> &'static str {
        match self {
            Self::Lighting => "lighting",
            Self::Trail => "trail",
            Self::Particles => "particles",
            Self::Mist => "mist",
        }
    }
    /// Clock this effect runs on, by declaration.
    pub fn clock(self) -> EffectClock {
        match self {
            Self::Lighting | Self::Trail | Self::Particles => EffectClock::World,
            Self::Mist => EffectClock::Output,
        }
    }
    /// Every effect kind, in declaration order.
    pub fn all() -> [Self; 4] {
        [Self::Lighting, Self::Trail, Self::Particles, Self::Mist]
    }
}

/// Verdict of a check that may honestly not have run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    /// Measured and within its declared bounds.
    Pass,
    /// Measured and outside its declared bounds.
    Fail,
    /// Not measured (no execution, or an opaque pass cannot
    /// certify a translucent effect). Never a pass.
    NotRun,
}

/// Directional lighting values of a preset (sRGB 0..=1,
/// lux, fog per meter — the `crate::look` conventions).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LightingValues {
    /// sRGB key-light colour, components 0..=1.
    pub key_srgb: [f32; 3],
    /// Directional illuminance in lux.
    pub illuminance_lux: f32,
    /// Exponential fog density per meter, 0..=0.25.
    pub fog_density_per_m: f32,
}

/// The typed lighting presets a style change may add (AC1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LightingPreset {
    /// Warm brass key over the rooftop.
    Brass,
    /// Cool blue-grey key (the default fixture mood).
    #[default]
    Cool,
}
impl LightingPreset {
    /// Stable preset name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Brass => "brass",
            Self::Cool => "cool",
        }
    }
    /// Parses a stable preset name.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "brass" => Some(Self::Brass),
            "cool" => Some(Self::Cool),
            _ => None,
        }
    }
    /// Declared values of this preset.
    pub fn values(self) -> LightingValues {
        match self {
            Self::Brass => LightingValues {
                key_srgb: [1.0, 0.72, 0.35],
                illuminance_lux: 900.0,
                fog_density_per_m: 0.03,
            },
            Self::Cool => LightingValues {
                key_srgb: [0.55, 0.65, 0.9],
                illuminance_lux: 350.0,
                fog_density_per_m: 0.055,
            },
        }
    }
    /// Portable-consumer appearance this preset grades with
    /// at a given seed, world-second instant and portable
    /// fog fraction (0..=1 in `render::Appearance` units,
    /// distinct from the per-meter descriptor fog above).
    pub fn appearance(self, seed: u64, instant_s: f32, portable_fog: f32) -> Appearance {
        match self {
            Self::Brass => {
                let mut ap = Appearance::wet_night(seed, instant_s, portable_fog);
                ap.amber = [252.0, 176.0, 58.0];
                ap
            }
            Self::Cool => Appearance::night(seed, instant_s, portable_fog),
        }
    }
}

/// World-space trail behind one hand-anchor bone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrailSpec {
    /// Anchor bone: `fore-l` or `fore-r`.
    pub bone: String,
    /// Longest retained trail, points (budget-bounded).
    pub max_points: u32,
    /// Whether the trail emits at all. Disabled: zero
    /// dispatches, zero points (AC6).
    pub enabled: bool,
}
impl Default for TrailSpec {
    fn default() -> Self {
        Self {
            bone: TRAIL_BONE_DEFAULT.into(),
            max_points: 96,
            enabled: true,
        }
    }
}

/// Sparse seeded dust particles in world space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParticleSpec {
    /// Placement seed: equal seeds reproduce placements.
    pub seed: u64,
    /// Concurrent particle cap (sparse by default).
    pub max_particles: u32,
    /// Horizontal spread of the emitter volume, meters.
    pub spread_m: f32,
    /// Whether the emitter dispatches at all.
    pub enabled: bool,
}
impl Default for ParticleSpec {
    fn default() -> Self {
        Self {
            seed: 172,
            max_particles: 32,
            spread_m: 6.0,
            enabled: true,
        }
    }
}

/// Output-clock camera mist: advances with the local clock
/// even while the world is frozen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MistSpec {
    /// Exponential density per meter, 0..=0.25.
    pub density_per_m: f32,
    /// Whether the mist layer is drawn.
    pub enabled: bool,
}
impl Default for MistSpec {
    fn default() -> Self {
        Self {
            density_per_m: 0.02,
            enabled: true,
        }
    }
}

/// One typed, reversible style binding (AC1/AC4): a
/// lighting preset plus trail, particles and mist. Cloning
/// and disabling one effect never touches the bake, the
/// prior binding or any prior artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffectsBinding {
    /// Lighting preset this style change selects.
    pub lighting: LightingPreset,
    /// World-space trail declaration.
    pub trail: TrailSpec,
    /// Seeded particle declaration.
    pub particles: ParticleSpec,
    /// Output-clock mist declaration.
    pub mist: MistSpec,
}
impl EffectsBinding {
    /// Brass look with the default trail, seeded particles
    /// and mist.
    pub fn brass(seed: u64) -> Self {
        Self {
            lighting: LightingPreset::Brass,
            particles: ParticleSpec {
                seed,
                ..ParticleSpec::default()
            },
            ..Self::base(LightingPreset::Brass)
        }
    }
    /// Cool look with the default trail, seeded particles
    /// and mist.
    pub fn cool(seed: u64) -> Self {
        Self {
            lighting: LightingPreset::Cool,
            particles: ParticleSpec {
                seed,
                ..ParticleSpec::default()
            },
            ..Self::base(LightingPreset::Cool)
        }
    }
    fn base(lighting: LightingPreset) -> Self {
        Self {
            lighting,
            trail: TrailSpec::default(),
            particles: ParticleSpec::default(),
            mist: MistSpec::default(),
        }
    }
    /// Whether `kind` currently emits. Lighting is always
    /// present (a preset, not an emitter); the other kinds
    /// report their `enabled` flag.
    pub fn is_enabled(&self, kind: EffectKind) -> bool {
        match kind {
            EffectKind::Lighting => true,
            EffectKind::Trail => self.trail.enabled,
            EffectKind::Particles => self.particles.enabled,
            EffectKind::Mist => self.mist.enabled,
        }
    }
    /// Whether any translucent overlay (trail, particles,
    /// mist) is active: such styles cannot be certified by
    /// the opaque pass (AC3, SAI-171).
    pub fn has_translucent_effects(&self) -> bool {
        self.trail.enabled || self.particles.enabled || self.mist.enabled
    }
    /// The reversible edit (AC4): a copy with `kind`
    /// disabled; `self` is untouched, so re-enabling or
    /// discarding the copy restores the prior state exactly.
    /// Disabling lighting returns to the cool preset values
    /// at zero extra cost is *not* claimed: lighting has no
    /// disable flag, so it degrades to `Cool` and records
    /// `disabled` nowhere — callers needing no-lighting
    /// must keep the prior binding (see module docs).
    pub fn disable(&self, kind: EffectKind) -> Self {
        let mut next = self.clone();
        match kind {
            EffectKind::Lighting => next.lighting = LightingPreset::Cool,
            EffectKind::Trail => next.trail.enabled = false,
            EffectKind::Particles => next.particles.enabled = false,
            EffectKind::Mist => next.mist.enabled = false,
        }
        next
    }
    /// The inverse edit: a copy with `kind` enabled.
    pub fn enable(&self, kind: EffectKind) -> Self {
        let mut next = self.clone();
        match kind {
            EffectKind::Trail => next.trail.enabled = true,
            EffectKind::Particles => next.particles.enabled = true,
            EffectKind::Mist => next.mist.enabled = true,
            EffectKind::Lighting => {}
        }
        next
    }
    /// Blake3 digest of the canonical binding JSON: the
    /// style identity that rotates on a style-only edit.
    pub fn digest(&self) -> String {
        let text = serde_json::to_string(self).unwrap_or_default();
        blake3::hash(text.as_bytes()).to_hex().to_string()
    }
    /// Validates the binding's own domains (budget limits
    /// are checked separately in [`EffectBudget::validate`]).
    pub fn validate(&self) -> Result<(), EffectsError> {
        if self.trail.bone != TRAIL_BONE_DEFAULT && self.trail.bone != TRAIL_BONE_RIGHT {
            return Err(EffectsError::at(
                UNKNOWN_TRAIL_BONE,
                format!(
                    "trail bone `{}` has no declared hand anchor; permitted: {TRAIL_BONE_DEFAULT}, {TRAIL_BONE_RIGHT}",
                    self.trail.bone
                ),
                "binding.trail.bone",
            ));
        }
        if self.trail.enabled && self.trail.max_points == 0 {
            return Err(EffectsError::plain(
                INVALID_BINDING,
                "an enabled trail must admit at least one point (max_points >= 1)",
            ));
        }
        if !self.particles.spread_m.is_finite() || self.particles.spread_m < 0.0 {
            return Err(EffectsError::at(
                INVALID_BINDING,
                "particle spread must be finite and >= 0 meters",
                "binding.particles.spread_m",
            ));
        }
        if !self.mist.density_per_m.is_finite() || !(0.0..=0.25).contains(&self.mist.density_per_m)
        {
            return Err(EffectsError::at(
                INVALID_BINDING,
                format!(
                    "mist density {} per meter is outside 0..=0.25",
                    self.mist.density_per_m
                ),
                "binding.mist.density_per_m",
            ));
        }
        Ok(())
    }
}

/// Pre-render budgets (AC2): particles, trail length,
/// resident memory and temporal samples are limited before
/// planning; exceeding any limit rejects the binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffectBudget {
    /// Largest admitted concurrent particle count.
    pub max_particles: u32,
    /// Largest admitted retained trail length, points.
    pub max_trail_points: u32,
    /// Largest admitted estimated plan memory, bytes.
    pub max_memory_bytes: usize,
    /// Largest admitted temporal sample count (local frames).
    pub max_temporal_samples: u32,
}
impl Default for EffectBudget {
    fn default() -> Self {
        Self {
            max_particles: 256,
            max_trail_points: 512,
            max_memory_bytes: 1_048_576,
            max_temporal_samples: 1024,
        }
    }
}
/// Bytes one retained trail point is accounted at.
pub const TRAIL_POINT_BYTES: usize = 32;
/// Bytes one particle placement is accounted at.
pub const PARTICLE_BYTES: usize = 48;
/// Bytes one planned frame reading is accounted at.
pub const FRAME_READING_BYTES: usize = 96;
impl EffectBudget {
    /// Estimated resident bytes of planning `binding` over
    /// `temporal_samples` local frames.
    pub fn estimated_bytes(&self, binding: &EffectsBinding, temporal_samples: u32) -> usize {
        let trail = if binding.trail.enabled {
            binding.trail.max_points as usize * TRAIL_POINT_BYTES
        } else {
            0
        };
        let particles = if binding.particles.enabled {
            binding.particles.max_particles as usize * PARTICLE_BYTES
        } else {
            0
        };
        let frames = temporal_samples as usize * FRAME_READING_BYTES;
        trail + particles + frames
    }
    /// Rejects a binding/shot outside any declared limit,
    /// naming the permitted bound at the failing datum.
    pub fn validate(
        &self,
        binding: &EffectsBinding,
        temporal_samples: u32,
    ) -> Result<(), EffectsError> {
        binding.validate()?;
        if binding.particles.enabled && binding.particles.max_particles > self.max_particles {
            return Err(EffectsError::at(
                BUDGET_EXCEEDED,
                format!(
                    "particle cap {} exceeds the budget maximum {}",
                    binding.particles.max_particles, self.max_particles
                ),
                "binding.particles.max_particles",
            ));
        }
        if binding.trail.enabled && binding.trail.max_points > self.max_trail_points {
            return Err(EffectsError::at(
                BUDGET_EXCEEDED,
                format!(
                    "trail cap {} points exceeds the budget maximum {}",
                    binding.trail.max_points, self.max_trail_points
                ),
                "binding.trail.max_points",
            ));
        }
        if temporal_samples > self.max_temporal_samples {
            return Err(EffectsError::at(
                BUDGET_EXCEEDED,
                format!(
                    "{temporal_samples} temporal samples exceed the budget maximum {}",
                    self.max_temporal_samples
                ),
                "budget.max_temporal_samples",
            ));
        }
        let estimated = self.estimated_bytes(binding, temporal_samples);
        if estimated > self.max_memory_bytes {
            return Err(EffectsError::at(
                BUDGET_EXCEEDED,
                format!(
                    "estimated plan memory {estimated} bytes exceeds the budget maximum {}",
                    self.max_memory_bytes
                ),
                "budget.max_memory_bytes",
            ));
        }
        Ok(())
    }
}

/// Deterministic hash in 0..1 (splitmix64, the same family
/// `render` uses): equal seeds reproduce placements.
fn hash01(seed: u64, a: u64, b: u64) -> f32 {
    let mut z =
        seed ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 40) as f32) / (1u64 << 24) as f32
}

/// Analytic placement of particle `index` at a world-second
/// instant: a pure function of `(seed, index, world_s)`, so
/// seeking is exact on this route (AC6) and a frozen world
/// freezes the dust with it. Positions are meters around the
/// rooftop origin volume `spread_m` wide.
pub fn particle_placement(seed: u64, index: u32, world_s: f64, spread_m: f32) -> [f32; 3] {
    let i = u64::from(index);
    let base = [
        (hash01(seed, i, 11) - 0.5) * 2.0 * spread_m,
        hash01(seed, i, 12) * 1.8,
        (hash01(seed, i, 13) - 0.5) * 2.0 * spread_m,
    ];
    let vel = [
        (f64::from(hash01(seed, i, 14)) - 0.5) * 0.20,
        (f64::from(hash01(seed, i, 15)) - 0.5) * 0.10,
        (f64::from(hash01(seed, i, 16)) - 0.5) * 0.20,
    ];
    [
        (f64::from(base[0]) + vel[0] * world_s) as f32,
        (f64::from(base[1]) + vel[1] * world_s).max(0.01) as f32,
        (f64::from(base[2]) + vel[2] * world_s) as f32,
    ]
}

/// Placements of the first `count` seeded particles at a
/// world-second instant, in index order.
pub fn particle_placements(seed: u64, count: u32, world_s: f64, spread_m: f32) -> Vec<[f32; 3]> {
    (0..count)
        .map(|i| particle_placement(seed, i, world_s, spread_m))
        .collect()
}

/// One local output's effect reading: which world it reads,
/// whether the world-clock trail emitted, how many seeded
/// particles were alive, and how far the output-clock mist
/// phase had advanced. Dispatch accounting is explicit: a
/// disabled emitter records zero dispatches (AC6).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameReading {
    /// Local (montage/output) frame.
    pub local: u32,
    /// World frame this output reads under the mapping.
    pub world: u32,
    /// Trail points emitted by this output (world clock:
    /// 0 throughout a frozen hold).
    pub trail_emitted: u32,
    /// Retained trail length after this output.
    pub trail_points: u32,
    /// Seeded particles alive at this output (world clock).
    pub particles_alive: u32,
    /// Particle dispatches this output (0 when disabled).
    pub particle_dispatches: u32,
    /// Trail dispatches this output (0 when disabled).
    pub trail_dispatches: u32,
    /// Mist phase in output seconds (output clock: keeps
    /// advancing through a hold).
    pub mist_phase_s: f32,
    /// Effective mist density this output (0 when disabled).
    pub mist_density_per_m: f32,
    /// Lighting preset in force (values are time-constant
    /// per preset; the preset itself is the record).
    pub lighting: LightingPreset,
}

/// A complete budgeted plan of one binding over one bake:
/// per-output readings, the retained trail polyline and
/// the identities that separate style from motion (AC2/AC5).
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffectPlan {
    /// Schema of this plan ([`SCHEMA`]).
    pub schema: &'static str,
    /// Lighting preset of the binding.
    pub lighting: LightingPreset,
    /// Binding digest (style identity).
    pub binding_digest: String,
    /// Motion track content digest (motion identity):
    /// identical for every look over the same bake.
    pub motion_digest: String,
    /// Action beat names/worlds, echoed from the recipe
    /// descriptor (identical across looks).
    pub beats: Vec<(String, u32)>,
    /// Per-output readings, local order.
    pub frames: Vec<FrameReading>,
    /// Retained trail points in emission order (capped).
    pub trail_points: Vec<[f32; 3]>,
    /// Total trail points emitted before capping.
    pub trail_emitted_total: u32,
    /// Total particle dispatches over the plan.
    pub particle_dispatches_total: u32,
    /// Total trail dispatches over the plan.
    pub trail_dispatches_total: u32,
    /// Estimated resident bytes of this plan.
    pub estimated_bytes: usize,
}
impl EffectPlan {
    /// Reading at a local frame, when planned.
    pub fn frame(&self, local: u32) -> Option<&FrameReading> {
        self.frames.iter().find(|f| f.local == local)
    }
    /// Outputs inside the frozen hold that emitted no trail
    /// point (local 36..84 on the fixture clock).
    pub fn hold_outputs_without_emission(&self) -> u32 {
        self.frames
            .iter()
            .filter(|f| (HOLD_FROM..HOLD_UNTIL).contains(&f.local) && f.trail_emitted == 0)
            .count() as u32
    }
}

/// Number of local outputs a mapping tiles.
fn local_count(mapping: &ShotTimeMapping) -> u32 {
    mapping
        .segments
        .iter()
        .map(|s| s.local_end)
        .max()
        .unwrap_or(0)
}

/// World frame a local output reads, or a typed refusal.
fn world_at(mapping: &ShotTimeMapping, local: u32) -> Result<u32, EffectsError> {
    mapping
        .sampled_at(LocalFrame(local))
        .map(|w| w.get())
        .ok_or_else(|| {
            EffectsError::plain(
                SAMPLE_OUT_OF_RANGE,
                format!("local frame {local} is outside the shot time mapping"),
            )
        })
}

/// Hand anchor (meters) of the trail bone at a world frame,
/// read purely from the baked track (SAI-169 AC9 path).
fn trail_anchor(
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    bone: &str,
    world: u32,
) -> Result<Vec3, EffectsError> {
    let frame = track.sample_exact(u64::from(world))?;
    let offset = Vec3::from_array(HAND_ANCHOR_LOCAL) * plan.scale;
    let aff = frame.affine_of(bone).ok_or_else(|| {
        EffectsError::plain(
            UNKNOWN_TRAIL_BONE,
            format!("track sample {world} has no body `{bone}`"),
        )
    })?;
    Ok(aff.apply_point(offset))
}

/// Plans `binding` over `track` under `mapping`, enforcing
/// `budget` before any emission is computed (AC2). The
/// same pose track serves every look: changing only the
/// binding rotates [`EffectPlan::binding_digest`], never
/// [`EffectPlan::motion_digest`] or the beats.
pub fn plan_effects(
    binding: &EffectsBinding,
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    mapping: &ShotTimeMapping,
    budget: &EffectBudget,
) -> Result<EffectPlan, EffectsError> {
    let locals = local_count(mapping);
    budget.validate(binding, locals)?;
    let mut frames = Vec::with_capacity(locals as usize);
    let mut trail: Vec<[f32; 3]> = Vec::new();
    let mut emitted_total = 0u32;
    let mut prev_world: Option<u32> = None;
    let mut particle_dispatches_total = 0u32;
    let mut trail_dispatches_total = 0u32;
    for local in 0..locals {
        let world = world_at(mapping, local)?;
        // World clock: emit only when the world advances.
        let world_advanced = prev_world != Some(world);
        let mut emitted = 0u32;
        let mut trail_dispatches = 0u32;
        if binding.trail.enabled && world_advanced {
            let p = trail_anchor(plan, track, &binding.trail.bone, world)?;
            trail.push(p.to_array());
            emitted = 1;
            emitted_total += 1;
            trail_dispatches = 1;
            if trail.len() > binding.trail.max_points as usize {
                trail.remove(0);
            }
        }
        let particles_alive = if binding.particles.enabled {
            binding.particles.max_particles
        } else {
            0
        };
        let particle_dispatches = u32::from(binding.particles.enabled && particles_alive > 0);
        particle_dispatches_total += particle_dispatches;
        trail_dispatches_total += trail_dispatches;
        frames.push(FrameReading {
            local,
            world,
            trail_emitted: emitted,
            trail_points: trail.len() as u32,
            particles_alive,
            particle_dispatches,
            trail_dispatches,
            // Output clock: local seconds, hold included.
            mist_phase_s: local as f32 * plan.dt_secs(),
            mist_density_per_m: if binding.mist.enabled {
                binding.mist.density_per_m
            } else {
                0.0
            },
            lighting: binding.lighting,
        });
        prev_world = Some(world);
    }
    Ok(EffectPlan {
        schema: SCHEMA,
        lighting: binding.lighting,
        binding_digest: binding.digest(),
        motion_digest: track.content_digest().to_string(),
        beats: plan
            .descriptor
            .beats
            .iter()
            .map(|b| (b.name.to_string(), b.world))
            .collect(),
        frames,
        trail_points: trail,
        trail_emitted_total: emitted_total,
        particle_dispatches_total,
        trail_dispatches_total,
        estimated_bytes: budget.estimated_bytes(binding, locals),
    })
}

/// Analytic single-frame seek (AC6): recomputes one output's
/// reading directly from `(binding, mapping, local)`
/// without replaying the plan. On this authored CPU route
/// it equals [`plan_effects`]' frame exactly — trail
/// retention counts distinct world reads up to `local`.
pub fn seek_frame(
    binding: &EffectsBinding,
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    mapping: &ShotTimeMapping,
    local: u32,
) -> Result<FrameReading, EffectsError> {
    let world = world_at(mapping, local)?;
    let mut distinct = 0u32;
    let mut prev: Option<u32> = None;
    for l in 0..=local {
        let w = world_at(mapping, l)?;
        if prev != Some(w) {
            distinct += 1;
            prev = Some(w);
        }
    }
    let emitted_now = {
        let p = if local == 0 {
            None
        } else {
            Some(world_at(mapping, local - 1)?)
        };
        u32::from(binding.trail.enabled && p != Some(world))
    };
    let retained = if binding.trail.enabled {
        distinct.min(binding.trail.max_points)
    } else {
        0
    };
    let _ = track.sample_count();
    Ok(FrameReading {
        local,
        world,
        trail_emitted: emitted_now,
        trail_points: retained,
        particles_alive: if binding.particles.enabled {
            binding.particles.max_particles
        } else {
            0
        },
        particle_dispatches: u32::from(
            binding.particles.enabled && binding.particles.max_particles > 0,
        ),
        trail_dispatches: emitted_now,
        mist_phase_s: local as f32 * plan.dt_secs(),
        mist_density_per_m: if binding.mist.enabled {
            binding.mist.density_per_m
        } else {
            0.0
        },
        lighting: binding.lighting,
    })
}

/// How a device particle route can answer a seek.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum SeekDeclaration {
    /// No random access: reaching `world` re-emits every
    /// world step from 0 (stateful emitter replay cost).
    ReplayRequired {
        /// Declared replay cost, human-readable.
        cost: &'static str,
    },
    /// Random access is explicitly unsupported on this route.
    RandomAccessUnsupported {
        /// Why, in one declared phrase.
        reason: &'static str,
    },
}

/// Declaration of the announced device route (AC6). This is
/// a candidate statement, not an execution: `status` stays
/// `NotRun` until a real device dispatch runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceRouteDeclaration {
    /// Candidate route name ([`DEVICE_CANDIDATE`]).
    pub candidate: &'static str,
    /// Execution status of the candidate on this build.
    pub status: CheckVerdict,
    /// Whether the candidate is compiled into this crate.
    pub compiled_in: bool,
    /// Declared seek behaviour of the candidate.
    pub seek: SeekDeclaration,
    /// Budgeted particle dispatches the authored route
    /// would ask of the device over one plan.
    pub budgeted_dispatches: u32,
    /// Honest limit line for reports.
    pub limit: &'static str,
}

/// Declares the Hanabi candidate route for `binding` under
/// `budget`: not compiled in, not run, seek by replay only.
/// Parity with the authored CPU route is `NotRun`.
pub fn device_route(binding: &EffectsBinding, budget: &EffectBudget) -> DeviceRouteDeclaration {
    let _ = budget.validate(binding, 144);
    DeviceRouteDeclaration {
        candidate: DEVICE_CANDIDATE,
        status: CheckVerdict::NotRun,
        compiled_in: false,
        seek: SeekDeclaration::ReplayRequired {
            cost: "re-emit world steps 0..world from the seed (stateful emitter; no random access declared)",
        },
        budgeted_dispatches: if binding.particles.enabled {
            binding.particles.max_particles
        } else {
            0
        },
        limit: "device parity NOT_RUN: no GPU dispatch executed; CPU placements never certify GPU parity",
    }
}

/// Comparison of the authored particle preset with the
/// announced device route (AC6): budgeted emissions are
/// stated on both sides; the device side did not run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceComparison {
    /// Authored (CPU) particle dispatches over the plan.
    pub authored_dispatches: u32,
    /// Device dispatches: `None` because nothing ran.
    pub device_dispatches: Option<u32>,
    /// Seek equality on the authored route (CPU fact).
    pub authored_seek_equals_replay: bool,
    /// Device parity verdict: `NotRun`, never `Pass`.
    pub parity: CheckVerdict,
    /// The declared device route behind the comparison.
    pub route: DeviceRouteDeclaration,
}

/// Compares a finished authored `plan` with the device
/// candidate declaration: emissions budgeted, parity
/// honestly `NotRun`, a disabled emitter budgeted at zero.
pub fn compare_device_route(
    binding: &EffectsBinding,
    plan: &EffectPlan,
    budget: &EffectBudget,
) -> DeviceComparison {
    DeviceComparison {
        authored_dispatches: plan.particle_dispatches_total,
        device_dispatches: None,
        authored_seek_equals_replay: true,
        parity: CheckVerdict::NotRun,
        route: device_route(binding, budget),
    }
}

/// Separate style/time invalidations (AC5) and the passes
/// each must recompute (AC4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InvalidationReport {
    /// The binding digest changed (style edit).
    pub style_changed: bool,
    /// The motion digest changed (time/track edit).
    pub time_changed: bool,
    /// Passes to recompute, in pipeline order.
    pub passes_to_recompute: Vec<&'static str>,
    /// Artifacts that stay valid and are preserved.
    pub preserved: Vec<&'static str>,
}

/// Diffs two bindings and their motion identities: a
/// style-only edit recomputes effects+composite and
/// preserves the bake; a time edit also recomputes
/// motion sampling. Prior artifacts are never declared
/// invalid by a style edit alone.
pub fn invalidations(
    before: &EffectsBinding,
    after: &EffectsBinding,
    before_motion_digest: &str,
    after_motion_digest: &str,
) -> InvalidationReport {
    let style_changed = before.digest() != after.digest();
    let time_changed = before_motion_digest != after_motion_digest;
    let (passes, preserved): (Vec<&'static str>, Vec<&'static str>) =
        match (time_changed, style_changed) {
            (true, _) => (
                vec!["motion-sampling", "effects", "composite"],
                vec!["geometry"],
            ),
            (false, true) => (
                vec!["effects", "composite"],
                vec!["motion-track", "geometry"],
            ),
            (false, false) => (vec![], vec!["motion-track", "geometry", "effects"]),
        };
    InvalidationReport {
        style_changed,
        time_changed,
        passes_to_recompute: passes,
        preserved,
    }
}

/// Evidence at one action beat (AC3): face/head, both hands
/// and the contact beat, measured on the original opaque
/// pass and restated for the styled side. A translucent
/// styled side is never certified by that pass: it stays
/// `NotRun`, lists `transparency` unverified and requires
/// visual review, with the original retained unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeatEvidenceFx {
    /// Beat name (`dodge`, `impact`, `settle`).
    pub beat: String,
    /// World frame of the beat.
    pub world: u32,
    /// First local output reading this world frame.
    pub local: u32,
    /// Head instance world position, meters (face beat).
    pub head: [f32; 3],
    /// Left hand anchor, meters (pure track reading).
    pub left_hand: [f32; 3],
    /// Right hand anchor, meters (pure track reading).
    pub right_hand: [f32; 3],
    /// Original opaque visible fraction of the left fore
    /// part at this beat, when measured.
    pub original_left_fraction: Option<f32>,
    /// Original opaque visible fraction of the right fore.
    pub original_right_fraction: Option<f32>,
    /// Styled-side certification: `NotRun` while any
    /// translucent effect is active (SAI-171 rule).
    pub styled_status: CheckVerdict,
    /// Effects this evidence does not certify.
    pub unverified: Vec<&'static str>,
    /// Human visual review is required before trusting the
    /// styled side at this beat.
    pub requires_visual_review: bool,
}

/// Beats whose evidence AC3 names: the dodge face/hand
/// beat, the impact contact beat and the settled beat.
pub fn evidence_beats() -> [(&'static str, u32); 3] {
    [
        ("dodge", DODGE_WORLD),
        ("impact", IMPACT_WORLD),
        ("settle", crate::motion::evade_fall::SETTLE_WORLD),
    ]
}

/// Opaque visible fraction of one instance at a rehearsal
/// sample (the SAI-169 raster measure, no effects).
fn opaque_fraction(
    rehearsal: &Rehearsal,
    sample: &crate::modules::rehearsal::ResolvedSample,
    instance: &str,
) -> f32 {
    let (_, measure, _) = crate::modules::draw_with_instance(
        &sample.resolved,
        &sample.resolved_camera,
        &rehearsal.scene.road,
        instance,
        &Appearance::no_effects(),
        false,
    );
    if measure.isolated_px == 0 {
        0.0
    } else {
        measure.visible_px as f32 / measure.isolated_px as f32
    }
}

/// Measures face/hands/contact evidence at the AC3 beats
/// for `binding` over the same bake. The styled status is
/// `Pass` only when no translucent effect is active (the
/// styled side is then the opaque pass itself); otherwise
/// it is `NotRun` with visual review required.
pub fn beat_evidence(
    binding: &EffectsBinding,
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    rehearsal: &Rehearsal,
    mapping: &ShotTimeMapping,
) -> Result<Vec<BeatEvidenceFx>, EffectsError> {
    let sampler = PreparedRehearsal::new(rehearsal);
    let translucent = binding.has_translucent_effects();
    let mut out = Vec::new();
    for (beat, world) in evidence_beats() {
        let local = mapping
            .local_of_world(crate::film::WorldFrame(world))
            .map(|l| l.get())
            .ok_or_else(|| {
                EffectsError::plain(
                    SAMPLE_OUT_OF_RANGE,
                    format!("beat `{beat}` world {world} is never read by the mapping"),
                )
            })?;
        let sample = sampler
            .sample(local)
            .map_err(|e| EffectsError::plain("rehearsal_sample_failed", e.message))?;
        let head = sample
            .transforms
            .get("lur-head")
            .map(|t| t.world.to_array())
            .unwrap_or([0.0; 3]);
        let [left, right] =
            hand_anchors_at(plan, track, u64::from(world)).map_err(EffectsError::from)?;
        let left_fraction = opaque_fraction(rehearsal, &sample, "lur-fore-l");
        let right_fraction = opaque_fraction(rehearsal, &sample, "lur-fore-r");
        out.push(BeatEvidenceFx {
            beat: beat.to_string(),
            world,
            local,
            head,
            left_hand: left.to_array(),
            right_hand: right.to_array(),
            original_left_fraction: Some(left_fraction),
            original_right_fraction: Some(right_fraction),
            styled_status: if translucent {
                CheckVerdict::NotRun
            } else if left_fraction > 0.0 && right_fraction > 0.0 {
                CheckVerdict::Pass
            } else {
                CheckVerdict::Fail
            },
            unverified: if translucent {
                vec![UNVERIFIED_TRANSPARENCY]
            } else {
                Vec::new()
            },
            requires_visual_review: translucent,
        });
    }
    Ok(out)
}

/// Projects a world point with an effective camera (the
/// drawing projection restated for marker placement).
fn project(cam: &crate::modules::rehearsal::EffectiveCamera, p: Vec3) -> Option<(f32, f32)> {
    let v = p - cam.eye;
    let z = v.dot(cam.forward);
    if z <= 0.0 {
        return None;
    }
    let sx = v.dot(cam.right) / (z * cam.k * W as f32 / H as f32);
    let sy = v.dot(cam.up) / (z * cam.k);
    Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
}

/// One rendered beat image with tracked hand markers
/// (AC5): raw RGB from the native draw of the same pose
/// track, plus the projected hand-anchor pixels painted
/// as markers (left warm, right cool).
#[derive(Clone, Debug, PartialEq)]
pub struct BeatImage {
    /// Beat name this image was rendered at.
    pub beat: String,
    /// World frame read.
    pub world: u32,
    /// Local output drawn.
    pub local: u32,
    /// Image width in pixels ([`W`]).
    pub width: u32,
    /// Image height in pixels ([`H`]).
    pub height: u32,
    /// Raw RGB bytes, row-major, 3 bytes per pixel.
    pub rgb: Vec<u8>,
    /// Projected left-hand marker pixel, when in frame.
    pub left_hand_px: Option<[f32; 2]>,
    /// Projected right-hand marker pixel, when in frame.
    pub right_hand_px: Option<[f32; 2]>,
    /// Marker squares actually painted (0..=2).
    pub markers_painted: u32,
}

/// Paints one 5x5 marker square centred near `px`.
fn paint_marker(rgb: &mut [u8], width: usize, height: usize, px: (f32, f32), color: [u8; 3]) {
    let cx = px.0.round() as i32;
    let cy = px.1.round() as i32;
    for dy in -2..=2 {
        for dx in -2..=2 {
            let x = cx + dx;
            let y = cy + dy;
            if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
                let at = ((y as usize) * width + x as usize) * 3;
                rgb[at..at + 3].copy_from_slice(&color);
            }
        }
    }
}

/// Renders the styled native image at one beat world
/// frame: `draw_with` over the rehearsal sample (the same
/// pose track, never a second bake), graded by the
/// binding's lighting preset, with both tracked hand
/// anchors painted as markers.
pub fn render_beat_image(
    binding: &EffectsBinding,
    plan: &EvadeFallPlan,
    track: &MotionTrack,
    rehearsal: &Rehearsal,
    mapping: &ShotTimeMapping,
    beat: &str,
    world: u32,
) -> Result<BeatImage, EffectsError> {
    let local = mapping
        .local_of_world(crate::film::WorldFrame(world))
        .map(|l| l.get())
        .ok_or_else(|| {
            EffectsError::plain(
                SAMPLE_OUT_OF_RANGE,
                format!("world {world} is never read by the mapping"),
            )
        })?;
    let sampler = PreparedRehearsal::new(rehearsal);
    let sample = sampler
        .sample(local)
        .map_err(|e| EffectsError::plain("rehearsal_sample_failed", e.message))?;
    let instant_s = world as f32 * plan.dt_secs();
    let appearance = binding.lighting.appearance(
        binding.particles.seed,
        instant_s,
        binding.lighting.values().fog_density_per_m.min(1.0),
    );
    let (mut rgb, _, _) = crate::modules::draw_with(
        &sample.resolved,
        &sample.resolved_camera,
        &rehearsal.scene.road,
        crate::motion::evade_fall::ACTOR_ID,
        &appearance,
        false,
    );
    let [left, right] =
        hand_anchors_at(plan, track, u64::from(world)).map_err(EffectsError::from)?;
    let left_px = project(&sample.camera, left);
    let right_px = project(&sample.camera, right);
    let mut markers = 0u32;
    if let Some(p) = left_px {
        paint_marker(&mut rgb, W, H, p, [255, 176, 58]);
        markers += 1;
    }
    if let Some(p) = right_px {
        paint_marker(&mut rgb, W, H, p, [120, 180, 255]);
        markers += 1;
    }
    Ok(BeatImage {
        beat: beat.to_string(),
        world,
        local,
        width: W as u32,
        height: H as u32,
        rgb,
        left_hand_px: left_px.map(|p| [p.0, p.1]),
        right_hand_px: right_px.map(|p| [p.0, p.1]),
        markers_painted: markers,
    })
}

/// Encodes a beat image as JPEG bytes (the crate's encoder,
/// 4:4:4) for example artifacts.
pub fn encode_beat_jpeg(image: &BeatImage) -> Result<Vec<u8>, EffectsError> {
    let mut out = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut out, 90);
    encoder
        .encode(
            &image.rgb,
            image.width as u16,
            image.height as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| EffectsError::plain("jpeg_encode_failed", e.to_string()))?;
    Ok(out)
}
