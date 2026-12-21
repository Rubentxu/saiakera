//! Typed cinematic composition (SAI-060): the pure domain core the
//! `cinematic` CLI delegates to.
//!
//! The legacy v1 surface had one shared definition shape
//! (`Character`) behind both the `characters` and `props` catalogs
//! and one shared placement shape (`Actor`, with a `prop` alias)
//! behind both placement lists, private types, untyped
//! trajectories and no schema. This module separates the concepts
//! the task names — Character, Actor, Prop, Vehicle, Environment,
//! CameraRig, Action and visual intent — as distinct types with
//! typed references, while the JSON v1 wire contract stays
//! readable byte-for-byte: published keys keep their v1 spellings
//! (SAI-045 rename/alias pattern), legacy maps stay maps and the
//! eight academy compositions compile to the same rehearsals.
//!
//! Mapping (old -> new):
//!
//! - `Project` -> [`Catalog`] (alias kept): `characters`, `props`
//!   and `cameras` keep their keys; `vehicles`, `environments`
//!   and `actions` are new optional catalogs.
//! - `Character` (definitions) -> [`CharacterDef`], [`PropDef`]
//!   and [`VehicleDef`]: same `{size, description}` wire shape,
//!   three distinct types.
//! - `Camera` values in `cameras` -> [`CameraRigDef`]: a distinct
//!   reusable-rig concept with the identical wire shape.
//! - `Actor` placements -> [`ActorPlacement`] (`character`),
//!   [`PropPlacement`] (`prop`) and [`VehiclePlacement`]
//!   (`vehicle`); trajectories are the typed
//!   [`crate::modules::Trajectory`] instead of opaque JSON.
//! - `camera_refs` -> shot-to-[`CameraRigRef`] assignments, same
//!   wire map.
//!
//! [`compose_with_context`] is pure: it takes typed documents and
//! an [`OperationContext`] (SAI-048, reused as-is) and returns the
//! rehearsal JSON value, validated by the existing engine
//! (`modules::rehearsal::Rehearsal::validate` stays the authority
//! for rehearsal semantics). The plain [`compose`] delegates with
//! an unlimited context, like the other library entry points.
//! Declaration order is preserved: pre-existing instances first,
//! then actors, props and vehicles in declared order. Camera
//! assignments write independent shot entries, so their map order
//! cannot change the result.
use crate::modules::{Camera, CameraMode, Road, Trajectory};
use crate::operation::{OperationContext, OperationError};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Schema identifier of the catalog document.
pub const CATALOG_SCHEMA: &str = "saiakera.cinematic-catalog.v1";
/// Schema identifier of the composition document.
pub const COMPOSITION_SCHEMA: &str = "saiakera.cinematic-composition.v1";
/// Byte cap of one composition or catalog document, legacy value.
pub const MAX_DOCUMENT_BYTES: u64 = 1024 * 1024;
/// Cap of placements (actors + props + vehicles) in one composition.
pub const MAX_PLACEMENTS: usize = 4096;
/// Cap of catalog entries per kind.
pub const MAX_CATALOG_ENTRIES_PER_KIND: usize = 4096;
/// Cap of keys per trajectory, mirroring the engine (`modules`).
pub const MAX_TRAJECTORY_KEYS: usize = 256;
/// Cap of one description or intent text, in bytes.
pub const MAX_TEXT_BYTES: usize = 4096;
/// Cap of an identifier's length, mirroring `modules::valid_id`.
pub const MAX_ID_LEN: usize = 48;

/// Stable code: a JSON object repeats a key (rejected before typing).
pub const DUPLICATE_KEY: &str = "duplicate_key";
/// Stable code: an identifier is repeated in its namespace.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// Stable code: a typed reference names nothing declared.
pub const UNKNOWN_REFERENCE: &str = "unknown_reference";
/// Stable code: two declarations claim the same property at once.
pub const AMBIGUOUS_OVERRIDE: &str = "ambiguous_override";
/// Stable code: a size, position, trajectory or camera is not valid.
pub const INVALID_GEOMETRY: &str = "invalid_geometry";
/// Stable code: the catalog document does not meet the contract.
pub const INVALID_CATALOG: &str = "invalid_catalog";
/// Stable code: the composition document does not meet the contract.
pub const INVALID_COMPOSITION: &str = "invalid_composition";
/// Stable code: the document version is not the supported one.
pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
/// Stable code: a reference would escape the catalog folder.
pub const PATH_OUT_OF_SCOPE: &str = "path_out_of_scope";
/// Stable code: the input exceeds [`MAX_DOCUMENT_BYTES`].
pub const INPUT_TOO_LARGE: &str = "input_too_large";
/// Stable code: the compiled document exceeds [`MAX_DOCUMENT_BYTES`].
pub const OUTPUT_TOO_LARGE: &str = "output_too_large";
/// Stable code: a file could not be read.
pub const IO_ERROR: &str = "io_error";

/// Rejection of a composition or catalog, with stable code and the
/// same serialized shape as the other module errors:
/// `{"error": {"code", "message"}}`.
#[derive(Debug, Clone)]
pub struct CompositionError {
    /// Stable code (one of this module's constants, or an
    /// `crate::operation` code propagated unchanged).
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
}

impl CompositionError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for CompositionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl Error for CompositionError {}

impl Serialize for CompositionError {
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

impl From<OperationError> for CompositionError {
    fn from(error: OperationError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<std::io::Error> for CompositionError {
    fn from(error: std::io::Error) -> Self {
        Self::new(IO_ERROR, error.to_string())
    }
}

/// Typed references to catalog definitions and placement ids.
///
/// Each wrapper is transparent in serde and in the JSON schema
/// (it remains the same string), so v1 documents read and write
/// unchanged; wrapping distinguishes the concept, and shape
/// validation stays in [`Catalog::validate`] /
/// [`compose_with_context`], mirroring `film`'s identifier types.
macro_rules! reference_newtype {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                String::json_schema(generator)
            }
        }

        impl $name {
            /// Builds the reference from any text.
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            /// The referenced identifier's text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
            /// The referenced identifier's text, consuming the wrapper.
            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_string())
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

reference_newtype!(
    CharacterRef,
    "Reference to a [`CharacterDef`] entry of the catalog."
);
reference_newtype!(PropRef, "Reference to a [`PropDef`] entry of the catalog.");
reference_newtype!(
    VehicleRef,
    "Reference to a [`VehicleDef`] entry of the catalog."
);
reference_newtype!(
    EnvironmentRef,
    "Reference to an [`EnvironmentDef`] entry of the catalog."
);
reference_newtype!(
    CameraRigRef,
    "Reference to a [`CameraRigDef`] entry of the catalog."
);
reference_newtype!(
    ActionRef,
    "Reference to an [`ActionDef`] entry of the catalog."
);
reference_newtype!(
    RecipeRef,
    "Reference to a procedural [`RecipeDef`](crate::procedural::RecipeDef) entry of the catalog (SAI-071)."
);
reference_newtype!(
    PlacementId,
    "Identifier of one placement; it becomes the scene instance id."
);

/// Shape of a catalog or placement identifier, mirroring
/// `modules::valid_id`: bounded ASCII alphanumerics, `-` and `_`.
/// Rejecting every other shape (separators, dots, empty) is also
/// what keeps a folder-catalog reference inside its folder.
pub fn valid_catalog_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn finite_positive(values: &[f64; 3]) -> bool {
    values.iter().all(|v| v.is_finite() && *v > 0.0)
}

fn finite(values: &[f64; 3]) -> bool {
    values.iter().all(|v| v.is_finite())
}

fn check_text(kind: &str, id: &str, text: &str) -> Result<(), CompositionError> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(CompositionError::new(
            INVALID_GEOMETRY,
            format!("the {kind} {id} description exceeds {MAX_TEXT_BYTES} bytes"),
        ));
    }
    Ok(())
}

fn check_sized(
    kind: &str,
    id: &str,
    size: [f64; 3],
    description: &str,
) -> Result<(), CompositionError> {
    if !finite_positive(&size) {
        return Err(CompositionError::new(
            INVALID_GEOMETRY,
            format!("invalid {kind} geometry for {id}: size must be finite and positive"),
        ));
    }
    check_text(kind, id, description)
}

/// Definition of a reusable character: identity plus box size.
/// Identity is the catalog key; size is what placements inherit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CharacterDef {
    /// Box sides in meters, in [x, y, z]; all finite and positive.
    pub size: [f64; 3],
    /// Human-readable identity of the character.
    pub description: String,
}

impl CharacterDef {
    /// Validates size and description under catalog entry `id`.
    pub fn validate(&self, id: &str) -> Result<(), CompositionError> {
        check_sized("character", id, self.size, &self.description)
    }
}

/// Definition of a reusable prop: identity plus box size. Same
/// wire shape as [`CharacterDef`], deliberately a distinct type so
/// an actor placement can never resolve against the prop catalog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PropDef {
    /// Box sides in meters, in [x, y, z]; all finite and positive.
    pub size: [f64; 3],
    /// Human-readable identity of the prop.
    pub description: String,
}

impl PropDef {
    /// Validates size and description under catalog entry `id`.
    pub fn validate(&self, id: &str) -> Result<(), CompositionError> {
        check_sized("prop", id, self.size, &self.description)
    }
}

/// Definition of a reusable vehicle: identity plus box size.
/// A vehicle placement is a rigid body on one trajectory, like any
/// other placement; the distinct type keeps vehicle references
/// from silently resolving as characters or props.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VehicleDef {
    /// Box sides in meters, in [x, y, z]; all finite and positive.
    pub size: [f64; 3],
    /// Human-readable identity of the vehicle.
    pub description: String,
}

impl VehicleDef {
    /// Validates size and description under catalog entry `id`.
    pub fn validate(&self, id: &str) -> Result<(), CompositionError> {
        check_sized("vehicle", id, self.size, &self.description)
    }
}

/// Definition of a reusable environment: the joined road bounds.
/// A composition may reference one environment; its road must then
/// agree with the rehearsal scene's road (see
/// [`compose_with_context`]), so the reference validates the
/// declared world without rewriting it.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentDef {
    /// Road bounds in meters, same shape as `scene.road`.
    pub road: Road,
    /// Human-readable identity of the environment.
    #[serde(default)]
    pub description: String,
}

impl EnvironmentDef {
    /// Validates road bounds and description under entry `id`.
    pub fn validate(&self, id: &str) -> Result<(), CompositionError> {
        let [x0, x1] = self.road.x_limits;
        let [z0, z1] = self.road.z_limits;
        if !(x0.is_finite() && x1.is_finite() && x0 < x1) {
            return Err(CompositionError::new(
                INVALID_GEOMETRY,
                format!("invalid environment geometry for {id}: x_limits must increase"),
            ));
        }
        if !(z0.is_finite() && z1.is_finite() && z0 < z1) {
            return Err(CompositionError::new(
                INVALID_GEOMETRY,
                format!("invalid environment geometry for {id}: z_limits must increase"),
            ));
        }
        check_text("environment", id, &self.description)
    }
}

/// A reusable camera rig: a named [`Camera`] definition. The wire
/// shape is exactly the camera's (transparent), so legacy
/// `cameras` entries read unchanged; the distinct type carries
/// rig validation and keeps shot assignments typed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CameraRigDef(pub Camera);

impl JsonSchema for CameraRigDef {
    fn inline_schema() -> bool {
        true
    }
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("CameraRigDef")
    }
    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Camera::json_schema(generator)
    }
}

impl CameraRigDef {
    /// The rig's camera definition.
    pub fn camera(&self) -> &Camera {
        &self.0
    }
    /// The rig's camera definition, consuming the wrapper.
    pub fn into_camera(self) -> Camera {
        self.0
    }
    /// Validates the rig under catalog entry `id`, mirroring the
    /// engine's camera checks (finite ends, field of view in
    /// 1..=120 degrees, mode coherence).
    pub fn validate(&self, id: &str) -> Result<(), CompositionError> {
        let cam = &self.0;
        let bad = |detail: &str| {
            CompositionError::new(
                INVALID_GEOMETRY,
                format!("invalid camera geometry for {id}: {detail}"),
            )
        };
        if !cam
            .eye
            .iter()
            .chain(cam.target.iter())
            .all(|v| v.is_finite())
        {
            return Err(bad("eye and target must be finite"));
        }
        if cam
            .eye_end
            .is_some_and(|end| !end.iter().all(|v| v.is_finite()))
        {
            return Err(bad("eye_end must be finite"));
        }
        if cam.up.is_some_and(|up| !up.iter().all(|v| v.is_finite())) {
            return Err(bad("up must be finite"));
        }
        if !(1.0..=120.0).contains(&cam.fov_deg) {
            return Err(bad("fov_deg must be within 1..=120"));
        }
        match cam.mode {
            CameraMode::Fixed => {
                if cam.eye_end.is_some() {
                    return Err(bad("a fixed rig declares no eye_end"));
                }
            }
            CameraMode::Travelling => {
                if cam.eye_end.is_none() {
                    return Err(bad("a travelling rig needs eye_end"));
                }
            }
            CameraMode::Tracking => {
                if cam.eye_end.is_none() {
                    return Err(bad("a tracking rig needs eye_end"));
                }
                if cam.target_actor.is_none() {
                    return Err(bad("a tracking rig needs target_actor"));
                }
            }
            CameraMode::Orbital => {
                if cam.eye_end.is_none() {
                    return Err(bad("an orbital rig needs eye_end"));
                }
            }
            CameraMode::Path => {
                return Err(bad(
                    "a path mode is declared on the rehearsal shot camera, not on a rig",
                ));
            }
        }
        if let Some(actor) = &cam.target_actor
            && !valid_catalog_id(actor)
        {
            return Err(bad("target_actor is not a valid identifier"));
        }
        Ok(())
    }
}

/// Early trajectory validation with composition errors. The
/// engine re-validates the compiled rehearsal and stays the
/// authority; this catches the same contradictions at the
/// placement that declares them (empty, over the key cap,
/// non-finite positions, contradictory same-frame keys).
fn validate_trajectory(trajectory: &Trajectory, owner: &str) -> Result<(), CompositionError> {
    if trajectory.keys.is_empty() {
        return Err(CompositionError::new(
            INVALID_GEOMETRY,
            format!("{owner} declares no trajectory keys"),
        ));
    }
    if trajectory.keys.len() > MAX_TRAJECTORY_KEYS {
        return Err(CompositionError::new(
            INVALID_GEOMETRY,
            format!(
                "{owner} declares {} trajectory keys; the maximum is {MAX_TRAJECTORY_KEYS}",
                trajectory.keys.len()
            ),
        ));
    }
    let mut seen: BTreeMap<u32, ([f32; 3], crate::modules::Interp)> = BTreeMap::new();
    for key in &trajectory.keys {
        if !key.position.iter().all(|v| v.is_finite()) {
            return Err(CompositionError::new(
                INVALID_GEOMETRY,
                format!("{owner} has a non-finite trajectory position"),
            ));
        }
        if let Some((position, interpolation)) = seen.get(&key.frame)
            && (*position != key.position || *interpolation != key.interpolation)
        {
            return Err(CompositionError::new(
                INVALID_GEOMETRY,
                format!(
                    "{owner} has contradictory trajectory keys at frame {}",
                    key.frame
                ),
            ));
        }
        seen.insert(key.frame, (key.position, key.interpolation));
    }
    Ok(())
}

/// Definition of a reusable action: a named trajectory template.
/// A placement either declares its trajectory inline or references
/// an action — never both (that is an ambiguous override).
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionDef {
    /// Human-readable identity of the action.
    pub description: String,
    /// Trajectory template in world-clock frames and meters.
    pub trajectory: Trajectory,
}

impl ActionDef {
    /// Validates description and trajectory under entry `id`.
    pub fn validate(&self, id: &str) -> Result<(), CompositionError> {
        check_text("action", id, &self.description)?;
        validate_trajectory(&self.trajectory, &format!("action {id}"))
    }
}

/// The typed catalog: reusable definitions by kind, keyed by id.
/// Legacy v1 keys (`characters`, `props`, `cameras`) are preserved;
/// `vehicles`, `environments`, `actions` and `recipes` (SAI-071)
/// are optional additions that legacy documents simply omit. Empty
/// optional catalogs are omitted again on serialization, so a
/// legacy document round-trips with its original key set.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    /// Catalog document version; only version 1 is admitted.
    pub version: u32,
    /// Character definitions by id (legacy required key).
    pub characters: BTreeMap<String, CharacterDef>,
    /// Prop definitions by id (legacy optional key).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, PropDef>,
    /// Vehicle definitions by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vehicles: BTreeMap<String, VehicleDef>,
    /// Environment definitions by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environments: BTreeMap<String, EnvironmentDef>,
    /// Camera rig definitions by id (legacy `cameras` key).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cameras: BTreeMap<String, CameraRigDef>,
    /// Action (trajectory template) definitions by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub actions: BTreeMap<String, ActionDef>,
    /// Procedural recipe definitions by id (SAI-071). Recipes
    /// resolve to canonical geometry through
    /// [`crate::procedural`] rather than into rehearsal
    /// placements; the catalog validates and stores them like
    /// every other kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recipes: BTreeMap<String, crate::procedural::RecipeDef>,
}

/// Legacy name of [`Catalog`], kept for in-repo readers of the v1
/// document; new code should name the concept `Catalog`.
pub type Project = Catalog;

fn check_catalog_keys<'a>(
    kind: &str,
    ids: impl Iterator<Item = &'a String>,
) -> Result<(), CompositionError> {
    let mut count = 0usize;
    for id in ids {
        count += 1;
        if !valid_catalog_id(id) {
            return Err(CompositionError::new(
                INVALID_CATALOG,
                format!("invalid {kind} identifier: {id}"),
            ));
        }
    }
    if count > MAX_CATALOG_ENTRIES_PER_KIND {
        return Err(CompositionError::new(
            INVALID_CATALOG,
            format!(
                "the catalog declares {count} {kind} entries; the maximum is {MAX_CATALOG_ENTRIES_PER_KIND}"
            ),
        ));
    }
    Ok(())
}

impl Catalog {
    /// Total definitions across every kind (budget accounting).
    pub fn entry_count(&self) -> usize {
        self.characters.len()
            + self.props.len()
            + self.vehicles.len()
            + self.environments.len()
            + self.cameras.len()
            + self.actions.len()
            + self.recipes.len()
    }

    /// Validates version, identifier shapes and every definition.
    pub fn validate(&self) -> Result<(), CompositionError> {
        if self.version != 1 {
            return Err(CompositionError::new(
                UNSUPPORTED_VERSION,
                "unsupported project version",
            ));
        }
        check_catalog_keys("character", self.characters.keys())?;
        check_catalog_keys("prop", self.props.keys())?;
        check_catalog_keys("vehicle", self.vehicles.keys())?;
        check_catalog_keys("environment", self.environments.keys())?;
        check_catalog_keys("camera", self.cameras.keys())?;
        check_catalog_keys("action", self.actions.keys())?;
        check_catalog_keys("recipe", self.recipes.keys())?;
        for (id, def) in &self.characters {
            def.validate(id)?;
        }
        for (id, def) in &self.props {
            def.validate(id)?;
        }
        for (id, def) in &self.vehicles {
            def.validate(id)?;
        }
        for (id, def) in &self.environments {
            def.validate(id)?;
        }
        for (id, def) in &self.cameras {
            def.validate(id)?;
        }
        for (id, def) in &self.actions {
            def.validate(id)?;
        }
        for (id, def) in &self.recipes {
            def.validate(id).map_err(|error| {
                CompositionError::new(INVALID_CATALOG, format!("invalid recipe {id}: {error}"))
            })?;
        }
        Ok(())
    }
}

/// Placement of one character in the rehearsal scene: the actor
/// instance's identity is `id`; its character, position and
/// movement come from here and the catalog.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActorPlacement {
    /// Instance identifier in the compiled scene.
    pub id: PlacementId,
    /// Character definition this actor performs.
    pub character: CharacterRef,
    /// Static position in meters, in [x, y, z].
    pub position: [f64; 3],
    /// Inline rigid trajectory, when the placement declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajectory: Option<Trajectory>,
    /// Catalog action this placement performs, instead of an
    /// inline trajectory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionRef>,
}

/// Placement of one prop in the rehearsal scene.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PropPlacement {
    /// Instance identifier in the compiled scene.
    pub id: PlacementId,
    /// Prop definition this placement instantiates.
    pub prop: PropRef,
    /// Static position in meters, in [x, y, z].
    pub position: [f64; 3],
    /// Inline rigid trajectory, when the placement declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajectory: Option<Trajectory>,
    /// Catalog action this placement performs, instead of an
    /// inline trajectory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionRef>,
}

/// Placement of one vehicle in the rehearsal scene.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VehiclePlacement {
    /// Instance identifier in the compiled scene.
    pub id: PlacementId,
    /// Vehicle definition this placement instantiates.
    pub vehicle: VehicleRef,
    /// Static position in meters, in [x, y, z].
    pub position: [f64; 3],
    /// Inline rigid trajectory, when the placement declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajectory: Option<Trajectory>,
    /// Catalog action this placement performs, instead of an
    /// inline trajectory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionRef>,
}

/// Declared visual intent of a composition: authorial meaning, not
/// geometry. It is validated (non-empty text; a declared focus must
/// resolve to a compiled instance) and reported by the context
/// surface, but compilation never lets it alter the rehearsal —
/// the same discipline as a shot camera's script note.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisualIntent {
    /// What the composition means to show, in the author's words.
    pub description: String,
    /// Optional placement the intent focuses on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<PlacementId>,
}

/// One composition: a rehearsal skeleton plus typed placements
/// resolved against a [`Catalog`]. Legacy v1 keys (`rehearsal`,
/// `actors`, `props`, `camera_refs`) are preserved; `vehicles`,
/// `environment` and `visual_intent` are optional additions.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Composition {
    /// Rehearsal document the placements compile into.
    pub rehearsal: Value,
    /// Actor placements, in declaration order.
    pub actors: Vec<ActorPlacement>,
    /// Prop placements, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<PropPlacement>,
    /// Vehicle placements, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vehicles: Vec<VehiclePlacement>,
    /// Shot id -> camera rig assignments (legacy `camera_refs`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub camera_refs: BTreeMap<String, CameraRigRef>,
    /// Optional environment whose road must match the scene's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentRef>,
    /// Optional declared visual intent (descriptive, see type).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_intent: Option<VisualIntent>,
}

/// Reads one document file bounded at [`MAX_DOCUMENT_BYTES`]:
/// the excess is rejected before parsing, never truncated into a
/// silently different document.
pub fn read_document_bytes(path: &Path) -> Result<Vec<u8>, CompositionError> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(CompositionError::new(
            INPUT_TOO_LARGE,
            "document exceeds byte limit",
        ));
    }
    Ok(bytes)
}

/// Visitor for the duplicate-key pre-scan: `serde_json` would
/// otherwise collapse repeated object keys (last wins) before the
/// typed parse ever sees them, and a repeated key is exactly the
/// ambiguity this contract rejects.
struct DuplicateKeyCheck;

impl<'de> Deserialize<'de> for DuplicateKeyCheck {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::de::Deserializer<'de>,
    {
        struct VisitorImpl;

        impl<'de> serde::de::Visitor<'de> for VisitorImpl {
            type Value = ();

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E>(self, _value: bool) -> Result<(), E> {
                Ok(())
            }

            fn visit_i64<E>(self, _value: i64) -> Result<(), E> {
                Ok(())
            }

            fn visit_u64<E>(self, _value: u64) -> Result<(), E> {
                Ok(())
            }

            fn visit_f64<E>(self, _value: f64) -> Result<(), E> {
                Ok(())
            }

            fn visit_str<E>(self, _value: &str) -> Result<(), E> {
                Ok(())
            }

            fn visit_string<E>(self, _value: String) -> Result<(), E> {
                Ok(())
            }

            fn visit_unit<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_none<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_some<D>(self, deserializer: D) -> Result<(), D::Error>
            where
                D: serde::de::Deserializer<'de>,
            {
                DuplicateKeyCheck::deserialize(deserializer)?;
                Ok(())
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<(), A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                while seq.next_element::<DuplicateKeyCheck>()?.is_some() {}
                Ok(())
            }

            fn visit_map<A>(self, mut map: A) -> Result<(), A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut seen: BTreeSet<String> = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom(format!("duplicate key: {key}")));
                    }
                    map.next_value::<DuplicateKeyCheck>()?;
                }
                Ok(())
            }
        }

        deserializer.deserialize_any(VisitorImpl)?;
        Ok(DuplicateKeyCheck)
    }
}

fn reject_duplicate_keys(bytes: &[u8]) -> Result<(), CompositionError> {
    match serde_json::from_slice::<DuplicateKeyCheck>(bytes) {
        Ok(_) => Ok(()),
        Err(error) => {
            let message = error.to_string();
            if message.contains("duplicate key:") {
                Err(CompositionError::new(DUPLICATE_KEY, message))
            } else {
                Err(CompositionError::new(
                    INVALID_COMPOSITION,
                    format!("invalid JSON document: {message}"),
                ))
            }
        }
    }
}

/// Parses one bounded document into `T`: rejects the byte cap,
/// any repeated JSON object key at any depth, and then any shape
/// the typed contract refuses.
pub fn parse_document<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, CompositionError> {
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(CompositionError::new(
            INPUT_TOO_LARGE,
            "document exceeds byte limit",
        ));
    }
    reject_duplicate_keys(bytes)?;
    serde_json::from_slice(bytes).map_err(|error| {
        CompositionError::new(INVALID_COMPOSITION, format!("invalid document: {error}"))
    })
}

fn recode_catalog(error: CompositionError) -> CompositionError {
    if error.code == INVALID_COMPOSITION {
        CompositionError::new(INVALID_CATALOG, error.message)
    } else {
        error
    }
}

/// Loads and validates a catalog document from `path`, consulting
/// cancellation first. The shared operation budget is charged by
/// composition and folder loading, not by a single bounded file.
pub fn load_catalog(path: &Path, ctx: &OperationContext) -> Result<Catalog, CompositionError> {
    ctx.check()?;
    let bytes = read_document_bytes(path)?;
    let catalog: Catalog = parse_document(&bytes).map_err(recode_catalog)?;
    catalog.validate()?;
    Ok(catalog)
}

/// Loads a composition document from `path`, consulting
/// cancellation first. Placement semantics are validated by
/// [`compose_with_context`], not at load time.
pub fn load_composition(
    path: &Path,
    ctx: &OperationContext,
) -> Result<Composition, CompositionError> {
    ctx.check()?;
    let bytes = read_document_bytes(path)?;
    parse_document(&bytes)
}

fn unknown_reference(kind: &str, reference: &str) -> CompositionError {
    CompositionError::new(UNKNOWN_REFERENCE, format!("unknown {kind}: {reference}"))
}

/// The trajectory a placement actually performs: its inline one,
/// or its action template. Declaring both claims the same
/// property twice and is rejected as an ambiguous override.
fn effective_trajectory(
    inline: Option<&Trajectory>,
    action: Option<&ActionRef>,
    catalog: &Catalog,
    owner: &str,
) -> Result<Option<Trajectory>, CompositionError> {
    match (inline, action) {
        (Some(_), Some(reference)) => Err(CompositionError::new(
            AMBIGUOUS_OVERRIDE,
            format!("placement {owner} declares both an inline trajectory and action {reference}"),
        )),
        (Some(trajectory), None) => Ok(Some(trajectory.clone())),
        (None, Some(reference)) => {
            let def = catalog
                .actions
                .get(reference.as_str())
                .ok_or_else(|| unknown_reference("action", reference.as_str()))?;
            Ok(Some(def.trajectory.clone()))
        }
        (None, None) => Ok(None),
    }
}

/// Appends one compiled instance, in declaration order. The size
/// comes from the catalog definition; the identity, position and
/// movement from the placement.
fn push_instance(
    instances: &mut Vec<Value>,
    ids: &mut BTreeSet<String>,
    kind: &str,
    id: &PlacementId,
    size: [f64; 3],
    position: [f64; 3],
    trajectory: Option<Trajectory>,
) -> Result<(), CompositionError> {
    if !valid_catalog_id(id.as_str()) || !ids.insert(id.as_str().to_owned()) {
        return Err(CompositionError::new(
            DUPLICATE_ID,
            format!("invalid or duplicate {kind}: {id}"),
        ));
    }
    if !finite(&position) || !finite_positive(&size) {
        return Err(CompositionError::new(
            INVALID_GEOMETRY,
            format!("invalid {kind} geometry"),
        ));
    }
    let mut instance = serde_json::json!({
        "id": id.as_str(),
        "form": "box",
        "size": size,
        "position": position,
    });
    if let Some(trajectory) = &trajectory {
        validate_trajectory(trajectory, &format!("{kind} {id}"))?;
        instance["trajectory"] = serde_json::to_value(trajectory).map_err(|error| {
            CompositionError::new(
                INVALID_COMPOSITION,
                format!("invalid trajectory for {kind} {id}: {error}"),
            )
        })?;
    }
    instances.push(instance);
    Ok(())
}

/// Compiles `composition` against `catalog` into a rehearsal
/// document, honouring `ctx` at every placement and camera
/// assignment (one unit charged per catalog entry, placement,
/// camera assignment and trajectory key; cancellation consulted
/// at each boundary). Rejections, in the order they can fire:
/// cancelled or over-budget operation, invalid catalog, too many
/// placements, unreadable rehearsal skeleton, duplicate instance
/// ids, unknown or conflicting environment, then per placement in
/// declaration order — unknown reference, ambiguous trajectory,
/// invalid geometry, duplicate id — then unknown visual-intent
/// focus, then camera assignments (unknown rig or shot, ambiguous
/// override), and finally the engine's own rehearsal validation,
/// which stays the authority and whose stable codes propagate.
pub fn compose_with_context(
    catalog: &Catalog,
    composition: &Composition,
    ctx: &OperationContext,
) -> Result<Value, CompositionError> {
    ctx.check()?;
    catalog.validate()?;
    ctx.charge(catalog.entry_count() as u64)?;
    let placements =
        composition.actors.len() + composition.props.len() + composition.vehicles.len();
    if placements > MAX_PLACEMENTS {
        return Err(CompositionError::new(
            INVALID_COMPOSITION,
            format!(
                "the composition declares {placements} placements; the maximum is {MAX_PLACEMENTS}"
            ),
        ));
    }
    let mut rehearsal = composition.rehearsal.clone();
    if let Some(reference) = &composition.environment {
        let def = catalog
            .environments
            .get(reference.as_str())
            .ok_or_else(|| unknown_reference("environment", reference.as_str()))?;
        if let Some(road_value) = rehearsal.pointer("/scene/road") {
            let road: Road = serde_json::from_value(road_value.clone()).map_err(|error| {
                CompositionError::new(INVALID_COMPOSITION, format!("invalid scene road: {error}"))
            })?;
            if road.x_limits != def.road.x_limits || road.z_limits != def.road.z_limits {
                return Err(CompositionError::new(
                    AMBIGUOUS_OVERRIDE,
                    format!("environment {reference} conflicts with the scene road"),
                ));
            }
        }
    }
    let instances = rehearsal
        .pointer_mut("/scene/instances")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| CompositionError::new(INVALID_COMPOSITION, "missing scene instances"))?;
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for instance in instances.iter() {
        let id = instance
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| CompositionError::new(INVALID_COMPOSITION, "missing instance id"))?;
        if !ids.insert(id.to_owned()) {
            return Err(CompositionError::new(
                DUPLICATE_ID,
                format!("duplicate instance: {id}"),
            ));
        }
    }
    for placement in &composition.actors {
        ctx.check()?;
        ctx.charge(1)?;
        let def = catalog
            .characters
            .get(placement.character.as_str())
            .ok_or_else(|| unknown_reference("character", placement.character.as_str()))?;
        let trajectory = effective_trajectory(
            placement.trajectory.as_ref(),
            placement.action.as_ref(),
            catalog,
            placement.id.as_str(),
        )?;
        if let Some(trajectory) = &trajectory {
            ctx.charge(trajectory.keys.len() as u64)?;
        }
        push_instance(
            instances,
            &mut ids,
            "actor",
            &placement.id,
            def.size,
            placement.position,
            trajectory,
        )?;
    }
    for placement in &composition.props {
        ctx.check()?;
        ctx.charge(1)?;
        let def = catalog
            .props
            .get(placement.prop.as_str())
            .ok_or_else(|| unknown_reference("prop", placement.prop.as_str()))?;
        let trajectory = effective_trajectory(
            placement.trajectory.as_ref(),
            placement.action.as_ref(),
            catalog,
            placement.id.as_str(),
        )?;
        if let Some(trajectory) = &trajectory {
            ctx.charge(trajectory.keys.len() as u64)?;
        }
        push_instance(
            instances,
            &mut ids,
            "prop",
            &placement.id,
            def.size,
            placement.position,
            trajectory,
        )?;
    }
    for placement in &composition.vehicles {
        ctx.check()?;
        ctx.charge(1)?;
        let def = catalog
            .vehicles
            .get(placement.vehicle.as_str())
            .ok_or_else(|| unknown_reference("vehicle", placement.vehicle.as_str()))?;
        let trajectory = effective_trajectory(
            placement.trajectory.as_ref(),
            placement.action.as_ref(),
            catalog,
            placement.id.as_str(),
        )?;
        if let Some(trajectory) = &trajectory {
            ctx.charge(trajectory.keys.len() as u64)?;
        }
        push_instance(
            instances,
            &mut ids,
            "vehicle",
            &placement.id,
            def.size,
            placement.position,
            trajectory,
        )?;
    }
    if let Some(intent) = &composition.visual_intent {
        if intent.description.trim().is_empty() || intent.description.len() > MAX_TEXT_BYTES {
            return Err(CompositionError::new(
                INVALID_COMPOSITION,
                "visual intent description must be non-empty and bounded",
            ));
        }
        if let Some(focus) = &intent.focus
            && !ids.contains(focus.as_str())
        {
            return Err(unknown_reference("visual intent focus", focus.as_str()));
        }
    }
    if !composition.camera_refs.is_empty() {
        let cameras = rehearsal
            .get_mut("cameras")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| {
                CompositionError::new(INVALID_COMPOSITION, "missing rehearsal cameras")
            })?;
        for (shot, reference) in &composition.camera_refs {
            ctx.charge(1)?;
            let rig = catalog
                .cameras
                .get(reference.as_str())
                .ok_or_else(|| unknown_reference("camera", reference.as_str()))?;
            let entry = cameras
                .iter_mut()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(shot.as_str()))
                .ok_or_else(|| unknown_reference("camera shot", shot))?;
            if entry.get("camera").is_some() {
                return Err(CompositionError::new(
                    AMBIGUOUS_OVERRIDE,
                    format!("camera override is ambiguous: {shot}"),
                ));
            }
            entry["camera"] = serde_json::to_value(&rig.0).map_err(|error| {
                CompositionError::new(
                    INVALID_COMPOSITION,
                    format!("invalid camera rig {reference}: {error}"),
                )
            })?;
        }
    }
    // Existing engine remains the authority for rehearsal semantics.
    let typed: crate::modules::rehearsal::Rehearsal = serde_json::from_value(rehearsal.clone())
        .map_err(|error| {
            CompositionError::new(
                INVALID_COMPOSITION,
                format!("compiled rehearsal is not readable: {error}"),
            )
        })?;
    typed.validate().map_err(|error| {
        let message = match &error.path {
            Some(path) => format!("{} ({path})", error.message),
            None => error.message.clone(),
        };
        CompositionError {
            code: error.code,
            message,
        }
    })?;
    Ok(rehearsal)
}

/// Compiles with an unlimited operation context, like the other
/// plain library entry points; nothing can cancel or exhaust the
/// implicit budget, so callers needing bounds pass
/// [`compose_with_context`] instead.
pub fn compose(catalog: &Catalog, composition: &Composition) -> Result<Value, CompositionError> {
    compose_with_context(catalog, composition, &OperationContext::unlimited())
}

/// Pretty JSON bytes of a compiled document, bounded at
/// [`MAX_DOCUMENT_BYTES`] like the inputs.
pub fn compiled_bytes(value: &Value) -> Result<Vec<u8>, CompositionError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        CompositionError::new(
            INVALID_COMPOSITION,
            format!("compiled document is not writable: {error}"),
        )
    })?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(CompositionError::new(
            OUTPUT_TOO_LARGE,
            "compiled document exceeds byte limit",
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::rehearsal::Rehearsal;

    fn station_catalog() -> Catalog {
        parse_document(include_str!("../docs/examples/action-cinema/project.json").as_bytes())
            .unwrap()
    }

    fn station_composition() -> Composition {
        parse_document(
            include_str!(
                "../docs/examples/action-cinema/04-station-duel/solution.composition.json"
            )
            .as_bytes(),
        )
        .unwrap()
    }

    fn time_study_composition() -> Composition {
        parse_document(
            include_str!("../docs/examples/action-cinema/02-time-study/starter.composition.json")
                .as_bytes(),
        )
        .unwrap()
    }

    fn canonical(value: Value) -> Value {
        let typed: Rehearsal = serde_json::from_value(value).unwrap();
        typed.validate().unwrap();
        serde_json::to_value(typed).unwrap()
    }

    fn typed_ids(value: &Value) -> Vec<String> {
        let typed: Rehearsal = serde_json::from_value(value.clone()).unwrap();
        typed
            .scene
            .instances
            .iter()
            .map(|instance| instance.id.clone())
            .collect()
    }

    fn expect_error(catalog: &Catalog, composition: &Composition, code: &str) -> CompositionError {
        let error = compose(catalog, composition).unwrap_err();
        assert_eq!(error.code, code, "{error}");
        error
    }

    /// The eight academy compositions compile to their original
    /// rehearsals with identical typed semantics and identical
    /// instance declaration order (no sorting).
    #[test]
    fn academy_compositions_match_originals_in_exact_order() {
        let catalog = station_catalog();
        let cases = [
            (
                include_str!(
                    "../docs/examples/action-cinema/02-time-study/starter.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/02-time-study/starter.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/02-time-study/solution.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/02-time-study/solution.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/03-dojo-continuity/starter.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/03-dojo-continuity/starter.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/03-dojo-continuity/solution.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/03-dojo-continuity/solution.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/04-station-duel/starter.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/04-station-duel/starter.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/04-station-duel/solution.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/04-station-duel/solution.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/05-road-chase/starter.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/05-road-chase/starter.json"),
            ),
            (
                include_str!(
                    "../docs/examples/action-cinema/05-road-chase/solution.composition.json"
                ),
                include_str!("../docs/examples/action-cinema/05-road-chase/solution.json"),
            ),
        ];
        for (input, original) in cases {
            let composition: Composition = parse_document(input.as_bytes()).unwrap();
            let compiled = compose(&catalog, &composition).unwrap();
            let original: Value = serde_json::from_str(original).unwrap();
            assert_eq!(typed_ids(&compiled), typed_ids(&original));
            assert_eq!(canonical(compiled), canonical(original));
        }
    }

    #[test]
    fn legacy_keys_round_trip_and_schema_names_them() {
        let catalog_value = serde_json::to_value(station_catalog()).unwrap();
        for key in ["version", "characters", "props", "cameras"] {
            assert!(catalog_value.get(key).is_some(), "missing {key}");
        }
        for key in ["vehicles", "environments", "actions"] {
            assert!(catalog_value.get(key).is_none(), "unexpected {key}");
        }
        let composition_value = serde_json::to_value(station_composition()).unwrap();
        assert!(composition_value["actors"][0].get("character").is_some());
        assert!(composition_value["props"][0].get("prop").is_some());
        assert!(composition_value.get("camera_refs").is_some());
        assert!(composition_value.get("vehicles").is_none());
        assert!(composition_value.get("visual_intent").is_none());
        let catalog_schema = serde_json::to_value(schemars::schema_for!(Catalog))
            .unwrap()
            .to_string();
        for key in ["characters", "props", "cameras"] {
            assert!(catalog_schema.contains(key), "schema missing {key}");
        }
        let composition_schema = serde_json::to_value(schemars::schema_for!(Composition))
            .unwrap()
            .to_string();
        for key in ["rehearsal", "actors", "camera_refs"] {
            assert!(composition_schema.contains(key), "schema missing {key}");
        }
    }

    #[test]
    fn rejects_duplicate_json_keys_at_any_depth() {
        let error =
            parse_document::<Catalog>(br#"{"version":1,"version":1,"characters":{}}"#).unwrap_err();
        assert_eq!(error.code, DUPLICATE_KEY, "{error}");
        let error = parse_document::<Composition>(
            br#"{"rehearsal":{"scene":{"instances":[]}},"actors":[{"id":"a","id":"b","character":"x","position":[0,0,0]}]}"#,
        )
        .unwrap_err();
        assert_eq!(error.code, DUPLICATE_KEY, "{error}");
        assert!(error.message.contains("duplicate key: id"), "{error}");
    }

    #[test]
    fn rejects_duplicate_placement_ids() {
        let catalog = station_catalog();
        let mut composition = station_composition();
        composition.props[0].id = composition.actors[0].id.clone();
        let error = expect_error(&catalog, &composition, DUPLICATE_ID);
        assert!(error.message.contains("duplicate prop"), "{error}");
        let mut composition = station_composition();
        let duplicate = composition.actors[0].clone();
        composition.actors.push(duplicate);
        let error = expect_error(&catalog, &composition, DUPLICATE_ID);
        assert!(error.message.contains("duplicate actor"), "{error}");
        let mut composition = station_composition();
        composition.rehearsal["scene"]["instances"] =
            serde_json::json!([{"id": "guard"}, {"id": "guard"}]);
        let error = expect_error(&catalog, &composition, DUPLICATE_ID);
        assert!(
            error.message.contains("duplicate instance: guard"),
            "{error}"
        );
    }

    #[test]
    fn rejects_unknown_references_of_every_kind() {
        let catalog = station_catalog();
        let mut composition = station_composition();
        composition.actors[0].character = CharacterRef::new("missing");
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(error.message.contains("unknown character"), "{error}");

        let mut composition = station_composition();
        composition.props[0].prop = PropRef::new("missing");
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(error.message.contains("unknown prop"), "{error}");

        let mut composition = station_composition();
        composition.vehicles.push(VehiclePlacement {
            id: PlacementId::new("cart"),
            vehicle: VehicleRef::new("missing"),
            position: [0.0, 0.0, 0.0],
            trajectory: None,
            action: None,
        });
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(error.message.contains("unknown vehicle"), "{error}");

        let mut composition = station_composition();
        composition
            .camera_refs
            .insert("A".to_owned(), CameraRigRef::new("missing-rig"));
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(
            error.message.contains("unknown camera: missing-rig"),
            "{error}"
        );

        let mut composition = station_composition();
        composition
            .camera_refs
            .insert("Z".to_owned(), CameraRigRef::new("station-solution-A"));
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(error.message.contains("unknown camera shot: Z"), "{error}");

        let mut composition = station_composition();
        composition.actors[0].action = Some(ActionRef::new("missing-action"));
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(error.message.contains("unknown action"), "{error}");

        let mut composition = station_composition();
        composition.environment = Some(EnvironmentRef::new("missing-env"));
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(error.message.contains("unknown environment"), "{error}");

        let mut composition = station_composition();
        composition.visual_intent = Some(VisualIntent {
            description: "focused on nobody".to_owned(),
            focus: Some(PlacementId::new("ghost")),
        });
        let error = expect_error(&catalog, &composition, UNKNOWN_REFERENCE);
        assert!(
            error.message.contains("unknown visual intent focus"),
            "{error}"
        );
    }

    #[test]
    fn rejects_ambiguous_overrides() {
        let catalog = station_catalog();
        let mut composition = station_composition();
        composition.rehearsal["cameras"][0]["camera"] = serde_json::json!({
            "eye": [0, 3, 10],
            "target": [0, 1, 0],
            "fov_deg": 42
        });
        let error = expect_error(&catalog, &composition, AMBIGUOUS_OVERRIDE);
        assert!(
            error.message.contains("camera override is ambiguous: A"),
            "{error}"
        );

        let mut catalog = station_catalog();
        let mut composition = time_study_composition();
        let template = composition.actors[0].trajectory.clone().unwrap();
        catalog.actions.insert(
            "run".to_owned(),
            ActionDef {
                description: "Run across the road".to_owned(),
                trajectory: template,
            },
        );
        composition.actors[0].action = Some(ActionRef::new("run"));
        let error = expect_error(&catalog, &composition, AMBIGUOUS_OVERRIDE);
        assert!(
            error
                .message
                .contains("both an inline trajectory and action"),
            "{error}"
        );

        let mut catalog = station_catalog();
        catalog.environments.insert(
            "narrow".to_owned(),
            EnvironmentDef {
                road: Road {
                    x_limits: [-8.0, 9.0],
                    z_limits: [-1.5, 1.5],
                },
                description: "Narrower than the scene".to_owned(),
            },
        );
        let mut composition = station_composition();
        composition.environment = Some(EnvironmentRef::new("narrow"));
        let error = expect_error(&catalog, &composition, AMBIGUOUS_OVERRIDE);
        assert!(
            error.message.contains("conflicts with the scene road"),
            "{error}"
        );
    }

    #[test]
    fn rejects_invalid_geometry() {
        let mut catalog = station_catalog();
        catalog.characters.get_mut("traveller").unwrap().size = [0.0, 1.0, 1.0];
        let composition = station_composition();
        let error = expect_error(&catalog, &composition, INVALID_GEOMETRY);
        assert!(
            error.message.contains("invalid character geometry"),
            "{error}"
        );

        let catalog = station_catalog();
        let mut composition = station_composition();
        composition.actors[0].position = [f64::INFINITY, 0.0, 0.0];
        let error = expect_error(&catalog, &composition, INVALID_GEOMETRY);
        assert!(error.message.contains("invalid actor geometry"), "{error}");

        let mut catalog = station_catalog();
        catalog
            .cameras
            .get_mut("station-solution-A")
            .unwrap()
            .0
            .fov_deg = 0.0;
        let composition = station_composition();
        let error = expect_error(&catalog, &composition, INVALID_GEOMETRY);
        assert!(error.message.contains("invalid camera geometry"), "{error}");

        let catalog = station_catalog();
        let mut composition = time_study_composition();
        composition.actors[0]
            .trajectory
            .as_mut()
            .unwrap()
            .keys
            .push(crate::modules::Key {
                frame: 0,
                position: [9.0, 9.0, 9.0],
                interpolation: crate::modules::Interp::Linear,
            });
        let error = expect_error(&catalog, &composition, INVALID_GEOMETRY);
        assert!(error.message.contains("contradictory"), "{error}");

        let mut composition = station_composition();
        composition.actors[0].trajectory = Some(Trajectory { keys: Vec::new() });
        let error = expect_error(&catalog, &composition, INVALID_GEOMETRY);
        assert!(error.message.contains("no trajectory keys"), "{error}");
    }

    #[test]
    fn extended_concepts_compile_without_touching_legacy_output() {
        let mut catalog = station_catalog();
        catalog.vehicles.insert(
            "cart".to_owned(),
            VehicleDef {
                size: [1.0, 1.0, 2.0],
                description: "Station cart".to_owned(),
            },
        );
        catalog.actions.insert(
            "cross".to_owned(),
            ActionDef {
                description: "Cross the platform".to_owned(),
                trajectory: Trajectory {
                    keys: vec![
                        crate::modules::Key {
                            frame: 0,
                            position: [-2.0, 0.85, 0.0],
                            interpolation: crate::modules::Interp::Linear,
                        },
                        crate::modules::Key {
                            frame: 95,
                            position: [2.0, 0.85, 0.0],
                            interpolation: crate::modules::Interp::Linear,
                        },
                    ],
                },
            },
        );
        catalog.environments.insert(
            "station".to_owned(),
            EnvironmentDef {
                road: Road {
                    x_limits: [-9.0, 9.0],
                    z_limits: [-1.5, 1.5],
                },
                description: "The station".to_owned(),
            },
        );
        let mut composition = station_composition();
        composition.actors[0].action = Some(ActionRef::new("cross"));
        composition.vehicles.push(VehiclePlacement {
            id: PlacementId::new("cart"),
            vehicle: VehicleRef::new("cart"),
            position: [-4.0, 0.5, 1.0],
            trajectory: None,
            action: None,
        });
        composition.environment = Some(EnvironmentRef::new("station"));
        composition.visual_intent = Some(VisualIntent {
            description: "The duel held in one look".to_owned(),
            focus: Some(PlacementId::new("traveller")),
        });
        let compiled = compose(&catalog, &composition).unwrap();
        let typed: Rehearsal = serde_json::from_value(compiled.clone()).unwrap();
        typed.validate().unwrap();
        let ids: Vec<&str> = typed
            .scene
            .instances
            .iter()
            .map(|instance| instance.id.as_str())
            .collect();
        assert_eq!(ids, ["traveller", "rival", "column", "cart"]);
        let traveller = &typed.scene.instances[0];
        let keys = traveller.trajectory.as_ref().unwrap();
        assert_eq!(keys.keys.len(), 2);
        assert_eq!(keys.keys[1].position, [2.0, 0.85, 0.0]);
        let cart = &typed.scene.instances[3];
        assert_eq!(cart.size, Some([1.0, 1.0, 2.0]));
        assert!(
            compiled.get("visual_intent").is_none(),
            "visual intent is descriptive and never enters the rehearsal"
        );
    }

    #[test]
    fn budget_and_cancellation_seams_are_honoured() {
        let catalog = station_catalog();
        let composition = station_composition();
        let cancelled = OperationContext::new(100_000);
        cancelled.token().clone().cancel();
        let error = compose_with_context(&catalog, &composition, &cancelled).unwrap_err();
        assert_eq!(error.code, crate::operation::OPERATION_CANCELLED, "{error}");
        let tiny = OperationContext::new(1);
        let error = compose_with_context(&catalog, &composition, &tiny).unwrap_err();
        assert_eq!(
            error.code,
            crate::operation::OPERATION_BUDGET_EXCEEDED,
            "{error}"
        );
        let roomy = OperationContext::new(100_000);
        assert!(compose_with_context(&catalog, &composition, &roomy).is_ok());
        assert!(roomy.used() > 0, "composition charges shared units");
    }

    #[test]
    fn bounded_input_and_output_are_rejected() {
        let oversized = vec![b' '; MAX_DOCUMENT_BYTES as usize + 1];
        let error = parse_document::<Catalog>(&oversized).unwrap_err();
        assert_eq!(error.code, INPUT_TOO_LARGE, "{error}");
        let wide = serde_json::json!({ "blob": "x".repeat(1_100_000) });
        let error = compiled_bytes(&wide).unwrap_err();
        assert_eq!(error.code, OUTPUT_TOO_LARGE, "{error}");
    }

    #[test]
    fn cross_kind_reference_and_version_fail_closed() {
        let error = parse_document::<Composition>(
            br#"{"rehearsal":{"scene":{"instances":[]}},"actors":[{"id":"a","prop":"column","position":[0,0,0]}]}"#,
        )
        .unwrap_err();
        assert_eq!(error.code, INVALID_COMPOSITION, "{error}");
        let mut catalog = station_catalog();
        catalog.version = 2;
        let error = expect_error(&catalog, &station_composition(), UNSUPPORTED_VERSION);
        assert!(
            error.message.contains("unsupported project version"),
            "{error}"
        );
    }
}
