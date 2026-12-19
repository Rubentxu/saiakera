//! SAI-081 public surface: optional GLB interop from outside the crate.
//! Canonical import/export round-trip over a real SAI-071 standard
//! recipe, manifest identity, and CC0 pack provenance with pinned
//! digests. Everything is generated locally (no network, no downloads,
//! no Blender): fixtures are built with the crate's test-support writer
//! or generated meshes.

#![cfg(feature = "glb-interop")]

use saiakera::geometry::meshgen::generate;
use saiakera::geometry::{Budget, Mesh, ShapeDescriptor};
use saiakera::operation::OperationContext;
use saiakera::procedural::Invocation;
use saiakera::procedural::world::{BENCH_ID, asset_bounds, load_standard_catalog};
use saiakera::scene::Meter;
use saiakera::scene::glb::{
    CanonicalImportOptions, ExportOptions, ExportPart, GLB_LICENSE, GLB_TRAVERSAL, GlbBudget,
    PackEntry, PackLicense, PackPolicy, ResolvedExportOptions, content_hash, export_glb_parts,
    export_resolved_asset, import_canonical, validate_pack, verify_pack_bytes, write_test_glb,
};
use std::path::Path;

fn box_mesh(size: [f32; 3]) -> Mesh {
    generate(
        &ShapeDescriptor::Box {
            size: size.map(Meter),
        },
        &Budget::default(),
    )
    .unwrap()
}

#[test]
fn generated_box_exports_and_roundtrips_with_manifest_ids() {
    let mesh = box_mesh([2.0, 1.0, 1.0]);
    let mut part = ExportPart::new("prop/body", mesh.clone());
    part.translation = [3.0, 0.5, 0.0];
    let exported = export_glb_parts("prop", &[part], &ExportOptions::default()).unwrap();
    assert_eq!(exported.manifest.glb_digest, content_hash(&exported.bytes));
    assert_eq!(exported.manifest.units, "m");
    assert_eq!(exported.manifest.parts[0].mesh_id, mesh.id.as_str());

    let imported = import_canonical(
        "prop",
        "prop.glb",
        &exported.bytes,
        &GlbBudget::default(),
        &CanonicalImportOptions::default(),
    )
    .unwrap();
    assert_eq!(imported.parts.len(), 1);
    assert_eq!(imported.parts[0].dimensions(), [2.0, 1.0, 1.0]);
    assert_eq!(imported.parts[0].bounds_min, [2.0, 0.0, -0.5]);
    assert_eq!(imported.parts[0].triangles(), mesh.triangles());
}

#[test]
fn standard_recipe_exports_and_roundtrips_dimensions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("standard");
    let catalog = load_standard_catalog(&root, &OperationContext::unlimited()).unwrap();
    let asset = catalog
        .resolve(BENCH_ID, &Invocation::default(), &Budget::default())
        .unwrap();
    let expected = asset_bounds(&asset).expect("bench has parts");
    let expected_dims = [
        expected.1[0] - expected.0[0],
        expected.1[1] - expected.0[1],
        expected.1[2] - expected.0[2],
    ];

    let exported = export_resolved_asset(&asset, &ResolvedExportOptions::default()).unwrap();
    assert_eq!(exported.manifest.parts.len(), asset.parts.len());
    for (manifest_part, resolved) in exported.manifest.parts.iter().zip(&asset.parts) {
        assert_eq!(manifest_part.id, resolved.id);
        assert_eq!(manifest_part.mesh_id, resolved.mesh.id.as_str());
    }

    let imported = import_canonical(
        BENCH_ID,
        "bench.glb",
        &exported.bytes,
        &GlbBudget::default(),
        &CanonicalImportOptions::default(),
    )
    .unwrap();
    assert_eq!(imported.parts.len(), asset.parts.len());
    for k in 0..3 {
        let got = imported.bounds_max[k] - imported.bounds_min[k];
        assert!(
            (got - expected_dims[k]).abs() < 1e-4,
            "axis {k}: round-trip dimension {got} vs procedural {expected_dims:?}",
        );
    }
}

#[test]
fn pack_provenance_cc0_pinned_digest_and_traversal() {
    let bytes = write_test_glb(
        &[([-1.0, 0.0, -1.0], [1.0, 1.0, 1.0])],
        &[[0.0; 3]],
        &|_| {},
    );
    let entry = PackEntry {
        path: "kenney/bench.glb".to_string(),
        digest: content_hash(&bytes),
        license: PackLicense::Cc0,
        source: "kenney".to_string(),
        attribution: None,
    };
    let report = verify_pack_bytes(
        "pack",
        std::slice::from_ref(&entry),
        &[("kenney/bench.glb".to_string(), bytes)],
        &PackPolicy::default(),
    )
    .unwrap();
    assert_eq!(report.entries, 1);

    // The same file with an unpinned license is refused by default.
    let mut unpinned = entry.clone();
    unpinned.license = PackLicense::Unknown;
    let error = validate_pack("pack", &[unpinned], &PackPolicy::default()).unwrap_err();
    assert_eq!(error.code, GLB_LICENSE);

    // Traversal never reaches the digest check.
    let mut escaping = entry;
    escaping.path = "../outside.glb".to_string();
    let error = validate_pack("pack", &[escaping], &PackPolicy::default()).unwrap_err();
    assert_eq!(error.code, GLB_TRAVERSAL);
}
