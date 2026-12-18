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

/// La escena del intercambio: 500, 506 y 550 cm con base 200 y plazo F72.
fn puerto_margen() -> Brief {
    serde_json::from_str(include_str!("../examples/margen.json")).unwrap()
}

/// Final de cámara del parche propuesto por un plan.
fn end_proposto(plan: &crate::planner::Plan) -> Option<u16> {
    plan.patch
        .as_ref()
        .map(|Patch::SetCameraEnd { end_cm, .. }| *end_cm)
}

/// Fila del informe de candidatas del plan.
fn fila(plan: &crate::planner::Plan, end_cm: u16) -> serde_json::Value {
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

/// Escenario local reproducible con el orden de profundidad invertido: el
/// mismo pilar alineado detrás de la esfera, que queda entera a la vista.
fn pilar_detras() -> Layout {
    Layout {
        pier_lo: vec3(-0.45, -0.1, -5.0),
        pier_hi: vec3(0.45, 6.4, -3.9),
        drone: vec3(0., 2.34, -2.),
        radius: 1.21,
    }
}

/// El mismo pilar delante de la esfera.
fn pilar_delante() -> Layout {
    Layout {
        pier_lo: vec3(-0.45, -0.1, 2.5),
        pier_hi: vec3(0.45, 6.4, 3.6),
        ..pilar_detras()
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
    // Las dos alternativas cumplen. La primera de la lista exigiría más recorrido.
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
fn la_medicion_identifica_el_obstculo_cuando_el_pilar_cambia_de_lado() {
    let b = brief();
    let detras = b.evaluate_with_layout(0, pilar_detras());
    let delante = b.evaluate_with_layout(0, pilar_delante());
    // Con el pilar detrás se ve la esfera entera y no hay obstáculo.
    for m in &detras.samples {
        assert_eq!(m.visible_px, m.isolated_px);
        assert_eq!(m.diagnostic, Diagnostic::Clear);
        assert!(m.occlusion.is_none());
    }
    // Con el pilar delante sobran menos píxeles y el informe señala al pilar.
    let m = delante.samples[0];
    assert!(m.visible_px < m.isolated_px);
    assert_eq!(m.diagnostic, Diagnostic::Partial);
    let o = m
        .occlusion
        .expect("el informe debe identificar el obstáculo");
    assert_eq!(o.by, "pier");
    assert_eq!(o.px, m.isolated_px - m.visible_px);
    assert!(o.depth_cm > 0);
    // El informe en JSON nombra el obstáculo y su profundidad.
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
fn sin_sujeto_tapado_y_recortado_dan_diagnsticos_distintos() {
    let b = brief();
    // Un rayo sin sujeto: la esfera queda fuera del encuadre.
    let fuera = b.evaluate_with_layout(
        0,
        Layout {
            drone: vec3(9., 2.34, -2.),
            ..Layout::puerto()
        },
    );
    // Un sujeto completamente tapado: el pilar de Puerto cubre la esfera.
    let tapado = b.evaluate_with_layout(0, Layout::puerto());
    // Un recorte en el borde: la esfera toca el marco.
    let borde = b.evaluate_with_layout(
        0,
        Layout {
            drone: vec3(5.6, 2.34, -2.),
            ..Layout::puerto()
        },
    );
    assert_eq!(fuera.samples[0].diagnostic, Diagnostic::NoSubject);
    assert_eq!(fuera.samples[0].isolated_px, 0);
    assert_eq!(fuera.samples[0].visible_px, 0);
    assert_eq!(tapado.samples[0].diagnostic, Diagnostic::Covered);
    assert!(tapado.samples[0].isolated_px > 0);
    assert_eq!(tapado.samples[0].visible_px, 0);
    assert_eq!(tapado.samples[0].occlusion.expect("obstáculo").by, "pier");
    assert_eq!(borde.samples[0].diagnostic, Diagnostic::Clipped);
    assert!(borde.samples[0].clipped);
    assert!(borde.samples[0].visible_px > 0);
    // Nunca hay más píxeles visibles que proyectados.
    for e in [&fuera, &tapado, &borde] {
        for m in &e.samples {
            assert!(m.visible_px <= m.isolated_px);
        }
    }
}

#[test]
fn el_color_y_la_medida_vienen_del_mismo_objeto_ms_cercano() {
    // Empate explícito: el pilar gana y por tanto tapa al sujeto.
    let empate = Sample {
        dir: Vec3::NEG_Z,
        drone_t: Some(4.),
        pier_t: Some(4.),
    };
    assert_eq!(empate.nearest(), Some((Surface::Pier, 4.)));
    assert!(!empate.visible());
    assert_eq!(empate.occluder(), Some((Surface::Pier, 4.)));
    // Con el pilar detrás manda la sonda.
    let detras = Sample {
        dir: Vec3::NEG_Z,
        drone_t: Some(4.),
        pier_t: Some(6.),
    };
    assert_eq!(detras.nearest(), Some((Surface::Drone, 4.)));
    assert!(detras.visible());
    assert_eq!(detras.occluder(), None);

    // El color cambia exactamente en los píxeles que la medida da por tapados.
    let b = brief();
    let e_d = b.evaluate_with_layout(0, pilar_detras());
    let e_p = b.evaluate_with_layout(0, pilar_delante());
    let v_d = b.view_with_layout(0, 0, pilar_detras());
    let v_p = b.view_with_layout(0, 0, pilar_delante());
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
    // La sonda se ve entera con el pilar detrás y solo en parte con el pilar delante.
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
    // Puerto conserva sus recuentos en F72 y el informe señala al pilar.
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

/// SAI-003 AC1: el cambio mínimo elige 506 y el margen de un fotograma elige
/// 550. El informe dice el peor valor de la revelación y su instante.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn el_cambio_minimo_elija_506_y_el_margen_de_un_fotograma_elija_550() {
    let b = puerto_margen();
    // Sin preferencia declarada se conserva el desempate v1.
    let v1 = Brief {
        preference: None,
        ..b.clone()
    };
    let plan_v1 = v1.plan();
    assert_eq!(plan_v1.status, "proposed");
    assert_eq!(end_proposto(&plan_v1), Some(506));
    // Con margen de un fotograma solo entra 550: 506 no aguanta F71.
    let plan = b.plan();
    assert_eq!(plan.status, "proposed");
    assert_eq!(end_proposto(&plan), Some(550));
    // El informe dice cuánto margen conserva cada candidata.
    let c506 = fila(&plan, 506);
    let c550 = fila(&plan, 550);
    assert_eq!(c506["passed"], true);
    assert_eq!(c506["margin_frames"], 0);
    assert_eq!(c550["passed"], true);
    assert!(c550["margin_frames"].as_u64().unwrap() >= 1);
    // El peor valor de la revelación con su instante, medido en la evaluación.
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

/// SAI-003 AC2: 500 cm explica que F72 falla y que F73 sería viable. La
/// alternativa temporal no entra en el parche de cámara ni cambia la escena.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn la_alternativa_temporal_se_explica_pero_no_entra_en_el_parche() {
    let b = puerto_margen();
    let plan = b.plan();
    let c500 = fila(&plan, 500);
    assert_eq!(c500["passed"], false);
    assert_eq!(c500["first_failure"][0], 72);
    assert_eq!(c500["first_failure"][1], "occluded");
    // F73 sería viable: el plazo podría empezar un fotograma más tarde.
    assert_eq!(c500["viable_from"], 73);
    // El parche solo mueve la cámara y se apoya en la revisión intacta.
    let patch = plan.patch.as_ref().expect("el plan propone cámara");
    let Patch::SetCameraEnd { base_revision, .. } = patch;
    assert_eq!(base_revision, &b.revision());
    assert_eq!(plan.base_revision, b.revision());
    // La escena original conserva su plazo: la alternativa no la modifica.
    assert_eq!(b.show_from, 72);
}

/// SAI-003 AC3: barajar o duplicar candidatas conserva la elección, un
/// conjunto sin soluciones explica el mejor fallo con parche nulo, y sin
/// preferencia se conserva el desempate v1.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn barajar_candidatas_conserva_la_eleccion_y_sin_solucion_explica_el_fallo() {
    let b = puerto_margen();
    let barajada = Brief {
        candidate_ends_cm: vec![550, 506, 500, 506, 550],
        ..b.clone()
    };
    assert_eq!(end_proposto(&barajada.plan()), Some(550));
    let duplicada = Brief {
        candidate_ends_cm: vec![500, 500, 506, 506, 550, 550],
        ..b.clone()
    };
    assert_eq!(end_proposto(&duplicada.plan()), Some(550));
    // Sin preferencia declarada se conserva el desempate v1.
    let v1 = Brief {
        preference: None,
        ..b.clone()
    };
    assert_eq!(end_proposto(&v1.plan()), Some(506));
    let minimo = Brief {
        preference: Some(Preference::MinimalTravel),
        ..b.clone()
    };
    assert_eq!(end_proposto(&minimo.plan()), Some(506));
    // Sin soluciones: la mejor explicación de fallo y parche nulo.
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

/// Observación sintética de candidata (SAI-037): sin vista, sin barrido
/// de píxeles y sin render. Una candidata que cumple no tiene fallos ni
/// primer fallo; una que no cumple lleva los que se le indiquen.
fn observacion(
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

/// SAI-037 AC1: la selección por política opera sobre observaciones
/// sintéticas, sin medir ningún fotograma. Replica el escenario de
/// `margen.json` (500 falla en F72, 506 cumple sin margen, 550 cumple
/// con margen; base 200) a partir de valores escritos a mano.
#[test]
fn seleccion_sintetica_sin_renderizar_minimo_y_margen() {
    let observaciones = [
        observacion(500, false, 0, 1, Some((72, "occluded")), Some(73)),
        observacion(506, true, 0, 0, None, None),
        observacion(550, true, 2, 0, None, None),
    ];
    let elegida = |preference: Option<Preference>| {
        let i = select_candidate(preference, 200, &observaciones).expect("hay válida");
        observaciones[i].end_cm
    };
    // Desempate v1 y recorrido mínimo eligen la válida más cercana.
    assert_eq!(elegida(None), 506);
    assert_eq!(elegida(Some(Preference::MinimalTravel)), 506);
    // Margen de un fotograma solo admite a 550.
    assert_eq!(elegida(Some(Preference::OneFrameMargin)), 550);
    assert_eq!(
        decide_plan(None, 200, &observaciones),
        PlanDecision::Proposed { end_cm: 506 }
    );
    assert_eq!(
        decide_plan(Some(Preference::OneFrameMargin), 200, &observaciones),
        PlanDecision::Proposed { end_cm: 550 }
    );
    // Barajar el orden no cambia la elección.
    let barajadas = [observaciones[2], observaciones[0], observaciones[1]];
    let i = select_candidate(Some(Preference::OneFrameMargin), 200, &barajadas).unwrap();
    assert_eq!(barajadas[i].end_cm, 550);
}

/// SAI-037 AC1: conservar el original cuando es la elegida, desempatar
/// por el menor final y volver al recorrido mínimo si ninguna válida
/// conserva el margen. Todo sobre observaciones sintéticas.
#[test]
fn seleccion_sintetica_conserva_el_original_y_desempata() {
    let con_original = [
        observacion(550, true, 3, 0, None, None),
        observacion(500, true, 0, 0, None, None),
    ];
    // El original cumple y está a distancia cero: se conserva.
    assert_eq!(
        decide_plan(None, 500, &con_original),
        PlanDecision::AlreadyValid { end_cm: 500 }
    );
    assert_eq!(
        decide_plan(Some(Preference::MinimalTravel), 500, &con_original),
        PlanDecision::AlreadyValid { end_cm: 500 }
    );
    // Con margen exigido solo entra la de 550, aunque el original cumpla.
    assert_eq!(
        decide_plan(Some(Preference::OneFrameMargin), 500, &con_original),
        PlanDecision::Proposed { end_cm: 550 }
    );
    // Empate a distancia: gana el menor final.
    let empate = [
        observacion(550, true, 0, 0, None, None),
        observacion(450, true, 0, 0, None, None),
    ];
    let i = select_candidate(None, 500, &empate).unwrap();
    assert_eq!(empate[i].end_cm, 450);
    // Sin margen en ninguna válida, la política de margen retrocede al
    // desempate v1 (la más cercana).
    let i = select_candidate(Some(Preference::OneFrameMargin), 500, &empate).unwrap();
    assert_eq!(empate[i].end_cm, 450);
}

/// SAI-037 AC1: sin válidas, la decisión sintética declara insatisfecho
/// y explica el mejor fallo con los mismos criterios que el plan real.
#[test]
fn seleccion_sintetica_sin_validas_explica_el_mejor_fallo() {
    let observaciones = [
        observacion(200, false, 0, 10, Some((30, "occluded")), None),
        observacion(400, false, 0, 1, Some((50, "occluded")), Some(88)),
        observacion(500, false, 0, 1, Some((72, "occluded")), Some(73)),
    ];
    assert_eq!(select_candidate(None, 200, &observaciones), None);
    assert_eq!(
        decide_plan(None, 200, &observaciones),
        PlanDecision::Unsatisfied
    );
    let fallo = best_failure_candidate(200, &observaciones).expect("hay explicación");
    // Empate a un fotograma fallido: gana quien aguanta hasta F72.
    assert_eq!(fallo.end_cm, 500);
    assert_eq!(fallo.frame, 72);
    assert_eq!(fallo.reason, "occluded");
    assert_eq!(fallo.viable_from, Some(73));
    // Sin observaciones no hay elección ni explicación.
    assert_eq!(select_candidate(None, 200, &[]), None);
    assert_eq!(decide_plan(None, 200, &[]), PlanDecision::Unsatisfied);
    assert!(best_failure_candidate(200, &[]).is_none());
}

/// Directorio de caché aislado por prueba, bajo el directorio de
/// compilación si Cargo lo declara y si no en el temporal del sistema.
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

/// Entradas publicadas en una caché, en orden estable.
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

/// Clave de observación guardada en el nombre de una entrada.
fn key_from_file_name(path: &std::path::Path) -> [u8; 32] {
    let stem = path.file_stem().unwrap().to_str().unwrap();
    assert_eq!(stem.len(), 64);
    let mut key = [0u8; 32];
    for (i, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&stem[2 * i..2 * i + 2], 16).unwrap();
    }
    key
}

/// Dos evaluaciones coinciden en veredicto si coinciden en qué pasa, qué
/// falla primero, los extremos de la revelación y cada medida.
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

/// SAI-019 AC1: con el mismo mundo y otra regla de visibilidad, la segunda
/// evaluación da el veredicto del cálculo en frío sin recalcular ninguna
/// muestra geométrica, y el parche de la revisión anterior queda
/// rechazado como obsoleto.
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
    // El veredicto reutilizado es el del cálculo en frío con la regla nueva.
    let cold = stricter.evaluate(500);
    assert_eq!(cold.cache.computed_frames, 4);
    assert_eq!(cold.cache.reused_frames, 0);
    assert_same_verdict(&warm, &cold);

    // El parche emitido con la regla anterior es obsoleto, con y sin caché.
    let old_patch = patch(&b, 500);
    assert_eq!(stricter.check(&old_patch).unwrap_err(), "stale_revision");
    assert_eq!(
        stricter.check_cached(&old_patch, &cache).unwrap_err(),
        "stale_revision"
    );
    // El parche de la regla vigente sí se comprueba, reutilizando medidas.
    let own = stricter
        .check_cached(&patch(&stricter, 500), &cache)
        .unwrap();
    assert_eq!(own.cache.computed_frames, 0);
    assert_same_verdict(&own, &cold);
    drop_scratch(&dir);
}

/// SAI-019 AC2: mover la cámara recalcula los fotogramas afectados y
/// conserva el primero, donde el ojo no se ha movido todavía.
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

/// SAI-019 AC2: cambiar la geometría opaca —el pilar pasa de detrás a
/// delante de la sonda— recalcula todas las medidas del plano.
#[test]
fn ac2_cambiar_la_geometria_opaca_recalcula_todo() {
    let dir = cache_scratch("ac2-geometria");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    let behind = b.evaluate_with_layout_cached(0, pilar_detras(), &cache);
    assert_eq!(behind.cache.computed_frames, 4);
    let ahead = b.evaluate_with_layout_cached(0, pilar_delante(), &cache);
    assert_eq!(ahead.cache.computed_frames, 4);
    assert_eq!(ahead.cache.reused_frames, 0);
    assert_eq!(ahead.cache.rejected_entries, 0);
    assert_same_verdict(&ahead, &b.evaluate_with_layout(0, pilar_delante()));
    // La medida cambia de verdad: delante se pierde parte de la sonda.
    assert_ne!(behind.samples[0].visible_px, ahead.samples[0].visible_px);
    drop_scratch(&dir);
}

/// SAI-019 AC2 (clave): la resolución y la versión del evaluador entran en
/// la clave de observación; sin cambios, la clave se repite.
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

/// SAI-019 AC2: una caché abierta con otra versión del evaluador no
/// reutiliza ninguna medida guardada por la versión vigente: la versión
/// entra en la clave, así que las entradas anteriores ni se encuentran.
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

/// SAI-019 AC2: la luz decorativa cambia la imagen y no invalida ninguna
/// medida geométrica.
#[test]
fn ac2_la_luz_decorativa_no_invalida_las_medidas() {
    let dir = cache_scratch("ac2-luz");
    let cache = MeasureCache::open(&dir);
    let b = brief();
    let first = b.evaluate_cached(500, &cache);
    assert_eq!(first.cache.computed_frames, 4);
    // La imagen cambia de verdad entre la vista neutra y la noche azul.
    let view = b.view(3, 500);
    let neutral = render::rgb(&view);
    let night = render::Apariencia::noche(42, 12.5, 0.35);
    night.validar().unwrap();
    let night_img = render::rgb_con(&view, &night);
    assert_ne!(neutral, night_img);
    // Las medidas se reutilizan enteras.
    let again = b.evaluate_cached(500, &cache);
    assert_eq!(again.cache.computed_frames, 0);
    assert_eq!(again.cache.reused_frames, 4);
    assert_eq!(again.cache.rejected_entries, 0);
    assert_same_verdict(&again, &first);
    drop_scratch(&dir);
}

/// SAI-019 AC3: una entrada cortada a la mitad no cuenta como acierto: su
/// fotograma se recalcula, las demás se reutilizan y el veredicto es el
/// del cálculo en frío. La entrada rehecha vuelve a ser reutilizable.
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

/// SAI-019 AC3: una entrada con versión de formato desconocida (y suma
/// válida para esa versión) tampoco cuenta como acierto.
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

/// SAI-019 AC3: una publicación interrumpida a mitad de escritura deja un
/// temporal huérfano que no cuenta como acierto. La evaluación mide en
/// frío, publica las entradas completas y la siguiente reutiliza.
#[test]
fn ac3_una_publicacion_interrumpida_no_cuenta_como_acierto() {
    let b = brief();
    // Se cosecha una entrada válida para simular el corte real.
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
    // Las entradas quedaron publicadas completas tras el renombrado.
    assert_eq!(entry_files(&dir).len(), 4);
    let second = b.evaluate_cached(500, &cache);
    assert_eq!(second.cache.computed_frames, 0);
    assert_eq!(second.cache.reused_frames, 4);
    assert_same_verdict(&second, &first);
    drop_scratch(&dir);
}

/// El plan con caché declara la suma de contadores de todas sus
/// candidatas; sin caché el informe no gana ningún campo. La elección
/// (estado, candidatas y parche) es la misma en ambos caminos: la
/// caché solo cambia quién mide, no el juicio.
#[test]
fn el_plan_con_cache_suma_contadores_y_sin_cache_no_los_expone() {
    let b = brief();
    let dir = cache_scratch("plan-acumulado");
    let cache = MeasureCache::open(&dir);
    let cold = b.plan_cached(&cache);
    let totals = cold.cache.expect("con caché el plan declara totales");
    // Tres candidatas (0, 500 y 600 cm) por cuatro fotogramas. En frío
    // alguna geometría puede repetirse entre candidatas, así que solo
    // se exige el total y que algo se midiera de verdad.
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

/// La superficie CLI separa `--cache`/`--cache=DIR` de los posicionales
/// sin tocar su orden; sin la opción no hay caché y un directorio vacío
/// o una opción repetida son error, nunca una caché silenciosa.
#[test]
fn la_cli_separa_la_opcion_de_cache_de_los_posicionales() {
    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }
    let (cache, pos) = crate::split_cache(&args(&["examples/puerto.json"])).unwrap();
    assert!(cache.is_none());
    assert_eq!(pos, args(&["examples/puerto.json"]));
    let (cache, pos) = crate::split_cache(&args(&["examples/puerto.json", "--cache"])).unwrap();
    assert_eq!(
        cache,
        Some(std::path::PathBuf::from(".saiakera-cache")),
        "--cache sin valor usa el directorio por defecto"
    );
    assert_eq!(pos, args(&["examples/puerto.json"]));
    let (cache, pos) = crate::split_cache(&args(&["--cache=/tmp/x", "a.json", "p.json"])).unwrap();
    assert_eq!(cache, Some(std::path::PathBuf::from("/tmp/x")));
    assert_eq!(pos, args(&["a.json", "p.json"]));
    assert!(
        crate::split_cache(&args(&["a.json", "--cache", "--cache=/tmp/x"])).is_err(),
        "repetir la opción es un error"
    );
    assert!(
        crate::split_cache(&args(&["a.json", "--cache="])).is_err(),
        "--cache= sin directorio es un error"
    );
}
