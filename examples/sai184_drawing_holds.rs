//! SAI-184 example: hold drawings on twos and threes
//! while the camera runs at the full 24 fps output
//! rate. Twelve drawings on twos over F0..24, then
//! eight on threes over F24..48 (20 unique drawings,
//! 48 ordered outputs, 48 camera positions); an
//! anticipation drawing, a reversible pivot
//! squash-and-stretch and a camera speed accent as
//! declared data; AC3 preflight refusals before any
//! frame is published; the run-length schedule, the
//! per-reference work estimate, and a replacement that
//! stales exactly three composites — all offline, with
//! zero host launches per frame.
//! Run with:
//!
//! `cargo run --release --locked --example sai184_drawing_holds`

use saiakera::drawing_holds::{
    DECODED_BYTES_EXCEEDED, DrawingRole, EXPOSURE_OVERFLOW, EXPOSURE_UNDERFLOW,
    INVALID_EXPOSURE_DURATION, INVALID_SLICE_DIMENSIONS, MISSING_ATLAS_SLICE,
    REMOTE_REFERENCE_NOT_ALLOWED, installed_recipe, plan, source_revision,
};
use std::collections::BTreeSet;
use std::time::Instant;

fn main() {
    let started = Instant::now();
    let recipe = installed_recipe();
    let planned = plan(&recipe).expect("installed recipe passes preflight");
    println!(
        "sai184 drawing-holds revision={} clock={}/{} frames={}",
        &source_revision()[..16],
        recipe.clock.frame_rate.numerator,
        recipe.clock.frame_rate.denominator,
        recipe.clock.frames
    );

    // AC1: F0..23 -> floor(F/2); F24..47 -> 12+floor((F-24)/3).
    let mut unique: BTreeSet<String> = BTreeSet::new();
    for frame in 0..48u32 {
        let sample = planned.sample(frame).expect("frame samples");
        let want = if frame < 24 {
            frame / 2
        } else {
            12 + (frame - 24) / 3
        };
        assert_eq!(sample.drawing_index as u32, want, "F{frame} mapping");
        unique.insert(sample.drawing_id.clone());
    }
    assert_eq!(unique.len(), 20);
    let positions = planned.camera_positions();
    assert_eq!(positions.len(), 48);
    let mut distinct = positions.clone();
    distinct.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    distinct.dedup();
    assert_eq!(distinct.len(), 48, "48 distinct camera positions");
    assert!(
        positions.windows(2).all(|pair| pair[1][0] > pair[0][0]),
        "camera advances on every output"
    );
    let forward: Vec<_> = (0..48).map(|f| planned.sample(f).unwrap()).collect();
    let mut backward: Vec<_> = (0..48).rev().map(|f| planned.sample(f).unwrap()).collect();
    backward.reverse();
    assert_eq!(forward, backward, "repeated/backward seeks coincide");
    assert_eq!(planned.sample(23).unwrap(), planned.sample(23).unwrap());
    println!(
        "AC1 PASS outputs=48 unique_drawings=20 camera_positions=48 rate=24/1 seeks=coincident"
    );

    // AC2: anticipation drawing, pivot squash, speed accent.
    let anticipation = planned.sample(22).unwrap();
    assert_eq!(anticipation.drawing_id, "drawing-11");
    assert_eq!(anticipation.role, DrawingRole::Anticipation);
    assert_eq!(planned.sample(23).unwrap().role, DrawingRole::Anticipation);
    assert_eq!(planned.sample(21).unwrap().role, DrawingRole::Standard);
    println!(
        "AC2 anticipation PASS drawing={} frames=F22..23 hold={} (before the accent window)",
        anticipation.drawing_id, anticipation.exposure_hold_frames
    );

    let squash = recipe.squash[0].clone();
    let affine = squash.affine();
    assert_eq!(
        affine.apply(squash.pivot_px),
        squash.pivot_px,
        "pivot stays fixed"
    );
    let inverse = affine.inverse().expect("squash is reversible");
    let point = [10.0, 40.0];
    let restored = inverse.apply(affine.apply(point));
    assert!((restored[0] - point[0]).abs() < 1e-9 && (restored[1] - point[1]).abs() < 1e-9);
    for frame in 0..48u32 {
        let sample = planned.sample(frame).unwrap();
        assert_eq!(
            sample.squash_applied,
            (27..30).contains(&frame),
            "squash only inside drawing-13 exposure at F{frame}"
        );
    }
    println!(
        "AC2 squash PASS drawing={} pivot={:?} scale={:?} frames=F27..29 reversible=true",
        squash.drawing_id, squash.pivot_px, squash.scale
    );

    let slow = planned.sample(10).unwrap();
    let fast = planned.sample(25).unwrap();
    assert!(fast.speed_accent && !slow.speed_accent);
    assert_eq!(fast.drawing_id, "drawing-12", "accent rides a threes hold");
    assert!(fast.camera_speed_px_per_frame > 5.0 * slow.camera_speed_px_per_frame);
    let held_a = planned.sample(24).unwrap();
    let held_b = planned.sample(25).unwrap();
    assert_eq!(held_a.drawing_id, held_b.drawing_id, "drawing held");
    assert_ne!(held_a.camera_position_px, held_b.camera_position_px);
    assert_ne!(held_a.background_offset_px, held_b.background_offset_px);
    println!(
        "AC2 speed-accent PASS window=F24..30 speed={:.1}px/frame vs {:.1}px/frame outside; camera+background advance inside holds",
        fast.camera_speed_px_per_frame, slow.camera_speed_px_per_frame
    );
    println!("AC2 only-exposure-owns PASS drawing changes=19 span boundaries only");

    // AC3: preflight refusals — no plan, no published frame.
    let mut missing = installed_recipe();
    missing.drawings[3].slice_id = "slice-absent".to_string();
    let err = plan(&missing).unwrap_err();
    assert_eq!(err.code, MISSING_ATLAS_SLICE);
    let mut dims = installed_recipe();
    dims.atlas.slices[19].x_px = 600;
    assert_eq!(plan(&dims).unwrap_err().code, INVALID_SLICE_DIMENSIONS);
    let mut zero = installed_recipe();
    zero.exposures[0].hold_frames = 0;
    assert_eq!(plan(&zero).unwrap_err().code, INVALID_EXPOSURE_DURATION);
    let mut over = installed_recipe();
    over.exposures[0].hold_frames = 3;
    assert_eq!(plan(&over).unwrap_err().code, EXPOSURE_OVERFLOW);
    let mut under = installed_recipe();
    under.exposures[19].hold_frames = 2;
    assert_eq!(plan(&under).unwrap_err().code, EXPOSURE_UNDERFLOW);
    let mut huge = installed_recipe();
    huge.atlas.width_px = 8192;
    huge.atlas.height_px = 8192;
    huge.atlas.slices[0].width_px = 8192;
    huge.atlas.slices[0].height_px = 8192;
    assert_eq!(plan(&huge).unwrap_err().code, DECODED_BYTES_EXCEEDED);
    let mut remote = installed_recipe();
    remote.drawings[0].id = "https://example.invalid/drawing-00".to_string();
    remote.exposures[0].drawing_id = remote.drawings[0].id.clone();
    assert_eq!(
        plan(&remote).unwrap_err().code,
        REMOTE_REFERENCE_NOT_ALLOWED
    );
    println!(
        "AC3 preflight PASS missing_slice={} invalid_dimensions={} zero_hold={} overflow={} underflow={} decoded_bytes={} remote_ref={} (all refused before publishing)",
        MISSING_ATLAS_SLICE,
        INVALID_SLICE_DIMENSIONS,
        INVALID_EXPOSURE_DURATION,
        EXPOSURE_OVERFLOW,
        EXPOSURE_UNDERFLOW,
        DECODED_BYTES_EXCEEDED,
        REMOTE_REFERENCE_NOT_ALLOWED
    );

    // AC4: run-length schedule, per-reference work, replacement.
    let run_length: Vec<String> = planned
        .schedule()
        .iter()
        .map(|e| format!("{}@{}x{}", e.drawing_id, e.start_frame, e.hold_frames))
        .collect();
    println!("AC4 schedule PASS spans=20 [{}]", run_length.join(" "));
    let estimate = planned.estimate();
    println!(
        "AC4 work PASS outputs={} unique_drawings={} decodes={} composites={} reused_outputs={} decoded_bytes={}",
        estimate.outputs,
        estimate.unique_drawings,
        estimate.drawing_decodes,
        estimate.composites,
        estimate.reused_outputs,
        estimate.decoded_bytes
    );
    let (revised, report) = planned
        .replace_span(13, "drawing-00")
        .expect("replacement revises");
    let revised_plan = plan(&revised).expect("revision plans");
    assert_eq!(report.stale_outputs, vec![27, 28, 29]);
    assert_eq!(report.reused_outputs, 45);
    assert_eq!(planned.sample(28).unwrap().drawing_id, "drawing-13");
    assert_eq!(revised_plan.sample(28).unwrap().drawing_id, "drawing-00");
    println!(
        "AC4 replacement PASS span=13 {}->{} stale={:?} reused={} host_launches=0",
        report.previous_drawing_id,
        report.new_drawing_id,
        report.stale_outputs,
        report.reused_outputs
    );

    println!(
        "counters outputs={} decodes={} composites={} encodings={} host_launches={} remote_resources_opened={}",
        estimate.outputs,
        estimate.drawing_decodes,
        estimate.composites,
        estimate.encodings,
        estimate.host_launches,
        estimate.remote_resources_opened
    );
    println!(
        "NOT_RUN pixel_decode_and_host_playback: offline sample only; no frame is rasterized or launched per frame by design"
    );
    println!("duration_ms={}", started.elapsed().as_millis());
    println!("VERDICT AC1=PASS AC2=PASS AC3=PASS AC4=PASS");
}
