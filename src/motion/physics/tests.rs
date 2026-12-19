//! SAI-088 tests: known-answer gravity, ground rest contact
//! cross-checked through SAI-087, pendulum segment
//! preservation per modality, bit-reproducibility, caps and
//! explicit errors — plus the feature-off contract. The
//! multibody-vs-impulse numbers quoted in `super` module docs
//! are re-measured here through the public API
//! (`impulse_modality_comparison`), not trusted from the probe.

use super::*;
#[cfg(feature = "rapier-backend")]
use crate::modules::transforms::Affine3;
#[cfg(feature = "rapier-backend")]
use crate::motion::contact::Collider;
#[cfg(feature = "rapier-backend")]
use crate::motion::rig::{Bone, BoneId, Joint, JointId, JointKind, Pose, Rig};
#[cfg(feature = "rapier-backend")]
use crate::scene::Meter;

#[cfg(feature = "rapier-backend")]
fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

/// `links` revolute-Z joints in a chain, full angle range:
/// bone `b0` (root, no joint) then `b1..=b{links}`.
#[cfg(feature = "rapier-backend")]
fn chain_rig(links: usize) -> Rig {
    let mut bones = vec![Bone::new("b0", "i-b0", None, meters(0.0, 0.0, 0.0))];
    let mut joints = Vec::new();
    for i in 1..=links {
        bones.push(Bone::new(
            format!("b{i}"),
            format!("i-b{i}"),
            Some(BoneId::new(format!("b{}", i - 1))),
            meters(1.0, 0.0, 0.0),
        ));
        joints.push(Joint {
            id: JointId::new(format!("j{i}")),
            parent_bone: BoneId::new(format!("b{}", i - 1)),
            child_bone: BoneId::new(format!("b{i}")),
            kind: JointKind::Revolute {
                axis: [0.0, 0.0, 1.0],
                min: crate::geometry::Radian(-std::f32::consts::PI),
                max: crate::geometry::Radian(std::f32::consts::PI),
            },
        });
    }
    Rig {
        bones,
        joints,
        attachments: Vec::new(),
    }
}

#[cfg(feature = "rapier-backend")]
fn root_at(x: f32, y: f32, z: f32) -> Affine3 {
    Affine3 {
        linear: glam::Mat3::IDENTITY,
        translation: glam::Vec3::new(x, y, z),
    }
}

/// Pendulum fixture: fixed root at (0, 3, 0), chain released
/// near-horizontal (first joint at 80°, the rest at 15°).
#[cfg(feature = "rapier-backend")]
fn pendulum_desc(rig: Rig) -> RigDesc {
    let root = root_at(0.0, 3.0, 0.0);
    let mut pose = Pose::rest();
    for (i, joint) in rig.joints.iter().enumerate() {
        let deg = if i == 0 { 80.0 } else { 15.0 };
        pose = pose.with_angle(joint.id.clone(), crate::geometry::Radian::from_degrees(deg));
    }
    let world = rig.evaluate_from(&pose, root).unwrap();
    let mut bone_colliders = Vec::new();
    for bone_world in &world.bones {
        bone_colliders.push((
            bone_world.bone.clone(),
            Collider::sphere(
                format!("c-{}", bone_world.bone),
                "rig",
                None,
                bone_world.world.translation,
                Meter(0.08),
            )
            .unwrap(),
        ));
    }
    RigDesc {
        rig,
        pose,
        root_affine: root,
        root_motion: MotionKind::Fixed,
        bone_colliders,
        bone_props: std::collections::BTreeMap::new(),
    }
}

/// Same fixed-root pendulum at the rest pose (for joint
/// kinds the angled pose does not drive, e.g. spherical).
#[cfg(feature = "rapier-backend")]
fn rest_pendulum_desc(rig: Rig) -> RigDesc {
    let root = root_at(0.0, 3.0, 0.0);
    let world = rig.evaluate_from(&Pose::rest(), root).unwrap();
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
        pose: Pose::rest(),
        root_affine: root,
        root_motion: MotionKind::Fixed,
        bone_colliders,
        bone_props: std::collections::BTreeMap::new(),
    }
}

#[cfg(feature = "rapier-backend")]
fn pendulum_scene(links: usize) -> PhysicsSceneDesc {
    PhysicsSceneDesc {
        ground: None,
        rigs: vec![pendulum_desc(chain_rig(links))],
        bodies: Vec::new(),
    }
}

/// Max |segment length − rest length| over `steps` steps,
/// anchors taken from resolved snapshots (parent pivot in
/// the parent frame, child pivot in the child frame).
#[cfg(feature = "rapier-backend")]
fn max_segment_drift(world: &mut PhysicsWorld, rig: &Rig, steps: u64) -> f32 {
    let mut worst = 0.0f32;
    for _ in 0..steps {
        world.step().unwrap();
        let snap = world.snapshot();
        for joint in &rig.joints {
            let parent = rig
                .bones
                .iter()
                .find(|b| b.id == joint.parent_bone)
                .unwrap();
            let child = rig.bones.iter().find(|b| b.id == joint.child_bone).unwrap();
            let (_, child_anchor_rest) = joint_anchors(parent, child);
            let parent_anchor = parent.pivot;
            let pa = snap
                .affine_of(&BodyId::new(parent.id.as_str()))
                .unwrap()
                .apply_point(glam::Vec3::new(
                    parent_anchor[0].0,
                    parent_anchor[1].0,
                    parent_anchor[2].0,
                ));
            let ca = snap
                .affine_of(&BodyId::new(child.id.as_str()))
                .unwrap()
                .apply_point(glam::Vec3::new(
                    child.pivot[0].0,
                    child.pivot[1].0,
                    child.pivot[2].0,
                ));
            let _ = child_anchor_rest;
            let rest = rig.segment_length(child.id.as_str()).unwrap();
            worst = worst.max((pa.distance(ca) - rest).abs());
        }
    }
    worst
}

#[test]
fn config_validation_declares_bounds() {
    PhysicsConfig::default().validate().unwrap();
    assert_eq!(RAPIER_BACKEND_ENABLED, cfg!(feature = "rapier-backend"));
    for bad in [
        PhysicsConfig {
            dt_secs: 0.0,
            ..Default::default()
        },
        PhysicsConfig {
            dt_secs: MAX_DT_SECS * 2.0,
            ..Default::default()
        },
        PhysicsConfig {
            dt_secs: f32::NAN,
            ..Default::default()
        },
        PhysicsConfig {
            solver_iterations: 0,
            ..Default::default()
        },
        PhysicsConfig {
            solver_iterations: MAX_SOLVER_ITERATIONS + 1,
            ..Default::default()
        },
        PhysicsConfig {
            gravity: [0.0, f32::INFINITY, 0.0],
            ..Default::default()
        },
        PhysicsConfig {
            max_bodies: 0,
            ..Default::default()
        },
        PhysicsConfig {
            max_steps: 0,
            ..Default::default()
        },
    ] {
        let err = bad.validate().unwrap_err();
        assert_eq!(err.code, INVALID_PHYSICS, "{err}");
    }
}

#[cfg(not(feature = "rapier-backend"))]
#[test]
fn feature_off_build_is_explicit_error_not_fallback() {
    let err = PhysicsWorld::build(&PhysicsSceneDesc::default(), &PhysicsConfig::default())
        .err()
        .expect("feature-off build must be backend_disabled");
    assert_eq!(err.code, BACKEND_DISABLED, "{err}");
}

#[cfg(feature = "rapier-backend")]
mod sim {
    use super::*;
    use crate::motion::contact::ground_query;
    use crate::operation::{OPERATION_CANCELLED, OperationContext};

    fn sphere_body(id: &str, center: glam::Vec3, radius: f32, motion: MotionKind) -> BodyDesc {
        let collider = Collider::sphere(id, "loose", None, center, Meter(radius)).unwrap();
        let collider = Collider {
            id: crate::motion::contact::ColliderId::new(format!("c-{id}")),
            ..collider
        };
        let mut desc = match motion {
            MotionKind::Fixed => BodyDesc::fixed(id, collider),
            MotionKind::Dynamic => BodyDesc::dynamic(id, collider),
        };
        desc.props.friction = 0.5;
        desc
    }

    fn gravity_scene() -> PhysicsSceneDesc {
        PhysicsSceneDesc {
            bodies: vec![sphere_body(
                "ball",
                glam::Vec3::new(0.0, 10.0, 0.0),
                0.5,
                MotionKind::Dynamic,
            )],
            ..Default::default()
        }
    }

    /// Known answer: semi-implicit Euler at dt=1/60 falls
    /// `g·dt²·n(n+1)/2` = 4.99 m in 1 s vs the analytic
    /// 4.905 m — stated tolerance 3% of the fall (0.15 m)
    /// absorbs the integrator's O(dt) term, declared here
    /// rather than fitted per platform.
    #[test]
    fn gravity_fall_known_answer() {
        let mut world = PhysicsWorld::build(&gravity_scene(), &PhysicsConfig::default()).unwrap();
        world.run_steps(60).unwrap();
        let snap = world.snapshot();
        assert_eq!(snap.step, 60);
        assert!(
            (snap.time_seconds - 1.0).abs() < 1e-6,
            "time {}",
            snap.time_seconds
        );
        let ball = snap.body(&BodyId::new("ball")).unwrap();
        let fall = 10.0 - ball.translation[1];
        assert!((fall - 4.905).abs() < 0.15, "fall {fall} m in 1 s");
        assert!(
            (ball.linear_velocity[1] + 9.81).abs() < 0.2,
            "vy {} after 1 s",
            ball.linear_velocity[1]
        );
        assert!(ball.translation[0].abs() < 1e-6 && ball.translation[2].abs() < 1e-6);
    }

    #[test]
    fn ground_rest_contact_no_penetration() {
        let mut ground = GroundDesc::new(Meter(0.0));
        ground.thickness = 1.0;
        let desc = PhysicsSceneDesc {
            ground: Some(ground),
            bodies: vec![sphere_body(
                "ball",
                glam::Vec3::new(0.0, 3.0, 0.0),
                0.5,
                MotionKind::Dynamic,
            )],
            ..Default::default()
        };
        let mut world = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        world.run_steps(300).unwrap();
        let snap = world.snapshot();
        let ball = snap.body(&BodyId::new("ball")).unwrap();
        // Cross-check through SAI-087: rebuild the sphere
        // collider at the resolved center and measure ground
        // clearance analytically (rest within REST_TOLERANCE
        // band plus solver slop, never tunneled below).
        let settled = Collider::sphere(
            "ball",
            "loose",
            None,
            glam::Vec3::from_array(ball.translation),
            Meter(0.5),
        )
        .unwrap();
        let report = ground_query(&settled, Meter(0.0)).unwrap();
        assert!(
            report.clearance.0 >= -REST_TOLERANCE && report.clearance.0 < 0.02,
            "resting clearance {} m",
            report.clearance.0
        );
        // Solver slop at rest measured ~1e-4 m: inside the
        // declared REST_TOLERANCE band above, so "penetrating"
        // at SAI-087's 1e-6 band is representation noise here,
        // not tunneling — the band assert is the gate.
        assert!(
            ball.linear_velocity[1].abs() < 0.05,
            "resting ball still moves: vy {}",
            ball.linear_velocity[1]
        );
    }

    /// Declared speed: 40 m/s at dt=1/60 moves 0.667 m per
    /// step — more than the 0.5 m slab plus the 0.1 m ball
    /// diameter together. With CCD on the body, the ball
    /// must end resting on the slab, never below it.
    #[test]
    fn fast_body_with_ccd_does_not_tunnel() {
        let mut ground = GroundDesc::new(Meter(0.0));
        ground.thickness = 0.5;
        let mut ball = sphere_body(
            "ball",
            glam::Vec3::new(0.0, 3.0, 0.0),
            0.05,
            MotionKind::Dynamic,
        );
        ball.linear_velocity = [0.0, -40.0, 0.0];
        ball.props.ccd = true;
        let desc = PhysicsSceneDesc {
            ground: Some(ground),
            bodies: vec![ball],
            ..Default::default()
        };
        let mut world = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        let mut min_y = f32::MAX;
        for _ in 0..120 {
            world.step().unwrap();
            let snap = world.snapshot();
            min_y = min_y.min(snap.body(&BodyId::new("ball")).unwrap().translation[1]);
        }
        assert!(min_y > -0.0, "ball center crossed the plane: min y {min_y}");
        let snap = world.snapshot();
        let y = snap.body(&BodyId::new("ball")).unwrap().translation[1];
        assert!((y - 0.05).abs() < 0.02, "CCD ball rests at y {y}");
    }

    #[test]
    fn pendulum_joint_length_preservation() {
        let rig = chain_rig(3);
        let desc = pendulum_scene(3);
        let mut world = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        let drift = max_segment_drift(&mut world, &rig, 120);
        assert!(
            drift < 1.0e-3,
            "multibody chain segment drift {drift} m exceeds 1 mm"
        );
    }

    /// The bounded comparison behind the default: same
    /// fixture through both modalities (public API, default
    /// solver iterations). Multibody must hold segments at
    /// rounding scale and beat impulse drift; impulse still
    /// completes (it is a kept modality, not a fallback).
    #[test]
    fn impulse_modality_comparison() {
        let rig = chain_rig(3);
        let desc = pendulum_scene(3);
        let mut multi = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        let multi_drift = max_segment_drift(&mut multi, &rig, 120);
        let impulse_cfg = PhysicsConfig {
            modality: JointModality::Impulse,
            ..Default::default()
        };
        let mut impulse = PhysicsWorld::build(&desc, &impulse_cfg).unwrap();
        let impulse_drift = max_segment_drift(&mut impulse, &rig, 120);
        assert!(multi_drift < 1.0e-3, "multibody drift {multi_drift}");
        assert!(impulse_drift.is_finite(), "impulse drift {impulse_drift}");
        assert!(
            multi_drift < impulse_drift,
            "multibody drift {multi_drift} must beat impulse drift {impulse_drift} on this fixture"
        );
    }

    /// Same descriptors + config, built twice, stepped 120:
    /// snapshots bit-identical on this platform/config (the
    /// measured scope; cross-platform is never claimed —
    /// see module docs).
    #[test]
    fn reproducibility_bit_identical() {
        let desc = pendulum_scene(3);
        let mut a = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        let mut b = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        a.run_steps(120).unwrap();
        b.run_steps(120).unwrap();
        let (sa, sb) = (a.snapshot(), b.snapshot());
        assert_eq!(sa.step, sb.step);
        assert_eq!(sa.bodies.len(), sb.bodies.len());
        for (x, y) in sa.bodies.iter().zip(&sb.bodies) {
            assert_eq!(x.body, y.body);
            for (u, v) in x.translation.iter().zip(&y.translation) {
                assert_eq!(
                    u.to_bits(),
                    v.to_bits(),
                    "translation bits differ for {}",
                    x.body
                );
            }
            for (u, v) in x.rotation.iter().zip(&y.rotation) {
                assert_eq!(
                    u.to_bits(),
                    v.to_bits(),
                    "rotation bits differ for {}",
                    x.body
                );
            }
            for (u, v) in x.linear_velocity.iter().zip(&y.linear_velocity) {
                assert_eq!(
                    u.to_bits(),
                    v.to_bits(),
                    "linvel bits differ for {}",
                    x.body
                );
            }
        }
    }

    #[test]
    fn caps_and_step_limits_are_explicit() {
        // Body cap.
        let cfg = PhysicsConfig {
            max_bodies: 1,
            ..Default::default()
        };
        let desc = PhysicsSceneDesc {
            bodies: vec![
                sphere_body(
                    "a",
                    glam::Vec3::new(0.0, 1.0, 0.0),
                    0.5,
                    MotionKind::Dynamic,
                ),
                sphere_body(
                    "b",
                    glam::Vec3::new(2.0, 1.0, 0.0),
                    0.5,
                    MotionKind::Dynamic,
                ),
            ],
            ..Default::default()
        };
        let err = PhysicsWorld::build(&desc, &cfg).err().unwrap();
        assert_eq!(err.code, PHYSICS_LIMIT_EXCEEDED, "{err}");
        // Step cap: run_steps over budget steps nothing.
        let cfg = PhysicsConfig {
            max_steps: 5,
            ..Default::default()
        };
        let mut world = PhysicsWorld::build(&gravity_scene(), &cfg).unwrap();
        let err = world.run_steps(6).err().unwrap();
        assert_eq!(err.code, PHYSICS_LIMIT_EXCEEDED, "{err}");
        assert_eq!(world.step_count(), 0);
        world.run_steps(5).unwrap();
        let err = world.step().err().unwrap();
        assert_eq!(err.code, PHYSICS_LIMIT_EXCEEDED, "{err}");
        assert_eq!(world.step_count(), 5);
    }

    #[test]
    fn context_cancellation_and_budget_abort() {
        let ctx = OperationContext::new(10_000);
        ctx.token().cancel();
        let err =
            PhysicsWorld::build_with_context(&gravity_scene(), &PhysicsConfig::default(), &ctx)
                .err()
                .unwrap();
        assert_eq!(err.code, OPERATION_CANCELLED, "{err}");
        // Budget: building charges per body/collider, so a
        // 1-unit budget cannot build the gravity scene.
        let tight = OperationContext::new(1);
        let err =
            PhysicsWorld::build_with_context(&gravity_scene(), &PhysicsConfig::default(), &tight)
                .err()
                .unwrap();
        assert_eq!(
            err.code,
            crate::operation::OPERATION_BUDGET_EXCEEDED,
            "{err}"
        );
        // Step charge precedes motion.
        let mut world = PhysicsWorld::build(&gravity_scene(), &PhysicsConfig::default()).unwrap();
        let cancelled = OperationContext::new(10_000);
        cancelled.token().cancel();
        let err = world.step_with_context(&cancelled).err().unwrap();
        assert_eq!(err.code, OPERATION_CANCELLED, "{err}");
        assert_eq!(world.step_count(), 0);
    }

    #[test]
    fn unsupported_and_degenerate_setups_are_errors() {
        // Spherical with a swing cone: no Rapier equivalent.
        let mut rig = chain_rig(1);
        rig.joints[0].kind = JointKind::Spherical {
            twist_axis: [0.0, 0.0, 1.0],
            swing_max: crate::geometry::Radian::from_degrees(45.0),
            twist_min: crate::geometry::Radian::from_degrees(-180.0),
            twist_max: crate::geometry::Radian::from_degrees(180.0),
        };
        let desc = PhysicsSceneDesc {
            rigs: vec![rest_pendulum_desc(rig)],
            ..Default::default()
        };
        let err = PhysicsWorld::build(&desc, &PhysicsConfig::default())
            .err()
            .unwrap();
        assert_eq!(err.code, UNSUPPORTED_JOINT, "{err}");
        // Zero-length revolute segment: swing undefined.
        let mut rig = chain_rig(1);
        rig.bones[1].rest_translation = meters(0.0, 0.0, 0.0);
        let desc = PhysicsSceneDesc {
            rigs: vec![pendulum_desc(rig)],
            ..Default::default()
        };
        let err = PhysicsWorld::build(&desc, &PhysicsConfig::default())
            .err()
            .unwrap();
        assert_eq!(err.code, DEGENERATE_PHYSICS, "{err}");
        // Dynamic bone without any collider: massless body.
        let desc = PhysicsSceneDesc {
            rigs: vec![RigDesc::new(chain_rig(1))],
            ..Default::default()
        };
        let err = PhysicsWorld::build(&desc, &PhysicsConfig::default())
            .err()
            .unwrap();
        assert_eq!(err.code, INVALID_PHYSICS, "{err}");
        assert!(err.message.contains("no collider"), "{err}");
    }

    /// Rig attachment: a prop bound to bone b1 by a fixed
    /// joint keeps its bone-frame offset while the chain
    /// swings (rigid by articulation, measured on snapshots).
    #[test]
    fn attachment_follows_its_bone_rigidly() {
        let mut rig = chain_rig(2);
        rig.attachments.push(crate::motion::rig::Attachment::new(
            "tool",
            "b1",
            "i-tool",
            meters(0.4, 0.1, 0.0),
        ));
        let desc = PhysicsSceneDesc {
            rigs: vec![pendulum_desc(rig)],
            ..Default::default()
        };
        let mut world = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        let rel_of = |snap: &Snapshot| {
            let bone = snap.affine_of(&BodyId::new("b1")).unwrap();
            let att = snap.affine_of(&BodyId::new("tool")).unwrap();
            bone.inverse_linear() * (att.translation - bone.translation)
        };
        let before = rel_of(&world.snapshot());
        world.run_steps(60).unwrap();
        let after = rel_of(&world.snapshot());
        assert!(
            before.distance(after) < 5.0e-3,
            "attachment drifted in bone frame: {before} -> {after}"
        );
    }

    /// Cross-check the resting state through the optional
    /// Parry backend against the analytic SAI-087 answer
    /// (both read the same resolved snapshot colliders).
    #[cfg(feature = "parry-backend")]
    #[test]
    fn parry_backend_agrees_on_resting_contact() {
        let mut ground = GroundDesc::new(Meter(0.0));
        ground.thickness = 1.0;
        let desc = PhysicsSceneDesc {
            ground: Some(ground),
            bodies: vec![sphere_body(
                "ball",
                glam::Vec3::new(0.0, 3.0, 0.0),
                0.5,
                MotionKind::Dynamic,
            )],
            ..Default::default()
        };
        let mut world = PhysicsWorld::build(&desc, &PhysicsConfig::default()).unwrap();
        world.run_steps(300).unwrap();
        let snap = world.snapshot();
        let center = glam::Vec3::from_array(snap.body(&BodyId::new("ball")).unwrap().translation);
        let ball = Collider::sphere("ball", "loose", None, center, Meter(0.5)).unwrap();
        let slab = Collider::cuboid(
            "ground",
            "env",
            None,
            glam::Vec3::new(0.0, -0.5, 0.0),
            glam::Mat3::IDENTITY,
            glam::Vec3::new(10.0, 0.5, 10.0),
        )
        .unwrap();
        let analytic = crate::motion::contact::pair_query(&ball, &slab);
        let parry = crate::motion::contact::parry_backend::parry_pair_query(&ball, &slab).unwrap();
        assert_eq!(analytic.state, parry.state);
        assert!((analytic.distance.0 - parry.distance.0).abs() < 1.0e-3);
        // Resting within solver slop of the plane: both
        // backends classify alike and the signed distance
        // sits inside the declared rest band (the 1e-6
        // touching band reads the slop as penetrating).
        assert!(analytic.distance.0.abs() < REST_TOLERANCE);
    }
}
