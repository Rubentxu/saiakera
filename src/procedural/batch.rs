//! Bounded native variant evaluation (SAI-151, Orbe v2.1):
//! twenty named variations of one recipe from one request.
//!
//! An author who wants twenty widths of one procedural object
//! should not send the base recipe twenty times. A
//! [`BatchRequest`] carries the recipe id and the base
//! [`Invocation`] once, plus one explicit id per delta
//! ([`VariantRequest`]: parameter overrides and an optional
//! seed). [`evaluate_batch`] is the one host operation: it
//! validates the common definition once, preflights the
//! aggregate work against the shared SAI-146 parent allowance,
//! resolves every delta through the single-recipe path
//! ([`resolve_cached`] over one shared
//! [`ResolutionCache`](super::resolve::ResolutionCache) and one
//! shared [`OperationContext`]), and publishes a bounded,
//! revision-bound summary ([`BatchReport`]). No image is
//! encoded and no per-item process is started: evaluation is
//! pure native resolution, charged per generated mesh exactly
//! as a single invocation is.
//!
//! Semantics (SAI-071 reused unchanged):
//!
//! - Each variant's identity is its SAI-071
//!   [`RecipeFingerprint`]: equal effective invocations name
//!   equal resolutions, so a batch item and the single
//!   invocation with the same recipe, parameters and seed
//!   match on fingerprint, dimensions and placement at full
//!   precision. Results are keyed by stable variant id in a
//!   `BTreeMap` and evaluated in id order, so permuting the
//!   request or the completion order cannot change the
//!   report. Duplicate ids are rejected before any work.
//! - Preflight runs before materialization: ids (valid and
//!   unique), item count, the common definition, and one
//!   atomic `calls: 1, variants: n` charge against the shared
//!   allowance. An over-allowance batch is rejected whole,
//!   charging nothing.
//! - An invalid item (for example a width outside its
//!   declared range) becomes one located per-item failure;
//!   sibling items still return usable observations and the
//!   report is marked incomplete. Retrying just that id
//!   keeps every other identity: fingerprints depend only on
//!   the effective invocation, never on batch position.
//! - Cancellation (or budget/deadline abort) is different:
//!   it returns an error naming every pending id and mints
//!   no report, so a partial batch can never be certified.
//! - Each successful observation carries a revision-bound
//!   detail handle (`sai-batch-detail/v1:<id>:<fingerprint>`).
//!   [`BatchReport::detail`] resolves it to the retained
//!   full asset, denying stale handles (same id, moved-on
//!   fingerprint — including a handle minted by another
//!   project whose recipe differs) and foreign handles
//!   (unknown id or malformed). Stored measurements are
//!   never rounded; rounding for display is the consumer's
//!   independent choice.
//! - Variants also come from a bounded product of named axes
//!   ([`expand_axes`]): the product is checked before any
//!   identity is materialized, and each identity is the
//!   deterministic join of its axis assignments, so the same
//!   axes always name the same six (or n) variants without
//!   duplicating the base recipe.
//!
//! The delta shape is parameter overrides, so the same
//! evaluator can host camera deltas later without changing
//! this contract; artistic ranking of variants stays with
//! the direction policy, never here.

use super::resolve::{
    DependencyRecord, GENERATOR_VERSION, RecipeFingerprint, ResolutionCache, ResolvedAnchor,
    ResolvedAsset, recipe_fingerprint, resolve_cached,
};
use super::schema::{
    INVALID_RECIPE, Invocation, ParamValue, ProceduralError, RecipeDef, UNKNOWN_RECIPE,
};
use crate::cinematic_composition::valid_catalog_id;
use crate::geometry::{Budget, ShapeDescriptor};
use crate::operation::{
    OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OPERATION_DEADLINE_EXCEEDED, OperationContext,
    WorkUnits,
};
use crate::scene::Meter;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// Schema identifier of a batch report summary.
pub const BATCH_SCHEMA: &str = "saiakera.procedural-batch.v1";
/// Maximum variants one batch request may name.
pub const MAX_BATCH_ITEMS: usize = 256;
/// Maximum named axes of one [`expand_axes`] product.
pub const MAX_BATCH_AXES: usize = 8;
/// Two variants claim the same explicit id; rejected before
/// any work is charged or materialized.
pub const DUPLICATE_VARIANT_ID: &str = "duplicate_variant_id";
/// A variant id is not a valid catalog identifier.
pub const INVALID_VARIANT_ID: &str = "invalid_variant_id";
/// The request names no variants, or an axis product names
/// none; an empty batch certifies nothing and is rejected.
pub const EMPTY_BATCH: &str = "empty_batch";
/// The request exceeds [`MAX_BATCH_ITEMS`] variants (an axes
/// product can prove this from its lengths alone).
pub const BATCH_LIMIT_EXCEEDED: &str = "batch_limit_exceeded";
/// The axes product overflows `usize` or the item cap;
/// detected from axis lengths before materialization.
pub const VARIANT_PRODUCT_OVERFLOW: &str = "variant_product_overflow";
/// A detail handle names a known variant whose fingerprint
/// has moved on (the recipe or the delta changed since the
/// handle was minted).
pub const STALE_DETAIL_REFERENCE: &str = "stale_detail_reference";
/// A detail handle is malformed, names no variant of this
/// report, or names a variant that produced no asset.
pub const FOREIGN_DETAIL_REFERENCE: &str = "foreign_detail_reference";

/// Prefix of every revision-bound detail handle.
const DETAIL_HANDLE_PREFIX: &str = "sai-batch-detail/v1:";

/// Batch-level failure: a rejected request, or an aborted
/// evaluation. Serialized like the other module errors
/// (`{"error": {"code", "message", "path", "pending_ids"}}`).
/// `pending_ids` is non-empty exactly when evaluation aborted
/// (cancellation, budget or deadline): those variants were
/// never attempted to completion and no report certifies
/// them. Per-item validation failures are not batch errors —
/// they travel inside the report as located item failures.
#[derive(Debug, Clone)]
pub struct BatchError {
    /// Stable code, readable without interpreting human text.
    pub code: &'static str,
    /// Explanation for the person reading the error.
    pub message: String,
    /// Path of the failing datum, like `variants[2].id`.
    pub path: Option<String>,
    /// Variant ids not completed when evaluation aborted,
    /// in stable (sorted) order; empty for request rejections.
    pub pending_ids: Vec<String>,
}

impl BatchError {
    /// Error at `path` with no pending ids (a rejection).
    pub fn at(code: &'static str, message: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
            pending_ids: Vec::new(),
        }
    }
    /// Error without a single datum path.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
            pending_ids: Vec::new(),
        }
    }
    /// Abort error naming every variant still pending.
    fn aborted(code: &'static str, message: impl Into<String>, pending_ids: Vec<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
            pending_ids,
        }
    }
    /// Whether this failure aborted a partially evaluated batch.
    pub fn is_abort(&self) -> bool {
        !self.pending_ids.is_empty()
            || matches!(
                self.code,
                OPERATION_CANCELLED | OPERATION_BUDGET_EXCEEDED | OPERATION_DEADLINE_EXCEEDED
            )
    }
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{}: {} ({})", self.code, self.message, p),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl Error for BatchError {}
impl Serialize for BatchError {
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
            pending_ids: &'a [String],
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
                pending_ids: &self.pending_ids,
            },
        }
        .serialize(serializer)
    }
}

impl From<ProceduralError> for BatchError {
    fn from(error: ProceduralError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            pending_ids: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------
// Request: one base recipe, one base invocation, named deltas.
// ---------------------------------------------------------------------

/// The small edit one variant applies to the base invocation:
/// parameter overrides plus an optional seed override. Absent
/// parameters keep their base (or declared-default) values;
/// overrides never mutate the shared definition.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantDelta {
    /// Parameter values by name; each replaces the base value
    /// of the same name for this variant only.
    #[serde(default)]
    pub parameters: BTreeMap<String, ParamValue>,
    /// Deterministic variation seed for this variant; absent
    /// keeps the base invocation's seed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
}

/// One named variant of a batch: a stable explicit id plus
/// its delta from the base invocation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VariantRequest {
    /// Stable variant identity (a catalog identifier); the
    /// report keys results by this exact text.
    pub id: String,
    /// The variant's edit over the base invocation.
    #[serde(default)]
    pub delta: VariantDelta,
}

/// One batch evaluation request: the base recipe sent once,
/// the base invocation it resolves under, and the named
/// variants. Built directly (explicit list) or through
/// [`BatchRequest::from_axes`] (named-axes product).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchRequest {
    /// Catalog id of the base recipe, sent once for the
    /// whole batch.
    pub recipe_id: String,
    /// Base invocation every delta edits.
    #[serde(default)]
    pub base: Invocation,
    /// Named variants, in authoring order. Evaluation order
    /// and report order are by id, never by this list.
    pub variants: Vec<VariantRequest>,
}

/// One named axis of a variant product: a parameter and the
/// closed list of values it ranges over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NamedAxis {
    /// Declared parameter name this axis varies.
    pub parameter: String,
    /// Values the parameter takes, in axis order.
    pub values: Vec<ParamValue>,
}

/// Deterministic tag of one axis value, used inside generated
/// variant ids: a unit letter plus the value's canonical
/// encoding (f32 bit pattern in hex for meter/radian/
/// dimensionless, decimal for counts, `b0`/`b1` for bools,
/// `choice-<option>` for choices). Equal values tag equally
/// in every language; distinct values tag distinctly.
pub fn axis_value_tag(value: &ParamValue) -> String {
    match value {
        ParamValue::Length(meter) => format!("m{:08x}", meter.0.to_bits()),
        ParamValue::Angle(radian) => format!("a{:08x}", radian.0.to_bits()),
        ParamValue::Scalar(scalar) => format!("s{:08x}", scalar.to_bits()),
        ParamValue::Count(count) => format!("c{count}"),
        ParamValue::Bool(flag) => format!("b{}", u8::from(*flag)),
        ParamValue::Choice(option) => format!("choice-{option}"),
    }
}

/// Checked product of axis lengths: `None` on overflow.
/// Computed from lengths alone, before any identity exists.
fn checked_product(lengths: &[usize]) -> Option<usize> {
    let mut product: usize = 1;
    for length in lengths {
        product = product.checked_mul(*length)?;
    }
    Some(product)
}

/// Expands a bounded product of named axes into explicit
/// variant requests. Each generated id joins its axis
/// assignments in declaration order
/// (`width-m3f19999a_height-m3ecccccd`), and each delta
/// carries exactly the axis assignments — the base recipe
/// and invocation travel once, with the caller, never per
/// variant. The product is checked from axis lengths before
/// any identity is materialized: an overflowing or over-cap
/// product is rejected whole.
pub fn expand_axes(axes: &[NamedAxis]) -> Result<Vec<VariantRequest>, BatchError> {
    if axes.is_empty() {
        return Err(BatchError::at(
            EMPTY_BATCH,
            "an axes product needs at least one named axis",
            "axes",
        ));
    }
    if axes.len() > MAX_BATCH_AXES {
        return Err(BatchError::at(
            BATCH_LIMIT_EXCEEDED,
            format!(
                "an axes product declares at most {MAX_BATCH_AXES} axes, not {}",
                axes.len()
            ),
            "axes",
        ));
    }
    let mut seen_parameters: BTreeSet<&str> = BTreeSet::new();
    let mut lengths: Vec<usize> = Vec::with_capacity(axes.len());
    for (index, axis) in axes.iter().enumerate() {
        if !valid_catalog_id(&axis.parameter) {
            return Err(BatchError::at(
                INVALID_RECIPE,
                format!(
                    "axis parameter `{}` is not a valid identifier",
                    axis.parameter
                ),
                format!("axes[{index}].parameter"),
            ));
        }
        if !seen_parameters.insert(axis.parameter.as_str()) {
            return Err(BatchError::at(
                INVALID_RECIPE,
                format!("axis parameter `{}` is declared twice", axis.parameter),
                format!("axes[{index}].parameter"),
            ));
        }
        if axis.values.is_empty() {
            return Err(BatchError::at(
                EMPTY_BATCH,
                format!("axis `{}` declares no values", axis.parameter),
                format!("axes[{index}].values"),
            ));
        }
        lengths.push(axis.values.len());
    }
    let product = checked_product(&lengths).ok_or_else(|| {
        BatchError::new(
            VARIANT_PRODUCT_OVERFLOW,
            "the axes product overflows the representable variant count",
        )
    })?;
    if product > MAX_BATCH_ITEMS {
        return Err(BatchError::at(
            VARIANT_PRODUCT_OVERFLOW,
            format!(
                "the axes product would materialize {product} variants; the maximum is {MAX_BATCH_ITEMS}"
            ),
            "axes",
        ));
    }
    // Cartesian product in axis declaration order; the
    // generated identity names every assignment, so equal
    // products always yield equal variant sets.
    let mut combos: Vec<Vec<(String, ParamValue)>> = vec![Vec::new()];
    for axis in axes {
        let mut next: Vec<Vec<(String, ParamValue)>> =
            Vec::with_capacity(combos.len() * axis.values.len());
        for combo in &combos {
            for value in &axis.values {
                let mut extended = combo.clone();
                extended.push((axis.parameter.clone(), value.clone()));
                next.push(extended);
            }
        }
        combos = next;
    }
    let mut variants: Vec<VariantRequest> = Vec::with_capacity(combos.len());
    for combo in combos {
        let id = combo
            .iter()
            .map(|(parameter, value)| format!("{parameter}-{}", axis_value_tag(value)))
            .collect::<Vec<_>>()
            .join("_");
        if !valid_catalog_id(&id) {
            return Err(BatchError::at(
                INVALID_VARIANT_ID,
                format!("generated variant id `{id}` is not a valid identifier"),
                "axes",
            ));
        }
        let parameters: BTreeMap<String, ParamValue> = combo.into_iter().collect();
        variants.push(VariantRequest {
            id,
            delta: VariantDelta {
                parameters,
                seed: None,
            },
        });
    }
    Ok(variants)
}

impl BatchRequest {
    /// Builds a batch from a bounded product of named axes
    /// over one base recipe and invocation. Rejects an
    /// overflowing product before materializing any variant.
    pub fn from_axes(
        recipe_id: impl Into<String>,
        base: Invocation,
        axes: &[NamedAxis],
    ) -> Result<Self, BatchError> {
        Ok(Self {
            recipe_id: recipe_id.into(),
            base,
            variants: expand_axes(axes)?,
        })
    }
}

// ---------------------------------------------------------------------
// Report: bounded summary, typed per-item outcomes, detail
// handles over the retained full assets.
// ---------------------------------------------------------------------

/// Bounded view of one part's resolved descriptor: every
/// dimension at full precision, except an indexed mesh,
/// whose literal buffers stay in the retained asset and are
/// summarized here by counts only.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DescriptorView {
    /// Box sides in meters.
    Box {
        /// Box sides in [x, y, z], in meters.
        size: [Meter; 3],
    },
    /// Sphere radius, tessellation counts.
    Sphere {
        /// Sphere radius in meters.
        radius: Meter,
        /// Segments around the Y axis.
        segments: u32,
        /// Polar divisions from pole to pole.
        rings: u32,
    },
    /// Capsule radius and mid-section length.
    Capsule {
        /// Radius in meters.
        radius: Meter,
        /// Cylinder mid-section length in meters.
        length: Meter,
        /// Segments around the Y axis.
        segments: u32,
        /// Polar divisions of each hemisphere.
        hemisphere_rings: u32,
    },
    /// Cylinder radius and height.
    Cylinder {
        /// Radius in meters.
        radius: Meter,
        /// Height along Y in meters.
        height: Meter,
        /// Segments around the Y axis.
        segments: u32,
    },
    /// Cone base radius and height.
    Cone {
        /// Base radius in meters.
        radius: Meter,
        /// Height along Y in meters.
        height: Meter,
        /// Segments around the Y axis.
        segments: u32,
    },
    /// Frustum end radii and height.
    Frustum {
        /// Radius at `-height/2`, in meters.
        radius_bottom: Meter,
        /// Radius at `+height/2`, in meters.
        radius_top: Meter,
        /// Height along Y in meters.
        height: Meter,
        /// Segments around the Y axis.
        segments: u32,
    },
    /// Ellipsoid semi-axes.
    Ellipsoid {
        /// Semi-axes in [x, y, z], in meters.
        radii: [Meter; 3],
        /// Segments around the Y axis.
        segments: u32,
        /// Polar divisions from pole to pole.
        rings: u32,
    },
    /// Closed radial profile turned about Y (SAI-164).
    Revolution {
        /// Profile points `[radius, y]` in meters.
        profile: Vec<[Meter; 2]>,
        /// Segments around the Y axis.
        segments: u32,
    },
    /// Bounded indexed mesh, summarized by buffer counts.
    IndexedMesh {
        /// Vertex count of the literal mesh data.
        vertices: usize,
        /// Index count of the literal mesh data.
        indices: usize,
    },
}

impl DescriptorView {
    /// The bounded view of one resolved descriptor.
    pub fn from_descriptor(descriptor: &ShapeDescriptor) -> Self {
        match descriptor {
            ShapeDescriptor::Box { size } => Self::Box { size: *size },
            ShapeDescriptor::Sphere {
                radius,
                segments,
                rings,
            } => Self::Sphere {
                radius: *radius,
                segments: *segments,
                rings: *rings,
            },
            ShapeDescriptor::Capsule {
                radius,
                length,
                segments,
                hemisphere_rings,
            } => Self::Capsule {
                radius: *radius,
                length: *length,
                segments: *segments,
                hemisphere_rings: *hemisphere_rings,
            },
            ShapeDescriptor::Cylinder {
                radius,
                height,
                segments,
            } => Self::Cylinder {
                radius: *radius,
                height: *height,
                segments: *segments,
            },
            ShapeDescriptor::Cone {
                radius,
                height,
                segments,
            } => Self::Cone {
                radius: *radius,
                height: *height,
                segments: *segments,
            },
            ShapeDescriptor::Frustum {
                radius_bottom,
                radius_top,
                height,
                segments,
            } => Self::Frustum {
                radius_bottom: *radius_bottom,
                radius_top: *radius_top,
                height: *height,
                segments: *segments,
            },
            ShapeDescriptor::Ellipsoid {
                radii,
                segments,
                rings,
            } => Self::Ellipsoid {
                radii: *radii,
                segments: *segments,
                rings: *rings,
            },
            ShapeDescriptor::Revolution { profile, segments } => Self::Revolution {
                profile: profile.clone(),
                segments: *segments,
            },
            ShapeDescriptor::IndexedMesh(data) => Self::IndexedMesh {
                vertices: data.vertices.len(),
                indices: data.indices.len(),
            },
        }
    }
}

/// One part of a variant observation: identity, descriptor
/// dimensions, placement and mesh counts — never buffers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartObservation {
    /// Stable hierarchical part id.
    pub id: String,
    /// Semantic actor of the part.
    pub actor: String,
    /// Semantic part name within the actor.
    pub part: String,
    /// Operation kind that emitted the part.
    pub kind: &'static str,
    /// Resolved descriptor dimensions at full precision;
    /// `None` for rod, extrusion and mirror parts.
    pub descriptor: Option<DescriptorView>,
    /// Placement linear part, glam columns `[column][row]`.
    pub placement_linear: [[f32; 3]; 3],
    /// Placement translation, in meters.
    pub placement_translation: [Meter; 3],
    /// Vertex count of the part mesh.
    pub vertices: usize,
    /// Triangle count of the part mesh.
    pub triangles: usize,
}

/// The usable observation of one successful variant: the
/// compact, bounded projection of its resolved asset. Every
/// number is stored unrounded, exactly as the single
/// resolution produced it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemObservation {
    /// Stable variant id.
    pub id: String,
    /// SAI-071 fingerprint of this exact resolution.
    pub fingerprint: RecipeFingerprint,
    /// Generator version of the resolution.
    pub generator_version: u32,
    /// Effective seed of the variant.
    pub seed: u64,
    /// Effective parameter values, sorted by name.
    pub parameters: super::schema::ParameterValues,
    /// Emitted parts as bounded observations, in expansion order.
    pub parts: Vec<PartObservation>,
    /// Semantic anchors in asset-root space.
    pub anchors: Vec<ResolvedAnchor>,
    /// Direct dependency instantiations with fingerprints.
    pub dependencies: Vec<DependencyRecord>,
    /// Logical vertex count of the expanded asset.
    pub vertices: u64,
    /// Logical triangle count of the expanded asset.
    pub triangles: u64,
    /// Estimated resident bytes of the resolved asset.
    pub resident_bytes: usize,
    /// Logical expansion bytes if fully materialized.
    pub expansion_bytes: usize,
    /// Whether this variant was served from the shared
    /// resolution cache instead of generating geometry.
    pub cache_hit: bool,
    /// Revision-bound handle resolving to the retained full
    /// asset through [`BatchReport::detail`].
    pub detail_handle: String,
}

/// One located per-item failure inside a report: the stable
/// code, message and datum path of the single-resolution
/// rejection, prefixed with the variant id.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemFailure {
    /// Stable error code of the rejection.
    pub code: String,
    /// Explanation of the rejection.
    pub message: String,
    /// Path of the failing datum, like
    /// `variants.mid.parameters.width`.
    pub path: Option<String>,
}

/// The outcome of one variant: a usable observation or one
/// located failure. A batch with failures is returned whole
/// (marked incomplete); only aborts (cancellation, budget,
/// deadline) withhold the report entirely.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ItemOutcome {
    /// The variant resolved; its observation is usable.
    Ok {
        /// Stable variant id.
        id: String,
        /// Bounded observation of the resolution.
        observation: ItemObservation,
    },
    /// The variant was rejected at its source datum.
    Error {
        /// Stable variant id.
        id: String,
        /// Located failure of this variant only.
        error: ItemFailure,
    },
}

impl ItemOutcome {
    /// The variant id of this outcome.
    pub fn id(&self) -> &str {
        match self {
            Self::Ok { id, .. } | Self::Error { id, .. } => id,
        }
    }
    /// The observation, when the variant succeeded.
    pub fn observation(&self) -> Option<&ItemObservation> {
        match self {
            Self::Ok { observation, .. } => Some(observation),
            Self::Error { .. } => None,
        }
    }
    /// The located failure, when the variant was rejected.
    pub fn failure(&self) -> Option<&ItemFailure> {
        match self {
            Self::Ok { .. } => None,
            Self::Error { error, .. } => Some(error),
        }
    }
}

/// Aggregate accounting of one batch evaluation: what was
/// requested, what succeeded, how many resolution-cache
/// visits were served without generating geometry, and the
/// summed logical size of the successful variants.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BatchTotals {
    /// Variants named by the request.
    pub requested: usize,
    /// Variants that resolved successfully.
    pub succeeded: usize,
    /// Variants rejected with a located failure.
    pub failed: usize,
    /// Successful variants served from the shared cache.
    pub cache_hits: usize,
    /// Resolution attempts (cache lookups) made.
    pub visits: usize,
    /// Summed estimated resident bytes of successes.
    pub resident_bytes: usize,
    /// Summed logical expansion bytes of successes.
    pub expansion_bytes: usize,
    /// Summed logical triangles of successes.
    pub triangles: u64,
    /// Summed logical vertices of successes.
    pub vertices: u64,
}

/// The bounded summary of one batch evaluation: per-variant
/// outcomes keyed by stable id, aggregate totals, and the
/// revision bindings (recipe revision, batch revision) every
/// detail handle is checked against. Full assets are retained
/// in memory for [`BatchReport::detail`] and are not part of
/// the serialized summary.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BatchReport {
    /// Schema identifier of this summary ([`BATCH_SCHEMA`]).
    pub schema: &'static str,
    /// Catalog id of the base recipe.
    pub recipe_id: String,
    /// SAI-047 revision of the base definition alone.
    pub recipe_revision: String,
    /// Generator version the variants resolved under.
    pub generator_version: u32,
    /// Revision of this exact batch: Blake3 over the recipe
    /// revision and every variant's fingerprint (or located
    /// failure), in id order. Equal batches — in any request
    /// order — revise equally.
    pub batch_revision: String,
    /// Whether every requested variant succeeded. A report
    /// with located per-item failures is usable but
    /// incomplete; it never certifies the failed variants.
    pub complete: bool,
    /// Per-variant outcomes keyed by stable id, in id order.
    pub items: BTreeMap<String, ItemOutcome>,
    /// Aggregate accounting of the evaluation.
    pub totals: BatchTotals,
    /// Retained full assets by variant id (live report only;
    /// detail handles resolve here, never through the wire).
    #[serde(skip)]
    pub assets: BTreeMap<String, ResolvedAsset>,
}

/// The revision-bound detail handle of one variant:
/// `sai-batch-detail/v1:<id>:<fingerprint>`. The fingerprint
/// binds the handle to the exact resolution it was minted
/// from — recipe definition, effective parameters, seed and
/// dependencies — so retrying a sibling or permuting the
/// request keeps it valid, while any recipe or delta change
/// makes it stale.
pub fn detail_handle(item_id: &str, fingerprint: &RecipeFingerprint) -> String {
    format!("{DETAIL_HANDLE_PREFIX}{item_id}:{fingerprint}")
}

impl BatchReport {
    /// The outcome of one variant, when named by this batch.
    pub fn item(&self, id: &str) -> Option<&ItemOutcome> {
        self.items.get(id)
    }
    /// The observation of one successful variant.
    pub fn observation(&self, id: &str) -> Option<&ItemObservation> {
        self.items.get(id).and_then(ItemOutcome::observation)
    }
    /// Resolves a detail handle to its retained full asset.
    ///
    /// Denies, with stable codes: malformed handles and
    /// handles naming no variant of this report (or a failed
    /// variant) under [`FOREIGN_DETAIL_REFERENCE`] — including
    /// handles minted by another project, whose item ids this
    /// report does not know or whose fingerprints cannot
    /// match; and handles whose fingerprint has moved on
    /// under [`STALE_DETAIL_REFERENCE`].
    pub fn detail(&self, handle: &str) -> Result<&ResolvedAsset, ProceduralError> {
        let foreign = |message: String| {
            ProceduralError::at(
                FOREIGN_DETAIL_REFERENCE,
                message,
                "detail_handle".to_string(),
            )
        };
        let Some(rest) = handle.strip_prefix(DETAIL_HANDLE_PREFIX) else {
            return Err(foreign(format!(
                "detail handle `{handle}` was not minted by a batch report"
            )));
        };
        let Some((item_id, fingerprint)) = rest.rsplit_once(':') else {
            return Err(foreign(format!(
                "detail handle `{handle}` carries no fingerprint"
            )));
        };
        let Some(outcome) = self.items.get(item_id) else {
            return Err(foreign(format!(
                "detail handle names variant `{item_id}`, which this batch does not contain"
            )));
        };
        let Some(observation) = outcome.observation() else {
            return Err(foreign(format!(
                "variant `{item_id}` produced no asset to detail"
            )));
        };
        if observation.fingerprint.as_str() != fingerprint {
            return Err(ProceduralError::at(
                STALE_DETAIL_REFERENCE,
                format!(
                    "detail handle for variant `{item_id}` names fingerprint {fingerprint}, but this batch resolved {}",
                    observation.fingerprint
                ),
                "detail_handle".to_string(),
            ));
        }
        self.assets.get(item_id).ok_or_else(|| {
            foreign(format!(
                "variant `{item_id}` has no retained asset in this report"
            ))
        })
    }
}

/// SAI-047 revision of one definition alone, computed exactly
/// as the resolver computes each asset's `recipe_revision`
/// (the same domain separator and canonical bytes), so a
/// batch report and its assets always agree.
fn definition_revision(definition: &RecipeDef) -> String {
    let bytes = serde_json::to_vec(definition).expect("recipe definition serializes");
    crate::planner::hash_document_revision(b"saiakera:procedural-recipe-def:v1", &bytes)
}

/// Frames one chunk into the batch-revision hasher
/// (length-prefixed, SAI-047 discipline).
fn frame(hasher: &mut blake3::Hasher, chunk: &[u8]) {
    hasher.update(&(chunk.len() as u64).to_le_bytes());
    hasher.update(chunk);
}

/// Revision of one batch over its recipe revision and every
/// outcome, in id order: ids, fingerprints and located
/// failures all fold in, so any content change rotates the
/// revision and permutations never do.
fn batch_revision(
    recipe_id: &str,
    recipe_revision: &str,
    generator_version: u32,
    items: &BTreeMap<String, ItemOutcome>,
) -> String {
    let mut hasher = blake3::Hasher::new();
    frame(&mut hasher, b"saiakera:procedural-batch:v1");
    frame(&mut hasher, recipe_id.as_bytes());
    frame(&mut hasher, recipe_revision.as_bytes());
    frame(&mut hasher, &generator_version.to_le_bytes());
    for (id, outcome) in items {
        frame(&mut hasher, id.as_bytes());
        match outcome {
            ItemOutcome::Ok { observation, .. } => {
                frame(&mut hasher, b"ok");
                frame(&mut hasher, observation.fingerprint.as_str().as_bytes());
            }
            ItemOutcome::Error { error, .. } => {
                frame(&mut hasher, b"error");
                frame(&mut hasher, error.code.as_bytes());
                if let Some(path) = &error.path {
                    frame(&mut hasher, path.as_bytes());
                }
            }
        }
    }
    hasher.finalize().to_hex().to_string()
}

/// The effective invocation of one variant: base parameters
/// overridden by the delta, base seed unless the delta
/// overrides it.
fn effective_invocation(base: &Invocation, delta: &VariantDelta) -> Invocation {
    let mut parameters = base.parameters.clone();
    for (name, value) in &delta.parameters {
        parameters.insert(name.clone(), value.clone());
    }
    Invocation {
        parameters,
        seed: delta.seed.unwrap_or(base.seed),
    }
}

/// Locates a single-resolution rejection inside its variant:
/// the code and message pass through unchanged; the datum
/// path gains the variant prefix (`variants.<id>.…`).
fn locate_failure(id: &str, error: &ProceduralError) -> ItemFailure {
    ItemFailure {
        code: error.code.to_string(),
        message: error.message.clone(),
        path: Some(match &error.path {
            Some(path) => format!("variants.{id}.{path}"),
            None => format!("variants.{id}"),
        }),
    }
}

/// Bounds one resolved part into its observation (no buffers
/// cross into the summary; the full mesh stays retained).
fn observe_part(part: &super::resolve::ResolvedPart) -> PartObservation {
    PartObservation {
        id: part.id.clone(),
        actor: part.actor.clone(),
        part: part.part.clone(),
        kind: part.kind,
        descriptor: part
            .descriptor
            .as_ref()
            .map(DescriptorView::from_descriptor),
        placement_linear: part.placement_linear,
        placement_translation: part.placement_translation,
        vertices: part.mesh.vertices.len(),
        triangles: part.mesh.triangles(),
    }
}

/// Evaluates one batch request as the single host operation:
/// the base recipe is looked up and validated once, the
/// aggregate work is preflighted against the shared allowance,
/// every variant's effective parameters are validated without
/// geometry, and only then are the surviving variants
/// resolved — in id order — through the shared cache and
/// context.
///
/// Returns the bounded report even when individual variants
/// fail validation or resolution (those variants carry
/// located failures and the report is incomplete). Returns
/// [`BatchError`] without a report when the request itself
/// is rejected (unknown/duplicate/oversized, over the shared
/// allowance) or when evaluation aborts (cancellation,
/// budget, deadline): the error then names every pending
/// variant id, and no partial batch is ever certified.
pub fn evaluate_batch(
    catalog: &BTreeMap<String, RecipeDef>,
    request: &BatchRequest,
    budget: &Budget,
    ctx: &OperationContext,
    cache: &mut ResolutionCache,
) -> Result<BatchReport, BatchError> {
    // Identity preflight, before any charge or geometry:
    // non-empty, within the cap, valid and unique ids.
    if request.variants.is_empty() {
        return Err(BatchError::at(
            EMPTY_BATCH,
            "a batch request names no variants",
            "variants",
        ));
    }
    if request.variants.len() > MAX_BATCH_ITEMS {
        return Err(BatchError::at(
            BATCH_LIMIT_EXCEEDED,
            format!(
                "a batch request names at most {MAX_BATCH_ITEMS} variants, not {}",
                request.variants.len()
            ),
            "variants",
        ));
    }
    let mut by_id: BTreeMap<&str, &VariantRequest> = BTreeMap::new();
    for (index, variant) in request.variants.iter().enumerate() {
        if !valid_catalog_id(&variant.id) {
            return Err(BatchError::at(
                INVALID_VARIANT_ID,
                format!("variant id `{}` is not a valid identifier", variant.id),
                format!("variants[{index}].id"),
            ));
        }
        if by_id.insert(variant.id.as_str(), variant).is_some() {
            return Err(BatchError::at(
                DUPLICATE_VARIANT_ID,
                format!("variant id `{}` is named twice", variant.id),
                format!("variants[{index}].id"),
            ));
        }
    }
    let sorted_ids: Vec<String> = by_id.keys().map(|id| (*id).to_string()).collect();

    // The common input, resolved once: the definition is
    // looked up and validated a single time for the batch.
    let definition = catalog.get(&request.recipe_id).ok_or_else(|| {
        BatchError::from(ProceduralError::at(
            UNKNOWN_RECIPE,
            format!("unknown recipe: {}", request.recipe_id),
            "recipe_id".to_string(),
        ))
    })?;
    definition
        .validate(&request.recipe_id)
        .map_err(BatchError::from)?;
    let recipe_revision = definition_revision(definition);

    // Aggregate preflight against the shared allowance: one
    // call opening `n` variants, charged whole or not at all.
    ctx.charge_work(WorkUnits {
        calls: 1,
        variants: sorted_ids.len() as u64,
        ..WorkUnits::default()
    })
    .map_err(|error| BatchError::aborted(error.code, error.message, sorted_ids.clone()))?;

    // Phase 1 — validate every effective invocation without
    // building geometry. A variant rejected here (wrong unit,
    // out of range, missing required) becomes its located
    // failure; its siblings proceed untouched.
    struct Prepared {
        id: String,
        invocation: Invocation,
        fingerprint: RecipeFingerprint,
    }
    let mut outcomes: BTreeMap<String, ItemOutcome> = BTreeMap::new();
    let mut prepared: Vec<Prepared> = Vec::new();
    for id in &sorted_ids {
        let variant = by_id[id.as_str()];
        let invocation = effective_invocation(&request.base, &variant.delta);
        match recipe_fingerprint(catalog, &request.recipe_id, &invocation, GENERATOR_VERSION) {
            Ok(fingerprint) => {
                prepared.push(Prepared {
                    id: id.clone(),
                    invocation,
                    fingerprint,
                });
            }
            Err(error) => {
                let failure = locate_failure(id, &error);
                outcomes.insert(
                    id.clone(),
                    ItemOutcome::Error {
                        id: id.clone(),
                        error: failure,
                    },
                );
            }
        }
    }

    // Phase 2 — resolve the survivors in id order through
    // the one shared cache and context. Cancellation or a
    // shared-budget abort ends the batch by error naming
    // every still-pending id; any other rejection is located
    // on its variant and evaluation continues.
    let mut assets: BTreeMap<String, ResolvedAsset> = BTreeMap::new();
    let mut totals = BatchTotals {
        requested: sorted_ids.len(),
        ..BatchTotals::default()
    };
    let abort_codes = [
        OPERATION_CANCELLED,
        OPERATION_BUDGET_EXCEEDED,
        OPERATION_DEADLINE_EXCEEDED,
    ];
    for (index, item) in prepared.iter().enumerate() {
        if let Err(error) = ctx.check() {
            // Still pending: this variant and every later one
            // (phase-1 failures already completed as outcomes).
            let pending = prepared[index..]
                .iter()
                .map(|p| p.id.clone())
                .collect::<Vec<_>>();
            return Err(BatchError::aborted(error.code, error.message, pending));
        }
        totals.visits = totals.visits.saturating_add(1);
        // Cache reuse is judged at visit time: an equal
        // sibling resolved earlier in this batch has already
        // inserted its entry, so this visit is a hit.
        let cache_hit = cache.contains(&item.fingerprint);
        match resolve_cached(
            catalog,
            &request.recipe_id,
            &item.invocation,
            budget,
            ctx,
            cache,
        ) {
            Ok(asset) => {
                debug_assert_eq!(asset.fingerprint, item.fingerprint);
                totals.succeeded = totals.succeeded.saturating_add(1);
                if cache_hit {
                    totals.cache_hits = totals.cache_hits.saturating_add(1);
                }
                totals.resident_bytes = totals
                    .resident_bytes
                    .saturating_add(asset.estimated_resident_bytes());
                totals.expansion_bytes = totals
                    .expansion_bytes
                    .saturating_add(asset.logical_expansion_bytes());
                totals.triangles = totals.triangles.saturating_add(asset.logical_triangles());
                totals.vertices = totals.vertices.saturating_add(asset.logical_vertices());
                let observation = ItemObservation {
                    id: item.id.clone(),
                    fingerprint: asset.fingerprint.clone(),
                    generator_version: asset.generator_version,
                    seed: asset.seed,
                    parameters: asset.parameters.clone(),
                    parts: asset.parts.iter().map(observe_part).collect(),
                    anchors: asset.anchors.clone(),
                    dependencies: asset.dependencies.clone(),
                    vertices: asset.logical_vertices(),
                    triangles: asset.logical_triangles(),
                    resident_bytes: asset.estimated_resident_bytes(),
                    expansion_bytes: asset.logical_expansion_bytes(),
                    cache_hit,
                    detail_handle: detail_handle(&item.id, &asset.fingerprint),
                };
                assets.insert(item.id.clone(), asset);
                outcomes.insert(
                    item.id.clone(),
                    ItemOutcome::Ok {
                        id: item.id.clone(),
                        observation,
                    },
                );
            }
            Err(error) if abort_codes.contains(&error.code) => {
                let pending = prepared[index..]
                    .iter()
                    .map(|p| p.id.clone())
                    .collect::<Vec<_>>();
                return Err(BatchError::aborted(error.code, error.message, pending));
            }
            Err(error) => {
                let failure = locate_failure(&item.id, &error);
                outcomes.insert(
                    item.id.clone(),
                    ItemOutcome::Error {
                        id: item.id.clone(),
                        error: failure,
                    },
                );
            }
        }
    }
    totals.failed = outcomes
        .values()
        .filter(|outcome| outcome.failure().is_some())
        .count();

    let complete = totals.failed == 0 && totals.succeeded == totals.requested;
    let revision = batch_revision(
        &request.recipe_id,
        &recipe_revision,
        GENERATOR_VERSION,
        &outcomes,
    );
    Ok(BatchReport {
        schema: BATCH_SCHEMA,
        recipe_id: request.recipe_id.clone(),
        recipe_revision,
        generator_version: GENERATOR_VERSION,
        batch_revision: revision,
        complete,
        items: outcomes,
        totals,
        assets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Radian;
    use crate::operation::{CancellationToken, ResourceAllowance};
    use crate::procedural::resolve::resolve;
    use crate::procedural::schema::{
        AnchorDef, LengthExpr, ParamDef, ParamKind, PlacementSpec, RecipeOp, ShapeTemplate,
    };

    fn lit(value: f32) -> LengthExpr {
        LengthExpr::Literal(Meter(value))
    }
    fn pref(name: &str) -> LengthExpr {
        LengthExpr::Param(name.to_string())
    }
    fn length_param(name: &str, min: f32, max: f32, default: f32) -> ParamDef {
        ParamDef {
            name: name.to_string(),
            kind: ParamKind::Length {
                min: Meter(min),
                max: Meter(max),
            },
            default: Some(ParamValue::Length(Meter(default))),
        }
    }

    /// One-box recipe whose width/height/depth parameters
    /// drive the descriptor, the placement offset and one
    /// anchor, so every measured surface varies with a delta.
    fn crate_box(description: &str) -> RecipeDef {
        RecipeDef {
            version: 1,
            description: description.to_string(),
            provenance: "sai151 tests".to_string(),
            actor: None,
            parameters: vec![
                length_param("width", 0.10, 2.00, 0.70),
                length_param("height", 0.10, 2.00, 0.50),
                length_param("depth", 0.10, 2.00, 0.40),
            ],
            parts: vec![RecipeOp::Shape {
                part: "crate".to_string(),
                template: ShapeTemplate::Box {
                    size: [pref("width"), pref("height"), pref("depth")],
                },
                placement: PlacementSpec {
                    offset: [lit(0.0), pref("height"), lit(0.0)],
                    ..PlacementSpec::default()
                },
            }],
            anchors: vec![AnchorDef {
                name: "front-top".to_string(),
                at: [pref("width"), pref("height"), pref("depth")],
                part: Some("crate".to_string()),
            }],
        }
    }

    fn catalog() -> BTreeMap<String, RecipeDef> {
        BTreeMap::from([("crate-box".to_string(), crate_box("Test crate"))])
    }

    fn width_delta(width: f32) -> VariantDelta {
        VariantDelta {
            parameters: BTreeMap::from([("width".to_string(), ParamValue::Length(Meter(width)))]),
            seed: None,
        }
    }

    fn variant(id: &str, width: f32) -> VariantRequest {
        VariantRequest {
            id: id.to_string(),
            delta: width_delta(width),
        }
    }

    fn request(variants: Vec<VariantRequest>) -> BatchRequest {
        BatchRequest {
            recipe_id: "crate-box".to_string(),
            base: Invocation::default(),
            variants,
        }
    }

    fn evaluate(
        catalog: &BTreeMap<String, RecipeDef>,
        request: &BatchRequest,
        ctx: &OperationContext,
        cache: &mut ResolutionCache,
    ) -> Result<BatchReport, BatchError> {
        evaluate_batch(catalog, request, &Budget::default(), ctx, cache)
    }

    fn single(
        catalog: &BTreeMap<String, RecipeDef>,
        width: f32,
    ) -> super::super::resolve::ResolvedAsset {
        let invocation = Invocation {
            parameters: BTreeMap::from([("width".to_string(), ParamValue::Length(Meter(width)))]),
            seed: 0,
        };
        resolve(catalog, "crate-box", &invocation, &Budget::default()).unwrap()
    }

    /// First check (AC1/AC2): twenty widths from 0.60 m to
    /// 0.79 m in one batch match twenty single invocations on
    /// fingerprint, parameters, descriptor dimensions,
    /// placement and anchors — one call, one variants charge.
    #[test]
    fn twenty_widths_match_twenty_singles() {
        let catalog = catalog();
        let variants: Vec<VariantRequest> = (0..20)
            .map(|i| variant(&format!("w-{:03}", 60 + i), (60 + i) as f32 / 100.0))
            .collect();
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let report = evaluate(&catalog, &request(variants), &ctx, &mut cache).unwrap();

        assert!(report.complete);
        assert_eq!(report.schema, BATCH_SCHEMA);
        assert_eq!(report.totals.requested, 20);
        assert_eq!(report.totals.succeeded, 20);
        assert_eq!(report.totals.failed, 0);
        assert_eq!(report.totals.cache_hits, 0);
        assert_eq!(report.totals.visits, 20);
        // One host operation: one call charge, twenty variants.
        let usage = ctx.usage();
        assert_eq!(usage.calls.used, 1);
        assert_eq!(usage.variants.used, 20);

        for i in 0..20 {
            let width = (60 + i) as f32 / 100.0;
            let id = format!("w-{:03}", 60 + i);
            let observation = report.observation(&id).unwrap();
            let expected = single(&catalog, width);
            assert_eq!(report.recipe_revision, expected.recipe_revision);
            assert_eq!(observation.fingerprint, expected.fingerprint, "id {id}");
            assert_eq!(observation.parameters, expected.parameters, "id {id}");
            assert_eq!(observation.seed, expected.seed);
            assert_eq!(observation.parts.len(), expected.parts.len());
            let (seen, want) = (&observation.parts[0], &expected.parts[0]);
            assert_eq!(seen.id, want.id);
            assert_eq!(
                seen.descriptor.as_ref().unwrap(),
                &DescriptorView::from_descriptor(want.descriptor.as_ref().unwrap()),
                "id {id}"
            );
            assert_eq!(seen.placement_linear, want.placement_linear, "id {id}");
            assert_eq!(
                seen.placement_translation, want.placement_translation,
                "id {id}"
            );
            assert_eq!(observation.anchors, expected.anchors, "id {id}");
            assert_eq!(observation.vertices, expected.logical_vertices());
            assert_eq!(observation.triangles, expected.logical_triangles());
            assert!(!observation.cache_hit);
            // The detail handle resolves to the single asset.
            let detail = report.detail(&observation.detail_handle).unwrap();
            assert_eq!(detail.fingerprint, expected.fingerprint);
        }
    }

    /// AC2: request order cannot change results; duplicate
    /// ids are rejected before any charge.
    #[test]
    fn permutation_is_invisible_and_duplicates_rejected_before_work() {
        let catalog = catalog();
        let forward: Vec<VariantRequest> = (0..5)
            .map(|i| variant(&format!("v{i}"), 0.60 + i as f32 * 0.05))
            .collect();
        let mut reversed = forward.clone();
        reversed.reverse();
        let ctx = OperationContext::unlimited();
        let mut cache_a = ResolutionCache::new();
        let mut cache_b = ResolutionCache::new();
        let a = evaluate(&catalog, &request(forward), &ctx, &mut cache_a).unwrap();
        let b = evaluate(&catalog, &request(reversed), &ctx, &mut cache_b).unwrap();
        assert_eq!(a.items, b.items);
        assert_eq!(a.batch_revision, b.batch_revision);
        assert_eq!(a.totals, b.totals);

        let duplicated = request(vec![variant("same", 0.6), variant("same", 0.7)]);
        let fresh_ctx = OperationContext::unlimited();
        let error = evaluate(&catalog, &duplicated, &fresh_ctx, &mut cache_a).unwrap_err();
        assert_eq!(error.code, DUPLICATE_VARIANT_ID);
        assert!(error.pending_ids.is_empty());
        assert_eq!(fresh_ctx.usage().calls.used, 0, "rejected before work");
        assert_eq!(fresh_ctx.usage().variants.used, 0);

        let invalid = request(vec![variant("not an id!", 0.6)]);
        let error = evaluate(&catalog, &invalid, &fresh_ctx, &mut cache_a).unwrap_err();
        assert_eq!(error.code, INVALID_VARIANT_ID);
    }

    /// AC3: an invalid middle width yields two usable
    /// observations and one located error; retrying just
    /// that id keeps every other identity (and handle).
    #[test]
    fn invalid_middle_width_is_located_and_retry_keeps_identities() {
        let catalog = catalog();
        let broken = request(vec![
            variant("low", 0.60),
            variant("mid", 3.00),
            variant("high", 0.80),
        ]);
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let report = evaluate(&catalog, &broken, &ctx, &mut cache).unwrap();
        assert!(!report.complete);
        assert_eq!(report.totals.succeeded, 2);
        assert_eq!(report.totals.failed, 1);
        let low_fp = report.observation("low").unwrap().fingerprint.clone();
        let high_fp = report.observation("high").unwrap().fingerprint.clone();
        let low_handle = report.observation("low").unwrap().detail_handle.clone();
        let failure = report.item("mid").unwrap().failure().unwrap();
        assert_eq!(failure.code, "invalid_parameter");
        let path = failure.path.as_deref().unwrap();
        assert!(path.contains("variants.mid"), "located path: {path}");
        assert!(path.contains("width"), "located path: {path}");

        let fixed = request(vec![
            variant("low", 0.60),
            variant("mid", 0.70),
            variant("high", 0.80),
        ]);
        let retried = evaluate(&catalog, &fixed, &ctx, &mut cache).unwrap();
        assert!(retried.complete);
        assert_eq!(retried.observation("low").unwrap().fingerprint, low_fp);
        assert_eq!(retried.observation("high").unwrap().fingerprint, high_fp);
        // The pre-retry handle still resolves: identities held.
        let detail = retried.detail(&low_handle).unwrap();
        assert_eq!(detail.fingerprint, low_fp);
    }

    /// AC3 (cancellation): a cancelled batch exposes every
    /// pending id and certifies nothing; a shared-budget
    /// abort mid-batch does the same for the remainder.
    #[test]
    fn cancellation_exposes_pending_ids_and_certifies_nothing() {
        let catalog = catalog();
        let req = request(vec![
            variant("a", 0.6),
            variant("b", 0.7),
            variant("c", 0.8),
        ]);

        let token = CancellationToken::new();
        token.cancel();
        let ctx = OperationContext::with_token_and_allowance(token, ResourceAllowance::unlimited());
        let mut cache = ResolutionCache::new();
        let error = evaluate(&catalog, &req, &ctx, &mut cache).unwrap_err();
        assert_eq!(error.code, OPERATION_CANCELLED);
        assert_eq!(error.pending_ids, ["a", "b", "c"]);
        assert!(error.is_abort());

        // Samples-only allowance of 3: the batch aborts
        // partway; pending names a proper non-empty remainder.
        let ctx = OperationContext::with_allowance(ResourceAllowance::samples_only(3));
        let many = request(
            (0..5)
                .map(|i| variant(&format!("v{i}"), 0.60 + i as f32 * 0.05))
                .collect(),
        );
        let error = evaluate(&catalog, &many, &ctx, &mut cache).unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED);
        assert!(error.is_abort());
        assert!(!error.pending_ids.is_empty() && error.pending_ids.len() < 5);
        assert!(
            error.message.contains("budget"),
            "names resource: {}",
            error.message
        );
    }

    /// AC1 (preflight): an over-allowance batch is rejected
    /// whole before any variant materializes, charging
    /// nothing (the SAI-146 whole-or-nothing charge).
    #[test]
    fn aggregate_preflight_rejects_before_work() {
        let catalog = catalog();
        let allowance = ResourceAllowance {
            variants: 2,
            ..ResourceAllowance::unlimited()
        };
        let ctx = OperationContext::with_allowance(allowance);
        let req = request(vec![
            variant("a", 0.6),
            variant("b", 0.7),
            variant("c", 0.8),
        ]);
        let mut cache = ResolutionCache::new();
        let error = evaluate(&catalog, &req, &ctx, &mut cache).unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED);
        assert_eq!(error.pending_ids, ["a", "b", "c"]);
        assert_eq!(ctx.usage().variants.used, 0, "nothing charged");
        assert_eq!(ctx.usage().calls.used, 0);
        assert!(cache.is_empty(), "nothing materialized");
    }

    /// AC1 (cache reuse): two ids with equal effective
    /// invocations share one generation; the hit is recorded.
    #[test]
    fn cache_reuse_is_recorded_per_item_and_in_totals() {
        let catalog = catalog();
        let req = request(vec![
            variant("a", 0.6),
            variant("b", 0.6),
            variant("c", 0.7),
        ]);
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let report = evaluate(&catalog, &req, &ctx, &mut cache).unwrap();
        assert!(report.complete);
        assert!(!report.observation("a").unwrap().cache_hit);
        assert!(report.observation("b").unwrap().cache_hit);
        assert!(!report.observation("c").unwrap().cache_hit);
        assert_eq!(
            report.observation("a").unwrap().fingerprint,
            report.observation("b").unwrap().fingerprint
        );
        assert_eq!(report.totals.cache_hits, 1);
        assert_eq!(report.totals.visits, 3);
        assert_eq!(
            report.totals.resident_bytes,
            report.observation("a").unwrap().resident_bytes
                + report.observation("b").unwrap().resident_bytes
                + report.observation("c").unwrap().resident_bytes
        );
    }

    /// AC4: handles resolve only the exact resolution they
    /// name. Stale (fingerprint moved, other project) and
    /// foreign (unknown/malformed/failed) are denied.
    #[test]
    fn detail_handles_deny_stale_and_foreign_references() {
        let catalog = catalog();
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let req = request(vec![variant("only", 0.6), variant("bad", 3.0)]);
        let report = evaluate(&catalog, &req, &ctx, &mut cache).unwrap();
        let handle = report.observation("only").unwrap().detail_handle.clone();
        let fingerprint = report.observation("only").unwrap().fingerprint.clone();
        assert_eq!(report.detail(&handle).unwrap().fingerprint, fingerprint);

        // Tampered fingerprint: stale.
        let mut tampered = handle.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == '0' { '1' } else { '0' });
        assert_eq!(
            report.detail(&tampered).unwrap_err().code,
            STALE_DETAIL_REFERENCE
        );
        // Unknown variant and malformed handle: foreign.
        let unknown = detail_handle("nope", &fingerprint);
        assert_eq!(
            report.detail(&unknown).unwrap_err().code,
            FOREIGN_DETAIL_REFERENCE
        );
        assert_eq!(
            report.detail("garbage").unwrap_err().code,
            FOREIGN_DETAIL_REFERENCE
        );
        // A failed variant has no asset to detail: foreign.
        let failed = detail_handle("bad", &fingerprint);
        assert_eq!(
            report.detail(&failed).unwrap_err().code,
            FOREIGN_DETAIL_REFERENCE
        );

        // Cross-project: another catalog (one description
        // word changed) resolves the same id/width to a new
        // fingerprint; the old handle is denied there.
        let foreign_catalog =
            BTreeMap::from([("crate-box".to_string(), crate_box("Other project crate"))]);
        let other = evaluate(
            &foreign_catalog,
            &request(vec![variant("only", 0.6)]),
            &ctx,
            &mut cache,
        )
        .unwrap();
        assert_ne!(other.observation("only").unwrap().fingerprint, fingerprint);
        assert_eq!(
            other.detail(&handle).unwrap_err().code,
            STALE_DETAIL_REFERENCE
        );
    }

    /// AC5: a 2 by 3 named-axes product yields six stable
    /// identities from one base recipe; overflowing products
    /// are rejected from lengths alone.
    #[test]
    fn axes_product_yields_six_stable_identities() {
        let axes = vec![
            NamedAxis {
                parameter: "width".to_string(),
                values: vec![
                    ParamValue::Length(Meter(0.60)),
                    ParamValue::Length(Meter(0.80)),
                ],
            },
            NamedAxis {
                parameter: "height".to_string(),
                values: vec![
                    ParamValue::Length(Meter(0.40)),
                    ParamValue::Length(Meter(0.50)),
                    ParamValue::Length(Meter(0.60)),
                ],
            },
        ];
        let expanded = expand_axes(&axes).unwrap();
        let ids: Vec<&str> = expanded.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "width-m3f19999a_height-m3ecccccd",
                "width-m3f19999a_height-m3f000000",
                "width-m3f19999a_height-m3f19999a",
                "width-m3f4ccccd_height-m3ecccccd",
                "width-m3f4ccccd_height-m3f000000",
                "width-m3f4ccccd_height-m3f19999a",
            ]
        );

        let catalog = catalog();
        let batch = BatchRequest::from_axes("crate-box", Invocation::default(), &axes).unwrap();
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let report = evaluate(&catalog, &batch, &ctx, &mut cache).unwrap();
        assert!(report.complete);
        assert_eq!(report.totals.succeeded, 6);
        assert_eq!(report.items.len(), 6);
        for variant in &expanded {
            let observation = report.observation(&variant.id).unwrap();
            for (name, value) in &variant.delta.parameters {
                assert_eq!(
                    observation.parameters.get(name),
                    Some(value),
                    "{}",
                    variant.id
                );
            }
        }

        // 20 x 20 = 400 > 256: rejected before materialization.
        let big_axes = vec![
            NamedAxis {
                parameter: "width".to_string(),
                values: (0..20)
                    .map(|i| ParamValue::Length(Meter(0.10 + i as f32 * 0.01)))
                    .collect(),
            },
            NamedAxis {
                parameter: "height".to_string(),
                values: (0..20)
                    .map(|i| ParamValue::Length(Meter(0.10 + i as f32 * 0.01)))
                    .collect(),
            },
        ];
        let error = expand_axes(&big_axes).unwrap_err();
        assert_eq!(error.code, VARIANT_PRODUCT_OVERFLOW);
        // The checked product itself overflows honestly.
        assert_eq!(checked_product(&[usize::MAX / 2, 4]), None);
        assert_eq!(checked_product(&[2, 3]), Some(6));
        // Duplicate axis parameter and empty axis are rejected.
        let duplicated = vec![axes[0].clone(), axes[0].clone()];
        assert!(expand_axes(&duplicated).is_err());
        let empty = vec![NamedAxis {
            parameter: "width".to_string(),
            values: Vec::new(),
        }];
        assert_eq!(expand_axes(&empty).unwrap_err().code, EMPTY_BATCH);
        // Tags are unit-stable across kinds.
        assert_eq!(axis_value_tag(&ParamValue::Angle(Radian(0.5))), "a3f000000");
        assert_eq!(axis_value_tag(&ParamValue::Scalar(0.5)), "s3f000000");
        assert_eq!(axis_value_tag(&ParamValue::Count(3)), "c3");
        assert_eq!(axis_value_tag(&ParamValue::Bool(true)), "b1");
        assert_eq!(
            axis_value_tag(&ParamValue::Choice("steel".to_string())),
            "choice-steel"
        );
    }

    /// AC4/AC1: stored measurements are never rounded, and
    /// the serialized summary is bounded — schema, items and
    /// handles, never retained mesh buffers.
    #[test]
    fn measurements_are_unrounded_and_summary_is_bounded() {
        let catalog = catalog();
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let req = request(vec![variant("w", 0.79)]);
        let report = evaluate(&catalog, &req, &ctx, &mut cache).unwrap();
        let observation = report.observation("w").unwrap();
        let ParamValue::Length(width) = observation.parameters["width"] else {
            panic!("width parameter");
        };
        // Bit-exact against the single resolution input;
        // a two-decimal display would read 0.79 but the
        // stored f32 is the full-precision value.
        assert_eq!(width.0.to_bits(), 0.79f32.to_bits());
        let expected = single(&catalog, 0.79);
        let ParamValue::Length(expected_width) = expected.parameters["width"] else {
            panic!("width parameter");
        };
        assert_eq!(width.0.to_bits(), expected_width.0.to_bits());

        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains(BATCH_SCHEMA));
        assert!(json.contains("detail_handle"));
        assert!(
            !json.contains("\"assets\""),
            "summary carries no retained assets"
        );
        // No mesh buffer array leaks into the summary.
        assert!(!json.contains("\"vertices\":[["));
    }

    /// Request-level rejections: empty and over-cap batches,
    /// unknown recipe — all before work.
    #[test]
    fn request_rejections_happen_before_work() {
        let catalog = catalog();
        let ctx = OperationContext::unlimited();
        let mut cache = ResolutionCache::new();
        let empty = request(vec![]);
        assert_eq!(
            evaluate(&catalog, &empty, &ctx, &mut cache)
                .unwrap_err()
                .code,
            EMPTY_BATCH
        );
        let oversized = request(
            (0..MAX_BATCH_ITEMS + 1)
                .map(|i| variant(&format!("v{i}"), 0.6))
                .collect(),
        );
        assert_eq!(
            evaluate(&catalog, &oversized, &ctx, &mut cache)
                .unwrap_err()
                .code,
            BATCH_LIMIT_EXCEEDED
        );
        let mut unknown = request(vec![variant("a", 0.6)]);
        unknown.recipe_id = "nope".to_string();
        assert_eq!(
            evaluate(&catalog, &unknown, &ctx, &mut cache)
                .unwrap_err()
                .code,
            UNKNOWN_RECIPE
        );
        assert_eq!(ctx.usage().calls.used, 0);
        assert!(cache.is_empty());
    }
}
