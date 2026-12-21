//! Read-only geometry inspection (SAI-162): locate a broken
//! solid without drawing it and without changing any warning.
//!
//! [`inspect_part`] answers, for one generated mesh and its
//! declared expectation (an explicitly closed solid, or a
//! declared open surface such as cloth): local and world bounds
//! with units and part ID, open / non-manifold / inconsistently
//! wound edges, degenerate triangles, connected components, one
//! located example edge with a repair hint, and a signed volume
//! that is available only when every precondition for it holds.
//! Inspection never mutates the mesh, never revises a resolution
//! and never emits a warning anywhere: findings are data returned
//! to the caller, so repeated or reordered reads leave revision,
//! visibility, warning set and render bytes unchanged (AC3).
//!
//! Vertices weld by exact position bits only, so the split
//! normal seams of a generated box (24 vertices, corners repeated
//! per face) read as the closed solid they are, while two close
//! but distinct vertices are never joined by proximity (AC2).
//! Work is bounded by the generation [`Budget`]: an over-budget
//! mesh still gets bounds, but topology and volume come back
//! explicitly [`EvidenceKind::Skipped`] with a reason — never as
//! a zero value invented for missing evidence (AC3/AC4).
//!
//! The compact view ([`CompactPartInspection`]) carries counts,
//! coverage and finding codes only: no mesh buffers and no edge
//! positions, with a `detail_ref` that links to the precise full
//! report (AC4). Bounds are not rounded anywhere, and threshold
//! verdicts ([`clearance_between`]) compare the raw value.

use super::{Budget, DEGENERATE_GEOMETRY, GeometryError, INVALID_INDEX, Mesh, Meter};
use glam::{Mat3, Vec3};
use serde::Serialize;
use std::collections::BTreeMap;

/// Finding code: an edge used by exactly one triangle of a
/// declared closed solid.
pub const OPEN_EDGE: &str = "open_edge";
/// Finding code: an edge used by more than two triangles.
pub const NON_MANIFOLD_EDGE: &str = "non_manifold_edge";
/// Finding code: an edge whose two triangles traverse it in the
/// same direction (winding disagrees across the edge).
pub const INCONSISTENT_WINDING: &str = "inconsistent_winding";
/// Finding code: a zero-area triangle.
pub const DEGENERATE_TRIANGLE: &str = "degenerate_triangle";
/// Finding code: a closed, consistently wound mesh whose signed
/// volume is negative (every face points inward).
pub const INWARD_WINDING: &str = "inward_winding";
/// Finding code: a declared closed solid in more than one
/// connected component.
pub const DISCONNECTED_SURFACE: &str = "disconnected_surface";
/// Finding code: a mesh with no vertices or no triangles.
pub const EMPTY_SURFACE: &str = "empty_surface";

/// What the author declared the surface to be. Open edges are a
/// defect only for a closed solid; a declared open surface
/// (cloth, a sheet, a profile wall) stays admissible with them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceExpectation {
    /// Explicitly closed solid: volume preconditions apply.
    #[default]
    ClosedSolid,
    /// Declared open surface: boundary edges are expected.
    OpenSurface,
}
impl SurfaceExpectation {
    /// Stable wire name of the expectation.
    pub fn name(self) -> &'static str {
        match self {
            Self::ClosedSolid => "closed_solid",
            Self::OpenSurface => "open_surface",
        }
    }
}

/// How much trust a consumer may put in one reported value
/// (AC4): computed from the exact mesh, derived from an
/// approximation, deliberately not computed, or not defined for
/// this kind of surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    /// Computed directly from the mesh data as given.
    Measured,
    /// Derived from an approximation (documented in the reason).
    Approximated,
    /// Not computed; `reason` names the failed precondition.
    Skipped,
    /// Not defined for this surface kind; `reason` says why.
    Unsupported,
}

/// Coverage of one reported value: its evidence kind plus, for
/// anything that is not measured, the explicit reason. Missing
/// evidence is never dressed up as a zero.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Coverage {
    /// Evidence kind of the value.
    pub kind: EvidenceKind,
    /// Why the value is approximated, skipped or unsupported;
    /// `None` exactly when the value was measured.
    pub reason: Option<String>,
}
impl Coverage {
    /// Measured evidence.
    pub fn measured() -> Self {
        Self {
            kind: EvidenceKind::Measured,
            reason: None,
        }
    }
    /// Approximated evidence with its method named.
    pub fn approximated(reason: impl Into<String>) -> Self {
        Self {
            kind: EvidenceKind::Approximated,
            reason: Some(reason.into()),
        }
    }
    /// Skipped work with the failed precondition named.
    pub fn skipped(reason: impl Into<String>) -> Self {
        Self {
            kind: EvidenceKind::Skipped,
            reason: Some(reason.into()),
        }
    }
    /// Unsupported for this surface kind, reason named.
    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            kind: EvidenceKind::Unsupported,
            reason: Some(reason.into()),
        }
    }
}

/// Axis-aligned bounds in meters: `min`, `max` and `size`
/// (`max - min`), all in `f64` cast exactly from the mesh's
/// `f32` positions and never rounded.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Bounds {
    /// Smallest corner, in meters.
    pub min: [f64; 3],
    /// Largest corner, in meters.
    pub max: [f64; 3],
    /// Extent per axis (`max - min`), in meters.
    pub size: [f64; 3],
}
impl Bounds {
    fn from_points(points: &[[f64; 3]]) -> Self {
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for point in points {
            for axis in 0..3 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        Self {
            min,
            max,
            size: [max[0] - min[0], max[1] - min[1], max[2] - min[2]],
        }
    }
    /// Smallest bounds containing both (`None`-free union of two
    /// measured bounds).
    pub fn union(self, other: Self) -> Self {
        let min = [
            self.min[0].min(other.min[0]),
            self.min[1].min(other.min[1]),
            self.min[2].min(other.min[2]),
        ];
        let max = [
            self.max[0].max(other.max[0]),
            self.max[1].max(other.max[1]),
            self.max[2].max(other.max[2]),
        ];
        Self {
            min,
            max,
            size: [max[0] - min[0], max[1] - min[1], max[2] - min[2]],
        }
    }
}

/// One concretely located edge: endpoint positions in meters
/// (local mesh frame) and the triangles that use the edge.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LocatedEdge {
    /// First endpoint position, in meters.
    pub a: [f32; 3],
    /// Second endpoint position, in meters.
    pub b: [f32; 3],
    /// Indices of the triangles using this edge.
    pub triangles: Vec<usize>,
}

/// One inspection finding: a stable code, a human message, a
/// repair hint for the author, and where the defect lives.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    /// Stable finding code (see the `OPEN_EDGE` constants).
    pub code: &'static str,
    /// Explanation for the person reading the report.
    pub message: String,
    /// What to do about it, in author terms.
    pub repair_hint: &'static str,
    /// Located example edge, when the finding is an edge defect.
    pub example_edge: Option<LocatedEdge>,
    /// Offending triangle index, for degenerate triangles.
    pub triangle: Option<usize>,
}

/// Full inspection of one part: everything a precise diagnostic
/// needs, and no mesh buffers (vertices/indices never travel in
/// either view; the mesh itself stays with its owner).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartInspection {
    /// Stable part ID the report belongs to.
    pub part_id: String,
    /// Deterministic ID of the inspected mesh.
    pub mesh_id: String,
    /// Wire name of the generating descriptor kind.
    pub source: &'static str,
    /// Declared surface expectation that was checked.
    pub expectation: SurfaceExpectation,
    /// Unit of every bound in this report.
    pub units: &'static str,
    /// Local (geometry-frame) bounds, when the mesh has vertices.
    pub local_bounds: Option<Bounds>,
    /// Coverage of `local_bounds`.
    pub local_bounds_coverage: Coverage,
    /// World bounds (placement applied), when available.
    pub world_bounds: Option<Bounds>,
    /// Coverage of `world_bounds`.
    pub world_bounds_coverage: Coverage,
    /// Vertex count of the mesh.
    pub vertex_count: usize,
    /// Triangle count of the mesh.
    pub triangle_count: usize,
    /// Edges used by exactly one triangle (`None` when topology
    /// work was skipped; see `topology_coverage`).
    pub open_edges: Option<usize>,
    /// Edges used by more than two triangles.
    pub non_manifold_edges: Option<usize>,
    /// Edges whose two triangles disagree on direction.
    pub inconsistent_winding_edges: Option<usize>,
    /// Zero-area triangles (excluded from edge/component work).
    pub degenerate_triangles: Option<usize>,
    /// Connected components over welded edges and
    /// non-degenerate triangles.
    pub connected_components: Option<usize>,
    /// Triangle count per component, largest first.
    pub component_triangles: Vec<usize>,
    /// Coverage of the topology counts above.
    pub topology_coverage: Coverage,
    /// Signed volume in cubic meters (divergence theorem over
    /// the mesh positions), available only for a closed,
    /// manifold, consistently wound solid; `None` otherwise,
    /// with the failed precondition in `volume_coverage`.
    pub volume_m3: Option<f64>,
    /// Unit of `volume_m3`.
    pub volume_unit: &'static str,
    /// Coverage of `volume_m3`.
    pub volume_coverage: Coverage,
    /// Whether the part is admissible under its declared
    /// expectation (no findings and topology measured).
    pub admissible: bool,
    /// Located defects, in deterministic order.
    pub findings: Vec<Finding>,
    /// First open edge (deterministic order), when one exists.
    pub example_open_edge: Option<LocatedEdge>,
    /// Link from the compact view to this precise report:
    /// `inspect:<part_id>:<mesh_id>`.
    pub detail_ref: String,
}

impl PartInspection {
    /// The compact view of this report: counts, coverage and
    /// finding codes only — no mesh buffers, no edge positions,
    /// no messages. `detail_ref` links back to this full report.
    pub fn compact(&self) -> CompactPartInspection {
        CompactPartInspection {
            part_id: self.part_id.clone(),
            mesh_id: self.mesh_id.clone(),
            source: self.source,
            expectation: self.expectation,
            units: self.units,
            admissible: self.admissible,
            vertex_count: self.vertex_count,
            triangle_count: self.triangle_count,
            open_edges: self.open_edges,
            non_manifold_edges: self.non_manifold_edges,
            inconsistent_winding_edges: self.inconsistent_winding_edges,
            degenerate_triangles: self.degenerate_triangles,
            connected_components: self.connected_components,
            volume_m3: self.volume_m3,
            volume_unit: self.volume_unit,
            volume_coverage: self.volume_coverage.clone(),
            topology_coverage: self.topology_coverage.clone(),
            finding_codes: self.findings.iter().map(|f| f.code).collect(),
            detail_ref: self.detail_ref.clone(),
        }
    }
}

/// Compact inspection view: the summary a consumer shows first,
/// with a `detail_ref` to the precise full report. It omits mesh
/// buffers and located geometry by construction (AC4).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CompactPartInspection {
    /// Stable part ID the report belongs to.
    pub part_id: String,
    /// Deterministic ID of the inspected mesh.
    pub mesh_id: String,
    /// Wire name of the generating descriptor kind.
    pub source: &'static str,
    /// Declared surface expectation that was checked.
    pub expectation: SurfaceExpectation,
    /// Unit of every bound and volume in this report.
    pub units: &'static str,
    /// Whether the part is admissible under its expectation.
    pub admissible: bool,
    /// Vertex count of the mesh.
    pub vertex_count: usize,
    /// Triangle count of the mesh.
    pub triangle_count: usize,
    /// Open edge count, when topology was measured.
    pub open_edges: Option<usize>,
    /// Non-manifold edge count, when topology was measured.
    pub non_manifold_edges: Option<usize>,
    /// Inconsistently wound edge count, when measured.
    pub inconsistent_winding_edges: Option<usize>,
    /// Degenerate triangle count, when topology was measured.
    pub degenerate_triangles: Option<usize>,
    /// Connected component count, when topology was measured.
    pub connected_components: Option<usize>,
    /// Signed volume in cubic meters, when available.
    pub volume_m3: Option<f64>,
    /// Unit of `volume_m3`.
    pub volume_unit: &'static str,
    /// Coverage of `volume_m3`.
    pub volume_coverage: Coverage,
    /// Coverage of the topology counts.
    pub topology_coverage: Coverage,
    /// Finding codes only (details live in the full report).
    pub finding_codes: Vec<&'static str>,
    /// Link to the precise full report.
    pub detail_ref: String,
}

/// Clearance between two inspected parts: the gap between their
/// world bounds, compared against an optional threshold on the
/// raw (unrounded) value.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PairClearance {
    /// First part ID.
    pub part_a: String,
    /// Second part ID.
    pub part_b: String,
    /// Gap in meters between the world bounds (`0.0` when the
    /// bounds touch or overlap); `None` when a bound is missing,
    /// never a zero invented for missing evidence.
    pub gap_m: Option<f64>,
    /// Coverage of `gap_m` (approximated: a bounds gap is a
    /// lower bound of the true surface distance, not the
    /// distance itself).
    pub coverage: Coverage,
    /// Threshold the gap was compared against, in meters.
    pub threshold_m: Option<f64>,
    /// `gap_m >= threshold_m` on the raw value, when a threshold
    /// was given and a gap exists.
    pub meets_threshold: Option<bool>,
}

/// Axis-aligned bounds gap between two inspected parts.
/// Evaluated on the raw `f64` gap before any presentation
/// rounding (AC4).
pub fn clearance_between(
    a: &PartInspection,
    b: &PartInspection,
    threshold_m: Option<f64>,
) -> PairClearance {
    let base = |gap_m, coverage, meets_threshold| PairClearance {
        part_a: a.part_id.clone(),
        part_b: b.part_id.clone(),
        gap_m,
        coverage,
        threshold_m,
        meets_threshold,
    };
    let (Some(ba), Some(bb)) = (a.world_bounds, b.world_bounds) else {
        return base(None, Coverage::skipped("missing_world_bounds"), None);
    };
    let mut squared = 0.0f64;
    for axis in 0..3 {
        let separated = (ba.min[axis] - bb.max[axis]).max(bb.min[axis] - ba.max[axis]);
        let gap_axis = separated.max(0.0);
        squared += gap_axis * gap_axis;
    }
    let gap = squared.sqrt();
    let meets = threshold_m.map(|threshold| gap >= threshold);
    base(
        Some(gap),
        Coverage::approximated("axis_aligned_bounds_gap"),
        meets,
    )
}

/// Weld key of one position: exact `f32` bits, with `-0.0`
/// normalized to `0.0` so sign-of-zero spellings of a corner
/// still weld. Proximity never welds (AC2).
fn weld_key(position: [f32; 3]) -> [u32; 3] {
    position.map(|v| {
        if v == 0.0 {
            0.0f32.to_bits()
        } else {
            v.to_bits()
        }
    })
}

fn idx_of(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Signed volume by the divergence theorem over the mesh
/// positions (`f64` accumulation): positive exactly when a
/// closed mesh winds counter-clockwise from outside.
fn signed_volume(mesh: &Mesh) -> f64 {
    let mut total = 0.0f64;
    let point = |index: u32| {
        let p = mesh.vertices[index as usize].position;
        [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
    };
    for tri in mesh.indices.as_chunks::<3>().0.iter() {
        let [a, b, c] = [point(tri[0]), point(tri[1]), point(tri[2])];
        let cross = [
            b[1] * c[2] - b[2] * c[1],
            b[2] * c[0] - b[0] * c[2],
            b[0] * c[1] - b[1] * c[0],
        ];
        total += (a[0] * cross[0] + a[1] * cross[1] + a[2] * cross[2]) / 6.0;
    }
    total
}

/// One directed use of a welded edge: `(from, to, triangle)`.
type EdgeUse = (u32, u32, usize);
/// All directed uses of one welded edge, in triangle order.
type EdgeUses = Vec<EdgeUse>;

/// Minimal union-find over triangle indices (path halving;
/// deterministic because unions run in edge-map order).
struct UnionFind {
    parent: Vec<usize>,
}
impl UnionFind {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
        }
    }
    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            let next = self.parent[node];
            self.parent[node] = self.parent[next];
            node = next;
        }
        node
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[rb.max(ra)] = ra.min(rb);
        }
    }
}

/// Rejects the data no inspection can mean anything about:
/// non-finite positions or placement, a triangle-repeating or
/// out-of-bounds index, or an index count that is not a
/// multiple of three. Normals and budgets are deliberately not
/// judged here — a broken solid is what inspection is for, and
/// an over-budget mesh degrades to skipped coverage instead.
fn precheck(
    mesh: &Mesh,
    placement_linear: &[[f32; 3]; 3],
    placement_translation: &[Meter; 3],
) -> Result<(), GeometryError> {
    if !mesh.indices.len().is_multiple_of(3) {
        return Err(GeometryError::at(
            INVALID_INDEX,
            format!(
                "the index count {} is not a multiple of three",
                mesh.indices.len()
            ),
            "indices",
        ));
    }
    for (i, vertex) in mesh.vertices.iter().enumerate() {
        if !vertex.position.iter().all(|v| v.is_finite()) {
            return Err(GeometryError::at(
                DEGENERATE_GEOMETRY,
                format!("vertex {i} has a non-finite position"),
                format!("vertices[{i}].position"),
            ));
        }
    }
    let count = mesh.vertices.len();
    for (t, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        let [a, b, c] = [tri[0], tri[1], tri[2]];
        if a == b || b == c || a == c {
            return Err(GeometryError::at(
                INVALID_INDEX,
                format!("triangle {t} repeats an index"),
                format!("indices[{}]", t * 3),
            ));
        }
        for index in [a, b, c] {
            if usize::try_from(index).unwrap_or(usize::MAX) >= count {
                return Err(GeometryError::at(
                    INVALID_INDEX,
                    format!("index {index} is out of bounds for {count} vertices"),
                    format!("indices[{}]", t * 3),
                ));
            }
        }
    }
    let linear_finite = placement_linear.iter().flatten().all(|v| v.is_finite());
    let translation_finite = placement_translation.iter().all(|v| v.0.is_finite());
    if !linear_finite || !translation_finite {
        return Err(GeometryError::at(
            DEGENERATE_GEOMETRY,
            "the placement must be finite",
            "placement",
        ));
    }
    Ok(())
}

/// Inspects one mesh under an identity placement: local and
/// world bounds coincide.
pub fn inspect_mesh(
    mesh: &Mesh,
    part_id: &str,
    expectation: SurfaceExpectation,
    budget: &Budget,
) -> Result<PartInspection, GeometryError> {
    inspect_part(
        mesh,
        part_id,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [Meter(0.0), Meter(0.0), Meter(0.0)],
        expectation,
        budget,
    )
}

/// Inspects one mesh read-only: bounds in the geometry frame and
/// in the placed (world) frame, topology under the declared
/// expectation, and volume only when its preconditions hold.
/// `placement_linear` is glam column storage (`[column][row]`),
/// exactly as a resolved part declares it. The mesh is borrowed
/// and never mutated; equal inputs give equal reports on every
/// run, in any read order.
pub fn inspect_part(
    mesh: &Mesh,
    part_id: &str,
    placement_linear: [[f32; 3]; 3],
    placement_translation: [Meter; 3],
    expectation: SurfaceExpectation,
    budget: &Budget,
) -> Result<PartInspection, GeometryError> {
    precheck(mesh, &placement_linear, &placement_translation)?;
    let triangle_count = mesh.triangles();
    let empty = mesh.vertices.is_empty() || triangle_count == 0;

    // Bounds are O(vertices) and always measured when vertices
    // exist, even when topology work is skipped below.
    let (local_bounds, local_coverage, world_bounds, world_coverage) = if mesh.vertices.is_empty() {
        (
            None,
            Coverage::skipped("empty_mesh"),
            None,
            Coverage::skipped("empty_mesh"),
        )
    } else {
        let local_points: Vec<[f64; 3]> = mesh
            .vertices
            .iter()
            .map(|v| {
                [
                    f64::from(v.position[0]),
                    f64::from(v.position[1]),
                    f64::from(v.position[2]),
                ]
            })
            .collect();
        let linear = Mat3::from_cols_array_2d(&placement_linear);
        let translation = Vec3::new(
            placement_translation[0].0,
            placement_translation[1].0,
            placement_translation[2].0,
        );
        let world_points: Vec<[f64; 3]> = mesh
            .vertices
            .iter()
            .map(|v| {
                let placed = linear * Vec3::from(v.position) + translation;
                [
                    f64::from(placed.x),
                    f64::from(placed.y),
                    f64::from(placed.z),
                ]
            })
            .collect();
        (
            Some(Bounds::from_points(&local_points)),
            Coverage::measured(),
            Some(Bounds::from_points(&world_points)),
            Coverage::measured(),
        )
    };

    let detail_ref = format!("inspect:{part_id}:{}", mesh.id.as_str());
    let mut report = PartInspection {
        part_id: part_id.to_string(),
        mesh_id: mesh.id.as_str().to_string(),
        source: mesh.source,
        expectation,
        units: "m",
        local_bounds,
        local_bounds_coverage: local_coverage,
        world_bounds,
        world_bounds_coverage: world_coverage,
        vertex_count: mesh.vertices.len(),
        triangle_count,
        open_edges: None,
        non_manifold_edges: None,
        inconsistent_winding_edges: None,
        degenerate_triangles: None,
        connected_components: None,
        component_triangles: Vec::new(),
        topology_coverage: Coverage::measured(),
        volume_m3: None,
        volume_unit: "m3",
        volume_coverage: Coverage::skipped("not_computed"),
        admissible: false,
        findings: Vec::new(),
        example_open_edge: None,
        detail_ref,
    };

    // Bounded topology work: over-budget or empty meshes skip
    // topology and volume with an explicit reason (AC2/AC3).
    let over_budget = u64::try_from(mesh.vertices.len()).unwrap_or(u64::MAX)
        > u64::from(budget.max_vertices)
        || u64::try_from(triangle_count).unwrap_or(u64::MAX) > u64::from(budget.max_triangles);
    if empty || over_budget {
        let reason = if empty {
            "empty_mesh"
        } else {
            "topology_budget_exceeded"
        };
        report.topology_coverage = Coverage::skipped(reason);
        report.volume_coverage = Coverage::skipped(reason);
        if empty {
            report.findings.push(Finding {
                code: EMPTY_SURFACE,
                message: "the mesh declares no vertices or no triangles".to_string(),
                repair_hint: "generate the part or remove it from the declaration",
                example_edge: None,
                triangle: None,
            });
        }
        return Ok(report);
    }

    // Weld vertices by exact position: split normal seams (the
    // same corner repeated per face) become one welded vertex,
    // while merely close positions never join (AC2).
    let mut weld_ids: BTreeMap<[u32; 3], u32> = BTreeMap::new();
    let mut representatives: Vec<[f32; 3]> = Vec::new();
    let mut welded: Vec<u32> = Vec::with_capacity(mesh.vertices.len());
    for vertex in &mesh.vertices {
        let key = weld_key(vertex.position);
        let id = *weld_ids.entry(key).or_insert_with(|| {
            representatives.push(vertex.position);
            idx_of(representatives.len() - 1)
        });
        welded.push(id);
    }

    // Degenerate (zero-area) triangles are counted and excluded
    // from edge/component work: their edges would otherwise
    // read as phantom openings.
    let point64 = |index: u32| {
        let p = mesh.vertices[index as usize].position;
        [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
    };
    let mut degenerate: Vec<usize> = Vec::new();
    let mut edges: BTreeMap<(u32, u32), EdgeUses> = BTreeMap::new();
    for (t, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        let [a, b, c] = [point64(tri[0]), point64(tri[1]), point64(tri[2])];
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        if cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2] == 0.0 {
            degenerate.push(t);
            continue;
        }
        let w = [
            welded[tri[0] as usize],
            welded[tri[1] as usize],
            welded[tri[2] as usize],
        ];
        for (from, to) in [(w[0], w[1]), (w[1], w[2]), (w[2], w[0])] {
            let key = (from.min(to), from.max(to));
            edges.entry(key).or_default().push((from, to, t));
        }
    }

    let mut open_edges = 0usize;
    let mut non_manifold_edges = 0usize;
    let mut inconsistent_winding_edges = 0usize;
    let mut example_open_edge: Option<LocatedEdge> = None;
    let mut example_non_manifold: Option<LocatedEdge> = None;
    let mut example_inconsistent: Option<LocatedEdge> = None;
    let mut components = UnionFind::new(triangle_count);
    fn located_edge(
        key: (u32, u32),
        uses: &[EdgeUse],
        representatives: &[[f32; 3]],
    ) -> LocatedEdge {
        LocatedEdge {
            a: representatives[key.0 as usize],
            b: representatives[key.1 as usize],
            triangles: uses.iter().map(|u| u.2).collect(),
        }
    }
    for (key, uses) in &edges {
        for pair in uses.windows(2) {
            components.union(pair[0].2, pair[1].2);
        }
        match uses.len() {
            1 => {
                open_edges += 1;
                if example_open_edge.is_none() {
                    example_open_edge = Some(located_edge(*key, uses, &representatives));
                }
            }
            2 => {
                if uses[0].0 == uses[1].0 && uses[0].1 == uses[1].1 {
                    inconsistent_winding_edges += 1;
                    if example_inconsistent.is_none() {
                        example_inconsistent = Some(located_edge(*key, uses, &representatives));
                    }
                }
            }
            _ => {
                non_manifold_edges += 1;
                if example_non_manifold.is_none() {
                    example_non_manifold = Some(located_edge(*key, uses, &representatives));
                }
            }
        }
    }

    // Components over non-degenerate triangles only.
    let mut by_root: BTreeMap<usize, usize> = BTreeMap::new();
    for t in 0..triangle_count {
        if degenerate.binary_search(&t).is_ok() {
            continue;
        }
        let root = components.find(t);
        *by_root.entry(root).or_insert(0) += 1;
    }
    let mut component_triangles: Vec<usize> = by_root.values().copied().collect();
    component_triangles.sort_unstable_by(|a, b| b.cmp(a));
    let connected_components = component_triangles.len();

    report.open_edges = Some(open_edges);
    report.non_manifold_edges = Some(non_manifold_edges);
    report.inconsistent_winding_edges = Some(inconsistent_winding_edges);
    report.degenerate_triangles = Some(degenerate.len());
    report.connected_components = Some(connected_components);
    report.component_triangles = component_triangles;
    report.example_open_edge = example_open_edge.clone();

    // Volume is available only when every precondition holds:
    // declared closed, manifold, consistently wound, no
    // degenerate faces, one component, finite result (AC1).
    let closed = expectation == SurfaceExpectation::ClosedSolid;
    let volume_ready = closed
        && open_edges == 0
        && non_manifold_edges == 0
        && inconsistent_winding_edges == 0
        && degenerate.is_empty()
        && connected_components == 1;
    if volume_ready {
        let volume = signed_volume(mesh);
        if volume.is_finite() {
            report.volume_m3 = Some(volume);
            report.volume_coverage = Coverage::measured();
        } else {
            report.volume_coverage = Coverage::skipped("non_finite_volume");
        }
    } else if closed {
        let mut failed: Vec<String> = Vec::new();
        if open_edges > 0 {
            failed.push(format!("open_edges={open_edges}"));
        }
        if non_manifold_edges > 0 {
            failed.push(format!("non_manifold_edges={non_manifold_edges}"));
        }
        if inconsistent_winding_edges > 0 {
            failed.push(format!(
                "inconsistent_winding_edges={inconsistent_winding_edges}"
            ));
        }
        if !degenerate.is_empty() {
            failed.push(format!("degenerate_triangles={}", degenerate.len()));
        }
        if connected_components != 1 {
            failed.push(format!("connected_components={connected_components}"));
        }
        report.volume_coverage =
            Coverage::skipped(format!("volume_preconditions_failed:{}", failed.join(",")));
    } else {
        report.volume_coverage = Coverage::unsupported("volume_requires_closed_solid");
    }

    // Findings in deterministic order. Open edges and
    // disconnected components are defects only for a declared
    // closed solid; the rest are defects under either
    // expectation.
    let mut findings: Vec<Finding> = Vec::new();
    if !degenerate.is_empty() {
        findings.push(Finding {
            code: DEGENERATE_TRIANGLE,
            message: format!(
                "{} zero-area triangle(s), first at triangle {}",
                degenerate.len(),
                degenerate[0]
            ),
            repair_hint: "remove the degenerate triangles or move their corners apart",
            example_edge: None,
            triangle: Some(degenerate[0]),
        });
    }
    if non_manifold_edges > 0 {
        findings.push(Finding {
            code: NON_MANIFOLD_EDGE,
            message: format!("{non_manifold_edges} edge(s) used by more than two triangles"),
            repair_hint: "remove duplicate or overlapping faces along the example edge",
            example_edge: example_non_manifold,
            triangle: None,
        });
    }
    if inconsistent_winding_edges > 0 {
        findings.push(Finding {
            code: INCONSISTENT_WINDING,
            message: format!(
                "{inconsistent_winding_edges} edge(s) traversed in the same direction by both triangles"
            ),
            repair_hint: "reverse one of the two triangles sharing the example edge",
            example_edge: example_inconsistent,
            triangle: None,
        });
    }
    if closed && open_edges > 0 {
        findings.push(Finding {
            code: OPEN_EDGE,
            message: format!("{open_edges} open edge(s) in a declared closed solid"),
            repair_hint: "add the missing triangles along the example edge or declare an open surface",
            example_edge: example_open_edge,
            triangle: None,
        });
    }
    if closed && connected_components > 1 {
        findings.push(Finding {
            code: DISCONNECTED_SURFACE,
            message: format!(
                "declared closed solid has {connected_components} connected components"
            ),
            repair_hint: "split the independent parts into separate parts or close the gap between them",
            example_edge: None,
            triangle: None,
        });
    }
    if let Some(volume) = report.volume_m3
        && volume < 0.0
    {
        findings.push(Finding {
            code: INWARD_WINDING,
            message: "signed volume is negative: every face winds inward".to_string(),
            repair_hint: "reverse every triangle so faces wind counter-clockwise from outside",
            example_edge: None,
            triangle: None,
        });
    }
    report.admissible = findings.is_empty();
    report.findings = findings;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::meshgen::generate;
    use crate::geometry::{MeshData, ShapeDescriptor, Vertex};

    fn m(value: f32) -> Meter {
        Meter(value)
    }
    fn budget() -> Budget {
        Budget::default()
    }
    fn box_mesh(size: [f32; 3]) -> Mesh {
        generate(
            &ShapeDescriptor::Box {
                size: [m(size[0]), m(size[1]), m(size[2])],
            },
            &budget(),
        )
        .unwrap()
    }
    fn quad_mesh() -> Mesh {
        generate(
            &ShapeDescriptor::IndexedMesh(MeshData {
                vertices: vec![
                    [m(0.0), m(0.0), m(0.0)],
                    [m(1.0), m(0.0), m(0.0)],
                    [m(1.0), m(1.0), m(0.0)],
                    [m(0.0), m(1.0), m(0.0)],
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
            }),
            &budget(),
        )
        .unwrap()
    }

    /// First check, before: split normal seams stay closed.
    #[test]
    fn split_seam_box_is_closed_with_volume() {
        let mesh = box_mesh([2.0, 3.0, 4.0]);
        assert_eq!(mesh.vertices.len(), 24);
        let report =
            inspect_mesh(&mesh, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert!(report.admissible, "{:?}", report.findings);
        assert_eq!(report.open_edges, Some(0));
        assert_eq!(report.non_manifold_edges, Some(0));
        assert_eq!(report.inconsistent_winding_edges, Some(0));
        assert_eq!(report.connected_components, Some(1));
        assert_eq!(report.component_triangles, vec![12]);
        assert!((report.volume_m3.unwrap() - 24.0).abs() < 1e-4);
        assert_eq!(report.volume_coverage.kind, EvidenceKind::Measured);
        assert_eq!(report.local_bounds.unwrap().size, [2.0, 3.0, 4.0]);
        assert_eq!(report.world_bounds, report.local_bounds);
        assert_eq!(
            report.detail_ref,
            format!("inspect:crate:{}", mesh.id.as_str())
        );
    }

    /// First check, after: one removed triangle is located and
    /// the volume read becomes unavailable with a reason.
    #[test]
    fn missing_triangle_is_located_and_volume_unavailable() {
        let mut mesh = box_mesh([2.0, 3.0, 4.0]);
        mesh.indices.truncate(mesh.indices.len() - 3);
        let before = mesh.canonical_bytes();
        let report =
            inspect_mesh(&mesh, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert_eq!(mesh.canonical_bytes(), before, "inspection is read-only");
        assert!(!report.admissible);
        assert_eq!(report.open_edges, Some(3));
        assert_eq!(report.volume_m3, None);
        let reason = report
            .volume_coverage
            .reason
            .as_ref()
            .expect("explicit reason");
        assert!(reason.contains("open_edges=3"), "{reason}");
        let edge = report.example_open_edge.as_ref().expect("located edge");
        assert_eq!(edge.triangles.len(), 1);
        let finding = report
            .findings
            .iter()
            .find(|f| f.code == OPEN_EDGE)
            .expect("open_edge finding");
        assert!(finding.example_edge.is_some());
        assert!(!finding.repair_hint.is_empty());
        // Reordered reads keep the same evidence.
        let again =
            inspect_mesh(&mesh, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert_eq!(report, again);
    }

    /// AC2: a declared open cloth stays admissible; judged as a
    /// solid it is broken, and volume is unsupported, not zero.
    #[test]
    fn declared_open_surface_stays_admissible() {
        let mesh = quad_mesh();
        let cloth =
            inspect_mesh(&mesh, "cloth", SurfaceExpectation::OpenSurface, &budget()).unwrap();
        assert!(cloth.admissible, "{:?}", cloth.findings);
        assert_eq!(cloth.open_edges, Some(4));
        assert_eq!(cloth.volume_m3, None);
        assert_eq!(cloth.volume_coverage.kind, EvidenceKind::Unsupported);
        let solid =
            inspect_mesh(&mesh, "cloth", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert!(!solid.admissible);
    }

    /// AC2: two close independent parts are never joined; one
    /// mesh holding both reports two components, and moving a
    /// corner by a hair opens edges instead of welding them.
    #[test]
    fn close_independent_parts_are_not_joined() {
        let one = box_mesh([1.0, 1.0, 1.0]);
        let mut two = one.clone();
        let offset = two.vertices.len() as u32;
        for vertex in &one.vertices {
            two.vertices.push(Vertex {
                position: [
                    vertex.position[0] + 1.001,
                    vertex.position[1],
                    vertex.position[2],
                ],
                normal: vertex.normal,
            });
        }
        two.indices.extend(one.indices.iter().map(|i| i + offset));
        let report =
            inspect_mesh(&two, "pair", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert_eq!(report.open_edges, Some(0), "each box is closed");
        assert_eq!(report.connected_components, Some(2));
        assert_eq!(report.component_triangles, vec![12, 12]);
        assert!(!report.admissible);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == DISCONNECTED_SURFACE)
        );
        assert_eq!(report.volume_m3, None);

        let mut moved = one;
        moved.vertices[0].position[0] += 1e-6;
        let report =
            inspect_mesh(&moved, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert!(report.open_edges.unwrap_or(0) > 0, "nearby is not welded");
    }

    /// AC1/AC2: winding defects are told apart — one flipped
    /// triangle disagrees with its neighbours, a duplicated
    /// triangle is non-manifold, a fully reversed solid winds
    /// inward with a negative measured volume.
    #[test]
    fn winding_defects_are_distinguished() {
        let mut flipped = box_mesh([1.0, 1.0, 1.0]);
        flipped.indices.swap(1, 2);
        let report = inspect_mesh(
            &flipped,
            "crate",
            SurfaceExpectation::ClosedSolid,
            &budget(),
        )
        .unwrap();
        assert_eq!(report.open_edges, Some(0));
        assert_eq!(report.inconsistent_winding_edges, Some(3));
        assert_eq!(report.volume_m3, None);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == INCONSISTENT_WINDING)
        );

        let mut duplicated = box_mesh([1.0, 1.0, 1.0]);
        let extra: Vec<u32> = duplicated.indices[0..3].to_vec();
        duplicated.indices.extend(extra);
        let report = inspect_mesh(
            &duplicated,
            "crate",
            SurfaceExpectation::ClosedSolid,
            &budget(),
        )
        .unwrap();
        assert_eq!(report.non_manifold_edges, Some(3));
        assert!(report.findings.iter().any(|f| f.code == NON_MANIFOLD_EDGE));

        let mut inward = box_mesh([1.0, 1.0, 1.0]);
        for tri in inward.indices.as_chunks_mut::<3>().0.iter_mut() {
            tri.swap(1, 2);
        }
        let report =
            inspect_mesh(&inward, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        assert_eq!(report.open_edges, Some(0));
        assert_eq!(report.inconsistent_winding_edges, Some(0));
        assert!(report.volume_m3.unwrap() < 0.0, "inward volume is measured");
        assert!(!report.admissible);
        assert!(report.findings.iter().any(|f| f.code == INWARD_WINDING));
    }

    /// AC2: non-finite data and bad indices are rejected with
    /// the existing stable codes; topology work is bounded by
    /// the budget and skips with a reason instead of a zero.
    #[test]
    fn non_finite_rejected_and_budget_bounds_topology() {
        let mut nan_mesh = box_mesh([1.0, 1.0, 1.0]);
        nan_mesh.vertices[0].position[1] = f32::NAN;
        let err = inspect_mesh(
            &nan_mesh,
            "crate",
            SurfaceExpectation::ClosedSolid,
            &budget(),
        )
        .unwrap_err();
        assert_eq!(err.code, DEGENERATE_GEOMETRY);

        let mut oob = box_mesh([1.0, 1.0, 1.0]);
        oob.indices[0] = 999;
        let err =
            inspect_mesh(&oob, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap_err();
        assert_eq!(err.code, INVALID_INDEX);

        let mesh = box_mesh([1.0, 1.0, 1.0]);
        let tight = Budget {
            max_triangles: 5,
            ..Budget::default()
        };
        let report = inspect_mesh(&mesh, "crate", SurfaceExpectation::ClosedSolid, &tight).unwrap();
        assert_eq!(report.topology_coverage.kind, EvidenceKind::Skipped);
        assert_eq!(
            report.topology_coverage.reason.as_deref(),
            Some("topology_budget_exceeded")
        );
        assert_eq!(report.open_edges, None);
        assert_eq!(report.volume_m3, None);
        assert_eq!(report.volume_coverage.kind, EvidenceKind::Skipped);
        assert!(!report.admissible);
        assert!(report.local_bounds.is_some(), "bounds are still measured");
    }

    /// AC4: the compact view omits mesh buffers and located
    /// geometry, keeps coverage kinds, codes and the detail
    /// link; thresholds compare the raw gap, never a rounding.
    #[test]
    fn compact_view_omits_buffers_and_thresholds_use_raw_gap() {
        let mut mesh = box_mesh([1.0, 1.0, 1.0]);
        mesh.indices.truncate(mesh.indices.len() - 3);
        let report =
            inspect_mesh(&mesh, "crate", SurfaceExpectation::ClosedSolid, &budget()).unwrap();
        let compact = report.compact();
        let wire = serde_json::to_string(&compact).unwrap();
        assert!(!wire.contains("vertices"), "{wire}");
        assert!(!wire.contains("indices"), "{wire}");
        assert!(!wire.contains("example_edge"), "{wire}");
        assert!(wire.len() < serde_json::to_string(&report).unwrap().len());
        assert_eq!(compact.finding_codes, vec![OPEN_EDGE]);
        assert_eq!(compact.detail_ref, report.detail_ref);
        assert_eq!(compact.volume_coverage.kind, EvidenceKind::Skipped);

        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let unit = box_mesh([1.0, 1.0, 1.0]);
        let here = inspect_part(
            &unit,
            "here",
            identity,
            [m(0.0), m(0.0), m(0.0)],
            SurfaceExpectation::ClosedSolid,
            &budget(),
        )
        .unwrap();
        let there = inspect_part(
            &unit,
            "there",
            identity,
            [m(1.3), m(0.0), m(0.0)],
            SurfaceExpectation::ClosedSolid,
            &budget(),
        )
        .unwrap();
        let gap = clearance_between(&here, &there, None);
        assert_eq!(gap.coverage.kind, EvidenceKind::Approximated);
        let gap_m = gap.gap_m.unwrap();
        assert!((gap_m - 0.3).abs() < 1e-5, "gap {gap_m}");
        let at = clearance_between(&here, &there, Some(gap_m));
        assert_eq!(at.meets_threshold, Some(true), "raw equality meets");
        let above = clearance_between(&here, &there, Some(gap_m + 1e-9));
        assert_eq!(at.meets_threshold, Some(true));
        assert_eq!(above.meets_threshold, Some(false), "no rounding to 0.3");
        // World bounds follow the placement.
        assert!((there.world_bounds.unwrap().min[0] - 0.8).abs() < 1e-5);
    }
}
