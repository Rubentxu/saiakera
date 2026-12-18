use crate::planner::{Brief, Measurement, Patch};
use crate::scene::{H, W};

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
    }
}

fn patch(b: &Brief, end_cm: u16) -> Patch {
    Patch::SetCameraEnd {
        shot: b.shot.clone(),
        base_revision: b.revision(),
        end_cm,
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
#[cfg_attr(
    debug_assertions,
    ignore = "recorre todas las muestras del ejemplo en modo release"
)]
fn one_bad_frame_is_enough() {
    let b: Brief = serde_json::from_str(include_str!("../examples/puerto.json")).unwrap();
    let barely = b.check(&patch(&b, 500)).unwrap();
    assert_eq!(barely.failed_frames, 1);
    assert_eq!(barely.first_failure, Some((72, "occluded")));
    let chosen = b.check(&patch(&b, 550)).unwrap();
    assert!(chosen.passed);
    assert!(chosen.reveal_min_pct > 96.0 && chosen.reveal_min_pct < 97.0);
    assert!(chosen.reveal_min_screen_pct > 4.0);
}
