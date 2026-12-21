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
    assert_eq!(track.header().steps_taken, 120);
    assert_eq!(track.header().body_ids, ["b0", "b1"]);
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
    assert_eq!(track.header().version, TRACK_VERSION);
    assert_eq!(track.header().generator_version, GENERATOR_VERSION);
    assert_eq!(track.header().solver_version, PHYSICS_SOLVER_VERSION);
    assert_eq!(track.header().source_kind, TrackSourceKind::Physics);
    assert_eq!(
        track.header().determinism_class,
        DeterminismClass::SamePlatformBitIdentical
    );
    assert_eq!(
        track.header().cross_platform_tolerance,
        PHYSICS_CROSS_PLATFORM_TOLERANCE
    );
    assert_eq!(track.header().units, TRACK_UNITS);
    assert_eq!(
        track.header().physics_settings.as_ref().unwrap().dt_secs,
        1.0 / 60.0
    );
    assert!(track.header().directed_clip_fingerprint.is_none());
    track.validate().unwrap();
}

#[test]
fn directed_bake_matches_fk_and_header_stamp() {
    let request = directed_request(60);
    let track = bake_directed(&request, &BakeLimits::default()).unwrap();
    assert_eq!(track.sample_count(), 61);
    assert_eq!(track.header().source_kind, TrackSourceKind::Directed);
    assert_eq!(track.header().solver_version, DIRECTED_SOLVER_VERSION);
    assert_eq!(
        track.header().cross_platform_tolerance,
        DIRECTED_CROSS_PLATFORM_TOLERANCE
    );
    assert!(track.header().physics_settings.is_none());
    assert_eq!(
        track.header().directed_clip_fingerprint.as_deref(),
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
    let steps_before = track.header().steps_taken;
    let reloaded = MotionTrack::from_bytes(&track.to_bytes(), &BakeLimits::default()).unwrap();
    assert_eq!(reloaded, track);
    let reverse = mapping(FrameInterpolation::Hold, vec![seg(0, 61, -1, 1, 60)]);
    for local in (0..61u32).rev() {
        let frame = reloaded.sample_mapped(&reverse, LocalFrame(local)).unwrap();
        assert_eq!(
            frame.bodies,
            reloaded.samples()[(60 - local) as usize].bodies
        );
    }
    assert_eq!(reloaded.header().steps_taken, steps_before);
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
    // SAI-100 behavior change (declared): a full 1-slot store
    // evicts the oldest track (FIFO) instead of refusing, so
    // the second distinct track is admitted and the first
    // misses. The count bound still holds (len == 1).
    let mut tiny = MotionTrackStore::new(1);
    let first = bake_physics(&pendulum_request(80.0, 30), &BakeLimits::default()).unwrap();
    let first_key = tiny.insert(first).unwrap();
    let second = bake_physics(&pendulum_request(10.0, 30), &BakeLimits::default()).unwrap();
    let second_key = second.header().input_digest.clone();
    assert_eq!(tiny.insert(second).unwrap(), second_key);
    assert_eq!(tiny.len(), 1);
    assert!(tiny.get_by_input(&first_key).is_none());
    assert!(tiny.get_by_input(&second_key).is_some());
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

/// SAI-109 repro helpers: tamper at the raw JSON level.
/// `MotionTrack` fields are private and no invalid track
/// value can be constructed, so a tampered track exists
/// only as document bytes; these helpers mutate the
/// serialized form and (for the resealed variants)
/// recompute the content seal over the mutated document,
/// so only the mutated property can trigger rejection.
fn track_value(track: &MotionTrack) -> serde_json::Value {
    serde_json::to_value(track).unwrap()
}

/// Reseal a mutated document value: blank the digest,
/// recompute it over the typed header+samples parsed
/// from the value, stamp it back, and serialize.
fn reseal_value(value: &mut serde_json::Value) -> Vec<u8> {
    value["header"]["content_digest"] = serde_json::json!("");
    let header: TrackHeader = serde_json::from_value(value["header"].clone()).unwrap();
    let samples: Vec<TrackSample> = serde_json::from_value(value["samples"].clone()).unwrap();
    let digest = compute_content_digest(&header, &samples);
    value["header"]["content_digest"] = serde_json::json!(digest);
    serde_json::to_vec(value).unwrap()
}

/// Bytes of `track` with `mutate` applied to its JSON
/// document and the content seal recomputed (the
/// attacker-knows-the-recipe case).
fn mutated_resealed_bytes(
    track: &MotionTrack,
    mutate: impl FnOnce(&mut serde_json::Value),
) -> Vec<u8> {
    let mut value = track_value(track);
    mutate(&mut value);
    reseal_value(&mut value)
}

/// Bytes of `track` with `mutate` applied to its JSON
/// document and the original (now stale) seal left in
/// place (the unsealed-alteration case).
fn mutated_bytes(track: &MotionTrack, mutate: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut value = track_value(track);
    mutate(&mut value);
    serde_json::to_vec(&value).unwrap()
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
    // SAI-109 rewrite: the tamper is applied to the raw
    // JSON document (no `MotionTrack` value can carry it).
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let bytes = mutated_resealed_bytes(&track, |value| {
        let first = value["header"]["body_ids"][0].clone();
        value["header"]["body_ids"][1] = first.clone();
        for sample in value["samples"].as_array_mut().unwrap() {
            sample["bodies"][1]["body"] = sample["bodies"][0]["body"].clone();
        }
    });
    let err = MotionTrack::from_bytes(&bytes, &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
}

#[test]
fn ingress_bad_quaternion_norm_rejected_even_when_resealed() {
    // SAI-097 H04: stored rotations must be unit quaternions
    // within the declared tolerance, seal or no seal.
    // SAI-109 rewrite: JSON-level tamper + reseal.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let bytes = mutated_resealed_bytes(&track, |value| {
        value["samples"][0]["bodies"][0]["rotation"] =
            serde_json::json!(["2.0", "0.0", "0.0", "0.0"]);
    });
    let err = MotionTrack::from_bytes(&bytes, &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
    // The zero quaternion is not a rotation either.
    let bytes = mutated_resealed_bytes(&track, |value| {
        value["samples"][3]["bodies"][1]["rotation"] =
            serde_json::json!(["0.0", "0.0", "0.0", "0.0"]);
    });
    let err = MotionTrack::from_bytes(&bytes, &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, INVALID_TRACK, "{err}");
    // Without resealing, the same alteration is an integrity
    // failure first: CORRUPT_TRACK, not INVALID_TRACK.
    let bytes = mutated_bytes(&track, |value| {
        value["samples"][0]["bodies"][0]["rotation"] =
            serde_json::json!(["2.0", "0.0", "0.0", "0.0"]);
    });
    assert_eq!(
        MotionTrack::from_bytes(&bytes, &BakeLimits::default())
            .unwrap_err()
            .code,
        CORRUPT_TRACK
    );
}

#[test]
fn ingress_inconsistent_steps_taken_rejected_even_when_resealed() {
    // SAI-097 H04: steps_taken must equal sample_count - 1.
    // SAI-109 rewrite: JSON-level tamper + reseal.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let bytes = mutated_resealed_bytes(&track, |value| {
        value["header"]["steps_taken"] = serde_json::json!(5);
    });
    let err = MotionTrack::from_bytes(&bytes, &BakeLimits::default()).unwrap_err();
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
    // SAI-109 rewrite: JSON-level tamper + reseal.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let bytes = mutated_resealed_bytes(&track, |value| {
        value["header"]["steps_taken"] = serde_json::json!(u64::MAX);
        value["header"]["sample_count"] = serde_json::json!(u64::MAX);
    });
    let err = MotionTrack::from_bytes(&bytes, &BakeLimits::default()).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
}

#[test]
fn publish_and_store_apply_the_consumer_limits() {
    // SAI-097 AC1: publication and store ingress apply
    // the same caps as loading; the ordinary entry
    // points now apply the default caps (SAI-103) and
    // still refuse semantically invalid tracks.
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
    // SAI-116 exact boundary (AC1): the same track's
    // encoded length N is admitted at N and refused at
    // N-1 by load, publish and store (miss here; the hit
    // case is `store_track_byte_limit_refuses_hit_and_miss_
    // preserving_state`). Resident capacity is ample
    // throughout so only the byte cap can refuse, and
    // every refusal preserves published artifacts (AC2).
    let n = track.to_bytes().len();
    let exact = BakeLimits {
        max_track_bytes: n,
        ..Default::default()
    };
    let one_short = BakeLimits {
        max_track_bytes: n - 1,
        ..Default::default()
    };
    // Load: bytes and file agree at the boundary.
    assert_eq!(
        MotionTrack::from_bytes(&track.to_bytes(), &exact).unwrap(),
        track
    );
    assert_eq!(
        MotionTrack::from_bytes(&track.to_bytes(), &one_short)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED
    );
    assert_eq!(MotionTrack::load(&dest, &exact).unwrap(), track);
    let dest_bytes = std::fs::read(&dest).unwrap();
    assert_eq!(
        MotionTrack::load(&dest, &one_short).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED
    );
    assert_eq!(
        std::fs::read(&dest).unwrap(),
        dest_bytes,
        "a refused load preserves the published artifact"
    );
    // Publish: fresh destination refused at N-1 (absent),
    // admitted at N; over-limit retry on the occupied
    // destination preserves it byte-identically.
    let dest_exact = dir.join("exact.json");
    assert_eq!(
        track
            .publish_with_limits(&dest_exact, &one_short)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED
    );
    assert!(!dest_exact.exists());
    track.publish_with_limits(&dest_exact, &exact).unwrap();
    assert_eq!(std::fs::read(&dest_exact).unwrap(), track.to_bytes());
    assert_eq!(
        track
            .publish_with_limits(&dest_exact, &one_short)
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED
    );
    assert_eq!(std::fs::read(&dest_exact).unwrap(), track.to_bytes());
    // Store miss at N-1: refused into an empty store with
    // resident headroom; at N admitted.
    let mut miss_store = MotionTrackStore::new(4);
    let err = miss_store
        .insert_with_limits(track.clone(), &one_short)
        .unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_eq!(err.path.as_deref(), Some("track.bytes"), "{err}");
    assert!(miss_store.is_empty());
    assert_eq!(miss_store.resident_bytes(), 0);
    miss_store
        .insert_with_limits(track.clone(), &exact)
        .unwrap();
    assert_eq!(miss_store.len(), 1);
    // SAI-109 rewrite: a resealed semantically invalid
    // track (bad quaternion norm, shape within the
    // defaults) can no longer exist as a `MotionTrack`
    // value, so publish/insert can never receive one —
    // the case that used to be refused at
    // publish/insert is now refused at the `from_bytes`
    // frontier, as INVALID_TRACK, before any track
    // value exists. Nothing is published or stored.
    let bad_bytes = mutated_resealed_bytes(&track, |value| {
        value["samples"][0]["bodies"][0]["rotation"] =
            serde_json::json!(["0.0", "0.0", "0.0", "0.0"]);
    });
    assert_eq!(
        MotionTrack::from_bytes(&bad_bytes, &BakeLimits::default())
            .unwrap_err()
            .code,
        INVALID_TRACK
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_track_byte_limit_refuses_hit_and_miss_preserving_state() {
    // SAI-116 AC1/AC2: the serialized byte cap binds on
    // store hits exactly as on misses, checked before the
    // hit, budget and eviction logic; a refusal preserves
    // entries, FIFO order and resident charge, and the
    // byte cap stays independent from the resident budget.
    // Resident capacity is ample unless stated otherwise,
    // so only the byte cap can refuse.
    let a = directed_track(10);
    let b = directed_track(11);
    let c = directed_track(12);
    let (key_a, key_b, key_c) = (
        a.header().input_digest.clone(),
        b.header().input_digest.clone(),
        c.header().input_digest.clone(),
    );
    let exact_a = BakeLimits {
        max_track_bytes: a.to_bytes().len(),
        ..Default::default()
    };
    let short_a = BakeLimits {
        max_track_bytes: a.to_bytes().len() - 1,
        ..Default::default()
    };
    let short_c = BakeLimits {
        max_track_bytes: c.to_bytes().len() - 1,
        ..Default::default()
    };
    let mut store = MotionTrackStore::new(8);
    store.insert(a.clone()).unwrap();
    store.insert(b.clone()).unwrap();
    let charge_ab = store.resident_bytes();
    assert_eq!(charge_ab, charge(&a) + charge(&b));
    // Hit admitted at exactly N: same key, no growth and
    // no charge (ordinary insert() hits the same way).
    assert_eq!(
        store.insert_with_limits(a.clone(), &exact_a).unwrap(),
        key_a
    );
    assert_eq!(store.insert(a.clone()).unwrap(), key_a);
    assert_eq!(store.len(), 2);
    assert_eq!(store.resident_bytes(), charge_ab);
    assert_eq!(store.get_by_input(&key_a).unwrap(), &a);
    // Hit refused at N-1: the stored entry, its charge and
    // the other entry are preserved untouched.
    let err = store.insert_with_limits(a.clone(), &short_a).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_eq!(err.path.as_deref(), Some("track.bytes"), "{err}");
    assert_eq!(store.len(), 2);
    assert_eq!(store.resident_bytes(), charge_ab);
    assert_eq!(store.get_by_input(&key_a).unwrap(), &a);
    assert_eq!(store.get_by_input(&key_b).unwrap(), &b);
    // Miss refused at its own N-1: nothing stored, nothing
    // evicted, charge unchanged.
    let err = store.insert_with_limits(c.clone(), &short_c).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_eq!(err.path.as_deref(), Some("track.bytes"), "{err}");
    assert_eq!(store.len(), 2);
    assert_eq!(store.resident_bytes(), charge_ab);
    assert!(store.get_by_input(&key_c).is_none());
    // FIFO order survived both refusals: in a 3-slot store
    // the refused hit on `a` does not refresh it, so
    // admitting `c` and then `d` evicts `a` (still oldest)
    // and keeps `b`, `c`, `d`.
    let d = directed_track(13);
    let key_d = d.header().input_digest.clone();
    let mut fifo = MotionTrackStore::new(3);
    fifo.insert(a.clone()).unwrap();
    fifo.insert(b.clone()).unwrap();
    assert!(fifo.insert_with_limits(a.clone(), &short_a).is_err());
    assert!(fifo.insert_with_limits(c.clone(), &short_c).is_err());
    assert_eq!(fifo.resident_bytes(), charge(&a) + charge(&b));
    fifo.insert(c.clone()).unwrap();
    fifo.insert(d.clone()).unwrap();
    assert_eq!(fifo.len(), 3);
    assert!(
        fifo.get_by_input(&key_a).is_none(),
        "a is still oldest after the refusals"
    );
    assert_eq!(fifo.get_by_input(&key_b).unwrap(), &b);
    assert_eq!(fifo.get_by_input(&key_c).unwrap(), &c);
    assert_eq!(fifo.get_by_input(&key_d).unwrap(), &d);
    assert_eq!(fifo.resident_bytes(), charge(&b) + charge(&c) + charge(&d));
    // Independence (AC2): the byte cap refuses even with
    // an unlimited resident budget, and the resident
    // budget still refuses — with its own distinct code —
    // under a generous byte cap.
    let mut huge_resident = MotionTrackStore::with_byte_budget(4, usize::MAX);
    let err = huge_resident
        .insert_with_limits(a.clone(), &short_a)
        .unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert!(huge_resident.is_empty());
    let mut tiny_resident = MotionTrackStore::with_byte_budget(4, 1);
    let err = tiny_resident
        .insert_with_limits(a.clone(), &exact_a)
        .unwrap_err();
    assert_eq!(err.code, TRACK_STORE_BYTE_BUDGET_EXCEEDED, "{err}");
    assert!(tiny_resident.is_empty());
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
    // SAI-109 rewrite: JSON-level tamper + reseal.
    let near_base = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let near_bytes = mutated_resealed_bytes(&near_base, |value| {
        value["samples"][0]["bodies"][0]["rotation"] =
            serde_json::json!(["1.0005", "0.0", "0.0", "0.0"]);
    });
    let loaded = MotionTrack::from_bytes(&near_bytes, &BakeLimits::default()).unwrap();
    assert_eq!(
        loaded.samples()[0].bodies[0].rotation,
        [1.0005, 0.0, 0.0, 0.0]
    );
    // Norm 1.01 is outside it and refuses.
    let far_bytes = mutated_resealed_bytes(&near_base, |value| {
        value["samples"][0]["bodies"][0]["rotation"] =
            serde_json::json!(["1.01", "0.0", "0.0", "0.0"]);
    });
    assert_eq!(
        MotionTrack::from_bytes(&far_bytes, &BakeLimits::default())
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
    assert_eq!(a.samples(), b.samples());
}

// ---------------------------------------------------------------------
// SAI-100: MotionTrackStore resident-byte budget.

/// Directed track of `steps` steps on the 2-body chain
/// fixture (61–91 sample shapes are the SAI-089/090
/// representative sizes; varying `steps` varies both the
/// input digest and the charge).
fn directed_track(steps: u64) -> MotionTrack {
    bake_directed(&directed_request(steps), &BakeLimits::default()).unwrap()
}

fn charge(track: &MotionTrack) -> usize {
    MotionTrackStore::resident_charge(track)
}

#[test]
fn estimated_resident_bytes_matches_documented_formula() {
    let track = directed_track(60);
    // Independent recomputation of the documented lean
    // formula from the public shape of the track.
    let mut expected = std::mem::size_of::<MotionTrack>();
    let header = track.header();
    for text in [
        &header.solver_version,
        &header.source_revision,
        &header.rig_collider_digest,
        &header.input_digest,
        &header.content_digest,
        &header.units,
    ] {
        expected += text.len();
    }
    expected += header
        .directed_clip_fingerprint
        .as_ref()
        .map(|s| s.len())
        .unwrap_or(0);
    expected += header
        .physics_settings
        .as_ref()
        .map(|s| s.modality.len())
        .unwrap_or(0);
    expected += header.body_ids.len() * std::mem::size_of::<String>()
        + header.body_ids.iter().map(|s| s.len()).sum::<usize>();
    expected += std::mem::size_of_val(track.samples());
    for sample in track.samples() {
        expected += sample.bodies.len() * std::mem::size_of::<SampledBody>()
            + sample.bodies.iter().map(|b| b.body.0.len()).sum::<usize>();
    }
    assert_eq!(track.estimated_resident_bytes(), expected);
    // Per-sample growth is exactly one TrackSample buffer
    // plus one SampledBody buffer and id heap per body:
    // 50 extra samples x (32 + 2 x 80 + len("b0")+len("b1")).
    let smaller = directed_track(10);
    let per_sample = std::mem::size_of::<TrackSample>()
        + 2 * std::mem::size_of::<SampledBody>()
        + "b0".len()
        + "b1".len();
    assert_eq!(
        track.estimated_resident_bytes() - smaller.estimated_resident_bytes(),
        50 * per_sample
    );
    // Store charge: saturating max(lean, serialized) plus
    // 2 x key heap plus the bookkeeping allowance; never
    // below either figure.
    let lean = track.estimated_resident_bytes();
    let serialized = track.to_bytes().len();
    let expected_charge = lean.max(serialized)
        + 2 * track.header().input_digest.len()
        + STORE_BOOKKEEPING_OVERHEAD_BYTES;
    assert_eq!(charge(&track), expected_charge);
    assert!(charge(&track) >= lean);
    assert!(charge(&track) >= serialized);
}

#[test]
fn store_byte_budget_refuses_oversized_single_track_without_evicting() {
    // SAI-100 AC1/AC2: a track whose charge alone exceeds
    // the byte budget is refused with the distinct store
    // code; the store (entries and accounting) is unchanged.
    let kept = directed_track(10);
    let kept_key = kept.header().input_digest.clone();
    let kept_charge = charge(&kept);
    let mut store = MotionTrackStore::with_byte_budget(4, kept_charge);
    store.insert(kept.clone()).unwrap();
    assert_eq!(store.resident_bytes(), kept_charge);
    let oversized = directed_track(60);
    assert!(charge(&oversized) > kept_charge);
    let err = store.insert(oversized).unwrap_err();
    assert_eq!(err.code, TRACK_STORE_BYTE_BUDGET_EXCEEDED, "{err}");
    assert_eq!(err.path.as_deref(), Some("store"));
    assert_eq!(store.len(), 1);
    assert_eq!(store.resident_bytes(), kept_charge);
    assert_eq!(store.get_by_input(&kept_key).unwrap(), &kept);
    // A zero byte budget admits nothing, with the same
    // distinct code (count capacity is nonzero here).
    let mut empty_budget = MotionTrackStore::with_byte_budget(4, 0);
    let err = empty_budget.insert(kept).unwrap_err();
    assert_eq!(err.code, TRACK_STORE_BYTE_BUDGET_EXCEEDED, "{err}");
    assert!(empty_budget.is_empty());
    assert_eq!(empty_budget.resident_bytes(), 0);
}

#[test]
fn store_byte_budget_evicts_oldest_fifo_deterministically() {
    // Budget fits exactly the two later tracks, so the
    // third admission evicts only the oldest (FIFO).
    let a = directed_track(10);
    let b = directed_track(11);
    let c = directed_track(12);
    let (key_a, key_b, key_c) = (
        a.header().input_digest.clone(),
        b.header().input_digest.clone(),
        c.header().input_digest.clone(),
    );
    assert_ne!(key_a, key_b);
    assert_ne!(key_b, key_c);
    let budget = charge(&b) + charge(&c);
    let run = |refresh_a: bool| {
        let mut store = MotionTrackStore::with_byte_budget(10, budget);
        store.insert(a.clone()).unwrap();
        store.insert(b.clone()).unwrap();
        // A re-insert hit (and any lookup) must not
        // refresh FIFO position: a is still oldest.
        if refresh_a {
            assert_eq!(store.insert(a.clone()).unwrap(), key_a);
            assert!(store.get_by_input(&key_a).is_some());
        }
        store.insert(c.clone()).unwrap();
        (store, key_a.clone(), key_b.clone(), key_c.clone())
    };
    for refresh_a in [false, true] {
        let (store, ka, kb, kc) = run(refresh_a);
        assert_eq!(store.len(), 2, "refresh_a={refresh_a}");
        assert!(store.get_by_input(&ka).is_none(), "refresh_a={refresh_a}");
        assert_eq!(store.get_by_input(&kb).unwrap(), &b);
        assert_eq!(store.get_by_input(&kc).unwrap(), &c);
        assert_eq!(store.resident_bytes(), budget, "refresh_a={refresh_a}");
    }
    // Same insertion sequence on a fresh store: identical
    // survivor set and accounting (determinism).
    let (again, ka, kb, kc) = run(false);
    assert!(again.get_by_input(&ka).is_none());
    assert!(again.get_by_input(&kb).is_some());
    assert!(again.get_by_input(&kc).is_some());
    assert_eq!(again.resident_bytes(), budget);
}

#[test]
fn store_dual_bound_count_and_bytes_bind_independently() {
    let a = directed_track(10);
    let b = directed_track(11);
    let c = directed_track(12);
    // Byte bound binds with count headroom to spare:
    // capacity 10, budget for two tracks -> len 2.
    let mut by_bytes = MotionTrackStore::with_byte_budget(10, charge(&b) + charge(&c));
    by_bytes.insert(a.clone()).unwrap();
    by_bytes.insert(b.clone()).unwrap();
    by_bytes.insert(c.clone()).unwrap();
    assert_eq!(by_bytes.len(), 2);
    assert_eq!(by_bytes.resident_bytes(), charge(&b) + charge(&c));
    assert!(by_bytes.resident_bytes() <= by_bytes.max_resident_bytes());
    // Count bound binds with byte headroom to spare:
    // capacity 2, default byte budget -> len 2.
    let mut by_count = MotionTrackStore::new(2);
    by_count.insert(a.clone()).unwrap();
    by_count.insert(b.clone()).unwrap();
    by_count.insert(c.clone()).unwrap();
    assert_eq!(by_count.len(), 2);
    assert_eq!(by_count.resident_bytes(), charge(&b) + charge(&c));
    assert!(by_count.get_by_input(&a.header().input_digest).is_none());
    assert_eq!(by_count.get_by_input(&c.header().input_digest).unwrap(), &c);
    // Both bounds at their tightest still admit one.
    let mut single = MotionTrackStore::with_byte_budget(1, charge(&a));
    single.insert(a.clone()).unwrap();
    assert_eq!(single.len(), 1);
    assert_eq!(single.resident_bytes(), charge(&a));
}

#[test]
fn store_hit_returns_identical_track_camera_only_reinsert_is_hit() {
    // SAI-100 AC2: input-digest keying unchanged — a
    // camera-only edit (source revision is provenance)
    // produces the same key, the re-insert is a hit, and
    // the originally stored track is returned identical.
    let first = directed_track(30);
    let content_before = first.content_digest().to_string();
    let resident_before = charge(&first);
    let mut camera_request = directed_request(30);
    camera_request.source_revision = "film-rev-camera-moved".to_string();
    let camera_key = directed_input_digest(&camera_request);
    assert_eq!(camera_key, first.header().input_digest);
    let camera_track = bake_directed(&camera_request, &BakeLimits::default()).unwrap();
    assert_ne!(camera_track.content_digest(), content_before);
    // SAI-116 AC3: across a source-revision-only change the
    // input key (and the physical rig digest behind it) is
    // stable, while the content seal — which covers the
    // whole header, source revision included — and with it
    // the serialized length rotate. Only the input key is
    // the reuse identity; `source_revision` never rotates it.
    assert_eq!(
        camera_track.header().rig_collider_digest,
        first.header().rig_collider_digest
    );
    assert_ne!(
        camera_track.to_bytes().len(),
        first.to_bytes().len(),
        "a longer source revision lengthens the sealed document"
    );
    // Byte budget fits exactly one such track; the hit
    // must not grow, charge, evict or replace anything.
    let mut store = MotionTrackStore::with_byte_budget(4, resident_before);
    store.insert(first.clone()).unwrap();
    assert_eq!(store.insert(camera_track).unwrap(), camera_key);
    assert_eq!(store.len(), 1);
    assert_eq!(store.resident_bytes(), resident_before);
    let hit = store.get_by_input(&camera_key).unwrap();
    assert_eq!(hit.content_digest(), content_before);
    assert_eq!(hit, &first);
    // Physical change still misses.
    assert!(
        store
            .get_by_input(&directed_input_digest(&directed_request(31)))
            .is_none()
    );
}

#[test]
fn store_budget_composes_with_bake_limits_ingress_first() {
    // SAI-100 AC1: BakeLimits ingress (SAI-097) and the
    // store byte budget are distinct, ordered bounds.
    // A track inside BakeLimits is refused by the store
    // budget with its own code; a track outside both is
    // refused at ingress first, also evicting nothing.
    let track = directed_track(10);
    let mut store = MotionTrackStore::with_byte_budget(4, 1);
    let err = store
        .insert_with_limits(track.clone(), &BakeLimits::default())
        .unwrap_err();
    assert_eq!(err.code, TRACK_STORE_BYTE_BUDGET_EXCEEDED, "{err}");
    assert!(store.is_empty());
    let tight_bodies = BakeLimits {
        max_bodies: 1,
        ..Default::default()
    };
    let err = store.insert_with_limits(track, &tight_bodies).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_ne!(err.code, TRACK_STORE_BYTE_BUDGET_EXCEEDED);
    assert!(store.is_empty());
    assert_eq!(store.resident_bytes(), 0);
}

#[test]
fn store_accounting_overflow_hostiles_refuse_without_wrap() {
    // The accounting primitives saturate: huge operands
    // stick at usize::MAX instead of wrapping small.
    assert_eq!(sat_add(usize::MAX, 1), usize::MAX);
    assert_eq!(sat_add(usize::MAX, usize::MAX), usize::MAX);
    assert_eq!(sat_mul(usize::MAX, 80), usize::MAX);
    assert_eq!(sat_mul(2, usize::MAX), usize::MAX);
    assert_eq!(sat_mul(usize::MAX, 0), 0);
    // A hostile declared shape (u64::MAX steps/samples)
    // saturates into the SAI-097 ingress refusal — never
    // wraps into admission — and causes no eviction or
    // accounting drift.
    // SAI-109 rewrite: the hostile header can no longer
    // be carried by a `MotionTrack` value, so it cannot
    // reach the store at all; the refusal now happens
    // at the `from_bytes` frontier (default limits:
    // BAKE_LIMIT_EXCEEDED, the same code the pre-SAI-109
    // insert paths reported), and the store accounting
    // assertions below hold unchanged because no hostile
    // admission — let alone eviction — can occur.
    let kept = directed_track(10);
    let kept_key = kept.header().input_digest.clone();
    let hostile_bytes = mutated_resealed_bytes(&kept, |value| {
        value["header"]["steps_taken"] = serde_json::json!(u64::MAX);
        value["header"]["sample_count"] = serde_json::json!(u64::MAX);
        value["header"]["input_digest"] = serde_json::json!("f".repeat(64));
    });
    assert_eq!(
        MotionTrack::from_bytes(&hostile_bytes, &BakeLimits::default())
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED,
        "default-limit frontier refuses the hostile declared shape"
    );
    let mut store = MotionTrackStore::with_default_capacity();
    store.insert(kept.clone()).unwrap();
    let before = store.resident_bytes();
    assert_eq!(store.len(), 1);
    assert_eq!(store.resident_bytes(), before);
    assert_eq!(store.get_by_input(&kept_key).unwrap(), &kept);
    // A usize::MAX budget configuration is exact, not
    // wrapping: charges sum precisely and nothing is
    // refused on bytes.
    let a = directed_track(10);
    let b = directed_track(11);
    let mut unbounded = MotionTrackStore::with_byte_budget(4, usize::MAX);
    unbounded.insert(a.clone()).unwrap();
    unbounded.insert(b.clone()).unwrap();
    assert_eq!(unbounded.resident_bytes(), charge(&a) + charge(&b));
    assert_eq!(unbounded.len(), 2);
}

#[test]
fn store_default_limits_and_zero_bounds() {
    let store = MotionTrackStore::with_default_capacity();
    assert_eq!(store.capacity(), DEFAULT_MAX_TRACKS);
    assert_eq!(store.max_resident_bytes(), DEFAULT_MAX_STORE_RESIDENT_BYTES);
    assert_eq!(
        store.limits(),
        MotionTrackStoreLimits {
            max_tracks: DEFAULT_MAX_TRACKS,
            max_resident_bytes: DEFAULT_MAX_STORE_RESIDENT_BYTES,
        }
    );
    assert_eq!(MotionTrackStore::new(3).limits().max_tracks, 3);
    assert_eq!(
        MotionTrackStore::new(3).max_resident_bytes(),
        DEFAULT_MAX_STORE_RESIDENT_BYTES
    );
    assert_eq!(
        DEFAULT_MAX_STORE_RESIDENT_BYTES,
        2 * DEFAULT_MAX_TRACK_BYTES
    );
    // Zero count capacity refuses (legacy code) even with
    // byte headroom; the derived Default store is the
    // deny-all configuration in both bounds.
    let track = directed_track(10);
    let mut zero_count = MotionTrackStore::new(0);
    assert_eq!(
        zero_count.insert(track.clone()).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED
    );
    assert!(zero_count.is_empty());
    let mut defaulted = MotionTrackStore::default();
    assert_eq!(defaulted.capacity(), 0);
    assert_eq!(defaulted.max_resident_bytes(), 0);
    assert_eq!(
        defaulted.insert(track).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED
    );
    assert_eq!(defaulted.resident_bytes(), 0);
}

#[test]
fn publish_then_evict_then_load_still_works() {
    // SAI-100 AC2: eviction touches only the in-memory
    // cache. A track published before eviction still
    // loads from disk afterwards, byte-identical.
    let published = directed_track(10);
    let dir = std::env::temp_dir().join(format!("sai100-evict-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("published.json");
    published.publish(&dest).unwrap();
    let b = directed_track(11);
    let c = directed_track(12);
    let budget = charge(&b) + charge(&c);
    let mut store = MotionTrackStore::with_byte_budget(10, budget);
    store.insert(published.clone()).unwrap();
    store.insert(b).unwrap();
    store.insert(c).unwrap();
    assert!(
        store
            .get_by_input(&published.header().input_digest)
            .is_none()
    );
    assert_eq!(
        MotionTrack::load(&dest, &BakeLimits::default()).unwrap(),
        published
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn store_budget_measurement_report() {
    // SAI-100 AC3 measurement (printed; run with
    // --nocapture). Representative directed shapes from
    // the committed fixtures live at 61-91 samples x 2-3
    // bodies; the 3600-step row is the default step cap.
    // Peak RSS of this harness is measured externally
    // with /usr/bin/time -v on the test binary (no
    // allocation-counting harness exists in the repo).
    println!(
        "sai100 sizes: MotionTrack={} TrackSample={} SampledBody={}",
        std::mem::size_of::<MotionTrack>(),
        std::mem::size_of::<TrackSample>(),
        std::mem::size_of::<SampledBody>()
    );
    let mut rows: Vec<(u64, MotionTrack)> = Vec::new();
    for steps in [10u64, 60, 72, 600, 3600] {
        let track = directed_track(steps);
        let serialized = track.to_bytes().len();
        let lean = track.estimated_resident_bytes();
        println!(
            "sai100 steps={steps} samples={} bodies={} serialized={serialized} lean={lean} charge={} lean/serialized={:.3}",
            track.samples().len(),
            track.header().body_ids.len(),
            charge(&track),
            lean as f64 / serialized as f64
        );
        rows.push((steps, track));
    }
    // Cache behavior at the default budget with realistic
    // tracks: 64 distinct ~60-step tracks fill the count
    // bound (64) at a small fraction of the byte budget.
    let mut store = MotionTrackStore::with_default_capacity();
    let mut expected_resident = 0usize;
    for offset in 0..64u64 {
        let track = directed_track(60 + offset);
        expected_resident += charge(&track);
        store.insert(track).unwrap();
    }
    println!(
        "sai100 default_store: len={} resident={} budget={} resident/budget={:.4}",
        store.len(),
        store.resident_bytes(),
        store.max_resident_bytes(),
        store.resident_bytes() as f64 / store.max_resident_bytes() as f64
    );
    assert_eq!(store.len(), DEFAULT_MAX_TRACKS);
    assert_eq!(store.resident_bytes(), expected_resident);
    assert!(store.resident_bytes() < store.max_resident_bytes() / 8);
    // Hit/miss/insert costs against bake cost.
    for &(steps, ref track) in rows.iter().filter(|&&(s, _)| s == 60 || s == 3600) {
        let request = directed_request(steps);
        let digest = directed_input_digest(&request);
        let t0 = std::time::Instant::now();
        let _rebaked = bake_directed(&request, &BakeLimits::default()).unwrap();
        let bake_us = t0.elapsed().as_micros();
        let mut timed = MotionTrackStore::with_default_capacity();
        let t0 = std::time::Instant::now();
        timed.insert(track.clone()).unwrap();
        let insert_us = t0.elapsed().as_micros();
        let t0 = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..1000 {
            hits += usize::from(timed.get_by_input(&digest).is_some());
        }
        let hit_us = t0.elapsed().as_micros();
        let t0 = std::time::Instant::now();
        let mut misses = 0usize;
        for _ in 0..1000 {
            misses += usize::from(timed.get_by_input("no-such-input").is_some());
        }
        let miss_us = t0.elapsed().as_micros();
        println!(
            "sai100 timing steps={steps} bake_us={bake_us} insert_us={insert_us} hit1000_us={hit_us} miss1000_us={miss_us}"
        );
        assert_eq!(hits, 1000);
        assert_eq!(misses, 0);
    }
}

// ---------------------------------------------------------------------
// SAI-103: canonical sealing owned by MotionTrack, and
// safe default limits on the ordinary publish/insert APIs.

#[test]
fn sealed_constructor_reproduces_bake_seal_and_refuses_bad_body_order() {
    // The canonical constructor is the one sealing path:
    // resealing a freshly baked track's own header shell
    // and samples reproduces the identical track, digests
    // included.
    let track = bake_directed(&directed_request(10), &BakeLimits::default()).unwrap();
    let mut shell = track.header().clone();
    shell.content_digest = String::new();
    shell.sample_count = 0;
    shell.steps_taken = 0;
    let resealed = MotionTrack::sealed(shell, track.samples().to_vec()).unwrap();
    assert_eq!(resealed, track);
    assert_eq!(resealed.content_digest(), track.content_digest());
    // A sample whose bodies are not in declared order is
    // refused before any seal is stamped.
    let mut swapped = track.samples().to_vec();
    swapped[0].bodies.swap(0, 1);
    let mut shell = track.header().clone();
    shell.content_digest = String::new();
    let err = MotionTrack::sealed(shell, swapped).unwrap_err();
    assert_eq!(err.code, CORRUPT_TRACK, "{err}");
    assert_eq!(err.path.as_deref(), Some("samples[0]"), "{err}");
}

#[test]
fn ordinary_publish_and_insert_apply_default_limits() {
    // SAI-103 AC2 (H08): a semantically valid, correctly
    // sealed track one step over the default step cap —
    // baked under explicit generous limits — must be
    // refused by the ordinary publish()/insert() with
    // BAKE_LIMIT_EXCEEDED, exactly as a consumer loading
    // it under the defaults refuses it. Before SAI-103
    // both ordinary routes published/stored it.
    let generous = BakeLimits {
        max_steps: DEFAULT_MAX_BAKE_STEPS + 1,
        ..BakeLimits::default()
    };
    let oversized =
        bake_directed(&directed_request(DEFAULT_MAX_BAKE_STEPS + 1), &generous).unwrap();
    oversized.validate().unwrap();
    assert_eq!(oversized.header().steps_taken, DEFAULT_MAX_BAKE_STEPS + 1);
    // The consumer under defaults refuses it at ingress.
    assert_eq!(
        MotionTrack::from_bytes(&oversized.to_bytes(), &BakeLimits::default())
            .unwrap_err()
            .code,
        BAKE_LIMIT_EXCEEDED,
        "default ingress refuses the oversized track"
    );
    let dir = std::env::temp_dir().join(format!("sai103-default-limits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Ordinary publish: refused, nothing written.
    let dest = dir.join("oversized.json");
    assert_eq!(
        oversized.publish(&dest).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED,
        "ordinary publish applies the default caps"
    );
    assert!(!dest.exists());
    // Ordinary insert: refused, nothing stored.
    let mut store = MotionTrackStore::with_default_capacity();
    assert_eq!(
        store.insert(oversized.clone()).unwrap_err().code,
        BAKE_LIMIT_EXCEEDED,
        "ordinary insert applies the default caps"
    );
    assert!(store.is_empty());
    assert_eq!(store.resident_bytes(), 0);
    // The explicit custom route still admits it: the
    // generous limits publish and load it unchanged.
    oversized.publish_with_limits(&dest, &generous).unwrap();
    assert_eq!(MotionTrack::load(&dest, &generous).unwrap(), oversized);
    let mut generous_store = MotionTrackStore::with_default_capacity();
    generous_store
        .insert_with_limits(oversized.clone(), &generous)
        .unwrap();
    assert_eq!(generous_store.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stitch_produced_track_loads_and_validates_via_canonical_path() {
    // SAI-103 AC1 (H09): the transition stitcher delivers
    // its header shell and samples to MotionTrack::sealed;
    // the produced track therefore passes validate() and
    // reloads through from_bytes/load unchanged, and the
    // tamper taxonomy is preserved on the stitched track
    // (unsealed alteration -> CORRUPT_TRACK).
    use crate::motion::transition::{IntervalSpec, TransitionSpec, resolve_transition};

    fn pose_at(degrees: f32) -> Pose {
        Pose::rest().with_angle("j1", Radian::from_degrees(degrees))
    }
    // Sweep 0 -> 40 degrees by 0.5 s, then hold: the end
    // velocity is zero, and the hold interval starts
    // exactly at the outgoing end pose.
    let sweep_hold = ClipDef {
        version: 1,
        id: ClipId::new("sai103-sweep-hold"),
        description: String::new(),
        duration: 1.0,
        loop_mode: LoopMode::Once,
        root_motion: RootMotionPolicy::External,
        keyframes: vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(0.5, pose_at(40.0)),
            Keyframe::new(1.0, pose_at(40.0)),
        ],
    };
    let hold40 = ClipDef {
        version: 1,
        id: ClipId::new("sai103-hold40"),
        description: String::new(),
        duration: 0.5,
        loop_mode: LoopMode::Once,
        root_motion: RootMotionPolicy::External,
        keyframes: vec![
            Keyframe::new(0.0, pose_at(40.0)),
            Keyframe::new(0.5, pose_at(40.0)),
        ],
    };
    let first = DirectedBakeRequest::new("film-rev-base", chain_rig(), sweep_hold, 1.0 / 60.0, 60);
    let second = DirectedBakeRequest::new("film-rev-base", chain_rig(), hold40, 1.0 / 60.0, 30);
    let spec = TransitionSpec::new(
        "film-rev-base",
        vec![
            IntervalSpec::kinematic(first),
            IntervalSpec::kinematic(second),
        ],
        1.0 / 60.0,
    );
    let resolved = resolve_transition(&spec, &BakeLimits::default()).unwrap();
    let track = resolved.track;
    assert_eq!(track.sample_count(), 91);
    track.validate().unwrap();
    track.validate_with_limits(&BakeLimits::default()).unwrap();
    // Canonical read-back: bytes and publication round-trip
    // with digests preserved.
    let content_before = track.content_digest().to_string();
    let reloaded = MotionTrack::from_bytes(&track.to_bytes(), &BakeLimits::default()).unwrap();
    assert_eq!(reloaded, track);
    assert_eq!(reloaded.content_digest(), content_before);
    let dir = std::env::temp_dir().join(format!("sai103-stitch-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("stitched.json");
    track.publish(&dest).unwrap();
    assert_eq!(
        MotionTrack::load(&dest, &BakeLimits::default()).unwrap(),
        track
    );
    let _ = std::fs::remove_dir_all(&dir);
    // Unsealed alteration of the stitched track is an
    // integrity failure, not a silent near-miss.
    // SAI-109 rewrite: JSON-level tamper, seal left stale.
    let tampered = mutated_bytes(&track, |value| {
        // Exact-float fields serialize as strings.
        let current: f32 = value["samples"][1]["bodies"][0]["translation"][0]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        value["samples"][1]["bodies"][0]["translation"][0] =
            serde_json::json!((current + 1.0).to_string());
    });
    assert_eq!(
        MotionTrack::from_bytes(&tampered, &BakeLimits::default())
            .unwrap_err()
            .code,
        CORRUPT_TRACK
    );
}

// ---------------------------------------------------------------------
// SAI-104: bounded serialization on the publish path. A track
// over `max_track_bytes` must abort the serialization at the
// budget — never materializing the oversized document — and
// leave no artifact behind; a track within budget publishes
// bytes identical to `to_bytes`.

/// A valid sealed track of the given shape with identity
/// rotations and times exactly on the declared clock: the
/// large-track fixture for bounded-serialization tests,
/// whose serialized size grows past any budget the test
/// chooses by construction (body-samples × ~155 bytes).
fn synthetic_track(sample_count: usize, body_count: usize) -> MotionTrack {
    let body_ids: Vec<String> = (0..body_count).map(|i| format!("body-{i:03}")).collect();
    let dt = 1.0f32 / 60.0;
    let header = TrackHeader {
        version: TRACK_VERSION,
        generator_version: GENERATOR_VERSION,
        solver_version: DIRECTED_SOLVER_VERSION.to_string(),
        source_kind: TrackSourceKind::Directed,
        source_revision: "sai104-synthetic".to_string(),
        rig_collider_digest: "0".repeat(64),
        input_digest: "1".repeat(64),
        content_digest: String::new(),
        determinism_class: DeterminismClass::SamePlatformBitIdentical,
        cross_platform_tolerance: DIRECTED_CROSS_PLATFORM_TOLERANCE,
        units: TRACK_UNITS.to_string(),
        dt_secs: dt,
        world_origin: 0,
        body_ids: body_ids.clone(),
        sample_count: 0,
        steps_taken: 0,
        physics_settings: None,
        directed_clip_fingerprint: None,
    };
    let samples: Vec<TrackSample> = (0..sample_count)
        .map(|s| TrackSample {
            time_seconds: s as f64 * f64::from(dt),
            bodies: body_ids
                .iter()
                .enumerate()
                .map(|(b, id)| SampledBody {
                    body: BodyIdText(id.clone()),
                    translation: [
                        s as f32 * 0.001 + b as f32 * 0.01,
                        1.5 + (s % 7) as f32 * 0.001,
                        -0.25 * b as f32,
                    ],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    linear_velocity: [0.0, 0.0, 0.0],
                    angular_velocity: [0.0, 0.0, 0.0],
                })
                .collect(),
        })
        .collect();
    MotionTrack::sealed(header, samples).unwrap()
}

#[test]
fn bounded_writer_aborts_at_budget_without_materializing_more() {
    // SAI-104 AC1: the counting writer refuses the write that
    // crosses the budget, so the sink holds at most the
    // budget — with zero slack — however large the document
    // behind it is. The instrumented sink here is a Vec the
    // writer accepted bytes into: its length is the counted
    // materialization.
    let track = synthetic_track(40, 6);
    let full = track.to_bytes();
    let budget = full.len() / 2;
    assert!(budget > 0 && budget < full.len());
    let mut bounded = BoundedWriter::new(Vec::new(), budget);
    let err = serde_json::to_writer(&mut bounded, &track).unwrap_err();
    assert!(bounded.exceeded());
    assert!(
        err.is_io(),
        "budget refusal surfaces as sink I/O error: {err}"
    );
    assert_eq!(
        bounded.written(),
        budget,
        "abort point is exact (zero slack)"
    );
    assert_eq!(
        bounded.inner.len(),
        budget,
        "sink never held more than the budget"
    );
    // Exact fit succeeds and is byte-identical to `to_bytes`;
    // one byte short aborts at the budget.
    let mut exact = BoundedWriter::new(Vec::new(), full.len());
    serde_json::to_writer(&mut exact, &track).unwrap();
    assert!(!exact.exceeded());
    assert_eq!(exact.inner, full);
    let mut short = BoundedWriter::new(Vec::new(), full.len() - 1);
    assert!(serde_json::to_writer(&mut short, &track).is_err());
    assert!(short.exceeded());
    assert_eq!(short.written(), full.len() - 1);
    assert_eq!(short.inner.len(), full.len() - 1);
    // The no-materialization length counter agrees with
    // `to_bytes().len()` (the store charge uses it).
    assert_eq!(track.serialized_len(), full.len());
    assert_eq!(
        MotionTrackStore::resident_charge(&track),
        track
            .estimated_resident_bytes()
            .max(full.len())
            .saturating_add(2 * track.header().input_digest.len())
            .saturating_add(STORE_BOOKKEEPING_OVERHEAD_BYTES)
    );
}

#[test]
fn publish_over_byte_budget_aborts_atomically() {
    // SAI-104 AC1+AC2: publish over the byte budget aborts
    // mid-stream with BAKE_LIMIT_EXCEEDED and leaves nothing
    // behind — no destination, no temporary — whether the
    // destination was absent or already held a track (which
    // stays byte-identical). Success stays byte-identical
    // to `to_bytes`.
    let track = synthetic_track(60, 8);
    let full_len = track.to_bytes().len();
    let dir = std::env::temp_dir().join(format!("sai104-publish-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("track.json");
    let one_short = BakeLimits {
        max_track_bytes: full_len - 1,
        ..BakeLimits::default()
    };
    let err = track.publish_with_limits(&dest, &one_short).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert!(
        err.message.contains(&format!("{} bytes", full_len - 1)),
        "refusal names the budget: {err}"
    );
    assert!(!dest.exists(), "aborted publish creates no destination");
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        0,
        "aborted publish leaves no temporary behind"
    );
    // Exact fit publishes; bytes are the canonical document.
    let exact = BakeLimits {
        max_track_bytes: full_len,
        ..BakeLimits::default()
    };
    track.publish_with_limits(&dest, &exact).unwrap();
    let published = std::fs::read(&dest).unwrap();
    assert_eq!(published, track.to_bytes());
    assert_eq!(published, serde_json::to_vec(&track).unwrap());
    // Over-budget retry against the occupied destination:
    // the budget refusal fires (before the already-exists
    // link step) and the existing track is untouched.
    let err = track.publish_with_limits(&dest, &one_short).unwrap_err();
    assert_eq!(err.code, BAKE_LIMIT_EXCEEDED, "{err}");
    assert_eq!(std::fs::read(&dest).unwrap(), published);
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "only the published track remains; no temporary leftovers"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ordinary_publish_aborts_past_default_byte_cap() {
    // SAI-104 AC1: the ordinary `publish()` (default limits,
    // SAI-103) shares the bounded path: a track within the
    // default shape caps but over the default 32 MiB byte
    // cap is refused with BAKE_LIMIT_EXCEEDED, nothing is
    // written, and the explicit generous route still
    // publishes it unchanged.
    let track = synthetic_track(1000, 220);
    assert!(
        track.serialized_len() > DEFAULT_MAX_TRACK_BYTES,
        "fixture exceeds the default byte cap by construction"
    );
    let dir = std::env::temp_dir().join(format!("sai104-default-bytes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("big.json");
    assert_eq!(track.publish(&dest).unwrap_err().code, BAKE_LIMIT_EXCEEDED);
    assert!(!dest.exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let generous = BakeLimits {
        max_track_bytes: DEFAULT_MAX_TRACK_BYTES + 16 * 1024 * 1024,
        ..BakeLimits::default()
    };
    track.publish_with_limits(&dest, &generous).unwrap();
    assert_eq!(MotionTrack::load(&dest, &generous).unwrap(), track);
    assert_eq!(std::fs::read(&dest).unwrap(), track.to_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// SAI-109: private fields + streaming content digest. The
// golden digests below were captured from the pre-SAI-109
// `serde_json::to_vec` implementation on these exact
// fixtures; the streaming hasher must reproduce them
// byte-identically (serialized format unchanged).

#[test]
fn content_digest_matches_pre_streaming_golden_values() {
    // Directed fixture shapes (SAI-089/090 family).
    for (steps, golden) in [
        (
            10u64,
            "a57bf079b581bbc67a959890280f4d37d3a0158a521ba023d23faf8996ffd7fa",
        ),
        (
            30,
            "014eb0ee83360fd8370780ff9e933ebda8f0c8902780256e301ebca59bb2d3d1",
        ),
        (
            60,
            "5e8626c0b83c496dc23f88375a1762a794969575cba611244ca1bf0b2c726389",
        ),
        (
            90,
            "14a15e543cfc49f9e8212f22b86572440dbdd0044fd5cd2a2815cdcd30ae432d",
        ),
    ] {
        let track = bake_directed(&directed_request(steps), &BakeLimits::default()).unwrap();
        assert_eq!(track.content_digest(), golden, "directed steps={steps}");
        // Round-trip through the frontier preserves it.
        let reloaded = MotionTrack::from_bytes(&track.to_bytes(), &BakeLimits::default()).unwrap();
        assert_eq!(
            reloaded.content_digest(),
            golden,
            "round-trip steps={steps}"
        );
    }
    // Synthetic sealed shape.
    let synthetic = synthetic_track(11, 2);
    assert_eq!(
        synthetic.content_digest(),
        "cd355408e421d4cb0576f11ae0be500fc8991689807ac1f22cd96369528b77b4"
    );
}

#[test]
fn streaming_digest_equals_legacy_materialized_digest() {
    // Independent recomputation with the pre-SAI-109
    // recipe (materialize the whole ContentView JSON,
    // then hash_document_revision) must equal the
    // streaming seal on every shape tried.
    for track in [
        bake_directed(&directed_request(60), &BakeLimits::default()).unwrap(),
        synthetic_track(40, 6),
        synthetic_track(11, 2),
    ] {
        let mut sealed = track.header().clone();
        sealed.content_digest = String::new();
        let bytes = serde_json::to_vec(&ContentView {
            header: &sealed,
            samples: track.samples(),
        })
        .unwrap();
        let legacy = crate::planner::hash_document_revision(CONTENT_DIGEST_DOMAIN, &bytes);
        assert_eq!(legacy, track.content_digest());
    }
}

/// Counting layer over [`HashWriter`]: records how many
/// writes the serializer makes and the largest single
/// write, proving the hasher is fed incrementally.
struct CountingHashWriter<'a> {
    inner: HashWriter<'a>,
    writes: usize,
    total: usize,
    max_write: usize,
}

impl std::io::Write for CountingHashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writes += 1;
        self.total += buf.len();
        self.max_write = self.max_write.max(buf.len());
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[test]
fn content_digest_streams_without_materializing_the_document() {
    // SAI-109 AC2: the digest path feeds the hasher in
    // serializer-sized pieces — many writes, none of
    // them the whole document — and lands on the same
    // digest as the one-shot recipe.
    let track = synthetic_track(100, 8);
    let mut sealed = track.header().clone();
    sealed.content_digest = String::new();
    let mut hasher = blake3::Hasher::new();
    hasher.update(CONTENT_DIGEST_DOMAIN);
    hasher.update(&crate::planner::DOCUMENT_REVISION_VERSION.to_le_bytes());
    let doc_len = {
        let bytes = serde_json::to_vec(&ContentView {
            header: &sealed,
            samples: track.samples(),
        })
        .unwrap();
        bytes.len()
    };
    let (writes, total, max_write) = {
        let mut counting = CountingHashWriter {
            inner: HashWriter::new(&mut hasher),
            writes: 0,
            total: 0,
            max_write: 0,
        };
        serde_json::to_writer(
            &mut counting,
            &ContentView {
                header: &sealed,
                samples: track.samples(),
            },
        )
        .unwrap();
        std::io::Write::flush(&mut counting).unwrap();
        (counting.writes, counting.total, counting.max_write)
    };
    assert_eq!(total, doc_len, "streamed bytes are the canonical document");
    assert!(
        writes > 100,
        "hasher fed incrementally, not in one shot ({writes} writes)"
    );
    assert!(
        max_write < doc_len,
        "no single write is the whole document (max {max_write} of {doc_len})"
    );
    assert_eq!(
        hasher.finalize().to_hex().to_string(),
        track.content_digest()
    );
}

// ---------------------------------------------------------------------
// SAI-168: a declared contact interval checked over baked
// samples. Sphere templates captured at sample 0 are placed
// by each sample's rigid delta (the consumer composition the
// lab uses); the prop sits 1 mm away from the hand in the
// middle sample only.

#[test]
fn declared_contact_interval_over_baked_samples() {
    use crate::motion::contact::{
        ContactCheckOptions, ContactCheckStatus, ContactClock, ContactExpectation, ContactFrame,
        check_contact_interval,
    };
    let body_ids: Vec<String> = ["hand", "prop", "scenery"]
        .iter()
        .map(|id| id.to_string())
        .collect();
    let dt = 0.25f32;
    let header = TrackHeader {
        version: TRACK_VERSION,
        generator_version: GENERATOR_VERSION,
        solver_version: DIRECTED_SOLVER_VERSION.to_string(),
        source_kind: TrackSourceKind::Directed,
        source_revision: "sai168-contact".to_string(),
        rig_collider_digest: "0".repeat(64),
        input_digest: "1".repeat(64),
        content_digest: String::new(),
        determinism_class: DeterminismClass::SamePlatformBitIdentical,
        cross_platform_tolerance: DIRECTED_CROSS_PLATFORM_TOLERANCE,
        units: TRACK_UNITS.to_string(),
        dt_secs: dt,
        world_origin: 0,
        body_ids: body_ids.clone(),
        sample_count: 0,
        steps_taken: 0,
        physics_settings: None,
        directed_clip_fingerprint: None,
    };
    let body = |id: &str, translation: [f32; 3]| SampledBody {
        body: BodyIdText(id.to_string()),
        translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        linear_velocity: [0.0, 0.0, 0.0],
        angular_velocity: [0.0, 0.0, 0.0],
    };
    let samples: Vec<TrackSample> = (0..5usize)
        .map(|s| TrackSample {
            time_seconds: s as f64 * f64::from(dt),
            bodies: vec![
                body("hand", [0.0, 0.0, 0.0]),
                body("prop", [if s == 2 { 1.001 } else { 1.0 }, 0.0, 0.0]),
                body("scenery", [50.0, 50.0, 0.0]),
            ],
        })
        .collect();
    let track = MotionTrack::sealed(header, samples).unwrap();

    let templates: Vec<(&str, Collider)> = vec![
        (
            "hand",
            Collider::sphere("hand", "hero", None, Vec3::ZERO, Meter(0.5)).unwrap(),
        ),
        (
            "prop",
            Collider::sphere(
                "prop",
                "scenery",
                None,
                Vec3::new(1.0, 0.0, 0.0),
                Meter(0.5),
            )
            .unwrap(),
        ),
        (
            "scenery",
            Collider::sphere(
                "scenery",
                "scenery",
                None,
                Vec3::new(50.0, 50.0, 0.0),
                Meter(0.5),
            )
            .unwrap(),
        ),
    ];
    let frame0 = track.sample_exact(0).unwrap();
    let mut frames = Vec::new();
    for index in 0..track.sample_count() {
        let resolved = track.sample_exact(index).unwrap();
        let mut colliders = Vec::new();
        for (body_id, template) in &templates {
            let a0 = frame0.affine_of(body_id).unwrap();
            let ai = resolved.affine_of(body_id).unwrap();
            let linear = ai.linear * a0.linear.transpose();
            let delta = Affine3 {
                linear,
                translation: ai.translation - linear * a0.translation,
            };
            colliders.push(template.placed_by_rigid_delta(&delta).unwrap());
        }
        frames.push(ContactFrame::new(resolved.time_seconds, colliders));
    }

    let expectation = |tolerance: f32| {
        ContactExpectation::new(
            "hand",
            "prop",
            ContactClock::TrackSeconds,
            0.0,
            1.25,
            Meter(tolerance),
        )
        .unwrap()
    };
    let failed = check_contact_interval(
        &expectation(0.0005),
        &frames,
        &ContactCheckOptions::default(),
    )
    .unwrap();
    assert_eq!(failed.status, ContactCheckStatus::Failed);
    assert_eq!(failed.coverage.samples_checked, 5);
    assert_eq!(failed.coverage.pair_queries, 5);
    let first = failed.first_failure.as_ref().unwrap();
    assert_eq!(first.time_seconds, 0.5);
    assert!((first.excess.unwrap().0 - 0.0005).abs() <= 1e-6);

    let passed = check_contact_interval(
        &expectation(0.0015),
        &frames,
        &ContactCheckOptions::default(),
    )
    .unwrap();
    assert_eq!(passed.status, ContactCheckStatus::Passed);
    assert_eq!(passed.coverage.pair_queries, 5);
}
