//! SAI-162 runnable check: inspect a generated box, then the
//! same box with one triangle removed, without drawing it.
//!
//! ```bash
//! cargo run --release --locked --example sai162_inspect
//! ```

use saiakera::geometry::inspect::{SurfaceExpectation, inspect_mesh};
use saiakera::geometry::meshgen::generate;
use saiakera::geometry::{Budget, ShapeDescriptor};
use saiakera::scene::Meter;

fn main() {
    let mesh = generate(
        &ShapeDescriptor::Box {
            size: [Meter(2.4), Meter(1.4), Meter(1.6)],
        },
        &Budget::default(),
    )
    .unwrap();

    let closed = inspect_mesh(
        &mesh,
        "crate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    println!(
        "closed: admissible={} volume_m3={:?} ({:?}) bounds_size={:?}",
        closed.admissible,
        closed.volume_m3,
        closed.volume_coverage.kind,
        closed.local_bounds.map(|b| b.size)
    );

    let mut broken = mesh;
    broken.indices.truncate(broken.indices.len() - 3);
    let opened = inspect_mesh(
        &broken,
        "crate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    println!(
        "broken: admissible={} open_edges={:?} volume_m3={:?} ({:?}: {})",
        opened.admissible,
        opened.open_edges,
        opened.volume_m3,
        opened.volume_coverage.kind,
        opened.volume_coverage.reason.as_deref().unwrap_or("-")
    );
    for finding in &opened.findings {
        println!(
            "finding {}: {} repair: {}",
            finding.code, finding.message, finding.repair_hint
        );
    }
    if let Some(edge) = &opened.example_open_edge {
        println!(
            "example edge {:?} - {:?} in triangles {:?}",
            edge.a, edge.b, edge.triangles
        );
    }
    println!(
        "compact: {}",
        serde_json::to_string(&opened.compact()).unwrap()
    );
}
