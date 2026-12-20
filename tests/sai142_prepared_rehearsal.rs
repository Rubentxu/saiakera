//! SAI-142 regression: the prepared rehearsal sweep matches
//! stateless per-frame sampling exactly across the four original
//! SAI-124 scenarios — static, legacy, walk and freeze — including
//! every drawn pixel and visibility measurement, the freeze
//! plateau and the visible cut. Invalid clips keep the documented
//! resolver fallback identically on both paths, and cancellation
//! or budget exhaustion still fail with their stable codes.
//! No wall-clock assertions: timing evidence lives in
//! `examples/sai142_measure.rs`, not in ordinary unit tests.

use saiakera::modules::rehearsal::Rehearsal;
use saiakera::modules::{
    Assembly, PreparedScene, Resolved, ResolvedCamera, camera_at, draw_with, resolve_at,
    resolve_at_with_context,
};
use saiakera::motion::clip::INVALID_CLIP;
use saiakera::operation::{
    CancellationToken, OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext,
};
use saiakera::render::Appearance;

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn walk_scene() -> Assembly {
    serde_json::from_slice(&fixture("tests/fixtures/sai107/walk-scene.json")).unwrap()
}

fn assert_same_resolved(actual: &[Resolved], expected: &[Resolved], frame: u32) {
    assert_eq!(actual.len(), expected.len(), "frame {frame}");
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!(a.id, e.id, "frame {frame}");
        assert_eq!(a.local, e.local, "local frame {frame} {}", e.id);
        assert_eq!(a.world, e.world, "world frame {frame} {}", e.id);
        assert_eq!(
            a.world_linear, e.world_linear,
            "linear frame {frame} {}",
            e.id
        );
        assert_eq!(a.parent, e.parent, "parent frame {frame} {}", e.id);
        assert_eq!(a.actor, e.actor, "actor frame {frame} {}", e.id);
        assert_eq!(a.part, e.part, "part frame {frame} {}", e.id);
    }
}

fn prepared_matches(scene: &Assembly, frames: &[u32]) {
    scene.validate().unwrap();
    let prepared = PreparedScene::new(scene);
    for &frame in frames {
        assert_same_resolved(
            &prepared.resolve_at(frame),
            &resolve_at(scene, frame),
            frame,
        );
    }
}

/// SAI-124 scenarios, SAI-142 verification: static (rig rest pose,
/// no clip, no trajectory), legacy (trajectory keys only), walk
/// (articulated clip) and freeze (hold time mapping + cut).
#[test]
fn sai142_prepared_matches_stateless_on_all_four_scenarios() {
    let mut static_scene = walk_scene();
    static_scene.clip = None;
    prepared_matches(&static_scene, &[0, 7, 18, 36, 100]);

    let legacy: Assembly =
        serde_json::from_slice(&fixture("examples/paso-trayectorias.json")).unwrap();
    prepared_matches(&legacy, &[0, 288, 576, 720, 816, 959]);

    let walk = walk_scene();
    prepared_matches(&walk, &[0, 9, 18, 27, 36, 100]);

    let doc: Rehearsal =
        serde_json::from_slice(&fixture("examples/one-actor/walk-two-shot-rehearsal.json"))
            .unwrap();
    doc.validate().unwrap();
    let prepared = PreparedScene::new(&doc.scene);
    let mut freeze_worlds = Vec::new();
    for montage in 0..doc.film.frames() {
        let p = doc.film.locate(montage).unwrap();
        if (42..54).contains(&montage) {
            freeze_worlds.push(p.world_frame);
        }
        assert_same_resolved(
            &prepared.resolve_at(p.world_frame),
            &resolve_at(&doc.scene, p.world_frame),
            montage,
        );
    }
    // The freeze plateau holds world frame 42 for montage 42..54.
    assert_eq!(freeze_worlds.len(), 12);
    assert!(freeze_worlds.iter().all(|&w| w == 42));
}

/// Visibility verdicts (and pixels) match per drawn frame,
/// including the freeze plateau and both sides of the cut.
#[test]
fn sai142_visibility_and_pixels_match_including_freeze_and_cut() {
    let walk = walk_scene();
    let prepared = PreparedScene::new(&walk);
    let camera = ResolvedCamera::new(&walk.camera).unwrap();
    for frame in [0u32, 9, 18, 27, 36] {
        let (e_img, e_m, _) = draw_with(
            &resolve_at(&walk, frame),
            &camera,
            &walk.road,
            &walk.subject,
            &Appearance::no_effects(),
            false,
        );
        let (a_img, a_m, _) = draw_with(
            &prepared.resolve_at(frame),
            &camera,
            &walk.road,
            &walk.subject,
            &Appearance::no_effects(),
            false,
        );
        assert_eq!(a_img, e_img, "walk pixels frame {frame}");
        assert_eq!(a_m.isolated_px, e_m.isolated_px, "frame {frame}");
        assert_eq!(a_m.visible_px, e_m.visible_px, "frame {frame}");
        assert_eq!(a_m.occluded_px, e_m.occluded_px, "frame {frame}");
        assert_eq!(a_m.clipped, e_m.clipped, "frame {frame}");
        assert_eq!(a_m.occluded_by, e_m.occluded_by, "frame {frame}");
        assert_eq!(a_m.depth_cm, e_m.depth_cm, "frame {frame}");
        assert_eq!(a_m.passed, e_m.passed, "frame {frame}");
        assert!(e_m.isolated_px > 1000, "frame {frame}: walker seen");
    }

    let doc: Rehearsal =
        serde_json::from_slice(&fixture("examples/one-actor/walk-two-shot-rehearsal.json"))
            .unwrap();
    let prepared = PreparedScene::new(&doc.scene);
    for montage in [35u32, 36, 42, 48, 54] {
        let p = doc.film.locate(montage).unwrap();
        let len = p.shot.end - p.shot.start;
        let u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        let shot_cam = doc
            .cameras
            .iter()
            .find(|c| c.id == p.shot.id)
            .expect("one camera per shot");
        let draw = |resolved: &[Resolved]| {
            let camera = camera_at(&shot_cam.camera, resolved, u).unwrap();
            draw_with(
                resolved,
                &camera,
                &doc.scene.road,
                &doc.scene.subject,
                &Appearance::no_effects(),
                false,
            )
        };
        let (e_img, e_m, _) = draw(&resolve_at(&doc.scene, p.world_frame));
        let (a_img, a_m, _) = draw(&prepared.resolve_at(p.world_frame));
        assert_eq!(a_img, e_img, "freeze/cut pixels montage {montage}");
        assert_eq!(a_m.visible_px, e_m.visible_px, "montage {montage}");
        assert_eq!(a_m.isolated_px, e_m.isolated_px, "montage {montage}");
        assert_eq!(a_m.passed, e_m.passed, "montage {montage}");
        assert_eq!(a_m.occluded_by, e_m.occluded_by, "montage {montage}");
    }
}

/// An invalid clip is rejected by validation with its stable
/// code, and the unvalidated resolver fallback (legacy locals)
/// stays identical through the prepared path.
#[test]
fn sai142_invalid_clip_rejected_and_fallback_identical() {
    let mut invalid = walk_scene();
    invalid.clip.as_mut().unwrap().clip.duration = f32::NAN;
    let err = invalid.validate().unwrap_err();
    assert_eq!(err.code, INVALID_CLIP);
    let prepared = PreparedScene::new(&invalid);
    for frame in [0u32, 18, 36] {
        assert_same_resolved(
            &prepared.resolve_at(frame),
            &resolve_at(&invalid, frame),
            frame,
        );
    }
}

/// Cancellation and budget exhaustion keep their stable codes on
/// the range sampler and on context-bound scene resolution.
#[test]
fn sai142_cancellation_and_budget_codes_preserved() {
    let walk = walk_scene();
    let clip = &walk.clip.as_ref().unwrap().clip;

    let token = CancellationToken::new();
    token.cancel();
    let ctx = OperationContext::with_token(token, u64::MAX);
    let err = clip
        .sample_range_with_context(0.0, 1.0, 0.1, &ctx)
        .unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);

    let token = CancellationToken::new();
    token.cancel();
    let ctx = OperationContext::with_token(token, u64::MAX);
    let err = resolve_at_with_context(&walk, 18, &ctx).unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);

    let err = clip
        .sample_range_with_context(0.0, 1.0, 0.1, &OperationContext::new(0))
        .unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
}
