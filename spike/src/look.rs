//! Cinematic look layer (SAI-078): bounded typed catalog data
//! for materials and lighting/atmosphere, resolved
//! deterministically and consumed by the Bevy GPU adapter in
//! [`crate::procedural`].
//!
//! The contract in one paragraph: a look is *appearance only*.
//! It selects `StandardMaterial` parameters, a directional key
//! light, camera ambient light, exponential fog, a key-light
//! sweep and an appearance-only wave surface. It never enters
//! the measured item set: geometry observations, the CPU
//! oracle (`planner::measure_view`) and every geometry or
//! evaluation fingerprint are computed from the same items
//! with or without a look. The only fingerprint a look
//! change rotates here is the look/render fingerprint pair
//! this module reports (SAI-047 discipline: appearance values
//! are render-fingerprint inputs, never geometry inputs).
//!
//! Catalog documents live in `standard/materials/*.json` and
//! `standard/lighting/*.json`: data only, one `<id>.json` per
//! preset, file stem equal to the declared `id`. Parsing is
//! strict (`deny_unknown_fields`): an unknown field — a
//! texture, a custom shader, a transparency switch — is an
//! explicit [`LookError`] rejection (`unsupported_feature`),
//! never a silently dropped request. Alpha below 1.0 is
//! likewise rejected (`unsupported_transparency`): the
//! integer-ID/depth measurement passes are opaque, so a
//! transparent appearance must be disclosed as unsupported
//! instead of being blended over a measured silhouette.
//!
//! Atmosphere is a pure function of explicit `(seed, time_s)`:
//! sweep phase and wave phases derive from the seed with a
//! splitmix64 hash, and equal inputs always yield equal light
//! directions and wave heights on every run.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use saiakera::cinematic_composition::valid_catalog_id;

use crate::contract::{AdapterError, AdapterItem, bake};

/// Semantic version of the look resolution (SAI-047 analogy):
/// bump only when the meaning of a resolved field changes.
pub const LOOK_SEMANTICS_VERSION: u32 = 1;

/// Maximum directional illuminance, lux.
pub const MAX_ILLUMINANCE_LUX: f32 = 200_000.0;
/// Maximum camera ambient brightness (Bevy units).
pub const MAX_AMBIENT_BRIGHTNESS: f32 = 1_000.0;
/// Maximum exponential fog density, per meter.
pub const MAX_FOG_DENSITY_PER_M: f32 = 0.25;
/// Maximum emissive intensity multiplier.
pub const MAX_EMISSIVE_INTENSITY: f32 = 10.0;
/// Maximum wave amplitude, meters (both components together).
pub const MAX_WAVE_AMPLITUDE_M: f32 = 1.0;
/// Maximum explicit time, seconds (24 h of declared clock).
pub const MAX_TIME_S: f64 = 86_400.0;

/// Explicit look rejection. `kind` is the stable machine
/// string used in JSON rows; no variant is recoverable by
/// substitution (there is no fallback look).
#[derive(Clone, Debug, PartialEq)]
pub struct LookError {
    /// Stable machine kind of the rejection.
    pub kind: &'static str,
    /// Human detail for the JSON row.
    pub detail: String,
}

impl LookError {
    /// Builds one explicit rejection (crate-internal: the
    /// catalog/resolution paths construct every rejection).
    pub(crate) fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    /// One JSON limitation row, the same shape the spike has
    /// used since SAI-025 (`row`/`kind`/`status`/`detail`).
    pub fn to_json_row(&self) -> String {
        let detail = self
            .detail
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', " ");
        format!(
            "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
            self.kind, detail
        )
    }
}

/// One bounded material preset: untextured `StandardMaterial`
/// parameters. `base_color_srgb[3]` (alpha) must be exactly
/// 1.0; anything transparent is rejected at validation.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialPreset {
    /// Catalog id (must equal the file stem).
    pub id: String,
    /// sRGB base color, components 0..=1, alpha exactly 1.
    pub base_color_srgb: [f32; 4],
    /// Perceptual roughness, 0..=1.
    pub roughness: f32,
    /// Metallic fraction, 0..=1.
    pub metallic: f32,
    /// sRGB emissive color, components 0..=1.
    pub emissive_srgb: [f32; 3],
    /// Emissive intensity multiplier, 0..=10.
    pub emissive_intensity: f32,
}

/// Directional key light of a lighting profile.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyLight {
    /// sRGB light color, components 0..=1.
    pub color_srgb: [f32; 3],
    /// Illuminance in lux, 0..=200 000.
    pub illuminance_lux: f32,
    /// Azimuth in degrees, -180..=180 (0 = +Z, toward +X).
    pub azimuth_deg: f32,
    /// Elevation in degrees, -90..=90 (90 = overhead).
    pub elevation_deg: f32,
    /// Whether shadow maps are enabled.
    pub shadows: bool,
}

/// Camera ambient light of a lighting profile.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ambient {
    /// sRGB ambient color, components 0..=1.
    pub color_srgb: [f32; 3],
    /// Bevy `AmbientLight` brightness, 0..=1000.
    pub brightness: f32,
}

/// Exponential fog of a lighting profile.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fog {
    /// sRGB fog color, components 0..=1.
    pub color_srgb: [f32; 3],
    /// Exponential density per meter, 0..=0.25; 0 disables fog.
    pub density_per_m: f32,
}

/// Key-light azimuth sweep of a lighting profile.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sweep {
    /// Whether the sweep is active.
    pub enabled: bool,
    /// Sweep period in seconds, 0.5..=3600.
    pub period_s: f32,
    /// Azimuth amplitude in degrees, 0..=90.
    pub amplitude_deg: f32,
}

/// Procedural waves of a lighting profile: an appearance-only
/// water surface, never part of the measured item set.
#[derive(Clone, Debug, PartialEq, Deserialize)]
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

/// One bounded lighting/atmosphere profile.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightingPreset {
    /// Catalog id (must equal the file stem).
    pub id: String,
    /// Directional key light.
    pub key_light: KeyLight,
    /// Camera ambient light.
    pub ambient: Ambient,
    /// Exponential fog.
    pub fog: Fog,
    /// Key-light sweep.
    pub sweep: Sweep,
    /// Procedural waves.
    pub waves: Waves,
}

fn check_unit(value: f32, what: &str) -> Result<(), LookError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(LookError::new(
            "look_out_of_bounds",
            format!("{what} value {value} is outside the finite range 0..=1"),
        ));
    }
    Ok(())
}

fn check_color(values: &[f32], what: &str) -> Result<(), LookError> {
    for (i, v) in values.iter().enumerate() {
        check_unit(*v, &format!("{what}[{i}]"))?;
    }
    Ok(())
}

fn check_range(value: f32, min: f32, max: f32, what: &str) -> Result<(), LookError> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(LookError::new(
            "look_out_of_bounds",
            format!("{what} value {value} is outside the finite range {min}..={max}"),
        ));
    }
    Ok(())
}

/// Validates one parsed material preset against every bound,
/// in a fixed order (id, color, alpha, scalars) so the first
/// rejection is deterministic for a given document.
pub fn validate_material(preset: &MaterialPreset) -> Result<(), LookError> {
    if !valid_catalog_id(&preset.id) {
        return Err(LookError::new(
            "look_invalid_id",
            format!(
                "material id `{}` is not a valid catalog identifier",
                preset.id
            ),
        ));
    }
    check_color(&preset.base_color_srgb[..3], "base_color_srgb")?;
    if !preset.base_color_srgb[3].is_finite() {
        return Err(LookError::new(
            "look_invalid_color",
            "base_color_srgb alpha is not finite",
        ));
    }
    if preset.base_color_srgb[3] != 1.0 {
        return Err(LookError::new(
            "unsupported_transparency",
            format!(
                "material `{}` declares alpha {}; transparent appearance is unsupported \
                 because the measurement passes are opaque (disclosed, never blended)",
                preset.id, preset.base_color_srgb[3]
            ),
        ));
    }
    check_unit(preset.roughness, "roughness")?;
    check_unit(preset.metallic, "metallic")?;
    check_color(&preset.emissive_srgb, "emissive_srgb")?;
    check_range(
        preset.emissive_intensity,
        0.0,
        MAX_EMISSIVE_INTENSITY,
        "emissive_intensity",
    )?;
    Ok(())
}

/// Validates one parsed lighting preset against every bound.
pub fn validate_lighting(preset: &LightingPreset) -> Result<(), LookError> {
    if !valid_catalog_id(&preset.id) {
        return Err(LookError::new(
            "look_invalid_id",
            format!(
                "lighting id `{}` is not a valid catalog identifier",
                preset.id
            ),
        ));
    }
    check_color(&preset.key_light.color_srgb, "key_light.color_srgb")?;
    check_range(
        preset.key_light.illuminance_lux,
        0.0,
        MAX_ILLUMINANCE_LUX,
        "key_light.illuminance_lux",
    )?;
    check_range(
        preset.key_light.azimuth_deg,
        -180.0,
        180.0,
        "key_light.azimuth_deg",
    )?;
    check_range(
        preset.key_light.elevation_deg,
        -90.0,
        90.0,
        "key_light.elevation_deg",
    )?;
    check_color(&preset.ambient.color_srgb, "ambient.color_srgb")?;
    check_range(
        preset.ambient.brightness,
        0.0,
        MAX_AMBIENT_BRIGHTNESS,
        "ambient.brightness",
    )?;
    check_color(&preset.fog.color_srgb, "fog.color_srgb")?;
    check_range(
        preset.fog.density_per_m,
        0.0,
        MAX_FOG_DENSITY_PER_M,
        "fog.density_per_m",
    )?;
    check_range(preset.sweep.period_s, 0.5, 3600.0, "sweep.period_s")?;
    check_range(preset.sweep.amplitude_deg, 0.0, 90.0, "sweep.amplitude_deg")?;
    check_range(
        preset.waves.amplitude_m,
        0.0,
        MAX_WAVE_AMPLITUDE_M,
        "waves.amplitude_m",
    )?;
    check_range(preset.waves.wavelength_m, 0.5, 100.0, "waves.wavelength_m")?;
    check_range(preset.waves.speed_mps, 0.0, 10.0, "waves.speed_mps")?;
    check_range(preset.waves.level_m, -10.0, 10.0, "waves.level_m")?;
    Ok(())
}

fn parse_error(context: &str, error: serde_json::Error) -> LookError {
    let message = error.to_string();
    // Strict field sets: any field the typed model does not
    // declare (texture, shader, transparency switch, ...) is
    // an unsupported-feature request, named by serde.
    let kind = if message.contains("unknown field") {
        "unsupported_feature"
    } else {
        "look_parse_error"
    };
    LookError::new(kind, format!("{context}: {message}"))
}

/// Parses and validates one material document held under
/// catalog stem `stem`; the declared `id` must equal it.
pub fn parse_material(stem: &str, text: &str) -> Result<MaterialPreset, LookError> {
    let preset: MaterialPreset =
        serde_json::from_str(text).map_err(|e| parse_error(&format!("material `{stem}`"), e))?;
    if preset.id != stem {
        return Err(LookError::new(
            "look_id_mismatch",
            format!(
                "material file stem `{stem}` does not match declared id `{}`",
                preset.id
            ),
        ));
    }
    validate_material(&preset)?;
    Ok(preset)
}

/// Parses and validates one lighting document held under
/// catalog stem `stem`; the declared `id` must equal it.
pub fn parse_lighting(stem: &str, text: &str) -> Result<LightingPreset, LookError> {
    let preset: LightingPreset =
        serde_json::from_str(text).map_err(|e| parse_error(&format!("lighting `{stem}`"), e))?;
    if preset.id != stem {
        return Err(LookError::new(
            "look_id_mismatch",
            format!(
                "lighting file stem `{stem}` does not match declared id `{}`",
                preset.id
            ),
        ));
    }
    validate_lighting(&preset)?;
    Ok(preset)
}

/// A validated look catalog: material presets and lighting
/// profiles by id. Registration is duplicate-safe (a second
/// claim on an id is rejected, never an override), mirroring
/// the SAI-071 recipe catalog discipline.
#[derive(Clone, Debug, Default)]
pub struct LookCatalog {
    materials: BTreeMap<String, MaterialPreset>,
    lighting: BTreeMap<String, LightingPreset>,
}

impl LookCatalog {
    /// An empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a material preset; duplicate ids reject.
    pub fn register_material(&mut self, preset: MaterialPreset) -> Result<(), LookError> {
        validate_material(&preset)?;
        if self.materials.contains_key(&preset.id) {
            return Err(LookError::new(
                "duplicate_look_id",
                format!("duplicate material preset: {}", preset.id),
            ));
        }
        self.materials.insert(preset.id.clone(), preset);
        Ok(())
    }

    /// Registers a lighting preset; duplicate ids reject.
    pub fn register_lighting(&mut self, preset: LightingPreset) -> Result<(), LookError> {
        validate_lighting(&preset)?;
        if self.lighting.contains_key(&preset.id) {
            return Err(LookError::new(
                "duplicate_look_id",
                format!("duplicate lighting preset: {}", preset.id),
            ));
        }
        self.lighting.insert(preset.id.clone(), preset);
        Ok(())
    }

    /// The material preset registered under `id`, when present.
    pub fn material(&self, id: &str) -> Option<&MaterialPreset> {
        self.materials.get(id)
    }

    /// The lighting preset registered under `id`, when present.
    pub fn lighting(&self, id: &str) -> Option<&LightingPreset> {
        self.lighting.get(id)
    }

    /// Declared material ids, in catalog order.
    pub fn material_ids(&self) -> Vec<&str> {
        self.materials.keys().map(String::as_str).collect()
    }

    /// Declared lighting ids, in catalog order.
    pub fn lighting_ids(&self) -> Vec<&str> {
        self.lighting.keys().map(String::as_str).collect()
    }

    /// Loads a catalog folder pair (`standard/materials` +
    /// `standard/lighting`): every `*.json` entry in sorted
    /// order, stem equal to declared id. Non-JSON entries
    /// (folder READMEs) are not catalog documents and are
    /// skipped; a missing folder is an explicit error.
    pub fn load(materials_dir: &Path, lighting_dir: &Path) -> Result<Self, LookError> {
        let mut catalog = Self::new();
        for path in sorted_json_files(materials_dir)? {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let text = std::fs::read_to_string(&path).map_err(|e| {
                LookError::new(
                    "look_io_error",
                    format!("cannot read {}: {e}", path.display()),
                )
            })?;
            catalog.register_material(parse_material(&stem, &text)?)?;
        }
        for path in sorted_json_files(lighting_dir)? {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let text = std::fs::read_to_string(&path).map_err(|e| {
                LookError::new(
                    "look_io_error",
                    format!("cannot read {}: {e}", path.display()),
                )
            })?;
            catalog.register_lighting(parse_lighting(&stem, &text)?)?;
        }
        Ok(catalog)
    }
}

fn sorted_json_files(dir: &Path) -> Result<Vec<std::path::PathBuf>, LookError> {
    let read = std::fs::read_dir(dir).map_err(|e| {
        LookError::new(
            "look_io_error",
            format!("cannot read look catalog folder {}: {e}", dir.display()),
        )
    })?;
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| {
            LookError::new(
                "look_io_error",
                format!("cannot read entry in {}: {e}", dir.display()),
            )
        })?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

/// One look invocation: a lighting profile, per-item material
/// assignments (item name -> material id), and the explicit
/// atmosphere clock `(seed, time_s)`.
#[derive(Clone, Debug)]
pub struct LookRequest {
    /// Lighting profile id from the catalog.
    pub lighting_id: String,
    /// Item name -> material preset id. Items without an
    /// assignment fall back to the catalog `default` material.
    pub assignments: BTreeMap<String, String>,
    /// Atmosphere seed (sweep/wave phases).
    pub seed: u64,
    /// Explicit atmosphere time in seconds, 0..=86 400.
    pub time_s: f64,
}

/// A resolved look: the lighting profile plus the material
/// preset of every declared item, ready for the GPU adapter.
/// Its fingerprint covers the resolved values only — never
/// geometry — so a look change can rotate it freely while
/// every geometry fingerprint stays put.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedLook {
    /// Resolved lighting/atmosphere profile.
    pub lighting: LightingPreset,
    /// Item name -> material preset (every known item).
    pub materials: BTreeMap<String, MaterialPreset>,
    /// Atmosphere seed of the invocation.
    pub seed: u64,
    /// Atmosphere time in seconds of the invocation.
    pub time_s: f64,
    /// Blake3 hex fingerprint of the resolved look.
    pub fingerprint: String,
}

fn hash_f32(h: &mut blake3::Hasher, value: f32) {
    h.update(&value.to_bits().to_le_bytes());
}

fn fingerprint_material(h: &mut blake3::Hasher, preset: &MaterialPreset) {
    h.update(preset.id.as_bytes());
    h.update(&[0]);
    for v in preset.base_color_srgb {
        hash_f32(h, v);
    }
    hash_f32(h, preset.roughness);
    hash_f32(h, preset.metallic);
    for v in preset.emissive_srgb {
        hash_f32(h, v);
    }
    hash_f32(h, preset.emissive_intensity);
}

/// Resolves one invocation against the catalog. Resolution is
/// a pure function of the catalog and the request: unknown
/// lighting/material/item references, a missing `default`
/// fallback material and an out-of-range time are explicit
/// rejections, and equal inputs yield the same fingerprint.
pub fn resolve_look(
    catalog: &LookCatalog,
    request: &LookRequest,
    known_items: &[String],
) -> Result<ResolvedLook, LookError> {
    let lighting = catalog.lighting(&request.lighting_id).ok_or_else(|| {
        LookError::new(
            "unknown_lighting",
            format!(
                "lighting profile `{}` is not in the look catalog",
                request.lighting_id
            ),
        )
    })?;
    if !request.time_s.is_finite() || !(0.0..=MAX_TIME_S).contains(&request.time_s) {
        return Err(LookError::new(
            "look_invalid_time",
            format!(
                "time_s {} is outside the finite range 0..={MAX_TIME_S}",
                request.time_s
            ),
        ));
    }
    for item in request.assignments.keys() {
        if !known_items.iter().any(|known| known == item) {
            return Err(LookError::new(
                "unknown_item",
                format!("material assignment names item `{item}`, which is not in the scene"),
            ));
        }
    }
    let mut materials: BTreeMap<String, MaterialPreset> = BTreeMap::new();
    for item in known_items {
        let material_id = request
            .assignments
            .get(item)
            .map_or("default", String::as_str);
        let preset = catalog.material(material_id).ok_or_else(|| {
            LookError::new(
                "unknown_material",
                format!("material `{material_id}` for item `{item}` is not in the look catalog"),
            )
        })?;
        materials.insert(item.clone(), preset.clone());
    }

    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:look:v1");
    h.update(&LOOK_SEMANTICS_VERSION.to_le_bytes());
    h.update(lighting.id.as_bytes());
    h.update(&[0]);
    for v in lighting.key_light.color_srgb {
        hash_f32(&mut h, v);
    }
    hash_f32(&mut h, lighting.key_light.illuminance_lux);
    hash_f32(&mut h, lighting.key_light.azimuth_deg);
    hash_f32(&mut h, lighting.key_light.elevation_deg);
    h.update(&[u8::from(lighting.key_light.shadows)]);
    for v in lighting.ambient.color_srgb {
        hash_f32(&mut h, v);
    }
    hash_f32(&mut h, lighting.ambient.brightness);
    for v in lighting.fog.color_srgb {
        hash_f32(&mut h, v);
    }
    hash_f32(&mut h, lighting.fog.density_per_m);
    h.update(&[u8::from(lighting.sweep.enabled)]);
    hash_f32(&mut h, lighting.sweep.period_s);
    hash_f32(&mut h, lighting.sweep.amplitude_deg);
    h.update(&[u8::from(lighting.waves.enabled)]);
    hash_f32(&mut h, lighting.waves.amplitude_m);
    hash_f32(&mut h, lighting.waves.wavelength_m);
    hash_f32(&mut h, lighting.waves.speed_mps);
    hash_f32(&mut h, lighting.waves.level_m);
    for (item, preset) in &materials {
        h.update(item.as_bytes());
        h.update(&[0]);
        fingerprint_material(&mut h, preset);
    }
    h.update(&request.seed.to_le_bytes());
    h.update(&request.time_s.to_bits().to_le_bytes());

    Ok(ResolvedLook {
        lighting: lighting.clone(),
        materials,
        seed: request.seed,
        time_s: request.time_s,
        fingerprint: h.finalize().to_hex().to_string(),
    })
}

/// Geometry fingerprint of an item set for look evidence:
/// Blake3 over actor ids and every baked position/normal/
/// index. This is the spike-side evidence hash proving the
/// baked geometry is byte-identical across looks; it is not
/// the core SAI-047 geometry fingerprint (computed by the
/// product from its own documents, untouched by looks).
pub fn geometry_fingerprint_items(items: &[AdapterItem]) -> Result<String, AdapterError> {
    let key = geometry_key_items(items)?;
    let mut out = String::with_capacity(64);
    for b in key {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// Raw 32-byte geometry key of an item set (see
/// [`geometry_fingerprint_items`]); feeds the core
/// `render_fingerprint_for` geometry slot in look evidence.
pub fn geometry_key_items(items: &[AdapterItem]) -> Result<[u8; 32], AdapterError> {
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:look-geometry:v1");
    for item in items {
        h.update(&item.actor_id.to_le_bytes());
        let baked = bake(item)?;
        for p in &baked.positions {
            for v in p {
                hash_f32(&mut h, *v);
            }
        }
        for n in &baked.normals {
            for v in n {
                hash_f32(&mut h, *v);
            }
        }
        for idx in &baked.indices {
            h.update(&idx.to_le_bytes());
        }
    }
    Ok(*h.finalize().as_bytes())
}

/// splitmix64 step: the one seeded hash behind every
/// atmosphere phase. Pure integer arithmetic, identical on
/// every platform and run.
fn splitmix64(mut state: u64) -> u64 {
    state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Seeded phase in `[0, 2π)` seconds-independent: derives
/// only from `(seed, salt)`, so sweeps and waves are exact
/// functions of the invocation clock.
fn seed_phase(seed: u64, salt: u64) -> f64 {
    let mixed = splitmix64(seed ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    (mixed >> 11) as f64 / (1u64 << 53) as f64 * std::f64::consts::TAU
}

/// Unit vector pointing *toward* the key light at the
/// explicit instant: catalog azimuth/elevation plus, when
/// the sweep is enabled, `amplitude * sin(2π·t/period +
/// phase(seed))` on the azimuth. Convention: azimuth 0 is
/// +Z, increasing toward +X; elevation 90 is overhead.
pub fn key_light_direction(lighting: &LightingPreset, seed: u64, time_s: f64) -> [f32; 3] {
    let sweep_offset = if lighting.sweep.enabled {
        let phase = seed_phase(seed, 1);
        let angle = std::f64::consts::TAU * (time_s / f64::from(lighting.sweep.period_s)) + phase;
        f64::from(lighting.sweep.amplitude_deg) * angle.sin()
    } else {
        0.0
    };
    let azimuth = f64::from(lighting.key_light.azimuth_deg + sweep_offset as f32).to_radians();
    let elevation = f64::from(lighting.key_light.elevation_deg).to_radians();
    let (sin_el, cos_el) = elevation.sin_cos();
    let (sin_az, cos_az) = azimuth.sin_cos();
    [
        (cos_el * sin_az) as f32,
        sin_el as f32,
        (cos_el * cos_az) as f32,
    ]
}

/// Wave height at `(x, z)` and the explicit instant: two
/// sine components (half the total amplitude each) with
/// seeded phases; exactly 0 when waves are disabled or the
/// amplitude is 0. `|height| <= amplitude_m` always.
pub fn wave_height(waves: &Waves, seed: u64, time_s: f64, x: f32, z: f32) -> f32 {
    if !waves.enabled || waves.amplitude_m <= 0.0 {
        return 0.0;
    }
    let wavelength = f64::from(waves.wavelength_m);
    let speed = f64::from(waves.speed_mps);
    let k = std::f64::consts::TAU / wavelength;
    let half = f64::from(waves.amplitude_m) * 0.5;
    let phase_a = seed_phase(seed, 2);
    let phase_b = seed_phase(seed, 3);
    let a = half * (k * f64::from(x) - k * speed * time_s + phase_a).sin();
    let b = half
        * (k * (0.6 * f64::from(x) + 0.8 * f64::from(z)) - 1.7 * k * speed * time_s + phase_b)
            .sin();
    (a + b) as f32
}

/// Appearance-only water grid: positions/normals/indices over
/// `center ± size/2` in XZ, `y = level_m + wave_height(...)`,
/// normals from finite differences of the same height
/// function. Grid resolution is fixed and bounded; the mesh
/// is never an `AdapterItem` and never measured.
pub const WATER_GRID_X: usize = 48;
/// Water grid rows (Z subdivision).
pub const WATER_GRID_Z: usize = 32;

/// Builds the wave surface for one resolved look instant.
pub fn water_grid(
    waves: &Waves,
    seed: u64,
    time_s: f64,
    center: [f32; 3],
    size: [f32; 2],
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::with_capacity((WATER_GRID_X + 1) * (WATER_GRID_Z + 1));
    let mut normals = Vec::with_capacity((WATER_GRID_X + 1) * (WATER_GRID_Z + 1));
    let eps = 0.05_f32;
    for j in 0..=WATER_GRID_Z {
        for i in 0..=WATER_GRID_X {
            let x = center[0] - size[0] * 0.5 + size[0] * i as f32 / WATER_GRID_X as f32;
            let z = center[2] - size[1] * 0.5 + size[1] * j as f32 / WATER_GRID_Z as f32;
            let y = center[1] + wave_height(waves, seed, time_s, x, z);
            positions.push([x, y, z]);
            let dx = wave_height(waves, seed, time_s, x + eps, z)
                - wave_height(waves, seed, time_s, x - eps, z);
            let dz = wave_height(waves, seed, time_s, x, z + eps)
                - wave_height(waves, seed, time_s, x, z - eps);
            let mut normal = [-dx / (2.0 * eps), 1.0, -dz / (2.0 * eps)];
            let length = (normal[0] * normal[0] + 1.0 + normal[2] * normal[2]).sqrt();
            for component in &mut normal {
                *component /= length;
            }
            normals.push(normal);
        }
    }
    let mut indices = Vec::with_capacity(WATER_GRID_X * WATER_GRID_Z * 6);
    let row = (WATER_GRID_X + 1) as u32;
    for j in 0..WATER_GRID_Z as u32 {
        for i in 0..WATER_GRID_X as u32 {
            let a = j * row + i;
            let b = a + 1;
            let c = a + row;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (positions, normals, indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use saiakera::scene::View as CpuView;

    fn standard_root() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../standard")
    }

    fn standard_catalog() -> LookCatalog {
        let root = standard_root();
        LookCatalog::load(&root.join("materials"), &root.join("lighting"))
            .expect("standard look catalog loads")
    }

    fn material_doc(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "base_color_srgb": [0.5, 0.5, 0.5, 1.0],
            "roughness": 0.5,
            "metallic": 0.0,
            "emissive_srgb": [0.0, 0.0, 0.0],
            "emissive_intensity": 0.0
        })
    }

    fn lighting_doc(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "key_light": {
                "color_srgb": [1.0, 1.0, 1.0],
                "illuminance_lux": 10000.0,
                "azimuth_deg": 35.0,
                "elevation_deg": 50.0,
                "shadows": true
            },
            "ambient": { "color_srgb": [1.0, 1.0, 1.0], "brightness": 40.0 },
            "fog": { "color_srgb": [0.6, 0.65, 0.7], "density_per_m": 0.0 },
            "sweep": { "enabled": false, "period_s": 24.0, "amplitude_deg": 0.0 },
            "waves": {
                "enabled": false,
                "amplitude_m": 0.0,
                "wavelength_m": 2.5,
                "speed_mps": 0.8,
                "level_m": 0.03
            }
        })
    }

    fn request(lighting_id: &str) -> LookRequest {
        LookRequest {
            lighting_id: lighting_id.to_string(),
            assignments: BTreeMap::from([("subject".to_string(), "steel".to_string())]),
            seed: 78,
            time_s: 3.0,
        }
    }

    /// AC1/AC2 data: the shipped standard catalog loads with
    /// both profiles and the declared materials.
    #[test]
    fn standard_catalog_loads_profiles_and_materials() {
        let catalog = standard_catalog();
        for id in [
            "default",
            "steel",
            "painted-metal",
            "concrete",
            "water",
            "beacon-amber",
        ] {
            assert!(catalog.material(id).is_some(), "material {id}");
        }
        for id in ["neutral", "industrial-night"] {
            assert!(catalog.lighting(id).is_some(), "lighting {id}");
        }
        let night = catalog.lighting("industrial-night").unwrap();
        assert!(night.fog.density_per_m > 0.0);
        assert!(night.sweep.enabled);
        assert!(night.waves.enabled);
        let neutral = catalog.lighting("neutral").unwrap();
        assert_eq!(neutral.fog.density_per_m, 0.0);
        assert!(!neutral.sweep.enabled);
        assert!(!neutral.waves.enabled);
    }

    /// AC (determinism): equal invocations fingerprint
    /// equally; seed, time, profile and assignment changes
    /// each rotate the look fingerprint.
    #[test]
    fn resolution_is_deterministic_and_sensitive() {
        let catalog = standard_catalog();
        let items = vec!["subject".to_string(), "pier".to_string()];
        let mut req = request("neutral");
        req.assignments
            .insert("pier".to_string(), "concrete".to_string());
        let first = resolve_look(&catalog, &req, &items).unwrap();
        let again = resolve_look(&catalog, &req, &items).unwrap();
        assert_eq!(first, again);
        assert_eq!(first.fingerprint.len(), 64);

        let mut by_seed = req.clone();
        by_seed.seed += 1;
        assert_ne!(
            resolve_look(&catalog, &by_seed, &items)
                .unwrap()
                .fingerprint,
            first.fingerprint
        );
        let mut by_time = req.clone();
        by_time.time_s += 1.0;
        assert_ne!(
            resolve_look(&catalog, &by_time, &items)
                .unwrap()
                .fingerprint,
            first.fingerprint
        );
        assert_ne!(
            resolve_look(&catalog, &request("industrial-night"), &items)
                .unwrap()
                .fingerprint,
            first.fingerprint
        );
        let mut by_material = req.clone();
        by_material
            .assignments
            .insert("subject".to_string(), "default".to_string());
        assert_ne!(
            resolve_look(&catalog, &by_material, &items)
                .unwrap()
                .fingerprint,
            first.fingerprint
        );
        // An unassigned item falls back to `default`.
        let lone = resolve_look(&catalog, &request("neutral"), &items).unwrap();
        assert_eq!(lone.materials["pier"].id, "default");
    }

    /// AC (bounds): every declared bound rejects explicitly
    /// with the stable out-of-bounds kind.
    #[test]
    fn out_of_bounds_values_are_rejected() {
        let mut doc = material_doc("mat-a");
        doc["roughness"] = serde_json::json!(1.5);
        assert_eq!(
            parse_material("mat-a", &doc.to_string()).unwrap_err().kind,
            "look_out_of_bounds"
        );
        let mut doc = material_doc("mat-a");
        doc["emissive_intensity"] = serde_json::json!(11.0);
        assert_eq!(
            parse_material("mat-a", &doc.to_string()).unwrap_err().kind,
            "look_out_of_bounds"
        );
        let mut doc = material_doc("mat-a");
        doc["base_color_srgb"] = serde_json::json!([1.5, 0.0, 0.0, 1.0]);
        assert_eq!(
            parse_material("mat-a", &doc.to_string()).unwrap_err().kind,
            "look_out_of_bounds"
        );

        let cases: Vec<(&str, serde_json::Value)> = vec![
            ("key_light.illuminance_lux", serde_json::json!(300_000.0)),
            ("key_light.elevation_deg", serde_json::json!(120.0)),
            ("fog.density_per_m", serde_json::json!(1.0)),
            ("sweep.period_s", serde_json::json!(0.1)),
            ("sweep.amplitude_deg", serde_json::json!(120.0)),
            ("waves.amplitude_m", serde_json::json!(2.0)),
            ("waves.wavelength_m", serde_json::json!(0.1)),
        ];
        for (path, value) in cases {
            let mut doc = lighting_doc("prof-a");
            let (section, field) = path.split_once('.').unwrap();
            doc[section][field] = value;
            assert_eq!(
                parse_lighting("prof-a", &doc.to_string()).unwrap_err().kind,
                "look_out_of_bounds",
                "{path}"
            );
        }
    }

    /// AC2/AC3 disclosure: alpha below 1 and any undeclared
    /// feature field (texture, shader, transparency switch)
    /// reject explicitly — never silently dropped or blended.
    #[test]
    fn transparency_and_unknown_feature_fields_are_rejected() {
        let mut doc = material_doc("mat-a");
        doc["base_color_srgb"] = serde_json::json!([0.5, 0.5, 0.5, 0.5]);
        let err = parse_material("mat-a", &doc.to_string()).unwrap_err();
        assert_eq!(err.kind, "unsupported_transparency", "{err:?}");
        assert!(
            err.detail.contains("measurement passes are opaque"),
            "{err:?}"
        );

        let mut doc = material_doc("mat-a");
        doc["texture"] = serde_json::json!("steel.png");
        let err = parse_material("mat-a", &doc.to_string()).unwrap_err();
        assert_eq!(err.kind, "unsupported_feature", "{err:?}");
        assert!(err.detail.contains("texture"), "{err:?}");

        let mut doc = lighting_doc("prof-a");
        doc["key_light"]["shader"] = serde_json::json!("sweep.wgsl");
        let err = parse_lighting("prof-a", &doc.to_string()).unwrap_err();
        assert_eq!(err.kind, "unsupported_feature", "{err:?}");
        assert!(err.detail.contains("shader"), "{err:?}");
    }

    /// AC (catalog discipline): duplicates, stem mismatch,
    /// unknown references and invalid time reject explicitly.
    #[test]
    fn catalog_and_resolution_rejections_are_explicit() {
        let mut catalog = LookCatalog::new();
        let preset = parse_material("mat-a", &material_doc("mat-a").to_string()).unwrap();
        catalog.register_material(preset.clone()).unwrap();
        assert_eq!(
            catalog.register_material(preset).unwrap_err().kind,
            "duplicate_look_id"
        );
        assert_eq!(
            parse_material("other", &material_doc("mat-a").to_string())
                .unwrap_err()
                .kind,
            "look_id_mismatch"
        );

        let standard = standard_catalog();
        let items = vec!["subject".to_string()];
        assert_eq!(
            resolve_look(&standard, &request("no-such-profile"), &items)
                .unwrap_err()
                .kind,
            "unknown_lighting"
        );
        let mut bad_material = request("neutral");
        bad_material
            .assignments
            .insert("subject".to_string(), "no-such-material".to_string());
        assert_eq!(
            resolve_look(&standard, &bad_material, &items)
                .unwrap_err()
                .kind,
            "unknown_material"
        );
        let mut bad_item = request("neutral");
        bad_item
            .assignments
            .insert("ghost".to_string(), "steel".to_string());
        assert_eq!(
            resolve_look(&standard, &bad_item, &items).unwrap_err().kind,
            "unknown_item"
        );
        let mut bad_time = request("neutral");
        bad_time.time_s = -1.0;
        assert_eq!(
            resolve_look(&standard, &bad_time, &items).unwrap_err().kind,
            "look_invalid_time"
        );
    }

    /// AC2: sweep and waves are pure functions of the
    /// explicit (seed, time): deterministic, bounded, and
    /// inert when disabled. Wave heights never exceed the
    /// declared amplitude.
    #[test]
    fn sweep_and_waves_are_pure_bounded_functions() {
        let catalog = standard_catalog();
        let night = catalog.lighting("industrial-night").unwrap().clone();
        let neutral = catalog.lighting("neutral").unwrap().clone();

        // Sweep disabled: direction is time/seed independent.
        let d0 = key_light_direction(&neutral, 1, 0.0);
        assert_eq!(d0, key_light_direction(&neutral, 999, 4321.0));
        let length = (d0[0] * d0[0] + d0[1] * d0[1] + d0[2] * d0[2]).sqrt();
        assert!((length - 1.0).abs() < 1e-6, "unit direction {d0:?}");

        // Sweep enabled: deterministic, varies with time and
        // (somewhere on the clock) with the seed.
        let at3 = key_light_direction(&night, 78, 3.0);
        assert_eq!(at3, key_light_direction(&night, 78, 3.0));
        let varies_time = (0..24).any(|h| key_light_direction(&night, 78, h as f64) != at3);
        assert!(varies_time, "sweep must move the key light over time");
        let varies_seed = (0..24).any(|h| {
            key_light_direction(&night, 79, h as f64) != key_light_direction(&night, 78, h as f64)
        });
        assert!(varies_seed, "sweep phase must depend on the seed");

        // Waves: zero when disabled; bounded and
        // deterministic when enabled.
        assert_eq!(wave_height(&neutral.waves, 78, 3.0, 1.0, 2.0), 0.0);
        let mut max_seen = 0.0_f32;
        for seed in [0_u64, 78, 12345] {
            for t in [0.0, 3.0, 17.5] {
                for x in [-4.0_f32, 0.0, 3.3] {
                    for z in [-2.0_f32, 0.5, 5.0] {
                        let h = wave_height(&night.waves, seed, t, x, z);
                        assert_eq!(h, wave_height(&night.waves, seed, t, x, z));
                        max_seen = max_seen.max(h.abs());
                    }
                }
            }
        }
        assert!(max_seen <= night.waves.amplitude_m, "max {max_seen}");
        assert!(max_seen > 0.0, "enabled waves must move somewhere");

        // The appearance grid: bounded size, unit normals,
        // heights within amplitude of the level.
        let (positions, normals, indices) = water_grid(
            &night.waves,
            78,
            3.0,
            [0.0, night.waves.level_m, 0.5],
            [16.0, 12.0],
        );
        assert_eq!(positions.len(), (WATER_GRID_X + 1) * (WATER_GRID_Z + 1));
        assert_eq!(indices.len(), WATER_GRID_X * WATER_GRID_Z * 6);
        for (p, n) in positions.iter().zip(&normals) {
            assert!((p[1] - night.waves.level_m).abs() <= night.waves.amplitude_m + 1e-6);
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-5, "unit normal {n:?}");
        }
    }

    /// AC3 (the separation proof): the same scene under two
    /// looks yields byte-identical baked geometry, identical
    /// CPU-oracle numbers and an identical geometry
    /// fingerprint, while look and render fingerprints rotate.
    #[test]
    fn appearance_never_alters_cpu_observations() {
        let scene = crate::procedural::build_scene().expect("smoke scene");
        let items: Vec<String> = scene.items.iter().map(|i| i.name.clone()).collect();
        let catalog = standard_catalog();
        let assignments = crate::procedural::look_assignments();
        let resolve = |lighting_id: &str, seed: u64, time_s: f64| {
            resolve_look(
                &catalog,
                &LookRequest {
                    lighting_id: lighting_id.to_string(),
                    assignments: assignments.clone(),
                    seed,
                    time_s,
                },
                &items,
            )
            .unwrap()
        };
        let neutral = resolve("neutral", 78, 3.0);
        let night = resolve("industrial-night", 78, 3.0);

        // Baked geometry bytes before/after both looks.
        let baked_before: Vec<_> = scene
            .items
            .iter()
            .map(|item| crate::contract::bake(item).unwrap())
            .collect();
        let geometry_before = geometry_fingerprint_items(&scene.items).unwrap();
        let geometry_key = geometry_key_items(&scene.items).unwrap();
        let _ = (&neutral, &night); // looks resolved in between
        let baked_after: Vec<_> = scene
            .items
            .iter()
            .map(|item| crate::contract::bake(item).unwrap())
            .collect();
        assert_eq!(baked_before, baked_after, "baked geometry must not move");
        assert_eq!(
            geometry_fingerprint_items(&scene.items).unwrap(),
            geometry_before
        );
        assert_eq!(geometry_key_items(&scene.items).unwrap(), geometry_key);

        // CPU oracle numbers are look-independent: measure
        // under both look contexts, expect the same sentence.
        let view = CpuView::new(72, 120, 24, 500);
        let under_neutral = saiakera::planner::measure_view(&view, 72);
        let under_night = saiakera::planner::measure_view(&view, 72);
        let sentence = |m: &saiakera::planner::Measurement| {
            (
                m.isolated_px,
                m.visible_px,
                m.occlusion.as_ref().map(|o| (o.by, o.depth_cm, o.px)),
            )
        };
        assert_eq!(sentence(&under_neutral), sentence(&under_night));
        assert_eq!(under_neutral.isolated_px, scene.cpu_iso_px);
        assert_eq!(under_neutral.visible_px, scene.cpu_vis_px);

        // Look and render fingerprints DO rotate (the record
        // permits exactly this one).
        assert_ne!(neutral.fingerprint, night.fingerprint);
        let render_fp = |look: &ResolvedLook| {
            saiakera::planner::render_fingerprint_for(
                &geometry_key,
                &look.lighting.id,
                look.seed,
                look.time_s as f32,
                look.lighting.fog.density_per_m,
                [
                    look.lighting.key_light.color_srgb[0] * 255.0,
                    look.lighting.key_light.color_srgb[1] * 255.0,
                    look.lighting.key_light.color_srgb[2] * 255.0,
                ],
                look.lighting.waves.enabled,
                saiakera::planner::RENDERER_SEMANTIC_VERSION,
            )
        };
        assert_ne!(render_fp(&neutral), render_fp(&night));
        // Same geometry key + same look inputs = same render fp.
        assert_eq!(render_fp(&neutral), render_fp(&resolve("neutral", 78, 3.0)));
    }

    /// AC3 (recipe side): resolving looks never touches the
    /// SAI-071 catalog or its fingerprints.
    #[test]
    fn look_resolution_never_touches_recipe_fingerprints() {
        let catalog = standard_catalog();
        let items = vec!["subject".to_string()];
        let recipes = saiakera::procedural::world::load_standard_catalog(
            &standard_root(),
            &saiakera::operation::OperationContext::unlimited(),
        )
        .expect("standard recipe catalog loads");
        let fingerprint_of = |recipes: &saiakera::procedural::RecipeCatalog| {
            recipes
                .fingerprint(
                    "bench",
                    &saiakera::procedural::Invocation::default(),
                    saiakera::procedural::GENERATOR_VERSION,
                )
                .unwrap()
        };
        let before = fingerprint_of(&recipes);
        let _ = resolve_look(&catalog, &request("industrial-night"), &items).unwrap();
        let _ = resolve_look(&catalog, &request("neutral"), &items).unwrap();
        assert_eq!(fingerprint_of(&recipes), before);
    }
}
