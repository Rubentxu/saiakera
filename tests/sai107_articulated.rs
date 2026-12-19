//! SAI-107 public surface exercised from outside the crate:
//! the articulated fixture (standard walk clip over a rigged
//! multi-part walker) resolved through the one canonical
//! fold — continuous multi-frame body animation, actor-union
//! visibility measurement (SAI-108), ground contact through
//! the SAI-087 contact queries, cinematic composition
//! pass-through, and the legacy position-only regression.

use glam::Vec3;
use saiakera::cinematic_composition::{Catalog, Composition, compose};
use saiakera::modules::rehearsal::Rehearsal;
use saiakera::modules::{Assembly, ResolvedCamera, draw_with, resolve, resolve_at};
use saiakera::motion::contact::{Collider, ground_query};
use saiakera::render::Appearance;
use saiakera::scene::Meter;
use std::collections::BTreeMap;

fn walk_scene() -> Assembly {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sai107/walk-scene.json"
    ))
    .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn world(resolved: &[saiakera::modules::Resolved], id: &str) -> Vec3 {
    resolved
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("{id} resolved"))
        .world
}

/// AC1: one authored clip drives continuous body animation
/// through the distributed resolution contract — quantified
/// over a full loop: bone hosts travelling, segment lengths
/// preserved, the attachment rigid, in any sampling order.
#[test]
fn walk_clip_drives_continuous_body_animation() {
    let scene = walk_scene();
    scene.validate().unwrap();
    let rig = scene.rig.clone().expect("rig declared");
    assert_eq!(rig.bones.len(), 12);
    assert_eq!(scene.subject, "walker");

    let base = resolve_at(&scene, 0);
    let mut moving: Vec<String> = Vec::new();
    let mut max_travel = 0.0_f32;
    for bone in &rig.bones {
        let host = &bone.instance;
        let start = world(&base, host);
        let mut travelled = 0.0_f32;
        for frame in (0..=36_u32).step_by(3) {
            let posed = world(&resolve_at(&scene, frame), host);
            travelled = travelled.max((posed - start).length());
        }
        max_travel = max_travel.max(travelled);
        if travelled > 1e-3 {
            moving.push(host.clone());
        }
    }
    assert!(
        moving.len() >= 8,
        "at least eight bone hosts travel over the loop: {moving:?}"
    );
    assert!(max_travel > 0.3, "deepest travel is {max_travel} m");

    // Segment lengths survive posing (SAI-085 guarantee read
    // through the scene resolver, pivots at bone origins).
    for frame in [0, 9, 18, 27, 36] {
        let resolved = resolve_at(&scene, frame);
        let by_id: BTreeMap<&str, Vec3> =
            resolved.iter().map(|r| (r.id.as_str(), r.world)).collect();
        for bone in &rig.bones {
            let Some(parent) = &bone.parent else { continue };
            let parent_bone = rig.bones.iter().find(|b| b.id == *parent).unwrap();
            let rest = rig.segment_length(bone.id.as_str()).unwrap();
            let posed =
                (by_id[bone.instance.as_str()] - by_id[parent_bone.instance.as_str()]).length();
            assert!(
                (posed - rest).abs() < 1e-4,
                "frame {frame} bone {} rest {rest} posed {posed}",
                bone.id
            );
        }
    }

    // Random access repeats sequential sampling exactly.
    let direct = world(&resolve_at(&scene, 18), "i-fore-l");
    let _ = world(&resolve_at(&scene, 36), "i-fore-l");
    let _ = world(&resolve_at(&scene, 3), "i-fore-l");
    assert_eq!(direct, world(&resolve_at(&scene, 18), "i-fore-l"));
}

/// AC1 visibility: the declared subject is the actor, so
/// every frame measures the whole multi-part walker as one
/// union (SAI-108) — never one part against its own parts.
#[test]
fn walker_measures_as_one_actor_union_every_frame() {
    let scene = walk_scene();
    scene.validate().unwrap();
    let camera = ResolvedCamera::new(&scene.camera).unwrap();
    for frame in [0, 9, 18, 27, 36] {
        let resolved = resolve_at(&scene, frame);
        let (_image, measure, _legibility) = draw_with(
            &resolved,
            &camera,
            &scene.road,
            &scene.subject,
            &Appearance::no_effects(),
            false,
        );
        assert_eq!(measure.subject, "walker");
        assert!(measure.isolated_px > 1000, "frame {frame} union is seen");
        assert!(measure.passed, "frame {frame} passes whole and uncropped");
        assert_eq!(measure.occluded_px, 0, "frame {frame} occluded px");
        assert!(
            measure.occluded_by.is_none(),
            "frame {frame}: no part of the walker occludes it"
        );
    }
}

/// AC1 contact: capsule proxies over both shins (knee to
/// ankle origins of the resolved poses) never penetrate the
/// ground plane through the loop and do come down to it —
/// measured with the SAI-087 ground query, not eyeballed.
#[test]
fn walk_shins_meet_the_ground_without_penetrating() {
    let scene = walk_scene();
    let mut lowest = f32::INFINITY;
    for frame in (0..=36_u32).step_by(3) {
        let resolved = resolve_at(&scene, frame);
        for (shin, foot) in [("i-shin-l", "i-foot-l"), ("i-shin-r", "i-foot-r")] {
            let collider = Collider::capsule(
                format!("{shin}-probe"),
                "walker",
                Some(shin.to_string()),
                world(&resolved, shin),
                world(&resolved, foot),
                Meter(0.06),
            )
            .unwrap();
            let report = ground_query(&collider, Meter(0.0)).unwrap();
            assert!(
                !report.penetrating,
                "frame {frame} {shin} penetrates: clearance {}",
                report.clearance.0
            );
            lowest = lowest.min(report.clearance.0);
        }
    }
    assert!(
        lowest < 0.25,
        "the gait brings a shin capsule near the ground: lowest clearance {lowest}"
    );
}

/// AC2 composition flow: cinematic compose carries the
/// articulated scene through untouched (its rehearsal base
/// is the compiled document's scene) and the compiled
/// document still resolves the same continuous animation.
#[test]
fn cinematic_composition_preserves_the_articulated_scene() {
    let mut rehearsal: serde_json::Value = serde_json::from_slice(
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/sai107/walk-rehearsal.json"
        ))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    // Compose does its surgery on the raw document under
    // the English `scene` key (typed reading accepts the
    // `escena` alias, the composer requires the canonical
    // path): rename before composing, as a composed project
    // document would carry it.
    let scene_value = rehearsal
        .as_object_mut()
        .unwrap()
        .remove("escena")
        .expect("fixture carries escena");
    rehearsal["scene"] = scene_value;
    let catalog: Catalog = serde_json::from_value(serde_json::json!({
        "version": 1,
        "characters": {
            "mate": {"size": [0.3, 0.5, 0.2], "description": "background mate"}
        }
    }))
    .unwrap();
    let composition: Composition = serde_json::from_value(serde_json::json!({
        "rehearsal": rehearsal,
        "actors": [
            {"id": "extra-mate", "character": "mate", "position": [1.8, 0.25, 0.6]}
        ]
    }))
    .unwrap();
    let compiled = compose(&catalog, &composition).unwrap();
    let typed: Rehearsal = serde_json::from_value(compiled).unwrap();
    typed.validate().unwrap();
    assert!(
        typed
            .scene
            .instances
            .iter()
            .any(|inst| inst.id == "extra-mate"),
        "the placement composed into the articulated scene"
    );
    let early = world(&resolve_at(&typed.scene, 0), "i-shin-l");
    let half = world(&resolve_at(&typed.scene, 18), "i-shin-l");
    assert!(
        early.z > 0.1 && half.z < -0.1,
        "compiled scene still animates: {early:?} -> {half:?}"
    );
    // Static resolve stays the rest pose on the same path:
    // same instance set, shin back at its rest world.
    let scene = walk_scene();
    let rest = resolve(&scene);
    assert_eq!(rest.len(), resolve_at(&scene, 7).len());
    let shin_rest = world(&rest, "i-shin-l");
    assert!(
        (shin_rest - Vec3::new(-0.11, 0.55, 0.0)).length() < 1e-4,
        "rest shin world is the declared rest, got {shin_rest:?}"
    );
}

/// AC2 legacy regression spot-check: a position-only
/// trajectory scene (no articulation fields) resolves
/// exactly as before — the SAI-012 convergence instant.
#[test]
fn legacy_trajectory_scene_resolves_unchanged() {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/paso-trayectorias.json"
    ))
    .unwrap();
    let scene: Assembly = serde_json::from_slice(&bytes).unwrap();
    assert!(scene.rig.is_none() && scene.clip.is_none() && scene.motion_track.is_none());
    scene.validate().unwrap();
    let at_convergence = world(&resolve_at(&scene, 576), "M1");
    assert!(
        at_convergence.z.abs() < 1e-3,
        "M1 reaches z=0 at F576 as before, got {at_convergence:?}"
    );
    let text = serde_json::to_string(&scene).unwrap();
    for key in ["\"rig\"", "\"motion_track\""] {
        assert!(!text.contains(key), "legacy serialization gained {key}");
    }
}
