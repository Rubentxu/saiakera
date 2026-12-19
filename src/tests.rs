use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};
use crate::planner::measure_cache::{
    MEASURE_EVALUATOR_VERSION, decode_entry, encode_entry, key_for_view, measure_key,
};
use crate::planner::{
    Brief, CandidateObservation, DOCUMENT_REVISION_VERSION, Diagnostic, EVALUATOR_SEMANTIC_VERSION,
    Evaluation, MEASURER_SEMANTIC_VERSION, MeasureCache, Measurement, Patch, PlanDecision,
    Preference, RENDERER_SEMANTIC_VERSION, RefinementSpec, Verdict, best_failure_candidate,
    build_provenance, decide_plan, evaluation_fingerprint_for, render_fingerprint_for,
    select_candidate,
};
use crate::render;
use crate::scene::{H, Layout, Sample, Surface, W};
use glam::{Vec3, vec3};

fn brief() -> Brief {
    Brief {
        version: 1,
        shot: "prueba".into(),
        fps: 24,
        frames: 4,
        camera_end_cm: 0,
        candidate_ends_cm: vec![600, 500],
        keep_hidden_until: 1,
        max_visible_before_pct: 0,
        show_from: 3,
        min_visible_pct: 90,
        min_screen_pct: 3,
        preference: None,
    }
}

fn port_margin() -> Brief {
    serde_json::from_str(include_str!("../examples/margen.json")).unwrap()
}

fn proposed_end(plan: &crate::planner::Plan) -> Option<u16> {
    plan.patch
        .as_ref()
        .map(|Patch::SetCameraEnd { end_cm, .. }| *end_cm)
}

fn row(plan: &crate::planner::Plan, end_cm: u16) -> serde_json::Value {
    let rows = serde_json::to_value(&plan.candidates).unwrap();
    rows.as_array()
        .unwrap()
        .iter()
        .find(|c| c["end_cm"] == end_cm)
        .unwrap_or_else(|| panic!("no hay candidata para {end_cm}"))
        .clone()
}

fn patch(b: &Brief, end_cm: u16) -> Patch {
    Patch::SetCameraEnd {
        shot: b.shot.clone(),
        base_revision: b.revision(),
        end_cm,
    }
}

fn pillar_behind() -> Layout {
    Layout {
        pier_lo: vec3(-0.45, -0.1, -5.0),
        pier_hi: vec3(0.45, 6.4, -3.9),
        drone: vec3(0., 2.34, -2.),
        radius: 1.21,
    }
}

fn pillar_ahead() -> Layout {
    Layout {
        pier_lo: vec3(-0.45, -0.1, 2.5),
        pier_hi: vec3(0.45, 6.4, 3.6),
        ..pillar_behind()
    }
}

#[test]
fn example_matches_the_contract() {
    let b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    b.validate().unwrap();
}

#[test]
fn rejects_overlapping_windows_and_out_of_bounds_values() {
    let b = brief();
    b.validate().unwrap();
    for bad in [
        Brief {
            keep_hidden_until: b.show_from + 1,
            ..b.clone()
        },
        Brief {
            show_from: b.frames,
            ..b.clone()
        },
        Brief {
            fps: 0,
            ..b.clone()
        },
        Brief {
            min_visible_pct: 101,
            ..b.clone()
        },
        Brief {
            candidate_ends_cm: vec![901],
            ..b.clone()
        },
        Brief {
            shot: "../otro".into(),
            ..b
        },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
}

#[test]
fn cannot_weaken_thresholds_through_a_camera_patch() {
    let mut p = serde_json::to_value(patch(&brief(), 500)).unwrap();
    p["min_visible_pct"] = serde_json::json!(1);
    assert!(serde_json::from_value::<Patch>(p).is_err());
}

#[test]
fn stale_and_unauthorised_requests_are_distinct() {
    let mut b = brief();
    let old = patch(&b, 500);
    b.min_visible_pct += 1;
    assert_eq!(b.check(&old).unwrap_err(), "stale_revision");
    assert_eq!(b.check(&patch(&b, 501)).unwrap_err(), "end_not_allowed");
}

#[test]
fn no_projection_is_not_zero_visibility() {
    let empty = Measurement {
        frame: 0,
        isolated_px: 0,
        visible_px: 0,
        clipped: false,
        diagnostic: Diagnostic::NoSubject,
        occlusion: None,
    };
    assert_eq!(empty.pct(), None);
    assert_eq!(
        Measurement {
            isolated_px: 40,
            ..empty
        }
        .pct(),
        Some(0.0)
    );
}

#[test]
fn nearest_valid_choice_wins_and_rechecking_produces_consistent_counts() {
    let b = brief();
    let plan = b.plan();
    assert_eq!(plan.status, "proposed");
    let proposal = plan.patch.unwrap();
    let rows = serde_json::to_value(&plan.candidates).unwrap();
    assert_eq!(rows[1]["passed"], true);
    assert_eq!(rows[2]["passed"], true);
    assert!(matches!(&proposal, Patch::SetCameraEnd { end_cm: 500, .. }));
    let e = b.check(&proposal).unwrap();
    assert!(e.passed);
    assert_eq!(e.failed_frames, 0);
    assert_eq!(e.samples.len(), usize::from(b.frames));
    assert_eq!(e.samples[0].pct(), Some(0.0));
    assert!(e.samples[3].pct().unwrap() >= f64::from(b.min_visible_pct));
    for m in e.samples {
        assert!(m.visible_px <= m.isolated_px && m.isolated_px as usize <= W * H);
    }
}

#[test]
fn impossible_area_never_yields_a_patch() {
    let b = Brief {
        min_screen_pct: 100,
        candidate_ends_cm: vec![500],
        ..brief()
    };
    b.validate().unwrap();
    let plan = b.plan();
    assert_eq!(plan.status, "unsatisfied");
    assert!(plan.patch.is_none());
}

#[test]
fn satisfactory_original_is_left_untouched() {
    let b = Brief {
        camera_end_cm: 500,
        candidate_ends_cm: vec![],
        ..brief()
    };
    let plan = b.plan();
    assert_eq!(plan.status, "already_valid");
    assert!(plan.patch.is_none());
}

#[test]
fn measurement_identifies_the_obstacle_when_the_pillar_changes_side() {
    let b = brief();
    let detras = b.evaluate_with_layout(0, pillar_behind());
    let delante = b.evaluate_with_layout(0, pillar_ahead());
    for m in &detras.samples {
        assert_eq!(m.visible_px, m.isolated_px);
        assert_eq!(m.diagnostic, Diagnostic::Clear);
        assert!(m.occlusion.is_none());
    }
    let m = delante.samples[0];
    assert!(m.visible_px < m.isolated_px);
    assert_eq!(m.diagnostic, Diagnostic::Partial);
    let o = m
        .occlusion
        .expect("el informe debe identificar el obstáculo");
    assert_eq!(o.by, "pier");
    assert_eq!(o.px, m.isolated_px - m.visible_px);
    assert!(o.depth_cm > 0);
    let json = serde_json::to_value(&delante).unwrap();
    assert_eq!(json["samples"][0]["occlusion"]["by"], "pier");
    assert!(
        json["samples"][0]["occlusion"]["depth_cm"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(json["occluder"], "pier");
}

#[test]
fn subjectless_blocked_and_clipped_give_distinct_diagnoses() {
    let b = brief();
    let fuera = b.evaluate_with_layout(
        0,
        Layout {
            drone: vec3(9., 2.34, -2.),
            ..Layout::puerto()
        },
    );
    let blocked = b.evaluate_with_layout(0, Layout::puerto());
    let edge = b.evaluate_with_layout(
        0,
        Layout {
            drone: vec3(5.6, 2.34, -2.),
            ..Layout::puerto()
        },
    );
    assert_eq!(fuera.samples[0].diagnostic, Diagnostic::NoSubject);
    assert_eq!(fuera.samples[0].isolated_px, 0);
    assert_eq!(fuera.samples[0].visible_px, 0);
    assert_eq!(blocked.samples[0].diagnostic, Diagnostic::Covered);
    assert!(blocked.samples[0].isolated_px > 0);
    assert_eq!(blocked.samples[0].visible_px, 0);
    assert_eq!(blocked.samples[0].occlusion.expect("obstáculo").by, "pier");
    assert_eq!(edge.samples[0].diagnostic, Diagnostic::Clipped);
    assert!(edge.samples[0].clipped);
    assert!(edge.samples[0].visible_px > 0);
    for e in [&fuera, &blocked, &edge] {
        for m in &e.samples {
            assert!(m.visible_px <= m.isolated_px);
        }
    }
}

#[test]
fn color_and_measure_come_from_the_same_nearest_object() {
    let empate = Sample {
        dir: Vec3::NEG_Z,
        drone_t: Some(4.),
        pier_t: Some(4.),
    };
    assert_eq!(empate.nearest(), Some((Surface::Pier, 4.)));
    assert!(!empate.visible());
    assert_eq!(empate.occluder(), Some((Surface::Pier, 4.)));
    let detras = Sample {
        dir: Vec3::NEG_Z,
        drone_t: Some(4.),
        pier_t: Some(6.),
    };
    assert_eq!(detras.nearest(), Some((Surface::Drone, 4.)));
    assert!(detras.visible());
    assert_eq!(detras.occluder(), None);

    let b = brief();
    let e_d = b.evaluate_with_layout(0, pillar_behind());
    let e_p = b.evaluate_with_layout(0, pillar_ahead());
    let v_d = b.view_with_layout(0, 0, pillar_behind());
    let v_p = b.view_with_layout(0, 0, pillar_ahead());
    let img_d = render::rgb(&v_d);
    let img_p = render::rgb(&v_p);
    let mut iguales = 0;
    let mut distintos = 0;
    for y in 0..H {
        for x in 0..W {
            if v_d.sample(x, y).drone_t.is_none() {
                continue;
            }
            let i = (y * W + x) * 3;
            if img_d[i..i + 3] == img_p[i..i + 3] {
                iguales += 1;
            } else {
                distintos += 1;
            }
        }
    }
    assert_eq!(e_d.samples[0].visible_px, e_d.samples[0].isolated_px);
    assert_eq!(iguales, e_p.samples[0].visible_px);
    assert_eq!(
        distintos,
        e_p.samples[0].isolated_px - e_p.samples[0].visible_px
    );
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn one_bad_frame_is_enough() {
    let b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    let barely = b.check(&patch(&b, 500)).unwrap();
    assert_eq!(barely.failed_frames, 1);
    assert_eq!(barely.first_failure, Some((72, "occluded")));
    let f72 = barely.samples[72];
    assert_eq!(f72.isolated_px, 9312);
    assert_eq!(f72.visible_px, 8268);
    assert_eq!(f72.diagnostic, Diagnostic::Partial);
    let o = f72.occlusion.expect("el pilar debe quedar identificado");
    assert_eq!(o.by, "pier");
    assert_eq!(o.px, f72.isolated_px - f72.visible_px);
    assert_eq!(barely.first_failure_occlusion.map(|o| o.by), Some("pier"));
    assert_eq!(barely.occluder, Some("pier"));
    let chosen = b.check(&patch(&b, 550)).unwrap();
    assert!(chosen.passed);
    assert!(chosen.reveal_min_pct > 96.0 && chosen.reveal_min_pct < 97.0);
    assert!(chosen.reveal_min_screen_pct > 4.0);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn el_cambio_minimo_elija_506_y_el_margen_de_un_fotograma_elija_550() {
    let b = port_margin();
    let v1 = Brief {
        preference: None,
        ..b.clone()
    };
    let plan_v1 = v1.plan();
    assert_eq!(plan_v1.status, "proposed");
    assert_eq!(proposed_end(&plan_v1), Some(506));
    let plan = b.plan();
    assert_eq!(plan.status, "proposed");
    assert_eq!(proposed_end(&plan), Some(550));
    let c506 = row(&plan, 506);
    let c550 = row(&plan, 550);
    assert_eq!(c506["passed"], true);
    assert_eq!(c506["margin_frames"], 0);
    assert_eq!(c550["passed"], true);
    assert!(c550["margin_frames"].as_u64().unwrap() >= 1);
    let e = b.evaluate(550);
    let mut peor = (f64::INFINITY, 0u16);
    for m in e.samples.iter().filter(|m| m.frame >= b.show_from) {
        let pct = m.pct().unwrap_or(0.);
        if pct < peor.0 {
            peor = (pct, m.frame);
        }
    }
    assert_eq!(c550["reveal_min_pct"].as_f64().unwrap(), peor.0);
    assert_eq!(
        c550["reveal_min_pct_frame"].as_u64().unwrap(),
        u64::from(peor.1)
    );
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn the_temporal_alternative_is_explained_but_does_not_enter_the_patch() {
    let b = port_margin();
    let plan = b.plan();
    let c500 = row(&plan, 500);
    assert_eq!(c500["passed"], false);
    assert_eq!(c500["first_failure"][0], 72);
    assert_eq!(c500["first_failure"][1], "occluded");
    assert_eq!(c500["viable_from"], 73);
    let patch = plan.patch.as_ref().expect("el plan propone cámara");
    let Patch::SetCameraEnd { base_revision, .. } = patch;
    assert_eq!(base_revision, &b.revision());
    assert_eq!(plan.base_revision, b.revision());
    assert_eq!(b.show_from, 72);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn shuffling_candidates_keeps_the_choice_and_without_solution_explains_the_failure() {
    let b = port_margin();
    let barajada = Brief {
        candidate_ends_cm: vec![550, 506, 500, 506, 550],
        ..b.clone()
    };
    assert_eq!(proposed_end(&barajada.plan()), Some(550));
    let duplicada = Brief {
        candidate_ends_cm: vec![500, 500, 506, 506, 550, 550],
        ..b.clone()
    };
    assert_eq!(proposed_end(&duplicada.plan()), Some(550));
    let v1 = Brief {
        preference: None,
        ..b.clone()
    };
    assert_eq!(proposed_end(&v1.plan()), Some(506));
    let minimo = Brief {
        preference: Some(Preference::MinimalTravel),
        ..b.clone()
    };
    assert_eq!(proposed_end(&minimo.plan()), Some(506));
    let agotada = Brief {
        preference: None,
        candidate_ends_cm: vec![200, 500],
        ..b.clone()
    };
    let plan = agotada.plan();
    assert_eq!(plan.status, "unsatisfied");
    assert!(plan.patch.is_none());
    let falla = serde_json::to_value(&plan.failure).unwrap();
    assert_eq!(falla["end_cm"], 500);
    assert_eq!(falla["frame"], 72);
    assert_eq!(falla["reason"], "occluded");
    assert_eq!(falla["viable_from"], 73);
}

fn observation(
    end_cm: u16,
    passed: bool,
    margin_frames: u16,
    failed_frames: u16,
    first_failure: Option<(u16, &'static str)>,
    viable_from: Option<u16>,
) -> CandidateObservation {
    CandidateObservation {
        end_cm,
        passed,
        failed_frames,
        first_failure,
        margin_frames,
        viable_from,
    }
}

#[test]
fn synthetic_selection_without_rendering_minimum_and_margin() {
    let observations = [
        observation(500, false, 0, 1, Some((72, "occluded")), Some(73)),
        observation(506, true, 0, 0, None, None),
        observation(550, true, 2, 0, None, None),
    ];
    let elegida = |preference: Option<Preference>| {
        let i = select_candidate(preference, 200, &observations).expect("hay válida");
        observations[i].end_cm
    };
    assert_eq!(elegida(None), 506);
    assert_eq!(elegida(Some(Preference::MinimalTravel)), 506);
    assert_eq!(elegida(Some(Preference::OneFrameMargin)), 550);
    assert_eq!(
        decide_plan(None, 200, &observations),
        PlanDecision::Proposed { end_cm: 506 }
    );
    assert_eq!(
        decide_plan(Some(Preference::OneFrameMargin), 200, &observations),
        PlanDecision::Proposed { end_cm: 550 }
    );
    let barajadas = [observations[2], observations[0], observations[1]];
    let i = select_candidate(Some(Preference::OneFrameMargin), 200, &barajadas).unwrap();
    assert_eq!(barajadas[i].end_cm, 550);
}

#[test]
fn synthetic_selection_keeps_the_original_and_breaks_ties() {
    let con_original = [
        observation(550, true, 3, 0, None, None),
        observation(500, true, 0, 0, None, None),
    ];
    assert_eq!(
        decide_plan(None, 500, &con_original),
        PlanDecision::AlreadyValid { end_cm: 500 }
    );
    assert_eq!(
        decide_plan(Some(Preference::MinimalTravel), 500, &con_original),
        PlanDecision::AlreadyValid { end_cm: 500 }
    );
    assert_eq!(
        decide_plan(Some(Preference::OneFrameMargin), 500, &con_original),
        PlanDecision::Proposed { end_cm: 550 }
    );
    let empate = [
        observation(550, true, 0, 0, None, None),
        observation(450, true, 0, 0, None, None),
    ];
    let i = select_candidate(None, 500, &empate).unwrap();
    assert_eq!(empate[i].end_cm, 450);
    let i = select_candidate(Some(Preference::OneFrameMargin), 500, &empate).unwrap();
    assert_eq!(empate[i].end_cm, 450);
}

#[test]
fn synthetic_selection_without_valid_ones_explains_the_best_failure() {
    let observations = [
        observation(200, false, 0, 10, Some((30, "occluded")), None),
        observation(400, false, 0, 1, Some((50, "occluded")), Some(88)),
        observation(500, false, 0, 1, Some((72, "occluded")), Some(73)),
    ];
    assert_eq!(select_candidate(None, 200, &observations), None);
    assert_eq!(
        decide_plan(None, 200, &observations),
        PlanDecision::Unsatisfied
    );
    let failure = best_failure_candidate(200, &observations).expect("hay explicación");
    // Empate a un fotograma fallido: gana quien aguanta hasta F72.
    assert_eq!(failure.end_cm, 500);
    assert_eq!(failure.frame, 72);
    assert_eq!(failure.reason, "occluded");
    assert_eq!(failure.viable_from, Some(73));
    assert_eq!(select_candidate(None, 200, &[]), None);
    assert_eq!(decide_plan(None, 200, &[]), PlanDecision::Unsatisfied);
    assert!(best_failure_candidate(200, &[]).is_none());
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn puerto_plan_summaries_explain_every_candidate() {
    // SAI-080: every discrete candidate in the plan output now
    // carries its SAI-077 verdict, displacement and selection
    // reason, without changing the proposal (550 under the
    // one-frame-margin preference of margen.json).
    let b = port_margin();
    let plan = b.plan();
    assert_eq!(proposed_end(&plan), Some(550));
    let c500 = row(&plan, 500);
    assert_eq!(c500["verdict"], "fail");
    assert_eq!(c500["selected"], false);
    assert_eq!(c500["selection_reason"], "failing");
    assert_eq!(c500["displacement_cm"], 300);
    let c506 = row(&plan, 506);
    assert_eq!(c506["verdict"], "pass");
    assert_eq!(c506["selected"], false);
    assert_eq!(c506["selection_reason"], "passing_not_preferred");
    let c550 = row(&plan, 550);
    assert_eq!(c550["verdict"], "pass");
    assert_eq!(c550["selected"], true);
    assert_eq!(c550["selection_reason"], "selected_one_frame_margin");
    assert_eq!(c550["displacement_cm"], 350);
    let rows = serde_json::to_value(&plan.candidates).unwrap();
    let selected: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["selected"] == true)
        .collect();
    assert_eq!(selected.len(), 1, "exactly one candidate is selected");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn puerto_refinement_keeps_the_discrete_proposal_and_explains_the_grid() {
    // SAI-080 AC1/AC2: refinement is optional and additive. The
    // discrete plan still proposes 550; the refinement reports
    // its own selection among the grid points it evaluated, with
    // 500 failing only at F72 and 550 passing.
    let b = port_margin();
    assert_eq!(proposed_end(&b.plan()), Some(550));
    let spec = RefinementSpec::new(500, 550, 25, 10);
    let report = b.refine(&spec).unwrap();
    assert_eq!(report.spec, spec);
    assert_eq!(report.evaluations, 3);
    assert_eq!(report.frames_charged, 360);
    assert_eq!(report.claim, crate::planner::REFINEMENT_CLAIM);
    let ends: Vec<u16> = report.candidates.iter().map(|c| c.end_cm).collect();
    assert_eq!(ends, vec![500, 525, 550]);
    let c500 = &report.candidates[0];
    assert_eq!(c500.verdict, Verdict::Fail);
    assert_eq!(c500.first_failure, Some((72, "occluded")));
    assert_eq!(c500.failed_frames, 1);
    let reveal = c500.reveal_min_pct.expect("judged reveal minimum");
    assert!((88.7..88.9).contains(&reveal), "F72 reveal {reveal}");
    let c550 = &report.candidates[2];
    assert!(c550.passed && c550.verdict == Verdict::Pass);
    let passing: Vec<u16> = report
        .candidates
        .iter()
        .filter(|c| c.selectable)
        .map(|c| c.end_cm)
        .collect();
    assert_eq!(
        report.minimal_passing_among_evaluated,
        passing.first().copied()
    );
    let chosen = report.selected_end_cm.expect("a passing grid point");
    assert!(passing.contains(&chosen), "selection among evaluated only");
    let robust = report.robustness.expect("robustness summary");
    assert_eq!(robust.selected_end_cm, chosen);
    assert_eq!(robust.passing_among_evaluated, passing);
    let explained = report
        .candidates
        .iter()
        .find(|c| c.end_cm == chosen)
        .unwrap();
    assert!(explained.selected);
    assert_eq!(robust.margin_frames, explained.margin_frames);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn refinement_reuses_the_cache_and_changed_geometry_misses() {
    // SAI-080 AC3: the refinement charges through the shared
    // context and reuses SAI-042/047 geometric measures. A second
    // identical run serves every frame from cache with identical
    // explanations; a shifted grid (changed camera ends, hence
    // changed geometry keys) misses and recomputes.
    let b = port_margin();
    let dir = cache_scratch("sai080-refine");
    let cache = MeasureCache::open(&dir);
    let spec = RefinementSpec::new(500, 600, 50, 10);
    let cold = b
        .refine_with_ctx(&spec, Some(&cache), &OperationContext::unlimited())
        .unwrap();
    // Every frame is accounted for; early frames coincide across
    // ends (same starting eye), so a cold run already reuses some
    // of its own just-published measures.
    assert_eq!(cold.cache_computed_frames + cold.cache_reused_frames, 360);
    assert!(cold.cache_computed_frames > 0);
    assert_eq!(cold.cache_rejected_entries, 0);
    let warm = b
        .refine_with_ctx(&spec, Some(&cache), &OperationContext::unlimited())
        .unwrap();
    assert_eq!(warm.cache_reused_frames, 360);
    assert_eq!(warm.cache_computed_frames, 0);
    assert_eq!(warm.candidates, cold.candidates);
    assert_eq!(warm.selected_end_cm, cold.selected_end_cm);
    let shifted = RefinementSpec::new(501, 601, 50, 10);
    let moved = b
        .refine_with_ctx(&shifted, Some(&cache), &OperationContext::unlimited())
        .unwrap();
    assert_eq!(moved.cache_computed_frames + moved.cache_reused_frames, 360);
    assert!(
        moved.cache_computed_frames > 0,
        "changed ends miss and recompute"
    );
    assert!(moved.cache_reused_frames < 360);
    drop_scratch(&dir);
}

#[test]
fn visual_change_keeps_the_geometry_key_and_changed_layout_misses() {
    // SAI-080 cache seam (SAI-047): appearance rotates only the
    // render fingerprint; the geometry key of the same view is
    // untouched, while a changed opaque layout is new geometry.
    let b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    let view = b.view(72, 500);
    let geometry = b.geometry_fingerprint(&view, Layout::puerto());
    let calm = b.render_fingerprint(
        &view,
        Layout::puerto(),
        "neutral",
        1,
        0.0,
        0.0,
        [0.0; 3],
        false,
    );
    let foggy = b.render_fingerprint(
        &view,
        Layout::puerto(),
        "neutral",
        1,
        0.0,
        0.5,
        [0.0; 3],
        false,
    );
    assert_ne!(
        calm, foggy,
        "the visual grade rotates the render fingerprint"
    );
    assert_eq!(geometry, b.geometry_fingerprint(&view, Layout::puerto()));
    let key = key_for_view(&view, Layout::puerto(), MEASURER_SEMANTIC_VERSION);
    let same_view = b.view(72, 500);
    assert_eq!(
        key,
        key_for_view(&same_view, Layout::puerto(), MEASURER_SEMANTIC_VERSION)
    );
    let altered = Layout {
        pier_lo: vec3(-0.45, -0.1, -4.0),
        ..Layout::puerto()
    };
    assert_ne!(key, key_for_view(&view, altered, MEASURER_SEMANTIC_VERSION));
}

#[test]
fn refinement_refuses_tiny_budgets_and_off_lane_bounds_on_a_real_brief() {
    let b = brief();
    // Three frame-measures cannot cover one 4-frame candidate.
    let spec = RefinementSpec::new(500, 550, 50, 10);
    let err = b
        .refine_with_ctx(&spec, None, &OperationContext::new(3))
        .unwrap_err();
    assert_eq!(err.code(), OPERATION_BUDGET_EXCEEDED, "{err}");
    // Bounds outside the declared lane refuse before measuring.
    let off_lane = RefinementSpec::new(500, 901, 50, 25);
    let err = b.refine(&off_lane).unwrap_err();
    assert_eq!(err.code(), "invalid_refinement_bounds", "{err}");
}

fn cache_scratch(tag: &str) -> std::path::PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = base.join(format!("sai019-cache-{tag}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn drop_scratch(dir: &std::path::Path) {
    let _ = std::fs::remove_dir_all(dir);
}

fn entry_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| {
            let p = e.ok()?.path();
            (p.extension().is_some_and(|x| x == "bin")).then_some(p)
        })
        .collect();
    v.sort();
    v
}

fn key_from_file_name(path: &std::path::Path) -> [u8; 32] {
    let stem = path.file_stem().unwrap().to_str().unwrap();
    assert_eq!(stem.len(), 64);
    let mut key = [0u8; 32];
    for (i, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&stem[2 * i..2 * i + 2], 16).unwrap();
    }
    key
}

fn assert_same_verdict(a: &Evaluation, b: &Evaluation) {
    assert_eq!(a.passed, b.passed);
    assert_eq!(a.failed_frames, b.failed_frames);
    assert_eq!(a.first_failure, b.first_failure);
    let occ = |e: &Evaluation| e.first_failure_occlusion.map(|o| (o.by, o.depth_cm, o.px));
    assert_eq!(occ(a), occ(b));
    assert_eq!(a.occluder, b.occluder);
    assert_eq!(a.occluder_px, b.occluder_px);
    for (x, y) in [
        (a.hidden_max_pct, b.hidden_max_pct),
        (a.reveal_min_pct, b.reveal_min_pct),
        (a.reveal_min_screen_pct, b.reveal_min_screen_pct),
    ] {
        assert!((x - y).abs() < 1e-9, "{x} frente a {y}");
    }
    assert_eq!(a.samples.len(), b.samples.len());
    for (x, y) in a.samples.iter().zip(&b.samples) {
        assert_eq!(
            (
                x.frame,
                x.isolated_px,
                x.visible_px,
                x.clipped,
                x.diagnostic
            ),
            (
                y.frame,
                y.isolated_px,
                y.visible_px,
                y.clipped,
                y.diagnostic
            )
        );
        assert_eq!(
            x.occlusion.map(|o| (o.by, o.depth_cm, o.px)),
            y.occlusion.map(|o| (o.by, o.depth_cm, o.px))
        );
    }
}

#[test]
fn ac1_otra_regla_reusa_las_medidas_y_rechaza_el_parche_anterior() {
    let dir = cache_scratch("ac1");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    let first = b.evaluate_cached(500, &cache);
    assert_eq!(first.cache.computed_frames, 4);
    assert_eq!(first.cache.reused_frames, 0);
    assert_eq!(first.cache.rejected_entries, 0);

    let mut stricter = b.clone();
    stricter.min_visible_pct = 99;
    assert_ne!(b.rule_fingerprint(), stricter.rule_fingerprint());
    assert_ne!(b.revision(), stricter.revision());

    let warm = stricter.evaluate_cached(500, &cache);
    assert_eq!(warm.cache.computed_frames, 0);
    assert_eq!(warm.cache.reused_frames, 4);
    assert_eq!(warm.cache.rejected_entries, 0);
    let cold = stricter.evaluate(500);
    assert_eq!(cold.cache.computed_frames, 4);
    assert_eq!(cold.cache.reused_frames, 0);
    assert_same_verdict(&warm, &cold);

    let old_patch = patch(&b, 500);
    assert_eq!(stricter.check(&old_patch).unwrap_err(), "stale_revision");
    assert_eq!(
        stricter.check_cached(&old_patch, &cache).unwrap_err(),
        "stale_revision"
    );
    let own = stricter
        .check_cached(&patch(&stricter, 500), &cache)
        .unwrap();
    assert_eq!(own.cache.computed_frames, 0);
    assert_same_verdict(&own, &cold);
    drop_scratch(&dir);
}

#[test]
fn ac2_mover_la_camara_recalcula_solo_lo_afectado() {
    let dir = cache_scratch("ac2-camara");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    b.evaluate_cached(500, &cache);
    let moved = b.evaluate_cached(600, &cache);
    assert_eq!(moved.cache.reused_frames, 1);
    assert_eq!(moved.cache.computed_frames, 3);
    assert_eq!(moved.cache.rejected_entries, 0);
    assert_same_verdict(&moved, &b.evaluate(600));
    drop_scratch(&dir);
}

#[test]
fn ac2_cambiar_la_geometria_opaca_recalcula_todo() {
    let dir = cache_scratch("ac2-geometria");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    let behind = b.evaluate_with_layout_cached(0, pillar_behind(), &cache);
    assert_eq!(behind.cache.computed_frames, 4);
    let ahead = b.evaluate_with_layout_cached(0, pillar_ahead(), &cache);
    assert_eq!(ahead.cache.computed_frames, 4);
    assert_eq!(ahead.cache.reused_frames, 0);
    assert_eq!(ahead.cache.rejected_entries, 0);
    assert_same_verdict(&ahead, &b.evaluate_with_layout(0, pillar_ahead()));
    assert_ne!(behind.samples[0].visible_px, ahead.samples[0].visible_px);
    drop_scratch(&dir);
}

#[test]
fn ac2_la_resolucion_y_la_version_del_evaluador_entran_en_la_clave() {
    let eye = vec3(0., 2., 8.);
    let drone = vec3(0., 2.34, -2.);
    let layout = Layout::puerto();
    let base = measure_key(
        MEASURE_EVALUATOR_VERSION,
        W as u32,
        H as u32,
        eye,
        drone,
        layout,
    );
    assert_eq!(
        base,
        measure_key(
            MEASURE_EVALUATOR_VERSION,
            W as u32,
            H as u32,
            eye,
            drone,
            layout
        )
    );
    assert_ne!(
        base,
        measure_key(
            MEASURE_EVALUATOR_VERSION,
            W as u32 + 1,
            H as u32,
            eye,
            drone,
            layout
        )
    );
    assert_ne!(
        base,
        measure_key(
            MEASURE_EVALUATOR_VERSION,
            W as u32,
            H as u32 + 1,
            eye,
            drone,
            layout
        )
    );
    assert_ne!(
        base,
        measure_key(
            MEASURE_EVALUATOR_VERSION + 1,
            W as u32,
            H as u32,
            eye,
            drone,
            layout
        )
    );
    assert_ne!(
        base,
        measure_key(
            MEASURE_EVALUATOR_VERSION,
            W as u32,
            H as u32,
            eye + vec3(0.01, 0., 0.),
            drone,
            layout
        )
    );
    let thicker = Layout {
        radius: layout.radius + 0.01,
        ..layout
    };
    assert_ne!(
        base,
        measure_key(
            MEASURE_EVALUATOR_VERSION,
            W as u32,
            H as u32,
            eye,
            drone,
            thicker
        )
    );
}

#[test]
fn ac2_otra_version_del_evaluador_no_reutiliza_nada() {
    let dir = cache_scratch("ac2-version");
    let b = brief();
    let v1 = MeasureCache::open(&dir);
    b.evaluate_cached(500, &v1);
    let v2 = MeasureCache::with_evaluator_version(&dir, MEASURE_EVALUATOR_VERSION + 1);
    let next = b.evaluate_cached(500, &v2);
    assert_eq!(next.cache.reused_frames, 0);
    assert_eq!(next.cache.computed_frames, 4);
    assert_eq!(next.cache.rejected_entries, 0);
    assert_same_verdict(&next, &b.evaluate(500));
    drop_scratch(&dir);
}

#[test]
fn ac2_la_luz_decorativa_no_invalida_las_medidas() {
    let dir = cache_scratch("ac2-luz");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    let first = b.evaluate_cached(500, &cache);
    assert_eq!(first.cache.computed_frames, 4);
    let view = b.view(3, 500);
    let neutral = render::rgb(&view);
    let night = render::Appearance::night(42, 12.5, 0.35);
    night.validate().unwrap();
    let night_img = render::rgb_with(&view, &night);
    assert_ne!(neutral, night_img);
    let again = b.evaluate_cached(500, &cache);
    assert_eq!(again.cache.computed_frames, 0);
    assert_eq!(again.cache.reused_frames, 4);
    assert_eq!(again.cache.rejected_entries, 0);
    assert_same_verdict(&again, &first);
    drop_scratch(&dir);
}

#[test]
fn ac3_una_entrada_truncada_no_cuenta_como_acierto() {
    let dir = cache_scratch("ac3-truncada");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    b.evaluate_cached(500, &cache);
    let files = entry_files(&dir);
    assert_eq!(files.len(), 4);
    let bytes = std::fs::read(&files[0]).unwrap();
    assert!(bytes.len() > 32);
    std::fs::write(&files[0], &bytes[..bytes.len() / 2]).unwrap();

    let after = b.evaluate_cached(500, &cache);
    assert_eq!(after.cache.rejected_entries, 1);
    assert_eq!(after.cache.computed_frames, 1);
    assert_eq!(after.cache.reused_frames, 3);
    assert_same_verdict(&after, &b.evaluate(500));

    let healed = b.evaluate_cached(500, &cache);
    assert_eq!(healed.cache.computed_frames, 0);
    assert_eq!(healed.cache.reused_frames, 4);
    assert_eq!(healed.cache.rejected_entries, 0);
    drop_scratch(&dir);
}

#[test]
fn ac3_una_version_desconocida_no_cuenta_como_acierto() {
    let dir = cache_scratch("ac3-version");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    b.evaluate_cached(500, &cache);
    let files = entry_files(&dir);
    assert_eq!(files.len(), 4);
    let key = key_from_file_name(&files[0]);
    let bytes = std::fs::read(&files[0]).unwrap();
    let stored = decode_entry(&bytes, &key, MEASURE_EVALUATOR_VERSION)
        .expect("la entrada recién publicada decodifica");
    let forged = encode_entry(&key, MEASURE_EVALUATOR_VERSION, 99, &stored);
    std::fs::write(&files[0], forged).unwrap();

    let after = b.evaluate_cached(500, &cache);
    assert_eq!(after.cache.rejected_entries, 1);
    assert_eq!(after.cache.computed_frames, 1);
    assert_eq!(after.cache.reused_frames, 3);
    assert_same_verdict(&after, &b.evaluate(500));
    drop_scratch(&dir);
}

#[test]
fn ac3_una_publicacion_interrumpida_no_cuenta_como_acierto() {
    let b = brief();
    let harvest_dir = cache_scratch("ac3-cosecha");
    let harvest = MeasureCache::open(&harvest_dir);
    b.evaluate_cached(500, &harvest);
    let harvested = std::fs::read(&entry_files(&harvest_dir)[0]).unwrap();
    drop_scratch(&harvest_dir);

    let dir = cache_scratch("ac3-interrumpida");
    let orphan = dir.join("0000.tmp-99999-0");
    std::fs::write(&orphan, &harvested[..harvested.len() / 2]).unwrap();
    assert!(entry_files(&dir).is_empty());

    let cache = MeasureCache::open(&dir);
    let first = b.evaluate_cached(500, &cache);
    assert_eq!(first.cache.computed_frames, 4);
    assert_eq!(first.cache.reused_frames, 0);
    assert_eq!(first.cache.rejected_entries, 0);
    assert_same_verdict(&first, &b.evaluate(500));
    assert_eq!(entry_files(&dir).len(), 4);
    let second = b.evaluate_cached(500, &cache);
    assert_eq!(second.cache.computed_frames, 0);
    assert_eq!(second.cache.reused_frames, 4);
    assert_same_verdict(&second, &first);
    drop_scratch(&dir);
}

#[test]
fn the_plan_with_cache_sums_counters_and_without_cache_does_not_expose_them() {
    let b = brief();
    let dir = cache_scratch("plan-acumulado");
    let cache = MeasureCache::open(&dir);
    let cold = b.plan_cached(&cache);
    let totals = cold.cache.expect("con caché el plan declara totales");
    assert_eq!(totals.computed_frames + totals.reused_frames, 12);
    assert!(totals.computed_frames > 0, "la primera pasada mide en frío");
    assert_eq!(totals.rejected_entries, 0);
    let warm = b.plan_cached(&cache);
    let totals = warm.cache.expect("con caché el plan declara totales");
    assert_eq!(totals.computed_frames, 0);
    assert_eq!(totals.reused_frames, 12);
    assert_eq!(totals.rejected_entries, 0);
    assert_eq!(cold.status, warm.status);
    assert_eq!(
        serde_json::to_value(&cold.candidates).unwrap(),
        serde_json::to_value(&warm.candidates).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&cold.patch).unwrap(),
        serde_json::to_value(&warm.patch).unwrap()
    );
    let plain = b.plan();
    assert!(plain.cache.is_none());
    assert!(
        serde_json::to_value(&plain).unwrap().get("cache").is_none(),
        "sin caché la salida del plan es la habitual"
    );
    assert!(serde_json::to_value(&cold).unwrap().get("cache").is_some());
    drop_scratch(&dir);
}

fn hex_of(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// SAI-047: the document revision is the Blake3 of the declared brief
/// alone (domain + document version + canonical JSON). Recomputing
/// that recipe here is the oracle: if source bytes ever re-enter the
/// recipe, this equality breaks. Reformatting the input (key order,
/// whitespace, omitting the defaulted preference) parses to the same
/// brief and keeps the revision; a content change rotates the
/// revision but not the geometry fingerprint.
#[test]
fn document_revision_hashes_only_the_document_content() {
    let b = brief();
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:brief-document:v1");
    h.update(&DOCUMENT_REVISION_VERSION.to_le_bytes());
    h.update(&serde_json::to_vec(&b).unwrap());
    assert_eq!(h.finalize().to_hex().to_string(), b.revision());

    let shuffled: Brief = serde_json::from_str(
        r#"{
            "min_screen_pct": 3, "show_from": 3, "min_visible_pct": 90,
            "max_visible_before_pct": 0, "keep_hidden_until": 1,
            "candidate_ends_cm": [600, 500], "camera_end_cm": 0,
            "frames": 4, "fps": 24, "shot": "prueba", "version": 1
        }"#,
    )
    .unwrap();
    assert_eq!(shuffled.revision(), b.revision());

    let mut stricter = b.clone();
    stricter.min_visible_pct = 99;
    assert_ne!(b.revision(), stricter.revision());
    let view = b.view(3, 500);
    assert_eq!(
        b.geometry_fingerprint(&view, Layout::puerto()),
        stricter.geometry_fingerprint(&view, Layout::puerto())
    );
}

/// SAI-047: the geometry fingerprint is the measure-cache key over
/// semantic inputs only (measurer version, raster, eye, subject,
/// layout). The inline recipe is the oracle pinning out source bytes;
/// camera motion rotates it, thresholds and appearance never enter.
#[test]
fn geometry_fingerprint_hashes_only_semantic_geometry() {
    let b = brief();
    let layout = Layout::puerto();
    let view = b.view(3, 500);
    let mut h = blake3::Hasher::new();
    h.update(b"saiakera:geometry:v1");
    h.update(&MEASURER_SEMANTIC_VERSION.to_le_bytes());
    h.update(&(W as u32).to_le_bytes());
    h.update(&(H as u32).to_le_bytes());
    for v in [view.eye, view.drone, layout.pier_lo, layout.pier_hi] {
        for c in [v.x, v.y, v.z] {
            h.update(&c.to_bits().to_le_bytes());
        }
    }
    h.update(&layout.radius.to_bits().to_le_bytes());
    let expected = h.finalize().to_hex().to_string();
    assert_eq!(b.geometry_fingerprint(&view, layout), expected);
    assert_eq!(
        hex_of(&key_for_view(&view, layout, MEASURER_SEMANTIC_VERSION)),
        expected
    );
    assert_ne!(
        b.geometry_fingerprint(&b.view(3, 600), layout),
        expected,
        "moving the camera changes the geometry of frame 3"
    );
}

/// SAI-047 AC2: a semantic evaluator bump (simulated through the
/// explicit version seam) rotates the evaluation fingerprint, and a
/// threshold change rotates it through the constraints; neither
/// rotates the geometry fingerprint. Measurer bumps invalidating the
/// cache itself are covered by `ac2_otra_version_del_evaluador_*`.
#[test]
fn evaluator_version_bump_rotates_evaluation_fingerprint_only() {
    let b = brief();
    let e = b.evaluate(500);
    let at = |version: u32| {
        evaluation_fingerprint_for(
            &e.samples,
            u32::from(b.keep_hidden_until),
            b.max_visible_before_pct,
            u32::from(b.show_from),
            b.min_visible_pct,
            b.min_screen_pct,
            b.preference,
            version,
        )
    };
    assert_eq!(
        b.evaluation_fingerprint(&e.samples),
        at(EVALUATOR_SEMANTIC_VERSION)
    );
    assert_ne!(
        at(EVALUATOR_SEMANTIC_VERSION),
        at(EVALUATOR_SEMANTIC_VERSION + 1)
    );
    let mut stricter = b.clone();
    stricter.min_visible_pct = 99;
    assert_ne!(
        b.evaluation_fingerprint(&e.samples),
        stricter.evaluation_fingerprint(&e.samples)
    );
}

/// SAI-047 AC1/AC2 (visual side): an appearance change rotates the
/// render fingerprint (and a renderer bump through its seam) while
/// the geometry fingerprint of the same frame stays put. The cached
/// measures surviving a regrade are covered by
/// `ac2_la_luz_decorativa_no_invalida_las_medidas`.
#[test]
fn visual_change_rotates_render_fingerprint_not_geometry() {
    let b = brief();
    let view = b.view(3, 500);
    let layout = Layout::puerto();
    let neutral = render::Appearance::no_effects();
    let night = render::Appearance::night(42, 12.5, 0.35);
    let render_of = |ap: &render::Appearance| {
        b.render_fingerprint(
            &view,
            layout,
            ap.view.name(),
            ap.seed,
            ap.instant,
            ap.fog,
            ap.amber,
            ap.simple_water,
        )
    };
    let geometry_before = b.geometry_fingerprint(&view, layout);
    assert_ne!(render_of(&neutral), render_of(&night));
    assert_eq!(b.geometry_fingerprint(&view, layout), geometry_before);
    let key = key_for_view(&view, layout, MEASURER_SEMANTIC_VERSION);
    assert_eq!(
        render_of(&neutral),
        render_fingerprint_for(
            &key,
            neutral.view.name(),
            neutral.seed,
            neutral.instant,
            neutral.fog,
            neutral.amber,
            neutral.simple_water,
            RENDERER_SEMANTIC_VERSION,
        )
    );
    assert_ne!(
        render_of(&neutral),
        render_fingerprint_for(
            &key,
            neutral.view.name(),
            neutral.seed,
            neutral.instant,
            neutral.fog,
            neutral.amber,
            neutral.simple_water,
            RENDERER_SEMANTIC_VERSION + 1,
        )
    );
}

/// SAI-047 AC2 (refactor side): every semantic fingerprint is a pure
/// function of semantic inputs, so an equivalent refactor — simulated
/// here through the seams (reparsed/reformatted document, rebuilt
/// inputs, recomputation) — preserves all of them. A compile-time
/// source edit cannot be replayed inside one binary; the oracle
/// tests above pin each recipe to semantic inputs only, which is
/// what makes a source-only edit unable to rotate them. Build
/// provenance is the separate traceability record: it carries the
/// version constants and a source hash, and enters no fingerprint.
#[test]
fn semantic_fingerprints_preserve_across_equivalent_refactor_seams() {
    let b = brief();
    let reparsed: Brief = serde_json::from_str(&serde_json::to_string_pretty(&b).unwrap()).unwrap();
    let view = b.view(3, 500);
    let layout = Layout::puerto();
    let e = b.evaluate(500);
    assert_eq!(reparsed.revision(), b.revision());
    assert_eq!(
        reparsed.geometry_fingerprint(&view, layout),
        b.geometry_fingerprint(&view, layout)
    );
    assert_eq!(
        reparsed.evaluation_fingerprint(&e.samples),
        b.evaluation_fingerprint(&e.samples)
    );
    let ap = render::Appearance::no_effects();
    let render_of = |brief: &Brief| {
        brief.render_fingerprint(
            &view,
            layout,
            ap.view.name(),
            ap.seed,
            ap.instant,
            ap.fog,
            ap.amber,
            ap.simple_water,
        )
    };
    assert_eq!(render_of(&reparsed), render_of(&b));

    let provenance = build_provenance();
    assert_eq!(
        provenance.document_revision_version,
        DOCUMENT_REVISION_VERSION
    );
    assert_eq!(
        provenance.measurer_semantic_version,
        MEASURER_SEMANTIC_VERSION
    );
    assert_eq!(
        provenance.evaluator_semantic_version,
        EVALUATOR_SEMANTIC_VERSION
    );
    assert_eq!(
        provenance.renderer_semantic_version,
        RENDERER_SEMANTIC_VERSION
    );
    assert_eq!(provenance.source_fingerprint.len(), 64);
    assert_eq!(build_provenance(), provenance);
}

/// SAI-047 AC3 (migration): a patch minted under the pre-decoupling
/// revision (which mixed `scene.rs`/`planner.rs` bytes into the
/// Puerto hash) is stale under the document revision and rejected
/// with the same `stale_revision` code, before measuring anything.
#[test]
fn pre_decoupling_puerto_revision_is_stale() {
    let b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    let old = Patch::SetCameraEnd {
        shot: b.shot.clone(),
        base_revision: "ace02257565aade8c0218c1bbc2c654cdf59a1bb938292ad8fb5e549fead7e33"
            .to_string(),
        end_cm: 500,
    };
    assert_ne!(old_base(&old), b.revision());
    assert_eq!(b.check(&old).unwrap_err(), "stale_revision");
}

fn old_base(p: &Patch) -> &str {
    let Patch::SetCameraEnd { base_revision, .. } = p;
    base_revision
}

/// SAI-047 AC4: on the real Puerto brief, cold-cache, warm-cache and
/// uncached plans produce identical candidates, status and patch;
/// only the cache counters differ. The F72 counts of the 500 cm
/// candidate (9312 isolated, 8268 visible) are unchanged.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "measures the full Puerto plan; runs in release"
)]
fn puerto_cold_warm_and_uncached_plan_results_are_identical() {
    let b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    let dir = cache_scratch("sai047-puerto");
    let cache = MeasureCache::open(&dir);

    let cold = b.plan_cached(&cache);
    let totals = cold.cache.expect("cold plan declares cache totals");
    assert_eq!(
        u32::from(totals.computed_frames) + u32::from(totals.reused_frames),
        1440
    );
    assert_eq!(
        (
            totals.reused_frames,
            totals.computed_frames,
            totals.rejected_entries
        ),
        (11, 1429, 0)
    );
    assert_eq!(MEASURE_EVALUATOR_VERSION, MEASURER_SEMANTIC_VERSION);

    let warm = b.plan_cached(&cache);
    let totals = warm.cache.expect("warm plan declares cache totals");
    assert_eq!(
        (
            totals.reused_frames,
            totals.computed_frames,
            totals.rejected_entries
        ),
        (1440, 0, 0)
    );

    let plain = b.plan();
    assert!(plain.cache.is_none());
    let candidates = |plan: &crate::planner::Plan| serde_json::to_value(&plan.candidates).unwrap();
    assert_eq!(candidates(&cold), candidates(&warm));
    assert_eq!(candidates(&warm), candidates(&plain));
    assert_eq!(cold.status, warm.status);
    assert_eq!(cold.status, plain.status);
    assert_eq!(
        serde_json::to_value(&cold.patch).unwrap(),
        serde_json::to_value(&plain.patch).unwrap()
    );
    assert_eq!(cold.base_revision, b.revision());

    let warm500 = b.evaluate_cached(500, &cache);
    let cold500 = b.evaluate(500);
    assert_same_verdict(&warm500, &cold500);
    assert_eq!(warm500.samples[72].isolated_px, 9312);
    assert_eq!(warm500.samples[72].visible_px, 8268);
    drop_scratch(&dir);
}

/// SAI-048: a token cancelled mid-sweep aborts the evaluation at a
/// frame boundary with the stable code and returns no evaluation,
/// so nothing is certified from the partial sweep. The canceller
/// thread waits until the shared budget shows the sweep underway
/// (at least 5 of 240 frames charged; every frame is a full
/// 576×324 measure, so the remaining frames cannot finish before
/// the cancel lands).
#[test]
fn cancellation_mid_sweep_aborts_without_certifying() {
    let mut b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    b.frames = 240;
    let ctx = OperationContext::new(10_000);
    let token = ctx.token().clone();
    let cancelling = ctx.clone();
    let handle = std::thread::spawn(move || {
        while cancelling.used() < 5 {
            std::hint::spin_loop();
        }
        token.cancel();
    });
    let result = b.evaluate_with_ctx(b.camera_end_cm, &ctx);
    handle.join().unwrap();
    let err = result.expect_err("a cancelled sweep certifies nothing");
    assert_eq!(err.code, OPERATION_CANCELLED, "{err}");
    assert!(
        ctx.used() < 240,
        "aborted before completing the sweep: used={}",
        ctx.used()
    );
    assert!(ctx.used() >= 5, "never got underway: used={}", ctx.used());
}

/// SAI-048: one shared budget across a multi-part operation. The
/// first full sweep fits exactly; the second part of the same
/// operation is rejected with the budget code and charges nothing,
/// even though it would fit a fresh budget on its own (SAI-039's
/// per-brief 5760 is a different, unchanged mechanism).
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "measures a full 240-frame sweep; runs in release"
)]
fn shared_budget_rejects_second_part_of_one_operation() {
    let mut b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    b.frames = 240;
    let ctx = OperationContext::new(240);
    let first = b
        .evaluate_with_ctx(b.camera_end_cm, &ctx)
        .expect("the first part fits exactly");
    assert_eq!(first.samples.len(), 240);
    assert_eq!(ctx.used(), 240);
    let err = b
        .evaluate_with_ctx(b.camera_end_cm, &ctx)
        .expect_err("the second part exceeds the shared budget");
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");
    assert_eq!(ctx.used(), 240, "a rejected part charges nothing");
    // The plain entry point is unaffected: unlimited delegation.
    assert_eq!(b.evaluate(b.camera_end_cm).samples.len(), 240);
}
