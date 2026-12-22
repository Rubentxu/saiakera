//! SAI-185 example: move through four procedural
//! layers (sky 0.1, mountains 0.3, vegetation 0.6,
//! foreground 1.2) and keep the anchored subject
//! readable. The first check pans the camera +60
//! design pixels and inspects sky, mountains,
//! trees and foreground anchors; coverage is
//! verified at both pan limits under two aspect
//! ratios with gaps reported outside the
//! supported crop; one flat plate is mapped to
//! its declared plane inside its cone and a view
//! outside it is refused; a vegetation-scoped
//! seed change reuses the other layers, the
//! framing report precedes any preview, and a
//! selected frame rendered after a reverse seek
//! coincides without regenerating the landscape.
//! Run with:
//!
//! `cargo run --release --locked --example sai185_parallax`

use saiakera::parallax::{
    EvaluationRequest, FOREGROUND_LAYER, INVALID_PAN, MOUNTAINS_LAYER, PlateView, SKY_LAYER,
    VEGETATION_LAYER, VIEW_OUTSIDE_CONE, installed_recipe, plan, source_revision, to_vector_recipe,
};
use saiakera::vector::render::{FontSet, FrameBuffer, VelloCpuDevice, render_recipe};
use saiakera::vector::{CanvasSize, FontMetrics, GlyphMetric, TextMeasurer, plan as vector_plan};
use std::time::Instant;

struct NoFonts;
impl TextMeasurer for NoFonts {
    fn font_metrics(&self, _font_id: &str, _size_px: f64) -> Option<FontMetrics> {
        None
    }
    fn glyph(&self, _font_id: &str, _ch: char, _size_px: f64) -> Option<GlyphMetric> {
        None
    }
}

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn main() {
    let started = Instant::now();
    let recipe = installed_recipe();
    println!(
        "sai185 parallax-landscape revision={} canvas={}x{} supported_width={}",
        &source_revision()[..16],
        recipe.canvas.width_px,
        recipe.canvas.height_px,
        recipe.supported_visible_width_px
    );
    let planned = plan(&recipe).expect("installed recipe plans");
    assert_eq!(planned.generation_count(), 4);
    println!(
        "environment PASS layers=4 elements={} generations={}",
        planned.element_count(),
        planned.generation_count()
    );

    // AC1 first check: pan +60 design px; expected
    // shifts restated from the declared factors.
    let base = planned
        .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
        .expect("base evaluates");
    let panned = planned
        .evaluate(&EvaluationRequest::new(0, [60.0, 0.0]))
        .expect("+60 pan evaluates");
    let expected = [
        (SKY_LAYER, -6.0),
        (MOUNTAINS_LAYER, -18.0),
        (VEGETATION_LAYER, -36.0),
        (FOREGROUND_LAYER, -72.0),
    ];
    for (id, want) in expected {
        let sample = panned
            .layers
            .iter()
            .find(|layer| layer.layer_id == id)
            .unwrap();
        assert!(
            approx(sample.shift_px[0], want, 0.5),
            "{id} shift {} vs {want}",
            sample.shift_px[0]
        );
        assert_eq!(sample.shift_px[1], 0.0);
        let before = base
            .layers
            .iter()
            .find(|layer| layer.layer_id == id)
            .unwrap();
        for (a, b) in sample.elements.iter().zip(&before.elements) {
            assert_eq!(a.element_id, b.element_id);
            assert!(approx(
                a.anchor_design_px[0] - b.anchor_design_px[0],
                want,
                0.5
            ));
            assert!(approx(
                a.anchor_design_px[1] - b.anchor_design_px[1],
                0.0,
                0.5
            ));
        }
        println!(
            "AC1 layer={} factor={} pan=+60 shift_x={:.1} elements={}",
            sample.layer_id,
            sample.factor,
            sample.shift_px[0],
            sample.elements.len()
        );
    }
    // Inspect the named anchors of the first check.
    let sun = &panned.layers[0].elements[0];
    assert_eq!(sun.element_id, "sky-sun");
    let ridge = &panned.layers[1].elements[6];
    assert_eq!(ridge.kind, "ridge_point");
    let trees = &panned.layers[2];
    assert!(trees.elements.iter().all(|e| e.kind == "tree"));
    let rocks = &panned.layers[3];
    assert!(rocks.elements.iter().all(|e| e.kind == "rock"));
    println!(
        "AC1 anchors PASS sky_sun={:?} mountain_ridge={:?} trees={} rocks={}",
        sun.anchor_design_px,
        ridge.anchor_design_px,
        trees.elements.len(),
        rocks.elements.len()
    );
    let reversed = planned
        .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
        .expect("reversed pan evaluates");
    assert_eq!(
        reversed, base,
        "reversing the pan recovers the original report"
    );
    println!("AC1 reverse PASS pan +60 -> 0 recovers original coordinates exactly");

    // AC1 negative control: a pan outside the
    // declared limits refuses with its nearest bound.
    let err = planned
        .evaluate(&EvaluationRequest::new(0, [999.0, 0.0]))
        .unwrap_err();
    assert_eq!(err.code, INVALID_PAN);
    assert!(
        err.next_action
            .as_deref()
            .unwrap_or_default()
            .contains("180")
    );
    println!(
        "AC1 negative PASS pan=+999 refused code={} nearest_bound=180",
        err.code
    );
    println!("AC1 PASS shifts=[-6,-18,-36,-72] tolerance_px=0.5 reverse=exact");

    // AC2: coverage at both pan limits under two
    // aspect ratios (16:9 and 4:3); gaps outside
    // the supported crop are reported, not hidden.
    let aspects = [
        (
            "16:9",
            CanvasSize {
                width_px: 1280,
                height_px: 720,
            },
        ),
        (
            "4:3",
            CanvasSize {
                width_px: 800,
                height_px: 600,
            },
        ),
    ];
    for (name, viewport) in aspects {
        for pan in [[180.0, 45.0], [-180.0, -45.0]] {
            let request = EvaluationRequest::new(24, pan).with_viewport(viewport);
            let report = planned.evaluate(&request).expect("limit evaluates");
            for layer in &report.layers {
                assert!(
                    layer.covers_viewport,
                    "{} {} pan={pan:?} gaps l={} r={} t={} b={}",
                    name,
                    layer.layer_id,
                    layer.gap_left_px,
                    layer.gap_right_px,
                    layer.gap_top_px,
                    layer.gap_bottom_px
                );
            }
            assert!(
                report.subject.inside_visible,
                "subject inside at {name} {pan:?}"
            );
            println!(
                "AC2 coverage PASS aspect={} pan={:?} layers=4/4 covered subject=inside",
                name, pan
            );
        }
    }
    let wide = EvaluationRequest::new(0, [180.0, 0.0]).with_viewport(CanvasSize {
        width_px: 1260,
        height_px: 540,
    });
    let framing = planned.framing_report(&wide).expect("wide framing reports");
    assert!(framing.outside_supported_crop);
    let sky_gap = framing
        .gaps_outside_supported_crop
        .iter()
        .find(|gap| gap.layer_id == SKY_LAYER && gap.side == "right")
        .expect("sky right gap reported outside the supported crop");
    assert!(sky_gap.gap_px > 0.0);
    println!(
        "AC2 outside-crop PASS viewport=1260x540 sky_gap_right={:.1} reported (supported_width=960)",
        sky_gap.gap_px
    );

    // AC2 occlusion: the declared order is stable,
    // the moving subject is occluded by foreground
    // rocks somewhere in the pan range and occludes
    // vegetation trees somewhere in it too.
    let order = planned.occlusion_order();
    let mut max_foreground = 0.0f64;
    let mut max_foreground_pan = 0.0f64;
    let mut max_vegetation = 0.0f64;
    for frame in [0u32, 24, 47] {
        for step in -12..=12i32 {
            let pan_x = step as f64 * 15.0;
            let report = planned
                .evaluate(&EvaluationRequest::new(frame, [pan_x, 0.0]))
                .unwrap();
            assert_eq!(report.occlusion_order, order, "occlusion order stable");
            if report.subject.foreground_occlusion_fraction > max_foreground {
                max_foreground = report.subject.foreground_occlusion_fraction;
                max_foreground_pan = pan_x;
            }
            if report.subject.vegetation_occlusion_fraction > max_vegetation {
                max_vegetation = report.subject.vegetation_occlusion_fraction;
            }
        }
    }
    assert!(
        max_foreground > 0.0,
        "foreground occludes the subject somewhere"
    );
    assert!(
        max_vegetation > 0.0,
        "subject overlaps vegetation somewhere"
    );
    println!(
        "AC2 occlusion PASS order={:?} max_foreground_share={:.4} at pan_x={} max_vegetation_share={:.4}",
        order, max_foreground, max_foreground_pan, max_vegetation
    );

    // AC2: screen-space labels stay fixed.
    let labels_a = planned
        .evaluate(&EvaluationRequest::new(0, [-180.0, -45.0]))
        .unwrap()
        .screen_labels;
    let labels_b = planned
        .evaluate(&EvaluationRequest::new(47, [180.0, 45.0]))
        .unwrap()
        .screen_labels;
    assert_eq!(
        labels_a, labels_b,
        "screen labels fixed under pan and frame"
    );
    println!(
        "AC2 labels PASS fixed={} positions={:?}",
        labels_a.len(),
        labels_a
            .iter()
            .map(|label| label.position_design_px)
            .collect::<Vec<_>>()
    );
    println!("AC2 PASS coverage_limits=2 aspects gaps_outside_crop=reported labels=fixed");

    // AC3: flat plate on its declared plane,
    // explicit scale 2 px/unit, cone ±18°/±12°.
    let face_on = planned
        .project_plate_point([10.0, 5.0], [60.0, 0.0], PlateView::default())
        .expect("face-on plate point projects");
    // Mountains centre design [480,300]; pan +60
    // shifts the plane by -0.3*60 = -18 in x.
    assert!(approx(
        face_on.point_design_px[0],
        480.0 - 18.0 + 20.0,
        1e-9
    ));
    assert!(approx(face_on.point_design_px[1], 310.0, 1e-9));
    let tilted = planned
        .project_plate_point(
            [10.0, 5.0],
            [60.0, 0.0],
            PlateView {
                yaw_deg: 18.0,
                pitch_deg: 12.0,
            },
        )
        .expect("cone-edge plate point projects");
    let want_x = 462.0 + 20.0 * 18f64.to_radians().cos();
    let want_y = 300.0 + 10.0 * 12f64.to_radians().cos();
    assert!(approx(tilted.point_design_px[0], want_x, 1e-9));
    assert!(approx(tilted.point_design_px[1], want_y, 1e-9));
    assert!(!tilted.unseen_sides_claimed && !tilted.volumetric_depth_claimed);
    println!(
        "AC3 plate PASS asset={} scale_px_per_unit=2 face_on={:?} cone_edge=[{:.2},{:.2}] depth_claim={} unseen_sides=false volumetric=false",
        tilted.asset_id,
        face_on.point_design_px,
        tilted.point_design_px[0],
        tilted.point_design_px[1],
        tilted.depth_claim
    );
    let err = planned
        .project_plate_point(
            [10.0, 5.0],
            [0.0, 0.0],
            PlateView {
                yaw_deg: 30.0,
                pitch_deg: 0.0,
            },
        )
        .unwrap_err();
    assert_eq!(err.code, VIEW_OUTSIDE_CONE);
    assert!(
        err.next_action
            .as_deref()
            .unwrap_or_default()
            .contains("18")
    );
    let err = planned
        .evaluate(
            &EvaluationRequest::new(0, [0.0, 0.0]).with_plate_view(PlateView {
                yaw_deg: 0.0,
                pitch_deg: -20.0,
            }),
        )
        .unwrap_err();
    assert_eq!(err.code, VIEW_OUTSIDE_CONE);
    println!(
        "AC3 negative PASS yaw=30 and pitch=-20 refused code={} nearest_bounds=[18,12]",
        VIEW_OUTSIDE_CONE
    );
    println!("AC3 PASS plane=declared scale=explicit cone=enforced flat_only=true");

    // AC4: framing report before preview, then a
    // vegetation-scoped reseed reusing other layers.
    let request = EvaluationRequest::new(24, [60.0, 0.0]).with_viewport(CanvasSize {
        width_px: 1280,
        height_px: 720,
    });
    let framing = planned
        .framing_report(&request)
        .expect("framing precedes preview");
    assert_eq!(framing.counters.layers_generated, 0);
    assert_eq!(framing.counters.encodings, 0);
    assert!(
        framing.subject_readable,
        "subject readable in framing: {framing:?}"
    );
    assert!(framing.gaps_outside_supported_crop.is_empty());
    println!(
        "AC4 framing PASS layers_generated={} encodings={} environment_generations={} subject_readable=true covered={}/4",
        framing.counters.layers_generated,
        framing.counters.encodings,
        framing.counters.environment_generations,
        framing.layers.iter().filter(|l| l.covers_viewport).count()
    );
    let (reseeded, reuse) = planned
        .reseed_layer(VEGETATION_LAYER, 99)
        .expect("vegetation reseed");
    assert_eq!(reuse.regenerated_layers, [VEGETATION_LAYER]);
    assert_eq!(reuse.reused_layers.len(), 3);
    assert_eq!(reuse.generations, 1);
    for id in [SKY_LAYER, MOUNTAINS_LAYER, FOREGROUND_LAYER] {
        assert_eq!(
            reseeded.layer(id).unwrap(),
            planned.layer(id).unwrap(),
            "{id} reused"
        );
    }
    assert_ne!(
        reseeded.layer(VEGETATION_LAYER).unwrap().fingerprint,
        planned.layer(VEGETATION_LAYER).unwrap().fingerprint
    );
    assert_eq!(reseeded.generation_count(), 5);
    println!(
        "AC4 reseed PASS regenerated={:?} reused={:?} elements_regenerated={} elements_reused={} generations={}",
        reuse.regenerated_layers,
        reuse.reused_layers,
        reuse.elements_regenerated,
        reuse.elements_reused,
        reuse.generations
    );

    // AC4: one selected frame and a reverse seek
    // agree without regenerating the environment.
    let selected_request = EvaluationRequest::new(24, [60.0, 0.0]);
    let selected = planned
        .evaluate(&selected_request)
        .expect("selected evaluates");
    let vector_recipe = to_vector_recipe(&planned, &selected);
    let planned_vector = vector_plan(&vector_recipe, &NoFonts).expect("selected frame plans");
    println!(
        "AC4 selected PASS frame=24 pan=+60 vector_layers={} cost_bytes={}",
        planned_vector.layer_ids.len(),
        planned_vector.cost.estimated_bytes
    );
    let fonts = FontSet::new();
    let mut device = VelloCpuDevice::new(960, 540);
    let mut out = FrameBuffer::new(960, 540);
    let first = render_recipe(&vector_recipe, &fonts, &mut device, 24, &mut out, 1.0)
        .expect("selected frame renders");
    let forward: Vec<_> = [0u32, 23, 24, 47]
        .iter()
        .map(|frame| {
            planned
                .evaluate(&EvaluationRequest::new(*frame, [60.0, 0.0]))
                .unwrap()
        })
        .collect();
    let mut backward: Vec<_> = [47u32, 24, 23, 0]
        .iter()
        .map(|frame| {
            planned
                .evaluate(&EvaluationRequest::new(*frame, [60.0, 0.0]))
                .unwrap()
        })
        .collect();
    backward.reverse();
    assert_eq!(forward, backward, "reverse seek coincides");
    let again_report = planned
        .evaluate(&selected_request)
        .expect("reverse seek evaluates");
    assert_eq!(again_report, selected);
    let again_recipe = to_vector_recipe(&planned, &again_report);
    let again = render_recipe(&again_recipe, &fonts, &mut device, 24, &mut out, 1.0)
        .expect("reverse-seek frame renders");
    assert_eq!(
        first.digest, again.digest,
        "selected image coincides after reverse seek"
    );
    assert_eq!(planned.generation_count(), 4, "seeks regenerate nothing");
    println!(
        "AC4 seek PASS selected_digest={} reverse_digest={} coincident=true environment_generations={} encodings={}",
        &first.digest[..16],
        &again.digest[..16],
        planned.generation_count(),
        selected.counters.encodings
    );
    println!("AC4 PASS scoped_seed=reuse framing=bounded seek=pure");

    println!(
        "counters layers={} elements={} samples_read={} layers_generated={} environment_generations={} encodings={}",
        selected.counters.layers,
        selected.counters.elements,
        selected.counters.samples_read,
        selected.counters.layers_generated,
        selected.counters.environment_generations,
        selected.counters.encodings
    );
    println!(
        "NOT_RUN human_visual_judgment_and_gpu_compositing: digest equality and strip coverage are machine evidence, not a look at the rendered frame"
    );
    println!("duration_ms={}", started.elapsed().as_millis());
    println!("VERDICT AC1=PASS AC2=PASS AC3=PASS AC4=PASS");
}
