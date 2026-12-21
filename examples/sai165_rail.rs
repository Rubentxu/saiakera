//! SAI-165 runnable check: sweep a round profile along a
//! curved path, place supports by travelled arc length and
//! inspect the capped rail without drawing it.
//!
//! ```bash
//! cargo run --release --locked --example sai165_rail
//! ```

use saiakera::geometry::Budget;
use saiakera::geometry::inspect::{SurfaceExpectation, inspect_mesh};
use saiakera::geometry::meshgen::{SweepProfile, circle_profile, support_layout, sweep_profile};
use saiakera::scene::Meter;

fn main() {
    let path = vec![
        [Meter(0.0), Meter(1.0), Meter(0.0)],
        [Meter(2.0), Meter(1.0), Meter(0.0)],
        [Meter(2.0), Meter(1.0), Meter(2.0)],
    ];
    let sweep = SweepProfile {
        profile: circle_profile(Meter(0.04), 16).unwrap(),
        path: path.clone(),
        cap_ends: true,
    };
    let mesh = sweep_profile(&sweep, &Budget::default()).unwrap();
    let report = inspect_mesh(
        &mesh,
        "rail",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    println!(
        "sweep: vertices={} triangles={} admissible={} volume_m3={:?} open_edges={:?}",
        mesh.vertices.len(),
        mesh.triangles(),
        report.admissible,
        report.volume_m3,
        report.open_edges,
    );
    let layout = support_layout(&path, Meter(1.5)).unwrap();
    println!(
        "supports every 1.5 m over {:.1} m: {} stations, end remainder {:.1} m",
        layout.total_length.0,
        layout.supports.len(),
        layout.end_remainder.0,
    );
    for station in &layout.supports {
        println!(
            "  support_{} arc={:.1} m at [{:.1}, {:.1}, {:.1}]",
            station.index,
            station.arc.0,
            station.position[0].0,
            station.position[1].0,
            station.position[2].0,
        );
    }
}
