//! SAI-164 runnable check: resolve the brass dial recipe, edit
//! its parameters and inspect the hollow rim without drawing it.
//!
//! ```bash
//! cargo run --release --locked --example sai164_dial
//! ```

use saiakera::geometry::Budget;
use saiakera::geometry::inspect::SurfaceExpectation;
use saiakera::procedural::resolve::inspect_asset;
use saiakera::procedural::schema::{Invocation, ParamValue};
use saiakera::procedural::{DIAL_ID, dial_catalog};
use saiakera::scene::Meter;

fn show(label: &str, mut invocation: Invocation) {
    let catalog = dial_catalog().unwrap();
    let asset = catalog
        .resolve(DIAL_ID, &invocation, &Budget::default())
        .unwrap();
    let report =
        inspect_asset(&asset, SurfaceExpectation::ClosedSolid, &Budget::default()).unwrap();
    println!(
        "{label}: parts={} anchors={} admissible={} volume_m3={:?} components={:?} open_edges={:?}",
        asset.parts.len(),
        asset
            .anchors
            .iter()
            .map(|anchor| anchor.name.as_str())
            .collect::<Vec<_>>()
            .join(","),
        report.parts[0].admissible,
        report.parts[0].volume_m3,
        report.parts[0].connected_components,
        report.parts[0].open_edges,
    );
    for anchor in &asset.anchors {
        println!("  anchor {} at {:?}", anchor.name, anchor.position);
    }
    let min_radius = asset.parts[0]
        .mesh
        .vertices
        .iter()
        .map(|vertex| f64::from(vertex.position[0]).hypot(f64::from(vertex.position[2])))
        .fold(f64::INFINITY, f64::min);
    println!("  min vertex radius (hollow centre) = {min_radius} m");
    invocation
        .parameters
        .insert("outer_radius".to_string(), ParamValue::Length(Meter(0.8)));
    invocation
        .parameters
        .insert("segments".to_string(), ParamValue::Count(24));
    let edited = catalog
        .resolve(DIAL_ID, &invocation, &Budget::default())
        .unwrap();
    println!(
        "  after edit: part={} anchors={} outer_rim_x={:?}",
        edited.parts[0].id,
        edited
            .anchors
            .iter()
            .map(|anchor| anchor.name.as_str())
            .collect::<Vec<_>>()
            .join(","),
        edited.anchors[0].position[0],
    );
}

fn main() {
    show("brass_dial default", Invocation::default());
}
