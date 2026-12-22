//! SAI-185 regression through the public API: a
//! +60 design-pixel pan shifts sky, mountains,
//! vegetation and foreground by exactly -6, -18,
//! -36 and -72 design pixels and reversing it
//! recovers the original coordinates (AC1);
//! strip coverage holds at both pan limits under
//! two aspect ratios, gaps outside the supported
//! crop are reported, the occlusion order is
//! stable against the moving subject and screen
//! labels stay fixed (AC2); a flat plate maps to
//! its declared plane inside its cone and views
//! outside it refuse with no unseen-side or
//! volumetric claim (AC3); a vegetation-scoped
//! seed change reuses the other layers, a
//! bounded framing report precedes preview, and
//! a selected frame after a reverse seek agrees
//! without regenerating the environment (AC4).
//! Expected values are restated from the recipe
//! arithmetic here, not read back from samples.

use saiakera::parallax::{
    EvaluationRequest, FOREGROUND_LAYER, FRAME_OUT_OF_RANGE, INVALID_PAN, INVALID_PARALLAX_RECIPE,
    MOUNTAINS_LAYER, PlateView, SKY_LAYER, UNKNOWN_LAYER, VEGETATION_LAYER, VIEW_OUTSIDE_CONE,
    installed_recipe, plan,
};
use saiakera::vector::{CanvasSize, FontMetrics, GlyphMetric, TextMeasurer, plan as vector_plan};

fn planned() -> saiakera::parallax::ParallaxPlan {
    plan(&installed_recipe()).expect("installed recipe plans")
}

fn layer<'a>(
    report: &'a saiakera::parallax::ParallaxReport,
    id: &str,
) -> &'a saiakera::parallax::LayerSample {
    report
        .layers
        .iter()
        .find(|sample| sample.layer_id == id)
        .unwrap_or_else(|| panic!("layer {id} sampled"))
}

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn sai185_ac1_pan60_exact_shifts_and_reverse_recovery() {
    let planned = planned();
    let recipe = installed_recipe();
    let base = planned
        .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
        .unwrap();
    let panned = planned
        .evaluate(&EvaluationRequest::new(0, [60.0, 0.0]))
        .unwrap();
    // Restated from the acceptance factors: shift
    // is -factor * pan, before viewport scaling.
    for (id, factor) in [
        (SKY_LAYER, 0.1),
        (MOUNTAINS_LAYER, 0.3),
        (VEGETATION_LAYER, 0.6),
        (FOREGROUND_LAYER, 1.2),
    ] {
        let sample = layer(&panned, id);
        let want = -factor * 60.0;
        assert!(
            approx(sample.shift_px[0], want, 0.5),
            "{id} shift {} vs restated {want}",
            sample.shift_px[0]
        );
        assert_eq!(sample.factor, factor);
        let before = layer(&base, id);
        assert_eq!(sample.elements.len(), before.elements.len());
        for (a, b) in sample.elements.iter().zip(&before.elements) {
            assert_eq!(a.element_id, b.element_id);
            assert_eq!(
                a.anchor_local_px, b.anchor_local_px,
                "local anchors never move"
            );
            assert!(
                approx(a.anchor_design_px[0] - b.anchor_design_px[0], want, 0.5),
                "{} {} design delta vs {want}",
                id,
                a.element_id
            );
            assert!(approx(
                a.anchor_design_px[1] - b.anchor_design_px[1],
                0.0,
                0.5
            ));
        }
    }
    // Absolute subject anchor restated from the
    // recipe: vegetation origin is centred on the
    // 960x540 design canvas, so design anchor at
    // pan 0 frame 0 is origin + anchor_local.
    let veg = recipe
        .layers
        .iter()
        .find(|def| def.id == VEGETATION_LAYER)
        .unwrap();
    let origin = [(960.0 - veg.width_px) / 2.0, (540.0 - veg.height_px) / 2.0];
    let want_subject = [
        origin[0] + recipe.subject.anchor_local_px[0],
        origin[1] + recipe.subject.anchor_local_px[1],
    ];
    assert!(approx(
        base.subject.position_design_px[0],
        want_subject[0],
        1e-9
    ));
    assert!(approx(
        base.subject.position_design_px[1],
        want_subject[1],
        1e-9
    ));
    // Subject rides the vegetation factor 0.6.
    assert!(approx(
        panned.subject.position_design_px[0],
        want_subject[0] - 36.0,
        1e-9
    ));
    assert!(approx(
        panned.subject.position_design_px[1],
        want_subject[1],
        1e-9
    ));

    let back = planned
        .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
        .unwrap();
    assert_eq!(
        back, base,
        "reversed pan recovers the original report exactly"
    );
}

#[test]
fn sai185_ac2_coverage_limits_aspects_occlusion_and_fixed_labels() {
    let planned = planned();
    let recipe = installed_recipe();
    // Restated geometry: height-anchored scaling,
    // strips centred on the design canvas.
    for viewport in [
        CanvasSize {
            width_px: 1280,
            height_px: 720,
        }, // 16:9
        CanvasSize {
            width_px: 800,
            height_px: 600,
        }, // 4:3
    ] {
        let scale = viewport.height_px as f64 / 540.0;
        let visible_w = viewport.width_px as f64 / scale;
        let visible = [
            [(960.0 - visible_w) / 2.0, 0.0],
            [(960.0 - visible_w) / 2.0 + visible_w, 540.0],
        ];
        for pan in [
            [180.0, 45.0],
            [-180.0, -45.0],
            [180.0, -45.0],
            [-180.0, 45.0],
        ] {
            let report = planned
                .evaluate(&EvaluationRequest::new(24, pan).with_viewport(viewport))
                .unwrap();
            assert!(approx(report.viewport_scale, scale, 1e-12));
            assert!(approx(
                report.visible_design_rect[0][0],
                visible[0][0],
                1e-9
            ));
            assert!(approx(
                report.visible_design_rect[1][0],
                visible[1][0],
                1e-9
            ));
            for def in &recipe.layers {
                let sample = layer(&report, &def.id);
                let origin = [(960.0 - def.width_px) / 2.0, (540.0 - def.height_px) / 2.0];
                let want_min = [
                    origin[0] - def.factor * pan[0],
                    origin[1] - def.factor * pan[1],
                ];
                assert!(
                    approx(sample.interval_design_px[0][0], want_min[0], 1e-9)
                        && approx(sample.interval_design_px[0][1], want_min[1], 1e-9),
                    "{} interval min {:?} vs restated {want_min:?}",
                    def.id,
                    sample.interval_design_px[0]
                );
                assert!(
                    sample.covers_viewport,
                    "{} covers {}x{} at pan {pan:?}: gaps {} {} {} {}",
                    def.id,
                    viewport.width_px,
                    viewport.height_px,
                    sample.gap_left_px,
                    sample.gap_right_px,
                    sample.gap_top_px,
                    sample.gap_bottom_px
                );
                assert_eq!(sample.gap_left_px, 0.0);
                assert_eq!(sample.gap_right_px, 0.0);
            }
            assert!(report.subject.inside_visible);
            assert_eq!(
                report.occlusion_order,
                [
                    "sky",
                    "mountains",
                    "vegetation",
                    "walker",
                    "foreground",
                    "label:title",
                    "label:subject-note"
                ]
            );
        }
    }

    // Outside the supported crop the gap is
    // reported per side, with none hidden: at
    // pan +180 a 1260px-wide visible rect leaves
    // the sky strip 98 design px short on the right.
    let wide = EvaluationRequest::new(0, [180.0, 0.0]).with_viewport(CanvasSize {
        width_px: 1260,
        height_px: 540,
    });
    let framing = planned.framing_report(&wide).unwrap();
    assert!(framing.outside_supported_crop);
    let sky_right = framing
        .gaps_outside_supported_crop
        .iter()
        .find(|gap| gap.layer_id == SKY_LAYER && gap.side == "right")
        .expect("sky right gap reported");
    // Sky: origin -70, shift -18, width 1100 ends
    // at 1012; visible ends at (960+1260)/2 = 1110.
    assert!(approx(sky_right.gap_px, 1110.0 - 1012.0, 1e-9));

    // Moving-subject occlusion: declared order is
    // constant while foreground-over-subject and
    // subject-over-vegetation overlaps both occur.
    let order = planned.occlusion_order();
    let mut saw_foreground = false;
    let mut saw_vegetation = false;
    for frame in [0u32, 24, 47] {
        for step in -12..=12i32 {
            let report = planned
                .evaluate(&EvaluationRequest::new(frame, [step as f64 * 15.0, 0.0]))
                .unwrap();
            assert_eq!(report.occlusion_order, order);
            saw_foreground |= report.subject.foreground_occlusion_fraction > 0.0;
            saw_vegetation |= report.subject.vegetation_occlusion_fraction > 0.0;
        }
    }
    assert!(
        saw_foreground,
        "foreground occludes the moving subject somewhere"
    );
    assert!(saw_vegetation, "subject overlaps vegetation somewhere");

    // Screen-space labels never move with pan/frame.
    let labels_a = planned
        .evaluate(&EvaluationRequest::new(0, [-180.0, -45.0]))
        .unwrap()
        .screen_labels;
    let labels_b = planned
        .evaluate(&EvaluationRequest::new(47, [180.0, 45.0]))
        .unwrap()
        .screen_labels;
    assert_eq!(labels_a, labels_b);
    assert_eq!(labels_a.len(), 2);
}

#[test]
fn sai185_ac3_flat_plate_cone_and_honest_claims() {
    let planned = planned();
    // Declared plane: mountains centre design
    // [480, 300] at pan 0, scale 2 px/unit.
    let face_on = planned
        .project_plate_point([10.0, 5.0], [0.0, 0.0], PlateView::default())
        .unwrap();
    assert!(approx(face_on.point_design_px[0], 480.0 + 20.0, 1e-9));
    assert!(approx(face_on.point_design_px[1], 300.0 + 10.0, 1e-9));
    assert_eq!(face_on.depth_claim, "flat_plane_only");
    assert!(!face_on.unseen_sides_claimed);
    assert!(!face_on.volumetric_depth_claimed);

    // Inside the cone: orthographic foreshortening.
    let tilted = planned
        .project_plate_point(
            [10.0, 5.0],
            [60.0, 0.0],
            PlateView {
                yaw_deg: 18.0,
                pitch_deg: 12.0,
            },
        )
        .unwrap();
    let want_x = 480.0 - 0.3 * 60.0 + 20.0 * 18f64.to_radians().cos();
    let want_y = 300.0 + 10.0 * 12f64.to_radians().cos();
    assert!(approx(tilted.point_design_px[0], want_x, 1e-9));
    assert!(approx(tilted.point_design_px[1], want_y, 1e-9));

    for view in [
        PlateView {
            yaw_deg: 19.0,
            pitch_deg: 0.0,
        },
        PlateView {
            yaw_deg: 90.0,
            pitch_deg: 0.0,
        },
        PlateView {
            yaw_deg: 0.0,
            pitch_deg: -13.0,
        },
        PlateView {
            yaw_deg: 180.0,
            pitch_deg: 0.0,
        },
    ] {
        let err = planned
            .project_plate_point([0.0, 0.0], [0.0, 0.0], view)
            .unwrap_err();
        assert_eq!(err.code, VIEW_OUTSIDE_CONE, "view {view:?} refused");
        let next = err.next_action.unwrap();
        assert!(next.contains("18") || next.contains("12"), "{next}");
        assert!(err.message.contains("no unseen sides"), "{}", err.message);
    }
    // Evaluation refuses out-of-cone views too.
    let err = planned
        .evaluate(
            &EvaluationRequest::new(0, [0.0, 0.0]).with_plate_view(PlateView {
                yaw_deg: 30.0,
                pitch_deg: 0.0,
            }),
        )
        .unwrap_err();
    assert_eq!(err.code, VIEW_OUTSIDE_CONE);
    // And the reports never claim volume.
    let report = planned
        .evaluate(&EvaluationRequest::new(0, [0.0, 0.0]))
        .unwrap();
    assert_eq!(report.plate.depth_claim, "flat_plane_only");
    assert!(!report.plate.unseen_sides_claimed);
    assert!(!report.plate.volumetric_depth_claimed);
    assert_eq!(report.depth_claim, "flat_layers_only");
}

#[test]
fn sai185_ac4_scoped_seed_framing_and_reverse_seek() {
    let planned = planned();
    let generations_before = planned.generation_count();
    let (reseeded, reuse) = planned.reseed_layer(VEGETATION_LAYER, 99).unwrap();
    assert_eq!(reuse.regenerated_layers, [VEGETATION_LAYER]);
    assert_eq!(reuse.reused_layers, ["sky", "mountains", "foreground"]);
    assert_eq!(reuse.generations, 1);
    assert_eq!(
        reuse.elements_regenerated,
        planned.layer(VEGETATION_LAYER).unwrap().elements.len()
    );
    assert_eq!(
        reuse.elements_reused,
        planned.element_count() - reuse.elements_regenerated
    );
    for id in [SKY_LAYER, MOUNTAINS_LAYER, FOREGROUND_LAYER] {
        assert_eq!(
            reseeded.layer(id),
            planned.layer(id),
            "{id} generated content reused untouched"
        );
        assert_eq!(
            reseeded.layer(id).unwrap().fingerprint,
            planned.layer(id).unwrap().fingerprint
        );
    }
    assert_ne!(
        reseeded.layer(VEGETATION_LAYER).unwrap().fingerprint,
        planned.layer(VEGETATION_LAYER).unwrap().fingerprint
    );
    assert_ne!(
        reseeded.layer(VEGETATION_LAYER).unwrap().elements,
        planned.layer(VEGETATION_LAYER).unwrap().elements
    );
    assert_eq!(reseeded.generation_count(), generations_before + 1);
    assert_eq!(
        planned.generation_count(),
        generations_before,
        "original unchanged"
    );
    // Authored ids survive the reseed.
    assert_eq!(reseeded.recipe().subject.id, planned.recipe().subject.id);
    assert_eq!(reseeded.recipe().flat_plate.asset_id, "backdrop-plate");
    assert_eq!(reseeded.recipe().seeds.sky, planned.recipe().seeds.sky);
    assert_eq!(reseeded.recipe().seeds.vegetation, 99);

    // Bounded framing before preview: coverage and
    // readability with zero generation/encodings.
    let request = EvaluationRequest::new(24, [60.0, 0.0]).with_viewport(CanvasSize {
        width_px: 1280,
        height_px: 720,
    });
    let framing = planned.framing_report(&request).unwrap();
    assert_eq!(framing.counters.layers_generated, 0);
    assert_eq!(framing.counters.encodings, 0);
    assert_eq!(framing.counters.environment_generations, generations_before);
    assert_eq!(framing.counters.samples_read, 1);
    assert!(framing.layers.iter().all(|row| row.covers_viewport));
    assert!(framing.gaps_outside_supported_crop.is_empty());
    assert!(framing.subject_readable);
    assert_eq!(planned.generation_count(), generations_before);

    // Selected frame and reverse seek coincide,
    // and seeking regenerates nothing.
    let frames = [0u32, 23, 24, 47];
    let forward: Vec<_> = frames
        .iter()
        .map(|frame| {
            planned
                .evaluate(&EvaluationRequest::new(*frame, [60.0, 0.0]))
                .unwrap()
        })
        .collect();
    let mut backward: Vec<_> = frames
        .iter()
        .rev()
        .map(|frame| {
            planned
                .evaluate(&EvaluationRequest::new(*frame, [60.0, 0.0]))
                .unwrap()
        })
        .collect();
    backward.reverse();
    assert_eq!(forward, backward);
    assert_eq!(planned.generation_count(), generations_before);
    let selected = planned
        .evaluate(&EvaluationRequest::new(24, [60.0, 0.0]))
        .unwrap();
    assert_eq!(selected.counters.layers_generated, 0);
    assert_eq!(selected.counters.encodings, 0);
}

#[test]
fn sai185_domain_refusals_name_their_repairs() {
    let mut bad = installed_recipe();
    bad.layers
        .iter_mut()
        .find(|layer| layer.id == VEGETATION_LAYER)
        .unwrap()
        .factor = 0.9;
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, INVALID_PARALLAX_RECIPE);
    assert!(err.next_action.unwrap().contains("0.6"));

    let planned = planned();
    let err = planned.reseed_layer("undergrowth", 1).unwrap_err();
    assert_eq!(err.code, UNKNOWN_LAYER);
    assert!(err.next_action.unwrap().contains("vegetation"));

    let err = planned
        .evaluate(&EvaluationRequest::new(0, [999.0, 0.0]))
        .unwrap_err();
    assert_eq!(err.code, INVALID_PAN);
    assert!(err.next_action.unwrap().contains("180"));

    let err = planned
        .evaluate(&EvaluationRequest::new(48, [0.0, 0.0]))
        .unwrap_err();
    assert_eq!(err.code, FRAME_OUT_OF_RANGE);
}

struct NoFonts;
impl TextMeasurer for NoFonts {
    fn font_metrics(&self, _font_id: &str, _size_px: f64) -> Option<FontMetrics> {
        None
    }
    fn glyph(&self, _font_id: &str, _ch: char, _size_px: f64) -> Option<GlyphMetric> {
        None
    }
}

#[test]
fn sai185_vector_pipeline_consumes_the_evaluation() {
    use saiakera::vector::render::{FontSet, FrameBuffer, VelloCpuDevice, render_recipe};
    let planned = planned();
    let selected = planned
        .evaluate(&EvaluationRequest::new(24, [60.0, 0.0]))
        .unwrap();
    let vector_recipe = saiakera::parallax::to_vector_recipe(&planned, &selected);
    let planned_vector =
        vector_plan(&vector_recipe, &NoFonts).expect("evaluation plans on SAI-179");
    // Field layers, shaped elements, then the
    // subject after its plane layer elements.
    let walker_at = planned_vector
        .layer_ids
        .iter()
        .position(|id| id == "walker")
        .expect("subject layer present");
    let foreground_at = planned_vector
        .layer_ids
        .iter()
        .position(|id| id == FOREGROUND_LAYER)
        .expect("foreground field present");
    assert!(walker_at < foreground_at, "subject draws under foreground");

    let fonts = FontSet::new();
    let mut device = VelloCpuDevice::new(960, 540);
    let mut out = FrameBuffer::new(960, 540);
    let first = render_recipe(&vector_recipe, &fonts, &mut device, 24, &mut out, 1.0).unwrap();
    // Reverse seek back to the selected frame.
    let _ = planned
        .evaluate(&EvaluationRequest::new(47, [60.0, 0.0]))
        .unwrap();
    let _ = planned
        .evaluate(&EvaluationRequest::new(0, [60.0, 0.0]))
        .unwrap();
    let again_report = planned
        .evaluate(&EvaluationRequest::new(24, [60.0, 0.0]))
        .unwrap();
    assert_eq!(again_report, selected);
    let again_recipe = saiakera::parallax::to_vector_recipe(&planned, &again_report);
    let again = render_recipe(&again_recipe, &fonts, &mut device, 24, &mut out, 1.0).unwrap();
    assert_eq!(
        first.digest, again.digest,
        "selected image coincides after reverse seek"
    );
    assert_eq!(planned.generation_count(), 4, "seeking regenerates nothing");

    let other = planned
        .evaluate(&EvaluationRequest::new(24, [0.0, 0.0]))
        .unwrap();
    let other_recipe = saiakera::parallax::to_vector_recipe(&planned, &other);
    let shifted = render_recipe(&other_recipe, &fonts, &mut device, 24, &mut out, 1.0).unwrap();
    assert_ne!(
        first.digest, shifted.digest,
        "pan changes the selected image"
    );
}
