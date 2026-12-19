//! SAI-089 tests: bake→replay equality against direct
//! simulation, SAI-076 frozen/slow/reverse mapped replay
//! over stored samples, the digest sensitivity/isolation
//! matrix (physical change misses, camera-only/source
//! revision hits), caps and cancellation publishing
//! nothing, stale/corrupt/incompatible rejection, atomic
//! publication, and feature-off honesty (directed bakes
//! need no Rapier; physics bakes refuse explicitly).

use super::*;
use crate::film::{
    Interpolation as FrameInterpolation, LocalFrame, ShotTimeMapping, TimeRate, TimeSegment,
};
use crate::geometry::Radian;
use crate::motion::clip::{ClipDef, ClipId, Keyframe, LoopMode, RootMotionPolicy};
use crate::motion::contact::Collider;
use crate::motion::physics::{BodyDesc, GroundDesc, JointModality, MotionKind, RigDesc};
use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig};
use crate::scene::Meter;

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

/// One revolute-Z link chain `b0 → b1` (1 m link), the
/// pendulum/directed fixture shape from SAI-088 tests.
fn chain_rig() -> Rig {
    Rig {
        bones: vec![
            Bone::new("b0", "i-b0", None, meters(0.0, 0.0, 0.0)),
            Bone::new("b1", "i-b1", Some(BoneId::new("b0")), meters(1.0, 0.0, 0.0)),
        ],
        joints: vec![Joint {
            id: JointId::new("j1"),
            parent_bone: BoneId::new("b0"),
            child_bone: BoneId::new("b1"),
            kind: JointKind::Revolute {
                axis: [0.0, 0.0, 1.0],
                min: Radian(-std::f32::consts::PI),
                max: Radian(std::f32::consts::PI),
            },
        }],
        attachments: Vec::new(),
    }
}

fn root_at(x: f32, y: f32, z: f32) -> Affine3 {
    Affine3 {
        linear: Mat3::IDENTITY,
        translation: Vec3::new(x, y, z),
    }
}

/// Fixed-root pendulum released at `first_deg` on j1.
fn pendulum_desc(first_deg: f32) -> RigDesc {
    let rig = chain_rig();
    let root = root_at(0.0, 3.0, 0.0);
    let pose = Pose::rest().with_angle("j1", Radian::from_degrees(first_deg));
    let world = rig.evaluate_from(&pose, root).unwrap();
    let bone_colliders = world
        .bones
        .iter()
        .map(|bw| {
            (
                bw.bone.clone(),
                Collider::sphere(
                    format!("c-{}", bw.bone),
                    "rig",
                    None,
                    bw.world.translation,
                    Meter(0.08),
                )
                .unwrap(),
            )
        })
        .collect();
    RigDesc {
        rig,
        pose,
        root_affine: root,
        root_motion: MotionKind::Fixed,
        bone_colliders,
        bone_props: std::collections::BTreeMap::new(),
    }
}

fn pendulum_request(first_deg: f32, steps: u64) -> PhysicsBakeRequest {
    PhysicsBakeRequest::new(
        "film-rev-base",
        PhysicsSceneDesc {
            ground: None,
            rigs: vec![pendulum_desc(first_deg)],
            bodies: Vec::new(),
        },
        PhysicsConfig::default(),
        steps,
    )
}

/// Ball dropped from y = 2 m onto the y = 0 ground slab.
fn falling_request(steps: u64) -> PhysicsBakeRequest {
    PhysicsBakeRequest::new(
        "film-rev-base",
        PhysicsSceneDesc {
            ground: Some(GroundDesc::new(Meter(0.0))),
            rigs: Vec::new(),
            bodies: vec![BodyDesc::dynamic(
                "ball",
                Collider::sphere(
                    "c-ball",
                    "ball",
                    None,
                    Vec3::new(0.0, 2.0, 0.0),
                    Meter(0.25),
                )
                .unwrap(),
            )],
        },
        PhysicsConfig::default(),
        steps,
    )
}

/// Directed clip: j1 sweeps 0° → 40° linearly over 1 s.
fn sweep_clip() -> ClipDef {
    ClipDef {
        version: 1,
        id: ClipId::new("sweep"),
        description: String::new(),
        duration: 1.0,
        loop_mode: LoopMode::Once,
        root_motion: RootMotionPolicy::External,
        keyframes: vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(
                1.0,
                Pose::rest().with_angle("j1", Radian::from_degrees(40.0)),
            ),
        ],
    }
}

fn directed_request(steps: u64) -> DirectedBakeRequest {
    DirectedBakeRequest::new(
        "film-rev-base",
        chain_rig(),
        sweep_clip(),
        1.0 / 60.0,
        steps,
    )
}

fn seg(local_start: u32, local_end: u32, num: i64, den: u32, world_at_start: i64) -> TimeSegment {
    TimeSegment {
        local_start,
        local_end,
        rate: TimeRate {
            numerator: num,
            denominator: den,
        },
        world_at_start,
    }
}

fn mapping(interpolation: FrameInterpolation, segments: Vec<TimeSegment>) -> ShotTimeMapping {
    ShotTimeMapping {
        interpolation,
        segments,
    }
}

#[cfg(feature = "rapier-backend")]
#[test]
fn physics_bake_replay_matches_direct_simulation() {
    let request = pendulum_request(80.0, 120);
    let track = bake_physics(&request, &BakeLimits::default()).unwrap();
    assert_eq!(track.sample_count(), 121);
    assert_eq!(track.header.steps_taken, 120);
    assert_eq!(track.header.body_ids, ["b0", "b1"]);
    // Direct simulation through the same seam: stored
    // samples must equal the snapshots step for step
    // (bit-identical on this platform, SAI-088 scope).
    let mut world = PhysicsWorld::build(&request.desc, &request.config).unwrap();
    let stored0 = track.sample_exact(0).unwrap();
    for (stored, direct) in stored0.bodies.iter().zip(world.snapshot().bodies.iter()) {
        assert_eq!(stored.translation, direct.translation);
        assert_eq!(stored.rotation, direct.rotation);
    }
    for step in 1..=120u64 {
        world.step().unwrap();
        let direct = world.snapshot();
        let stored = track.sample_exact(step).unwrap();
        assert_eq!(stored.time_seconds, direct.time_seconds, "step {step}");
        for (s, d) in stored.bodies.iter().zip(direct.bodies.iter()) {
            assert_eq!(s.body.as_str(), d.body.as_str());
            assert_eq!(s.translation, d.translation, "step {step} body {}", s.body);
            assert_eq!(s.rotation, d.rotation, "step {step} body {}", s.body);
            assert_eq!(s.linear_velocity, d.linear_velocity);
            assert_eq!(s.angular_velocity, d.angular_velocity);
        }
    }
}

#[cfg(feature = "rapier-backend")]
#[test]
fn physics_bake_known_freefall_trajectory() {
    let request = falling_request(120);
    let track = bake_physics(&request, &BakeLimits::default()).unwrap();
    let mut previous_y = f32::INFINITY;
    for i in 0..track.sample_count() {
        let frame = track.sample_exact(i).unwrap();
        let ball = frame.body("ball").unwrap();
        // Monotonic while airborne; near the slab the
        // contact solver may recover a small penetration,
        // so the rise check stops once resting height begins.
        if previous_y > 0.30 {
            assert!(
                ball.translation[1] <= previous_y + 1.0e-6,
                "y must not rise while falling (sample {i}): {} after {previous_y}",
                ball.translation[1]
            );
        }
        previous_y = ball.translation[1];
    }
    // Rested on the slab: center one radius above y = 0.
    let last = track.sample_exact(120).unwrap();
    let ball = last.body("ball").unwrap();
    assert!(
        (ball.translation[1] - 0.25).abs() < 0.05,
        "resting height {:?}",
        ball.translation
    );
    assert!(
        ball.linear_velocity[1].abs() < 0.1,
        "resting velocity {:?}",
        ball.linear_velocity
    );
    // Header stamp completeness (AC1).
    assert_eq!(track.header.version, TRACK_VERSION);
    assert_eq!(track.header.generator_version, GENERATOR_VERSION);
    assert_eq!(track.header.solver_version, PHYSICS_SOLVER_VERSION);
    assert_eq!(track.header.source_kind, TrackSourceKind::Physics);
    assert_eq!(
        track.header.determinism_class,
        DeterminismClass::SamePlatformBitIdentical
    );
    assert_eq!(
        track.header.cross_platform_tolerance,
        PHYSICS_CROSS_PLATFORM_TOLERANCE
    );
    assert_eq!(track.header.units, TRACK_UNITS);
    assert_eq!(
        track.header.physics_settings.as_ref().unwrap().dt_secs,
        1.0 / 60.0
    );
    assert!(track.header.directed_clip_fingerprint.is_none());
    track.validate().unwrap();
}

#[test]
fn directed_bake_matches_fk_and_header_stamp() {
    let request = directed_request(60);
    let track = bake_directed(&request, &BakeLimits::default()).unwrap();
    assert_eq!(track.sample_count(), 61);
    assert_eq!(track.header.source_kind, TrackSourceKind::Directed);
    assert_eq!(track.header.solver_version, DIRECTED_SOLVER_VERSION);
    assert_eq!(
        track.header.cross_platform_tolerance,
        DIRECTED_CROSS_PLATFORM_TOLERANCE
    );
    assert!(track.header.physics_settings.is_none());
    assert_eq!(
        track.header.directed_clip_fingerprint.as_deref(),
        Some(sweep_clip().fingerprint().as_str())
    );
    track.validate().unwrap();
    // Final sample equals direct clip+FK evaluation.
    let rig = chain_rig();
    let sample = sweep_clip().sample(1.0).unwrap();
    let expected = rig
        .evaluate_from(&sample.pose, Affine3::identity())
        .unwrap();
    let frame = track.sample_exact(60).unwrap();
    let b1 = frame.body("b1").unwrap();
    let expected_b1 = expected.bone("b1").unwrap();
    assert_eq!(b1.translation, expected_b1.world.translation.to_array());
    // Directed velocities are honestly zero (FK reports none).
    assert_eq!(b1.linear_velocity, [0.0; 3]);
    assert_eq!(b1.angular_velocity, [0.0; 3]);
    // First sample is the rest placement.
    let first = track.sample_exact(0).unwrap();
    assert_eq!(first.body("b1").unwrap().translation, [1.0, 0.0, 0.0]);
}

#[test]
fn reverse_slow_freeze_mapped_replay_reads_stored_samples() {
    let track = bake_directed(&directed_request(60), &BakeLimits::default()).unwrap();
    // Freeze (rate 0, Hold): every local frame reads the
    // same stored sample, verbatim.
    let frozen = mapping(FrameInterpolation::Hold, vec![seg(0, 10, 0, 1, 30)]);
    for local in 0..10u32 {
        let frame = track.sample_mapped(&frozen, LocalFrame(local)).unwrap();
        assert_eq!(
            frame.bodies,
            track.sample_exact(30).unwrap().bodies,
            "local {local}"
        );
    }
    // Slow (rate 1/4, Linear): local 8 lands exactly on
    // sample 2; local 2 lands halfway between samples 0/1.
    let slow = mapping(FrameInterpolation::Linear, vec![seg(0, 61, 1, 4, 0)]);
    let at_eight = track.sample_mapped(&slow, LocalFrame(8)).unwrap();
    assert_eq!(at_eight.bodies, track.sample_exact(2).unwrap().bodies);
    let half = track.sample_mapped(&slow, LocalFrame(2)).unwrap();
    let s0 = track.sample_exact(0).unwrap();
    let s1 = track.sample_exact(1).unwrap();
    for (h, (a, b)) in half
        .bodies
        .iter()
        .zip(s0.bodies.iter().zip(s1.bodies.iter()))
    {
        for k in 0..3 {
            let expected = (a.translation[k] + b.translation[k]) * 0.5;
            assert!(
                (h.translation[k] - expected).abs() < 1.0e-6,
                "body {} axis {k}",
                h.body
            );
        }
    }
    // Reverse (rate −1): local k reads stored sample 60−k.
    // Reading is pure addressing: reordered access (last
    // local first) returns the identical stored values.
    let reverse = mapping(FrameInterpolation::Hold, vec![seg(0, 61, -1, 1, 60)]);
    let last_first = track.sample_mapped(&reverse, LocalFrame(60)).unwrap();
    assert_eq!(last_first.bodies, track.sample_exact(0).unwrap().bodies);
    for local in [0u32, 1, 30, 59, 60] {
        let frame = track.sample_mapped(&reverse, LocalFrame(local)).unwrap();
        assert_eq!(
            frame.bodies,
            track.sample_exact(60 - u64::from(local)).unwrap().bodies,
            "local {local}"
        );
    }
    // A mapped position beyond the stored window refuses
    // instead of clamping (local 61 would read world −1).
    let too_far = mapping(FrameInterpolation::Hold, vec![seg(0, 120, -1, 1, 60)]);
    let err = track.sample_mapped(&too_far, LocalFrame(61)).unwrap_err();
    assert_eq!(err.code, SAMPLE_OUT_OF_RANGE, "{err}");
    // A local frame outside every segment refuses too.
    let err = track.sample_mapped(&reverse, LocalFrame(61)).unwrap_err();
    assert_eq!(err.code, SAMPLE_OUT_OF_RANGE, "{err}");
}

#[test]
fn interpolation_is_linear_translation_and_slerp_orientation() {
    let track = bake_directed(&directed_request(60), &BakeLimits::default()).unwrap();
    let dt = f64::from(1.0f32 / 60.0);
    let mid = track.sample_at_seconds(0.5 * dt).unwrap();
    let s0 = track.sample_exact(0).unwrap();
    let s1 = track.sample_exact(1).unwrap();
    for (m, (a, b)) in mid
        .bodies
        .iter()
        .zip(s0.bodies.iter().zip(s1.bodies.iter()))
    {
        let qa =
            Quat::from_xyzw(a.rotation[0], a.rotation[1], a.rotation[2], a.rotation[3]).normalize();
        let mut qb =
            Quat::from_xyzw(b.rotation[0], b.rotation[1], b.rotation[2], b.rotation[3]).normalize();
        if qa.dot(qb) < 0.0 {
            qb = -qb;
        }
        let expected = qa.slerp(qb, 0.5).normalize();
        let got = Quat::from_xyzw(m.rotation[0], m.rotation[1], m.rotation[2], m.rotation[3]);
        assert!((got.dot(expected) - 1.0).abs() < 1.0e-6, "body {}", m.body);
        assert!(
            (got.length() - 1.0).abs() < 1.0e-6,
            "unit quaternion for {}",
            m.body
        );
    }
    // Exact sample times return stored values verbatim.
    let exact = track.sample_at_seconds(30.0 * dt).unwrap();
    assert_eq!(exact.bodies, track.sample_exact(30).unwrap().bodies);
    // Outside the stored clock: refused, never extrapolated.
    assert_eq!(
        track.sample_at_seconds(-0.1).unwrap_err().code,
        SAMPLE_OUT_OF_RANGE
    );
    assert_eq!(
        track.sample_at_seconds(2.0).unwrap_err().code,
        SAMPLE_OUT_OF_RANGE
    );
    assert_eq!(
        track.sample_exact(61).unwrap_err().code,
        SAMPLE_OUT_OF_RANGE
    );
}

#[test]
fn replay_after_reload_steps_nothing() {
    // The no-re-simulation proof, as far as a test can
    // state it: the track round-trips through bytes and
    // every replay form is answered from `&MotionTrack`
    // alone (no world exists in this scope), reverse
    // reading returns the stored samples in descending
    // order, and the recorded step count never moves.
    let track = bake_directed(&directed_request(60), &BakeLimits::default()).unwrap();
    let steps_before = track.header.steps_taken;
    let reloaded = MotionTrack::from_bytes(&track.to_bytes(), &BakeLimits::default()).unwrap();
    assert_eq!(reloaded, track);
    let reverse = mapping(FrameInterpolation::Hold, vec![seg(0, 61, -1, 1, 60)]);
    for local in (0..61u32).rev() {
        let frame = reloaded.sample_mapped(&reverse, LocalFrame(local)).unwrap();
        assert_eq!(frame.bodies, reloaded.samples[(60 - local) as usize].bodies);
    }
    assert_eq!(reloaded.header.steps_taken, steps_before);
    // Random access costs the same as sequential access:
    // sampling 59, then 3, then 59 again is stable.
    let a = reloaded.sample_exact(59).unwrap();
    let _ = reloaded.sample_exact(3).unwrap();
    let b = reloaded.sample_exact(59).unwrap();
    assert_eq!(a.bodies, b.bodies);
}

#[test]
fn digest_matrix_physical_change_misses_provenance_hits() {
    let base = pendulum_request(80.0, 60);
    let base_digest = physics_input_digest(&base);
    // Identical inputs: identical digest (cache hit).
    assert_eq!(
        physics_input_digest(&pendulum_request(80.0, 60)),
        base_digest
    );
    assert_eq!(
        rig_collider_digest(&base.desc),
        rig_collider_digest(&pendulum_request(80.0, 60).desc)
    );
    // Camera-only edits never reach the bake: changing the
    // recorded source revision (provenance, e.g. a new film
    // revision after moving a camera) keeps the hit.
    let camera_moved =
        PhysicsBakeRequest::new("film-rev-camera-moved", base.desc.clone(), base.config, 60);
    assert_eq!(physics_input_digest(&camera_moved), base_digest);
    // Every physical change misses.
    let mut gravity = pendulum_request(80.0, 60);
    gravity.config.gravity = [0.0, -3.71, 0.0];
    assert_ne!(physics_input_digest(&gravity), base_digest, "gravity");
    let mut dt = pendulum_request(80.0, 60);
    dt.config.dt_secs = 1.0 / 120.0;
    assert_ne!(physics_input_digest(&dt), base_digest, "dt");
    let mut modality = pendulum_request(80.0, 60);
    modality.config.modality = JointModality::Impulse;
    assert_ne!(physics_input_digest(&modality), base_digest, "modality");
    let mut iterations = pendulum_request(80.0, 60);
    iterations.config.solver_iterations = 8;
    assert_ne!(
        physics_input_digest(&iterations),
        base_digest,
        "solver iterations"
    );
    assert_ne!(
        physics_input_digest(&pendulum_request(45.0, 60)),
        base_digest,
        "initial pose"
    );
    assert_ne!(
        rig_collider_digest(&pendulum_request(45.0, 60).desc),
        rig_collider_digest(&base.desc),
        "pose in rig digest"
    );
    let mut longer = pendulum_request(80.0, 61);
    assert_ne!(physics_input_digest(&longer), base_digest, "steps");
    longer = pendulum_request(80.0, 60).with_world_origin(7);
    assert_ne!(physics_input_digest(&longer), base_digest, "world origin");
    // Collider change rotates the rig digest.
    let mut fat = pendulum_request(80.0, 60);
    let center = match fat.desc.rigs[0].bone_colliders[1].1.kind {
        crate::motion::contact::ColliderKind::Sphere { center, .. } => center,
        other => panic!("fixture collider is a sphere, got {other:?}"),
    };
    fat.desc.rigs[0].bone_colliders[1].1.kind = crate::motion::contact::ColliderKind::Sphere {
        center,
        radius: Meter(0.2),
    };
    assert_ne!(
        rig_collider_digest(&fat.desc),
        rig_collider_digest(&base.desc),
        "collider"
    );
    // Directed digests follow the same matrix.
    let dbase = directed_input_digest(&directed_request(60));
    assert_eq!(directed_input_digest(&directed_request(60)), dbase);
    let mut dclip = directed_request(60);
    dclip.clip.keyframes[1].pose = Pose::rest().with_angle("j1", Radian::from_degrees(10.0));
    assert_ne!(directed_input_digest(&dclip), dbase, "clip edit");
    let mut dclock = directed_request(60);
    dclock.dt_secs = 1.0 / 30.0;
    assert_ne!(directed_input_digest(&dclock), dbase, "directed dt");
}

#[cfg(feature = "rapier-backend")]
#[test]
fn store_hit_miss_and_capacity() {
    let request = pendulum_request(80.0, 30);
    let track = bake_physics(&request, &BakeLimits::default()).unwrap();
    let mut store = MotionTrackStore::new(2);
    assert!(store.is_empty());
    // Miss before insert; hit after, keyed by inputs.
    assert!(
        store
            .get_by_input(&physics_input_digest(&request))
            .is_none()
    );
    let key = store.insert(track.clone()).unwrap();
    assert_eq!(key, physics_input_digest(&request));
    let hit = store.get_by_input(&key).unwrap();
    assert_eq!(hit.content_digest(), track.content_digest());
    assert_eq!(hit.validate_for_reuse(&key).unwrap(), ());
    // Camera-only edit (new source revision, same physical
    // inputs) still hits the stored track.
    let camera_moved = PhysicsBakeRequest::new(
        "film-rev-other-camera",
        request.desc.clone(),
        request.config,
        30,
    );
    assert!(
        store
            .get_by_input(&physics_input_digest(&camera_moved))
            .is_some()
    );
    // Physical change misses and refuses stale reuse.
    let mut changed = pendulum_request(80.0, 30);
    changed.config.gravity = [0.0, -1.62, 0.0];
    assert!(
        store
            .get_by_input(&physics_input_digest(&changed))
            .is_none()
    );
    assert_eq!(
        store
            .get_by_input(&key)
            .unwrap()
            .validate_for_reuse(&physics_input_digest(&changed))
            .unwrap_err()
            .code,
        STALE_TRACK
    );
    // Re-inserting the same inputs is a hit, not growth.
    assert_eq!(store.insert(track).unwrap(), key);
    assert_eq!(store.len(), 1);
    // Capacity refuses a second distinct track in a 1-slot store.
    let mut tiny = MotionTrackStore::new(1);
    tiny.insert(bake_physics(&pendulum_request(80.0, 30), &BakeLimits::default()).unwrap())
        .unwrap();
    let err = tiny
        .insert(bake_physics(&pendulum_request(10.0, 30), &BakeLimits::default()).unwrap())
        .unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_eq!(tiny.len(), 1);
}

#[test]
fn caps_refuse_before_resolution() {
    // Step cap.
    let tight_steps = BakeLimits {
        max_steps: 10,
        ..Default::default()
    };
    let err = bake_directed(&directed_request(60), &tight_steps).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    // Stored-values cap: 61 samples × 2 bodies = 122 > 100.
    let tight_values = BakeLimits {
        max_sample_values: 100,
        ..Default::default()
    };
    let err = bake_directed(&directed_request(60), &tight_values).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    // Body cap.
    let tight_bodies = BakeLimits {
        max_bodies: 1,
        ..Default::default()
    };
    let err = bake_directed(&directed_request(60), &tight_bodies).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    // Empty source revision and bad clock are invalid, not capped.
    let mut no_rev = directed_request(1);
    no_rev.source_revision = String::new();
    assert_eq!(
        bake_directed(&no_rev, &BakeLimits::default())
            .unwrap_err()
            .code,
        INVALID_BAKE
    );
    let mut bad_dt = directed_request(1);
    bad_dt.dt_secs = 0.0;
    assert_eq!(
        bake_directed(&bad_dt, &BakeLimits::default())
            .unwrap_err()
            .code,
        INVALID_BAKE
    );
}

#[cfg(feature = "rapier-backend")]
#[test]
fn physics_caps_include_config_max_steps() {
    let mut request = pendulum_request(80.0, 20);
    request.config.max_steps = 10;
    let err = bake_physics(&request, &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_eq!(err.path.as_deref(), Some("steps"));
}

#[test]
fn cancellation_and_budget_publish_nothing() {
    // Directed: pre-cancelled token aborts with the
    // operation code; no track value exists to publish.
    let ctx = OperationContext::new(1_000);
    ctx.token().cancel();
    let err = bake_directed_with_context(&directed_request(60), &BakeLimits::default(), &ctx)
        .unwrap_err();
    assert_eq!(err.code, crate::operation::OPERATION_CANCELLED, "{err}");
    // Directed: a budget smaller than the sample count
    // aborts mid-bake and still returns no track.
    let starved = OperationContext::new(5);
    let err = bake_directed_with_context(&directed_request(60), &BakeLimits::default(), &starved)
        .unwrap_err();
    assert_eq!(
        err.code,
        crate::operation::OPERATION_BUDGET_EXCEEDED,
        "{err}"
    );
    assert_eq!(starved.used(), 5);
}

#[cfg(feature = "rapier-backend")]
#[test]
fn physics_cancellation_publishes_nothing() {
    let ctx = OperationContext::new(1_000);
    ctx.token().cancel();
    let err = bake_physics_with_context(&pendulum_request(80.0, 60), &BakeLimits::default(), &ctx)
        .unwrap_err();
    assert_eq!(err.code, crate::operation::OPERATION_CANCELLED, "{err}");
    // Nothing reached a store or a file: the failed bake
    // returned no track, and the store stays empty.
    let store = MotionTrackStore::with_default_capacity();
    assert!(store.is_empty());
    assert!(
        store
            .get_by_input(&physics_input_digest(&pendulum_request(80.0, 60)))
            .is_none()
    );
}

#[test]
fn stale_corrupt_incompatible_and_oversized_rejected() {
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let limits = BakeLimits::default();
    // Stale: well-formed track, wrong expected inputs.
    assert_eq!(
        track.validate_for_reuse(&"0".repeat(64)).unwrap_err().code,
        STALE_TRACK
    );
    assert!(track.matches_inputs(track.input_digest()));
    assert!(!track.matches_inputs(&"0".repeat(64)));
    // Corrupt: one stored value altered after publication.
    let mut value: serde_json::Value = serde_json::to_value(&track).unwrap();
    value["samples"][0]["bodies"][0]["translation"][0] = serde_json::json!("42.0");
    let tampered = serde_json::to_vec(&value).unwrap();
    assert_eq!(
        MotionTrack::from_bytes(&tampered, &limits)
            .unwrap_err()
            .code,
        CORRUPT_TRACK
    );
    // Corrupt: truncated document.
    let bytes = track.to_bytes();
    let truncated = &bytes[..bytes.len() / 2];
    assert_eq!(
        MotionTrack::from_bytes(truncated, &limits)
            .unwrap_err()
            .code,
        CORRUPT_TRACK
    );
    // Corrupt: sample dropped from the array (truncated track).
    let mut value: serde_json::Value = serde_json::to_value(&track).unwrap();
    value["samples"].as_array_mut().unwrap().pop();
    let dropped = serde_json::to_vec(&value).unwrap();
    assert_eq!(
        MotionTrack::from_bytes(&dropped, &limits).unwrap_err().code,
        CORRUPT_TRACK
    );
    // Incompatible: a version this build does not read
    // (reported before the seal check, by design).
    let mut value: serde_json::Value = serde_json::to_value(&track).unwrap();
    value["header"]["version"] = serde_json::json!(99);
    let future = serde_json::to_vec(&value).unwrap();
    assert_eq!(
        MotionTrack::from_bytes(&future, &limits).unwrap_err().code,
        INCOMPATIBLE_TRACK
    );
    // Oversized: refused on size before parsing.
    let tiny = BakeLimits {
        max_track_bytes: 16,
        ..Default::default()
    };
    assert_eq!(
        MotionTrack::from_bytes(&bytes, &tiny).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED
    );
}

#[test]
fn publish_load_roundtrip_atomic_and_no_overwrite() {
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("sai089-bake-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join(format!("{}.json", track.input_digest()));
    track.publish(&dest).unwrap();
    let loaded = MotionTrack::load(&dest, &BakeLimits::default()).unwrap();
    assert_eq!(loaded, track);
    // Second publication to the same path: refused, first
    // track intact (SAI-049 hard-link semantics).
    let err = track.publish(&dest).unwrap_err();
    assert_eq!(err.code, TRACK_ALREADY_EXISTS, "{err}");
    assert_eq!(
        MotionTrack::load(&dest, &BakeLimits::default()).unwrap(),
        track
    );
    // A tampered file is refused on load.
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&dest).unwrap()).unwrap();
    value["samples"][1]["bodies"][0]["translation"][1] = serde_json::json!("9.0");
    std::fs::write(&dest, serde_json::to_vec(&value).unwrap()).unwrap();
    assert_eq!(
        MotionTrack::load(&dest, &BakeLimits::default())
            .unwrap_err()
            .code,
        CORRUPT_TRACK
    );
    // A cancelled bake never reaches the publish path: the
    // destination for its (never produced) track is absent.
    let ctx = OperationContext::new(10);
    ctx.token().cancel();
    assert!(
        bake_directed_with_context(&directed_request(10), &BakeLimits::default(), &ctx).is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(feature = "rapier-backend"))]
#[test]
fn physics_bake_feature_off_is_explicit_never_silent() {
    let err = bake_physics(&falling_request(10), &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, crate::motion::physics::BACKEND_DISABLED, "{err}");
    // Directed baking needs no Rapier in this build either.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    assert_eq!(track.sample_count(), 11);
}

/// SAI-097 repro helper: reseal a mutated track so the
/// content digest is intact and only the mutated semantic
/// or shape property can trigger rejection.
fn resealed_bytes(track: &MotionTrack) -> Vec<u8> {
    let mut sealed = track.clone();
    sealed.header.content_digest = compute_content_digest(&sealed.header, &sealed.samples);
    sealed.to_bytes()
}

#[test]
fn ingress_oversized_shape_rejected_under_consumer_limits() {
    // SAI-097 H01: a track within the byte cap but over the
    // consumer's body/step/sample caps must be refused at
    // ingress, exactly as generation refuses it.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let bytes = track.to_bytes();
    let tight_bodies = BakeLimits {
        max_bodies: 1,
        ..Default::default()
    };
    assert_eq!(
        MotionTrack::from_bytes(&bytes, &tight_bodies)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED,
        "body cap at ingress"
    );
    let tight_steps = BakeLimits {
        max_steps: 5,
        ..Default::default()
    };
    assert_eq!(
        MotionTrack::from_bytes(&bytes, &tight_steps)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED,
        "step cap at ingress"
    );
    // 11 samples x 2 bodies = 22 stored body-samples > 10.
    let tight_values = BakeLimits {
        max_sample_values: 10,
        ..Default::default()
    };
    assert_eq!(
        MotionTrack::from_bytes(&bytes, &tight_values)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED,
        "sample-values cap at ingress"
    );
}

#[test]
fn ingress_duplicate_body_ids_rejected_even_when_resealed() {
    // SAI-097 H04: duplicate body ids are semantic defects
    // even when an attacker recomputes the content seal.
    let mut track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    track.header.body_ids[1] = track.header.body_ids[0].clone();
    for sample in &mut track.samples {
        sample.bodies[1].body = sample.bodies[0].body.clone();
    }
    let err = MotionTrack::from_bytes(&resealed_bytes(&track), &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
}

#[test]
fn ingress_bad_quaternion_norm_rejected_even_when_resealed() {
    // SAI-097 H04: stored rotations must be unit quaternions
    // within the declared tolerance, seal or no seal.
    let mut track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    track.samples[0].bodies[0].rotation = [2.0, 0.0, 0.0, 0.0];
    let err = MotionTrack::from_bytes(&resealed_bytes(&track), &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
    // The zero quaternion is not a rotation either.
    let mut track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    track.samples[3].bodies[1].rotation = [0.0, 0.0, 0.0, 0.0];
    let err = MotionTrack::from_bytes(&resealed_bytes(&track), &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
    // Without resealing, the same alteration is an integrity
    // failure first: CORRUPT_TRACK, not INVALID_TRACK.
    let mut track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    track.samples[0].bodies[0].rotation = [2.0, 0.0, 0.0, 0.0];
    assert_eq!(
        MotionTrack::from_bytes(&track.to_bytes(), &BakeLimits::default())
            .unwrap_err()
            .code,
        CORRUPT_TRACK
    );
}

#[test]
fn ingress_inconsistent_steps_taken_rejected_even_when_resealed() {
    // SAI-097 H04: steps_taken must equal sample_count - 1.
    let mut track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    track.header.steps_taken = 5;
    let err = MotionTrack::from_bytes(&resealed_bytes(&track), &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
    assert_eq!(err.path.as_deref(), Some("header.steps_taken"), "{err}");
}

#[test]
fn ingress_oversized_shape_rejected_on_load() {
    // SAI-097 H01/H02: the file path applies the same
    // consumer shape and byte caps as from_bytes.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("sai097-load-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("track.json");
    track.publish(&dest).unwrap();
    let tight_bodies = BakeLimits {
        max_bodies: 1,
        ..Default::default()
    };
    assert_eq!(
        MotionTrack::load(&dest, &tight_bodies).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED,
        "body cap on load"
    );
    let tiny_bytes = BakeLimits {
        max_track_bytes: 16,
        ..Default::default()
    };
    assert_eq!(
        MotionTrack::load(&dest, &tiny_bytes).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED,
        "byte cap on load"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A reader whose content grows after the first read,
/// simulating a file appended to while it is being read
/// (SAI-097 H02): the first chunk is available at once,
/// then the backing store grows far past any cap.
struct GrowingReader {
    data: Vec<u8>,
    position: usize,
    grew: bool,
}

impl std::io::Read for GrowingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if !self.grew {
            self.grew = true;
            self.data.extend_from_slice(&[b'x'; 1_000_000]);
        }
        let available = &self.data[self.position..];
        let count = available.len().min(buf.len());
        buf[..count].copy_from_slice(&available[..count]);
        self.position += count;
        Ok(count)
    }
}

#[test]
fn bounded_reader_caps_a_growing_source() {
    // SAI-097 H02: whatever the source does after the
    // first read, the bounded reader buffers at most
    // limit + 1 bytes; the caller refuses the overflow.
    let mut reader = GrowingReader {
        data: vec![b'{'; 8],
        position: 0,
        grew: false,
    };
    let bytes = read_bounded(&mut reader, 64).unwrap();
    assert_eq!(bytes.len(), 65);
    // A source under the cap is read whole.
    let mut small = GrowingReader {
        data: vec![b'a'; 10],
        position: 0,
        grew: true,
    };
    assert_eq!(read_bounded(&mut small, 64).unwrap().len(), 10);
    // Saturating cap arithmetic: limit + 1 never wraps.
    let mut tiny = std::io::Cursor::new(vec![1u8; 4]);
    assert_eq!(read_bounded(&mut tiny, usize::MAX).unwrap().len(), 4);
}

#[test]
fn hostile_declared_shape_saturates_into_limit_refusal() {
    // SAI-097 AC1: a header declaring u64::MAX steps must
    // saturate into BAKE_LIMIT_EXCEEDED, never wrap into
    // an admissible product.
    let mut track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    track.header.steps_taken = u64::MAX;
    track.header.sample_count = u64::MAX;
    let err = MotionTrack::from_bytes(&resealed_bytes(&track), &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
}

#[test]
fn publish_and_store_apply_the_consumer_limits() {
    // SAI-097 AC1: publication and store ingress apply
    // the same caps as loading; the limit-free entry
    // points still refuse semantically invalid tracks.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let dir = std::env::temp_dir().join(format!("sai097-publish-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Tight byte cap: refused before anything is written.
    let tiny_bytes = BakeLimits {
        max_track_bytes: 16,
        ..Default::default()
    };
    let dest = dir.join("tight.json");
    assert_eq!(
        track
            .publish_with_limits(&dest, &tiny_bytes)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED
    );
    assert!(!dest.exists());
    // Tight body cap: refused, nothing written.
    let tight_bodies = BakeLimits {
        max_bodies: 1,
        ..Default::default()
    };
    assert_eq!(
        track
            .publish_with_limits(&dest, &tight_bodies)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED
    );
    assert!(!dest.exists());
    // Within limits: publishes and round-trips unchanged.
    track
        .publish_with_limits(&dest, &BakeLimits::default())
        .unwrap();
    assert_eq!(
        MotionTrack::load(&dest, &BakeLimits::default()).unwrap(),
        track
    );
    // Store: tight limits refuse and store nothing.
    let mut store = MotionTrackStore::new(4);
    assert_eq!(
        store
            .insert_with_limits(track.clone(), &tight_bodies)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED
    );
    assert!(store.is_empty());
    store
        .insert_with_limits(track.clone(), &BakeLimits::default())
        .unwrap();
    assert_eq!(store.len(), 1);
    // Limit-free publish/insert still refuse a resealed
    // semantically invalid track (bad quaternion norm).
    let mut bad = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    bad.samples[0].bodies[0].rotation = [0.0, 0.0, 0.0, 0.0];
    bad.header.content_digest = compute_content_digest(&bad.header, &bad.samples);
    let bad_dest = dir.join("bad.json");
    assert_eq!(bad.publish(&bad_dest).unwrap_err().code, INVALID_TRACK);
    assert!(!bad_dest.exists());
    let mut store2 = MotionTrackStore::new(4);
    assert_eq!(store2.insert(bad).unwrap_err().code, INVALID_TRACK);
    assert!(store2.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn valid_legacy_track_roundtrip_preserves_digests() {
    // SAI-097 AC3: a valid track baked, stored and
    // reloaded is bit-identical, digests included; a
    // quaternion inside the declared tolerance loads.
    let track = bake_directed(&directed_request(30), &BakeLimits::default()).unwrap();
    let content_before = track.content_digest().to_string();
    let input_before = track.input_digest().to_string();
    let mut store = MotionTrackStore::with_default_capacity();
    store.insert(track.clone()).unwrap();
    let reloaded = MotionTrack::from_bytes(&track.to_bytes(), &BakeLimits::default()).unwrap();
    assert_eq!(reloaded, track);
    assert_eq!(reloaded.content_digest(), content_before);
    assert_eq!(reloaded.input_digest(), input_before);
    assert_eq!(
        store.get_by_input(&input_before).unwrap().content_digest(),
        content_before
    );
    // Norm 1.0005 is inside QUATERNION_NORM_TOLERANCE
    // (1e-3): honest rounding still loads.
    let mut near = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    near.samples[0].bodies[0].rotation = [1.0005, 0.0, 0.0, 0.0];
    let loaded = MotionTrack::from_bytes(&resealed_bytes(&near), &BakeLimits::default()).unwrap();
    assert_eq!(
        loaded.samples[0].bodies[0].rotation,
        [1.0005, 0.0, 0.0, 0.0]
    );
    // Norm 1.01 is outside it and refuses.
    let mut far = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    far.samples[0].bodies[0].rotation = [1.01, 0.0, 0.0, 0.0];
    assert_eq!(
        MotionTrack::from_bytes(&resealed_bytes(&far), &BakeLimits::default())
            .unwrap_err()
            .code,
        INVALID_TRACK
    );
}

#[cfg(feature = "rapier-backend")]
#[test]
fn physics_bake_twice_same_digest_same_platform() {
    let request = pendulum_request(80.0, 30);
    let a = bake_physics(&request, &BakeLimits::default()).unwrap();
    let b = bake_physics(&request, &BakeLimits::default()).unwrap();
    assert_eq!(a.input_digest(), b.input_digest());
    // Same-platform bit-identity (the recorded class):
    // a re-bake here reproduces the samples exactly.
    assert_eq!(a.content_digest(), b.content_digest());
    assert_eq!(a.samples, b.samples);
}
