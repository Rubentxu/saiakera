//! Reproducible station concept sheet (SAI-181): three
//! palettes against two roof silhouettes, one selected
//! candidate, reopened and undone.
//!
//! An art director wants to try silhouettes and palettes
//! before spending time on a full render. This module is
//! that comparison over descriptors that already exist: the
//! installed `station` recipe ([`crate::procedural::world`],
//! SAI-074), the bounded native variant evaluator
//! ([`crate::procedural::batch`], SAI-151 over the shared
//! SAI-146 parent allowance) and the named looks
//! ([`crate::look`], SAI-170). It adds no camera search, no
//! image generator and no subjective quality score.
//!
//! One [`ConceptRequest`] sends the station base invocation
//! once plus two named axes — silhouettes (geometry deltas
//! over the roof parameter) and palettes (look plus material
//! roles, applied outside geometry). The product is checked
//! from axis lengths before any identity materializes, then
//! evaluated as one SAI-151 batch: six stable identities
//! with measured bounds ([`crate::procedural::world::asset_bounds`])
//! and zero encoded images. A palette carries no recipe
//! parameter, so the three palette copies of one silhouette
//! resolve to one geometry fingerprint and are served from
//! the shared resolution cache after the first — geometry
//! reuse is counted, not claimed. Changing the display
//! limit only bounds which rows are returned; the batch
//! always charges every concept in the product.
//!
//! Selection applies one explicit framing rule
//! ([`FRAMING_RULE_ID`]: the measured bounds extent must fit
//! the declared frame envelope), retains at most three
//! picks with at most three factual reasons each, and
//! renders at most three requested thumbnails. Thumbnails
//! are image-free references (bounds, fingerprints, detail
//! handle): this recipe encodes nothing, so `encodings`
//! stays zero by construction. When no candidate fits the
//! envelope the report is `no_match` naming the failed
//! rule — it invents no winner.
//!
//! The selected candidate returns as an editable proposal
//! ([`ConceptProposal`]) carrying its delta, palette, seed,
//! companion-asset fingerprints, material keys, one bounded
//! detail reference and the omitted count. Undo restores
//! the previous selection fingerprint exactly. Replaying a
//! proposal re-resolves the single invocation and the look
//! through the ordinary paths and compares seed, companion
//! fingerprints and material keys.

use crate::cinematic_composition::valid_catalog_id;
use crate::geometry::Budget;
use crate::look::{
    ConsumerProfile, LookRequest, material_preset, named_look, resolve_look, role_of_part,
};
use crate::operation::OperationContext;
use crate::procedural::batch::{
    BatchReport, BatchRequest, VariantDelta, VariantRequest, evaluate_batch,
};
use crate::procedural::resolve::{ResolvedAsset, resolve};
use crate::procedural::schema::{Invocation, ParamValue, ProceduralError, RecipeDef};
use crate::procedural::world::{STATION_ID, asset_bounds, standard_recipes};
use crate::scene::Meter;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Schema identifier of a concept-sheet report.
pub const CONCEPT_SCHEMA: &str = "saiakera.concept-sheet.v1";
/// Reviewed recipe id under which discovery and MCP publish
/// this sheet (SAI-156/191 pattern).
pub const RECIPE_ID: &str = "station-concept-sheet";
/// Installed descriptor this recipe binds to.
pub const DESCRIPTOR_ID: &str = STATION_ID;
/// Maximum concepts one product may materialize, proven
/// from axis lengths before expansion (the SAI-151 batch
/// cap it delegates to).
pub const MAX_CONCEPT_PRODUCT: usize = 256;
/// Maximum rows one display may return. Display bounds the
/// answer, never the charged variation work.
pub const MAX_DISPLAY_LIMIT: usize = 6;
/// Maximum retained picks (candidates with reasons).
pub const MAX_PICKS: usize = 3;
/// Maximum reasons retained per pick.
pub const MAX_REASONS: usize = 3;
/// Maximum requested thumbnails one sheet renders.
pub const MAX_THUMBNAILS: usize = 3;
/// Explicit framing rule id: a candidate fits when its
/// measured bounds extent does not exceed the declared
/// frame envelope on any axis.
pub const FRAMING_RULE_ID: &str = "fits-frame-envelope";
/// Stable code: the expected source revision moved on;
/// rejected before any expansion or charge.
pub const STALE_SOURCE: &str = "stale_source";
/// Stable code: the axes product overflows the cap;
/// detected from axis lengths before expansion.
pub const PRODUCT_OVERFLOW: &str = "variant_product_overflow";
/// Stable code: display limit outside `1..=MAX_DISPLAY_LIMIT`.
pub const INVALID_DISPLAY_LIMIT: &str = "invalid_display_limit";
/// Stable code: thumbnail request outside `0..=MAX_THUMBNAILS`.
pub const INVALID_THUMBNAILS: &str = "invalid_thumbnails";
/// Stable code: framing envelope is not finite positive meters.
pub const INVALID_FRAMING: &str = "invalid_framing";
/// Stable code: a silhouette or palette id is invalid or repeated.
pub const INVALID_AXES: &str = "invalid_concept_axes";
/// Stable code: no concept with that id on this sheet.
pub const UNKNOWN_CONCEPT: &str = "unknown_concept";
/// Stable code: projected bounds were minted under another
/// geometry fingerprint (the silhouette moved).
pub const STALE_PROJECTED_BOUNDS: &str = "stale_projected_bounds";
/// Stable code: no earlier selection stands to undo.
pub const NOTHING_TO_UNDO: &str = "nothing_to_undo";
/// Stable code: replay diverged from the proposal it replays.
pub const REPLAY_MISMATCH: &str = "replay_mismatch";

/// Refusal of a concept-sheet request or operation.
#[derive(Clone, Debug)]
pub struct ConceptError {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// Document path the refusal belongs to, when known.
    pub path: Option<String>,
    /// Bounded next step the caller may safely take.
    pub next_action: Option<String>,
}

impl ConceptError {
    fn at(
        code: &'static str,
        message: impl Into<String>,
        path: impl Into<String>,
        next_action: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            path: Some(path.into()),
            next_action: Some(next_action.into()),
        }
    }
    fn plain(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            path: None,
            next_action: None,
        }
    }
}
impl fmt::Display for ConceptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {} ({path})", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}
impl std::error::Error for ConceptError {}
impl Serialize for ConceptError {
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
            next_action: Option<&'a str>,
        }
        Body {
            error: Detail {
                code: self.code,
                message: &self.message,
                path: self.path.as_deref(),
                next_action: self.next_action.as_deref(),
            },
        }
        .serialize(serializer)
    }
}
impl From<crate::procedural::BatchError> for ConceptError {
    fn from(error: crate::procedural::BatchError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}
impl From<ProceduralError> for ConceptError {
    fn from(error: ProceduralError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            path: error.path,
            next_action: None,
        }
    }
}
impl From<crate::look::LookError> for ConceptError {
    fn from(error: crate::look::LookError) -> Self {
        Self {
            code: "invalid_palette",
            message: error.to_string(),
            path: None,
            next_action: Some(format!(
                "permitted corrections: {}",
                error.permitted.join(", ")
            )),
        }
    }
}

// ---------------------------------------------------------------------
// Installed axes: two roof silhouettes, three palettes.
// ---------------------------------------------------------------------

/// One roof silhouette: a named geometry delta over the
/// station base invocation. Only the roof parameter moves,
/// so a silhouette edit is exactly what rotates the
/// geometry fingerprint and invalidates projected bounds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SilhouetteSpec {
    /// Stable silhouette identity (`flat-canopy`).
    pub id: String,
    /// Parameter overrides over the base invocation.
    #[serde(default)]
    pub parameters: BTreeMap<String, ParamValue>,
}

/// One palette: a named look plus material-role assignments
/// applied outside geometry. Switching palette alone never
/// regenerates geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaletteSpec {
    /// Stable palette identity (`wet-night`).
    pub id: String,
    /// Named look resolved for this palette (`dusk`, …).
    pub look: String,
    /// Role -> material catalog id (`platform`, `structure`,
    /// `lamp`, `prop`, `default`).
    pub materials: BTreeMap<String, String>,
}

/// The two named axes of one sheet: silhouettes against
/// palettes. Their product names the concepts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConceptAxes {
    /// Roof silhouettes, in declaration order.
    pub silhouettes: Vec<SilhouetteSpec>,
    /// Palettes, in declaration order.
    pub palettes: Vec<PaletteSpec>,
}

fn role_materials(look_id: &str) -> BTreeMap<String, String> {
    named_look(look_id)
        .map(|descriptor| descriptor.materials)
        .unwrap_or_default()
}

/// The installed palettes: the two shipped looks verbatim,
/// plus one painted variant over the same `dusk` lighting
/// composed only from catalog materials. The third palette
/// proves palette-only reuse with distinct material keys;
/// no new look descriptor is registered.
pub fn installed_palettes() -> Vec<PaletteSpec> {
    vec![
        PaletteSpec {
            id: "dusk".to_string(),
            look: "dusk".to_string(),
            materials: role_materials("dusk"),
        },
        PaletteSpec {
            id: "wet-night".to_string(),
            look: "wet-night".to_string(),
            materials: role_materials("wet-night"),
        },
        PaletteSpec {
            id: "dusk-painted".to_string(),
            look: "dusk".to_string(),
            materials: BTreeMap::from([
                ("platform".to_string(), "concrete".to_string()),
                ("structure".to_string(), "painted-metal".to_string()),
                ("lamp".to_string(), "beacon-amber".to_string()),
                ("prop".to_string(), "steel".to_string()),
                ("default".to_string(), "default".to_string()),
            ]),
        },
    ]
}

/// The installed silhouettes: the authored flat canopy and
/// one raised roof, differing only in `canopy_y` (meters,
/// inside the station recipe's declared `2.8..=6.0` range).
pub fn installed_silhouettes() -> Vec<SilhouetteSpec> {
    let canopy = |id: &str, y: f32| SilhouetteSpec {
        id: id.to_string(),
        parameters: BTreeMap::from([("canopy_y".to_string(), ParamValue::Length(Meter(y)))]),
    };
    vec![canopy("flat-canopy", 3.85), canopy("raised-canopy", 5.50)]
}

/// The installed axes of the reviewed recipe: two
/// silhouettes against three palettes — six concepts.
pub fn installed_axes() -> ConceptAxes {
    ConceptAxes {
        silhouettes: installed_silhouettes(),
        palettes: installed_palettes(),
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

impl ConceptAxes {
    /// Concept count of this product, proven from axis
    /// lengths. An overflowing or over-cap product is
    /// rejected here, before expansion or any charge.
    pub fn product_len(&self) -> Result<usize, ConceptError> {
        if self.silhouettes.is_empty() || self.palettes.is_empty() {
            return Err(ConceptError::at(
                INVALID_AXES,
                "a concept sheet needs at least one silhouette and one palette",
                "axes",
                "name silhouettes and palettes; the installed recipe sends two against three",
            ));
        }
        let product =
            checked_product(&[self.silhouettes.len(), self.palettes.len()]).ok_or_else(|| {
                ConceptError::plain(
                    PRODUCT_OVERFLOW,
                    "the axes product overflows the representable concept count",
                )
            })?;
        if product > MAX_CONCEPT_PRODUCT {
            return Err(ConceptError::at(
                PRODUCT_OVERFLOW,
                format!(
                    "the axes product would materialize {product} concepts; the maximum is {MAX_CONCEPT_PRODUCT}"
                ),
                "axes",
                "narrow an axis and retry; no concept was materialized",
            ));
        }
        Ok(product)
    }

    fn validate_ids(&self) -> Result<(), ConceptError> {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (index, silhouette) in self.silhouettes.iter().enumerate() {
            if !valid_catalog_id(&silhouette.id) || !seen.insert(silhouette.id.as_str()) {
                return Err(ConceptError::at(
                    INVALID_AXES,
                    format!(
                        "silhouette id `{}` is invalid or named twice",
                        silhouette.id
                    ),
                    format!("axes.silhouettes[{index}].id"),
                    "use distinct catalog identifiers",
                ));
            }
        }
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (index, palette) in self.palettes.iter().enumerate() {
            if !valid_catalog_id(&palette.id) || !seen.insert(palette.id.as_str()) {
                return Err(ConceptError::at(
                    INVALID_AXES,
                    format!("palette id `{}` is invalid or named twice", palette.id),
                    format!("axes.palettes[{index}].id"),
                    "use distinct catalog identifiers",
                ));
            }
            if named_look(&palette.look).is_err() {
                return Err(ConceptError::at(
                    INVALID_AXES,
                    format!(
                        "palette `{}` names unknown look `{}`",
                        palette.id, palette.look
                    ),
                    format!("axes.palettes[{index}].look"),
                    "name a shipped look (dusk, wet-night)",
                ));
            }
            for material in palette.materials.values() {
                if material_preset(material).is_none() {
                    return Err(ConceptError::at(
                        INVALID_AXES,
                        format!(
                            "palette `{}` assigns unknown material `{material}`",
                            palette.id
                        ),
                        format!("axes.palettes[{index}].materials"),
                        "assign catalog materials only (concrete, painted-metal, steel, wet-concrete, wet-steel, beacon-amber, water, default)",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Stable identity of one concept: silhouette and
    /// palette joined in that order. Equal axes name equal
    /// identities in any declaration order.
    pub fn concept_id(silhouette_id: &str, palette_id: &str) -> String {
        format!("{silhouette_id}-{palette_id}")
    }
}

// ---------------------------------------------------------------------
// Request, framing rule, measured bounds.
// ---------------------------------------------------------------------

/// Explicit framing envelope: a concept fits when its
/// measured bounds extent does not exceed `max_size_m` on
/// any axis. No camera is searched; the envelope is the
/// whole rule, declared before evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FramingRule {
    /// Rule identity ([`FRAMING_RULE_ID`]).
    pub id: String,
    /// Maximum bounds extent per axis `[x, y, z]`, meters.
    pub max_size_m: [f32; 3],
}

impl Default for FramingRule {
    fn default() -> Self {
        Self {
            id: FRAMING_RULE_ID.to_string(),
            // The authored station envelope: a 24 m platform
            // under a 6 m roof inside 30 x 7 x 8 m.
            max_size_m: [30.0, 7.0, 8.0],
        }
    }
}

impl FramingRule {
    fn validate(&self) -> Result<(), ConceptError> {
        if self.id != FRAMING_RULE_ID {
            return Err(ConceptError::at(
                INVALID_FRAMING,
                format!("unknown framing rule `{}`", self.id),
                "framing.id",
                format!("the explicit rule is {FRAMING_RULE_ID}"),
            ));
        }
        if !self.max_size_m.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Err(ConceptError::at(
                INVALID_FRAMING,
                "framing envelope must be finite positive meters per axis",
                "framing.max_size_m",
                "send positive finite [x, y, z] extents in meters",
            ));
        }
        Ok(())
    }

    /// Whether measured bounds fit this envelope.
    pub fn fits(&self, bounds: &MeasuredBounds) -> bool {
        let size = bounds.size();
        size.iter()
            .zip(self.max_size_m.iter())
            .all(|(extent, cap)| *extent <= *cap)
    }
}

/// Measured axis-aligned bounds of one concept, bound to
/// the geometry fingerprint that produced them. A bounds
/// value minted under another fingerprint is stale and is
/// denied instead of reused after a silhouette edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeasuredBounds {
    /// Minimum corner `[x, y, z]`, meters, asset-root space.
    pub min: [f32; 3],
    /// Maximum corner `[x, y, z]`, meters, asset-root space.
    pub max: [f32; 3],
    /// Geometry fingerprint these bounds were measured from.
    pub geometry_fingerprint: String,
}

impl MeasuredBounds {
    /// Bounds extent per axis `[x, y, z]`, meters.
    pub fn size(&self) -> [f32; 3] {
        [
            self.max[0] - self.min[0],
            self.max[1] - self.min[1],
            self.max[2] - self.min[2],
        ]
    }
}

/// One concept-sheet request: the station base seed, the
/// two named axes, the framing envelope, the display limit,
/// the thumbnail request and the expected source revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConceptRequest {
    /// Deterministic variation seed of the base invocation.
    #[serde(default)]
    pub seed: u64,
    /// Silhouettes against palettes; default: installed axes.
    #[serde(default)]
    pub axes: ConceptAxes,
    /// Explicit framing envelope; default: the station envelope.
    #[serde(default)]
    pub framing: FramingRule,
    /// Rows returned, `1..=MAX_DISPLAY_LIMIT`; default 6.
    /// Never reduces charged variation work.
    #[serde(default = "default_display_limit")]
    pub display_limit: usize,
    /// Image-free thumbnails requested, `0..=MAX_THUMBNAILS`.
    #[serde(default)]
    pub thumbnails: usize,
    /// Source revision the caller expects; a mismatch is
    /// refused stale before expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_source_revision: Option<String>,
}

fn default_display_limit() -> usize {
    MAX_DISPLAY_LIMIT
}

impl Default for ConceptRequest {
    /// The installed recipe form at seed 0: installed axes,
    /// default envelope, full display, no thumbnails.
    fn default() -> Self {
        Self {
            seed: 0,
            axes: installed_axes(),
            framing: FramingRule::default(),
            display_limit: MAX_DISPLAY_LIMIT,
            thumbnails: 0,
            expected_source_revision: None,
        }
    }
}

impl ConceptRequest {
    /// The installed recipe at one seed.
    pub fn installed(seed: u64) -> Self {
        Self {
            seed,
            ..Self::default()
        }
    }

    fn validate_scalars(&self) -> Result<(), ConceptError> {
        if self.display_limit == 0 || self.display_limit > MAX_DISPLAY_LIMIT {
            return Err(ConceptError::at(
                INVALID_DISPLAY_LIMIT,
                format!(
                    "display limit {} is outside 1..={MAX_DISPLAY_LIMIT}",
                    self.display_limit
                ),
                "display_limit",
                format!(
                    "send 1..={MAX_DISPLAY_LIMIT}; evaluation charges the full product either way"
                ),
            ));
        }
        if self.thumbnails > MAX_THUMBNAILS {
            return Err(ConceptError::at(
                INVALID_THUMBNAILS,
                format!(
                    "thumbnail request {} exceeds the {MAX_THUMBNAILS} this sheet renders",
                    self.thumbnails
                ),
                "thumbnails",
                format!("request 0..={MAX_THUMBNAILS} image-free thumbnails"),
            ));
        }
        self.framing.validate()
    }
}

impl Default for ConceptAxes {
    /// The installed axes (two silhouettes, three palettes).
    fn default() -> Self {
        installed_axes()
    }
}

// ---------------------------------------------------------------------
// Report rows, picks, thumbnails, counters, proposal.
// ---------------------------------------------------------------------

/// One companion-asset instantiation fingerprint, mirrored
/// from the SAI-071 dependency record so proposals are
/// plain editable data on every surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompanionRecord {
    /// Qualified namespace path of the instantiation.
    pub namespace: String,
    /// Catalog id of the composed recipe.
    pub recipe_id: String,
    /// Fingerprint of that instantiation.
    pub fingerprint: String,
}

impl From<&crate::procedural::resolve::DependencyRecord> for CompanionRecord {
    fn from(record: &crate::procedural::resolve::DependencyRecord) -> Self {
        Self {
            namespace: record.namespace.clone(),
            recipe_id: record.recipe_id.clone(),
            fingerprint: record.fingerprint.to_string(),
        }
    }
}

fn companion_records(
    records: &[crate::procedural::resolve::DependencyRecord],
) -> Vec<CompanionRecord> {
    records.iter().map(CompanionRecord::from).collect()
}

/// One evaluated concept: stable identity, measured bounds,
/// geometry and look fingerprints, seed, companion-asset
/// fingerprints, material keys per part, cache provenance
/// and the framing verdict with its factual reasons.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConceptCandidate {
    /// Stable concept identity (`flat-canopy-dusk`).
    pub concept_id: String,
    /// Silhouette axis value.
    pub silhouette: String,
    /// Palette axis value.
    pub palette: String,
    /// SAI-071 geometry fingerprint of this concept.
    pub geometry_fingerprint: String,
    /// SAI-170 look fingerprint of this concept.
    pub look_fingerprint: String,
    /// Effective seed of the resolution.
    pub seed: u64,
    /// Companion-asset fingerprints (namespace, recipe, fingerprint).
    pub companions: Vec<CompanionRecord>,
    /// Effective material catalog id per part id.
    pub material_keys: BTreeMap<String, String>,
    /// Measured bounds bound to the geometry fingerprint.
    pub bounds: Option<MeasuredBounds>,
    /// Whether geometry came from the shared cache (a
    /// palette copy of an already resolved silhouette).
    pub cache_hit: bool,
    /// Bounded detail reference reopening the retained asset.
    pub reference: String,
    /// Whether the measured bounds fit the framing envelope.
    pub fits_frame: bool,
    /// Factual reasons, at most [`MAX_REASONS`].
    pub reasons: Vec<String>,
}

/// One retained pick: the concept, why it was retained
/// (at most [`MAX_REASONS`] factual reasons) and its
/// bounded reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConceptPick {
    /// Stable concept identity.
    pub concept_id: String,
    /// Factual retention reasons, at most three.
    pub reasons: Vec<String>,
    /// Bounded detail reference of the picked concept.
    pub reference: String,
}

/// One rendered thumbnail: an image-free reference carrying
/// bounds and fingerprints. No image bytes exist; the
/// `encodings` counter stays zero by construction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConceptThumbnail {
    /// Stable concept identity.
    pub concept_id: String,
    /// Measured bounds of the thumbnail concept.
    pub bounds: MeasuredBounds,
    /// Geometry fingerprint of the thumbnail concept.
    pub geometry_fingerprint: String,
    /// Look fingerprint of the thumbnail concept.
    pub look_fingerprint: String,
    /// Bounded detail reference of the thumbnail concept.
    pub reference: String,
    /// Always false: thumbnails encode no image.
    pub encoded: bool,
}

/// Work accounting of one sheet evaluation, counted apart:
/// charged variation work (independent of display), cache
/// reuse, generations actually built and encodings (zero).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConceptCounters {
    /// Concepts in the full axes product.
    pub concepts: usize,
    /// Variation work charged to the shared allowance:
    /// always the full product, never the display limit.
    pub charged_variants: usize,
    /// Successful concepts served from the resolution cache.
    pub cache_hits: usize,
    /// Geometries actually generated (successes minus hits).
    pub generations: usize,
    /// Resolution attempts over the shared cache.
    pub visits: usize,
    /// Thumbnails rendered (image-free references).
    pub thumbnails_rendered: usize,
    /// Images encoded. Always zero on this recipe.
    pub encodings: usize,
}

/// Bounded summary of one concept-sheet evaluation.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConceptSheetReport {
    /// Schema identifier ([`CONCEPT_SCHEMA`]).
    pub schema: &'static str,
    /// Reviewed recipe id.
    pub recipe_id: &'static str,
    /// Revision of the station source definition.
    pub source_revision: String,
    /// Revision of this exact sheet: batch revision folded
    /// with palettes, framing and seed, in identity order.
    pub sheet_revision: String,
    /// `selected` when at least one pick fits, else
    /// `no_match` naming the failed rule — never a winner.
    pub status: &'static str,
    /// Whether every concept resolved successfully.
    pub complete: bool,
    /// All evaluated candidates in identity order.
    pub candidates: Vec<ConceptCandidate>,
    /// Rows the display limit returns (a prefix of candidates).
    pub displayed_count: usize,
    /// Concepts evaluated but omitted from display.
    pub omitted_count: usize,
    /// Retained picks: at most three fitting candidates.
    pub picks: Vec<ConceptPick>,
    /// Rendered image-free thumbnails: at most three.
    pub thumbnails: Vec<ConceptThumbnail>,
    /// Failed framing rule id when `status` is `no_match`.
    pub failed_rule: Option<String>,
    /// Missing capability when a requested capability is
    /// absent (for example thumbnails with no pick); the
    /// failed rule is reported instead of inventing support.
    pub missing_capability: Option<String>,
    /// Work counters, counted apart.
    pub counters: ConceptCounters,
}

/// The selected delta as an editable proposal: geometry
/// delta and palette over the base seed, companion
/// fingerprints, material keys, one bounded reference and
/// the omitted count. Editing `delta` or `palette` and
/// replaying ([`replay_selected`]) yields the edited
/// concept; nothing here approves or writes anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConceptProposal {
    /// Stable concept identity selected.
    pub concept_id: String,
    /// Silhouette axis value.
    pub silhouette: String,
    /// Palette axis value.
    pub palette: String,
    /// Editable geometry delta over the base invocation.
    pub delta: VariantDelta,
    /// Base seed of the selection.
    pub seed: u64,
    /// Geometry fingerprint of the selection.
    pub geometry_fingerprint: String,
    /// Look fingerprint of the selection.
    pub look_fingerprint: String,
    /// Combined selection fingerprint (geometry + look +
    /// seed); undo restores the previous value exactly.
    pub fingerprint: String,
    /// Companion-asset fingerprints at selection time.
    pub companions: Vec<CompanionRecord>,
    /// Effective material catalog id per part id.
    pub material_keys: BTreeMap<String, String>,
    /// Bounded detail reference reopening the retained asset.
    pub reference: String,
    /// Concepts evaluated but omitted from display.
    pub omitted_count: usize,
}

/// Proof that replaying a proposal reproduced it: same
/// seed, same companion fingerprints, same material keys.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReplayProof {
    /// Concept identity replayed.
    pub concept_id: String,
    /// Seed replayed and reproduced.
    pub seed: u64,
    /// Geometry fingerprint reproduced.
    pub geometry_fingerprint: String,
    /// Look fingerprint reproduced.
    pub look_fingerprint: String,
    /// Companion fingerprints reproduced, in order.
    pub companions: Vec<CompanionRecord>,
    /// Material keys reproduced.
    pub material_keys: BTreeMap<String, String>,
}

// ---------------------------------------------------------------------
// Catalog, revisions, hashing.
// ---------------------------------------------------------------------

/// The installed standard catalog as an id-to-definition
/// map (station plus its composed bench companion).
pub fn station_catalog() -> BTreeMap<String, RecipeDef> {
    standard_recipes()
        .into_iter()
        .map(|(_, id, definition)| (id.to_string(), definition))
        .collect()
}

/// SAI-047 revision of the station definition alone,
/// computed exactly as the resolver computes each asset's
/// `recipe_revision`, so a sheet and its assets agree.
pub fn source_revision(catalog: &BTreeMap<String, RecipeDef>) -> Result<String, ConceptError> {
    let definition = catalog.get(STATION_ID).ok_or_else(|| {
        ConceptError::plain(
            crate::procedural::schema::UNKNOWN_RECIPE,
            format!("unknown recipe: {STATION_ID}"),
        )
    })?;
    let bytes = serde_json::to_vec(definition).expect("recipe definition serializes");
    Ok(crate::planner::hash_document_revision(
        b"saiakera:procedural-recipe-def:v1",
        &bytes,
    ))
}

fn frame(hasher: &mut blake3::Hasher, chunk: &[u8]) {
    hasher.update(&(chunk.len() as u64).to_le_bytes());
    hasher.update(chunk);
}

/// Combined selection fingerprint: geometry, look and seed
/// folded in that order. Undo restores this value exactly
/// because proposals store it, never recompute a guess.
fn selection_fingerprint(geometry_fingerprint: &str, look_fingerprint: &str, seed: u64) -> String {
    let mut hasher = blake3::Hasher::new();
    frame(&mut hasher, b"saiakera:concept-selection:v1");
    frame(&mut hasher, geometry_fingerprint.as_bytes());
    frame(&mut hasher, look_fingerprint.as_bytes());
    frame(&mut hasher, &seed.to_le_bytes());
    hasher.finalize().to_hex().to_string()
}

/// Sheet revision over the batch revision, palette looks,
/// framing envelope and seed, in candidate identity order.
fn sheet_revision(
    batch_revision: &str,
    palettes: &BTreeMap<String, PaletteSpec>,
    candidates: &[ConceptCandidate],
    framing: &FramingRule,
    seed: u64,
) -> String {
    let mut hasher = blake3::Hasher::new();
    frame(&mut hasher, b"saiakera:concept-sheet:v1");
    frame(&mut hasher, batch_revision.as_bytes());
    frame(&mut hasher, &seed.to_le_bytes());
    frame(&mut hasher, framing.id.as_bytes());
    for extent in framing.max_size_m {
        frame(&mut hasher, &extent.to_bits().to_le_bytes());
    }
    for (palette_id, palette) in palettes {
        frame(&mut hasher, palette_id.as_bytes());
        frame(&mut hasher, palette.look.as_bytes());
        for (role, material) in &palette.materials {
            frame(&mut hasher, role.as_bytes());
            frame(&mut hasher, material.as_bytes());
        }
    }
    for candidate in candidates {
        frame(&mut hasher, candidate.concept_id.as_bytes());
        frame(&mut hasher, candidate.geometry_fingerprint.as_bytes());
        frame(&mut hasher, candidate.look_fingerprint.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Effective material assignments of one palette over one
/// asset's parts: role defaults assigned per part id.
fn palette_assignments(palette: &PaletteSpec, part_ids: &[String]) -> BTreeMap<String, String> {
    part_ids
        .iter()
        .map(|part| {
            let role = role_of_part(part);
            let material = palette
                .materials
                .get(role)
                .or_else(|| palette.materials.get("default"))
                .cloned()
                .unwrap_or_else(|| "default".to_string());
            (part.clone(), material)
        })
        .collect()
}

/// Resolves one palette over one retained asset: material
/// keys per part and the look fingerprint. Pure reading of
/// part and anchor names; the asset never moves.
fn resolve_palette(
    palette: &PaletteSpec,
    asset: &ResolvedAsset,
    seed: u64,
) -> Result<(String, BTreeMap<String, String>), ConceptError> {
    let part_ids: Vec<String> = asset.parts.iter().map(|part| part.id.clone()).collect();
    let anchor_names: Vec<String> = asset.anchors.iter().map(|a| a.name.clone()).collect();
    let request = LookRequest {
        seed,
        material_assignments: palette_assignments(palette, &part_ids),
        ..LookRequest::default()
    };
    let resolved = resolve_look(
        &palette.look,
        &request,
        &part_ids,
        &anchor_names,
        ConsumerProfile::PortableCpu,
    )?;
    let keys = resolved
        .materials
        .iter()
        .map(|(part, material)| (part.clone(), material.id.to_string()))
        .collect();
    Ok((resolved.fingerprint, keys))
}

/// Factual reasons of one candidate, capped at three.
/// Fitting rows name the rule, the measured bounds and the
/// geometry provenance; a row that exceeds the envelope
/// names only the failure.
fn candidate_reasons(fits: bool, has_bounds: bool, cache_hit: bool) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    if fits {
        reasons.push(FRAMING_RULE_ID.to_string());
        if has_bounds {
            reasons.push("bounds-measured".to_string());
        }
        reasons.push(
            if cache_hit {
                "geometry-reused"
            } else {
                "geometry-generated"
            }
            .to_string(),
        );
    } else if has_bounds {
        reasons.push("exceeds-frame-envelope".to_string());
    } else {
        reasons.push("bounds-unavailable".to_string());
    }
    reasons.truncate(MAX_REASONS);
    reasons
}

// ---------------------------------------------------------------------
// Session: build, select, undo, reopen, bounds, replay.
// ---------------------------------------------------------------------

/// One evaluated sheet plus its retained batch and its
/// selection history. Selection is reversible in-session:
/// `select` pushes the previous proposal, `undo` restores
/// its fingerprint exactly. Nothing here writes, approves
/// or encodes; reopening a reference is a pure read.
#[derive(Clone, Debug)]
pub struct ConceptSheetSession {
    report: ConceptSheetReport,
    batch: BatchReport,
    axes: ConceptAxes,
    current: Option<ConceptProposal>,
    history: Vec<ConceptProposal>,
}

impl ConceptSheetSession {
    /// Evaluates one request as one SAI-151 batch over the
    /// station base. Validation order proves the refusals
    /// before work: scalars, stale source, axes product
    /// (from lengths), axis identities — then one batch
    /// charging the full product regardless of display.
    pub fn build(
        catalog: &BTreeMap<String, RecipeDef>,
        request: &ConceptRequest,
        budget: &Budget,
        ctx: &OperationContext,
        cache: &mut crate::procedural::resolve::ResolutionCache,
    ) -> Result<Self, ConceptError> {
        request.validate_scalars()?;
        let source = source_revision(catalog)?;
        if let Some(expected) = &request.expected_source_revision
            && expected != &source
        {
            return Err(ConceptError::at(
                STALE_SOURCE,
                format!("expected source revision {expected} but the station source is {source}"),
                "expected_source_revision",
                "describe the recipe again and retry against the current source revision",
            ));
        }
        let total = request.axes.product_len()?;
        request.axes.validate_ids()?;

        // One batch: the base invocation travels once; each
        // concept delta carries only its silhouette (a
        // palette is not a recipe parameter, so palette
        // copies share one fingerprint and reuse geometry).
        let mut variants: Vec<VariantRequest> = Vec::with_capacity(total);
        let mut by_concept: BTreeMap<String, (String, String)> = BTreeMap::new();
        for silhouette in &request.axes.silhouettes {
            for palette in &request.axes.palettes {
                let concept_id = ConceptAxes::concept_id(&silhouette.id, &palette.id);
                if !valid_catalog_id(&concept_id) {
                    return Err(ConceptError::at(
                        INVALID_AXES,
                        format!("generated concept id `{concept_id}` is not a valid identifier"),
                        "axes",
                        "use silhouette and palette ids whose join is a catalog identifier",
                    ));
                }
                by_concept.insert(
                    concept_id.clone(),
                    (silhouette.id.clone(), palette.id.clone()),
                );
                variants.push(VariantRequest {
                    id: concept_id,
                    delta: VariantDelta {
                        parameters: silhouette.parameters.clone(),
                        seed: None,
                    },
                });
            }
        }
        let palettes: BTreeMap<String, PaletteSpec> = request
            .axes
            .palettes
            .iter()
            .map(|palette| (palette.id.clone(), palette.clone()))
            .collect();
        let batch_request = BatchRequest {
            recipe_id: STATION_ID.to_string(),
            base: Invocation {
                parameters: BTreeMap::new(),
                seed: request.seed,
            },
            variants,
        };
        let batch = evaluate_batch(catalog, &batch_request, budget, ctx, cache)?;

        let mut candidates: Vec<ConceptCandidate> = Vec::with_capacity(total);
        for (concept_id, (silhouette_id, palette_id)) in &by_concept {
            let Some(observation) = batch.observation(concept_id) else {
                // A located batch failure: the concept is
                // absent, never fabricated. The batch error
                // code travels as the reason.
                let code = batch
                    .item(concept_id)
                    .and_then(|item| item.failure())
                    .map(|failure| failure.code.clone())
                    .unwrap_or_else(|| "bounds-unavailable".to_string());
                candidates.push(ConceptCandidate {
                    concept_id: concept_id.clone(),
                    silhouette: silhouette_id.clone(),
                    palette: palette_id.clone(),
                    geometry_fingerprint: String::new(),
                    look_fingerprint: String::new(),
                    seed: request.seed,
                    companions: Vec::new(),
                    material_keys: BTreeMap::new(),
                    bounds: None,
                    cache_hit: false,
                    reference: String::new(),
                    fits_frame: false,
                    reasons: vec![code],
                });
                continue;
            };
            let asset = batch.detail(&observation.detail_handle)?;
            let palette = &palettes[palette_id.as_str()];
            let (look_fingerprint, material_keys) =
                resolve_palette(palette, asset, observation.seed)?;
            let bounds = asset_bounds(asset).map(|(min, max)| MeasuredBounds {
                min,
                max,
                geometry_fingerprint: observation.fingerprint.to_string(),
            });
            let fits = bounds
                .as_ref()
                .is_some_and(|measured| request.framing.fits(measured));
            candidates.push(ConceptCandidate {
                concept_id: concept_id.clone(),
                silhouette: silhouette_id.clone(),
                palette: palette_id.clone(),
                geometry_fingerprint: observation.fingerprint.to_string(),
                look_fingerprint,
                seed: observation.seed,
                companions: companion_records(&observation.dependencies),
                material_keys,
                bounds: bounds.clone(),
                cache_hit: observation.cache_hit,
                reference: observation.detail_handle.clone(),
                fits_frame: fits,
                reasons: candidate_reasons(fits, bounds.is_some(), observation.cache_hit),
            });
        }
        candidates.sort_by(|a, b| a.concept_id.cmp(&b.concept_id));
        let displayed_count = request.display_limit.min(candidates.len());
        let omitted_count = candidates.len() - displayed_count;

        let picks: Vec<ConceptPick> = candidates[..displayed_count]
            .iter()
            .filter(|candidate| candidate.fits_frame)
            .take(MAX_PICKS)
            .map(|candidate| ConceptPick {
                concept_id: candidate.concept_id.clone(),
                reasons: candidate
                    .reasons
                    .iter()
                    .take(MAX_REASONS)
                    .cloned()
                    .collect(),
                reference: candidate.reference.clone(),
            })
            .collect();
        let thumbnails: Vec<ConceptThumbnail> = picks
            .iter()
            .take(request.thumbnails)
            .filter_map(|pick| {
                candidates
                    .iter()
                    .find(|candidate| candidate.concept_id == pick.concept_id)
                    .and_then(|candidate| {
                        candidate.bounds.clone().map(|bounds| ConceptThumbnail {
                            concept_id: candidate.concept_id.clone(),
                            bounds,
                            geometry_fingerprint: candidate.geometry_fingerprint.clone(),
                            look_fingerprint: candidate.look_fingerprint.clone(),
                            reference: candidate.reference.clone(),
                            encoded: false,
                        })
                    })
            })
            .collect();

        let generations = batch.totals.succeeded - batch.totals.cache_hits;
        let no_match = picks.is_empty();
        let revision = sheet_revision(
            &batch.batch_revision,
            &palettes,
            &candidates,
            &request.framing,
            request.seed,
        );
        let report = ConceptSheetReport {
            schema: CONCEPT_SCHEMA,
            recipe_id: RECIPE_ID,
            source_revision: source,
            sheet_revision: revision,
            status: if no_match { "no_match" } else { "selected" },
            complete: batch.complete,
            candidates,
            displayed_count,
            omitted_count,
            picks,
            thumbnails,
            failed_rule: no_match.then(|| FRAMING_RULE_ID.to_string()),
            missing_capability: if no_match && request.thumbnails > 0 {
                Some("thumbnail-without-pick".to_string())
            } else {
                None
            },
            counters: ConceptCounters {
                concepts: total,
                charged_variants: batch.totals.requested,
                cache_hits: batch.totals.cache_hits,
                generations,
                visits: batch.totals.visits,
                thumbnails_rendered: 0,
                encodings: 0,
            },
        };
        let mut session = Self {
            report,
            batch,
            axes: request.axes.clone(),
            current: None,
            history: Vec::new(),
        };
        session.report.counters.thumbnails_rendered = session.report.thumbnails.len();
        Ok(session)
    }

    /// The bounded summary of this sheet.
    pub fn report(&self) -> &ConceptSheetReport {
        &self.report
    }

    /// The candidate with this identity, when displayed or not.
    pub fn candidate(&self, concept_id: &str) -> Option<&ConceptCandidate> {
        self.report
            .candidates
            .iter()
            .find(|candidate| candidate.concept_id == concept_id)
    }

    /// Selects one candidate as the current editable
    /// proposal, pushing any previous selection onto the
    /// undo history. Unknown concepts are refused; the
    /// proposal carries delta, palette, seed, companions,
    /// material keys, bounded reference and omitted count.
    pub fn select(&mut self, concept_id: &str) -> Result<ConceptProposal, ConceptError> {
        let candidate = self.candidate(concept_id).cloned().ok_or_else(|| {
            ConceptError::at(
                UNKNOWN_CONCEPT,
                format!("concept `{concept_id}` is not on this sheet"),
                "concept_id",
                "select a concept identity from the sheet candidates",
            )
        })?;
        if candidate.reference.is_empty() {
            return Err(ConceptError::at(
                UNKNOWN_CONCEPT,
                format!("concept `{concept_id}` produced no asset to select"),
                "concept_id",
                "select a concept whose batch item resolved",
            ));
        }
        let proposal = self.proposal_for(&candidate)?;
        if let Some(previous) = self.current.replace(proposal.clone()) {
            self.history.push(previous);
        }
        Ok(proposal)
    }

    fn proposal_for(&self, candidate: &ConceptCandidate) -> Result<ConceptProposal, ConceptError> {
        // The editable delta is the silhouette's own
        // parameter overrides over the base invocation.
        let parameters = self
            .axes
            .silhouettes
            .iter()
            .find(|silhouette| silhouette.id == candidate.silhouette)
            .map(|silhouette| silhouette.parameters.clone())
            .unwrap_or_default();
        Ok(ConceptProposal {
            concept_id: candidate.concept_id.clone(),
            silhouette: candidate.silhouette.clone(),
            palette: candidate.palette.clone(),
            delta: VariantDelta {
                parameters,
                seed: Some(candidate.seed),
            },
            seed: candidate.seed,
            geometry_fingerprint: candidate.geometry_fingerprint.clone(),
            look_fingerprint: candidate.look_fingerprint.clone(),
            fingerprint: selection_fingerprint(
                &candidate.geometry_fingerprint,
                &candidate.look_fingerprint,
                candidate.seed,
            ),
            companions: candidate.companions.clone(),
            material_keys: candidate.material_keys.clone(),
            reference: candidate.reference.clone(),
            omitted_count: self.report.omitted_count,
        })
    }

    /// The current selection, when one stands.
    pub fn current(&self) -> Option<&ConceptProposal> {
        self.current.as_ref()
    }

    /// Combined fingerprint of the current selection.
    pub fn current_fingerprint(&self) -> Option<&str> {
        self.current
            .as_ref()
            .map(|proposal| proposal.fingerprint.as_str())
    }

    /// Undoes the last selection, restoring the previous
    /// proposal and its fingerprint exactly.
    pub fn undo(&mut self) -> Result<ConceptProposal, ConceptError> {
        let previous = self.history.pop().ok_or_else(|| {
            ConceptError::plain(NOTHING_TO_UNDO, "no earlier selection stands to undo")
        })?;
        self.current = Some(previous.clone());
        Ok(previous)
    }

    /// Reopens the single retained asset behind a bounded
    /// reference minted by this sheet's batch. Stale and
    /// foreign references are denied by the batch detail
    /// path; nothing is redrawn or re-encoded.
    pub fn reopen(&self, reference: &str) -> Result<&ResolvedAsset, ConceptError> {
        self.batch.detail(reference).map_err(ConceptError::from)
    }

    /// Measured bounds of one concept, checked against the
    /// geometry fingerprint the caller holds. A silhouette
    /// edit rotates the fingerprint, so bounds projected
    /// under the old silhouette are refused stale here
    /// instead of silently reused.
    pub fn bounds_for(
        &self,
        concept_id: &str,
        geometry_fingerprint: &str,
    ) -> Result<MeasuredBounds, ConceptError> {
        let candidate = self.candidate(concept_id).ok_or_else(|| {
            ConceptError::at(
                UNKNOWN_CONCEPT,
                format!("concept `{concept_id}` is not on this sheet"),
                "concept_id",
                "name a concept identity from the sheet candidates",
            )
        })?;
        if candidate.geometry_fingerprint != geometry_fingerprint {
            return Err(ConceptError::at(
                STALE_PROJECTED_BOUNDS,
                format!(
                    "bounds for `{concept_id}` were projected under {} but the caller holds {geometry_fingerprint}",
                    candidate.geometry_fingerprint
                ),
                "geometry_fingerprint",
                "re-measure bounds under the current silhouette fingerprint",
            ));
        }
        candidate.bounds.clone().ok_or_else(|| {
            ConceptError::plain(
                STALE_PROJECTED_BOUNDS,
                format!("concept `{concept_id}` has no measured bounds"),
            )
        })
    }
}

/// Evaluates one request and returns only its bounded
/// summary; the retained batch stays with
/// [`ConceptSheetSession::build`] for callers that select,
/// reopen or undo. Charged work is identical either way.
pub fn evaluate_concept_sheet(
    catalog: &BTreeMap<String, RecipeDef>,
    request: &ConceptRequest,
    budget: &Budget,
    ctx: &OperationContext,
    cache: &mut crate::procedural::resolve::ResolutionCache,
) -> Result<ConceptSheetReport, ConceptError> {
    Ok(
        ConceptSheetSession::build(catalog, request, budget, ctx, cache)?
            .report()
            .clone(),
    )
}

/// Replays one proposal through the ordinary single paths:
/// one station resolution from its delta and seed, one
/// palette resolution over the reproduced part names. The
/// proof stands only when seed, geometry fingerprint,
/// companion fingerprints and material keys all reproduce;
/// any divergence is `replay_mismatch`, naming the field.
/// An edited delta replays to the edited concept instead —
/// rejection is only for claims the proposal itself makes.
pub fn replay_selected(
    catalog: &BTreeMap<String, RecipeDef>,
    proposal: &ConceptProposal,
    budget: &Budget,
) -> Result<ReplayProof, ConceptError> {
    let palette = installed_palettes()
        .into_iter()
        .find(|candidate| candidate.id == proposal.palette)
        .ok_or_else(|| {
            ConceptError::at(
                INVALID_AXES,
                format!("proposal palette `{}` is not installed", proposal.palette),
                "palette",
                "select an installed palette (dusk, wet-night, dusk-painted)",
            )
        })?;
    let invocation = Invocation {
        parameters: proposal.delta.parameters.clone(),
        seed: proposal.seed,
    };
    let asset = resolve(catalog, STATION_ID, &invocation, budget)?;
    let (look_fingerprint, material_keys) = resolve_palette(&palette, &asset, asset.seed)?;
    let mismatch = |field: &str, expected: &str, actual: &str| {
        ConceptError::at(
            REPLAY_MISMATCH,
            format!("replay {field} is {actual}, proposal claims {expected}"),
            field,
            "replay the proposal as minted, or select the concept again",
        )
    };
    if asset.seed != proposal.seed {
        return Err(mismatch(
            "seed",
            &proposal.seed.to_string(),
            &asset.seed.to_string(),
        ));
    }
    if asset.fingerprint.to_string() != proposal.geometry_fingerprint {
        return Err(mismatch(
            "geometry_fingerprint",
            &proposal.geometry_fingerprint,
            &asset.fingerprint.to_string(),
        ));
    }
    if companion_records(&asset.dependencies) != proposal.companions {
        return Err(ConceptError::at(
            REPLAY_MISMATCH,
            "replay companion fingerprints diverge from the proposal",
            "companions",
            "replay the proposal as minted, or select the concept again",
        ));
    }
    if look_fingerprint != proposal.look_fingerprint {
        return Err(mismatch(
            "look_fingerprint",
            &proposal.look_fingerprint,
            &look_fingerprint,
        ));
    }
    if material_keys != proposal.material_keys {
        return Err(ConceptError::at(
            REPLAY_MISMATCH,
            "replay material keys diverge from the proposal",
            "material_keys",
            "replay the proposal as minted, or select the concept again",
        ));
    }
    Ok(ReplayProof {
        concept_id: proposal.concept_id.clone(),
        seed: asset.seed,
        geometry_fingerprint: asset.fingerprint.to_string(),
        look_fingerprint,
        companions: companion_records(&asset.dependencies),
        material_keys,
    })
}
