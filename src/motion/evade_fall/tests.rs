//! SAI-169 unit contracts for the evade-and-fall recipe:
//! brief validation with permitted choices, the declared
//! time pairs, and the authored rig's exact height/feet.

use super::*;

#[test]
fn brief_intent_validates_and_unknown_terms_name_choices() {
    let descriptor = evade_fall_descriptor();
    EvadeFallIntent::brief().validate(&descriptor).unwrap();
    for (field, mutate) in [
        ("scene", 0usize),
        ("actor", 1),
        ("action", 2),
        ("camera", 3),
        ("look", 4),
    ] {
        let mut intent = EvadeFallIntent::brief();
        match mutate {
            0 => intent.scene = "studio".into(),
            1 => intent.actor = "Nadia".into(),
            2 => intent.action = "jump".into(),
            3 => intent.camera = "static".into(),
            _ => intent.look = "day".into(),
        }
        let err = intent.validate(&descriptor).unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_TERM, "{field}: {err}");
        assert!(err.message.contains("permitted choices"), "{field}: {err}");
        assert_eq!(
            err.path.as_deref(),
            Some(format!("intent.{field}").as_str())
        );
    }
    let mut intent = EvadeFallIntent::brief();
    intent.constraints.push("be-looking-good".into());
    let err = intent.validate(&descriptor).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_TERM);
    assert!(err.message.contains("continuous-camera"), "{err}");
    let mut intent = EvadeFallIntent::brief();
    intent.rooftop_size_m = 12.0;
    let err = intent.validate(&descriptor).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_SETTING);
    assert!(err.message.contains("30"), "{err}");
    let mut intent = EvadeFallIntent::brief();
    intent.impact_world_frame = 50;
    let err = intent.validate(&descriptor).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_SETTING);
    assert!(err.message.contains("44, 48, 52"), "{err}");
}

#[test]
fn time_pairs_are_the_guide_clock() {
    let pairs = evade_fall_time_pairs();
    assert_eq!(pairs.len(), 144);
    assert_eq!(world_of_local(36), Some(36));
    assert_eq!(world_of_local(60), Some(36));
    assert_eq!(world_of_local(84), Some(36));
    assert_eq!(world_of_local(85), Some(37));
    assert_eq!(world_of_local(96), Some(48));
    assert_eq!(world_of_local(132), Some(84));
    assert_eq!(world_of_local(143), Some(95));
    assert_eq!(world_of_local(144), None);
    let distinct: std::collections::BTreeSet<u32> = pairs.iter().map(|p| p.world).collect();
    assert_eq!(distinct.len(), 96);
    // The engine film mapping agrees on every pair.
    let mapping = evade_fall_time_mapping();
    for pair in &pairs {
        assert_eq!(
            mapping.sampled_at(crate::film::LocalFrame(pair.local)),
            Some(crate::film::WorldFrame(pair.world)),
            "local {}",
            pair.local
        );
    }
}

#[test]
fn authored_rig_is_182_with_feet_on_the_ground() {
    let rig = lur_rig(1.0, OUTFIT_LONG_JACKET);
    let world = rig.evaluate(&Pose::rest()).unwrap();
    let foot_l = world.bone("foot-l").unwrap().world.translation;
    let foot_r = world.bone("foot-r").unwrap().world.translation;
    // Foot part is 0.12 m tall centred on the foot bone:
    // bottoms rest exactly on y=0 at rest pose.
    assert!((foot_l.y - 0.06).abs() < 1e-6, "{foot_l:?}");
    assert!((foot_r.y - 0.06).abs() < 1e-6, "{foot_r:?}");
    let torso = world.bone("torso").unwrap().world;
    let head_top = (torso.apply_point(Vec3::new(0.0, 0.41, 0.0))).y + 0.12;
    assert!((head_top - ACTOR_HEIGHT_M).abs() < 1e-6, "{head_top}");
    // Rig validates against its own instance fixture rows.
    assert_eq!(rig.bones.len(), 12);
    assert_eq!(rig.joints.len(), 11);
    assert_eq!(rig.attachments.len(), 1);
    let bare = lur_rig(1.0, "none");
    assert!(bare.attachments.is_empty());
}

/// SAI-207 AC3 fast regression (default route, no physics):
/// one joint's limits normalized to the template frame. The
/// Rapier seam measures from the template pose, so the solver
/// range is [min - template, max - template] clamped to the
/// rig-validated [-pi, pi]; clamping only narrows, never lets
/// the absolute angle leave the authored [min, max].
#[test]
fn template_relative_limits_single_joint() {
    let deg = |d: f32| d.to_radians();
    // Knee-l at the impact template (measured 40.931 deg): the
    // authored [-150, 150] becomes [-190.931, 109.069], clamped
    // to [-180, 109.069]. Absolute reach: -180+40.931 = -139.069
    // (inside [-150, 150]) and 109.069+40.931 = 150 exactly.
    let (lo, hi) = template_relative_limits(deg(-150.0), deg(150.0), deg(40.931));
    assert!((lo - deg(-180.0)).abs() < 1e-6, "lo {lo}");
    assert!((hi - deg(109.069)).abs() < 1e-4, "hi {hi}");
    let abs_lo = deg(40.931) + lo;
    let abs_hi = deg(40.931) + hi;
    assert!(abs_lo >= deg(-150.0) && abs_hi <= deg(150.0) + 1e-6);
    assert!((abs_hi - deg(150.0)).abs() < 1e-4, "abs_hi {abs_hi}");
    // Waist at template -5 deg: no clamping, pure shift.
    let (lo, hi) = template_relative_limits(deg(-90.0), deg(90.0), deg(-5.0));
    assert!((lo - deg(-85.0)).abs() < 1e-6, "lo {lo}");
    assert!((hi - deg(95.0)).abs() < 1e-6, "hi {hi}");
    // Zero template is the identity (rest-built worlds unchanged).
    let (lo, hi) = template_relative_limits(deg(-30.0), deg(40.0), 0.0);
    assert!((lo - deg(-30.0)).abs() < 1e-7 && (hi - deg(40.0)).abs() < 1e-7);
}

/// SAI-207 AC1: the solver rig enforces the authored absolute
/// limits at the impact template, FK placement is identical
/// to the authored rig (no clamping displacement), and the
/// authored rig itself is retained untouched.
#[test]
fn solver_rig_normalizes_at_template_and_retains_authored() {
    let plan = direct_evade_fall(EvadeFallIntent::brief(), "sai207-test").unwrap();
    let specs = key_specs(plan.intent.impact_world_frame);
    let (impact_pose, _) = build_key(&plan.rig, plan.scale, specs.last().unwrap()).unwrap();
    let root = plan.impact_root();
    let world = plan.rig.evaluate_from(&impact_pose, root).unwrap();
    let solver = solver_rig(&plan.rig, &world);
    let authored_knee = plan
        .rig
        .joints
        .iter()
        .find(|j| j.id.as_str() == "knee-l")
        .unwrap();
    let JointKind::Revolute { max: authored_max, .. } = authored_knee.kind else {
        panic!("knee-l is revolute");
    };
    assert!(
        (authored_max.0 - 2.617_993_9).abs() < 1e-6,
        "authored knee max retained: {authored_max:?}"
    );
    for joint in &solver.joints {
        let JointKind::Revolute { axis, min, max } = &joint.kind else {
            continue;
        };
        let parent = world.bone(joint.parent_bone.as_str()).unwrap();
        let child = world.bone(joint.child_bone.as_str()).unwrap();
        let template =
            relative_signed_angle(parent.world.linear, child.world.linear, *axis);
        // Solver range is the authored range shifted by the
        // template angle, clamped only at +-pi (narrowing).
        let authored = plan
            .rig
            .joints
            .iter()
            .find(|j| j.id == joint.id)
            .unwrap();
        let JointKind::Revolute {
            min: amin,
            max: amax,
            ..
        } = authored.kind
        else {
            unreachable!()
        };
        let pi = std::f32::consts::PI;
        assert!(
            (min.0 - (amin.0 - template).clamp(-pi, pi)).abs() < 1e-6,
            "{} min {}",
            joint.id,
            min.0
        );
        assert!(
            (max.0 - (amax.0 - template).clamp(-pi, pi)).abs() < 1e-6,
            "{} max {}",
            joint.id,
            max.0
        );
        // The template angle itself sits inside the solver
        // range, so solver FK cannot clamp the placement.
        assert!(
            template >= min.0 - 1e-6 && template <= max.0 + 1e-6,
            "{} template {template} in [{}, {}]",
            joint.id,
            min.0,
            max.0
        );
    }
    // FK identity: solver rig places every bone exactly where
    // the authored rig does at the impact pose.
    let solver_world = solver.evaluate_from(&impact_pose, root).unwrap();
    for bone in &plan.rig.bones {
        let a = world.bone(bone.id.as_str()).unwrap().world.translation;
        let b = solver_world.bone(bone.id.as_str()).unwrap().world.translation;
        assert!(
            (a - b).length() < 1e-6,
            "{} placement {} vs {}",
            bone.id,
            a,
            b
        );
    }
}

/// SAI-207 AC1 negative control: a deliberately impossible
/// pose (knee-l at 170 deg against the authored 150 deg limit,
/// baked on a wide-limit rig so FK does not clamp it away)
/// still fails the joint-limit measure against the authored
/// rig, localized to knee-l. The authored directed take
/// passes the same measure on every sample.
#[test]
fn impossible_pose_is_negative_control_for_joint_limits() {
    let plan = direct_evade_fall(EvadeFallIntent::brief(), "sai207-test").unwrap();
    let limit = 2.617_993_9f32; // authored knee bound, radians (150 deg)
    let mut wide = plan.rig.clone();
    for joint in &mut wide.joints {
        if let JointKind::Revolute { min, max, .. } = &mut joint.kind {
            if joint.id.as_str().starts_with("knee") {
                *min = Radian(-std::f32::consts::PI);
                *max = Radian(std::f32::consts::PI);
            }
        }
    }
    let pose = Pose::rest().with_angle("knee-l", Radian(170.0f32.to_radians()));
    let root = RootPose {
        translation: [Meter(0.0); 3],
        yaw: Radian::ZERO,
    };
    let clip = ClipDef::new(
        ClipId::new("impossible-control"),
        95.0 / 24.0,
        LoopMode::Once,
        RootMotionPolicy::ClipOwned,
        vec![
            Keyframe::new(0.0, pose.clone()).with_root(root.clone()),
            Keyframe::new(95.0 / 24.0, pose).with_root(root),
        ],
    );
    let req = DirectedBakeRequest::new("sai207-control", wide, clip, 1.0 / 24.0, 95);
    let track = bake_directed(&req, &BakeLimits::default()).unwrap();
    let excess = sample_joint_excess(&plan, &track, 10);
    let expected = 170.0f32.to_radians() - limit;
    assert!(
        excess > plan.descriptor.tolerances.joint_limit_tolerance_rad,
        "impossible pose must exceed tolerance: {excess}"
    );
    assert!(
        (excess - expected).abs() < 0.005,
        "excess {excess} vs expected {expected}"
    );
    let readings = sample_joint_readings(&plan, &track, 10);
    let knee = readings.iter().find(|r| r.0 == "knee-l").unwrap();
    assert!(
        (knee.1.to_degrees() - 170.0).abs() < 0.01,
        "knee-l reading {} deg",
        knee.1.to_degrees()
    );
    // Positive control: the authored directed take stays
    // within limits on every sample, same measure.
    let authored = bake_directed(&plan.directed_request().unwrap(), &BakeLimits::default()).unwrap();
    for index in 0..96u64 {
        let e = sample_joint_excess(&plan, &authored, index);
        assert!(
            e <= plan.descriptor.tolerances.joint_limit_tolerance_rad,
            "authored sample {index} excess {e}"
        );
    }
}

#[test]
fn descriptor_declares_tolerances_before_evaluation() {
    let d = evade_fall_descriptor();
    assert_eq!(d.recipe, "evade-and-fall");
    assert_eq!(d.root, "rooftop");
    assert_eq!(d.constraints.len(), 5);
    assert!(d.tolerances.support_gap_m > 0.0);
    assert!(d.tolerances.penetration_m > 0.0);
    assert!(d.tolerances.hand_visible_fraction_min > 0.0);
    assert!(!d.capabilities.cloth_simulation);
    assert!(!d.capabilities.planar_cutout_rig);
    assert_eq!(d.capabilities.skin_deformation, SKIN_SUPPORT);
}
