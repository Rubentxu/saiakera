//! Named looks (SAI-170, Orbe v2.1 palette): one immutable
//! descriptor per named look, resolved deterministically
//! against a bounded request and reported per consumer
//! profile.
//!
//! A look is *appearance only*. [`resolve_look`] takes the
//! part names and anchor names of an already prepared scene
//! (for example the station of `crate::procedural::world`:
//! platform, column row, lamp row, tunnel) plus a bounded
//! [`LookRequest`], and returns the effective material and
//! lighting values with a fingerprint. It never moves,
//! rotates or edits the prepared scene: geometry, topology,
//! poses and camera evidence are inputs it does not touch,
//! so changing only the look rotates only the look
//! fingerprint — and resolving the earlier look again
//! restores the earlier fingerprint exactly (the inverse
//! edit).
//!
//! Two named looks ship, resolved from the shared descriptor
//! values below (cross-checked in tests against the
//! `standard/lighting` and `standard/materials` catalogs the
//! optional GPU consumer reads):
//!
//! - `dusk`: the pre-existing case — dry surfaces, neutral
//!   grade, no fog. Its portable form is
//!   [`Appearance::no_effects`].
//! - `wet-night`: dark wet surfaces (low roughness), a dim
//!   blue key light, dense fog and reinforced lamps. Its
//!   portable form is [`Appearance::wet_night`].
//!
//! Conventions (visible defaults, AC1): colours in
//! descriptors are sRGB components in `0..=1`
//! ([`COLOUR_SPACE`]); the portable consumer works in RGB
//! channels `0..=255`. Illuminance is lux, fog density is
//! per meter, angles are degrees and time is seconds
//! ([`UNITS`]). Bounds mirror the optional consumer's
//! catalog (`spike/src/look.rs`): fog `0..=0.25` per meter,
//! illuminance `0..=200_000` lux, time `0..=86_400` s.
//!
//! A wet *surface style* is not a rain simulation and not a
//! measured reflection. Both descriptors declare
//! `rain_simulation: false` and `measured_reflections:
//! false`, and every resolution reports those effects as
//! unsupported instead of implying them (AC2/AC5). A
//! request alone therefore never certifies a reflection, a
//! lens effect or a GPU pass: the optional profile reports
//! what its catalog supports, and the portable profile
//! reports its substitutions explicitly.
//!
//! Per-lamp ("lit window") stability (AC1): a lamp part's
//! effective emissive intensity derives from the look seed
//! and the part's own id (`lamp-3`), never from its position
//! in the part list. Reordering parts, or inserting another
//! bay at the end of the row, leaves every existing lamp's
//! lit value unchanged.

use crate::render::Appearance;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Descriptor semantics version; bump only when the meaning
/// of a resolved field changes.
pub const LOOK_SEMANTICS_VERSION: u32 = 1;
/// The pre-existing dry dusk look.
pub const DUSK: &str = "dusk";
/// The wet-night look (SAI-170).
pub const WET_NIGHT: &str = "wet-night";
/// Every named look, in registry order.
pub const LOOK_NAMES: [&str; 2] = [DUSK, WET_NIGHT];
/// Colour-space convention of descriptor values.
pub const COLOUR_SPACE: &str =
    "sRGB components 0..=1 in descriptors; portable consumer RGB channels 0..=255";
/// Unit conventions of descriptor values.
pub const UNITS: &str = "illuminance lux; fog density per meter; angles degrees; time seconds";
/// Post-processing vocabulary a request may name. `lens-flare`
/// and `measured-reflection` are in the vocabulary so a
/// request for them is reported as unsupported, never
/// silently dropped and never certified.
pub const POST_PROCESSING: [&str; 5] = [
    "none",
    "grain",
    "vignette",
    "lens-flare",
    "measured-reflection",
];
/// Maximum exponential fog density, per meter.
pub const MAX_FOG_DENSITY_PER_M: f32 = 0.25;
/// Maximum directional illuminance, lux.
pub const MAX_ILLUMINANCE_LUX: f32 = 200_000.0;
/// Maximum explicit time, seconds (24 h of declared clock).
pub const MAX_TIME_S: f64 = 86_400.0;
/// Material catalog ids a request may assign, in order.
pub const MATERIAL_IDS: [&str; 8] = [
    "beacon-amber",
    "concrete",
    "default",
    "painted-metal",
    "steel",
    "water",
    "wet-concrete",
    "wet-steel",
];

/// Explicit look rejection. `permitted` lists the permitted
/// corrections at the failing datum (AC3): the correction is
/// offered, never applied silently.
#[derive(Clone, Debug, PartialEq)]
pub struct LookError {
    /// Stable machine kind of the rejection.
    pub kind: &'static str,
    /// Human detail for the failing datum.
    pub detail: String,
    /// Permitted values or ranges at that datum.
    pub permitted: Vec<String>,
}

impl LookError {
    fn new(kind: &'static str, detail: String, permitted: Vec<String>) -> Self {
        Self {
            kind,
            detail,
            permitted,
        }
    }
}

impl fmt::Display for LookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.detail)
    }
}
impl std::error::Error for LookError {}

/// One material response: the same bounded fields as the
/// shared `standard/materials` catalog.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialResponse {
    /// Catalog id of the preset.
    pub id: &'static str,
    /// sRGB base colour, components 0..=1, alpha exactly 1.
    pub base_color_srgb: [f32; 4],
    /// Perceptual roughness, 0..=1 (lower reads wetter).
    pub roughness: f32,
    /// Metallic fraction, 0..=1.
    pub metallic: f32,
    /// sRGB emissive colour, components 0..=1.
    pub emissive_srgb: [f32; 3],
    /// Emissive intensity multiplier, 0..=10.
    pub emissive_intensity: f32,
}

/// The material preset registered under `id`, when present.
pub fn material_preset(id: &str) -> Option<MaterialResponse> {
    Some(match id {
        "beacon-amber" => MaterialResponse {
            id: "beacon-amber",
            base_color_srgb: [0.3, 0.16, 0.03, 1.0],
            roughness: 0.4,
            metallic: 0.0,
            emissive_srgb: [1.0, 0.55, 0.1],
            emissive_intensity: 3.0,
        },
        "concrete" => MaterialResponse {
            id: "concrete",
            base_color_srgb: [0.5, 0.5, 0.48, 1.0],
            roughness: 0.95,
            metallic: 0.0,
            emissive_srgb: [0.0, 0.0, 0.0],
            emissive_intensity: 0.0,
        },
        "default" => MaterialResponse {
            id: "default",
            base_color_srgb: [0.6, 0.6, 0.62, 1.0],
            roughness: 0.85,
            metallic: 0.0,
            emissive_srgb: [0.0, 0.0, 0.0],
            emissive_intensity: 0.0,
        },
        "painted-metal" => MaterialResponse {
            id: "painted-metal",
            base_color_srgb: [0.62, 0.2, 0.14, 1.0],
            roughness: 0.5,
            metallic: 0.1,
            emissive_srgb: [0.0, 0.0, 0.0],
            emissive_intensity: 0.0,
        },
        "steel" => MaterialResponse {
            id: "steel",
            base_color_srgb: [0.55, 0.57, 0.6, 1.0],
            roughness: 0.35,
            metallic: 0.9,
            emissive_srgb: [0.0, 0.0, 0.0],
            emissive_intensity: 0.0,
        },
        "water" => MaterialResponse {
            id: "water",
            base_color_srgb: [0.05, 0.16, 0.27, 1.0],
            roughness: 0.15,
            metallic: 0.0,
            emissive_srgb: [0.0, 0.02, 0.04],
            emissive_intensity: 0.4,
        },
        "wet-concrete" => MaterialResponse {
            id: "wet-concrete",
            base_color_srgb: [0.16, 0.17, 0.18, 1.0],
            roughness: 0.28,
            metallic: 0.0,
            emissive_srgb: [0.0, 0.0, 0.0],
            emissive_intensity: 0.0,
        },
        "wet-steel" => MaterialResponse {
            id: "wet-steel",
            base_color_srgb: [0.22, 0.25, 0.29, 1.0],
            roughness: 0.22,
            metallic: 0.85,
            emissive_srgb: [0.0, 0.0, 0.0],
            emissive_intensity: 0.0,
        },
        _ => return None,
    })
}

/// Directional key light defaults of a descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyLight {
    /// sRGB light colour, components 0..=1.
    pub color_srgb: [f32; 3],
    /// Illuminance in lux, 0..=200 000.
    pub illuminance_lux: f32,
    /// Azimuth in degrees, -180..=180 (0 = +Z, toward +X).
    pub azimuth_deg: f32,
    /// Elevation in degrees, -90..=90 (90 = overhead).
    pub elevation_deg: f32,
    /// Whether shadow maps are enabled where supported.
    pub shadows: bool,
}

/// Camera ambient light defaults of a descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ambient {
    /// sRGB ambient colour, components 0..=1.
    pub color_srgb: [f32; 3],
    /// Ambient brightness, 0..=1000 (optional consumer units).
    pub brightness: f32,
}

/// Exponential fog defaults of a descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fog {
    /// sRGB fog colour, components 0..=1.
    pub color_srgb: [f32; 3],
    /// Exponential density per meter, 0..=0.25; 0 is no fog.
    pub density_per_m: f32,
}

/// Key-light azimuth sweep defaults of a descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sweep {
    /// Whether the sweep is active.
    pub enabled: bool,
    /// Sweep period in seconds, 0.5..=3600.
    pub period_s: f32,
    /// Azimuth amplitude in degrees, 0..=90.
    pub amplitude_deg: f32,
}

/// Procedural wave defaults of a descriptor (appearance
/// only; never part of a measured scene).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waves {
    /// Whether the wave surface is generated.
    pub enabled: bool,
    /// Total wave amplitude in meters, 0..=1.
    pub amplitude_m: f32,
    /// Wavelength in meters, 0.5..=100.
    pub wavelength_m: f32,
    /// Phase speed in meters per second, 0..=10.
    pub speed_mps: f32,
    /// Mean water level in meters, -10..=10.
    pub level_m: f32,
}

/// One named look descriptor: the visible defaults both
/// consumers resolve from. Immutable by value — [`look`]
/// returns an owned descriptor and resolution never mutates
/// it or the prepared scene behind the part names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookDescriptor {
    /// Registry id (`dusk` or `wet-night`).
    pub id: String,
    /// Descriptor version.
    pub version: u32,
    /// Surface style word: `dry-dusk` or `wet`.
    pub surface_style: String,
    /// Whether this look simulates rain. Always `false` for
    /// the shipped looks: wet reads as a surface style.
    pub rain_simulation: bool,
    /// Whether this look measures reflections. Always
    /// `false`: gloss is declared, never measured.
    pub measured_reflections: bool,
    /// Directional key light defaults.
    pub key_light: KeyLight,
    /// Camera ambient defaults.
    pub ambient: Ambient,
    /// Exponential fog defaults.
    pub fog: Fog,
    /// Key-light sweep defaults.
    pub sweep: Sweep,
    /// Procedural wave defaults.
    pub waves: Waves,
    /// Role -> material catalog id defaults. Roles:
    /// `platform`, `structure`, `lamp`, `prop`, `default`.
    pub materials: BTreeMap<String, String>,
    /// Portable-consumer fog default, dimensionless 0..=1
    /// in `crate::render::Appearance` units.
    pub portable_fog: f32,
    /// Whether the portable consumer draws the simplified
    /// water sheet under this look.
    pub portable_simple_water: bool,
}

/// The immutable named edit `look("wet-night")` (AC4): the
/// descriptor registered under `name`, owned by the caller.
/// Unknown names reject listing the permitted looks.
pub fn look(name: &str) -> Result<LookDescriptor, LookError> {
    named_look(name)
}

/// The descriptor registered under `name`.
pub fn named_look(name: &str) -> Result<LookDescriptor, LookError> {
    let descriptor = match name {
        DUSK => LookDescriptor {
            id: DUSK.to_string(),
            version: LOOK_SEMANTICS_VERSION,
            surface_style: "dry-dusk".to_string(),
            rain_simulation: false,
            measured_reflections: false,
            key_light: KeyLight {
                color_srgb: [1.0, 1.0, 1.0],
                illuminance_lux: 10_000.0,
                azimuth_deg: 35.0,
                elevation_deg: 50.0,
                shadows: true,
            },
            ambient: Ambient {
                color_srgb: [1.0, 1.0, 1.0],
                brightness: 40.0,
            },
            fog: Fog {
                color_srgb: [0.66, 0.7, 0.74],
                density_per_m: 0.0,
            },
            sweep: Sweep {
                enabled: false,
                period_s: 24.0,
                amplitude_deg: 0.0,
            },
            waves: Waves {
                enabled: false,
                amplitude_m: 0.0,
                wavelength_m: 2.5,
                speed_mps: 0.8,
                level_m: 0.03,
            },
            materials: BTreeMap::from([
                ("platform".to_string(), "concrete".to_string()),
                ("structure".to_string(), "steel".to_string()),
                ("lamp".to_string(), "beacon-amber".to_string()),
                ("prop".to_string(), "painted-metal".to_string()),
                ("default".to_string(), "default".to_string()),
            ]),
            portable_fog: 0.0,
            portable_simple_water: false,
        },
        WET_NIGHT => LookDescriptor {
            id: WET_NIGHT.to_string(),
            version: LOOK_SEMANTICS_VERSION,
            surface_style: "wet".to_string(),
            rain_simulation: false,
            measured_reflections: false,
            key_light: KeyLight {
                color_srgb: [0.55, 0.65, 0.9],
                illuminance_lux: 350.0,
                azimuth_deg: -120.0,
                elevation_deg: 55.0,
                shadows: true,
            },
            ambient: Ambient {
                color_srgb: [0.16, 0.22, 0.38],
                brightness: 6.0,
            },
            fog: Fog {
                color_srgb: [0.04, 0.055, 0.09],
                density_per_m: 0.055,
            },
            sweep: Sweep {
                enabled: false,
                period_s: 24.0,
                amplitude_deg: 0.0,
            },
            waves: Waves {
                enabled: true,
                amplitude_m: 0.03,
                wavelength_m: 2.0,
                speed_mps: 0.5,
                level_m: 0.03,
            },
            materials: BTreeMap::from([
                ("platform".to_string(), "wet-concrete".to_string()),
                ("structure".to_string(), "wet-steel".to_string()),
                ("lamp".to_string(), "beacon-amber".to_string()),
                ("prop".to_string(), "wet-steel".to_string()),
                ("default".to_string(), "wet-concrete".to_string()),
            ]),
            portable_fog: 0.55,
            portable_simple_water: true,
        },
        _ => {
            return Err(LookError::new(
                "unknown_look",
                format!("look `{name}` is not registered"),
                LOOK_NAMES.iter().map(|s| s.to_string()).collect(),
            ));
        }
    };
    validate_descriptor(&descriptor)?;
    Ok(descriptor)
}

fn check_unit(value: f32, what: &str) -> Result<(), LookError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(LookError::new(
            "look_out_of_bounds",
            format!("{what} value {value} is outside the finite range 0..=1"),
            vec!["0..=1".to_string()],
        ));
    }
    Ok(())
}

fn check_range(value: f32, min: f32, max: f32, what: &str) -> Result<(), LookError> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(LookError::new(
            "look_out_of_bounds",
            format!("{what} value {value} is outside the finite range {min}..={max}"),
            vec![format!("{min}..={max}")],
        ));
    }
    Ok(())
}

/// Validates one descriptor against every shared bound, in a
/// fixed order so the first rejection is deterministic.
pub fn validate_descriptor(d: &LookDescriptor) -> Result<(), LookError> {
    for (i, v) in d.key_light.color_srgb.iter().enumerate() {
        check_unit(*v, &format!("key_light.color_srgb[{i}]"))?;
    }
    check_range(
        d.key_light.illuminance_lux,
        0.0,
        MAX_ILLUMINANCE_LUX,
        "key_light.illuminance_lux",
    )?;
    check_range(
        d.key_light.azimuth_deg,
        -180.0,
        180.0,
        "key_light.azimuth_deg",
    )?;
    check_range(
        d.key_light.elevation_deg,
        -90.0,
        90.0,
        "key_light.elevation_deg",
    )?;
    for (i, v) in d.ambient.color_srgb.iter().enumerate() {
        check_unit(*v, &format!("ambient.color_srgb[{i}]"))?;
    }
    check_range(d.ambient.brightness, 0.0, 1000.0, "ambient.brightness")?;
    for (i, v) in d.fog.color_srgb.iter().enumerate() {
        check_unit(*v, &format!("fog.color_srgb[{i}]"))?;
    }
    check_range(
        d.fog.density_per_m,
        0.0,
        MAX_FOG_DENSITY_PER_M,
        "fog.density_per_m",
    )?;
    check_range(d.sweep.period_s, 0.5, 3600.0, "sweep.period_s")?;
    check_range(d.sweep.amplitude_deg, 0.0, 90.0, "sweep.amplitude_deg")?;
    check_range(d.waves.amplitude_m, 0.0, 1.0, "waves.amplitude_m")?;
    check_range(d.waves.wavelength_m, 0.5, 100.0, "waves.wavelength_m")?;
    check_range(d.waves.speed_mps, 0.0, 10.0, "waves.speed_mps")?;
    check_range(d.waves.level_m, -10.0, 10.0, "waves.level_m")?;
    check_unit(d.portable_fog, "portable_fog")?;
    for (role, material_id) in &d.materials {
        if material_preset(material_id).is_none() {
            return Err(LookError::new(
                "unknown_material",
                format!(
                    "role `{role}` names material `{material_id}`, which is not in the catalog"
                ),
                MATERIAL_IDS.iter().map(|s| s.to_string()).collect(),
            ));
        }
    }
    Ok(())
}

/// Role of a prepared part for the descriptor defaults: the
/// lamp row is the lit role; platform and structure carry
/// the wet/dry surface; everything else is a prop.
pub fn role_of_part(part: &str) -> &'static str {
    if part.starts_with("lamp") {
        "lamp"
    } else if part.starts_with("platform") {
        "platform"
    } else if part.starts_with("column") || part.starts_with("canopy") || part.starts_with("tunnel")
    {
        "structure"
    } else {
        "prop"
    }
}

/// Consumer profile a look resolves for (AC2/AC5). The
/// portable CPU consumer is the default in-tree renderer;
/// the optional consumer is the `spike/` GPU adapter, which
/// reuses the same accepted presets where supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumerProfile {
    /// Portable CPU consumer (`render`/`modules`): fog grade,
    /// amber lamps, seeded grain and simplified water;
    /// roughness/metallic response is substituted, never
    /// silently applied.
    PortableCpu,
    /// Optional GPU consumer (`spike/`): catalog roughness,
    /// metallic, emissive, exponential fog, sweep and waves;
    /// post-processing is reported unsupported here.
    OptionalGpu,
}

impl ConsumerProfile {
    /// Stable profile name in reports.
    pub fn name(self) -> &'static str {
        match self {
            ConsumerProfile::PortableCpu => "portable-cpu",
            ConsumerProfile::OptionalGpu => "optional-gpu",
        }
    }
}

/// One bounded look request against a named descriptor
/// (AC5). Every field is optional: absent means the
/// descriptor default, and the resolution reports which
/// profile applied what.
#[derive(Clone, Debug, PartialEq)]
pub struct LookRequest {
    /// Atmosphere/lit seed. Lamp lit values derive from it
    /// together with each part id.
    pub seed: u64,
    /// Explicit atmosphere time in seconds, 0..=86 400.
    pub time_s: f64,
    /// Part id -> material catalog id assignments. Unassigned
    /// parts take their descriptor role default.
    pub material_assignments: BTreeMap<String, String>,
    /// Multiplier on every material roughness, 0..=1.
    /// Absent: 1 (descriptor roughness unchanged).
    pub roughness_scale: Option<f32>,
    /// Fog density override in per-meter units, 0..=0.25.
    /// Absent: the descriptor fog.
    pub fog_density_per_m: Option<f32>,
    /// Named focus anchor. An unknown anchor rejects the
    /// request before any resolution work.
    pub focus_anchor: Option<String>,
    /// Named post-processing from [`POST_PROCESSING`].
    /// Absent: `none`.
    pub post_processing: Option<String>,
}

impl Default for LookRequest {
    fn default() -> Self {
        Self {
            seed: 0,
            time_s: 0.0,
            material_assignments: BTreeMap::new(),
            roughness_scale: None,
            fog_density_per_m: None,
            focus_anchor: None,
            post_processing: None,
        }
    }
}

/// One requested-vs-effective substitution for a profile.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Substitution {
    /// Field that was substituted.
    pub field: String,
    /// What was requested.
    pub requested: String,
    /// What the profile actually applies.
    pub effective: String,
    /// Why the substitution happened.
    pub reason: String,
}

/// One effect this resolution does not apply, reported
/// explicitly (never implied by the request).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct UnsupportedEffect {
    /// Effect name (`rain_simulation`,
    /// `measured_reflections`, `lens-flare`, ...).
    pub effect: String,
    /// Why it is unsupported here.
    pub reason: String,
}

/// A resolved look: descriptor defaults plus the bounded
/// request, effective values per profile, material response
/// per part, lit intensity per lamp part, and the Blake3
/// fingerprint of those effective values. The fingerprint
/// covers appearance only — never geometry — so the inverse
/// edit (resolve the earlier look again) restores it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedLook {
    /// Look descriptor id resolved.
    pub look_id: String,
    /// Descriptor version resolved.
    pub descriptor_version: u32,
    /// Consumer profile name resolved for.
    pub profile: String,
    /// Atmosphere seed of the request.
    pub seed: u64,
    /// Atmosphere time in seconds of the request.
    pub time_s: f64,
    /// Effective fog density, per meter.
    pub fog_density_per_m: f32,
    /// Effective portable fog, dimensionless 0..=1.
    pub portable_fog: f32,
    /// Recorded focus anchor, when one was requested and
    /// known. Recording performs no focus pull.
    pub focus_anchor: Option<String>,
    /// Effective post-processing after profile reporting.
    pub post_processing: String,
    /// Effective material response per part (roughness
    /// already scaled by the request).
    pub materials: BTreeMap<String, MaterialResponse>,
    /// Effective lit (emissive) intensity per lamp part,
    /// keyed by part id.
    pub lit: BTreeMap<String, f32>,
    /// Requested-vs-effective substitutions for the profile.
    pub substitutions: Vec<Substitution>,
    /// Effects explicitly not applied by this resolution.
    pub unsupported: Vec<UnsupportedEffect>,
    /// Blake3 hex fingerprint of the effective look.
    pub fingerprint: String,
}

impl ResolvedLook {
    /// The portable consumer form of this resolution:
    /// `dusk` maps to the neutral no-effects grade (seed and
    /// instant carried), `wet-night` to
    /// [`Appearance::wet_night`] with the effective fog. The
    /// optional profile resolves the same descriptor for the
    /// GPU catalog; its portable form is still reported here
    /// so callers can preview the accepted preset cheaply.
    pub fn appearance(&self) -> Appearance {
        let mut appearance = match self.look_id.as_str() {
            WET_NIGHT => Appearance::wet_night(self.seed, self.time_s as f32, self.portable_fog),
            _ => {
                let mut ap = Appearance::no_effects();
                ap.seed = self.seed;
                ap.instant = self.time_s as f32;
                ap
            }
        };
        appearance.fog = self.portable_fog;
        appearance
    }
}

fn splitmix64(mut state: u64) -> u64 {
    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Deterministic lit factor in `0.85..=1.15` from `(seed,
/// part_id)` only — never from list position (AC1).
fn lit_factor(seed: u64, part_id: &str) -> f32 {
    let mut h = seed ^ 0xA076_1D64_78BD_642F;
    for byte in part_id.bytes() {
        h = splitmix64(h ^ u64::from(byte));
    }
    let unit = (splitmix64(h) >> 11) as f32 / (1u64 << 53) as f32;
    0.85 + 0.30 * unit
}

fn hash_f32(h: &mut blake3::Hasher, value: f32) {
    h.update(&value.to_bits().to_le_bytes());
}

/// Resolves one named look against a prepared scene's part
/// and anchor names for one consumer profile.
///
/// Validation runs before any resolution work, in a fixed
/// order (focus anchor, post-processing name, scalar
/// bounds, material assignments), and every rejection
/// lists the permitted corrections at the failing datum.
/// Resolution is a pure function of the descriptor, the
/// request, the part/anchor names and the profile: equal
/// inputs fingerprint equally, and resolving `dusk` after
/// `wet-night` restores the `dusk` fingerprint.
pub fn resolve_look(
    name: &str,
    request: &LookRequest,
    known_parts: &[String],
    known_anchors: &[String],
    profile: ConsumerProfile,
) -> Result<ResolvedLook, LookError> {
    let descriptor = named_look(name)?;
    // Unknown focus anchors reject before any other work.
    if let Some(anchor) = &request.focus_anchor
        && !known_anchors.iter().any(|known| known == anchor)
    {
        return Err(LookError::new(
            "unknown_focus_anchor",
            format!("focus anchor `{anchor}` is not declared by the prepared scene"),
            known_anchors.to_vec(),
        ));
    }
    let requested_post = request.post_processing.as_deref().unwrap_or("none");
    if !POST_PROCESSING.contains(&requested_post) {
        return Err(LookError::new(
            "unknown_post_processing",
            format!("post-processing `{requested_post}` is not in the look vocabulary"),
            POST_PROCESSING.iter().map(|s| s.to_string()).collect(),
        ));
    }
    if !request.time_s.is_finite() || !(0.0..=MAX_TIME_S).contains(&request.time_s) {
        return Err(LookError::new(
            "look_invalid_time",
            format!(
                "time_s {} is outside the finite range 0..={MAX_TIME_S}",
                request.time_s
            ),
            vec![format!("0..={MAX_TIME_S}")],
        ));
    }
    let roughness_scale = match request.roughness_scale {
        Some(scale) => {
            check_range(scale, 0.0, 1.0, "roughness_scale")?;
            scale
        }
        None => 1.0,
    };
    if let Some(density) = request.fog_density_per_m {
        check_range(density, 0.0, MAX_FOG_DENSITY_PER_M, "fog_density_per_m")?;
    }
    for part in request.material_assignments.keys() {
        if !known_parts.iter().any(|known| known == part) {
            return Err(LookError::new(
                "unknown_part",
                format!(
                    "material assignment names part `{part}`, which is not in the prepared scene"
                ),
                known_parts.to_vec(),
            ));
        }
    }
    for (part, material_id) in &request.material_assignments {
        if material_preset(material_id).is_none() {
            return Err(LookError::new(
                "unknown_material",
                format!(
                    "material `{material_id}` for part `{part}` is not in the catalog; \
                     permitted correction: assign one of the catalog ids or remove the assignment \
                     to take the descriptor role default"
                ),
                MATERIAL_IDS.iter().map(|s| s.to_string()).collect(),
            ));
        }
    }

    let fog_density_per_m = request
        .fog_density_per_m
        .unwrap_or(descriptor.fog.density_per_m);
    // Portable mapping (documented convention): an explicit
    // per-meter override scales linearly onto the portable
    // dimensionless fog; without an override the descriptor
    // portable default applies.
    let portable_fog = if request.fog_density_per_m.is_some() {
        (fog_density_per_m / MAX_FOG_DENSITY_PER_M).clamp(0.0, 1.0)
    } else {
        descriptor.portable_fog
    };

    let mut materials: BTreeMap<String, MaterialResponse> = BTreeMap::new();
    let mut lit: BTreeMap<String, f32> = BTreeMap::new();
    for part in known_parts {
        let material_id = request
            .material_assignments
            .get(part)
            .cloned()
            .unwrap_or_else(|| {
                let role = role_of_part(part);
                descriptor
                    .materials
                    .get(role)
                    .or_else(|| descriptor.materials.get("default"))
                    .cloned()
                    .unwrap_or_else(|| "default".to_string())
            });
        let mut preset = material_preset(&material_id).expect("validated above");
        preset.roughness = (preset.roughness * roughness_scale).clamp(0.0, 1.0);
        if role_of_part(part) == "lamp" {
            lit.insert(
                part.clone(),
                preset.emissive_intensity * lit_factor(request.seed, part),
            );
        }
        materials.insert(part.clone(), preset);
    }

    let mut substitutions: Vec<Substitution> = Vec::new();
    let mut unsupported: Vec<UnsupportedEffect> = Vec::new();
    // A wet surface style is not rain and carries no measured
    // reflections — on every profile, explicitly (AC4).
    if !descriptor.rain_simulation {
        unsupported.push(UnsupportedEffect {
            effect: "rain_simulation".to_string(),
            reason: "wet-night declares a wet surface style (low roughness, dense fog); \
                     no rain is simulated by either consumer"
                .to_string(),
        });
    }
    if !descriptor.measured_reflections {
        unsupported.push(UnsupportedEffect {
            effect: "measured_reflections".to_string(),
            reason: "gloss is a declared material response; no reflection is measured \
                     or certified by this resolution"
                .to_string(),
        });
    }
    // Post-processing: lens effects are reported, never
    // certified (AC5). The optional GPU profile applies no
    // post pass in this resolution, so portable post names
    // substitute to `none` there.
    let effective_post = match requested_post {
        "lens-flare" | "measured-reflection" => {
            unsupported.push(UnsupportedEffect {
                effect: requested_post.to_string(),
                reason: "a look request alone cannot certify a lens effect or a measured \
                         reflection; no such pass runs in this resolution"
                    .to_string(),
            });
            substitutions.push(Substitution {
                field: "post_processing".to_string(),
                requested: requested_post.to_string(),
                effective: "none".to_string(),
                reason: "unsupported post-processing substitutes to none, disclosed here"
                    .to_string(),
            });
            "none"
        }
        "grain" | "vignette" if profile == ConsumerProfile::OptionalGpu => {
            substitutions.push(Substitution {
                field: "post_processing".to_string(),
                requested: requested_post.to_string(),
                effective: "none".to_string(),
                reason: "the optional consumer applies no post pass in this resolution; \
                         the portable profile supports it"
                    .to_string(),
            });
            "none"
        }
        other => other,
    };
    if let Some(anchor) = &request.focus_anchor {
        substitutions.push(Substitution {
            field: "focus_anchor".to_string(),
            requested: anchor.clone(),
            effective: anchor.clone(),
            reason: "the anchor is recorded as the focus target; neither consumer \
                     performs a focus pull in this resolution"
                .to_string(),
        });
    }
    if profile == ConsumerProfile::PortableCpu {
        substitutions.push(Substitution {
            field: "material_response".to_string(),
            requested: "descriptor roughness/metallic per part".to_string(),
            effective: "fixed diffuse shade with wet gloss highlight (wet-night) over the \
                        descriptor grade"
                .to_string(),
            reason: "the portable consumer has no PBR material response; roughness and \
                     metallic values are reported per part but shaded by substitution, \
                     disclosed here instead of being silently dropped"
                .to_string(),
        });
    }

    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:look:v1");
    h.update(&LOOK_SEMANTICS_VERSION.to_le_bytes());
    h.update(descriptor.id.as_bytes());
    h.update(&[0]);
    h.update(&descriptor.version.to_le_bytes());
    h.update(profile.name().as_bytes());
    h.update(&[0]);
    h.update(&request.seed.to_le_bytes());
    h.update(&request.time_s.to_bits().to_le_bytes());
    hash_f32(&mut h, fog_density_per_m);
    hash_f32(&mut h, portable_fog);
    h.update(effective_post.as_bytes());
    h.update(&[0]);
    h.update(request.focus_anchor.as_deref().unwrap_or("").as_bytes());
    for (part, preset) in &materials {
        h.update(part.as_bytes());
        h.update(&[0]);
        h.update(preset.id.as_bytes());
        h.update(&[0]);
        for v in preset.base_color_srgb {
            hash_f32(&mut h, v);
        }
        hash_f32(&mut h, preset.roughness);
        hash_f32(&mut h, preset.metallic);
        for v in preset.emissive_srgb {
            hash_f32(&mut h, v);
        }
        hash_f32(&mut h, preset.emissive_intensity);
        if let Some(intensity) = lit.get(part) {
            hash_f32(&mut h, *intensity);
        }
    }

    Ok(ResolvedLook {
        look_id: descriptor.id,
        descriptor_version: descriptor.version,
        profile: profile.name().to_string(),
        seed: request.seed,
        time_s: request.time_s,
        fog_density_per_m,
        portable_fog,
        focus_anchor: request.focus_anchor.clone(),
        post_processing: effective_post.to_string(),
        materials,
        lit,
        substitutions,
        unsupported,
        fingerprint: h.finalize().to_hex().to_string(),
    })
}
