//! Recipe schema (SAI-071): typed parameters, declarative
//! operations and anchors as bounded data.
//!
//! Every numeric field a recipe can influence is an expression
//! of exactly one typed unit — [`LengthExpr`] (meters),
//! [`AngleExpr`] (radians), [`ScalarExpr`] (dimensionless) or
//! [`CountExpr`] (integer count) — holding either a literal or a
//! reference to a declared parameter of the matching kind. A
//! reference to a parameter of another unit, to an undeclared
//! parameter, or an invocation value outside its declared range
//! is rejected before any geometry is built; units are part of
//! the type, so a centimeter can never be read as a meter or a
//! length as an angle by accident.

use crate::cinematic_composition::{RecipeRef, valid_catalog_id};
use crate::geometry::meshgen::MirrorAxis;
use crate::geometry::{
    DEFAULT_HEMISPHERE_RINGS, DEFAULT_RINGS, DEFAULT_SEGMENTS, MeshData, Radian,
};
use crate::operation::OperationError;
use crate::scene::Meter;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// The recipe document does not meet the schema contract.
pub const INVALID_RECIPE: &str = "invalid_recipe";
/// A parameter value is missing, unknown, non-finite, of the
/// wrong unit, or outside its declared range.
pub const INVALID_PARAMETER: &str = "invalid_parameter";
/// The recipe document names an operation or template kind this
/// module does not implement (including any attempt to declare
/// executable behaviour). It is rejected, never approximated.
pub const UNSUPPORTED_RECIPE_KIND: &str = "unsupported_recipe_kind";
/// The recipe document version is not the supported one.
pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
/// A composition references a recipe the catalog does not declare.
pub const UNKNOWN_RECIPE: &str = "unknown_recipe";
/// Two parts claim the same stable id or the same `(actor, part)`.
pub const DUPLICATE_PART: &str = "duplicate_part";
/// Registering a recipe id the catalog already declares.
pub const DUPLICATE_ID: &str = "duplicate_id";
/// Recipes compose each other in a cycle.
pub const RECIPE_CYCLE: &str = "recipe_cycle";
/// Composition nesting exceeds [`MAX_COMPOSE_DEPTH`].
pub const RECURSION_LIMIT_EXCEEDED: &str = "recursion_limit_exceeded";
/// Resolution would emit more than [`MAX_PARTS`] parts.
pub const PART_LIMIT_EXCEEDED: &str = "part_limit_exceeded";
/// Resolution would emit more than [`MAX_RESOLVED_ANCHORS`] anchors.
pub const ANCHOR_LIMIT_EXCEEDED: &str = "anchor_limit_exceeded";

/// Maximum declared parameters of one recipe.
pub const MAX_PARAMETERS: usize = 256;
/// Maximum declared operations of one recipe.
pub const MAX_RECIPE_OPS: usize = 1024;
/// Maximum declared anchors of one recipe definition.
pub const MAX_DECLARED_ANCHORS: usize = 256;
/// Maximum options of one choice parameter.
pub const MAX_CHOICE_OPTIONS: usize = 32;
/// Maximum nesting depth of composed recipes (root is depth 0).
pub const MAX_COMPOSE_DEPTH: usize = 8;
/// Maximum parts emitted by one resolution.
pub const MAX_PARTS: usize = 4096;
/// Maximum anchors emitted by one resolution.
pub const MAX_RESOLVED_ANCHORS: usize = 1024;
/// Byte cap of a recipe description or provenance text.
pub const MAX_RECIPE_TEXT_BYTES: usize = 4096;

/// Recipe rejection with stable code, message and path of the
/// datum, serialized like the other module errors:
/// `{"error": {"code", "message", "path"}}`. Operation codes
/// (`operation_cancelled`, `operation_budget_exceeded`) and
/// geometry codes propagate unchanged.
#[derive(Debug, Clone)]
pub struct ProceduralError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `parts[2].template`.
    pub path: Option<String>,
}

impl ProceduralError {
    /// Error at `path` (like `parameters.height`).
    pub fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
        }
    }
    /// Error without a single datum path.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
        }
    }
    /// Attaches `path` when the error carries none yet.
    pub fn with_path_if_none(mut self, path: impl Into<String>) -> Self {
        if self.path.is_none() {
            self.path = Some(path.into());
        }
        self
    }
}

impl fmt::Display for ProceduralError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for ProceduralError {}
impl Serialize for ProceduralError {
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

impl From<OperationError> for ProceduralError {
    fn from(error: OperationError) -> Self {
        Self::new(error.code, error.message)
    }
}

impl From<crate::geometry::GeometryError> for ProceduralError {
    /// Geometry rejections (SAI-069 budgets and descriptor
    /// validation) keep their stable codes and datum paths.
    fn from(error: crate::geometry::GeometryError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
        }
    }
}

pub(crate) fn invalid(message: impl Into<String>, path: impl Into<String>) -> ProceduralError {
    ProceduralError::at(INVALID_RECIPE, message, path)
}

pub(crate) fn invalid_param(
    message: impl Into<String>,
    path: impl Into<String>,
) -> ProceduralError {
    ProceduralError::at(INVALID_PARAMETER, message, path)
}

// ---------------------------------------------------------------------
// Typed parameters: kind (unit + range), value and declaration.
// ---------------------------------------------------------------------

/// Unit and accepted range of one recipe parameter. Lengths are
/// meters ([`Meter`]), angles radians ([`Radian`]), scalars
/// dimensionless and counts integers; a choice is a closed set
/// of identifier options. Bounds are inclusive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParamKind {
    /// A length in meters between `min` and `max` (inclusive).
    Length {
        /// Smallest accepted length, in meters.
        min: Meter,
        /// Largest accepted length, in meters.
        max: Meter,
    },
    /// An angle in radians between `min` and `max` (inclusive).
    Angle {
        /// Smallest accepted angle, in radians.
        min: Radian,
        /// Largest accepted angle, in radians.
        max: Radian,
    },
    /// A dimensionless number between `min` and `max` (inclusive).
    Scalar {
        /// Smallest accepted scalar.
        min: f32,
        /// Largest accepted scalar.
        max: f32,
    },
    /// An integer count between `min` and `max` (inclusive).
    Count {
        /// Smallest accepted count.
        min: u32,
        /// Largest accepted count.
        max: u32,
    },
    /// A boolean flag.
    Bool,
    /// One of a closed set of identifier options.
    Choice {
        /// Accepted option identifiers (non-empty, unique).
        options: Vec<String>,
    },
}

impl ParamKind {
    /// Stable unit name of this kind (`meter`, `radian`,
    /// `dimensionless`, `count`, `bool`, `choice`).
    pub fn unit_name(&self) -> &'static str {
        match self {
            Self::Length { .. } => "meter",
            Self::Angle { .. } => "radian",
            Self::Scalar { .. } => "dimensionless",
            Self::Count { .. } => "count",
            Self::Bool => "bool",
            Self::Choice { .. } => "choice",
        }
    }

    /// Declared-range sanity: finite bounds with `min <= max`,
    /// and a non-empty unique bounded option set for choices.
    pub fn validate(&self, path: &str) -> Result<(), ProceduralError> {
        match self {
            Self::Length { min, max } => {
                if !min.0.is_finite() || !max.0.is_finite() || min.0 > max.0 {
                    return Err(invalid(
                        "the length range must be finite meters with min <= max",
                        format!("{path}.min"),
                    ));
                }
            }
            Self::Angle { min, max } => {
                if !min.is_finite() || !max.is_finite() || min.0 > max.0 {
                    return Err(invalid(
                        "the angle range must be finite radians with min <= max",
                        format!("{path}.min"),
                    ));
                }
            }
            Self::Scalar { min, max } => {
                if !min.is_finite() || !max.is_finite() || min > max {
                    return Err(invalid(
                        "the scalar range must be finite with min <= max",
                        format!("{path}.min"),
                    ));
                }
            }
            Self::Count { min, max } => {
                if min > max {
                    return Err(invalid(
                        "the count range has min > max",
                        format!("{path}.min"),
                    ));
                }
            }
            Self::Bool => {}
            Self::Choice { options } => {
                if options.is_empty() || options.len() > MAX_CHOICE_OPTIONS {
                    return Err(invalid(
                        format!(
                            "a choice parameter declares between 1 and {MAX_CHOICE_OPTIONS} options"
                        ),
                        format!("{path}.options"),
                    ));
                }
                let mut seen: BTreeSet<&str> = BTreeSet::new();
                for (i, option) in options.iter().enumerate() {
                    if !valid_catalog_id(option) {
                        return Err(invalid(
                            format!("choice option {option} is not a valid identifier"),
                            format!("{path}.options[{i}]"),
                        ));
                    }
                    if !seen.insert(option.as_str()) {
                        return Err(invalid(
                            format!("choice option {option} is declared twice"),
                            format!("{path}.options[{i}]"),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// One validated parameter value: the typed unit travels with
/// the number, so a value of the wrong unit can never satisfy a
/// parameter of another kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParamValue {
    /// A length in meters.
    Length(Meter),
    /// An angle in radians.
    Angle(Radian),
    /// A dimensionless number.
    Scalar(f32),
    /// An integer count.
    Count(u32),
    /// A boolean flag.
    Bool(bool),
    /// The chosen option identifier.
    Choice(String),
}

impl ParamValue {
    /// Stable unit name of this value (see [`ParamKind::unit_name`]).
    pub fn unit_name(&self) -> &'static str {
        match self {
            Self::Length(_) => "meter",
            Self::Angle(_) => "radian",
            Self::Scalar(_) => "dimensionless",
            Self::Count(_) => "count",
            Self::Bool(_) => "bool",
            Self::Choice(_) => "choice",
        }
    }

    /// Whether this value is a finite number inside `kind`'s
    /// declared range, of the matching unit, or names one of a
    /// choice kind's options. `name` and `path` name the datum
    /// in the rejection.
    pub fn validate_against(
        &self,
        kind: &ParamKind,
        name: &str,
        path: &str,
    ) -> Result<(), ProceduralError> {
        if self.unit_name() != kind.unit_name() {
            return Err(invalid_param(
                format!(
                    "parameter `{name}` expects a {} value, not a {} value",
                    kind.unit_name(),
                    self.unit_name()
                ),
                path,
            ));
        }
        match (self, kind) {
            (Self::Length(value), ParamKind::Length { min, max }) => {
                if !value.0.is_finite() || value.0 < min.0 || value.0 > max.0 {
                    return Err(invalid_param(
                        format!(
                            "parameter `{name}` must be a finite length in meters between {} and {}",
                            min.0, max.0
                        ),
                        path,
                    ));
                }
            }
            (Self::Angle(value), ParamKind::Angle { min, max }) => {
                if !value.is_finite() || value.0 < min.0 || value.0 > max.0 {
                    return Err(invalid_param(
                        format!(
                            "parameter `{name}` must be a finite angle in radians between {} and {}",
                            min.0, max.0
                        ),
                        path,
                    ));
                }
            }
            (Self::Scalar(value), ParamKind::Scalar { min, max }) => {
                if !value.is_finite() || value < min || value > max {
                    return Err(invalid_param(
                        format!(
                            "parameter `{name}` must be a finite dimensionless number between {min} and {max}"
                        ),
                        path,
                    ));
                }
            }
            (Self::Count(value), ParamKind::Count { min, max }) => {
                if value < min || value > max {
                    return Err(invalid_param(
                        format!("parameter `{name}` must be a count between {min} and {max}"),
                        path,
                    ));
                }
            }
            (Self::Bool(_), ParamKind::Bool) => {}
            (Self::Choice(value), ParamKind::Choice { options }) => {
                if !options.contains(value) {
                    return Err(invalid_param(
                        format!(
                            "parameter `{name}` must be one of {}, not `{value}`",
                            options.join(", ")
                        ),
                        path,
                    ));
                }
            }
            _ => unreachable!("unit names matched above"),
        }
        Ok(())
    }

    /// Canonical bytes for fingerprinting: a unit tag plus the
    /// value in fixed-width little-endian (floats by bit
    /// pattern), independent of JSON formatting choices.
    pub(crate) fn canonical_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        match self {
            Self::Length(value) => {
                bytes.push(1);
                bytes.extend_from_slice(&value.0.to_bits().to_le_bytes());
            }
            Self::Angle(value) => {
                bytes.push(2);
                bytes.extend_from_slice(&value.0.to_bits().to_le_bytes());
            }
            Self::Scalar(value) => {
                bytes.push(3);
                bytes.extend_from_slice(&value.to_bits().to_le_bytes());
            }
            Self::Count(value) => {
                bytes.push(4);
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            Self::Bool(value) => {
                bytes.push(5);
                bytes.push(u8::from(*value));
            }
            Self::Choice(value) => {
                bytes.push(6);
                bytes.extend_from_slice(value.as_bytes());
            }
        }
        bytes
    }
}

/// Declaration of one recipe parameter: name, typed kind and an
/// optional default. A parameter without a default is required:
/// every invocation must supply it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ParamDef {
    /// Parameter name (a catalog identifier); references to it
    /// name this exact text.
    pub name: String,
    /// Unit and accepted range of the parameter.
    pub kind: ParamKind,
    /// Default value when the invocation omits the parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<ParamValue>,
}

impl ParamDef {
    /// Whether the parameter must be supplied by every invocation.
    pub fn is_required(&self) -> bool {
        self.default.is_none()
    }

    /// Validates the declaration at `parameters[index]`: name
    /// shape, kind ranges and the default against its own kind.
    pub fn validate(&self, index: usize) -> Result<(), ProceduralError> {
        let path = format!("parameters[{index}]");
        if !valid_catalog_id(&self.name) {
            return Err(invalid(
                format!("parameter name `{}` is not a valid identifier", self.name),
                format!("{path}.name"),
            ));
        }
        self.kind.validate(&format!("{path}.kind"))?;
        if let Some(default) = &self.default {
            default.validate_against(
                &self.kind,
                &self.name,
                &format!("parameters.{}", self.name),
            )?;
        }
        Ok(())
    }
}

/// Resolved parameter values of one invocation, keyed by name
/// in sorted order (the canonical order fingerprints use).
pub type ParameterValues = BTreeMap<String, ParamValue>;

/// Reads one resolved parameter by name for an expression at
/// `path`; a missing name or a value of another unit is an
/// explicit rejection (definition validation normally catches
/// both first, so this guards hand-built values).
fn resolved<'a>(
    params: &'a ParameterValues,
    name: &str,
    unit: &str,
    path: &str,
) -> Result<&'a ParamValue, ProceduralError> {
    let value = params.get(name).ok_or_else(|| {
        invalid_param(
            format!("parameter `{name}` has no resolved value"),
            path.to_string(),
        )
    })?;
    if value.unit_name() != unit {
        return Err(invalid_param(
            format!(
                "parameter `{name}` holds a {} value where a {unit} value is required",
                value.unit_name()
            ),
            path,
        ));
    }
    Ok(value)
}

/// Checks one parameter reference against the declarations: the
/// name must be declared and its unit must be the expected one.
fn check_ref(
    decls: &BTreeMap<String, &ParamDef>,
    name: &str,
    unit: &str,
    path: &str,
) -> Result<(), ProceduralError> {
    let decl = decls.get(name).ok_or_else(|| {
        invalid(
            format!("reference to undeclared parameter `{name}`"),
            path.to_string(),
        )
    })?;
    if decl.kind.unit_name() != unit {
        return Err(invalid(
            format!(
                "parameter `{name}` is a {} parameter and cannot feed a {unit} field",
                decl.kind.unit_name()
            ),
            path,
        ));
    }
    Ok(())
}

macro_rules! typed_expr {
    ($name:ident, $inner:ty, $value_variant:ident, $unit:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            /// A fixed value declared in the recipe.
            Literal($inner),
            /// The resolved value of the named parameter.
            Param(String),
        }

        impl $name {
            /// The referenced parameter name, when this is a reference.
            pub fn param_ref(&self) -> Option<&str> {
                match self {
                    Self::Literal(_) => None,
                    Self::Param(name) => Some(name),
                }
            }

            /// Checks the reference (if any) against the declarations.
            pub fn check_ref(
                &self,
                decls: &BTreeMap<String, &ParamDef>,
                path: &str,
            ) -> Result<(), ProceduralError> {
                match self {
                    Self::Literal(_) => Ok(()),
                    Self::Param(name) => check_ref(decls, name, $unit, path),
                }
            }

            /// The resolved number of this expression.
            pub fn resolve(
                &self,
                params: &ParameterValues,
                path: &str,
            ) -> Result<$inner, ProceduralError> {
                match self {
                    Self::Literal(value) => Ok(value.clone()),
                    Self::Param(name) => match resolved(params, name, $unit, path)? {
                        ParamValue::$value_variant(value) => Ok(value.clone()),
                        _ => unreachable!("unit checked by resolved"),
                    },
                }
            }
        }
    };
}

typed_expr!(
    LengthExpr,
    Meter,
    Length,
    "meter",
    "A length in meters: a literal or a length-parameter reference."
);
typed_expr!(
    AngleExpr,
    Radian,
    Angle,
    "radian",
    "An angle in radians: a literal or an angle-parameter reference."
);
typed_expr!(
    ScalarExpr,
    f32,
    Scalar,
    "dimensionless",
    "A dimensionless number: a literal or a scalar-parameter reference."
);
typed_expr!(
    CountExpr,
    u32,
    Count,
    "count",
    "An integer count: a literal or a count-parameter reference."
);

fn default_segments_expr() -> CountExpr {
    CountExpr::Literal(DEFAULT_SEGMENTS)
}
fn default_rings_expr() -> CountExpr {
    CountExpr::Literal(DEFAULT_RINGS)
}
fn default_hemisphere_rings_expr() -> CountExpr {
    CountExpr::Literal(DEFAULT_HEMISPHERE_RINGS)
}
fn zero_radian_expr() -> AngleExpr {
    AngleExpr::Literal(Radian::ZERO)
}

/// A zero length literal (the default placement offset component).
pub(crate) fn zero_length() -> LengthExpr {
    LengthExpr::Literal(Meter(0.0))
}
fn zero_length3() -> [LengthExpr; 3] {
    [zero_length(), zero_length(), zero_length()]
}

fn check_length3(
    values: &[LengthExpr; 3],
    decls: &BTreeMap<String, &ParamDef>,
    path: &str,
) -> Result<(), ProceduralError> {
    for (i, value) in values.iter().enumerate() {
        value.check_ref(decls, &format!("{path}[{i}]"))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Geometry templates: SAI-069 shapes and SAI-069 mesh operations
// with expression fields instead of fixed numbers.
// ---------------------------------------------------------------------

/// A [`crate::geometry::ShapeDescriptor`] template: same kinds
/// and wire names as SAI-069, with length/count fields as typed
/// expressions. The indexed mesh is literal data (bounded by
/// the SAI-069 budgets at resolution).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShapeTemplate {
    /// Box with sides in meters.
    Box {
        /// Box sides in [x, y, z], in meters.
        size: [LengthExpr; 3],
    },
    /// Sphere with radius in meters.
    Sphere {
        /// Sphere radius in meters.
        radius: LengthExpr,
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
        /// Polar divisions from pole to pole.
        #[serde(default = "default_rings_expr")]
        rings: CountExpr,
    },
    /// Capsule along Y (`length` is the cylinder mid-section).
    Capsule {
        /// Radius in meters.
        radius: LengthExpr,
        /// Cylinder mid-section length in meters.
        length: LengthExpr,
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
        /// Polar divisions of each hemisphere.
        #[serde(default = "default_hemisphere_rings_expr")]
        hemisphere_rings: CountExpr,
    },
    /// Cylinder along Y with flat caps.
    Cylinder {
        /// Radius in meters.
        radius: LengthExpr,
        /// Height along Y in meters.
        height: LengthExpr,
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
    /// Cone along Y (base at `-height/2`, apex at `+height/2`).
    Cone {
        /// Base radius in meters.
        radius: LengthExpr,
        /// Height along Y in meters.
        height: LengthExpr,
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
    /// Frustum (truncated cone) along Y.
    Frustum {
        /// Radius at `-height/2`, in meters (zero allowed).
        radius_bottom: LengthExpr,
        /// Radius at `+height/2`, in meters (zero allowed).
        radius_top: LengthExpr,
        /// Height along Y in meters.
        height: LengthExpr,
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
    /// Ellipsoid with semi-axes in meters.
    Ellipsoid {
        /// Semi-axes in [x, y, z], in meters.
        radii: [LengthExpr; 3],
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
        /// Polar divisions from pole to pole.
        #[serde(default = "default_rings_expr")]
        rings: CountExpr,
    },
    /// Bounded indexed mesh supplied as literal data.
    IndexedMesh(MeshData),
    /// Closed radial profile turned about Y (SAI-164): profile
    /// points are `[radius, y]` in meters in declared order,
    /// counter-clockwise and simple; the loop closes from the
    /// last point back to the first. SAI-069 validation judges
    /// the resolved points (crossing, negative-radius and
    /// zero-area profiles are rejected before expansion).
    Revolution {
        /// Profile points `[radius, y]` in meters, in declared order.
        profile: Vec<[LengthExpr; 2]>,
        /// Segments around the Y axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
    /// Annular dial with a limited chamfer (SAI-164): resolves
    /// to the closed revolution profile of
    /// [`crate::geometry::bevelled_annulus_profile`] — inner and
    /// outer radii, thickness and a 45-degree bevel on every rim
    /// corner, all in meters. An impossible bevel (not smaller
    /// than half the thickness or the radial width) is rejected
    /// at resolution with the limit named, never clamped.
    Dial {
        /// Inner radius (the hollow centre) in meters.
        inner_radius: LengthExpr,
        /// Outer radius in meters.
        outer_radius: LengthExpr,
        /// Dial thickness along Y in meters.
        thickness: LengthExpr,
        /// Chamfer leg on every rim corner in meters (zero allowed).
        bevel: LengthExpr,
        /// Segments around the Y axis (the bounded detail).
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
}

impl ShapeTemplate {
    /// Checks every parameter reference against the declarations.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        match self {
            Self::Box { size } => check_length3(size, decls, &format!("{path}.size")),
            Self::Sphere {
                radius,
                segments,
                rings,
            } => {
                radius.check_ref(decls, &format!("{path}.radius"))?;
                segments.check_ref(decls, &format!("{path}.segments"))?;
                rings.check_ref(decls, &format!("{path}.rings"))
            }
            Self::Capsule {
                radius,
                length,
                segments,
                hemisphere_rings,
            } => {
                radius.check_ref(decls, &format!("{path}.radius"))?;
                length.check_ref(decls, &format!("{path}.length"))?;
                segments.check_ref(decls, &format!("{path}.segments"))?;
                hemisphere_rings.check_ref(decls, &format!("{path}.hemisphere_rings"))
            }
            Self::Cylinder {
                radius,
                height,
                segments,
            }
            | Self::Cone {
                radius,
                height,
                segments,
            } => {
                radius.check_ref(decls, &format!("{path}.radius"))?;
                height.check_ref(decls, &format!("{path}.height"))?;
                segments.check_ref(decls, &format!("{path}.segments"))
            }
            Self::Frustum {
                radius_bottom,
                radius_top,
                height,
                segments,
            } => {
                radius_bottom.check_ref(decls, &format!("{path}.radius_bottom"))?;
                radius_top.check_ref(decls, &format!("{path}.radius_top"))?;
                height.check_ref(decls, &format!("{path}.height"))?;
                segments.check_ref(decls, &format!("{path}.segments"))
            }
            Self::Ellipsoid {
                radii,
                segments,
                rings,
            } => {
                check_length3(radii, decls, &format!("{path}.radii"))?;
                segments.check_ref(decls, &format!("{path}.segments"))?;
                rings.check_ref(decls, &format!("{path}.rings"))
            }
            Self::IndexedMesh(_) => Ok(()),
            Self::Revolution { profile, segments } => {
                if profile.is_empty() || profile.len() > crate::geometry::MAX_PROFILE_POINTS {
                    return Err(invalid(
                        format!(
                            "the profile declares {} points; the maximum is {}",
                            profile.len(),
                            crate::geometry::MAX_PROFILE_POINTS
                        ),
                        format!("{path}.profile"),
                    ));
                }
                for (i, point) in profile.iter().enumerate() {
                    for (k, component) in point.iter().enumerate() {
                        component.check_ref(decls, &format!("{path}.profile[{i}][{k}]"))?;
                    }
                }
                segments.check_ref(decls, &format!("{path}.segments"))
            }
            Self::Dial {
                inner_radius,
                outer_radius,
                thickness,
                bevel,
                segments,
            } => {
                inner_radius.check_ref(decls, &format!("{path}.inner_radius"))?;
                outer_radius.check_ref(decls, &format!("{path}.outer_radius"))?;
                thickness.check_ref(decls, &format!("{path}.thickness"))?;
                bevel.check_ref(decls, &format!("{path}.bevel"))?;
                segments.check_ref(decls, &format!("{path}.segments"))
            }
        }
    }
}

/// A rod between two declared points (SAI-069
/// [`crate::geometry::meshgen::RodBetweenPoints`]) with
/// expression fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RodTemplate {
    /// Start point in meters (center of the first cap).
    pub from: [LengthExpr; 3],
    /// End point in meters (center of the second cap).
    pub to: [LengthExpr; 3],
    /// Rod radius in meters.
    pub radius: LengthExpr,
    /// Segments around the axis.
    #[serde(default = "default_segments_expr")]
    pub segments: CountExpr,
}

impl RodTemplate {
    /// Checks every parameter reference against the declarations.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        check_length3(&self.from, decls, &format!("{path}.from"))?;
        check_length3(&self.to, decls, &format!("{path}.to"))?;
        self.radius.check_ref(decls, &format!("{path}.radius"))?;
        self.segments.check_ref(decls, &format!("{path}.segments"))
    }
}

/// An extrusion template (SAI-069
/// [`crate::geometry::meshgen::ExtrudeProfile`]) with expression
/// fields. The profile stays a counter-clockwise convex polygon;
/// SAI-069 validation judges the resolved points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeTemplate {
    /// Profile points `[x, z]` in meters, in declared order.
    pub profile: Vec<[LengthExpr; 2]>,
    /// Extrusion length along +Y in meters.
    pub depth: LengthExpr,
    /// Total twist of the top ring about Y, in radians.
    #[serde(default = "zero_radian_expr")]
    pub twist: AngleExpr,
}

impl ExtrudeTemplate {
    /// Checks every parameter reference against the declarations
    /// and the declared profile size against the SAI-069 cap.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        if self.profile.is_empty() || self.profile.len() > crate::geometry::MAX_PROFILE_POINTS {
            return Err(invalid(
                format!(
                    "the profile declares {} points; the maximum is {}",
                    self.profile.len(),
                    crate::geometry::MAX_PROFILE_POINTS
                ),
                format!("{path}.profile"),
            ));
        }
        for (i, point) in self.profile.iter().enumerate() {
            for (k, component) in point.iter().enumerate() {
                component.check_ref(decls, &format!("{path}.profile[{i}][{k}]"))?;
            }
        }
        self.depth.check_ref(decls, &format!("{path}.depth"))?;
        self.twist.check_ref(decls, &format!("{path}.twist"))
    }
}

fn default_cap_ends_true() -> bool {
    true
}

/// A path-sweep template (SAI-165
/// [`crate::geometry::meshgen::SweepProfile`]) with expression
/// fields: a convex profile carried along a polyline path
/// with parallel-transport frames. SAI-069 validation judges
/// the resolved profile and path (zero-length segments and
/// cusps are located before any mesh is built).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SweepTemplate {
    /// Profile points `[u, v]` in meters, in declared order:
    /// counter-clockwise and convex in the frame plane.
    pub profile: Vec<[LengthExpr; 2]>,
    /// Path points `[x, y, z]` in meters, in travelled order.
    pub path: Vec<[LengthExpr; 3]>,
    /// Whether both rail ends are capped flat. Defaults to
    /// `true` (explicit cap semantics for the open rail).
    #[serde(default = "default_cap_ends_true")]
    pub cap_ends: bool,
}

impl SweepTemplate {
    /// Checks every parameter reference against the
    /// declarations and the declared sizes against the
    /// SAI-069/165 caps.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        if self.profile.is_empty() || self.profile.len() > crate::geometry::MAX_PROFILE_POINTS {
            return Err(invalid(
                format!(
                    "the profile declares {} points; the maximum is {}",
                    self.profile.len(),
                    crate::geometry::MAX_PROFILE_POINTS
                ),
                format!("{path}.profile"),
            ));
        }
        if !(2..=crate::geometry::MAX_PATH_POINTS).contains(&self.path.len()) {
            return Err(invalid(
                format!(
                    "the path declares {} points; between 2 and {} are accepted",
                    self.path.len(),
                    crate::geometry::MAX_PATH_POINTS
                ),
                format!("{path}.path"),
            ));
        }
        for (i, point) in self.profile.iter().enumerate() {
            for (k, component) in point.iter().enumerate() {
                component.check_ref(decls, &format!("{path}.profile[{i}][{k}]"))?;
            }
        }
        for (i, point) in self.path.iter().enumerate() {
            check_length3(point, decls, &format!("{path}.path[{i}]"))?;
        }
        Ok(())
    }
}

/// A hole cut template (SAI-166
/// [`crate::geometry::meshgen::PlateHole`]) with expression
/// fields: a through hole (supported) or a blind hole
/// (declared so the rejection is located at its `depth`,
/// never approximated).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HoleTemplate {
    /// A circular hole cut clean through both plate faces.
    Through {
        /// Hole center `[x, z]` in meters (profile plane).
        center: [LengthExpr; 2],
        /// Hole radius in meters.
        radius: LengthExpr,
        /// Segments around the hole circle.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
    /// A blind hole stopping inside the plate (unsupported).
    Blind {
        /// Hole center `[x, z]` in meters (profile plane).
        center: [LengthExpr; 2],
        /// Hole radius in meters.
        radius: LengthExpr,
        /// Blind depth in meters (unsupported).
        depth: LengthExpr,
        /// Segments around the hole circle.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
    },
}

impl HoleTemplate {
    /// Checks every parameter reference against the declarations.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        let (center, radius, segments) = match self {
            Self::Through {
                center,
                radius,
                segments,
            } => (center, radius, segments),
            Self::Blind {
                center,
                radius,
                depth,
                segments,
            } => {
                depth.check_ref(decls, &format!("{path}.depth"))?;
                (center, radius, segments)
            }
        };
        for (k, component) in center.iter().enumerate() {
            component.check_ref(decls, &format!("{path}.center[{k}]"))?;
        }
        radius.check_ref(decls, &format!("{path}.radius"))?;
        segments.check_ref(decls, &format!("{path}.segments"))
    }
}

/// A through-hole plate template (SAI-166
/// [`crate::geometry::meshgen::PlateWithHole`]) with expression
/// fields: a counter-clockwise convex profile, a thickness and
/// one hole. Geometry validation judges the resolved values
/// (tangency, clearance, blind cuts) before any mesh is built.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlateTemplate {
    /// Profile points `[x, z]` in meters, in declared order.
    pub profile: Vec<[LengthExpr; 2]>,
    /// Plate thickness along +Y in meters.
    pub depth: LengthExpr,
    /// The hole cut: through (supported) or blind (rejected).
    pub hole: HoleTemplate,
}

impl PlateTemplate {
    /// Checks every parameter reference against the
    /// declarations and the declared profile size against the
    /// SAI-069/166 cap.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        if self.profile.is_empty() || self.profile.len() > crate::geometry::MAX_PROFILE_POINTS {
            return Err(invalid(
                format!(
                    "the profile declares {} points; the maximum is {}",
                    self.profile.len(),
                    crate::geometry::MAX_PROFILE_POINTS
                ),
                format!("{path}.profile"),
            ));
        }
        for (i, point) in self.profile.iter().enumerate() {
            for (k, component) in point.iter().enumerate() {
                component.check_ref(decls, &format!("{path}.profile[{i}][{k}]"))?;
            }
        }
        self.depth.check_ref(decls, &format!("{path}.depth"))?;
        self.hole.check_refs(decls, &format!("{path}.hole"))
    }
}

/// One geometry source usable by mirror: a shape, rod,
/// extrusion, sweep or plate template without placement
/// (placement belongs to the emitting operation).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GeometryTemplate {
    /// A shape descriptor template.
    Shape(ShapeTemplate),
    /// A rod template.
    Rod(RodTemplate),
    /// An extrusion template.
    Extrude(ExtrudeTemplate),
    /// A path-sweep template (SAI-165).
    Sweep(SweepTemplate),
    /// A through-hole plate template (SAI-166).
    Plate(PlateTemplate),
}

impl GeometryTemplate {
    /// Checks every parameter reference against the declarations.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        match self {
            Self::Shape(template) => template.check_refs(decls, path),
            Self::Rod(template) => template.check_refs(decls, path),
            Self::Extrude(template) => template.check_refs(decls, path),
            Self::Sweep(template) => template.check_refs(decls, path),
            Self::Plate(template) => template.check_refs(decls, path),
        }
    }
}

// ---------------------------------------------------------------------
// Placement (SAI-070), composition assignments, operations, anchors.
// ---------------------------------------------------------------------

/// Placement of one emitted part in its recipe's local space:
/// the SAI-070 local transform with expression-valued fields.
/// `offset` is the node translation in meters (the legacy
/// `position`), `pivot` the invariant point in meters, `rotation`
/// a literal `[x, y, z, w]` quaternion and `scale` dimensionless
/// per-axis factors. Absent parts are the identity, exactly as
/// in SAI-070.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlacementSpec {
    /// Translation offset in [x, y, z], in meters.
    #[serde(default = "zero_length3")]
    pub offset: [LengthExpr; 3],
    /// Pivot offset in [x, y, z], in meters, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot: Option<[LengthExpr; 3]>,
    /// Rotation quaternion `[x, y, z, w]`, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    /// Per-axis scale in [x, y, z], when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[ScalarExpr; 3]>,
}

impl Default for PlacementSpec {
    fn default() -> Self {
        Self {
            offset: zero_length3(),
            pivot: None,
            rotation: None,
            scale: None,
        }
    }
}

impl PlacementSpec {
    /// Checks references and literal rotation sanity (finite,
    /// non-zero quaternion) against the declarations.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        check_length3(&self.offset, decls, &format!("{path}.offset"))?;
        if let Some(pivot) = &self.pivot {
            check_length3(pivot, decls, &format!("{path}.pivot"))?;
        }
        if let Some(scale) = &self.scale {
            for (i, component) in scale.iter().enumerate() {
                component.check_ref(decls, &format!("{path}.scale[{i}]"))?;
            }
        }
        if let Some(q) = &self.rotation {
            let len_sq: f32 = q.iter().map(|v| v * v).sum();
            if !q.iter().all(|v| v.is_finite()) || !(len_sq > 0.0 && len_sq.is_finite()) {
                return Err(invalid(
                    "the rotation quaternion must be finite and non-zero",
                    format!("{path}.rotation"),
                ));
            }
        }
        Ok(())
    }
}

/// One parameter assignment inside a compose operation: either a
/// literal value or a forwarding reference to a parameter of the
/// composing recipe (whose unit must match the child kind;
/// checked at resolution, when the child declaration is known).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParamAssignment {
    /// A literal value for the child parameter.
    Literal(ParamValue),
    /// The composing recipe's resolved value of this parameter.
    Param(String),
}

/// One declarative recipe operation. Operations emit parts in
/// declaration order; there is no other control flow, loop or
/// evaluation anywhere in the format.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeOp {
    /// One primitive part from a shape template.
    Shape {
        /// Semantic part name within the recipe's actor.
        part: String,
        /// The shape template of the part.
        template: ShapeTemplate,
        /// Placement in recipe space.
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// One rod part between two declared points.
    Rod {
        /// Semantic part name within the recipe's actor.
        part: String,
        /// Start point in meters (center of the first cap).
        from: [LengthExpr; 3],
        /// End point in meters (center of the second cap).
        to: [LengthExpr; 3],
        /// Rod radius in meters.
        radius: LengthExpr,
        /// Segments around the axis.
        #[serde(default = "default_segments_expr")]
        segments: CountExpr,
        /// Placement in recipe space.
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// One extruded-profile part.
    Extrude {
        /// Semantic part name within the recipe's actor.
        part: String,
        /// Profile points `[x, z]` in meters, in declared order.
        profile: Vec<[LengthExpr; 2]>,
        /// Extrusion length along +Y in meters.
        depth: LengthExpr,
        /// Total twist of the top ring about Y, in radians.
        #[serde(default = "zero_radian_expr")]
        twist: AngleExpr,
        /// Placement in recipe space.
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// One path-swept part (SAI-165): a profile carried along
    /// a curved path, plus — when `support_spacing` is set —
    /// one attachment anchor per support station, placed by
    /// travelled arc length along the resolved path and owned
    /// by this part (names `support_0`, `support_1`, … in
    /// travelled order). Editing any path or spacing
    /// parameter keeps every support id stable and moves the
    /// station with the path. The end remainder (distance
    /// from the last station to the path end) is exposed by
    /// [`crate::geometry::meshgen::support_layout`].
    Sweep {
        /// Semantic part name within the recipe's actor.
        part: String,
        /// The sweep template of the part.
        template: SweepTemplate,
        /// Support pitch in meters; absent emits no supports.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        support_spacing: Option<LengthExpr>,
        /// Placement in recipe space (applied to the mesh and
        /// to the generated support anchors alike).
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// One through-hole plate part (SAI-166): a convex plate
    /// with one circular hole cut clean through both faces,
    /// plus one generated `hole_center` anchor at the hole
    /// axis mid-thickness, owned by this part and moved by the
    /// same placement affine as the mesh. Editing the radius
    /// or center parameters keeps the anchor id stable and
    /// moves the opening with them; a blind cut is rejected
    /// at resolution, located at the cut depth.
    Plate {
        /// Semantic part name within the recipe's actor.
        part: String,
        /// The plate template of the part.
        template: PlateTemplate,
        /// Placement in recipe space (applied to the mesh and
        /// to the generated hole anchor alike).
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// `count` translated copies of one shape, named
    /// `<part>-0` … `<part>-(count-1)` (the SAI-069 repeat).
    Repeat {
        /// Base part name; copies append `-<index>`.
        part: String,
        /// The repeated shape template.
        template: ShapeTemplate,
        /// Number of copies (1..=SAI-069 maximum).
        count: CountExpr,
        /// Translation step between copies, in meters.
        step: [LengthExpr; 3],
        /// Placement shared by every copy.
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// The mirror image of one geometry source (SAI-069 mirror):
    /// exactly one part, named by `part`.
    Mirror {
        /// Semantic part name of the mirrored copy.
        part: String,
        /// Geometry source to reflect across the origin plane.
        source: GeometryTemplate,
        /// Mirror plane axis.
        axis: MirrorAxis,
        /// Placement in recipe space.
        #[serde(default)]
        placement: PlacementSpec,
    },
    /// One nested instantiation of another catalog recipe under
    /// the namespace `as`. The child's parts and anchors are
    /// re-emitted qualified by that namespace; the shared
    /// definition is never mutated by the overrides.
    Compose {
        /// Instantiation namespace (unique within this recipe).
        #[serde(rename = "as")]
        as_name: String,
        /// Recipe this operation instantiates.
        recipe: RecipeRef,
        /// Parameter overrides for the child.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        parameters: BTreeMap<String, ParamAssignment>,
        /// Placement mapping child space into this recipe.
        #[serde(default)]
        placement: PlacementSpec,
        /// Child seed override; absent derives deterministically
        /// from the parent seed and the namespace.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
    },
}

impl RecipeOp {
    /// The part name (or compose namespace) this operation declares.
    pub fn declared_name(&self) -> &str {
        match self {
            Self::Shape { part, .. }
            | Self::Rod { part, .. }
            | Self::Extrude { part, .. }
            | Self::Sweep { part, .. }
            | Self::Plate { part, .. }
            | Self::Repeat { part, .. }
            | Self::Mirror { part, .. } => part,
            Self::Compose { as_name, .. } => as_name,
        }
    }

    /// Checks names, references and assignment shapes of this
    /// operation against the declarations at datum `path`.
    pub fn check_refs(
        &self,
        decls: &BTreeMap<String, &ParamDef>,
        path: &str,
    ) -> Result<(), ProceduralError> {
        match self {
            Self::Shape {
                template,
                placement,
                ..
            } => {
                template.check_refs(decls, &format!("{path}.template"))?;
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Rod {
                from,
                to,
                radius,
                segments,
                placement,
                ..
            } => {
                let rod = RodTemplate {
                    from: from.clone(),
                    to: to.clone(),
                    radius: radius.clone(),
                    segments: segments.clone(),
                };
                rod.check_refs(decls, path)?;
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Extrude {
                profile,
                depth,
                twist,
                placement,
                ..
            } => {
                let extrude = ExtrudeTemplate {
                    profile: profile.clone(),
                    depth: depth.clone(),
                    twist: twist.clone(),
                };
                extrude.check_refs(decls, path)?;
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Sweep {
                template,
                support_spacing,
                placement,
                ..
            } => {
                template.check_refs(decls, &format!("{path}.template"))?;
                if let Some(spacing) = support_spacing {
                    spacing.check_ref(decls, &format!("{path}.support_spacing"))?;
                }
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Plate {
                template,
                placement,
                ..
            } => {
                template.check_refs(decls, &format!("{path}.template"))?;
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Repeat {
                template,
                count,
                step,
                placement,
                ..
            } => {
                template.check_refs(decls, &format!("{path}.template"))?;
                count.check_ref(decls, &format!("{path}.count"))?;
                check_length3(step, decls, &format!("{path}.step"))?;
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Mirror {
                source, placement, ..
            } => {
                source.check_refs(decls, &format!("{path}.source"))?;
                placement.check_refs(decls, &format!("{path}.placement"))
            }
            Self::Compose {
                parameters,
                placement,
                ..
            } => {
                for (name, assignment) in parameters {
                    let apath = format!("{path}.parameters.{name}");
                    if !valid_catalog_id(name) {
                        return Err(invalid(
                            format!("parameter name `{name}` is not a valid identifier"),
                            apath,
                        ));
                    }
                    if let ParamAssignment::Param(parent) = assignment
                        && !decls.contains_key(parent)
                    {
                        return Err(invalid(
                            format!("forwarding reference to undeclared parameter `{parent}`"),
                            apath,
                        ));
                    }
                }
                placement.check_refs(decls, &format!("{path}.placement"))
            }
        }
    }
}

/// One semantic anchor of a recipe: a named point in recipe
/// root space (meters, possibly parameter-driven), optionally
/// owned by one declared part or compose namespace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnchorDef {
    /// Anchor name (unique within the recipe).
    pub name: String,
    /// Position in recipe root space, in [x, y, z] meters.
    pub at: [LengthExpr; 3],
    /// Owning single-part operation name or compose namespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

/// One typed procedural recipe definition: the reusable catalog
/// entry. `version` is the recipe schema version (only 1 is
/// admitted); the generator version that interprets it lives in
/// the resolver and rotates fingerprints when it changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeDef {
    /// Recipe schema version; only version 1 is admitted.
    pub version: u32,
    /// Human-readable identity of the recipe.
    #[serde(default)]
    pub description: String,
    /// Where this recipe comes from (bounded provenance text).
    #[serde(default)]
    pub provenance: String,
    /// Semantic actor its top-level parts belong to; absent
    /// means the catalog id of the recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Typed parameter declarations, in declaration order.
    #[serde(default)]
    pub parameters: Vec<ParamDef>,
    /// Declarative operations, in emission order.
    pub parts: Vec<RecipeOp>,
    /// Semantic anchors in recipe root space.
    #[serde(default)]
    pub anchors: Vec<AnchorDef>,
}

/// One invocation of a recipe: parameter overrides plus the
/// deterministic seed. Overrides never mutate the shared
/// definition; resolution derives effective values from them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Invocation {
    /// Parameter values by name; absent names take defaults.
    #[serde(default)]
    pub parameters: BTreeMap<String, ParamValue>,
    /// Deterministic variation seed (part of the fingerprint;
    /// composed children derive theirs unless overridden).
    #[serde(default)]
    pub seed: u64,
}

impl RecipeDef {
    /// Validates the whole definition under catalog entry `id`:
    /// version, bounded texts, actor shape, parameter
    /// declarations (unique names, default-in-range), operation
    /// namespaces (unique), every parameter reference and unit,
    /// compose assignment shapes, and anchors (unique names,
    /// references, owners). Cross-recipe references (existence,
    /// cycles, depth) are resolution-time facts and are checked
    /// by the resolver against the catalog.
    pub fn validate(&self, id: &str) -> Result<(), ProceduralError> {
        if self.version != 1 {
            return Err(ProceduralError::new(
                UNSUPPORTED_VERSION,
                format!("unsupported recipe version {} for {id}", self.version),
            ));
        }
        if self.description.len() > MAX_RECIPE_TEXT_BYTES {
            return Err(invalid(
                "the recipe description exceeds the byte cap",
                "description",
            ));
        }
        if self.provenance.len() > MAX_RECIPE_TEXT_BYTES {
            return Err(invalid(
                "the recipe provenance exceeds the byte cap",
                "provenance",
            ));
        }
        if let Some(actor) = &self.actor
            && !valid_catalog_id(actor)
        {
            return Err(invalid(
                format!("actor `{actor}` is not a valid identifier"),
                "actor",
            ));
        }
        if self.parameters.len() > MAX_PARAMETERS {
            return Err(invalid(
                format!(
                    "the recipe declares {} parameters; the maximum is {MAX_PARAMETERS}",
                    self.parameters.len()
                ),
                "parameters",
            ));
        }
        let mut decls: BTreeMap<String, &ParamDef> = BTreeMap::new();
        for (index, param) in self.parameters.iter().enumerate() {
            param.validate(index)?;
            if decls.insert(param.name.clone(), param).is_some() {
                return Err(invalid(
                    format!("parameter `{}` is declared twice", param.name),
                    format!("parameters[{index}].name"),
                ));
            }
        }
        if self.parts.is_empty() {
            return Err(invalid("the recipe declares no parts", "parts"));
        }
        if self.parts.len() > MAX_RECIPE_OPS {
            return Err(invalid(
                format!(
                    "the recipe declares {} operations; the maximum is {MAX_RECIPE_OPS}",
                    self.parts.len()
                ),
                "parts",
            ));
        }
        if self.anchors.len() > MAX_DECLARED_ANCHORS {
            return Err(invalid(
                format!(
                    "the recipe declares {} anchors; the maximum is {MAX_DECLARED_ANCHORS}",
                    self.anchors.len()
                ),
                "anchors",
            ));
        }
        let mut namespaces: BTreeSet<&str> = BTreeSet::new();
        for (index, op) in self.parts.iter().enumerate() {
            let path = format!("parts[{index}]");
            let name = op.declared_name();
            if !valid_catalog_id(name) {
                return Err(invalid(
                    format!("part name `{name}` is not a valid identifier"),
                    format!("{path}.part"),
                ));
            }
            if !namespaces.insert(name) {
                return Err(invalid(
                    format!("part or namespace `{name}` is declared twice"),
                    format!("{path}.part"),
                ));
            }
            if let RecipeOp::Compose { recipe, .. } = op
                && !valid_catalog_id(recipe.as_str())
            {
                return Err(invalid(
                    format!("composed recipe `{}` is not a valid identifier", recipe),
                    format!("{path}.recipe"),
                ));
            }
            op.check_refs(&decls, &path)?;
        }
        let mut anchor_names: BTreeSet<&str> = BTreeSet::new();
        for (index, anchor) in self.anchors.iter().enumerate() {
            let path = format!("anchors[{index}]");
            if !valid_catalog_id(&anchor.name) {
                return Err(invalid(
                    format!("anchor name `{}` is not a valid identifier", anchor.name),
                    format!("{path}.name"),
                ));
            }
            if !anchor_names.insert(anchor.name.as_str()) {
                return Err(invalid(
                    format!("anchor `{}` is declared twice", anchor.name),
                    format!("{path}.name"),
                ));
            }
            check_length3(&anchor.at, &decls, &format!("{path}.at"))?;
            if let Some(owner) = &anchor.part {
                let ownable = self.parts.iter().any(|op| {
                    op.declared_name() == owner && !matches!(op, RecipeOp::Repeat { .. })
                });
                if !ownable {
                    return Err(invalid(
                        format!(
                            "anchor owner `{owner}` names no single-part operation or compose namespace of this recipe"
                        ),
                        format!("{path}.part"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Parses one recipe document through the bounded,
    /// duplicate-key-rejecting catalog reader: an unknown
    /// operation or template kind (including any executable
    /// behaviour smuggled under a `code`/`script`/`eval` key)
    /// surfaces as [`UNSUPPORTED_RECIPE_KIND`], every other
    /// shape failure as [`INVALID_RECIPE`]. Nothing is ever
    /// approximated into a supported kind.
    pub fn parse(bytes: &[u8]) -> Result<Self, ProceduralError> {
        reject_execution_keys(bytes)?;
        match crate::cinematic_composition::parse_document::<Self>(bytes) {
            Ok(definition) => Ok(definition),
            Err(error) => {
                if error.message.contains("unknown variant") {
                    Err(ProceduralError::new(
                        UNSUPPORTED_RECIPE_KIND,
                        format!("unsupported recipe kind: {}", error.message),
                    ))
                } else {
                    Err(ProceduralError::new(INVALID_RECIPE, error.message))
                }
            }
        }
    }
}

/// Keys that would declare executable behaviour instead of
/// data. The schema has no such declaration, so their presence
/// inside the parts tree is rejected outright — defence in
/// depth on top of the closed tagged enums, whose serde errors
/// alone would also refuse them.
const EXECUTION_KEYS: [&str; 6] = ["code", "script", "eval", "exec", "shell", "command"];

fn reject_execution_keys(bytes: &[u8]) -> Result<(), ProceduralError> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        // Not JSON at all: the typed parse below names the failure.
        return Ok(());
    };
    fn scan(value: &serde_json::Value) -> Option<&'static str> {
        match value {
            serde_json::Value::Object(map) => {
                for (key, nested) in map {
                    if let Some(found) = EXECUTION_KEYS.iter().find(|candidate| *candidate == key) {
                        return Some(found);
                    }
                    if let Some(found) = scan(nested) {
                        return Some(found);
                    }
                }
                None
            }
            serde_json::Value::Array(items) => items.iter().find_map(scan),
            _ => None,
        }
    }
    // Only the parts tree is scanned: parameter names elsewhere
    // (declarations, compose override keys are data, never keys
    // being executed) keep working, while an operation field
    // named like behaviour is refused before typing.
    let parts = value.get("parts");
    if let Some(found) = parts.and_then(scan) {
        return Err(ProceduralError::new(
            UNSUPPORTED_RECIPE_KIND,
            format!(
                "unsupported recipe kind: `{found}` declares behaviour, and recipes are data only"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(value: f32) -> LengthExpr {
        LengthExpr::Literal(Meter(value))
    }

    fn height_param(default: f32) -> ParamDef {
        ParamDef {
            name: "height".to_string(),
            kind: ParamKind::Length {
                min: Meter(0.5),
                max: Meter(4.0),
            },
            default: Some(ParamValue::Length(Meter(default))),
        }
    }

    fn box_recipe(parameters: Vec<ParamDef>, size: [LengthExpr; 3]) -> RecipeDef {
        RecipeDef {
            version: 1,
            description: "test recipe".to_string(),
            provenance: String::new(),
            actor: None,
            parameters,
            parts: vec![RecipeOp::Shape {
                part: "body".to_string(),
                template: ShapeTemplate::Box { size },
                placement: PlacementSpec::default(),
            }],
            anchors: Vec::new(),
        }
    }

    /// AC1: a default outside its declared range, an inverted
    /// range and an empty choice set are rejected at declaration.
    #[test]
    fn parameter_declaration_bounds_are_validated() {
        let out_of_range = height_param(9.0);
        let error = out_of_range.validate(0).unwrap_err();
        assert_eq!(error.code, INVALID_PARAMETER, "{error}");
        assert_eq!(error.path.as_deref(), Some("parameters.height"));

        let inverted = ParamDef {
            name: "height".to_string(),
            kind: ParamKind::Length {
                min: Meter(4.0),
                max: Meter(0.5),
            },
            default: None,
        };
        assert_eq!(inverted.validate(0).unwrap_err().code, INVALID_RECIPE);

        let empty_choice = ParamDef {
            name: "finish".to_string(),
            kind: ParamKind::Choice {
                options: Vec::new(),
            },
            default: None,
        };
        assert_eq!(empty_choice.validate(0).unwrap_err().code, INVALID_RECIPE);

        let recipe = box_recipe(
            vec![height_param(1.2), height_param(1.2)],
            [lit(1.0), lit(1.0), lit(1.0)],
        );
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");
        assert!(error.message.contains("twice"), "{error}");
    }

    /// AC1 (units): a length field fed by an angle parameter —
    /// and a length field fed by a count — are unit mismatches,
    /// rejected before any geometry exists.
    #[test]
    fn unit_mismatch_in_template_reference_is_rejected() {
        let angle_param = ParamDef {
            name: "tilt".to_string(),
            kind: ParamKind::Angle {
                min: Radian(-3.0),
                max: Radian(3.0),
            },
            default: Some(ParamValue::Angle(Radian(0.0))),
        };
        let recipe = box_recipe(
            vec![angle_param],
            [LengthExpr::Param("tilt".to_string()), lit(1.0), lit(1.0)],
        );
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");
        assert!(error.message.contains("meter"), "{error}");

        let count_param = ParamDef {
            name: "copies".to_string(),
            kind: ParamKind::Count { min: 1, max: 9 },
            default: Some(ParamValue::Count(2)),
        };
        let recipe = box_recipe(
            vec![count_param],
            [LengthExpr::Param("copies".to_string()), lit(1.0), lit(1.0)],
        );
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");
        assert!(error.message.contains("meter"), "{error}");
    }

    /// AC1: references to undeclared parameters are rejected.
    #[test]
    fn undeclared_parameter_reference_is_rejected() {
        let recipe = box_recipe(
            vec![],
            [LengthExpr::Param("ghost".to_string()), lit(1.0), lit(1.0)],
        );
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");
        assert!(error.message.contains("ghost"), "{error}");
    }

    /// AC1: only recipe schema version 1 is admitted.
    #[test]
    fn unknown_recipe_version_is_rejected() {
        let mut recipe = box_recipe(vec![], [lit(1.0), lit(1.0), lit(1.0)]);
        recipe.version = 2;
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, UNSUPPORTED_VERSION, "{error}");
    }

    /// AC (no code execution): unknown operation and template
    /// kinds fail the typed parse as unsupported — never as a
    /// silently approximated supported kind.
    #[test]
    fn unknown_operation_and_template_kinds_are_rejected() {
        let teleport = r#"{
            "version": 1,
            "parts": [{"teleport": {"part": "body", "to": [0, 0, 0]}}]
        }"#;
        let error = RecipeDef::parse(teleport.as_bytes()).unwrap_err();
        assert_eq!(error.code, UNSUPPORTED_RECIPE_KIND, "{error}");

        let torus = r#"{
            "version": 1,
            "parts": [{"shape": {"part": "ring", "template": {"torus": {"radius": {"literal": 1.0}}}}}]
        }"#;
        let error = RecipeDef::parse(torus.as_bytes()).unwrap_err();
        assert_eq!(error.code, UNSUPPORTED_RECIPE_KIND, "{error}");

        assert!(serde_json::from_str::<RecipeDef>(teleport).is_err());
    }

    /// AC (no code execution): behaviour fields inside the
    /// parts tree and unknown top-level fields are rejected.
    #[test]
    fn code_execution_fields_are_rejected() {
        let size = serde_json::json!([{"literal": 1.0}, {"literal": 1.0}, {"literal": 1.0}]);
        let documents = [
            serde_json::json!({
                "version": 1,
                "parts": [{"shape": {"part": "body", "code": "run()", "template": {"box": {"size": size}}}}],
            }),
            serde_json::json!({
                "version": 1,
                "parts": [{"script": {"part": "body"}}],
            }),
            serde_json::json!({
                "version": 1,
                "parts": [{"rod": {
                    "part": "leg", "eval": "x",
                    "from": [{"literal": 0.0}, {"literal": 0.0}, {"literal": 0.0}],
                    "to": [{"literal": 0.0}, {"literal": 1.0}, {"literal": 0.0}],
                    "radius": {"literal": 0.1},
                }}],
            }),
        ];
        for document in &documents {
            let bytes = serde_json::to_vec(document).unwrap();
            let error = RecipeDef::parse(&bytes).unwrap_err();
            assert_eq!(error.code, UNSUPPORTED_RECIPE_KIND, "{document}: {error}");
        }
        let smuggled = serde_json::json!({
            "version": 1,
            "script": "run()",
            "parts": [{"shape": {"part": "body", "template": {"box": {"size": size}}}}],
        });
        let error = RecipeDef::parse(&serde_json::to_vec(&smuggled).unwrap()).unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");
    }

    /// AC2 (declared bounds): duplicate part namespaces and
    /// anchors with unknown owners are rejected at declaration.
    #[test]
    fn duplicate_namespaces_and_anchor_owners_are_validated() {
        let mut recipe = box_recipe(vec![], [lit(1.0), lit(1.0), lit(1.0)]);
        recipe.parts.push(RecipeOp::Shape {
            part: "body".to_string(),
            template: ShapeTemplate::Box {
                size: [lit(2.0), lit(2.0), lit(2.0)],
            },
            placement: PlacementSpec::default(),
        });
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");

        let mut recipe = box_recipe(vec![], [lit(1.0), lit(1.0), lit(1.0)]);
        recipe.anchors.push(AnchorDef {
            name: "top".to_string(),
            at: [lit(0.0), lit(1.0), lit(0.0)],
            part: Some("ghost".to_string()),
        });
        let error = recipe.validate("test").unwrap_err();
        assert_eq!(error.code, INVALID_RECIPE, "{error}");
        assert!(error.message.contains("ghost"), "{error}");
    }

    /// AC1 (wire): the documented JSON shape parses, validates
    /// and round-trips; omitted tessellation takes SAI-069
    /// defaults.
    #[test]
    fn recipe_wire_format_round_trips_with_defaults() {
        let wire = r#"{
            "version": 1,
            "description": "Bollard",
            "provenance": "authored in tests",
            "parameters": [
                {"name": "height", "kind": {"length": {"min": 0.5, "max": 4.0}}, "default": {"length": 1.2}}
            ],
            "parts": [
                {"shape": {"part": "post", "template": {"cylinder": {"radius": {"literal": 0.3}, "height": {"param": "height"}}}}}
            ],
            "anchors": [
                {"name": "top", "at": [{"literal": 0.0}, {"param": "height"}, {"literal": 0.0}], "part": "post"}
            ]
        }"#;
        let recipe = RecipeDef::parse(wire.as_bytes()).unwrap();
        recipe.validate("bollard").unwrap();
        match &recipe.parts[0] {
            RecipeOp::Shape {
                template: ShapeTemplate::Cylinder { segments, .. },
                ..
            } => assert_eq!(*segments, CountExpr::Literal(DEFAULT_SEGMENTS)),
            other => panic!("expected the cylinder shape op, got {other:?}"),
        }
        let written = serde_json::to_string(&recipe).unwrap();
        let reread = RecipeDef::parse(written.as_bytes()).unwrap();
        assert_eq!(reread, recipe);
    }
}
