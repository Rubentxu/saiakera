//! SAI-179 reference plate: the typed vector title card
//! `examples/orbita-vector.json` ("Órbita · 2 s", 2 s at
//! 24 fps = 48 frames) planned portably and rendered
//! headless at 640x360 (plus the double-resolution
//! inspection at 1280x720). Run with:
//!
//! ```text
//! cargo run --release --example vector_orbita
//! ```

use saiakera::vector::render::{
    FontSet, FrameBuffer, VectorDevice, VelloCpuDevice, dependency_record, render_recipe,
};
use saiakera::vector::{FrameLayerKind, VectorRecipe, plan};
use std::path::Path;
use std::time::Instant;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let recipe: VectorRecipe = serde_json::from_slice(
        &std::fs::read(root.join("examples/orbita-vector.json")).expect("reference plate reads"),
    )
    .expect("reference plate parses as a typed recipe");
    let mut fonts = FontSet::new();
    fonts.add_bytes(
        "fixture-sans",
        std::fs::read(root.join("fixtures/fonts/LiberationSans-Regular.ttf"))
            .expect("licensed fixture font reads"),
    );

    let planned = plan(&recipe, &fonts).expect("reference plate plans without a device");
    println!(
        "recipe={} v{} layers={:?}",
        planned.recipe_id, planned.version, planned.layer_ids
    );
    println!("cost={}", serde_json::to_string(&planned.cost).unwrap());
    for frame in [0u32, 23, 47] {
        let sampled = planned.sample(frame).unwrap();
        for layer in &sampled.layers {
            if let FrameLayerKind::Caption {
                baseline_origin,
                baseline_end,
                glyphs,
                ..
            } = &layer.kind
            {
                println!(
                    "F{frame} caption baseline=({:.2},{:.2})->({:.2},{:.2}) glyphs={} bounds=({:.1},{:.1})-({:.1},{:.1})",
                    baseline_origin[0],
                    baseline_origin[1],
                    baseline_end[0],
                    baseline_end[1],
                    glyphs.len(),
                    layer.bounds.x_min,
                    layer.bounds.y_min,
                    layer.bounds.x_max,
                    layer.bounds.y_max,
                );
            }
        }
    }

    let mut device = VelloCpuDevice::new(640, 360);
    let mut out = FrameBuffer::new(640, 360);
    let t0 = Instant::now();
    for frame in [0u32, 23, 47] {
        let r = render_recipe(&recipe, &fonts, &mut device, frame, &mut out, 1.0).unwrap();
        println!(
            "fwd  F{frame} digest={} glyphs={} hits={} misses={}",
            r.digest,
            r.counters.glyphs_drawn,
            r.counters.glyph_cache_hits,
            r.counters.glyph_cache_misses
        );
    }
    for frame in [47u32, 23, 0] {
        let r = render_recipe(&recipe, &fonts, &mut device, frame, &mut out, 1.0).unwrap();
        println!("rev  F{frame} digest={}", r.digest);
    }
    let t1 = Instant::now();
    let mut frames = 0u32;
    for frame in 0..48 {
        render_recipe(&recipe, &fonts, &mut device, frame, &mut out, 1.0).unwrap();
        frames += 1;
    }
    let t2 = Instant::now();
    println!(
        "48 frames in {:?} ({:.1} ms/frame), device allocations={}",
        t2 - t1,
        (t2 - t1).as_secs_f64() * 1000.0 / f64::from(frames),
        device.allocations()
    );
    let _ = t0;
    let _ = t1;

    let mut big = VelloCpuDevice::new(1280, 720);
    let mut out2 = FrameBuffer::new(1280, 720);
    for frame in [0u32, 23, 47] {
        let r = render_recipe(&recipe, &fonts, &mut big, frame, &mut out2, 2.0).unwrap();
        println!(
            "2x   F{frame} digest={} cache_entries={}",
            r.digest,
            big.glyph_cache_entries()
        );
    }
    for dep in dependency_record() {
        println!(
            "dep {} {} {}",
            dep.name, dep.version_requirement, dep.license
        );
    }
    println!("probe={:?}", saiakera::vector::probe_device().unwrap());
}
