//! Typed procedural recipes and the reusable asset catalog
//! (SAI-071).
//!
//! A recipe is bounded declarative data — an "asset as code"
//! document — never executable agent-generated code. A
//! [`RecipeDef`] declares versioned typed parameters (explicit
//! units, defaults and ranges), a list of declarative operations
//! that map parameters to SAI-069 shape descriptors, rods and
//! extrusions (plus repeat, mirror and nested-recipe composition)
//! and named anchors. There is no script, expression language or
//! callback anywhere in the wire format: an unknown operation or
//! template kind, or any attempt to smuggle behaviour through a
//! `code`/`script`/`eval` field, is rejected and never silently
//! approximated by another shape.
//!
//! [`resolve`] turns one recipe plus a parameter invocation into
//! a [`ResolvedAsset`]: canonical SAI-069 meshes with stable
//! hierarchical part ids, SAI-070 actor/part identity and
//! placements, and semantic anchors in asset-root space.
//! Resolution is a pure function of the catalog, the invocation
//! and the generator version — equal inputs yield byte-identical
//! output on every run — and charges the shared SAI-048
//! [`OperationContext`](crate::operation::OperationContext) per
//! generated mesh through the SAI-069 entry points.
//!
//! Every invocation carries a [`RecipeFingerprint`]: a
//! domain-separated Blake3 over the recipe definition, the
//! resolved parameters, the seed, the generator version and the
//! fingerprints of its direct dependencies (SAI-047 discipline).
//! Changing one recipe therefore rotates exactly its own
//! fingerprint and those of its dependents; unrelated recipes
//! keep theirs, which is what makes the fingerprint usable as
//! the [`ResolutionCache`] key. The cache is bounded under
//! its own limits (separate from the motion clip store):
//! a hit is re-admitted under the caller's current geometry
//! budget before it is cloned, and retained entries are
//! charged by estimated resident bytes with FIFO eviction
//! (SAI-161).
//!
//! SAI-167 adds identifiable shared-prototype instances
//! ([`gallery`]): a brief seed-and-spacing gallery recipe
//! (linear bays or radial ticks, at most 256 copies) over
//! one resident prototype mesh, with stable instance keys,
//! per-instance transforms and material bindings kept
//! separate from the prototype — and an on-demand
//! expansion back to the resolved-part form above, which
//! stays the compatibility route. See
//! `docs/gallery-instances.md`.
//!
//! Recipes live in the reusable catalog alongside the typed
//! assets of SAI-060: [`crate::cinematic_composition::Catalog`]
//! gained an optional `recipes` map (legacy documents omit it
//! and round-trip unchanged), references are typed
//! ([`crate::cinematic_composition::RecipeRef`]), and the folder
//! layout gained a `recipes/` kind. Missing, duplicate and
//! ambiguous references are rejected with stable codes.

pub mod batch;
pub mod catalog;
pub mod dial;
pub mod gallery;
pub mod humanoid;
pub mod orrery;
pub mod resolve;
pub mod schema;
pub mod world;

pub use batch::{
    BATCH_LIMIT_EXCEEDED, BATCH_SCHEMA, BatchError, BatchReport, BatchRequest, BatchTotals,
    DUPLICATE_VARIANT_ID, DescriptorView, EMPTY_BATCH, FOREIGN_DETAIL_REFERENCE,
    INVALID_VARIANT_ID, ItemFailure, ItemObservation, ItemOutcome, MAX_BATCH_AXES, MAX_BATCH_ITEMS,
    NamedAxis, PartObservation, STALE_DETAIL_REFERENCE, VARIANT_PRODUCT_OVERFLOW, VariantDelta,
    VariantRequest, axis_value_tag, detail_handle, evaluate_batch, expand_axes,
};
pub use catalog::RecipeCatalog;
pub use dial::{
    DIAL_ANCHOR_CENTRE, DIAL_ANCHOR_INNER, DIAL_ANCHOR_OUTER, DIAL_ID, DIAL_PART, dial_catalog,
    dial_recipe,
};
pub use gallery::{
    DUPLICATE_INSTANCE_KEY, Gallery, GalleryDrawReport, GalleryError, GalleryFrame,
    GalleryInstance, GalleryNaming, GalleryReport, GallerySpacing, GallerySpec, INVALID_GALLERY,
    InstanceMaterialEdit, InstanceTransformEdit, MAX_GALLERY_INSTANCES, MaterialBinding,
    UNKNOWN_INSTANCE_KEY,
};
pub use humanoid::{
    BOOTS_RECIPE, COAT_RECIPE, CharacterBounds, FACE_DIRECTION, GeneratedCharacter, HAIR_RECIPE,
    HAT_RECIPE, HUMANOID_RECIPE, HairStyle, HumanoidSpec, INVALID_HUMANOID_PARAMETER,
    INVALID_PROPORTIONS, Palette, Proportions, generate, generate_proxy, standard_catalog,
};
pub use orrery::{
    DescriptorParam, EXPANSION_LIMIT_EXCEEDED, FreezeSegment, ORBIT_RISE_CAMERA,
    ORRERY_DESCRIPTOR_VERSION, ORRERY_ID, OrbitRiseCamera, OrreryDescriptor, OrreryParams,
    OrreryPlan, PLANET_ID, PLANET_NAMES, ParamProvenance, PlanetParams, ResolvedOrrery,
    ResolvedParam, orrery_catalog, orrery_descriptor, orrery_invocation, orrery_recipe,
    planet_recipe,
};
pub use resolve::{
    AssetInspection, DEFAULT_MAX_RESOLUTION_CACHE_ENTRIES,
    DEFAULT_MAX_RESOLUTION_CACHE_RESIDENT_BYTES, GENERATOR_VERSION, RecipeFingerprint,
    ResolutionCache, ResolutionCacheLimits, ResolvedAnchor, ResolvedAsset, ResolvedPart,
    inspect_asset, recipe_fingerprint, resolve, resolve_cached, resolve_with_context,
    resolve_with_generator_version,
};
pub use schema::{
    ANCHOR_LIMIT_EXCEEDED, AnchorDef, AngleExpr, CountExpr, DUPLICATE_ID, DUPLICATE_PART,
    ExtrudeTemplate, GeometryTemplate, HoleTemplate, INVALID_PARAMETER, INVALID_RECIPE, Invocation,
    LengthExpr, MAX_CHOICE_OPTIONS, MAX_COMPOSE_DEPTH, MAX_DECLARED_ANCHORS, MAX_PARAMETERS,
    MAX_PARTS, MAX_RECIPE_OPS, MAX_RESOLVED_ANCHORS, PART_LIMIT_EXCEEDED, ParamAssignment,
    ParamDef, ParamKind, ParamValue, ParameterValues, PlacementSpec, PlateTemplate,
    ProceduralError, RECIPE_CYCLE, RECURSION_LIMIT_EXCEEDED, RecipeDef, RecipeOp, RodTemplate,
    ScalarExpr, ShapeTemplate, UNKNOWN_RECIPE, UNSUPPORTED_RECIPE_KIND, UNSUPPORTED_VERSION,
};
pub use world::{
    BENCH_ID, BOAT_ID, BenchParams, ROAD_ID, ROAD_VEHICLE_ID, RoadParams, RoadVehicleParams,
    SEA_CREATURE_ID, STANDARD_SUBDIRS, STATION_ID, SeaCreatureParams, StationParams, TRAIN_ID,
    TrainParams, asset_bounds, bench_recipe, boat_recipe, load_standard_catalog, road_recipe,
    road_vehicle_recipe, sea_creature_recipe, standard_recipes, station_recipe, train_recipe,
};
