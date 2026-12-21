//! SAI-145 regression: resolved rehearsal samples without
//! rasterization match the existing rehearsal path exactly
//! across the whole 60-frame actor journey — the cut at 36, the
//! declared freeze (world 42 over montage 42..54) and seeking
//! 54, 41, 54 out of order. The manual reference below replicates
//! the encoder's per-frame computation (`locate` + stateless
//! `resolve_at` + `camera_at` + appearance instant) from the
//! pre-SAI-145 surfaces, so agreement is exact (bit-identical
//! fields), stronger than any published tolerance.

use glam::Vec3;
use saiakera::film::{
    ExactWorldPosition, FRAME_BUDGET_EXCEEDED, FRAME_OUT_OF_RANGE, FrameInterval, FrameRate,
    Interpolation, MontageFrame, TimeFraction,
};
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal, ResolvedSample};
use saiakera::modules::{
    Assembly, Camera, CameraMode, Form, Instance, LocalTransform, Road, camera_at, draw_with,
    pose_digest, resolve_at, resolve_target,
};
use saiakera::motion::clip::INVALID_CLIP;
use saiakera::motion::rig::{JointId, JointValue};
use saiakera::operation::{
    CancellationToken, OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext,
};
use saiakera::render::Appearance;
use saiakera::scene::Meter;

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn walk_doc() -> Rehearsal {
    let doc: Rehearsal =
        serde_json::from_slice(&fixture("examples/one-actor/walk-two-shot-rehearsal.json"))
            .unwrap();
    doc.validate().unwrap();
    doc
}

/// The pre-existing rehearsal computation for one montage frame,
/// through the surfaces that existed before SAI-145.
fn manual(doc: &Rehearsal, montage: u32, base: &Appearance) -> ResolvedSample {
    let p = doc.film.locate(montage).unwrap();
    let len = p.shot.end - p.shot.start;
    let u = if len <= 1 {
        0.0
    } else {
        p.local_frame as f32 / (len - 1) as f32
    };
    let resolved = resolve_at(&doc.scene, p.world_frame);
    let shot_cam = doc
        .cameras
        .iter()
        .find(|c| c.id == p.shot.id.as_str())
        .expect("one camera per shot")
        .camera
        .clone();
    let camera = camera_at(&shot_cam, &resolved, u).unwrap();
    let target = resolve_target(&shot_cam, &resolved).unwrap();
    let mut appearance = *base;
    appearance.instant = base.instant + p.world_frame as f32 / doc.film.fps as f32;
    ResolvedSample {
        shot: p.shot.id.clone(),
        montage_frame: montage,
        local_frame: p.local_frame,
        world_frame: p.world_frame,
        world_exact: p
            .shot
            .time_mapping
            .is_some()
            .then(|| p.shot.exact_world_of_local(p.local()))
            .flatten(),
        montage_time: doc.film.time_at_frame(u64::from(montage)),
        world_time: doc.film.time_at_world_frame(u64::from(p.world_frame)),
        montage_time_seconds: doc.film.time_at_frame(u64::from(montage)).to_f64(),
        world_time_seconds: doc
            .film
            .time_at_world_frame(u64::from(p.world_frame))
            .to_f64(),
        camera_u: u,
        camera: saiakera::modules::rehearsal::EffectiveCamera {
            eye: camera.eye,
            forward: camera.forward,
            right: camera.right,
            up: camera.up,
            target,
            fov_deg: shot_cam.fov_deg,
            k: camera.k,
            vertical: camera.vertical,
        },
        resolved_camera: camera,
        appearance,
        appearance_instant: appearance.instant,
        transforms: resolved
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    saiakera::modules::rehearsal::SampleTransform {
                        local: r.local,
                        world: r.world,
                        world_linear: r.world_linear,
                        pivot: doc
                            .scene
                            .instances
                            .iter()
                            .find(|i| i.id == r.id)
                            .and_then(|i| i.transform)
                            .map_or(Vec3::ZERO, |t| t.pivot_vec()),
                        parent: r.parent.clone(),
                        actor: r.actor.clone(),
                        part: r.part.clone(),
                    },
                )
            })
            .collect(),
        pose_digest: pose_digest(&resolved),
        resolved,
    }
}

fn assert_vec(actual: Vec3, expected: Vec3, what: &str) {
    assert!(
        (actual - expected).length() < 1e-6,
        "{what}: expected {expected:?}, got {actual:?}"
    );
}

fn assert_same_sample(actual: &ResolvedSample, expected: &ResolvedSample, montage: u32) {
    assert_eq!(actual.shot, expected.shot, "shot {montage}");
    assert_eq!(
        actual.montage_frame, expected.montage_frame,
        "montage {montage}"
    );
    assert_eq!(actual.local_frame, expected.local_frame, "local {montage}");
    assert_eq!(actual.world_frame, expected.world_frame, "world {montage}");
    assert_eq!(actual.world_exact, expected.world_exact, "exact {montage}");
    assert_eq!(
        actual.montage_time, expected.montage_time,
        "mtime {montage}"
    );
    assert_eq!(actual.world_time, expected.world_time, "wtime {montage}");
    assert_eq!(actual.camera_u, expected.camera_u, "u {montage}");
    assert_eq!(actual.camera.eye, expected.camera.eye, "eye {montage}");
    assert_eq!(
        actual.camera.forward, expected.camera.forward,
        "fwd {montage}"
    );
    assert_eq!(
        actual.camera.right, expected.camera.right,
        "right {montage}"
    );
    assert_eq!(actual.camera.up, expected.camera.up, "up {montage}");
    assert_eq!(
        actual.camera.target, expected.camera.target,
        "target {montage}"
    );
    assert_eq!(
        actual.camera.fov_deg, expected.camera.fov_deg,
        "fov {montage}"
    );
    assert_eq!(actual.camera.k, expected.camera.k, "k {montage}");
    assert_eq!(
        actual.camera.vertical, expected.camera.vertical,
        "vert {montage}"
    );
    assert_eq!(
        actual.appearance_instant, expected.appearance_instant,
        "appearance instant {montage}"
    );
    assert_eq!(
        actual.appearance, expected.appearance,
        "appearance {montage}"
    );
    assert_eq!(actual.pose_digest, expected.pose_digest, "digest {montage}");
    assert_eq!(
        actual.transforms.keys().collect::<Vec<_>>(),
        expected.transforms.keys().collect::<Vec<_>>(),
        "transform keys {montage}"
    );
    for (id, t) in &actual.transforms {
        let e = &expected.transforms[id];
        assert_eq!(t.local, e.local, "local {montage} {id}");
        assert_eq!(t.world, e.world, "world {montage} {id}");
        assert_eq!(t.world_linear, e.world_linear, "linear {montage} {id}");
        assert_eq!(t.pivot, e.pivot, "pivot {montage} {id}");
        assert_eq!(t.parent, e.parent, "parent {montage} {id}");
        assert_eq!(t.actor, e.actor, "actor {montage} {id}");
        assert_eq!(t.part, e.part, "part {montage} {id}");
    }
}

/// AC1+AC2: every one of the 60 journey frames matches the
/// existing rehearsal computation exactly, including the cut at
/// 36 and the freeze plateau; exact times are the reduced
/// fractions of the integer rate.
#[test]
fn sai145_all_sixty_frames_match_the_existing_rehearsal_path() {
    let doc = walk_doc();
    let sampler = PreparedRehearsal::new(&doc);
    let base = Appearance::night(7, 12.5, 0.35);
    let ctx = OperationContext::unlimited();
    for montage in 0..doc.film.frames() {
        let expected = manual(&doc, montage, &base);
        let actual = sampler
            .sample_montage_with_context(MontageFrame(montage), &ctx, &base)
            .unwrap_or_else(|e| panic!("montage {montage}: {e}"));
        assert_same_sample(&actual, &expected, montage);
        // The drawing surface reads the identical resolution.
        assert_eq!(actual.resolved.len(), expected.resolved.len());
    }
    // Exact supported times at 30 fps: montage 54 -> 9/5 s,
    // sampled world 42 -> 7/5 s; the mapped shot carries its
    // exact rational world position, the legacy shot does not.
    let frozen = sampler.sample(54).unwrap();
    assert_eq!(
        frozen.montage_time,
        TimeFraction {
            numerator: 9,
            denominator: 5
        }
    );
    assert_eq!(
        frozen.world_time,
        TimeFraction {
            numerator: 7,
            denominator: 5
        }
    );
    assert!((frozen.montage_time_seconds - 1.8).abs() < 1e-12);
    assert_eq!(
        frozen.world_exact,
        Some(ExactWorldPosition {
            numerator: 42,
            denominator: 1
        })
    );
    let legacy = sampler.sample(0).unwrap();
    assert_eq!(legacy.world_exact, None, "unmapped shot carries no exact");
    assert_eq!(legacy.shot.as_str(), "A");
    assert_eq!(frozen.shot.as_str(), "B");
}

/// AC2: seeking 54, 41, 54 returns consistent samples, and the
/// freeze holds one pose/digest while local progress advances.
#[test]
fn sai145_out_of_order_seeking_and_the_freeze_plateau_agree() {
    let doc = walk_doc();
    let sampler = PreparedRehearsal::new(&doc);
    let first54 = sampler.sample(54).unwrap();
    let at41 = sampler.sample(41).unwrap();
    let again54 = sampler.sample(54).unwrap();
    assert_same_sample(&again54, &first54, 54);
    assert_eq!(at41.world_frame, 41);
    assert_eq!(first54.world_frame, 42);

    let mut digests = Vec::new();
    let mut us = Vec::new();
    for montage in 42..54 {
        let s = sampler.sample(montage).unwrap();
        assert_eq!(s.world_frame, 42, "freeze holds world 42 at {montage}");
        assert_eq!(s.local_frame, montage - 36);
        digests.push(s.pose_digest.clone());
        us.push(s.camera_u);
        let t = s.transform("i-pelvis").expect("pelvis keyed by id");
        assert_eq!(t.world, first54.transform("i-pelvis").unwrap().world);
    }
    assert!(digests.iter().all(|d| *d == digests[0]), "one frozen pose");
    assert!(
        us.windows(2).all(|w| w[1] > w[0]),
        "camera progress advances inside the freeze: {us:?}"
    );
}

/// AC2: a travelling, actor-tracked camera keeps changing
/// inside the freeze while the pose holds; the target follows
/// the tracked actor's anchor at the frozen world frame.
#[test]
fn sai145_tracked_camera_moves_inside_the_freeze_while_the_pose_holds() {
    let mut doc = walk_doc();
    let cam = &mut doc.cameras[1].camera;
    cam.mode = CameraMode::Travelling;
    cam.eye_end = Some([0.5, 2.0, 4.5]);
    cam.target_actor = Some("walker".to_string());
    doc.validate().unwrap();
    let sampler = PreparedRehearsal::new(&doc);

    let mut eyes = Vec::new();
    let mut digest = None;
    for montage in 42..54 {
        let s = sampler.sample(montage).unwrap();
        match &digest {
            None => digest = Some(s.pose_digest.clone()),
            Some(d) => assert_eq!(&s.pose_digest, d, "frozen pose at {montage}"),
        }
        eyes.push(s.camera.eye);
        assert_eq!(
            s.camera.target,
            s.transform("i-pelvis").unwrap().world,
            "tracked anchor at {montage}"
        );
        let expected = manual(&doc, montage, &Appearance::no_effects());
        assert_same_sample(&s, &expected, montage);
    }
    assert!(
        eyes.windows(2).all(|w| w[0] != w[1]),
        "travelling eye moves at every frozen frame: {eyes:?}"
    );
    // Across the cut the camera changes with the shot while the
    // world clock simply continues (35 -> 36).
    let before = sampler.sample(35).unwrap();
    let after = sampler.sample(36).unwrap();
    assert_ne!(before.shot, after.shot);
    assert_ne!(before.camera.eye, after.camera.eye);
    assert_eq!((before.world_frame, after.world_frame), (35, 36));
}

/// AC3: one preparation serves a whole chunked sweep; chunks
/// arrive bounded and in order without retaining the montage,
/// and steady sampling is counted separately from preparation.
#[test]
fn sai145_chunked_sweep_prepares_once_and_retains_one_chunk() {
    let doc = walk_doc();
    let sampler = PreparedRehearsal::new(&doc);
    assert_eq!(sampler.preparation_count(), 1);
    assert_eq!(sampler.samples_resolved(), 0);

    let mut visited: Vec<u32> = Vec::new();
    let mut chunk_sizes: Vec<usize> = Vec::new();
    sampler
        .for_each_chunk_plain(FrameInterval { start: 0, end: 60 }, 7, |chunk| {
            chunk_sizes.push(chunk.len());
            visited.extend(chunk.iter().map(|s| s.montage_frame));
            Ok(())
        })
        .unwrap();
    assert_eq!(visited, (0..60).collect::<Vec<_>>());
    assert_eq!(chunk_sizes, vec![7, 7, 7, 7, 7, 7, 7, 7, 4]);
    assert_eq!(sampler.preparation_count(), 1, "still one preparation");
    assert_eq!(sampler.samples_resolved(), 60);

    // The collecting convenience agrees sample by sample.
    let collected = sampler
        .sample_range(
            FrameInterval { start: 0, end: 60 },
            None,
            &Appearance::no_effects(),
        )
        .unwrap();
    assert_eq!(collected.len(), 60);
    for (i, s) in collected.iter().enumerate() {
        let single = sampler.sample(i as u32).unwrap();
        assert_same_sample(s, &single, i as u32);
    }
}

/// AC4: invalid ranges, unsupported fractional sampling, budget
/// exhaustion and cancellation fail with attributable coverage.
#[test]
fn sai145_invalid_ranges_and_unsupported_sampling_fail_explicitly() {
    let doc = walk_doc();
    let sampler = PreparedRehearsal::new(&doc);
    let plain =
        |range: FrameInterval, chunk: u32| sampler.for_each_chunk_plain(range, chunk, |_| Ok(()));
    assert_eq!(
        plain(FrameInterval { start: 41, end: 41 }, 7)
            .unwrap_err()
            .code,
        saiakera::modules::INVALID_ARGUMENT,
        "empty range"
    );
    assert_eq!(
        plain(FrameInterval { start: 56, end: 41 }, 7)
            .unwrap_err()
            .code,
        saiakera::modules::INVALID_ARGUMENT,
        "reversed range"
    );
    assert_eq!(
        plain(FrameInterval { start: 0, end: 10 }, 0)
            .unwrap_err()
            .code,
        saiakera::modules::INVALID_ARGUMENT,
        "zero chunk"
    );
    assert_eq!(
        plain(FrameInterval { start: 0, end: 10 }, 257)
            .unwrap_err()
            .code,
        saiakera::modules::INVALID_ARGUMENT,
        "oversized chunk"
    );
    assert_eq!(
        plain(FrameInterval { start: 59, end: 61 }, 7)
            .unwrap_err()
            .code,
        FRAME_OUT_OF_RANGE,
        "range leaving the montage"
    );
    assert_eq!(
        sampler.sample(60).unwrap_err().code,
        FRAME_OUT_OF_RANGE,
        "single frame past the montage"
    );
    assert_eq!(
        sampler
            .sample_range(
                FrameInterval { start: 0, end: 300 },
                None,
                &Appearance::no_effects()
            )
            .unwrap_err()
            .code,
        FRAME_BUDGET_EXCEEDED,
        "collecting bound"
    );

    // A linear mapping's exact fractional position has no
    // integer rehearsal reading: the mapped shot fails with its
    // datum path while the legacy shot still samples.
    let mut linear = walk_doc();
    linear.film.shots[1]
        .time_mapping
        .as_mut()
        .unwrap()
        .interpolation = Interpolation::Linear;
    let linear_sampler = PreparedRehearsal::new(&linear);
    let err = linear_sampler.sample(36).unwrap_err();
    assert_eq!(err.code, saiakera::modules::INVALID_SCENE);
    assert_eq!(
        err.path.as_deref(),
        Some("pelicula.shots[1].time_mapping.interpolation")
    );
    assert!(linear_sampler.sample(0).is_ok(), "shot A unaffected");

    // A rational frame rate is outside the rehearsal's integer
    // surface and is named, never approximated as the v1 `fps`.
    let mut rational = walk_doc();
    rational.film.frame_rate = Some(FrameRate {
        numerator: 24000,
        denominator: 1001,
    });
    let err = PreparedRehearsal::new(&rational).sample(0).unwrap_err();
    assert_eq!(err.code, saiakera::modules::INVALID_SCENE);
    assert_eq!(err.path.as_deref(), Some("pelicula.frame_rate"));

    // Budget and cancellation bind to the same prepared path and
    // name the montage frame they stopped at.
    let per_sample = doc.scene.instances.len() as u64;
    let err = sampler
        .sample_with_context(18, &OperationContext::new(5))
        .unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    assert_eq!(err.path.as_deref(), Some("montage[18]"));
    assert!(err.message.contains("montage frame 18"), "{err}");

    let token = CancellationToken::new();
    token.cancel();
    let err = sampler
        .sample_with_context(18, &OperationContext::with_token(token, u64::MAX))
        .unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);
    assert_eq!(err.path.as_deref(), Some("montage[18]"));

    // Mid-sweep exhaustion delivers whole chunks only: two
    // samples fit the budget, the third chunk never arrives.
    let mut visited = 0u32;
    let err = sampler
        .for_each_chunk(
            FrameInterval { start: 0, end: 10 },
            1,
            Some(&OperationContext::new(2 * per_sample)),
            &Appearance::no_effects(),
            |chunk| {
                visited += chunk.len() as u32;
                Ok(())
            },
        )
        .unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    assert_eq!(visited, 2, "only the affordable samples were delivered");
}

/// AC5: seeking poses cannot alter later validation or the film
/// revision; a pose query distinguishes itself from a visibility
/// measurement by carrying no measurement at all.
#[test]
fn sai145_seeking_never_alters_validation_revision_or_take() {
    let doc = walk_doc();
    let revision_before = doc.film.revision();
    let sampler = PreparedRehearsal::new(&doc);
    for montage in [54u32, 41, 54, 0, 59, 18] {
        sampler.sample(montage).unwrap();
    }
    assert_eq!(doc.film.revision(), revision_before);
    doc.validate().unwrap();
    assert_eq!(sampler.document().film.revision(), revision_before);
    // Same pose read again after the sweep: identical digest.
    assert_eq!(
        sampler.sample(18).unwrap().pose_digest,
        manual(&doc, 18, &Appearance::no_effects()).pose_digest
    );
}

/// AC6: a camera edit preserves the pose digest (and every
/// transform) while changing the effective camera — and a
/// visibility measurement taken on the edited camera is a
/// different fact from the pose query, never conflated with it.
#[test]
fn sai145_camera_edit_preserves_the_pose_digest() {
    let doc = walk_doc();
    let before = PreparedRehearsal::new(&doc).sample(18).unwrap();

    let mut edited = walk_doc();
    edited.cameras[0].camera.eye = [9.0, 9.0, 9.0];
    edited.cameras[0].camera.fov_deg = 12.0;
    let after = PreparedRehearsal::new(&edited).sample(18).unwrap();

    assert_eq!(after.pose_digest, before.pose_digest);
    assert_eq!(after.transforms.len(), before.transforms.len());
    for (id, t) in &after.transforms {
        let b = &before.transforms[id];
        assert_eq!(t.world, b.world, "{id}");
        assert_eq!(t.local, b.local, "{id}");
        assert_eq!(t.world_linear, b.world_linear, "{id}");
    }
    assert_ne!(after.camera.eye, before.camera.eye);
    assert_eq!(after.camera.fov_deg, 12.0);
    assert_ne!(after.camera.k, before.camera.k);

    // The same pose measured through two cameras reports
    // different visibility: measurement is downstream of the
    // pose query, not part of it.
    let measure = |sample: &ResolvedSample| {
        let (_, m, _) = draw_with(
            &sample.resolved,
            &sample.resolved_camera,
            &doc.scene.road,
            &doc.scene.subject,
            &Appearance::no_effects(),
            false,
        );
        m
    };
    assert_ne!(
        measure(&after).isolated_px,
        measure(&before).isolated_px,
        "edited camera sees a different measure of the same pose"
    );
}

/// AC6: a rotated, asymmetric parent and child agree on world
/// transforms and pivots against hand-computed known answers.
#[test]
fn sai145_rotated_asymmetric_parent_and_child_agree_on_worlds_and_pivots() {
    const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let instance = |id: &str, form: Form, position: [f32; 3]| Instance {
        id: id.to_string(),
        form,
        size: (form == Form::Box).then_some([1.0, 1.0, 1.0]),
        radius: (form == Form::Sphere).then_some(0.25),
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    };
    let mut parent = instance("p", Form::Box, [0.0, 0.0, 0.0]);
    parent.transform = Some(LocalTransform {
        rotation: Some([0.0, S, 0.0, S]), // +90 degrees about Y
        scale: None,
        pivot: Some([Meter(1.0), Meter(0.0), Meter(0.0)]),
    });
    let mut child = instance("c", Form::Sphere, [1.0, 0.0, 2.0]);
    child.parent = Some("p".to_string());
    let scene = Assembly {
        version: 1,
        name: "rot".to_string(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-9.0, 9.0],
        },
        camera: Camera {
            eye: [0.0, 10.0, 10.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: None,
            mode: CameraMode::Fixed,
        },
        subject: "c".to_string(),
        instances: vec![parent, child],
        rig: None,
        clip: None,
        motion_track: None,
    };
    let film = serde_json::json!({
        "version": 1, "film": "rot", "fps": 24, "subject": "probe",
        "shots": [{"id": "S", "start": 0, "end": 10, "world_origin": 0, "camera_end_cm": 0}]
    });
    let doc: Rehearsal = serde_json::from_value(serde_json::json!({
        "version": 1,
        "name": "rot",
        "scene": serde_json::to_value(&scene).unwrap(),
        "film": film,
        "cameras": [{"id": "S", "camera": {"eye": [0.0, 10.0, 10.0], "target": [0.0, 0.0, 0.0], "fov_deg": 38.0}}],
        "samples": []
    }))
    .unwrap();
    doc.validate().unwrap();
    let sample = PreparedRehearsal::new(&doc).sample(0).unwrap();

    assert_eq!(
        sample.transforms.keys().collect::<Vec<_>>(),
        vec!["c", "p"],
        "keyed by stable instance id"
    );
    // Hand-computed: +90Y maps +X to -Z and +Z to +X. The parent
    // local affine is t = position + pivot - R*pivot = [1,0,1];
    // the pivot itself lands at position + pivot = [1,0,0].
    let p = sample.transform("p").unwrap();
    assert_vec(p.world, Vec3::new(1.0, 0.0, 1.0), "parent origin");
    assert_vec(p.pivot, Vec3::new(1.0, 0.0, 0.0), "declared pivot");
    assert_vec(
        p.pivot_world(),
        Vec3::new(1.0, 0.0, 0.0),
        "parent pivot world",
    );
    // Child world = parent composed over local [1,0,2]:
    // R*[1,0,2] + [1,0,1] = [2,0,-1] + [1,0,1] = [3,0,0].
    let c = sample.transform("c").unwrap();
    assert_vec(c.world, Vec3::new(3.0, 0.0, 0.0), "child origin");
    assert_vec(
        c.pivot_world(),
        c.world,
        "undeclared pivot rides the origin",
    );
    // Composition agreement through the public affine surface.
    let composed = p
        .world_affine()
        .compose(&LocalTransform::identity().affine(Vec3::new(1.0, 0.0, 2.0)));
    assert_vec(composed.translation, c.world, "composed child world");
    assert!(
        (composed.linear - c.world_linear)
            .to_cols_array()
            .iter()
            .all(|a| a.abs() < 1e-6),
        "composed child linear agrees: {composed:?} vs {:?}",
        c.world_linear
    );
    assert_vec(
        c.world_affine().apply_point(Vec3::X),
        Vec3::new(3.0, 0.0, -1.0),
        "child +X extent rotates with the parent",
    );
}

/// AC6: unsupported pose channels cannot silently substitute a
/// rest pose on the sampler path — validation and sampling fail
/// with the same attributable code. The plain legacy resolver
/// keeps its documented reserve (SAI-142), which is exactly the
/// divergence the checked sampler exists to close.
#[test]
fn sai145_unsupported_channels_fail_with_the_validators_code() {
    // Invalid clip duration (the SAI-142 case).
    let mut nan_doc = walk_doc();
    nan_doc.scene.clip.as_mut().unwrap().clip.duration = f32::NAN;
    let validate_code = nan_doc.scene.validate().unwrap_err().code;
    assert_eq!(validate_code, INVALID_CLIP);
    let sampler = PreparedRehearsal::new(&nan_doc);
    let err = sampler.sample(18).unwrap_err();
    assert_eq!(err.code, INVALID_CLIP, "sampler surfaces {err}");
    // The legacy prepared path still folds the reserve pose:
    // same invalid scene, deliberately different contract.
    let legacy = saiakera::modules::PreparedScene::new(&nan_doc.scene).resolve_at(18);
    assert!(!legacy.is_empty(), "legacy reserve stays total");

    // A rotation channel driven into a revolute joint: a
    // deformation this rig cannot apply.
    let mut wrong_kind = walk_doc();
    wrong_kind.scene.clip.as_mut().unwrap().clip.keyframes[0]
        .pose
        .values
        .insert(
            JointId::new("waist"),
            JointValue::Rotation([0.0, 0.0, 0.0, 1.0]),
        );
    let validate_code = wrong_kind.scene.validate().unwrap_err().code;
    let sampler = PreparedRehearsal::new(&wrong_kind);
    let err = sampler.sample(18).unwrap_err();
    assert_eq!(
        err.code, validate_code,
        "sampler and validator attribute the same channel: {err}"
    );
    assert_ne!(err.code, "", "never a silent Ok rest pose");
}
