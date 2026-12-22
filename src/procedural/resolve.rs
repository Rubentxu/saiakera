//! Deterministic recipe resolution (SAI-071): parameters to
//! canonical geometry, semantic parts and anchors, plus the
//! fingerprint that names a resolution.
//!
//! Resolution runs in two bounded phases over the same catalog:
//! a fingerprint walk (definitions, effective parameters,
//! missing/cyclic/deep compositions — no geometry) and an
//! expansion walk (SAI-069 mesh generation per part, charged to
//! the SAI-048 context). Both walks are pure functions of their
//! inputs, so equal inputs yield byte-identical assets and equal
//! fingerprints on every run, and any input change rotates the
//! fingerprint of exactly the affected recipes and their
//! dependents.

use super::schema::{
    ANCHOR_LIMIT_EXCEEDED, DUPLICATE_PART, Invocation, MAX_COMPOSE_DEPTH, MAX_PARTS,
    MAX_RESOLVED_ANCHORS, PART_LIMIT_EXCEEDED, RECIPE_CYCLE, RECURSION_LIMIT_EXCEEDED,
    UNKNOWN_RECIPE,
};
use super::schema::{
    CountExpr, ExtrudeTemplate, GeometryTemplate, HoleTemplate, LengthExpr, ParamAssignment,
    ParamDef, ParamValue, ParameterValues, PlacementSpec, PlateTemplate, ProceduralError,
    RecipeDef, RecipeOp, RodTemplate, ShapeTemplate, SweepTemplate, invalid, invalid_param,
};
use crate::geometry::inspect::{
    Bounds, CompactPartInspection, Coverage, PairClearance, PartInspection, SurfaceExpectation,
    clearance_between, inspect_part,
};
use crate::geometry::meshgen::{
    ExtrudeProfile, PlateHole, PlateWithHole, RodBetweenPoints, SweepProfile,
    extrude_profile_with_context, generate_with_context, mirror, plate_with_hole_with_context,
    repeat_with_context, rod_between_points_with_context, support_layout,
    sweep_profile_with_context,
};
use crate::geometry::{Budget, Mesh, ShapeDescriptor, TOTAL_BUDGET_EXCEEDED, Vertex};
use crate::modules::transforms::{Affine3, LocalTransform};
use crate::operation::OperationContext;
use crate::scene::Meter;
use glam::Vec3;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

/// Semantic version of the procedural generator: bump it ONLY
/// when the meaning of a resolved field changes (a template
/// reinterpretation, a new operation kind with different
/// emission, a placement rule change). Runtime values already
/// rotate fingerprints by content; derivation with an
/// equivalent refactor must not bump it (the
/// [`resolve_with_generator_version`] seam simulates a bump).
pub const GENERATOR_VERSION: u32 = 1;

/// Deterministic identifier of one resolution: Blake3 (64 lower
/// hex) over a domain separator, the generator version, the
/// recipe id, the canonical definition bytes, the seed, the
/// resolved parameters and the direct-dependency fingerprints
/// (SAI-047 discipline, length-framed per chunk). Equal
/// fingerprints mean equal resolutions; an unrelated recipe
/// edit cannot rotate this fingerprint because only declared
/// dependencies are framed into it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct RecipeFingerprint(pub String);

impl RecipeFingerprint {
    /// Builds the fingerprint from its hex text.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    /// The hex text of the fingerprint.
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// Length of the hex text of the fingerprint.
    pub fn len(&self) -> usize {
        self.0.len()
    }
    /// Whether the hex text of the fingerprint is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl fmt::Display for RecipeFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One emitted renderable part of a resolved asset: canonical
/// mesh, SAI-070 semantic identity `(actor, part)` and the
/// effective placement affine (geometry space to asset-root
/// space) composed from the declared placements along the
/// composition path. `placement_linear` is the glam `Mat3`
/// column storage (`[column][row]`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedPart {
    /// Stable hierarchical id (`<namespace>/<part>`, root parts
    /// unqualified; repeat copies carry their `-<index>` suffix).
    pub id: String,
    /// Semantic actor: the declaring recipe's actor qualified
    /// by its composition path.
    pub actor: String,
    /// Semantic part name within the actor.
    pub part: String,
    /// Operation kind that emitted the part (`shape`, `rod`,
    /// `extrusion`, `sweep`, `plate`, `repeat`, `mirror`).
    pub kind: &'static str,
    /// Canonical generated mesh (see [`crate::geometry::Mesh`]).
    pub mesh: Mesh,
    /// Resolved descriptor for shape and repeat parts; `None`
    /// for rod, extrusion and mirror parts (their mesh `source`
    /// and id name the generating operation instead).
    pub descriptor: Option<ShapeDescriptor>,
    /// Placement linear part, glam columns `[column][row]`.
    pub placement_linear: [[f32; 3]; 3],
    /// Placement translation (image of the geometry origin),
    /// in meters.
    pub placement_translation: [Meter; 3],
}

/// One semantic anchor of a resolved asset, in asset-root space
/// (compose placements already applied).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedAnchor {
    /// Stable hierarchical id (`<namespace>/<name>`).
    pub id: String,
    /// Anchor name within its declaring recipe.
    pub name: String,
    /// Qualified id of the owning part, when the anchor declares
    /// one (a compose-namespace owner anchors to the namespace
    /// root and carries `None`).
    pub part_id: Option<String>,
    /// Position in asset-root space, in meters.
    pub position: [Meter; 3],
}

/// One direct dependency instantiation of a resolution, with
/// the fingerprint it resolved to. Transitive changes fold into
/// these fingerprints, so this list is the exact invalidation
/// surface of the asset.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DependencyRecord {
    /// Qualified namespace path of the instantiation.
    pub namespace: String,
    /// Catalog id of the composed recipe.
    pub recipe_id: String,
    /// Fingerprint of that instantiation.
    pub fingerprint: RecipeFingerprint,
}

/// The result of resolving one invocation: canonical geometry,
/// semantic parts and anchors, the effective parameters and the
/// fingerprint naming the whole resolution.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedAsset {
    /// Catalog id of the resolved recipe.
    pub recipe_id: String,
    /// Fingerprint of this exact resolution.
    pub fingerprint: RecipeFingerprint,
    /// Generator version the resolution was produced with.
    pub generator_version: u32,
    /// SAI-047 revision of the definition alone (canonical
    /// bytes; formatting never reaches it).
    pub recipe_revision: String,
    /// Effective seed of this invocation.
    pub seed: u64,
    /// Effective parameter values, sorted by name.
    pub parameters: ParameterValues,
    /// Emitted parts in deterministic expansion order.
    pub parts: Vec<ResolvedPart>,
    /// Emitted anchors in deterministic expansion order.
    pub anchors: Vec<ResolvedAnchor>,
    /// Direct dependency instantiations, sorted by namespace.
    pub dependencies: Vec<DependencyRecord>,
}

/// Read-only inspection of one resolved asset (SAI-162): the
/// full per-part reports, the pairwise part clearances and the
/// union world bounds of a [`ResolvedAsset`], under the asset's
/// fingerprint so a consumer can tie evidence to the exact
/// resolution it came from. Inspection borrows the asset and
/// changes nothing in it (AC3).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AssetInspection {
    /// Catalog id of the inspected recipe.
    pub recipe_id: String,
    /// Fingerprint of the inspected resolution.
    pub fingerprint: RecipeFingerprint,
    /// Generator version of the inspected resolution.
    pub generator_version: u32,
    /// Declared surface expectation every part was checked under.
    pub expectation: SurfaceExpectation,
    /// Unit of every bound in this report.
    pub units: &'static str,
    /// Full per-part reports, in the asset's part order.
    pub parts: Vec<PartInspection>,
    /// Pairwise part clearances, in part order (`i < j`).
    pub clearances: Vec<PairClearance>,
    /// Union of the measured part world bounds; `None` when no
    /// part produced bounds.
    pub world_bounds: Option<Bounds>,
    /// Coverage of `world_bounds`.
    pub world_coverage: Coverage,
}
impl AssetInspection {
    /// Compact per-part views (no buffers, no located geometry),
    /// each linking to its full report by `detail_ref` (AC4).
    pub fn compact_parts(&self) -> Vec<CompactPartInspection> {
        self.parts.iter().map(PartInspection::compact).collect()
    }
}

/// Inspects every part of a resolved asset read-only: each part
/// under its declared placement, judged against `expectation`
/// (one expectation per asset inspection; inspect a cloth part
/// by inspecting its asset as an open surface). Repeated and
/// reordered calls return equal evidence and leave the asset —
/// fingerprint, meshes and all — unchanged.
pub fn inspect_asset(
    asset: &ResolvedAsset,
    expectation: SurfaceExpectation,
    budget: &Budget,
) -> Result<AssetInspection, ProceduralError> {
    let mut parts: Vec<PartInspection> = Vec::with_capacity(asset.parts.len());
    for part in &asset.parts {
        parts.push(inspect_part(
            &part.mesh,
            &part.id,
            part.placement_linear,
            part.placement_translation,
            expectation,
            budget,
        )?);
    }
    let mut clearances: Vec<PairClearance> = Vec::new();
    for i in 0..parts.len() {
        for j in (i + 1)..parts.len() {
            clearances.push(clearance_between(&parts[i], &parts[j], None));
        }
    }
    let world_bounds = parts
        .iter()
        .filter_map(|p| p.world_bounds)
        .reduce(Bounds::union);
    let world_coverage = if world_bounds.is_some() {
        Coverage::measured()
    } else {
        Coverage::skipped("empty_asset")
    };
    Ok(AssetInspection {
        recipe_id: asset.recipe_id.clone(),
        fingerprint: asset.fingerprint.clone(),
        generator_version: asset.generator_version,
        expectation,
        units: "m",
        parts,
        clearances,
        world_bounds,
        world_coverage,
    })
}

fn qualify(segments: &[String], leaf: &str) -> String {
    if segments.is_empty() {
        leaf.to_string()
    } else {
        format!("{}/{}", segments.join("/"), leaf)
    }
}

/// Deterministic child seed: Blake3 over a domain separator,
/// the parent seed and the framed namespace and recipe id.
/// Equal parents derive equal children on every run.
fn derive_seed(parent_seed: u64, as_name: &str, recipe_id: &str) -> u64 {
    fn frame(hasher: &mut blake3::Hasher, bytes: &[u8]) {
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"saiakera:procedural-seed:v1");
    hasher.update(&parent_seed.to_le_bytes());
    frame(&mut hasher, as_name.as_bytes());
    frame(&mut hasher, recipe_id.as_bytes());
    let digest = hasher.finalize();
    u64::from_le_bytes(
        digest.as_bytes()[..8]
            .try_into()
            .expect("blake3 gives 32 bytes"),
    )
}

/// Effective parameters of one invocation of `def`: declared
/// defaults overridden by `assignments` (literals, or values
/// forwarded from the composing recipe's resolved `parent`).
/// Unknown names, missing required parameters and any value
/// outside its declared range or unit are rejected. The shared
/// definition is only read.
fn effective_params(
    def: &RecipeDef,
    recipe_id: &str,
    assignments: &BTreeMap<String, ParamAssignment>,
    parent: Option<&ParameterValues>,
    path: &str,
) -> Result<ParameterValues, ProceduralError> {
    let mut declared: BTreeMap<&str, &ParamDef> = BTreeMap::new();
    for param in &def.parameters {
        declared.insert(param.name.as_str(), param);
    }
    for name in assignments.keys() {
        if !declared.contains_key(name.as_str()) {
            return Err(invalid_param(
                format!("unknown parameter `{name}` for recipe {recipe_id}"),
                format!("{path}.parameters.{name}"),
            ));
        }
    }
    let mut effective = ParameterValues::new();
    for param in &def.parameters {
        let datum = format!("parameters.{}", param.name);
        let value = match assignments.get(&param.name) {
            Some(ParamAssignment::Literal(value)) => value.clone(),
            Some(ParamAssignment::Param(parent_name)) => {
                let parent = parent.ok_or_else(|| {
                    invalid_param(
                        format!(
                            "parameter `{}` forwards `{parent_name}` but there is no composing recipe",
                            param.name
                        ),
                        &datum,
                    )
                })?;
                parent.get(parent_name).cloned().ok_or_else(|| {
                    invalid_param(
                        format!(
                            "parameter `{}` forwards `{parent_name}`, which the composing recipe did not resolve",
                            param.name
                        ),
                        &datum,
                    )
                })?
            }
            None => match &param.default {
                Some(default) => default.clone(),
                None => {
                    return Err(invalid_param(
                        format!(
                            "missing required parameter `{}` of recipe {recipe_id}",
                            param.name
                        ),
                        &datum,
                    ));
                }
            },
        };
        value.validate_against(&param.kind, &param.name, &datum)?;
        effective.insert(param.name.clone(), value);
    }
    Ok(effective)
}

fn frame(payload: &mut Vec<u8>, bytes: &[u8]) {
    payload.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    payload.extend_from_slice(bytes);
}

/// The fingerprint of one invocation (see [`RecipeFingerprint`]):
/// domain-separated Blake3 (SAI-047) over length-framed chunks —
/// generator version, recipe id, canonical definition bytes,
/// seed, sorted resolved parameters and sorted direct
/// dependency fingerprints.
fn compute_fingerprint(
    recipe_id: &str,
    def: &RecipeDef,
    params: &ParameterValues,
    seed: u64,
    direct_deps: &BTreeMap<String, RecipeFingerprint>,
    generator_version: u32,
) -> RecipeFingerprint {
    let mut payload: Vec<u8> = Vec::new();
    frame(&mut payload, &generator_version.to_le_bytes());
    frame(&mut payload, recipe_id.as_bytes());
    let def_bytes = serde_json::to_vec(def).expect("recipe definition serializes");
    frame(&mut payload, &def_bytes);
    frame(&mut payload, &seed.to_le_bytes());
    frame(&mut payload, &(params.len() as u64).to_le_bytes());
    for (name, value) in params {
        frame(&mut payload, name.as_bytes());
        frame(&mut payload, &value.canonical_bytes());
    }
    frame(&mut payload, &(direct_deps.len() as u64).to_le_bytes());
    for (namespace, fingerprint) in direct_deps {
        frame(&mut payload, namespace.as_bytes());
        frame(&mut payload, fingerprint.as_str().as_bytes());
    }
    RecipeFingerprint(crate::planner::hash_document_revision(
        b"saiakera:procedural-recipe:v1",
        &payload,
    ))
}

/// SAI-047 revision of one definition alone.
fn recipe_revision(def: &RecipeDef) -> String {
    let bytes = serde_json::to_vec(def).expect("recipe definition serializes");
    crate::planner::hash_document_revision(b"saiakera:procedural-recipe-def:v1", &bytes)
}

fn lookup<'a>(
    catalog: &'a BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    path: &str,
) -> Result<&'a RecipeDef, ProceduralError> {
    catalog.get(recipe_id).ok_or_else(|| {
        ProceduralError::at(
            UNKNOWN_RECIPE,
            format!("unknown recipe: {recipe_id}"),
            path.to_string(),
        )
    })
}

/// Fingerprint walk: validates the definition chain, resolves
/// effective parameters per level and folds direct-dependency
/// fingerprints upward. Records every instantiation in `deps`
/// keyed by qualified namespace. No geometry is built here.
#[allow(clippy::too_many_arguments)]
fn fingerprint_walk(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    base: Option<&ParameterValues>,
    assignments: &BTreeMap<String, ParamAssignment>,
    seed: u64,
    generator_version: u32,
    depth: usize,
    segments: &[String],
    stack: &mut Vec<String>,
    deps: &mut BTreeMap<String, DependencyRecord>,
) -> Result<(RecipeFingerprint, ParameterValues), ProceduralError> {
    let def = lookup(catalog, recipe_id, "recipe")?;
    def.validate(recipe_id)?;
    if stack.iter().any(|active| active == recipe_id) {
        return Err(ProceduralError::at(
            RECIPE_CYCLE,
            format!("recipe {recipe_id} composes itself (directly or transitively)"),
            "recipe",
        ));
    }
    if depth > MAX_COMPOSE_DEPTH {
        return Err(ProceduralError::new(
            RECURSION_LIMIT_EXCEEDED,
            format!("recipe composition exceeds {MAX_COMPOSE_DEPTH} nesting levels at {recipe_id}"),
        ));
    }
    let params = effective_params(def, recipe_id, assignments, base, "recipe")?;
    stack.push(recipe_id.to_string());
    let mut direct_deps: BTreeMap<String, RecipeFingerprint> = BTreeMap::new();
    let mut result: Result<(), ProceduralError> = Ok(());
    for (index, op) in def.parts.iter().enumerate() {
        if let RecipeOp::Compose {
            as_name,
            recipe,
            parameters,
            seed: seed_override,
            ..
        } = op
        {
            let child_id = recipe.as_str();
            let child_seed = seed_override.unwrap_or_else(|| derive_seed(seed, as_name, child_id));
            let mut child_segments = segments.to_vec();
            child_segments.push(as_name.clone());
            match fingerprint_walk(
                catalog,
                child_id,
                Some(&params),
                parameters,
                child_seed,
                generator_version,
                depth + 1,
                &child_segments,
                stack,
                deps,
            ) {
                Ok((child_fingerprint, _)) => {
                    direct_deps.insert(as_name.clone(), child_fingerprint.clone());
                    let namespace = qualify(segments, as_name);
                    deps.insert(
                        namespace.clone(),
                        DependencyRecord {
                            namespace,
                            recipe_id: child_id.to_string(),
                            fingerprint: child_fingerprint,
                        },
                    );
                }
                Err(error) => {
                    result = Err(error.with_path_if_none(format!("parts[{index}].recipe")));
                    break;
                }
            }
        }
    }
    stack.pop();
    result?;
    let fingerprint = compute_fingerprint(
        recipe_id,
        def,
        &params,
        seed,
        &direct_deps,
        generator_version,
    );
    Ok((fingerprint, params))
}

/// Resolves a meter triple from length expressions at `path`.
fn resolve_meters3(
    values: &[LengthExpr; 3],
    params: &ParameterValues,
    path: &str,
) -> Result<[Meter; 3], ProceduralError> {
    Ok([
        values[0].resolve(params, &format!("{path}[0]"))?,
        values[1].resolve(params, &format!("{path}[1]"))?,
        values[2].resolve(params, &format!("{path}[2]"))?,
    ])
}

fn resolve_vec3(
    values: &[LengthExpr; 3],
    params: &ParameterValues,
    path: &str,
) -> Result<Vec3, ProceduralError> {
    let meters = resolve_meters3(values, params, path)?;
    Ok(Vec3::new(meters[0].0, meters[1].0, meters[2].0))
}

impl ShapeTemplate {
    /// The SAI-069 descriptor this template resolves to under
    /// `params`; SAI-069 validation judges it at generation.
    pub fn resolve(
        &self,
        params: &ParameterValues,
        path: &str,
    ) -> Result<ShapeDescriptor, ProceduralError> {
        let length =
            |expr: &LengthExpr, field: &str| expr.resolve(params, &format!("{path}.{field}"));
        let length3 = |exprs: &[LengthExpr; 3], field: &str| {
            resolve_meters3(exprs, params, &format!("{path}.{field}"))
        };
        let count =
            |expr: &CountExpr, field: &str| expr.resolve(params, &format!("{path}.{field}"));
        Ok(match self {
            Self::Box { size } => ShapeDescriptor::Box {
                size: length3(size, "size")?,
            },
            Self::Sphere {
                radius,
                segments,
                rings,
            } => ShapeDescriptor::Sphere {
                radius: length(radius, "radius")?,
                segments: count(segments, "segments")?,
                rings: count(rings, "rings")?,
            },
            Self::Capsule {
                radius,
                length: mid,
                segments,
                hemisphere_rings,
            } => ShapeDescriptor::Capsule {
                radius: length(radius, "radius")?,
                length: length(mid, "length")?,
                segments: count(segments, "segments")?,
                hemisphere_rings: count(hemisphere_rings, "hemisphere_rings")?,
            },
            Self::Cylinder {
                radius,
                height,
                segments,
            } => ShapeDescriptor::Cylinder {
                radius: length(radius, "radius")?,
                height: length(height, "height")?,
                segments: count(segments, "segments")?,
            },
            Self::Cone {
                radius,
                height,
                segments,
            } => ShapeDescriptor::Cone {
                radius: length(radius, "radius")?,
                height: length(height, "height")?,
                segments: count(segments, "segments")?,
            },
            Self::Frustum {
                radius_bottom,
                radius_top,
                height,
                segments,
            } => ShapeDescriptor::Frustum {
                radius_bottom: length(radius_bottom, "radius_bottom")?,
                radius_top: length(radius_top, "radius_top")?,
                height: length(height, "height")?,
                segments: count(segments, "segments")?,
            },
            Self::Ellipsoid {
                radii,
                segments,
                rings,
            } => ShapeDescriptor::Ellipsoid {
                radii: length3(radii, "radii")?,
                segments: count(segments, "segments")?,
                rings: count(rings, "rings")?,
            },
            Self::IndexedMesh(data) => ShapeDescriptor::IndexedMesh(data.clone()),
            Self::Revolution { profile, segments } => {
                let mut points: Vec<[Meter; 2]> = Vec::with_capacity(profile.len());
                for (i, point) in profile.iter().enumerate() {
                    points.push([
                        point[0].resolve(params, &format!("{path}.profile[{i}][0]"))?,
                        point[1].resolve(params, &format!("{path}.profile[{i}][1]"))?,
                    ]);
                }
                ShapeDescriptor::Revolution {
                    profile: points,
                    segments: count(segments, "segments")?,
                }
            }
            Self::Dial {
                inner_radius,
                outer_radius,
                thickness,
                bevel,
                segments,
            } => ShapeDescriptor::Revolution {
                profile: crate::geometry::bevelled_annulus_profile(
                    length(inner_radius, "inner_radius")?,
                    length(outer_radius, "outer_radius")?,
                    length(thickness, "thickness")?,
                    length(bevel, "bevel")?,
                )?,
                segments: count(segments, "segments")?,
            },
        })
    }
}

impl RodTemplate {
    /// The SAI-069 rod this template resolves to under `params`.
    pub fn resolve(
        &self,
        params: &ParameterValues,
        path: &str,
    ) -> Result<RodBetweenPoints, ProceduralError> {
        Ok(RodBetweenPoints {
            from: resolve_meters3(&self.from, params, &format!("{path}.from"))?,
            to: resolve_meters3(&self.to, params, &format!("{path}.to"))?,
            radius: self.radius.resolve(params, &format!("{path}.radius"))?,
            segments: self.segments.resolve(params, &format!("{path}.segments"))?,
        })
    }
}

impl ExtrudeTemplate {
    /// The SAI-069 extrusion this template resolves to under
    /// `params`.
    pub fn resolve(
        &self,
        params: &ParameterValues,
        path: &str,
    ) -> Result<ExtrudeProfile, ProceduralError> {
        let mut profile: Vec<[Meter; 2]> = Vec::with_capacity(self.profile.len());
        for (i, point) in self.profile.iter().enumerate() {
            profile.push([
                point[0].resolve(params, &format!("{path}.profile[{i}][0]"))?,
                point[1].resolve(params, &format!("{path}.profile[{i}][1]"))?,
            ]);
        }
        Ok(ExtrudeProfile {
            profile,
            depth: self.depth.resolve(params, &format!("{path}.depth"))?,
            twist: self.twist.resolve(params, &format!("{path}.twist"))?,
        })
    }
}

impl SweepTemplate {
    /// The SAI-069/165 sweep this template resolves to under
    /// `params`; SAI-069 validation judges it at generation.
    pub fn resolve(
        &self,
        params: &ParameterValues,
        path: &str,
    ) -> Result<SweepProfile, ProceduralError> {
        let mut profile: Vec<[Meter; 2]> = Vec::with_capacity(self.profile.len());
        for (i, point) in self.profile.iter().enumerate() {
            profile.push([
                point[0].resolve(params, &format!("{path}.profile[{i}][0]"))?,
                point[1].resolve(params, &format!("{path}.profile[{i}][1]"))?,
            ]);
        }
        let mut resolved_path: Vec<[Meter; 3]> = Vec::with_capacity(self.path.len());
        for (i, point) in self.path.iter().enumerate() {
            resolved_path.push(resolve_meters3(
                point,
                params,
                &format!("{path}.path[{i}]"),
            )?);
        }
        Ok(SweepProfile {
            profile,
            path: resolved_path,
            cap_ends: self.cap_ends,
        })
    }
}

impl HoleTemplate {
    /// The SAI-166 hole cut this template resolves to under
    /// `params`; a blind cut resolves here and is rejected by
    /// SAI-166 validation at generation, located at its depth.
    pub fn resolve(
        &self,
        params: &ParameterValues,
        path: &str,
    ) -> Result<PlateHole, ProceduralError> {
        let resolve_center = |values: &[LengthExpr; 2]| -> Result<[Meter; 2], ProceduralError> {
            Ok([
                values[0].resolve(params, &format!("{path}.center[0]"))?,
                values[1].resolve(params, &format!("{path}.center[1]"))?,
            ])
        };
        Ok(match self {
            Self::Through {
                center,
                radius,
                segments,
            } => PlateHole::Through {
                center: resolve_center(center)?,
                radius: radius.resolve(params, &format!("{path}.radius"))?,
                segments: segments.resolve(params, &format!("{path}.segments"))?,
            },
            Self::Blind {
                center,
                radius,
                depth,
                segments,
            } => PlateHole::Blind {
                center: resolve_center(center)?,
                radius: radius.resolve(params, &format!("{path}.radius"))?,
                depth: depth.resolve(params, &format!("{path}.depth"))?,
                segments: segments.resolve(params, &format!("{path}.segments"))?,
            },
        })
    }
}

impl PlateTemplate {
    /// The SAI-166 plate this template resolves to under
    /// `params`; SAI-166 validation judges it at generation.
    pub fn resolve(
        &self,
        params: &ParameterValues,
        path: &str,
    ) -> Result<PlateWithHole, ProceduralError> {
        let mut profile: Vec<[Meter; 2]> = Vec::with_capacity(self.profile.len());
        for (i, point) in self.profile.iter().enumerate() {
            profile.push([
                point[0].resolve(params, &format!("{path}.profile[{i}][0]"))?,
                point[1].resolve(params, &format!("{path}.profile[{i}][1]"))?,
            ]);
        }
        Ok(PlateWithHole {
            profile,
            depth: self.depth.resolve(params, &format!("{path}.depth"))?,
            hole: self.hole.resolve(params, &format!("{path}.hole"))?,
        })
    }
}

/// The SAI-070 affine of one placement spec under `params`:
/// resolved offset translation composed with the declared
/// pivot/rotation/scale, validated with the SAI-070 rules
/// (finite pivot, positive scale, non-zero quaternion).
fn placement_affine(
    spec: &PlacementSpec,
    params: &ParameterValues,
    path: &str,
) -> Result<Affine3, ProceduralError> {
    let offset = resolve_vec3(&spec.offset, params, &format!("{path}.placement.offset"))?;
    let pivot = match &spec.pivot {
        Some(values) => Some(resolve_meters3(
            values,
            params,
            &format!("{path}.placement.pivot"),
        )?),
        None => None,
    };
    let scale = match &spec.scale {
        Some(values) => {
            let mut resolved = [0.0f32; 3];
            for (i, component) in values.iter().enumerate() {
                resolved[i] = component.resolve(params, &format!("{path}.placement.scale[{i}]"))?;
            }
            Some(resolved)
        }
        None => None,
    };
    let transform = LocalTransform {
        rotation: spec.rotation,
        scale,
        pivot,
    };
    transform.validate(0).map_err(|error| ProceduralError {
        code: error.code,
        message: error.message,
        path: Some(format!("{path}.placement")),
    })?;
    Ok(transform.affine(offset))
}

fn generate_shape(
    template: &ShapeTemplate,
    params: &ParameterValues,
    path: &str,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<(Mesh, ShapeDescriptor), ProceduralError> {
    let descriptor = template.resolve(params, path)?;
    let mesh = generate_with_context(&descriptor, budget, ctx)?;
    Ok((mesh, descriptor))
}

fn generate_geometry(
    template: &GeometryTemplate,
    params: &ParameterValues,
    path: &str,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<(Mesh, Option<ShapeDescriptor>), ProceduralError> {
    Ok(match template {
        GeometryTemplate::Shape(shape) => {
            let (mesh, descriptor) = generate_shape(shape, params, path, budget, ctx)?;
            (mesh, Some(descriptor))
        }
        GeometryTemplate::Rod(rod) => {
            let resolved = rod.resolve(params, path)?;
            (
                rod_between_points_with_context(&resolved, budget, ctx)?,
                None,
            )
        }
        GeometryTemplate::Extrude(extrude) => {
            let resolved = extrude.resolve(params, path)?;
            (extrude_profile_with_context(&resolved, budget, ctx)?, None)
        }
        GeometryTemplate::Sweep(sweep) => {
            let resolved = sweep.resolve(params, path)?;
            (sweep_profile_with_context(&resolved, budget, ctx)?, None)
        }
        GeometryTemplate::Plate(plate) => {
            let resolved = plate.resolve(params, path)?;
            (plate_with_hole_with_context(&resolved, budget, ctx)?, None)
        }
    })
}

struct Expansion<'a> {
    catalog: &'a BTreeMap<String, RecipeDef>,
    budget: &'a Budget,
    ctx: &'a OperationContext,
    parts: Vec<ResolvedPart>,
    anchors: Vec<ResolvedAnchor>,
    seen_ids: BTreeSet<String>,
    seen_actor_parts: BTreeSet<(String, String)>,
    seen_anchors: BTreeSet<String>,
    triangles: u64,
}

impl<'a> Expansion<'a> {
    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        id: String,
        actor: String,
        part: String,
        kind: &'static str,
        mesh: Mesh,
        descriptor: Option<ShapeDescriptor>,
        affine: &Affine3,
        path: &str,
    ) -> Result<(), ProceduralError> {
        if self.parts.len() >= MAX_PARTS {
            return Err(ProceduralError::at(
                PART_LIMIT_EXCEEDED,
                format!("resolution exceeds {MAX_PARTS} parts"),
                path,
            ));
        }
        if !self.seen_ids.insert(id.clone())
            || !self.seen_actor_parts.insert((actor.clone(), part.clone()))
        {
            return Err(ProceduralError::at(
                DUPLICATE_PART,
                format!("part `{part}` of actor `{actor}` is emitted twice (id `{id}`)"),
                path,
            ));
        }
        self.triangles += mesh.triangles() as u64;
        if self.triangles > u64::from(self.budget.max_total_triangles) {
            return Err(ProceduralError::new(
                TOTAL_BUDGET_EXCEEDED,
                format!(
                    "the resolved asset needs {} triangles and the total budget allows {}",
                    self.triangles, self.budget.max_total_triangles
                ),
            ));
        }
        self.parts.push(ResolvedPart {
            id,
            actor,
            part,
            kind,
            mesh,
            descriptor,
            placement_linear: affine.linear.to_cols_array_2d(),
            placement_translation: [
                Meter(affine.translation.x),
                Meter(affine.translation.y),
                Meter(affine.translation.z),
            ],
        });
        Ok(())
    }
}

/// Qualified part id an anchor owner names inside `segments`:
/// a compose namespace anchors to its root (`None`), a
/// single-part operation to its qualified part id.
fn owner_part_id(def: &RecipeDef, owner: &str, segments: &[String]) -> Option<String> {
    def.parts.iter().find_map(|op| {
        if op.declared_name() == owner && !matches!(op, RecipeOp::Compose { .. }) {
            Some(qualify(segments, owner))
        } else {
            None
        }
    })
}

/// Expansion walk (phase B): emits parts and anchors in
/// declaration order under the cumulative `to_asset` affine.
/// Definitions and the composition chain were already validated
/// by the fingerprint walk; this walk re-checks the cycle guard
/// while descending and enforces the part, anchor and triangle
/// caps before anything is returned.
#[allow(clippy::too_many_arguments)]
fn expand_recipe(
    state: &mut Expansion<'_>,
    recipe_id: &str,
    def: &RecipeDef,
    params: &ParameterValues,
    seed: u64,
    segments: &[String],
    to_asset: &Affine3,
    stack: &mut Vec<String>,
) -> Result<(), ProceduralError> {
    let actor_base = def.actor.clone().unwrap_or_else(|| recipe_id.to_string());
    let actor = qualify(segments, &actor_base);
    for (index, op) in def.parts.iter().enumerate() {
        let path = format!("parts[{index}]");
        match op {
            RecipeOp::Shape {
                part,
                template,
                placement,
            } => {
                let (mesh, descriptor) = generate_shape(
                    template,
                    params,
                    &format!("{path}.template"),
                    state.budget,
                    state.ctx,
                )?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                state.emit(
                    qualify(segments, part),
                    actor.clone(),
                    part.clone(),
                    "shape",
                    mesh,
                    Some(descriptor),
                    &affine,
                    &path,
                )?;
            }
            RecipeOp::Rod {
                part,
                from,
                to,
                radius,
                segments: rod_segments,
                placement,
            } => {
                let rod = RodTemplate {
                    from: from.clone(),
                    to: to.clone(),
                    radius: radius.clone(),
                    segments: rod_segments.clone(),
                }
                .resolve(params, &path)?;
                let mesh = rod_between_points_with_context(&rod, state.budget, state.ctx)?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                state.emit(
                    qualify(segments, part),
                    actor.clone(),
                    part.clone(),
                    "rod",
                    mesh,
                    None,
                    &affine,
                    &path,
                )?;
            }
            RecipeOp::Extrude {
                part,
                profile,
                depth,
                twist,
                placement,
            } => {
                let extrude = ExtrudeTemplate {
                    profile: profile.clone(),
                    depth: depth.clone(),
                    twist: twist.clone(),
                }
                .resolve(params, &path)?;
                let mesh = extrude_profile_with_context(&extrude, state.budget, state.ctx)?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                state.emit(
                    qualify(segments, part),
                    actor.clone(),
                    part.clone(),
                    "extrusion",
                    mesh,
                    None,
                    &affine,
                    &path,
                )?;
            }
            RecipeOp::Sweep {
                part,
                template,
                support_spacing,
                placement,
            } => {
                let sweep = template.resolve(params, &format!("{path}.template"))?;
                let mesh = sweep_profile_with_context(&sweep, state.budget, state.ctx)?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                let part_id = qualify(segments, part);
                state.emit(
                    part_id.clone(),
                    actor.clone(),
                    part.clone(),
                    "sweep",
                    mesh,
                    None,
                    &affine,
                    &path,
                )?;
                if let Some(spacing_expr) = support_spacing {
                    let spacing =
                        spacing_expr.resolve(params, &format!("{path}.support_spacing"))?;
                    // Support stations by travelled arc length
                    // (SAI-165): stable ids owned by the rail
                    // part, moved by the same placement affine
                    // as the mesh. The end remainder stays
                    // available from `support_layout` itself.
                    let layout = support_layout(&sweep.path, spacing).map_err(|error| {
                        let datum = if error.path.as_deref() == Some("spacing") {
                            format!("{path}.support_spacing")
                        } else {
                            format!("{path}.template.path")
                        };
                        ProceduralError {
                            code: error.code,
                            message: error.message,
                            path: Some(datum),
                        }
                    })?;
                    for station in &layout.supports {
                        if state.anchors.len() >= MAX_RESOLVED_ANCHORS {
                            return Err(ProceduralError::at(
                                ANCHOR_LIMIT_EXCEEDED,
                                format!("resolution exceeds {MAX_RESOLVED_ANCHORS} anchors"),
                                &path,
                            ));
                        }
                        let name = format!("support_{}", station.index);
                        let id = qualify(segments, &name);
                        if !state.seen_anchors.insert(id.clone()) {
                            return Err(invalid(
                                format!(
                                    "support anchor `{name}` is emitted twice (a declared anchor may already use the name)"
                                ),
                                &path,
                            ));
                        }
                        let local_point = Vec3::new(
                            station.position[0].0,
                            station.position[1].0,
                            station.position[2].0,
                        );
                        let position = affine.apply_point(local_point);
                        state.anchors.push(ResolvedAnchor {
                            id,
                            name,
                            part_id: Some(part_id.clone()),
                            position: [Meter(position.x), Meter(position.y), Meter(position.z)],
                        });
                    }
                }
            }
            RecipeOp::Plate {
                part,
                template,
                placement,
            } => {
                let plate = template.resolve(params, &format!("{path}.template"))?;
                let mesh = plate_with_hole_with_context(&plate, state.budget, state.ctx)?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                let part_id = qualify(segments, part);
                state.emit(
                    part_id.clone(),
                    actor.clone(),
                    part.clone(),
                    "plate",
                    mesh,
                    None,
                    &affine,
                    &path,
                )?;
                // The hole axis anchor (SAI-166): stable id
                // owned by the plate part, at the hole center
                // mid-thickness, moved by the same placement
                // affine as the mesh. A blind plate never
                // reaches here (generation rejected it).
                let (hole_center, hole_depth) = match &plate.hole {
                    PlateHole::Through { center, .. } => (*center, plate.depth),
                    PlateHole::Blind { .. } => {
                        unreachable!("generation rejects blind holes")
                    }
                };
                if state.anchors.len() >= MAX_RESOLVED_ANCHORS {
                    return Err(ProceduralError::at(
                        ANCHOR_LIMIT_EXCEEDED,
                        format!("resolution exceeds {MAX_RESOLVED_ANCHORS} anchors"),
                        &path,
                    ));
                }
                let name = "hole_center".to_string();
                let id = qualify(segments, &name);
                if !state.seen_anchors.insert(id.clone()) {
                    return Err(invalid(
                        "the plate hole anchor `hole_center` is emitted twice (a declared anchor may already use the name)",
                        &path,
                    ));
                }
                let local_point = Vec3::new(hole_center[0].0, hole_depth.0 * 0.5, hole_center[1].0);
                let position = affine.apply_point(local_point);
                state.anchors.push(ResolvedAnchor {
                    id,
                    name,
                    part_id: Some(part_id),
                    position: [Meter(position.x), Meter(position.y), Meter(position.z)],
                });
            }
            RecipeOp::Repeat {
                part,
                template,
                count,
                step,
                placement,
            } => {
                let descriptor = template.resolve(params, &format!("{path}.template"))?;
                let step_meters = resolve_meters3(step, params, &format!("{path}.step"))?;
                let copies = count.resolve(params, &format!("{path}.count"))?;
                let meshes =
                    repeat_with_context(&descriptor, step_meters, copies, state.budget, state.ctx)?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                for (copy_index, mesh) in meshes.into_iter().enumerate() {
                    let leaf = format!("{part}-{copy_index}");
                    state.emit(
                        qualify(segments, &leaf),
                        actor.clone(),
                        leaf.clone(),
                        "repeat",
                        mesh,
                        Some(descriptor.clone()),
                        &affine,
                        &path,
                    )?;
                }
            }
            RecipeOp::Mirror {
                part,
                source,
                axis,
                placement,
            } => {
                let (mesh, _) = generate_geometry(
                    source,
                    params,
                    &format!("{path}.source"),
                    state.budget,
                    state.ctx,
                )?;
                let mirrored = mirror(&mesh, *axis, state.budget)?;
                let local = placement_affine(placement, params, &path)?;
                let affine = to_asset.compose(&local);
                state.emit(
                    qualify(segments, part),
                    actor.clone(),
                    part.clone(),
                    "mirror",
                    mirrored,
                    None,
                    &affine,
                    &path,
                )?;
            }
            RecipeOp::Compose {
                as_name,
                recipe,
                parameters,
                placement,
                seed: seed_override,
            } => {
                let child_id = recipe.as_str();
                let child_def = lookup(state.catalog, child_id, &format!("{path}.recipe"))?;
                if stack.iter().any(|active| active == child_id) {
                    return Err(ProceduralError::at(
                        RECIPE_CYCLE,
                        format!("recipe {child_id} composes itself (directly or transitively)"),
                        format!("{path}.recipe"),
                    ));
                }
                let child_params =
                    effective_params(child_def, child_id, parameters, Some(params), &path)?;
                let child_seed =
                    seed_override.unwrap_or_else(|| derive_seed(seed, as_name, child_id));
                let local = placement_affine(placement, params, &path)?;
                let child_to_asset = to_asset.compose(&local);
                let mut child_segments = segments.to_vec();
                child_segments.push(as_name.clone());
                stack.push(child_id.to_string());
                let expanded = expand_recipe(
                    state,
                    child_id,
                    child_def,
                    &child_params,
                    child_seed,
                    &child_segments,
                    &child_to_asset,
                    stack,
                );
                stack.pop();
                expanded?;
            }
        }
    }
    for (index, anchor) in def.anchors.iter().enumerate() {
        let path = format!("anchors[{index}]");
        if state.anchors.len() >= MAX_RESOLVED_ANCHORS {
            return Err(ProceduralError::at(
                ANCHOR_LIMIT_EXCEEDED,
                format!("resolution exceeds {MAX_RESOLVED_ANCHORS} anchors"),
                &path,
            ));
        }
        let local = resolve_vec3(&anchor.at, params, &format!("{path}.at"))?;
        let position = to_asset.apply_point(local);
        let id = qualify(segments, &anchor.name);
        if !state.seen_anchors.insert(id.clone()) {
            return Err(invalid(
                format!("anchor `{}` is emitted twice", anchor.name),
                &path,
            ));
        }
        state.anchors.push(ResolvedAnchor {
            id,
            name: anchor.name.clone(),
            part_id: anchor
                .part
                .as_deref()
                .and_then(|owner| owner_part_id(def, owner, segments)),
            position: [Meter(position.x), Meter(position.y), Meter(position.z)],
        });
    }
    Ok(())
}

fn invocation_assignments(invocation: &Invocation) -> BTreeMap<String, ParamAssignment> {
    invocation
        .parameters
        .iter()
        .map(|(name, value)| (name.clone(), ParamAssignment::Literal(value.clone())))
        .collect()
}

/// Fingerprint of one invocation under `generator_version`,
/// without building any geometry: validates the definition
/// chain, effective parameters (units, ranges, required),
/// missing references, cycles and depth. This is the pure
/// cache-key function [`resolve_cached`] consults first.
pub fn recipe_fingerprint(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    invocation: &Invocation,
    generator_version: u32,
) -> Result<RecipeFingerprint, ProceduralError> {
    let assignments = invocation_assignments(invocation);
    let mut stack: Vec<String> = Vec::new();
    let mut deps: BTreeMap<String, DependencyRecord> = BTreeMap::new();
    let (fingerprint, _) = fingerprint_walk(
        catalog,
        recipe_id,
        None,
        &assignments,
        invocation.seed,
        generator_version,
        0,
        &[],
        &mut stack,
        &mut deps,
    )?;
    Ok(fingerprint)
}

fn resolve_inner(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    invocation: &Invocation,
    budget: &Budget,
    ctx: &OperationContext,
    generator_version: u32,
) -> Result<ResolvedAsset, ProceduralError> {
    ctx.check()?;
    let assignments = invocation_assignments(invocation);
    let mut deps: BTreeMap<String, DependencyRecord> = BTreeMap::new();
    let mut walk_stack: Vec<String> = Vec::new();
    let (fingerprint, top_params) = fingerprint_walk(
        catalog,
        recipe_id,
        None,
        &assignments,
        invocation.seed,
        generator_version,
        0,
        &[],
        &mut walk_stack,
        &mut deps,
    )?;
    let def = lookup(catalog, recipe_id, "recipe")?;
    let mut state = Expansion {
        catalog,
        budget,
        ctx,
        parts: Vec::new(),
        anchors: Vec::new(),
        seen_ids: BTreeSet::new(),
        seen_actor_parts: BTreeSet::new(),
        seen_anchors: BTreeSet::new(),
        triangles: 0,
    };
    let mut stack = vec![recipe_id.to_string()];
    expand_recipe(
        &mut state,
        recipe_id,
        def,
        &top_params,
        invocation.seed,
        &[],
        &Affine3::identity(),
        &mut stack,
    )?;
    Ok(ResolvedAsset {
        recipe_id: recipe_id.to_string(),
        fingerprint,
        generator_version,
        recipe_revision: recipe_revision(def),
        seed: invocation.seed,
        parameters: top_params,
        parts: state.parts,
        anchors: state.anchors,
        dependencies: deps.into_values().collect(),
    })
}

/// Resolves `recipe_id` under `invocation`, `budget` and `ctx`
/// with an explicit generator version (the seam that simulates
/// a generator bump: every fingerprint rotates, no other input
/// changes).
pub fn resolve_with_generator_version(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    invocation: &Invocation,
    budget: &Budget,
    ctx: &OperationContext,
    generator_version: u32,
) -> Result<ResolvedAsset, ProceduralError> {
    resolve_inner(
        catalog,
        recipe_id,
        invocation,
        budget,
        ctx,
        generator_version,
    )
}

/// Resolves `recipe_id` under `invocation`, `budget` and `ctx`
/// with the current [`GENERATOR_VERSION`], charging one
/// operation unit per generated mesh. Cancellation or budget
/// exhaustion aborts with no partial asset.
pub fn resolve_with_context(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    invocation: &Invocation,
    budget: &Budget,
    ctx: &OperationContext,
) -> Result<ResolvedAsset, ProceduralError> {
    resolve_inner(
        catalog,
        recipe_id,
        invocation,
        budget,
        ctx,
        GENERATOR_VERSION,
    )
}

/// Resolves with an unlimited operation context, like the
/// other plain library entry points.
pub fn resolve(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    invocation: &Invocation,
    budget: &Budget,
) -> Result<ResolvedAsset, ProceduralError> {
    resolve_with_context(
        catalog,
        recipe_id,
        invocation,
        budget,
        &OperationContext::unlimited(),
    )
}

fn sat_add(left: usize, right: usize) -> usize {
    left.saturating_add(right)
}

fn sat_mul(left: usize, right: usize) -> usize {
    left.saturating_mul(right)
}

impl ResolvedAsset {
    /// Logical vertex count of the expanded asset: every
    /// emitted part counts separately, repeat copies included.
    /// This is the geometry a consumer expands to, tracked
    /// apart from the resident bytes the cache actually
    /// stores for the entry (see [`ResolutionCache`]).
    pub fn logical_vertices(&self) -> u64 {
        self.parts.iter().fold(0u64, |acc, part| {
            acc.saturating_add(part.mesh.vertices.len() as u64)
        })
    }
    /// Logical triangle count of the expanded asset (same
    /// per-part counting as [`Self::logical_vertices`]).
    pub fn logical_triangles(&self) -> u64 {
        self.parts.iter().fold(0u64, |acc, part| {
            acc.saturating_add(part.mesh.triangles() as u64)
        })
    }
    /// Byte size of the expanded asset if every part were
    /// materialized canonically (per part, vertices at
    /// `size_of::<Vertex>()` plus indices at `size_of::<u32>()`):
    /// the logical expansion a consumer receives, distinct
    /// from the lean resident estimate charged for storage.
    pub fn logical_expansion_bytes(&self) -> usize {
        self.parts.iter().fold(0usize, |acc, part| {
            sat_add(
                acc,
                sat_add(
                    sat_mul(part.mesh.vertices.len(), size_of::<Vertex>()),
                    sat_mul(part.mesh.indices.len(), size_of::<u32>()),
                ),
            )
        })
    }
    /// Estimated resident bytes of this asset value as
    /// stored: saturating sum of the value's own size, its
    /// string and parameter payloads, each part at
    /// `size_of::<ResolvedPart>()` plus its mesh buffers
    /// (`vertices × size_of::<Vertex>()`, `indices ×
    /// size_of::<u32>()`, an indexed-mesh descriptor's data
    /// when present) and each anchor and dependency at its
    /// `size_of` plus its strings. Buffers are charged at
    /// their lengths, so the charge is a pure function of
    /// the asset's content (a clone charges exactly as the
    /// original): capacity slack, allocator rounding and
    /// map-node internals are not counted — an accounting
    /// estimate with the error bounds the motion store's
    /// lean estimate documents, not an allocator-exact
    /// count, with the `size_of` allowances erring upward.
    /// The cache adds its key copies and bookkeeping on
    /// top (see [`ResolutionCache::resident_charge`]).
    pub fn estimated_resident_bytes(&self) -> usize {
        let mut total = size_of::<Self>();
        total = sat_add(total, self.recipe_id.len());
        total = sat_add(total, self.fingerprint.len());
        total = sat_add(total, self.recipe_revision.len());
        for (name, value) in &self.parameters {
            total = sat_add(total, name.len());
            total = sat_add(total, size_of::<ParamValue>());
            if let ParamValue::Choice(choice) = value {
                total = sat_add(total, choice.len());
            }
        }
        total = sat_add(total, sat_mul(self.parts.len(), size_of::<ResolvedPart>()));
        for part in &self.parts {
            total = sat_add(total, part.id.len());
            total = sat_add(total, part.actor.len());
            total = sat_add(total, part.part.len());
            total = sat_add(total, part.mesh.id.as_str().len());
            total = sat_add(total, part.mesh.source.len());
            total = sat_add(
                total,
                sat_mul(part.mesh.vertices.len(), size_of::<Vertex>()),
            );
            total = sat_add(total, sat_mul(part.mesh.indices.len(), size_of::<u32>()));
            if let Some(ShapeDescriptor::IndexedMesh(data)) = &part.descriptor {
                total = sat_add(total, sat_mul(data.vertices.len(), size_of::<[Meter; 3]>()));
                total = sat_add(total, sat_mul(data.indices.len(), size_of::<u32>()));
            }
        }
        total = sat_add(
            total,
            sat_mul(self.anchors.len(), size_of::<ResolvedAnchor>()),
        );
        for anchor in &self.anchors {
            total = sat_add(total, anchor.id.len());
            total = sat_add(total, anchor.name.len());
            if let Some(part_id) = &anchor.part_id {
                total = sat_add(total, part_id.len());
            }
        }
        total = sat_add(
            total,
            sat_mul(self.dependencies.len(), size_of::<DependencyRecord>()),
        );
        for dependency in &self.dependencies {
            total = sat_add(total, dependency.namespace.len());
            total = sat_add(total, dependency.recipe_id.len());
            total = sat_add(total, dependency.fingerprint.len());
        }
        total
    }
}

/// Default entry bound of a [`ResolutionCache`].
pub const DEFAULT_MAX_RESOLUTION_CACHE_ENTRIES: usize = 64;
/// Default resident-byte bound of a [`ResolutionCache`]:
/// charged bytes ([`ResolutionCache::resident_charge`])
/// retained across all entries. Sized to hold several
/// assets resolved under the default [`Budget`] at once
/// while still bounding growth; an asset charging more
/// than the whole budget resolves and returns uncached.
pub const DEFAULT_MAX_RESOLUTION_CACHE_RESIDENT_BYTES: usize = 64 * 1024 * 1024;

/// The two simultaneous bounds of a [`ResolutionCache`]
/// (SAI-161): at most `max_entries` retained resolutions
/// and at most `max_resident_bytes` of summed entry
/// charges ([`ResolutionCache::resident_charge`]).
/// Separate from the motion clip store budgets
/// (SAI-100/SAI-116): sharing a fingerprint or a budget
/// axis here never spends the clip store's allowance, and
/// vice versa. Zero in either bound admits nothing; that
/// is a configuration, never a wrap or an implicit
/// infinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolutionCacheLimits {
    /// Most resolutions retained at once.
    pub max_entries: usize,
    /// Most summed entry charge retained at once, in
    /// estimated resident bytes.
    pub max_resident_bytes: usize,
}

impl ResolutionCacheLimits {
    /// Cache limits of `max_entries` resolutions and
    /// `max_resident_bytes` charged resident bytes.
    pub fn new(max_entries: usize, max_resident_bytes: usize) -> Self {
        Self {
            max_entries,
            max_resident_bytes,
        }
    }
}

impl Default for ResolutionCacheLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_RESOLUTION_CACHE_ENTRIES,
            max_resident_bytes: DEFAULT_MAX_RESOLUTION_CACHE_RESIDENT_BYTES,
        }
    }
}

/// One stored resolution plus the charge and logical
/// expansion accounted for it at insertion (SAI-161). The
/// figures are recorded, never recomputed at eviction: a
/// stored asset cannot be mutated through the cache
/// (`get` lends `&ResolvedAsset`), so they stay exact for
/// the cache's whole accounting lifetime.
#[derive(Clone, Debug)]
struct CachedAsset {
    asset: ResolvedAsset,
    charge_bytes: usize,
    logical_vertices: u64,
    logical_triangles: u64,
}

/// Per-entry bookkeeping allowance in
/// [`ResolutionCache::resident_charge`] (SAI-161): the
/// FIFO queue's slot plus an amortized `BTreeMap` node
/// share. An allowance, not an exact count — map
/// internals are not the cache's contract.
const CACHE_BOOKKEEPING_OVERHEAD_BYTES: usize = 64;

/// In-memory resolution cache keyed by [`RecipeFingerprint`]:
/// the key already embodies recipe revision, effective
/// parameters, seed, dependencies and generator version, so an
/// edit to one recipe misses exactly its own and its
/// dependents' entries and hits everything unrelated.
///
/// Two bounds bind simultaneously (SAI-161):
/// [`ResolutionCacheLimits::max_entries`] entries and
/// [`ResolutionCacheLimits::max_resident_bytes`] of summed
/// entry charges. Admitting a resolution that would breach
/// either bound evicts oldest-inserted entries first (FIFO
/// insertion order; a hit does not refresh position), so
/// the same insertion sequence always evicts the same
/// entries. A resolution whose charge alone exceeds the
/// byte budget — or any resolution under a zero entry or
/// byte bound — is refused admission, stores nothing and
/// evicts nothing. Admission refusal never fails a
/// resolution: [`resolve_cached`] still returns the asset,
/// it simply does not retain it.
///
/// Resident and logical accounting are tracked separately:
/// `resident_bytes` sums the charges of retained entries
/// (what the cache stores; re-inserting an already-cached
/// fingerprint shares the one retained entry and charges
/// nothing twice), while `logical_vertices` and
/// `logical_triangles` sum the expanded geometry of the
/// retained entries, every emitted part counting (repeat
/// copies included). Distinct entries store distinct
/// allocations today, so equal-content meshes in different
/// entries charge in both figures; no cross-entry mesh
/// deduplication is implied. (Behavior change from the
/// pre-SAI-161 unbounded cache: `new`/`default` keep
/// their signatures and gain the default bounds on top,
/// and `insert` now keeps the first entry on a duplicate
/// fingerprint as its contract always stated, instead of
/// replacing it while reporting `false`.)
#[derive(Clone, Debug)]
pub struct ResolutionCache {
    entries: BTreeMap<RecipeFingerprint, CachedAsset>,
    /// Fingerprints in first-insertion order; the FIFO
    /// eviction queue. Its length always equals
    /// `entries.len()` and its charges sum to
    /// `resident_bytes` — every mutation path updates
    /// them together.
    insertion_order: VecDeque<RecipeFingerprint>,
    /// Summed entry charges of retained resolutions.
    resident_bytes: usize,
    /// Summed logical vertices of retained resolutions.
    logical_vertices: u64,
    /// Summed logical triangles of retained resolutions.
    logical_triangles: u64,
    max_entries: usize,
    max_resident_bytes: usize,
}

impl Default for ResolutionCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ResolutionCache {
    /// An empty cache under the default limits
    /// ([`DEFAULT_MAX_RESOLUTION_CACHE_ENTRIES`] entries
    /// and [`DEFAULT_MAX_RESOLUTION_CACHE_RESIDENT_BYTES`]
    /// charged resident bytes).
    pub fn new() -> Self {
        Self::with_limits(ResolutionCacheLimits::default())
    }
    /// An empty cache under `limits` (SAI-161).
    pub fn with_limits(limits: ResolutionCacheLimits) -> Self {
        Self {
            entries: BTreeMap::new(),
            insertion_order: VecDeque::new(),
            resident_bytes: 0,
            logical_vertices: 0,
            logical_triangles: 0,
            max_entries: limits.max_entries,
            max_resident_bytes: limits.max_resident_bytes,
        }
    }
    /// The bounds this cache admits under.
    pub fn limits(&self) -> ResolutionCacheLimits {
        ResolutionCacheLimits {
            max_entries: self.max_entries,
            max_resident_bytes: self.max_resident_bytes,
        }
    }
    /// Entry bound in retained resolutions.
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }
    /// Byte budget in charged resident bytes.
    pub fn max_resident_bytes(&self) -> usize {
        self.max_resident_bytes
    }
    /// Summed entry charges of the resolutions currently
    /// retained (the accounted resident cost; never above
    /// [`Self::max_resident_bytes`] except when the budget
    /// itself is `usize::MAX` and saturating addition has
    /// stuck — see [`Self::resident_charge`]).
    pub fn resident_bytes(&self) -> usize {
        self.resident_bytes
    }
    /// Summed logical vertices of the retained resolutions
    /// (expanded geometry, every emitted part counted;
    /// tracked separately from [`Self::resident_bytes`]).
    pub fn logical_vertices(&self) -> u64 {
        self.logical_vertices
    }
    /// Summed logical triangles of the retained resolutions
    /// (expanded geometry, every emitted part counted;
    /// tracked separately from [`Self::resident_bytes`]).
    pub fn logical_triangles(&self) -> u64 {
        self.logical_triangles
    }
    /// The charge a resolution would be accounted at if
    /// stored (SAI-161): the asset's
    /// [`ResolvedAsset::estimated_resident_bytes`] plus two
    /// copies of the fingerprint key (the map key and the
    /// FIFO queue entry) plus the bookkeeping allowance
    /// (`CACHE_BOOKKEEPING_OVERHEAD_BYTES`). The charge
    /// bounds *retained* cost; the transient buffers of
    /// resolving the asset itself are bounded by the
    /// caller's [`Budget`] and [`OperationContext`].
    pub fn resident_charge(asset: &ResolvedAsset) -> usize {
        sat_add(
            sat_add(
                asset.estimated_resident_bytes(),
                sat_mul(2, asset.fingerprint.len()),
            ),
            CACHE_BOOKKEEPING_OVERHEAD_BYTES,
        )
    }
    /// The cached asset for `fingerprint`, when present.
    /// This is the raw lookup: it applies no geometry
    /// budget. The budget-gated consumer path is
    /// [`resolve_cached`], which re-admits a hit under the
    /// caller's current [`Budget`] before cloning it.
    pub fn get(&self, fingerprint: &RecipeFingerprint) -> Option<&ResolvedAsset> {
        self.entries.get(fingerprint).map(|entry| &entry.asset)
    }
    /// Whether `fingerprint` is cached.
    pub fn contains(&self, fingerprint: &RecipeFingerprint) -> bool {
        self.entries.contains_key(fingerprint)
    }
    /// Stores `asset` under its own fingerprint and
    /// returns true when admitted. Re-inserting an
    /// already-cached fingerprint keeps the first entry
    /// and returns false (no growth, no eviction, no
    /// order refresh, no double charge: the shared entry
    /// is retained once). Admitting a new resolution that
    /// would breach the entry or byte bound evicts
    /// oldest-inserted entries (FIFO) until it fits. A
    /// resolution whose charge alone exceeds the byte
    /// budget, or any resolution under a zero bound,
    /// returns false, stores nothing and evicts nothing.
    pub fn insert(&mut self, asset: ResolvedAsset) -> bool {
        let fingerprint = asset.fingerprint.clone();
        if self.entries.contains_key(&fingerprint) {
            return false;
        }
        if self.max_entries == 0 {
            return false;
        }
        let charge = Self::resident_charge(&asset);
        if charge > self.max_resident_bytes {
            return false;
        }
        // Evict FIFO until both bounds admit the new
        // entry. Terminates: max_entries >= 1 and
        // charge <= budget, so the empty cache admits.
        while !self.insertion_order.is_empty()
            && (self.entries.len() >= self.max_entries
                || sat_add(self.resident_bytes, charge) > self.max_resident_bytes)
        {
            self.evict_oldest();
        }
        debug_assert_eq!(self.insertion_order.len(), self.entries.len());
        debug_assert!(self.entries.len() < self.max_entries);
        debug_assert!(sat_add(self.resident_bytes, charge) <= self.max_resident_bytes);
        let logical_vertices = asset.logical_vertices();
        let logical_triangles = asset.logical_triangles();
        self.resident_bytes = sat_add(self.resident_bytes, charge);
        self.logical_vertices = self.logical_vertices.saturating_add(logical_vertices);
        self.logical_triangles = self.logical_triangles.saturating_add(logical_triangles);
        self.insertion_order.push_back(fingerprint.clone());
        self.entries.insert(
            fingerprint,
            CachedAsset {
                asset,
                charge_bytes: charge,
                logical_vertices,
                logical_triangles,
            },
        );
        true
    }
    /// Number of cached resolutions.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// Whether the cache holds nothing.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops the oldest-inserted entry and subtracts its
    /// recorded charge and logical expansion. Saturating
    /// subtraction keeps a (should-be-impossible)
    /// accounting drift from wrapping; the queue, map and
    /// counters invariant is maintained by every caller
    /// path here.
    fn evict_oldest(&mut self) {
        if let Some(oldest) = self.insertion_order.pop_front()
            && let Some(evicted) = self.entries.remove(&oldest)
        {
            self.resident_bytes = self.resident_bytes.saturating_sub(evicted.charge_bytes);
            self.logical_vertices = self
                .logical_vertices
                .saturating_sub(evicted.logical_vertices);
            self.logical_triangles = self
                .logical_triangles
                .saturating_sub(evicted.logical_triangles);
        }
    }
}

/// Re-admits a cached asset under the caller's CURRENT
/// `budget` by counts only (SAI-161): per-part vertex and
/// triangle counts through [`Budget::check_estimate`],
/// the summed triangle total after each part, and the
/// part and anchor caps — the same stable codes, messages
/// and boundary rule (`>` refuses, equality admits) the
/// cold expansion enforces. No mesh is cloned, validated
/// in depth or allocated here, so a refused hit costs the
/// lookup already charged and nothing else. Assets the
/// resolver produced satisfy the part and anchor caps by
/// construction; those two checks guard hand-inserted
/// entries. (A cold repeat trips its total check inside
/// the repeat operation with its copy-count message; the
/// code and limit enforced here are the same.)
fn check_asset_against_budget(
    asset: &ResolvedAsset,
    budget: &Budget,
) -> Result<(), ProceduralError> {
    if asset.parts.len() > MAX_PARTS {
        return Err(ProceduralError::at(
            PART_LIMIT_EXCEEDED,
            format!("resolution exceeds {MAX_PARTS} parts"),
            format!("parts[{MAX_PARTS}]"),
        ));
    }
    if asset.anchors.len() > MAX_RESOLVED_ANCHORS {
        return Err(ProceduralError::at(
            ANCHOR_LIMIT_EXCEEDED,
            format!("resolution exceeds {MAX_RESOLVED_ANCHORS} anchors"),
            format!("anchors[{MAX_RESOLVED_ANCHORS}]"),
        ));
    }
    let mut total_triangles: u64 = 0;
    for part in &asset.parts {
        budget.check_estimate(
            u32::try_from(part.mesh.vertices.len()).unwrap_or(u32::MAX),
            u32::try_from(part.mesh.triangles()).unwrap_or(u32::MAX),
        )?;
        total_triangles = total_triangles.saturating_add(part.mesh.triangles() as u64);
        if total_triangles > u64::from(budget.max_total_triangles) {
            return Err(ProceduralError::new(
                TOTAL_BUDGET_EXCEEDED,
                format!(
                    "the resolved asset needs {total_triangles} triangles and the total budget allows {}",
                    budget.max_total_triangles
                ),
            ));
        }
    }
    Ok(())
}

/// Resolves through `cache`: consults cancellation first
/// (parity with the cold path), computes the fingerprint,
/// charges one operation unit for the lookup and, under
/// the supplied context, applies the actual work — a hit
/// re-admits the cached asset under the CURRENT `budget`
/// by counts (see `check_asset_against_budget`) and only
/// then clones it, so cold and warm enforce identical
/// output limits and a refused hit neither clones nor
/// recomputes (its entry is kept for a later call under a
/// fitting budget); a miss resolves fully under `budget`
/// and `ctx` and offers the asset to the cache, whose
/// admission (bounds, FIFO eviction) never changes the
/// returned asset. A miss on one recipe never evicts or
/// alters entries for unrelated recipes beyond the FIFO
/// order the admission bounds dictate.
pub fn resolve_cached(
    catalog: &BTreeMap<String, RecipeDef>,
    recipe_id: &str,
    invocation: &Invocation,
    budget: &Budget,
    ctx: &OperationContext,
    cache: &mut ResolutionCache,
) -> Result<ResolvedAsset, ProceduralError> {
    ctx.check()?;
    let fingerprint = recipe_fingerprint(catalog, recipe_id, invocation, GENERATOR_VERSION)?;
    ctx.charge(1)?;
    if let Some(hit) = cache.get(&fingerprint) {
        check_asset_against_budget(hit, budget)?;
        return Ok(hit.clone());
    }
    let asset = resolve_with_context(catalog, recipe_id, invocation, budget, ctx)?;
    debug_assert_eq!(asset.fingerprint, fingerprint);
    cache.insert(asset.clone());
    Ok(asset)
}

#[cfg(test)]
mod tests {
    use super::super::schema::{
        AngleExpr, GeometryTemplate, INVALID_PARAMETER, ParamAssignment, ParamDef, ParamKind,
        ParamValue, ScalarExpr,
    };
    use super::*;
    use crate::cinematic_composition::RecipeRef;
    use crate::geometry::meshgen::{MirrorAxis, generate, mirror};
    use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};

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
    fn count_param(name: &str, min: u32, max: u32, default: u32) -> ParamDef {
        ParamDef {
            name: name.to_string(),
            kind: ParamKind::Count { min, max },
            default: Some(ParamValue::Count(default)),
        }
    }
    fn placement_at(offset: [LengthExpr; 3]) -> PlacementSpec {
        PlacementSpec {
            offset,
            ..PlacementSpec::default()
        }
    }

    fn bollard() -> RecipeDef {
        RecipeDef {
            version: 1,
            description: "Harbor bollard".to_string(),
            provenance: "tests".to_string(),
            actor: None,
            parameters: vec![
                length_param("height", 0.5, 4.0, 1.2),
                length_param("radius", 0.05, 1.0, 0.3),
                length_param("top_y", 0.0, 5.0, 1.55),
                count_param("segments", 3, 64, 16),
            ],
            parts: vec![
                RecipeOp::Shape {
                    part: "post".to_string(),
                    template: ShapeTemplate::Cylinder {
                        radius: pref("radius"),
                        height: pref("height"),
                        segments: CountExpr::Param("segments".to_string()),
                    },
                    placement: PlacementSpec::default(),
                },
                RecipeOp::Shape {
                    part: "cap".to_string(),
                    template: ShapeTemplate::Sphere {
                        radius: lit(0.35),
                        segments: CountExpr::Literal(16),
                        rings: CountExpr::Literal(12),
                    },
                    placement: placement_at([lit(0.0), pref("top_y"), lit(0.0)]),
                },
            ],
            anchors: vec![super::super::schema::AnchorDef {
                name: "top".to_string(),
                at: [lit(0.0), pref("top_y"), lit(0.0)],
                part: Some("cap".to_string()),
            }],
        }
    }

    fn arm() -> RecipeDef {
        RecipeDef {
            version: 1,
            description: "Arm segment".to_string(),
            provenance: String::new(),
            actor: Some("arm".to_string()),
            parameters: vec![length_param("reach", 0.1, 2.0, 0.6)],
            parts: vec![
                RecipeOp::Shape {
                    part: "upper".to_string(),
                    template: ShapeTemplate::Capsule {
                        radius: lit(0.08),
                        length: pref("reach"),
                        segments: CountExpr::Literal(12),
                        hemisphere_rings: CountExpr::Literal(6),
                    },
                    placement: PlacementSpec::default(),
                },
                RecipeOp::Shape {
                    part: "hand".to_string(),
                    template: ShapeTemplate::Sphere {
                        radius: lit(0.09),
                        segments: CountExpr::Literal(12),
                        rings: CountExpr::Literal(8),
                    },
                    placement: placement_at([lit(0.0), pref("reach"), lit(0.0)]),
                },
            ],
            anchors: vec![super::super::schema::AnchorDef {
                name: "grip".to_string(),
                at: [lit(0.0), pref("reach"), lit(0.0)],
                part: Some("hand".to_string()),
            }],
        }
    }

    fn figure() -> RecipeDef {
        let mut parameters: BTreeMap<String, ParamAssignment> = BTreeMap::new();
        parameters.insert(
            "reach".to_string(),
            ParamAssignment::Param("reach".to_string()),
        );
        let mut right_parameters: BTreeMap<String, ParamAssignment> = BTreeMap::new();
        right_parameters.insert(
            "reach".to_string(),
            ParamAssignment::Literal(ParamValue::Length(Meter(0.5))),
        );
        RecipeDef {
            version: 1,
            description: "Figure".to_string(),
            provenance: String::new(),
            actor: None,
            parameters: vec![length_param("reach", 0.1, 2.0, 0.8)],
            parts: vec![
                RecipeOp::Shape {
                    part: "torso".to_string(),
                    template: ShapeTemplate::Box {
                        size: [lit(0.4), lit(0.6), lit(0.25)],
                    },
                    placement: PlacementSpec::default(),
                },
                RecipeOp::Compose {
                    as_name: "left".to_string(),
                    recipe: RecipeRef::new("arm"),
                    parameters,
                    placement: placement_at([lit(-0.3), lit(0.0), lit(0.0)]),
                    seed: None,
                },
                RecipeOp::Compose {
                    as_name: "right".to_string(),
                    recipe: RecipeRef::new("arm"),
                    parameters: right_parameters,
                    placement: placement_at([lit(0.3), lit(0.0), lit(0.0)]),
                    seed: None,
                },
            ],
            anchors: Vec::new(),
        }
    }

    fn fence() -> RecipeDef {
        RecipeDef {
            version: 1,
            description: "Fence run".to_string(),
            provenance: String::new(),
            actor: None,
            parameters: vec![count_param("posts", 1, 256, 4)],
            parts: vec![RecipeOp::Repeat {
                part: "post".to_string(),
                template: ShapeTemplate::Cylinder {
                    radius: lit(0.06),
                    height: lit(1.0),
                    segments: CountExpr::Literal(8),
                },
                count: CountExpr::Param("posts".to_string()),
                step: [lit(1.5), lit(0.0), lit(0.0)],
                placement: PlacementSpec::default(),
            }],
            anchors: Vec::new(),
        }
    }

    fn catalog_with(entries: Vec<(&str, RecipeDef)>) -> BTreeMap<String, RecipeDef> {
        entries
            .into_iter()
            .map(|(id, def)| (id.to_string(), def))
            .collect()
    }

    fn invocation_with(parameters: Vec<(&str, ParamValue)>, seed: u64) -> Invocation {
        Invocation {
            parameters: parameters
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect(),
            seed,
        }
    }

    fn part_ids(asset: &ResolvedAsset) -> Vec<&str> {
        asset.parts.iter().map(|part| part.id.as_str()).collect()
    }

    /// AC1/AC2 determinism: equal inputs resolve byte-identical
    /// assets (meshes, ids, anchors, canonical JSON) twice over.
    #[test]
    fn resolution_is_deterministic_byte_identical() {
        let catalog = catalog_with(vec![("bollard", bollard())]);
        let invocation = Invocation::default();
        let first = resolve(&catalog, "bollard", &invocation, &Budget::default()).unwrap();
        let second = resolve(&catalog, "bollard", &invocation, &Budget::default()).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.fingerprint, second.fingerprint);
        assert_eq!(first.fingerprint.as_str().len(), 64);
        for (a, b) in first.parts.iter().zip(second.parts.iter()) {
            assert_eq!(a.mesh.canonical_bytes(), b.mesh.canonical_bytes());
            assert_eq!(a.mesh.id, b.mesh.id);
        }
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            serde_json::to_string(&second).unwrap()
        );
    }

    /// AC1 (stable part IDs): declaration order, SAI-070
    /// actor/part identity and mesh kinds are stable and exact.
    #[test]
    fn part_ids_and_actor_part_identity_are_stable() {
        let catalog = catalog_with(vec![("bollard", bollard())]);
        let asset = resolve(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
        assert_eq!(part_ids(&asset), ["post", "cap"]);
        let identities: Vec<(&str, &str, &str)> = asset
            .parts
            .iter()
            .map(|part| (part.actor.as_str(), part.part.as_str(), part.kind))
            .collect();
        assert_eq!(
            identities,
            [("bollard", "post", "shape"), ("bollard", "cap", "shape")]
        );
        assert!(asset.parts[0].descriptor.is_some());
        assert_eq!(asset.anchors.len(), 1);
        assert_eq!(asset.anchors[0].id, "top");
        assert_eq!(asset.anchors[0].part_id.as_deref(), Some("cap"));
        assert_eq!(asset.anchors[0].position[1].0, 1.55);
    }

    /// AC (fingerprint sensitivity): a parameter override, the
    /// seed, the generator version and a definition edit each
    /// rotate the fingerprint; restoring the input restores it.
    #[test]
    fn fingerprint_changes_iff_inputs_change() {
        let catalog = catalog_with(vec![("bollard", bollard())]);
        let base = recipe_fingerprint(
            &catalog,
            "bollard",
            &Invocation::default(),
            GENERATOR_VERSION,
        )
        .unwrap();
        let taller = invocation_with(vec![("height", ParamValue::Length(Meter(2.0)))], 0);
        assert_ne!(
            recipe_fingerprint(&catalog, "bollard", &taller, GENERATOR_VERSION).unwrap(),
            base
        );
        let seeded = invocation_with(vec![], 42);
        assert_ne!(
            recipe_fingerprint(&catalog, "bollard", &seeded, GENERATOR_VERSION).unwrap(),
            base
        );
        assert_ne!(
            recipe_fingerprint(
                &catalog,
                "bollard",
                &Invocation::default(),
                GENERATOR_VERSION + 1
            )
            .unwrap(),
            base
        );
        assert_eq!(
            recipe_fingerprint(
                &catalog,
                "bollard",
                &Invocation::default(),
                GENERATOR_VERSION
            )
            .unwrap(),
            base
        );

        let mut edited = catalog.clone();
        edited.get_mut("bollard").unwrap().description = "edited".to_string();
        assert_ne!(
            recipe_fingerprint(
                &edited,
                "bollard",
                &Invocation::default(),
                GENERATOR_VERSION
            )
            .unwrap(),
            base
        );
    }

    /// AC3 isolation: editing a leaf dependency rotates its own
    /// fingerprint and its dependent's, and leaves an unrelated
    /// recipe's fingerprint untouched.
    #[test]
    fn unrelated_recipe_fingerprint_survives_dependency_change() {
        let before = catalog_with(vec![
            ("arm", arm()),
            ("figure", figure()),
            ("bollard", bollard()),
        ]);
        let figure_before =
            recipe_fingerprint(&before, "figure", &Invocation::default(), GENERATOR_VERSION)
                .unwrap();
        let bollard_before = recipe_fingerprint(
            &before,
            "bollard",
            &Invocation::default(),
            GENERATOR_VERSION,
        )
        .unwrap();
        let arm_before =
            recipe_fingerprint(&before, "arm", &Invocation::default(), GENERATOR_VERSION).unwrap();

        let mut after = before.clone();
        let arm_def = after.get_mut("arm").unwrap();
        arm_def.parameters[0].default = Some(ParamValue::Length(Meter(0.7)));

        assert_eq!(
            recipe_fingerprint(&after, "bollard", &Invocation::default(), GENERATOR_VERSION)
                .unwrap(),
            bollard_before
        );
        assert_ne!(
            recipe_fingerprint(&after, "figure", &Invocation::default(), GENERATOR_VERSION)
                .unwrap(),
            figure_before
        );
        assert_ne!(
            recipe_fingerprint(&after, "arm", &Invocation::default(), GENERATOR_VERSION).unwrap(),
            arm_before
        );
    }

    /// AC3: the cache is keyed by fingerprint — a hit serves the
    /// identical asset for one lookup charge, and a changed
    /// dependency misses without evicting unrelated entries.
    #[test]
    fn cache_hits_by_fingerprint_and_isolates_entries() {
        let catalog = catalog_with(vec![
            ("arm", arm()),
            ("figure", figure()),
            ("bollard", bollard()),
        ]);
        let mut cache = ResolutionCache::new();
        let ctx = OperationContext::new(1000);
        let first = resolve_cached(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        assert_eq!(cache.len(), 1);
        let used_after_miss = ctx.used();
        let second = resolve_cached(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        assert_eq!(first, second);
        assert_eq!(cache.len(), 1);
        assert_eq!(
            ctx.used(),
            used_after_miss + 1,
            "a hit charges only the lookup"
        );

        let bollard = resolve_cached(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        let mut changed = catalog.clone();
        changed.get_mut("arm").unwrap().description = "edited arm".to_string();
        let figure_new = resolve_cached(
            &changed,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        assert_ne!(figure_new.fingerprint, first.fingerprint);
        let bollard_again = resolve_cached(
            &changed,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        assert_eq!(bollard_again, bollard);
        assert!(cache.contains(&bollard.fingerprint));
    }

    /// AC2 (nesting): composed parts and anchors are qualified,
    /// parent parameters forward into children, literal child
    /// overrides stay independent, and compose placements move
    /// anchors in asset space.
    #[test]
    fn nested_compose_qualifies_and_forwards_parameters() {
        let catalog = catalog_with(vec![("arm", arm()), ("figure", figure())]);
        let asset = resolve(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
        assert_eq!(
            part_ids(&asset),
            [
                "torso",
                "left/upper",
                "left/hand",
                "right/upper",
                "right/hand"
            ]
        );
        let left_upper = &asset.parts[1];
        assert_eq!(left_upper.actor, "left/arm");
        assert_eq!(left_upper.part, "upper");
        // Forwarded reach (figure default 0.8) drives the capsule.
        match &left_upper.descriptor {
            Some(ShapeDescriptor::Capsule { length, .. }) => {
                assert_eq!(length.0, 0.8)
            }
            other => panic!("expected left capsule, got {other:?}"),
        }
        // The right arm keeps its literal 0.5.
        match &asset.parts[3].descriptor {
            Some(ShapeDescriptor::Capsule { length, .. }) => {
                assert_eq!(length.0, 0.5)
            }
            other => panic!("expected right capsule, got {other:?}"),
        }
        let anchor_ids: Vec<&str> = asset
            .anchors
            .iter()
            .map(|anchor| anchor.id.as_str())
            .collect();
        assert_eq!(anchor_ids, ["left/grip", "right/grip"]);
        assert_eq!(asset.anchors[0].position[1].0, 0.8);
        assert_eq!(asset.anchors[0].position[0].0, -0.3);
        assert_eq!(asset.anchors[1].position[1].0, 0.5);
        assert_eq!(asset.anchors[1].position[0].0, 0.3);
        assert_eq!(asset.dependencies.len(), 2);
    }

    /// AC2: a compose referencing an undeclared recipe is an
    /// explicit missing reference, at fingerprint and resolve.
    #[test]
    fn compose_missing_reference_is_rejected() {
        let mut ghost = figure();
        ghost.parts[1] = RecipeOp::Compose {
            as_name: "left".to_string(),
            recipe: RecipeRef::new("ghost"),
            parameters: BTreeMap::new(),
            placement: PlacementSpec::default(),
            seed: None,
        };
        let catalog = catalog_with(vec![("arm", arm()), ("figure", ghost)]);
        let error = recipe_fingerprint(
            &catalog,
            "figure",
            &Invocation::default(),
            GENERATOR_VERSION,
        )
        .unwrap_err();
        assert_eq!(error.code, UNKNOWN_RECIPE, "{error}");
        let error = resolve(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, UNKNOWN_RECIPE, "{error}");
        let error = resolve(
            &catalog,
            "absent",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, UNKNOWN_RECIPE, "{error}");
    }

    /// AC2: cyclic composition and over-deep nesting are
    /// rejected with their stable codes.
    #[test]
    fn compose_cycle_and_depth_limits_are_rejected() {
        fn leaf_recipe(child: Option<&str>) -> RecipeDef {
            let parts = match child {
                Some(child) => vec![RecipeOp::Compose {
                    as_name: "next".to_string(),
                    recipe: RecipeRef::new(child),
                    parameters: BTreeMap::new(),
                    placement: PlacementSpec::default(),
                    seed: None,
                }],
                None => vec![RecipeOp::Shape {
                    part: "tip".to_string(),
                    template: ShapeTemplate::Box {
                        size: [lit(1.0), lit(1.0), lit(1.0)],
                    },
                    placement: PlacementSpec::default(),
                }],
            };
            RecipeDef {
                version: 1,
                description: String::new(),
                provenance: String::new(),
                actor: None,
                parameters: Vec::new(),
                parts,
                anchors: Vec::new(),
            }
        }

        let cyclic = catalog_with(vec![
            ("alpha", leaf_recipe(Some("beta"))),
            ("beta", leaf_recipe(Some("alpha"))),
        ]);
        let error = recipe_fingerprint(&cyclic, "alpha", &Invocation::default(), GENERATOR_VERSION)
            .unwrap_err();
        assert_eq!(error.code, RECIPE_CYCLE, "{error}");

        let mut deep: BTreeMap<String, RecipeDef> = BTreeMap::new();
        for index in 0..11 {
            let child = if index < 10 {
                Some(format!("r{}", index + 1))
            } else {
                None
            };
            deep.insert(format!("r{index}"), leaf_recipe(child.as_deref()));
        }
        let error =
            recipe_fingerprint(&deep, "r0", &Invocation::default(), GENERATOR_VERSION).unwrap_err();
        assert_eq!(error.code, RECURSION_LIMIT_EXCEEDED, "{error}");
    }

    /// AC2 (repeat): copies are indexed parts whose mesh
    /// vertices step by the declared step; the count parameter
    /// drives the emission.
    #[test]
    fn repeat_emits_indexed_parts_with_stepped_geometry() {
        let catalog = catalog_with(vec![("fence", fence())]);
        let asset = resolve(
            &catalog,
            "fence",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
        assert_eq!(part_ids(&asset), ["post-0", "post-1", "post-2", "post-3"]);
        assert!(asset.parts.iter().all(|part| part.kind == "repeat"));
        let min_x = |part: &ResolvedPart| {
            part.mesh
                .vertices
                .iter()
                .map(|vertex| vertex.position[0])
                .fold(f32::MAX, f32::min)
        };
        assert!((min_x(&asset.parts[1]) - min_x(&asset.parts[0]) - 1.5).abs() < 1e-6);
        assert!((min_x(&asset.parts[3]) - min_x(&asset.parts[0]) - 4.5).abs() < 1e-6);

        let seven = invocation_with(vec![("posts", ParamValue::Count(7))], 0);
        let asset = resolve(&catalog, "fence", &seven, &Budget::default()).unwrap();
        assert_eq!(asset.parts.len(), 7);
    }

    /// AC2 (bounds): a repeat count past the SAI-069 cap and an
    /// asset over the total triangle budget are rejected with
    /// the geometry codes, before any asset exists.
    #[test]
    fn repeat_and_total_budgets_are_enforced() {
        let mut greedy = fence();
        greedy.parts[0] = RecipeOp::Repeat {
            part: "post".to_string(),
            template: ShapeTemplate::Cylinder {
                radius: lit(0.06),
                height: lit(1.0),
                segments: CountExpr::Literal(8),
            },
            count: CountExpr::Literal(300),
            step: [lit(1.5), lit(0.0), lit(0.0)],
            placement: PlacementSpec::default(),
        };
        let catalog = catalog_with(vec![("fence", greedy)]);
        let error = resolve(
            &catalog,
            "fence",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, crate::geometry::INVALID_DIMENSION, "{error}");

        let catalog = catalog_with(vec![("bollard", bollard())]);
        let tight = Budget {
            max_total_triangles: 10,
            ..Budget::default()
        };
        let error = resolve(&catalog, "bollard", &Invocation::default(), &tight).unwrap_err();
        assert_eq!(error.code, TOTAL_BUDGET_EXCEEDED, "{error}");
    }

    /// AC2 (mirror): the emitted mesh is exactly the SAI-069
    /// mirror of the generated source mesh.
    #[test]
    fn mirror_emits_the_sai069_reflection() {
        let recipe = RecipeDef {
            version: 1,
            description: String::new(),
            provenance: String::new(),
            actor: None,
            parameters: vec![length_param("radius", 0.05, 1.0, 0.4)],
            parts: vec![RecipeOp::Mirror {
                part: "lens".to_string(),
                source: GeometryTemplate::Shape(ShapeTemplate::Sphere {
                    radius: pref("radius"),
                    segments: CountExpr::Literal(12),
                    rings: CountExpr::Literal(8),
                }),
                axis: MirrorAxis::X,
                placement: PlacementSpec::default(),
            }],
            anchors: Vec::new(),
        };
        let catalog = catalog_with(vec![("lens-kit", recipe)]);
        let asset = resolve(
            &catalog,
            "lens-kit",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
        assert_eq!(asset.parts.len(), 1);
        assert_eq!(asset.parts[0].kind, "mirror");
        let source = generate(
            &ShapeDescriptor::Sphere {
                radius: Meter(0.4),
                segments: 12,
                rings: 8,
            },
            &Budget::default(),
        )
        .unwrap();
        let expected = mirror(&source, MirrorAxis::X, &Budget::default()).unwrap();
        assert_eq!(asset.parts[0].mesh, expected);
        assert_ne!(
            asset.parts[0].mesh.canonical_bytes(),
            source.canonical_bytes()
        );
    }

    /// AC1: rod and extrusion operations resolve through the
    /// SAI-069 operations and report their mesh kinds.
    #[test]
    fn rod_and_extrude_operations_resolve() {
        let recipe = RecipeDef {
            version: 1,
            description: String::new(),
            provenance: String::new(),
            actor: None,
            parameters: vec![length_param("span", 0.5, 5.0, 2.0)],
            parts: vec![
                RecipeOp::Rod {
                    part: "beam".to_string(),
                    from: [lit(0.0), lit(0.0), lit(0.0)],
                    to: [pref("span"), lit(0.0), lit(0.0)],
                    radius: lit(0.05),
                    segments: CountExpr::Literal(12),
                    placement: PlacementSpec::default(),
                },
                RecipeOp::Extrude {
                    part: "slab".to_string(),
                    profile: vec![
                        [lit(-0.5), lit(-0.5)],
                        [lit(0.5), lit(-0.5)],
                        [lit(0.5), lit(0.5)],
                        [lit(-0.5), lit(0.5)],
                    ],
                    depth: lit(0.1),
                    twist: AngleExpr::Literal(crate::geometry::Radian::ZERO),
                    placement: PlacementSpec::default(),
                },
            ],
            anchors: Vec::new(),
        };
        let catalog = catalog_with(vec![("frame", recipe)]);
        let asset = resolve(
            &catalog,
            "frame",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
        assert_eq!(part_ids(&asset), ["beam", "slab"]);
        assert_eq!(asset.parts[0].kind, "rod");
        assert_eq!(asset.parts[0].mesh.source, "rod");
        assert_eq!(asset.parts[1].kind, "extrusion");
        assert_eq!(asset.parts[1].mesh.source, "extrusion");
        assert!(asset.parts[0].descriptor.is_none());
    }

    /// AC1 bounds at invocation: out-of-range, unknown,
    /// wrong-unit and missing-required overrides are rejected;
    /// a value inside the parameter range but invalid for the
    /// descriptor surfaces the SAI-069 code.
    #[test]
    fn invocation_bounds_reject_bad_overrides() {
        let catalog = catalog_with(vec![("bollard", bollard())]);
        let out_of_range = invocation_with(vec![("height", ParamValue::Length(Meter(99.0)))], 0);
        assert_eq!(
            resolve(&catalog, "bollard", &out_of_range, &Budget::default())
                .unwrap_err()
                .code,
            INVALID_PARAMETER
        );
        let unknown = invocation_with(vec![("widht", ParamValue::Length(Meter(1.0)))], 0);
        assert_eq!(
            resolve(&catalog, "bollard", &unknown, &Budget::default())
                .unwrap_err()
                .code,
            INVALID_PARAMETER
        );
        let wrong_unit = invocation_with(vec![("height", ParamValue::Count(3))], 0);
        assert_eq!(
            resolve(&catalog, "bollard", &wrong_unit, &Budget::default())
                .unwrap_err()
                .code,
            INVALID_PARAMETER
        );
        let non_finite = invocation_with(vec![("height", ParamValue::Length(Meter(f32::NAN)))], 0);
        assert_eq!(
            resolve(&catalog, "bollard", &non_finite, &Budget::default())
                .unwrap_err()
                .code,
            INVALID_PARAMETER
        );

        // Required parameter: no default, must be supplied.
        let mut required = bollard();
        required.parameters[0].default = None;
        let catalog = catalog_with(vec![("bollard", required)]);
        assert_eq!(
            resolve(
                &catalog,
                "bollard",
                &Invocation::default(),
                &Budget::default()
            )
            .unwrap_err()
            .code,
            INVALID_PARAMETER
        );

        // radius 0 is inside the parameter range (min 0.05 is
        // not; use a dedicated range) but invalid for a sphere.
        let mut zeroable = bollard();
        zeroable.parameters[1].kind = ParamKind::Length {
            min: Meter(0.0),
            max: Meter(1.0),
        };
        zeroable.parameters[1].default = Some(ParamValue::Length(Meter(0.3)));
        zeroable.parts[0] = RecipeOp::Shape {
            part: "post".to_string(),
            template: ShapeTemplate::Sphere {
                radius: pref("radius"),
                segments: CountExpr::Literal(12),
                rings: CountExpr::Literal(8),
            },
            placement: PlacementSpec::default(),
        };
        let catalog = catalog_with(vec![("ball", zeroable)]);
        let zero = invocation_with(vec![("radius", ParamValue::Length(Meter(0.0)))], 0);
        assert_eq!(
            resolve(&catalog, "ball", &zero, &Budget::default())
                .unwrap_err()
                .code,
            crate::geometry::INVALID_DIMENSION
        );
    }

    /// SAI-070 placement: pivot, rotation and scale from the
    /// spec compose into the emitted affine exactly as
    /// `LocalTransform::affine` computes it; a non-positive
    /// scale is rejected with the SAI-070 code.
    #[test]
    fn placement_pivot_rotation_scale_compose_as_sai070() {
        let half = core::f32::consts::FRAC_PI_4.sin();
        let mut recipe = bollard();
        recipe.parts[0] = RecipeOp::Shape {
            part: "post".to_string(),
            template: ShapeTemplate::Box {
                size: [lit(1.0), lit(2.0), lit(1.0)],
            },
            placement: PlacementSpec {
                offset: [lit(1.0), lit(2.0), lit(3.0)],
                pivot: Some([lit(0.0), lit(1.0), lit(0.0)]),
                rotation: Some([0.0, half, 0.0, half]),
                scale: Some([
                    ScalarExpr::Literal(2.0),
                    ScalarExpr::Literal(1.0),
                    ScalarExpr::Literal(1.0),
                ]),
            },
        };
        let catalog = catalog_with(vec![("bollard", recipe)]);
        let asset = resolve(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
        let expected = LocalTransform {
            rotation: Some([0.0, half, 0.0, half]),
            scale: Some([2.0, 1.0, 1.0]),
            pivot: Some([Meter(0.0), Meter(1.0), Meter(0.0)]),
        }
        .affine(Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(
            asset.parts[0].placement_linear,
            expected.linear.to_cols_array_2d()
        );
        assert_eq!(
            asset.parts[0].placement_translation,
            [
                Meter(expected.translation.x),
                Meter(expected.translation.y),
                Meter(expected.translation.z)
            ]
        );

        // A zero scale component (inside a permissive scalar
        // range) is rejected by the SAI-070 transform rules.
        let mut bad_scale = bollard();
        if let RecipeOp::Shape { placement, .. } = &mut bad_scale.parts[0] {
            placement.scale = Some([
                ScalarExpr::Literal(0.0),
                ScalarExpr::Literal(1.0),
                ScalarExpr::Literal(1.0),
            ]);
        }
        let catalog = catalog_with(vec![("bollard", bad_scale)]);
        let error = resolve(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap_err();
        assert_eq!(
            error.code,
            crate::modules::transforms::INVALID_TRANSFORM,
            "{error}"
        );
    }

    /// SAI-048 seam: cancellation and an exhausted shared
    /// budget abort resolution with no partial asset.
    #[test]
    fn operation_context_aborts_resolution() {
        let catalog = catalog_with(vec![("bollard", bollard())]);
        let cancelled = OperationContext::new(100);
        cancelled.token().clone().cancel();
        let error = resolve_with_context(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &cancelled,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_CANCELLED, "{error}");

        let exhausted = OperationContext::new(0);
        let error = resolve_with_context(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &exhausted,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED, "{error}");
    }

    /// AC2 (part limit): emission past MAX_PARTS is rejected
    /// instead of building an unbounded asset.
    #[test]
    fn part_limit_is_enforced_during_expansion() {
        let catalog = catalog_with(vec![("fence", fence())]);
        // 256 posts fit; wrap the fence in seventeen namespaces
        // to exceed the cap through composition instead.
        let mut wrapper = RecipeDef {
            version: 1,
            description: String::new(),
            provenance: String::new(),
            actor: None,
            parameters: Vec::new(),
            parts: Vec::new(),
            anchors: Vec::new(),
        };
        for index in 0..17 {
            wrapper.parts.push(RecipeOp::Compose {
                as_name: format!("run{index}"),
                recipe: RecipeRef::new("fence"),
                parameters: BTreeMap::from([(
                    "posts".to_string(),
                    ParamAssignment::Literal(ParamValue::Count(256)),
                )]),
                placement: PlacementSpec::default(),
                seed: None,
            });
        }
        let mut catalog = catalog;
        catalog.insert("wrapper".to_string(), wrapper);
        // The budget must allow the triangles so the part cap
        // is the binding rejection.
        let bounded = Budget {
            max_triangles: 1_000_000,
            max_vertices: 1_000_000,
            max_total_triangles: u32::MAX,
        };
        let error = resolve(&catalog, "wrapper", &Invocation::default(), &bounded).unwrap_err();
        assert_eq!(error.code, PART_LIMIT_EXCEEDED, "{error}");
    }

    /// SAI-161 AC1 (first check): a recipe warmed under
    /// permissive limits is re-admitted under the CURRENT
    /// budget on every hit. At the exact boundary warm and
    /// cold serve the identical asset for one lookup charge;
    /// one unit over (vertices, per-mesh triangles or total
    /// triangles) both refuse with the identical stable
    /// error, the refused hit charges only the lookup (no
    /// recompute, no clone served) and keeps its entry.
    #[test]
    fn warm_hit_enforces_current_budgets_at_and_over_boundary() {
        let catalog = catalog_with(vec![("bollard", bollard())]);
        let mut cache = ResolutionCache::new();
        let warm_ctx = OperationContext::new(100_000);
        let warmed = resolve_cached(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &warm_ctx,
            &mut cache,
        )
        .unwrap();
        let max_vertices = warmed
            .parts
            .iter()
            .map(|part| part.mesh.vertices.len())
            .max()
            .unwrap();
        let max_triangles = warmed
            .parts
            .iter()
            .map(|part| part.mesh.triangles())
            .max()
            .unwrap();
        let total_triangles: usize = warmed.parts.iter().map(|part| part.mesh.triangles()).sum();
        assert!(max_vertices > 1 && max_triangles > 1 && total_triangles > 1);

        let at_boundary = [
            Budget {
                max_vertices: max_vertices as u32,
                ..Budget::default()
            },
            Budget {
                max_triangles: max_triangles as u32,
                ..Budget::default()
            },
            Budget {
                max_total_triangles: total_triangles as u32,
                ..Budget::default()
            },
        ];
        for budget in &at_boundary {
            let cold = resolve(&catalog, "bollard", &Invocation::default(), budget).unwrap();
            assert_eq!(cold, warmed);
            let ctx = OperationContext::new(100_000);
            let hit = resolve_cached(
                &catalog,
                "bollard",
                &Invocation::default(),
                budget,
                &ctx,
                &mut cache,
            )
            .unwrap();
            assert_eq!(hit, warmed);
            assert_eq!(ctx.used(), 1, "a boundary hit charges only the lookup");
        }

        let one_over = [
            Budget {
                max_vertices: max_vertices as u32 - 1,
                ..Budget::default()
            },
            Budget {
                max_triangles: max_triangles as u32 - 1,
                ..Budget::default()
            },
            Budget {
                max_total_triangles: total_triangles as u32 - 1,
                ..Budget::default()
            },
        ];
        for budget in &one_over {
            let cold_err =
                resolve(&catalog, "bollard", &Invocation::default(), budget).unwrap_err();
            let ctx = OperationContext::new(100_000);
            let warm_err = resolve_cached(
                &catalog,
                "bollard",
                &Invocation::default(),
                budget,
                &ctx,
                &mut cache,
            )
            .unwrap_err();
            assert_eq!(
                warm_err.code, cold_err.code,
                "warm {warm_err} vs cold {cold_err}"
            );
            assert_eq!(warm_err.message, cold_err.message);
            assert_eq!(warm_err.path, cold_err.path);
            assert_eq!(
                ctx.used(),
                1,
                "a refused hit charges the lookup only (no compute)"
            );
            assert!(
                cache.contains(&warmed.fingerprint),
                "a refused hit keeps its entry for a later permissive call"
            );
        }

        let ctx = OperationContext::new(100_000);
        let again = resolve_cached(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        assert_eq!(again, warmed);
        assert_eq!(ctx.used(), 1);
    }

    /// SAI-161 AC3: cancellation and an exhausted context
    /// abort a warm hit under the supplied context (nothing
    /// served, nothing kept charged), the entry survives,
    /// and a dependency edit still misses only its dependents
    /// while unrelated fingerprints hit with equal parts and
    /// anchors.
    #[test]
    fn cache_hit_preserves_cancellation_and_dependency_isolation() {
        let catalog = catalog_with(vec![
            ("arm", arm()),
            ("figure", figure()),
            ("bollard", bollard()),
        ]);
        let mut cache = ResolutionCache::new();
        let ctx = OperationContext::new(100_000);
        let figure_asset = resolve_cached(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();
        let bollard_asset = resolve_cached(
            &catalog,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &ctx,
            &mut cache,
        )
        .unwrap();

        let cancelled = OperationContext::new(100_000);
        cancelled.token().clone().cancel();
        let error = resolve_cached(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &cancelled,
            &mut cache,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_CANCELLED, "{error}");
        assert_eq!(cancelled.used(), 0, "cancellation charges nothing");
        assert!(cache.contains(&figure_asset.fingerprint));

        let exhausted = OperationContext::new(0);
        let error = resolve_cached(
            &catalog,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &exhausted,
            &mut cache,
        )
        .unwrap_err();
        assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED, "{error}");
        assert_eq!(exhausted.used(), 0);
        assert!(cache.contains(&figure_asset.fingerprint));

        // Editing the leaf dependency misses the dependent
        // (full compute charge, rotated fingerprint) and
        // leaves the unrelated recipe a one-charge hit
        // reproducing parts and anchors exactly.
        let mut changed = catalog.clone();
        changed.get_mut("arm").unwrap().description = "edited arm".to_string();
        let miss_ctx = OperationContext::new(100_000);
        let figure_new = resolve_cached(
            &changed,
            "figure",
            &Invocation::default(),
            &Budget::default(),
            &miss_ctx,
            &mut cache,
        )
        .unwrap();
        assert_ne!(figure_new.fingerprint, figure_asset.fingerprint);
        assert!(
            miss_ctx.used() > 1,
            "a miss charges lookup plus compute, used={}",
            miss_ctx.used()
        );
        let hit_ctx = OperationContext::new(100_000);
        let bollard_again = resolve_cached(
            &changed,
            "bollard",
            &Invocation::default(),
            &Budget::default(),
            &hit_ctx,
            &mut cache,
        )
        .unwrap();
        assert_eq!(bollard_again, bollard_asset);
        assert_eq!(bollard_again.parts, bollard_asset.parts);
        assert_eq!(bollard_again.anchors, bollard_asset.anchors);
        assert_eq!(hit_ctx.used(), 1);
    }

    /// SAI-161 AC2: resident bytes are bounded across
    /// unrelated recipes with FIFO eviction; the resident
    /// counters release exactly the evicted charges (and
    /// the logical expansion tracked separately); a
    /// duplicate insert shares the one retained entry
    /// without double-charging; an oversize insertion is
    /// refused storing and evicting nothing, and a miss
    /// whose asset is refused admission still returns it.
    #[test]
    fn cache_resident_budget_evicts_fifo_and_refuses_oversize() {
        let catalog = catalog_with(vec![
            ("arm", arm()),
            ("bollard", bollard()),
            ("fence", fence()),
        ]);
        let budget = Budget::default();
        let bollard_asset = resolve(&catalog, "bollard", &Invocation::default(), &budget).unwrap();
        let arm_asset = resolve(&catalog, "arm", &Invocation::default(), &budget).unwrap();
        // Seed rotates only the fingerprint: same geometry,
        // same charge — the deterministic eviction partner.
        let seeded_bollard =
            resolve(&catalog, "bollard", &invocation_with(vec![], 7), &budget).unwrap();
        assert_ne!(seeded_bollard.fingerprint, bollard_asset.fingerprint);
        assert_eq!(seeded_bollard.parts, bollard_asset.parts);
        let charge_bollard = ResolutionCache::resident_charge(&bollard_asset);
        let charge_arm = ResolutionCache::resident_charge(&arm_asset);
        assert_eq!(
            ResolutionCache::resident_charge(&seeded_bollard),
            charge_bollard
        );
        assert!(charge_bollard > 0 && charge_arm > 0);
        // Logical expansion is its own figure: per-part
        // expanded counts and canonical-expanded bytes.
        assert_eq!(
            bollard_asset.logical_vertices(),
            bollard_asset
                .parts
                .iter()
                .map(|part| part.mesh.vertices.len() as u64)
                .sum::<u64>()
        );
        assert_eq!(
            bollard_asset.logical_triangles(),
            bollard_asset
                .parts
                .iter()
                .map(|part| part.mesh.triangles() as u64)
                .sum::<u64>()
        );
        assert_eq!(
            bollard_asset.logical_expansion_bytes(),
            bollard_asset
                .parts
                .iter()
                .map(|part| {
                    part.mesh.vertices.len() * size_of::<Vertex>()
                        + part.mesh.indices.len() * size_of::<u32>()
                })
                .sum::<usize>()
        );
        assert!(bollard_asset.estimated_resident_bytes() > bollard_asset.logical_expansion_bytes());

        // Byte bound: admitting the seeded bollard evicts
        // exactly the oldest (the plain bollard) and
        // releases its resident and logical counters.
        let byte_budget = charge_bollard + charge_arm;
        let mut cache = ResolutionCache::with_limits(ResolutionCacheLimits::new(10, byte_budget));
        assert!(cache.insert(bollard_asset.clone()));
        assert!(cache.insert(arm_asset.clone()));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.resident_bytes(), byte_budget);
        assert_eq!(
            cache.logical_vertices(),
            bollard_asset.logical_vertices() + arm_asset.logical_vertices()
        );
        assert_eq!(
            cache.logical_triangles(),
            bollard_asset.logical_triangles() + arm_asset.logical_triangles()
        );
        assert!(cache.insert(seeded_bollard.clone()));
        assert_eq!(cache.len(), 2);
        assert!(
            !cache.contains(&bollard_asset.fingerprint),
            "oldest evicted"
        );
        assert!(cache.contains(&arm_asset.fingerprint));
        assert!(cache.contains(&seeded_bollard.fingerprint));
        assert_eq!(cache.resident_bytes(), byte_budget);
        assert_eq!(
            cache.logical_vertices(),
            arm_asset.logical_vertices() + seeded_bollard.logical_vertices()
        );
        assert_eq!(
            cache.logical_triangles(),
            arm_asset.logical_triangles() + seeded_bollard.logical_triangles()
        );

        // Sharing: a duplicate insert keeps the one entry,
        // charges nothing twice and evicts nothing.
        assert!(!cache.insert(seeded_bollard.clone()));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.resident_bytes(), byte_budget);
        assert_eq!(
            cache.logical_triangles(),
            arm_asset.logical_triangles() + seeded_bollard.logical_triangles()
        );

        // Oversize insertion: refused, nothing stored,
        // nothing evicted, counters untouched.
        let wide_fence = resolve(
            &catalog,
            "fence",
            &invocation_with(vec![("posts", ParamValue::Count(256))], 0),
            &budget,
        )
        .unwrap();
        assert!(
            ResolutionCache::resident_charge(&wide_fence) > byte_budget,
            "the 256-post fence must oversize the two-entry budget"
        );
        assert!(!cache.insert(wide_fence));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.resident_bytes(), byte_budget);
        assert!(cache.contains(&arm_asset.fingerprint));
        assert!(cache.contains(&seeded_bollard.fingerprint));

        // Entry bound evicts FIFO independently of bytes.
        let mut counted = ResolutionCache::with_limits(ResolutionCacheLimits::new(2, usize::MAX));
        assert!(counted.insert(bollard_asset.clone()));
        assert!(counted.insert(arm_asset.clone()));
        assert!(counted.insert(seeded_bollard.clone()));
        assert_eq!(counted.len(), 2);
        assert!(!counted.contains(&bollard_asset.fingerprint));
        assert_eq!(
            counted.resident_bytes(),
            charge_arm + charge_bollard,
            "eviction released the plain bollard's charge"
        );

        // Zero bounds admit nothing and store nothing.
        let mut no_entries =
            ResolutionCache::with_limits(ResolutionCacheLimits::new(0, usize::MAX));
        assert!(!no_entries.insert(bollard_asset.clone()));
        assert!(no_entries.is_empty());
        assert_eq!(no_entries.resident_bytes(), 0);
        let mut no_bytes = ResolutionCache::with_limits(ResolutionCacheLimits::new(10, 0));
        assert!(!no_bytes.insert(bollard_asset.clone()));
        assert!(no_bytes.is_empty());

        // A miss refused admission still returns the asset
        // (identical to cold) and retains nothing.
        let mut tiny = ResolutionCache::with_limits(ResolutionCacheLimits::new(10, 1));
        assert!(ResolutionCache::resident_charge(&bollard_asset) > 1);
        let ctx = OperationContext::new(100_000);
        let served = resolve_cached(
            &catalog,
            "bollard",
            &Invocation::default(),
            &budget,
            &ctx,
            &mut tiny,
        )
        .unwrap();
        assert_eq!(served, bollard_asset);
        assert!(tiny.is_empty());
        assert_eq!(tiny.resident_bytes(), 0);
        assert_eq!(tiny.logical_vertices(), 0);

        // Defaults are the declared constants, separate
        // from the motion clip store budgets.
        let defaulted = ResolutionCache::new();
        assert_eq!(defaulted.limits(), ResolutionCacheLimits::default());
        assert_eq!(
            defaulted.max_entries(),
            DEFAULT_MAX_RESOLUTION_CACHE_ENTRIES
        );
        assert_eq!(
            defaulted.max_resident_bytes(),
            DEFAULT_MAX_RESOLUTION_CACHE_RESIDENT_BYTES
        );
        assert_eq!(defaulted.resident_bytes(), 0);
    }
}
