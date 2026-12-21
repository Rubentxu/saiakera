//! SAI-162 public surface: read-only inspection of resolved
//! geometry. A generated box with split normal seams stays closed;
//! the same box with one triangle removed is located, its volume
//! becomes unavailable with an explicit reason, and a declared
//! open surface stays admissible.

use saiakera::geometry::inspect::{EvidenceKind, SurfaceExpectation, inspect_mesh};
use saiakera::geometry::meshgen::generate;
use saiakera::geometry::{Budget, MeshData, ShapeDescriptor};
use saiakera::procedural::resolve::{ResolvedAsset, ResolvedPart};
use saiakera::procedural::{RecipeFingerprint, inspect_asset};
use saiakera::scene::Meter;

fn m(value: f32) -> Meter {
    Meter(value)
}

fn box_mesh() -> saiakera::geometry::Mesh {
    generate(
        &ShapeDescriptor::Box {
            size: [m(2.4), m(1.4), m(1.6)],
        },
        &Budget::default(),
    )
    .unwrap()
}

/// First check: six-sided box with split normal seams, before and
/// after removing one triangle.
#[test]
fn split_seam_box_closed_then_missing_triangle_located() {
    let mesh = box_mesh();
    // 24 vertices: every corner is duplicated per face (split
    // normals), so index-space edges all look open. Welding by
    // exact position must still see the closed solid.
    assert_eq!(mesh.vertices.len(), 24);
    let closed = inspect_mesh(
        &mesh,
        "crate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(closed.admissible, "{:?}", closed.findings);
    assert_eq!(closed.open_edges, Some(0));
    assert_eq!(closed.connected_components, Some(1));
    let expected = 2.4f64 * 1.4 * 1.6;
    let volume = closed.volume_m3.expect("closed box has a volume");
    assert!(
        (volume - expected).abs() / expected < 1e-5,
        "volume {volume} vs {expected}"
    );
    assert_eq!(closed.volume_coverage.kind, EvidenceKind::Measured);
    assert_eq!(
        closed.local_bounds.unwrap().size,
        [2.4f32, 1.4, 1.6].map(f64::from)
    );
    assert_eq!(closed.units, "m");
    assert_eq!(closed.volume_unit, "m3");
    assert!(closed.detail_ref.contains("crate"));

    // Remove the last triangle (one half of the -Y face).
    let mut broken = mesh.clone();
    broken.indices.truncate(broken.indices.len() - 3);
    let opened = inspect_mesh(
        &broken,
        "crate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(!opened.admissible);
    assert_eq!(opened.open_edges, Some(3));
    assert_eq!(
        opened.volume_m3, None,
        "no zero volume for missing evidence"
    );
    assert_eq!(opened.volume_coverage.kind, EvidenceKind::Skipped);
    assert!(
        opened
            .volume_coverage
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("open_edges=3"),
        "{:?}",
        opened.volume_coverage
    );
    let edge = opened.example_open_edge.expect("located example edge");
    assert_eq!(edge.triangles.len(), 1);
    assert!(
        opened.findings.iter().any(|f| f.code == "open_edge"
            && f.example_edge.is_some()
            && !f.repair_hint.is_empty())
    );
    // Inspection is read-only: the mesh is untouched.
    assert_eq!(broken.indices.len(), (12 - 1) * 3);
}

/// The diagnostic fixture: the same hole in a welded 8-corner box
/// loaded from disk as indexed mesh data.
#[test]
fn missing_triangle_fixture_is_located() {
    let bytes = std::fs::read("tests/fixtures/sai162/box-missing-triangle.json").unwrap();
    let data: MeshData = serde_json::from_slice(&bytes).unwrap();
    let mesh = generate(&ShapeDescriptor::IndexedMesh(data), &Budget::default()).unwrap();
    let report = inspect_mesh(
        &mesh,
        "fixture-box",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(!report.admissible);
    assert_eq!(report.open_edges, Some(3));
    assert_eq!(report.volume_m3, None);
    assert!(report.example_open_edge.is_some());
}

/// A declared open cloth surface is admissible open, and its
/// volume is unsupported (never a made-up zero).
#[test]
fn declared_open_surface_stays_admissible() {
    // One quad = two triangles, deliberately open.
    let data = MeshData {
        vertices: vec![
            [m(0.0), m(0.0), m(0.0)],
            [m(1.0), m(0.0), m(0.0)],
            [m(1.0), m(1.0), m(0.0)],
            [m(0.0), m(1.0), m(0.0)],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
    };
    let mesh = generate(&ShapeDescriptor::IndexedMesh(data), &Budget::default()).unwrap();
    let cloth = inspect_mesh(
        &mesh,
        "cloth",
        SurfaceExpectation::OpenSurface,
        &Budget::default(),
    )
    .unwrap();
    assert!(cloth.admissible, "{:?}", cloth.findings);
    assert_eq!(cloth.open_edges, Some(4));
    assert_eq!(cloth.volume_m3, None);
    assert_eq!(cloth.volume_coverage.kind, EvidenceKind::Unsupported);
    // The same surface judged as a closed solid is broken.
    let as_solid = inspect_mesh(
        &mesh,
        "cloth",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(!as_solid.admissible);
}

/// Asset level: bounds carry the part ID, clearance distinguishes
/// approximated evidence, and repeated/reordered reads mutate
/// nothing (revision, meshes, findings all stable).
#[test]
fn asset_inspection_is_read_only_and_deterministic() {
    let spare = generate(
        &ShapeDescriptor::Box {
            size: [m(1.0), m(1.0), m(1.0)],
        },
        &Budget::default(),
    )
    .unwrap();
    let mut asset = ResolvedAsset {
        recipe_id: "sai162-test".to_string(),
        fingerprint: RecipeFingerprint("a".repeat(64)),
        generator_version: 1,
        recipe_revision: "rev".to_string(),
        seed: 7,
        parameters: Default::default(),
        parts: vec![
            ResolvedPart {
                id: "body".to_string(),
                actor: "body".to_string(),
                part: "body".to_string(),
                kind: "shape",
                mesh: spare.clone(),
                descriptor: None,
                placement_linear: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                placement_translation: [m(0.0), m(0.0), m(0.0)],
            },
            ResolvedPart {
                id: "spare".to_string(),
                actor: "spare".to_string(),
                part: "spare".to_string(),
                kind: "shape",
                mesh: spare,
                descriptor: None,
                placement_linear: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                placement_translation: [m(1.3), m(0.0), m(0.0)],
            },
        ],
        anchors: vec![],
        dependencies: vec![],
    };
    let before = asset.clone();
    let first = inspect_asset(&asset, SurfaceExpectation::ClosedSolid, &Budget::default()).unwrap();
    let second =
        inspect_asset(&asset, SurfaceExpectation::ClosedSolid, &Budget::default()).unwrap();
    assert_eq!(first, second, "repeated reads are identical");
    assert_eq!(asset, before, "inspection changed nothing");
    assert_eq!(first.fingerprint, before.fingerprint);
    assert_eq!(first.parts.len(), 2);
    assert!(first.parts.iter().all(|p| p.admissible));
    // World bounds follow the placement translation.
    let spare_part = &first.parts[1];
    assert_eq!(spare_part.part_id, "spare");
    let wb = spare_part.world_bounds.expect("world bounds");
    assert!((wb.min[0] - 0.8).abs() < 1e-5, "{wb:?}");
    assert!((wb.max[0] - 1.8).abs() < 1e-5, "{wb:?}");
    // Clearance: AABB gap between the two unit boxes is 0.3 m,
    // honestly labelled approximated.
    assert_eq!(first.clearances.len(), 1);
    let gap = &first.clearances[0];
    assert_eq!(gap.coverage.kind, EvidenceKind::Approximated);
    let gap_m = gap.gap_m.expect("clearance measured from bounds");
    assert!((gap_m - 0.3).abs() < 1e-5, "gap {gap_m}");
    assert_eq!(gap.meets_threshold, None, "no threshold requested");

    // Reordering parts changes nothing per part ID.
    asset.parts.reverse();
    let reordered =
        inspect_asset(&asset, SurfaceExpectation::ClosedSolid, &Budget::default()).unwrap();
    let by_id = |report: &saiakera::procedural::resolve::AssetInspection| {
        let mut parts: Vec<_> = report
            .parts
            .iter()
            .map(|p| (p.part_id.clone(), p.volume_m3, p.admissible))
            .collect();
        parts.sort_by(|a, b| a.0.cmp(&b.0));
        parts
    };
    assert_eq!(by_id(&first), by_id(&reordered));
}
