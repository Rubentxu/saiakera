//! The orrery preset (SAI-150, Orbe v2.1): one descriptor, one
//! typed parameter set and one expansion to the supported
//! native shot data.
//!
//! The pilot wrote full trajectories and 84 camera records by
//! hand. This module derives the same shot from a compact typed
//! recipe — seed, style and freeze — over the existing
//! contracts, and nothing else:
//!
//! - [`orrery_descriptor`] is the single preset descriptor: the
//!   recipe identity and version, the one explicit root, the
//!   named anchors, the permitted style/material/camera terms,
//!   the goals and every parameter's unit, default and range.
//!   The TypeScript `sai.direct({ scene: "orrery", seed })` and
//!   `sai.recipe("orrery", ...)` forms plan from a mirror of
//!   this descriptor (cross-checked against the committed
//!   `tests/fixtures/sai150/orrery-descriptor.json` fixture).
//! - [`planet_recipe`] and [`orrery_recipe`] bind the preset to
//!   the SAI-071 procedural catalog: a child sphere recipe
//!   composed once per planet under its stable namespace
//!   (`jade`, `marfil`, `cobre`), a base slab and the sun at
//!   the explicit pivot anchor. Resolution is the existing
//!   resolver's; seed derivation is keyed by namespace, so a
//!   detail keyed to one planet cannot perturb its siblings.
//! - [`ResolvedOrrery::expand`] turns the effective parameters
//!   into the editable native document — the existing
//!   [`Rehearsal`](crate::modules::rehearsal::Rehearsal) with
//!   its [`Assembly`](crate::modules::Assembly) scene, its
//!   one-shot [`Film`](crate::film::Film) carrying the declared
//!   freeze as a zero-rate time-mapping segment, and its
//!   keyframed camera path (SAI-148). There is no second scene
//!   format: frame arrays are generated here, inside Rust,
//!   and never cross the model boundary — what crosses it is
//!   the compact parameter set.
//!
//! The reference values are the mathematical recipe of the
//! Orbe document (doc-006 in the home board): a 1.53 × 0.22 ×
//! 1.53 m base, a sun sphere of radius 0.487 m centred at
//! (0, 1.63, 0), three planets on inclined circular orbits
//! about that pivot, an 84-frame shot at 24 fps whose world
//! freezes over [24, 60) while the `orbit-rise` camera keeps
//! moving, vertical field 35°, ground limits ±8 m. Planet
//! centres and camera eyes/targets are rounded to seven
//! decimals before storage, exactly as the reference
//! prescribes; sampling the expanded document reproduces the
//! reference centres within 1e-5 m and its projections within
//! 0.01 px at 576 × 324 (SAI-150 AC2, tested in
//! `tests/sai150_orrery.rs`).

use super::catalog::RecipeCatalog;
use super::resolve::{ResolvedAsset, resolve_with_context};
use super::schema::{
    AnchorDef, CountExpr, INVALID_PARAMETER, Invocation, LengthExpr, ParamAssignment, ParamDef,
    ParamKind, ParamValue, ParameterValues, PlacementSpec, ProceduralError, RecipeDef, RecipeOp,
    ShapeTemplate,
};
use crate::cinematic_composition::RecipeRef;
use crate::film::{
    Film, FilmId, Interpolation, Shot, ShotId, ShotTimeMapping, TimeRate, TimeSegment,
};
use crate::geometry::Budget;
use crate::geometry::Radian;
use crate::modules::rehearsal::{Rehearsal, ShotCamera};
use crate::modules::{
    Assembly, Camera, CameraMode, CameraPath, CameraPathKey, Form, Instance, Key, Road, Trajectory,
};
use crate::operation::OperationContext;
use crate::scene::Meter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Catalog id of the orrery recipe (and of its preset root).
pub const ORRERY_ID: &str = "orrery";
/// Catalog id of the composed planet child recipe.
pub const PLANET_ID: &str = "planet";
/// Descriptor (preset) version; the recipe schema version stays 1.
pub const ORRERY_DESCRIPTOR_VERSION: u32 = 1;
/// Stable namespace (semantic id) of each planet, in order.
pub const PLANET_NAMES: [&str; 3] = ["jade", "marfil", "cobre"];
/// The one shot camera (`sai.recipe(...).camera("orbit-rise")`).
pub const ORBIT_RISE_CAMERA: &str = "orbit-rise";
/// Error code when an expansion would exceed a bounded array cap.
pub const EXPANSION_LIMIT_EXCEEDED: &str = "expansion_limit_exceeded";

/// One declared parameter of the descriptor: name, unit, range
/// and default. The unit word is the stable one the SDK plans
/// against (`meter`, `radian`, `rad/s`, `choice`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorParam {
    /// Parameter name (a catalog identifier).
    pub name: String,
    /// Unit of the value (`meter`, `radian`, `dimensionless`,
    /// `rad/s`, `choice`).
    pub unit: String,
    /// Inclusive lower bound (choice bounds are 0/1 sentinels).
    pub min: f64,
    /// Inclusive upper bound.
    pub max: f64,
    /// Default value (a number, or the option name for choices).
    pub default: serde_json::Value,
}

/// The orbit-rise camera coefficients of the reference shot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrbitRiseCamera {
    /// Azimuth at u = 0 (radians).
    pub azimuth_start: f64,
    /// Total smoothed azimuth span (radians).
    pub azimuth_span: f64,
    /// Eye radius at the ends (meters).
    pub radius_base: f64,
    /// Mid-shot radius dip (meters): radius = base − dip·sin(πu).
    pub radius_dip: f64,
    /// Eye height at u = 0 (meters).
    pub eye_height_start: f64,
    /// Eye height drop over the shot (meters).
    pub eye_height_drop: f64,
    /// Target height at u = 0 (meters).
    pub target_height_start: f64,
    /// Target height rise over the shot (meters).
    pub target_rise: f64,
    /// Vertical field of view (degrees).
    pub fov_deg: f32,
}

/// The freeze segment `[from, until)` in shot-local frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FreezeSegment {
    /// First frozen local frame (included).
    pub from: u32,
    /// First resumed local frame (excluded).
    pub until: u32,
}

/// The one orrery preset descriptor (SAI-150 AC8): every term
/// both the short `direct` form and the explicit `recipe` form
/// resolve from. Derived once here; the SDK mirrors it and the
/// fixture cross-checks the mirror.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrreryDescriptor {
    /// Descriptor version.
    pub version: u32,
    /// Recipe identity (`orrery`).
    pub recipe: String,
    /// The one explicit root every plan composes under.
    pub root: String,
    /// Semantic subject of the scene (the sun's actor).
    pub subject: String,
    /// Film-clock subject the film document requires (`probe`).
    pub film_subject: String,
    /// Shot identifier inside the expanded film.
    pub shot: String,
    /// Explicit pivot anchor name (`sun`).
    pub pivot_anchor: String,
    /// Pivot position in meters (the sun centre).
    pub pivot: [f32; 3],
    /// Every named anchor the preset declares, in order.
    pub anchors: Vec<String>,
    /// Permitted style/material terms, in order.
    pub materials: Vec<String>,
    /// Permitted camera terms, in order.
    pub cameras: Vec<String>,
    /// Declared goals of the preset, in order.
    pub goals: Vec<String>,
    /// Shot length in frames.
    pub frames: u32,
    /// Frames per second of the shot clock.
    pub fps: u32,
    /// Default freeze segment.
    pub freeze: FreezeSegment,
    /// Orbit-rise camera coefficients.
    pub camera_orbit_rise: OrbitRiseCamera,
    /// Ground limits (±) in meters.
    pub ground_limit_m: f32,
    /// Cap on camera-path keys (expansion is rejected past it
    /// before any key array is allocated).
    pub max_camera_keys: usize,
    /// Cap on trajectory keys per planet, same discipline.
    pub max_trajectory_keys: usize,
    /// Every typed parameter, in declaration order.
    pub parameters: Vec<DescriptorParam>,
}

fn descriptor_param(
    name: &str,
    unit: &str,
    min: f64,
    max: f64,
    default: serde_json::Value,
) -> DescriptorParam {
    DescriptorParam {
        name: name.to_string(),
        unit: unit.to_string(),
        min,
        max,
        default,
    }
}

/// The reference orbit of one planet (doc-006 table): distance
/// and body radius in meters, inclination/axis/phase in
/// radians, angular speed in rad/s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanetParams {
    /// Orbit distance from the pivot, in meters.
    pub distance: Meter,
    /// Orbit inclination, in radians.
    pub inclination: Radian,
    /// Orbit-plane axis rotation, in radians.
    pub axis: Radian,
    /// Phase at world frame 0, in radians.
    pub phase: Radian,
    /// Angular speed, in rad/s (scalar in the recipe language).
    pub angular_speed: f32,
    /// Body radius, in meters.
    pub body_radius: Meter,
}

impl PlanetParams {
    /// The centre at world frame `w` about `pivot`, from the
    /// reference formulas in f64 with components rounded to
    /// seven decimals, as the reference prescribes.
    pub fn centre_at(&self, pivot_y: f64, fps: f64, w: u32) -> [f32; 3] {
        let q = f64::from(self.phase.0) + f64::from(self.angular_speed) * f64::from(w) / fps;
        let dist = f64::from(self.distance.0);
        let incl = f64::from(self.inclination.0);
        let axis = f64::from(self.axis.0);
        let x = dist * q.cos();
        let z = dist * incl.cos() * q.sin();
        let y = pivot_y + dist * incl.sin() * q.sin();
        let round7 = |v: f64| ((v * 1.0e7).round() / 1.0e7) as f32;
        [
            round7(x * axis.cos() - z * axis.sin()),
            round7(y),
            round7(x * axis.sin() + z * axis.cos()),
        ]
    }
}

/// The typed orrery parameter set (SAI-150 AC7): named
/// parameters with explicit units, an explicit pivot (the sun
/// centre, [`OrreryParams::pivot`]), and the reference values
/// exposed as defaults ([`OrreryParams::defaults`]).
#[derive(Clone, Debug, PartialEq)]
pub struct OrreryParams {
    /// Permitted style/material term (a named material).
    pub style: String,
    /// Sun body radius, in meters.
    pub sun_radius: Meter,
    /// Sun centre height — the pivot height — in meters.
    pub sun_height: Meter,
    /// Base slab sides, in meters.
    pub base_size: [Meter; 3],
    /// The three planets, in [`PLANET_NAMES`] order.
    pub planets: [PlanetParams; 3],
    /// Shot length in frames.
    pub frames: u32,
    /// Frames per second.
    pub fps: u32,
    /// Declared freeze segment (shot-local frames).
    pub freeze: FreezeSegment,
}

impl Default for OrreryParams {
    fn default() -> Self {
        Self::defaults()
    }
}

impl OrreryParams {
    /// The reference parameter set (doc-006): the defaults every
    /// committed fixture and both SDK forms resolve from.
    pub fn defaults() -> Self {
        let planet = |distance: f32,
                      inclination: f32,
                      axis: f32,
                      phase: f32,
                      angular_speed: f32,
                      body_radius: f32| {
            PlanetParams {
                distance: Meter(distance),
                inclination: Radian(inclination),
                axis: Radian(axis),
                phase: Radian(phase),
                angular_speed,
                body_radius: Meter(body_radius),
            }
        };
        Self {
            style: "default".to_string(),
            sun_radius: Meter(0.487),
            sun_height: Meter(1.63),
            base_size: [Meter(1.53), Meter(0.22), Meter(1.53)],
            planets: [
                planet(1.26, 0.46, 0.28, 0.42, 1.83, 0.149),
                planet(0.94, 1.04, 2.10, 3.23, -2.30, 0.113),
                planet(1.18, 1.26, -0.56, 1.60, 1.67, 0.09),
            ],
            frames: 84,
            fps: 24,
            freeze: FreezeSegment {
                from: 24,
                until: 60,
            },
        }
    }

    /// The explicit pivot: the sun centre in meters. Every
    /// planet orbit is measured from this point.
    pub fn pivot(&self) -> [f32; 3] {
        [0.0, self.sun_height.0, 0.0]
    }

    /// Prefix of planet `index` in flattened parameter names.
    fn planet_prefix(index: usize) -> &'static str {
        PLANET_NAMES[index]
    }

    /// Distinct world samples the shot reads: worlds before the
    /// freeze, the single frozen world, and the resumed worlds.
    /// Pure arithmetic on the declared segment — computed (and
    /// capped) before any key array exists (AC4).
    pub fn distinct_worlds(&self) -> u32 {
        self.freeze.from + (self.frames - self.freeze.until)
    }

    /// Validates the set at its source: permitted style, finite
    /// values inside the descriptor ranges, a non-empty freeze
    /// inside the shot, and expansion caps checked from counts
    /// alone, before allocation.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        let descriptor = orrery_descriptor();
        let bad = |message: String, path: &str| {
            ProceduralError::at(INVALID_PARAMETER, message, path.to_string())
        };
        if !descriptor.materials.contains(&self.style) {
            return Err(bad(
                format!(
                    "unknown style/material `{}`; permitted choices: {}",
                    self.style,
                    descriptor.materials.join(", ")
                ),
                "parameters.style",
            ));
        }
        let finite = |name: &str, value: f32| -> Result<(), ProceduralError> {
            if value.is_finite() {
                Ok(())
            } else {
                Err(bad(
                    format!("parameter `{name}` must be a finite number"),
                    &format!("parameters.{name}"),
                ))
            }
        };
        let in_range =
            |name: &str, value: f32, min: f32, max: f32| -> Result<(), ProceduralError> {
                finite(name, value)?;
                if value < min || value > max {
                    return Err(bad(
                        format!("parameter `{name}` must be between {min} and {max}"),
                        &format!("parameters.{name}"),
                    ));
                }
                Ok(())
            };
        in_range("sun_radius", self.sun_radius.0, 0.05, 2.0)?;
        in_range("sun_height", self.sun_height.0, 0.1, 10.0)?;
        for (i, side) in self.base_size.iter().enumerate() {
            in_range(&format!("base_size_{i}"), side.0, 0.05, 8.0)?;
        }
        let two_pi = std::f32::consts::TAU;
        for (index, planet) in self.planets.iter().enumerate() {
            let p = Self::planet_prefix(index);
            in_range(&format!("{p}_distance"), planet.distance.0, 0.01, 8.0)?;
            in_range(
                &format!("{p}_inclination"),
                planet.inclination.0,
                -std::f32::consts::PI,
                std::f32::consts::PI,
            )?;
            in_range(
                &format!("{p}_axis"),
                planet.axis.0,
                -std::f32::consts::PI * 2.0,
                std::f32::consts::PI * 2.0,
            )?;
            in_range(&format!("{p}_phase"), planet.phase.0, -two_pi, two_pi)?;
            in_range(
                &format!("{p}_angular_speed"),
                planet.angular_speed,
                -10.0,
                10.0,
            )?;
            in_range(&format!("{p}_body_radius"), planet.body_radius.0, 0.01, 1.0)?;
        }
        if self.fps == 0 {
            return Err(bad(
                "fps must be a positive frame rate".to_string(),
                "parameters.fps",
            ));
        }
        if self.frames < 2 {
            return Err(bad(
                format!(
                    "the shot needs at least 2 frames for a camera path, not {}",
                    self.frames
                ),
                "parameters.frames",
            ));
        }
        if self.freeze.from == 0
            || self.freeze.from >= self.freeze.until
            || self.freeze.until > self.frames
        {
            return Err(bad(
                format!(
                    "the freeze [{} , {}) must be a non-empty segment inside the {}-frame shot",
                    self.freeze.from, self.freeze.until, self.frames
                ),
                "parameters.freeze",
            ));
        }
        if self.frames as usize > descriptor.max_camera_keys {
            return Err(ProceduralError::at(
                EXPANSION_LIMIT_EXCEEDED,
                format!(
                    "the camera path would declare {} keys; the maximum is {}",
                    self.frames, descriptor.max_camera_keys
                ),
                "parameters.frames",
            ));
        }
        let worlds = self.distinct_worlds() as usize;
        if worlds > descriptor.max_trajectory_keys {
            return Err(ProceduralError::at(
                EXPANSION_LIMIT_EXCEEDED,
                format!(
                    "the planet trajectories would declare {worlds} keys each; the maximum is {}",
                    descriptor.max_trajectory_keys
                ),
                "parameters.freeze",
            ));
        }
        Ok(())
    }

    /// Flattened typed values by parameter name (the descriptor
    /// names): lengths in meters, angles in radians, angular
    /// speeds as scalars, the style as a choice.
    pub fn parameter_values(&self) -> ParameterValues {
        let mut values = ParameterValues::new();
        values.insert("style".to_string(), ParamValue::Choice(self.style.clone()));
        values.insert(
            "sun_radius".to_string(),
            ParamValue::Length(self.sun_radius),
        );
        values.insert(
            "sun_height".to_string(),
            ParamValue::Length(self.sun_height),
        );
        for (i, side) in self.base_size.iter().enumerate() {
            values.insert(format!("base_size_{i}"), ParamValue::Length(*side));
        }
        for (index, planet) in self.planets.iter().enumerate() {
            let p = Self::planet_prefix(index);
            values.insert(format!("{p}_distance"), ParamValue::Length(planet.distance));
            values.insert(
                format!("{p}_inclination"),
                ParamValue::Angle(planet.inclination),
            );
            values.insert(format!("{p}_axis"), ParamValue::Angle(planet.axis));
            values.insert(format!("{p}_phase"), ParamValue::Angle(planet.phase));
            values.insert(
                format!("{p}_angular_speed"),
                ParamValue::Scalar(planet.angular_speed),
            );
            values.insert(
                format!("{p}_body_radius"),
                ParamValue::Length(planet.body_radius),
            );
        }
        values
    }

    /// Applies `overrides` onto the defaults, reporting the
    /// effective set with per-parameter provenance (AC5).
    /// Unknown names, wrong units, non-finite values and
    /// out-of-range values are rejected at their source path,
    /// before anything is allocated (AC4).
    pub fn resolve(overrides: &ParameterValues) -> Result<ResolvedOrrery, ProceduralError> {
        let descriptor = orrery_descriptor();
        let permitted: Vec<&str> = descriptor
            .parameters
            .iter()
            .map(|param| param.name.as_str())
            .collect();
        let mut params = Self::defaults();
        let mut provenance: BTreeMap<String, ParamProvenance> = BTreeMap::new();
        for param in &descriptor.parameters {
            provenance.insert(
                param.name.clone(),
                ParamProvenance {
                    source: "descriptor-default".to_string(),
                    source_path: format!("orrery.descriptor.parameters.{}", param.name),
                },
            );
        }
        let bad =
            |message: String, path: String| ProceduralError::at(INVALID_PARAMETER, message, path);
        for (name, value) in overrides {
            let path = format!("parameters.{name}");
            let declared = descriptor
                .parameters
                .iter()
                .find(|param| &param.name == name)
                .ok_or_else(|| {
                    bad(
                        format!(
                            "unknown parameter `{name}`; permitted choices: {}",
                            permitted.join(", ")
                        ),
                        path.clone(),
                    )
                })?;
            // Unit check against the descriptor, then the typed
            // range/finiteness check of the value itself.
            let value_ok = match (value, declared.unit.as_str()) {
                (ParamValue::Length(v), "meter") => {
                    v.0.is_finite()
                        && f64::from(v.0) >= declared.min
                        && f64::from(v.0) <= declared.max
                }
                (ParamValue::Angle(v), "radian") => {
                    v.0.is_finite()
                        && f64::from(v.0) >= declared.min
                        && f64::from(v.0) <= declared.max
                }
                (ParamValue::Scalar(v), unit) if unit == "rad/s" || unit == "dimensionless" => {
                    v.is_finite() && f64::from(*v) >= declared.min && f64::from(*v) <= declared.max
                }
                (ParamValue::Choice(choice), "choice") => descriptor.materials.contains(choice),
                _ => false,
            };
            if !value_ok {
                let message = if declared.unit == "choice" {
                    match value {
                        ParamValue::Choice(choice) => format!(
                            "unknown choice `{choice}` for parameter `{name}`; permitted choices: {}",
                            descriptor.materials.join(", ")
                        ),
                        _ => format!(
                            "parameter `{name}` expects a choice value, not {value:?}; permitted choices: {}",
                            descriptor.materials.join(", ")
                        ),
                    }
                } else {
                    format!(
                        "parameter `{name}` must be a finite {} value between {} and {}, got {value:?}",
                        declared.unit, declared.min, declared.max
                    )
                };
                return Err(bad(message, path));
            }
            match (name.as_str(), value) {
                ("style", ParamValue::Choice(choice)) => params.style = choice.clone(),
                ("sun_radius", ParamValue::Length(v)) => params.sun_radius = *v,
                ("sun_height", ParamValue::Length(v)) => params.sun_height = *v,
                ("base_size_0", ParamValue::Length(v)) => params.base_size[0] = *v,
                ("base_size_1", ParamValue::Length(v)) => params.base_size[1] = *v,
                ("base_size_2", ParamValue::Length(v)) => params.base_size[2] = *v,
                _ => {
                    let (index, field) = name
                        .split_once('_')
                        .ok_or_else(|| bad(format!("unknown parameter `{name}`"), path.clone()))?;
                    let planet_index = PLANET_NAMES
                        .iter()
                        .position(|planet| *planet == index)
                        .ok_or_else(|| bad(format!("unknown parameter `{name}`"), path.clone()))?;
                    match (field, value) {
                        ("distance", ParamValue::Length(v)) => {
                            params.planets[planet_index].distance = *v
                        }
                        ("inclination", ParamValue::Angle(v)) => {
                            params.planets[planet_index].inclination = *v
                        }
                        ("axis", ParamValue::Angle(v)) => params.planets[planet_index].axis = *v,
                        ("phase", ParamValue::Angle(v)) => params.planets[planet_index].phase = *v,
                        ("angular_speed", ParamValue::Scalar(v)) => {
                            params.planets[planet_index].angular_speed = *v
                        }
                        ("body_radius", ParamValue::Length(v)) => {
                            params.planets[planet_index].body_radius = *v
                        }
                        _ => return Err(bad(format!("unknown parameter `{name}`"), path)),
                    }
                }
            }
            provenance.insert(
                name.clone(),
                ParamProvenance {
                    source: "invocation".to_string(),
                    source_path: format!("invocation.parameters.{name}"),
                },
            );
        }
        params.validate()?;
        Ok(ResolvedOrrery { params, provenance })
    }
}

/// Where one effective parameter value came from: the
/// descriptor default or the caller's invocation, with the
/// source path that produced it (AC5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamProvenance {
    /// `descriptor-default` or `invocation`.
    pub source: String,
    /// Dotted source path, e.g.
    /// `orrery.descriptor.parameters.jade_distance`.
    pub source_path: String,
}

/// One effective parameter with its value, unit and provenance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedParam {
    /// Parameter name.
    pub name: String,
    /// Effective value (number, or option name for choices).
    pub value: serde_json::Value,
    /// Unit word of the descriptor declaration.
    pub unit: String,
    /// Where the value came from.
    pub provenance: ParamProvenance,
}

/// The effective parameter set after overrides, with the
/// provenance of every value (AC5). Expansion starts here.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedOrrery {
    /// Effective typed parameters.
    pub params: OrreryParams,
    /// Provenance by parameter name (descriptor order kept in
    /// [`ResolvedOrrery::resolved_parameters`]).
    pub provenance: BTreeMap<String, ParamProvenance>,
}

impl ResolvedOrrery {
    /// Effective parameters in descriptor declaration order,
    /// each with value, unit and source path (AC5).
    pub fn resolved_parameters(&self) -> Vec<ResolvedParam> {
        let descriptor = orrery_descriptor();
        let values = self.params.parameter_values();
        descriptor
            .parameters
            .iter()
            .map(|param| {
                let value = match values.get(&param.name) {
                    Some(ParamValue::Length(v)) => serde_json::json!(v.0),
                    Some(ParamValue::Angle(v)) => serde_json::json!(v.0),
                    Some(ParamValue::Scalar(v)) => serde_json::json!(v),
                    Some(ParamValue::Choice(choice)) => serde_json::json!(choice),
                    Some(other) => serde_json::json!(format!("{other:?}")),
                    None => param.default.clone(),
                };
                ResolvedParam {
                    name: param.name.clone(),
                    value,
                    unit: param.unit.clone(),
                    provenance: self.provenance.get(&param.name).cloned().unwrap_or(
                        ParamProvenance {
                            source: "descriptor-default".to_string(),
                            source_path: format!("orrery.descriptor.parameters.{}", param.name),
                        },
                    ),
                }
            })
            .collect()
    }
}

/// The one orrery preset descriptor (see the module docs).
/// Built from [`OrreryParams::defaults`] so the declared
/// defaults can never drift from the typed defaults.
pub fn orrery_descriptor() -> OrreryDescriptor {
    let defaults = OrreryParams::defaults();
    let values = defaults.parameter_values();
    let num = |name: &str| -> serde_json::Value {
        match values.get(name) {
            Some(ParamValue::Length(v)) => serde_json::json!(f64::from(v.0)),
            Some(ParamValue::Angle(v)) => serde_json::json!(f64::from(v.0)),
            Some(ParamValue::Scalar(v)) => serde_json::json!(f64::from(*v)),
            Some(ParamValue::Choice(choice)) => serde_json::json!(choice),
            _ => serde_json::Value::Null,
        }
    };
    let two_pi = std::f64::consts::TAU;
    let pi = std::f64::consts::PI;
    let mut parameters = vec![
        descriptor_param("style", "choice", 0.0, 1.0, num("style")),
        descriptor_param("sun_radius", "meter", 0.05, 2.0, num("sun_radius")),
        descriptor_param("sun_height", "meter", 0.1, 10.0, num("sun_height")),
        descriptor_param("base_size_0", "meter", 0.05, 8.0, num("base_size_0")),
        descriptor_param("base_size_1", "meter", 0.05, 8.0, num("base_size_1")),
        descriptor_param("base_size_2", "meter", 0.05, 8.0, num("base_size_2")),
    ];
    for planet in PLANET_NAMES {
        parameters.push(descriptor_param(
            &format!("{planet}_distance"),
            "meter",
            0.01,
            8.0,
            num(&format!("{planet}_distance")),
        ));
        parameters.push(descriptor_param(
            &format!("{planet}_inclination"),
            "radian",
            -pi,
            pi,
            num(&format!("{planet}_inclination")),
        ));
        parameters.push(descriptor_param(
            &format!("{planet}_axis"),
            "radian",
            -two_pi,
            two_pi,
            num(&format!("{planet}_axis")),
        ));
        parameters.push(descriptor_param(
            &format!("{planet}_phase"),
            "radian",
            -two_pi,
            two_pi,
            num(&format!("{planet}_phase")),
        ));
        parameters.push(descriptor_param(
            &format!("{planet}_angular_speed"),
            "rad/s",
            -10.0,
            10.0,
            num(&format!("{planet}_angular_speed")),
        ));
        parameters.push(descriptor_param(
            &format!("{planet}_body_radius"),
            "meter",
            0.01,
            1.0,
            num(&format!("{planet}_body_radius")),
        ));
    }
    OrreryDescriptor {
        version: ORRERY_DESCRIPTOR_VERSION,
        recipe: ORRERY_ID.to_string(),
        root: ORRERY_ID.to_string(),
        subject: "sol".to_string(),
        film_subject: "probe".to_string(),
        shot: "uno".to_string(),
        pivot_anchor: "sun".to_string(),
        pivot: defaults.pivot(),
        anchors: vec!["sun".to_string(), "base".to_string()],
        materials: vec![
            "default".to_string(),
            "steel".to_string(),
            "painted-metal".to_string(),
        ],
        cameras: vec![ORBIT_RISE_CAMERA.to_string()],
        goals: vec!["show-transit".to_string(), "clear-subject".to_string()],
        frames: defaults.frames,
        fps: defaults.fps,
        freeze: defaults.freeze,
        camera_orbit_rise: OrbitRiseCamera {
            azimuth_start: -0.95,
            azimuth_span: 1.98,
            radius_base: 5.75,
            radius_dip: 0.58,
            eye_height_start: 2.87,
            eye_height_drop: 0.98,
            target_height_start: 1.48,
            target_rise: 0.12,
            fov_deg: 35.0,
        },
        ground_limit_m: 8.0,
        max_camera_keys: crate::modules::MAX_CAMERA_PATH_KEYS,
        max_trajectory_keys: 256,
        parameters,
    }
}

// ---------------------------------------------------------------------
// Procedural bindings (SAI-071): the planet child recipe and the
// orrery parent composing it once per planet.
// ---------------------------------------------------------------------

fn lit(value: f32) -> LengthExpr {
    LengthExpr::Literal(Meter(value))
}

fn pref(name: &str) -> LengthExpr {
    LengthExpr::Param(name.to_string())
}

fn lparam(name: &str, min: f32, max: f32, default: f32) -> ParamDef {
    ParamDef {
        name: name.to_string(),
        kind: ParamKind::Length {
            min: Meter(min),
            max: Meter(max),
        },
        default: Some(ParamValue::Length(Meter(default))),
    }
}

fn place(offset: [LengthExpr; 3]) -> PlacementSpec {
    PlacementSpec {
        offset,
        pivot: None,
        rotation: None,
        scale: None,
    }
}

/// The planet child recipe: one sphere body whose radius is a
/// typed length parameter, with its `pivot` anchor at the body
/// centre (the point its orbit is measured from, at child
/// origin). Composed by [`orrery_recipe`] once per planet.
pub fn planet_recipe() -> RecipeDef {
    RecipeDef {
        version: 1,
        description: "Orrery planet: one sphere body about its pivot".to_string(),
        provenance: "SAI-150 orrery preset (Orbe v2.1, doc-006 reference)".to_string(),
        actor: None,
        parameters: vec![lparam("body_radius", 0.01, 1.0, 0.1)],
        parts: vec![RecipeOp::Shape {
            part: "body".to_string(),
            template: ShapeTemplate::Sphere {
                radius: pref("body_radius"),
                segments: CountExpr::Literal(16),
                rings: CountExpr::Literal(12),
            },
            placement: PlacementSpec::default(),
        }],
        anchors: vec![AnchorDef {
            name: "pivot".to_string(),
            at: [lit(0.0), lit(0.0), lit(0.0)],
            part: Some("body".to_string()),
        }],
    }
}

/// The orrery recipe: base slab, sun at the pivot, and the
/// planet child composed under the namespaces in
/// [`PLANET_NAMES`]. Per-planet initial centres are typed
/// offset parameters (the SAI-074 layout pattern: the recipe
/// language has no trigonometry, so the helper computes the
/// offsets from the orbit parameters and declares them).
/// The orbit parameters themselves live in the descriptor and
/// [`OrreryParams`]; the expansion below derives trajectories
/// from them. The `style` choice is declared here too: it is
/// resolved into the fingerprint and reported by the plan,
/// and recorded on the expanded instances when it is not the
/// default material.
pub fn orrery_recipe() -> RecipeDef {
    let defaults = OrreryParams::defaults();
    let mut parameters = vec![
        ParamDef {
            name: "style".to_string(),
            kind: ParamKind::Choice {
                options: vec![
                    "default".to_string(),
                    "steel".to_string(),
                    "painted-metal".to_string(),
                ],
            },
            default: Some(ParamValue::Choice("default".to_string())),
        },
        lparam("sun_radius", 0.05, 2.0, defaults.sun_radius.0),
        lparam("sun_height", 0.1, 10.0, defaults.sun_height.0),
        lparam("base_size_0", 0.05, 8.0, defaults.base_size[0].0),
        lparam("base_size_1", 0.05, 8.0, defaults.base_size[1].0),
        lparam("base_size_2", 0.05, 8.0, defaults.base_size[2].0),
        lparam("base_centre_y", 0.01, 4.0, defaults.base_size[1].0 / 2.0),
    ];
    for (index, planet_name) in PLANET_NAMES.iter().enumerate() {
        let planet = &defaults.planets[index];
        parameters.push(lparam(
            &format!("{planet_name}_body_radius"),
            0.01,
            1.0,
            planet.body_radius.0,
        ));
        let centre = planet.centre_at(f64::from(defaults.sun_height.0), f64::from(defaults.fps), 0);
        for (axis, component) in ["x", "y", "z"].iter().zip(centre) {
            parameters.push(lparam(
                &format!("{planet_name}_offset_{axis}"),
                -10.0,
                10.0,
                component,
            ));
        }
    }
    let mut parts = vec![
        RecipeOp::Shape {
            part: "base".to_string(),
            template: ShapeTemplate::Box {
                size: [
                    pref("base_size_0"),
                    pref("base_size_1"),
                    pref("base_size_2"),
                ],
            },
            placement: place([lit(0.0), pref("base_centre_y"), lit(0.0)]),
        },
        RecipeOp::Shape {
            part: "sun".to_string(),
            template: ShapeTemplate::Sphere {
                radius: pref("sun_radius"),
                segments: CountExpr::Literal(24),
                rings: CountExpr::Literal(16),
            },
            placement: place([lit(0.0), pref("sun_height"), lit(0.0)]),
        },
    ];
    for planet_name in PLANET_NAMES {
        let mut forwarded = std::collections::BTreeMap::new();
        forwarded.insert(
            "body_radius".to_string(),
            ParamAssignment::Param(format!("{planet_name}_body_radius")),
        );
        parts.push(RecipeOp::Compose {
            as_name: planet_name.to_string(),
            recipe: RecipeRef::new(PLANET_ID),
            parameters: forwarded,
            placement: place([
                pref(&format!("{planet_name}_offset_x")),
                pref(&format!("{planet_name}_offset_y")),
                pref(&format!("{planet_name}_offset_z")),
            ]),
            seed: None,
        });
    }
    RecipeDef {
        version: 1,
        description: "Seeded mechanical orrery: base, sun and three orbiting planet bodies"
            .to_string(),
        provenance: "SAI-150 orrery preset (Orbe v2.1, doc-006 reference)".to_string(),
        actor: None,
        parameters,
        parts,
        anchors: vec![
            AnchorDef {
                name: "sun".to_string(),
                at: [lit(0.0), pref("sun_height"), lit(0.0)],
                part: Some("sun".to_string()),
            },
            AnchorDef {
                name: "base".to_string(),
                at: [lit(0.0), lit(0.0), lit(0.0)],
                part: Some("base".to_string()),
            },
        ],
    }
}

/// The orrery recipe catalog: the planet child and the orrery
/// parent, registered once each. Registration validates both
/// definitions; a duplicate id is rejected, never overridden.
pub fn orrery_catalog() -> Result<RecipeCatalog, ProceduralError> {
    let mut catalog = RecipeCatalog::new();
    catalog.register(PLANET_ID, planet_recipe())?;
    catalog.register(ORRERY_ID, orrery_recipe())?;
    Ok(catalog)
}

/// The invocation of [`orrery_recipe`] for an effective
/// parameter set: every declared recipe parameter is supplied
/// (derived offsets included), so resolution never depends on
/// a default the caller did not see.
pub fn orrery_invocation(params: &OrreryParams, seed: u64) -> Invocation {
    let mut parameters = ParameterValues::new();
    parameters.insert(
        "style".to_string(),
        ParamValue::Choice(params.style.clone()),
    );
    parameters.insert(
        "sun_radius".to_string(),
        ParamValue::Length(params.sun_radius),
    );
    parameters.insert(
        "sun_height".to_string(),
        ParamValue::Length(params.sun_height),
    );
    for (i, side) in params.base_size.iter().enumerate() {
        parameters.insert(format!("base_size_{i}"), ParamValue::Length(*side));
    }
    parameters.insert(
        "base_centre_y".to_string(),
        ParamValue::Length(Meter(params.base_size[1].0 / 2.0)),
    );
    for (index, planet) in params.planets.iter().enumerate() {
        let name = PLANET_NAMES[index];
        parameters.insert(
            format!("{name}_body_radius"),
            ParamValue::Length(planet.body_radius),
        );
        let centre = planet.centre_at(f64::from(params.sun_height.0), f64::from(params.fps), 0);
        for (axis, component) in ["x", "y", "z"].iter().zip(centre) {
            parameters.insert(
                format!("{name}_offset_{axis}"),
                ParamValue::Length(Meter(component)),
            );
        }
    }
    Invocation { parameters, seed }
}

/// The expanded, editable orrery plan (SAI-150 AC1/AC5/AC6):
/// the compact identity (version, root, seed, freeze, camera,
/// goals), the resolved parameters with provenance, the
/// procedural asset fingerprint of the same invocation, and
/// the native document the shot data compiles to.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrreryPlan {
    /// Descriptor version the plan was expanded from.
    pub version: u32,
    /// Recipe identity (`orrery`).
    pub recipe: String,
    /// The one explicit root (`orrery`).
    pub root: String,
    /// Semantic subject of the scene (`sol`).
    pub subject: String,
    /// Exact invocation seed.
    pub seed: u64,
    /// Effective style/material term.
    pub style: String,
    /// Explicit pivot anchor the planets orbit (`sun`).
    pub anchor: String,
    /// Shot camera term (`orbit-rise`).
    pub camera: String,
    /// Declared goals, in descriptor order.
    pub goals: Vec<String>,
    /// Freeze segment of the shot (local frames).
    pub freeze: FreezeSegment,
    /// Shot length in frames.
    pub frames: u32,
    /// Frames per second.
    pub fps: u32,
    /// Effective parameters with provenance, descriptor order.
    pub resolved_parameters: Vec<ResolvedParam>,
    /// SAI-071 fingerprint of the procedural binding resolved
    /// from the same invocation.
    pub asset_fingerprint: String,
    /// The editable native document (existing rehearsal format).
    pub document: Rehearsal,
}

fn scene_error(error: crate::modules::SceneError) -> ProceduralError {
    ProceduralError {
        code: error.code,
        message: error.message,
        path: error.path,
    }
}

impl ResolvedOrrery {
    /// Expands the effective parameters at `seed` into the
    /// editable native shot (AC1): the procedural binding is
    /// resolved for its fingerprint, then the supported
    /// document is built — assembly instances with per-planet
    /// trajectory keys over the distinct world samples, the
    /// one-shot film with its zero-rate freeze segment, and
    /// the orbit-rise camera path over every output frame.
    /// Counts were capped in [`OrreryParams::validate`], before
    /// any of these arrays existed (AC4). The built document
    /// is validated by the existing rehearsal validator before
    /// it is returned.
    pub fn expand(&self, seed: u64) -> Result<OrreryPlan, ProceduralError> {
        let params = &self.params;
        params.validate()?;
        let descriptor = orrery_descriptor();
        let catalog = orrery_catalog()?;
        let invocation = orrery_invocation(params, seed);
        let asset: ResolvedAsset = resolve_with_context(
            catalog.recipes(),
            ORRERY_ID,
            &invocation,
            &Budget::default(),
            &OperationContext::unlimited(),
        )?;

        let pivot_y = f64::from(params.sun_height.0);
        let fps = f64::from(params.fps);
        let material = (params.style != "default").then(|| params.style.clone());

        let mut instances = vec![
            Instance {
                id: "base".to_string(),
                form: Form::Box,
                size: Some([
                    params.base_size[0].0,
                    params.base_size[1].0,
                    params.base_size[2].0,
                ]),
                radius: None,
                position: [0.0, params.base_size[1].0 / 2.0, 0.0],
                parent: None,
                trajectory: None,
                transform: None,
                actor: None,
                part: None,
                representation: material.clone(),
            },
            Instance {
                id: "sol".to_string(),
                form: Form::Sphere,
                size: None,
                radius: Some(params.sun_radius.0),
                position: params.pivot(),
                parent: None,
                trajectory: None,
                transform: None,
                actor: None,
                part: None,
                representation: material.clone(),
            },
        ];
        let worlds = params.distinct_worlds();
        for (index, planet) in params.planets.iter().enumerate() {
            let keys: Vec<Key> = (0..worlds)
                .map(|w| Key {
                    frame: w,
                    position: planet.centre_at(pivot_y, fps, w),
                    interpolation: crate::modules::Interp::Linear,
                })
                .collect();
            instances.push(Instance {
                id: PLANET_NAMES[index].to_string(),
                form: Form::Sphere,
                size: None,
                radius: Some(planet.body_radius.0),
                position: planet.centre_at(pivot_y, fps, 0),
                parent: None,
                trajectory: Some(Trajectory { keys }),
                transform: None,
                actor: None,
                part: None,
                representation: material.clone(),
            });
        }

        let cam = descriptor.camera_orbit_rise;
        let round7 = |v: f64| ((v * 1.0e7).round() / 1.0e7) as f32;
        let frames = params.frames;
        let mut keys = Vec::with_capacity(frames as usize);
        for i in 0..frames {
            let u = f64::from(i) / f64::from(frames - 1);
            let smooth = u * u * (3.0 - 2.0 * u);
            let azimuth = cam.azimuth_start + cam.azimuth_span * smooth;
            let radius = cam.radius_base - cam.radius_dip * (std::f64::consts::PI * u).sin();
            keys.push(CameraPathKey {
                u: i as f32 / (frames - 1) as f32,
                eye: [
                    round7(radius * azimuth.sin()),
                    round7(cam.eye_height_start - cam.eye_height_drop * u),
                    round7(radius * azimuth.cos()),
                ],
                target: [
                    0.0,
                    round7(cam.target_height_start + cam.target_rise * u),
                    0.0,
                ],
            });
        }
        let first = &keys[0];
        let shot_camera = ShotCamera {
            id: descriptor.shot.clone(),
            note: Some(
                "Orbe reference (doc-006): orbit-rise camera over the declared freeze; \
                 the world holds while the camera keeps moving."
                    .to_string(),
            ),
            camera: Camera {
                eye: first.eye,
                eye_end: None,
                target: first.target,
                target_actor: None,
                fov_deg: cam.fov_deg,
                up: None,
                mode: CameraMode::Path,
            },
            path: Some(CameraPath {
                sampling: crate::modules::CameraPathSampling::Linear,
                keys,
            }),
            orbit: None,
        };

        let freeze = params.freeze;
        let film = Film {
            version: 1,
            film: FilmId(descriptor.recipe.clone()),
            fps: params.fps as u16,
            frame_rate: None,
            shots: vec![Shot {
                id: ShotId(descriptor.shot.clone()),
                start: 0,
                end: frames,
                world_origin: 0,
                camera_end_cm: 0,
                subjects: Vec::new(),
                time_mapping: Some(ShotTimeMapping {
                    interpolation: Interpolation::Hold,
                    segments: vec![
                        TimeSegment {
                            local_start: 0,
                            local_end: freeze.from,
                            rate: TimeRate::IDENTITY,
                            world_at_start: 0,
                        },
                        TimeSegment {
                            local_start: freeze.from,
                            local_end: freeze.until,
                            rate: TimeRate::ZERO,
                            world_at_start: i64::from(freeze.from),
                        },
                        TimeSegment {
                            local_start: freeze.until,
                            local_end: frames,
                            rate: TimeRate::IDENTITY,
                            world_at_start: i64::from(freeze.from),
                        },
                    ],
                }),
            }],
            subject: crate::film::ActorId(descriptor.film_subject.clone()),
            rules: None,
            events: Vec::new(),
            continuity: None,
        };

        let document = Rehearsal {
            version: 1,
            name: ORRERY_ID.to_string(),
            scene: Assembly {
                version: 1,
                name: ORRERY_ID.to_string(),
                road: Road {
                    x_limits: [-descriptor.ground_limit_m, descriptor.ground_limit_m],
                    z_limits: [-descriptor.ground_limit_m, descriptor.ground_limit_m],
                },
                camera: Camera {
                    eye: first_eye(&shot_camera),
                    eye_end: None,
                    target: first_target(&shot_camera),
                    target_actor: None,
                    fov_deg: cam.fov_deg,
                    up: None,
                    mode: CameraMode::Fixed,
                },
                subject: descriptor.subject.clone(),
                instances,
                rig: None,
                clip: None,
                motion_track: None,
            },
            film,
            cameras: vec![shot_camera],
            samples: vec![0, 19, freeze.from, 42, freeze.until, frames - 1],
        };
        document.validate().map_err(scene_error)?;

        Ok(OrreryPlan {
            version: descriptor.version,
            recipe: descriptor.recipe.clone(),
            root: descriptor.root.clone(),
            subject: descriptor.subject.clone(),
            seed,
            style: params.style.clone(),
            anchor: descriptor.pivot_anchor.clone(),
            camera: ORBIT_RISE_CAMERA.to_string(),
            goals: descriptor.goals.clone(),
            freeze,
            frames,
            fps: params.fps,
            resolved_parameters: self.resolved_parameters(),
            asset_fingerprint: asset.fingerprint.as_str().to_string(),
            document,
        })
    }
}

fn first_eye(shot_camera: &ShotCamera) -> [f32; 3] {
    shot_camera.camera.eye
}

fn first_target(shot_camera: &ShotCamera) -> [f32; 3] {
    shot_camera.camera.target
}
