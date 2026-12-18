use crate::planner::measure_cache::{
    MEASURE_EVALUATOR_VERSION, decode_entry, encode_entry, measure_key,
};
use crate::planner::{
    Brief, CandidateObservation, Diagnostic, Evaluation, MeasureCache, Measurement, Patch,
    PlanDecision, Preference, best_failure_candidate, decide_plan, select_candidate,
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
