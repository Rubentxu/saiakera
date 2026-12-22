//! SAI-183 example: pose the reusable 2D character
//! through its neutral, anticipated and evasive beats,
//! swap the expression as data while the hand anchors
//! stay put, undo, reuse the same actor in a second
//! shot at a different scale, and hand the pose to the
//! SAI-179 vector pipeline for one headless render.
//! Run with:
//!
//! `cargo run --release --locked --example sai183_character2d`

use saiakera::character2d::{
    CharacterSession, INSTALLED_CANVAS, INSTALLED_POSITION, evaluate_character, installed_recipe,
    to_vector_recipe,
};
use saiakera::vector::render::{FontSet, FrameBuffer, VelloCpuDevice, render_recipe};
use saiakera::vector::{FontMetrics, GlyphMetric, TextMeasurer, plan};

struct NoFonts;
impl TextMeasurer for NoFonts {
    fn font_metrics(&self, _font_id: &str, _size_px: f64) -> Option<FontMetrics> {
        None
    }
    fn glyph(&self, _font_id: &str, _ch: char, _size_px: f64) -> Option<GlyphMetric> {
        None
    }
}

fn anchors(report: &saiakera::character2d::CharacterReport) -> String {
    report
        .hand_anchors
        .iter()
        .map(|a| format!("{}=({:.2},{:.2})", a.anchor_id, a.world[0], a.world[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

fn main() {
    let recipe = installed_recipe(1.0, INSTALLED_POSITION, INSTALLED_CANVAS);
    let mut session = CharacterSession::new(recipe.clone()).expect("installed recipe validates");

    for beat in ["neutral", "anticipated", "evasive"] {
        let report = session.pose_beat(beat).expect("beat poses");
        println!(
            "beat={} frame={} expression={} anchors: {}",
            report.beat,
            report.frame,
            report.expression,
            anchors(&report)
        );
    }

    // Swap the expression as data at the evasive frame:
    // the face changes, the hand anchors do not move.
    let evasive_surprised = evaluate_character(&recipe, 32, None).expect("evasive evaluates");
    session.set_expression("smile").expect("smile is declared");
    let evasive_smile = session.sample(32).expect("session samples");
    println!(
        "expression swap at F32: {} -> {}",
        evasive_surprised.expression, evasive_smile.expression
    );
    println!("  surprised anchors: {}", anchors(&evasive_surprised));
    println!("  smile anchors:     {}", anchors(&evasive_smile));
    assert_eq!(
        evasive_surprised.hand_anchors, evasive_smile.hand_anchors,
        "hand anchors must not move when the expression changes"
    );
    println!("hand anchors unchanged by the expression swap: true");

    let undone = session.undo().expect("undo expression swap");
    println!(
        "undo restored expression={} beat={:?} actor={}",
        undone.expression, undone.beat, undone.actor_id
    );

    // Second shot, same actor and anchor ids, new scale.
    let shot2 = installed_recipe(
        1.7,
        [480.0, 300.0],
        saiakera::vector::CanvasSize {
            width_px: 960,
            height_px: 760,
        },
    );
    let report2 = shot2.evaluate(32, None).expect("second shot poses");
    println!(
        "second shot actor={} scale={} anchors: {}",
        report2.actor_id,
        report2.actor_scale,
        anchors(&report2)
    );
    assert_eq!(report2.actor_id, evasive_surprised.actor_id);

    // Hand the evasive pose to the SAI-179 pipeline:
    // plan portably, then render headless once.
    let vector_recipe = to_vector_recipe(&recipe, &evasive_surprised);
    let planned = plan(&vector_recipe, &NoFonts).expect("pose plans");
    println!(
        "vector plan layers={} cost_bytes={}",
        planned.layer_ids.len(),
        planned.cost.estimated_bytes
    );
    let fonts = FontSet::new();
    let mut device = VelloCpuDevice::new(640, 420);
    let mut out = FrameBuffer::new(640, 420);
    let rendered = render_recipe(&vector_recipe, &fonts, &mut device, 32, &mut out, 1.0)
        .expect("pose renders headless");
    println!(
        "rendered F32 digest={} device={} encodings={}",
        rendered.digest, rendered.device.device_id, evasive_surprised.counters.encodings
    );
}
