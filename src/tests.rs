use crate::planner::{Brief, Diagnostic, Measurement, Patch, Preference};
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
