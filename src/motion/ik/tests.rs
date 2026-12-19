use super::*;
use crate::geometry::Radian;
use crate::motion::rig::{Bone, Joint, RIG_CYCLE};
use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn assert_vec(actual: Vec3, expected: Vec3) {
    assert!(
        (actual - expected).length() < 1.0e-4,
        "expected {expected:?}, got {actual:?}"
    );
}

fn assert_angle_deg(sol: &IkSolution, joint: &str, expected_deg: f32) {
    let got = match sol.joint_value(joint) {
        Some(JointValue::Angle(a)) => a.to_degrees(),
        other => panic!("joint {joint}: expected an angle, got {other:?}"),
    };
    assert!(
        (got - expected_deg).abs() < 1.0e-3,
        "joint {joint}: expected {expected_deg} deg, got {got} deg"
    );
}

fn rev_z(min_deg: f32, max_deg: f32) -> JointKind {
    JointKind::Revolute {
        axis: [0.0, 0.0, 1.0],
        min: Radian::from_degrees(min_deg),
        max: Radian::from_degrees(max_deg),
    }
}

/// Planar chain along +X: root → upper (rest 0) → fore
/// (rest (1,0,0)), unit upper segment, effector `(l2,0,0)`
/// in the fore frame, revolute Z joints `j1`/`j2`.
fn planar_rig(j1: JointKind, j2: JointKind) -> Rig {
    Rig {
        bones: vec![
            Bone::new("root", "i-root", None, meters(0.0, 0.0, 0.0)),
            Bone::new(
                "upper",
                "i-upper",
                Some(BoneId::new("root")),
                meters(0.0, 0.0, 0.0),
            ),
            Bone::new(
                "fore",
                "i-fore",
                Some(BoneId::new("upper")),
                meters(1.0, 0.0, 0.0),
            ),
        ],
        joints: vec![
            Joint {
                id: JointId::new("j1"),
                parent_bone: BoneId::new("root"),
                child_bone: BoneId::new("upper"),
                kind: j1,
            },
            Joint {
                id: JointId::new("j2"),
                parent_bone: BoneId::new("upper"),
                child_bone: BoneId::new("fore"),
                kind: j2,
            },
        ],
        attachments: vec![],
    }
}

fn planar_chain(l2: f32) -> TwoBoneChain {
    TwoBoneChain::new("root", "upper", "fore").with_effector(meters(l2, 0.0, 0.0))
}

fn fk_point(rig: &Rig, pose: &Pose, root_world: Affine3, bone: &str, local: Vec3) -> Vec3 {
    let world = rig.evaluate_from(pose, root_world).unwrap();
    world.bone(bone).unwrap().world.apply_point(local)
}

/// AC1 known answers (planar): unit segments, target
/// (1,1,0). The default branch (base rest pose) bends the
/// elbow to (1,0,0): j1 = 0°, j2 = +90°. A pole toward
/// (-1,1,0) picks the mirror branch: elbow (0,1,0),
/// j1 = +90°, j2 = −90°. Both reach exactly.
#[test]
fn planar_known_answers_default_and_pole_branch() {
    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let chain = planar_chain(1.0);
    let target = ContactTarget::new(meters(1.0, 1.0, 0.0));

    let sol = solve_two_bone(&rig, &chain, &target, &Pose::rest()).unwrap();
    assert!(sol.reached, "causes: {:?}", sol.causes);
    assert!(sol.causes.is_empty());
    assert_angle_deg(&sol, "j1", 0.0);
    assert_angle_deg(&sol, "j2", 90.0);
    assert_vec(sol.achieved_position, Vec3::new(1.0, 1.0, 0.0));
    assert!(sol.residual_distance <= POSITION_TOLERANCE);
    // Round trip: fresh FK of the pose places the effector
    // (`(1,0,0)` in the fore frame) at the target, and the
    // elbow anchor at (1,0,0).
    assert_vec(
        fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::X),
        Vec3::new(1.0, 1.0, 0.0),
    );
    assert_vec(
        fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::ZERO),
        Vec3::X,
    );

    let pole_target = target.clone().with_pole([-1.0, 1.0, 0.0]);
    let sol = solve_two_bone(&rig, &chain, &pole_target, &Pose::rest()).unwrap();
    assert!(sol.reached, "causes: {:?}", sol.causes);
    assert_angle_deg(&sol, "j1", 90.0);
    assert_angle_deg(&sol, "j2", -90.0);
    assert_vec(
        fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::ZERO),
        Vec3::Y,
    );
    assert_vec(sol.achieved_position, Vec3::new(1.0, 1.0, 0.0));
}

/// AC1 unreachable: a target past full extension reports
/// `TooFar` with the shortfall as residual and segment
/// lengths preserved (no silent stretching); a target
/// inside the fold reports `TooClose` the same way.
#[test]
fn planar_unreachable_too_far_and_too_close_no_stretch() {
    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let chain = planar_chain(1.0);
    let sol = solve_two_bone(
        &rig,
        &chain,
        &ContactTarget::new(meters(3.0, 0.0, 0.0)),
        &Pose::rest(),
    )
    .unwrap();
    assert!(!sol.reached);
    assert_eq!(sol.causes, vec![IkCause::TooFar]);
    assert_vec(sol.achieved_position, Vec3::new(2.0, 0.0, 0.0));
    assert!((sol.residual_distance - 1.0).abs() < 1.0e-4);
    // No stretching: elbow at rest length 1, effector at 1
    // past it, straight along +X.
    let elbow = fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::ZERO);
    assert_vec(elbow, Vec3::X);
    assert!((elbow.length() - 1.0).abs() < 1.0e-5);
    assert!(((sol.achieved_position - elbow).length() - 1.0).abs() < 1.0e-5);

    // Fold bound: L1 = 1, L2 = 0.6, minimum reach 0.4.
    let chain = planar_chain(0.6);
    let sol = solve_two_bone(
        &rig,
        &chain,
        &ContactTarget::new(meters(0.2, 0.0, 0.0)),
        &Pose::rest(),
    )
    .unwrap();
    assert!(!sol.reached);
    assert_eq!(sol.causes, vec![IkCause::TooClose]);
    assert_vec(sol.achieved_position, Vec3::new(0.4, 0.0, 0.0));
    assert!((sol.residual_distance - 0.2).abs() < 1.0e-4);
}

/// AC1 singular and plane: a target on the chain root is an
/// explicit `SingularTarget` (folded best effort, never
/// reached); a target off the planar bend plane reports
/// `OutOfPlane`, solves the projection exactly and keeps
/// the achieved point in the plane.
#[test]
fn planar_singular_target_and_out_of_plane() {
    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let chain = planar_chain(1.0);
    let sol = solve_two_bone(
        &rig,
        &chain,
        &ContactTarget::new(meters(0.0, 0.0, 0.0)),
        &Pose::rest(),
    )
    .unwrap();
    assert!(!sol.reached);
    assert!(
        sol.causes.contains(&IkCause::SingularTarget),
        "{:?}",
        sol.causes
    );
    assert!(
        sol.residual_distance <= POSITION_TOLERANCE,
        "fold lands on the root: {sol:?}"
    );
    let elbow = fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::ZERO);
    assert!(
        (elbow.length() - 1.0).abs() < 1.0e-5,
        "upper segment preserved: {elbow:?}"
    );

    let sol = solve_two_bone(
        &rig,
        &chain,
        &ContactTarget::new(meters(1.0, 1.0, 0.5)),
        &Pose::rest(),
    )
    .unwrap();
    assert!(!sol.reached);
    assert_eq!(sol.causes, vec![IkCause::OutOfPlane]);
    assert!(sol.achieved_position.z.abs() < 1.0e-5);
    assert!((sol.residual_distance - 0.5).abs() < 1.0e-4);
}

/// AC2 limit-bound known answers (planar): a knee limited
/// to ±45° against the (1,1,0) pole branch clamps j2 to
/// −45° and lands the effector at (cos45°, 1+sin45°); a
/// hip limited to [0°,45°] clamps j1 to 45°, re-solves j2
/// to 0° and lands at (√2, √2). Both report the binding
/// joint and are not reached.
#[test]
fn planar_joint_limits_bind_with_known_residuals() {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let target = ContactTarget::new(meters(1.0, 1.0, 0.0)).with_pole([-1.0, 1.0, 0.0]);

    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-45.0, 45.0));
    let sol = solve_two_bone(&rig, &planar_chain(1.0), &target, &Pose::rest()).unwrap();
    assert!(!sol.reached);
    assert_eq!(
        sol.causes,
        vec![IkCause::JointLimit {
            joint: JointId::new("j2")
        }]
    );
    assert_angle_deg(&sol, "j2", -45.0);
    assert_vec(sol.achieved_position, Vec3::new(s, 1.0 + s, 0.0));
    assert!((sol.residual_distance - 0.765_367).abs() < 1.0e-3);

    let rig = planar_rig(rev_z(0.0, 45.0), rev_z(-180.0, 180.0));
    let sol = solve_two_bone(&rig, &planar_chain(1.0), &target, &Pose::rest()).unwrap();
    assert!(!sol.reached);
    assert_eq!(
        sol.causes,
        vec![IkCause::JointLimit {
            joint: JointId::new("j1")
        }]
    );
    assert_angle_deg(&sol, "j1", 45.0);
    assert_angle_deg(&sol, "j2", 0.0);
    assert_vec(sol.achieved_position, Vec3::new(2.0 * s, 2.0 * s, 0.0));
}

fn spherical_root_rig(
    twist_axis: [f32; 3],
    swing_deg: f32,
    twist_min_deg: f32,
    twist_max_deg: f32,
) -> Rig {
    planar_rig(
        JointKind::Spherical {
            twist_axis,
            swing_max: Radian::from_degrees(swing_deg),
            twist_min: Radian::from_degrees(twist_min_deg),
            twist_max: Radian::from_degrees(twist_max_deg),
        },
        rev_z(-180.0, 180.0),
    )
}

/// AC1 property (spherical root): 3D targets inside reach
/// solve and round-trip through FK within tolerance, with
/// segment lengths preserved and the elbow hinge axis
/// perpendicular to both segments (the bend-plane normal).
#[test]
fn spherical_root_3d_targets_round_trip() {
    let rig = spherical_root_rig([1.0, 0.0, 0.0], 180.0, -180.0, 180.0);
    let chain = planar_chain(1.0);
    for target_pos in [
        Vec3::new(0.5, 0.5, 1.0),
        Vec3::new(0.3, -0.8, 0.9),
        Vec3::new(-1.2, 0.4, 0.6),
        Vec3::new(0.0, 0.0, 1.5),
    ] {
        let target = ContactTarget::new(meters(target_pos.x, target_pos.y, target_pos.z))
            .with_pole([0.0, 1.0, 0.0]);
        let sol = solve_two_bone(&rig, &chain, &target, &Pose::rest()).unwrap();
        assert!(sol.reached, "{target_pos:?}: causes {:?}", sol.causes);
        assert_vec(sol.achieved_position, target_pos);
        // Fresh FK agrees with the reported point exactly
        // (deterministic evaluation of the same pose).
        let fresh = fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::X);
        assert_eq!(fresh, sol.achieved_position, "{target_pos:?}");
        // Segments preserved; hinge axis ⊥ both segments.
        let world = rig.evaluate(&sol.pose).unwrap();
        let a = world.bone("upper").unwrap().world.translation;
        let b = world.bone("fore").unwrap().world.translation;
        let c = sol.achieved_position;
        assert!(((b - a).length() - 1.0).abs() < 1.0e-5, "{target_pos:?}");
        assert!(((c - b).length() - 1.0).abs() < 1.0e-5, "{target_pos:?}");
        let hinge_world = world.bone("upper").unwrap().world.apply_vector(Vec3::Z);
        assert!(
            hinge_world.dot(b - a).abs() < 1.0e-4,
            "{target_pos:?} hinge·upper"
        );
        assert!(
            hinge_world.dot(c - b).abs() < 1.0e-4,
            "{target_pos:?} hinge·fore"
        );
        // The spherical joint carries a rotation value.
        assert!(matches!(
            sol.joint_value("j1"),
            Some(JointValue::Rotation(_))
        ));
    }
}

/// AC2 limit-bound known answers (spherical root): the
/// (1,1,0) pole branch needs a 90° root rotation. With the
/// twist axis X and a 30° swing cap it clamps to Rz(30°)
/// (j2 re-solves to 45°) and lands at Rz(30°)·(1,0,0) plus
/// a 75° forearm; with the twist axis Z and a ±45° twist
/// cap it clamps to Rz(45°) (j2 = 0°) and lands at (√2,√2).
/// Each reports its binding limit and is not reached.
#[test]
fn spherical_swing_and_twist_limits_bind() {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let target = ContactTarget::new(meters(1.0, 1.0, 0.0)).with_pole([-1.0, 1.0, 0.0]);

    let rig = spherical_root_rig([1.0, 0.0, 0.0], 30.0, -180.0, 180.0);
    let sol = solve_two_bone(&rig, &planar_chain(1.0), &target, &Pose::rest()).unwrap();
    assert!(!sol.reached);
    assert_eq!(
        sol.causes,
        vec![IkCause::SwingLimit {
            joint: JointId::new("j1")
        }]
    );
    assert_angle_deg(&sol, "j2", 45.0);
    let s75 = 75.0_f32.to_radians().sin();
    assert_vec(
        sol.achieved_position,
        Vec3::new(
            30.0_f32.to_radians().cos() + 75.0_f32.to_radians().cos(),
            0.5 + s75,
            0.0,
        ),
    );
    let fresh = fk_point(&rig, &sol.pose, Affine3::identity(), "fore", Vec3::X);
    assert_eq!(fresh, sol.achieved_position);

    let rig = spherical_root_rig([0.0, 0.0, 1.0], 180.0, -45.0, 45.0);
    let sol = solve_two_bone(&rig, &planar_chain(1.0), &target, &Pose::rest()).unwrap();
    assert!(!sol.reached);
    assert_eq!(
        sol.causes,
        vec![IkCause::TwistLimit {
            joint: JointId::new("j1")
        }]
    );
    assert_angle_deg(&sol, "j2", 0.0);
    assert_vec(sol.achieved_position, Vec3::new(2.0 * s, 2.0 * s, 0.0));
}

/// Invalid inputs are rejected with stable codes, before
/// any solving: non-finite/zero target data, unknown or
/// mislinked chain bones, unsupported joint combinations
/// and rest geometry, a degenerate effector, a cyclic rig
/// (inherited SAI-085 code), a non-finite base pose and a
/// singular root placement.
#[test]
fn invalid_inputs_rejected_with_stable_codes() {
    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let chain = planar_chain(1.0);
    let good = ContactTarget::new(meters(1.0, 1.0, 0.0));
    let code = |err: IkError| err.code;

    let bad = ContactTarget::new(meters(f32::NAN, 0.0, 0.0));
    assert_eq!(
        code(solve_two_bone(&rig, &chain, &bad, &Pose::rest()).unwrap_err()),
        INVALID_TARGET
    );
    let bad = good.clone().with_pole([0.0, 0.0, 0.0]);
    assert_eq!(
        code(solve_two_bone(&rig, &chain, &bad, &Pose::rest()).unwrap_err()),
        INVALID_TARGET
    );
    let bad = good.clone().with_pole([f32::INFINITY, 0.0, 0.0]);
    assert_eq!(
        code(solve_two_bone(&rig, &chain, &bad, &Pose::rest()).unwrap_err()),
        INVALID_TARGET
    );
    let bad = good.clone().with_orientation([0.0, 0.0, 0.0, 0.0]);
    assert_eq!(
        code(solve_two_bone(&rig, &chain, &bad, &Pose::rest()).unwrap_err()),
        INVALID_TARGET
    );

    let bad_chain =
        TwoBoneChain::new("root", "upper", "ghost").with_effector(meters(1.0, 0.0, 0.0));
    assert_eq!(
        code(solve_two_bone(&rig, &bad_chain, &good, &Pose::rest()).unwrap_err()),
        INVALID_CHAIN
    );
    let bad_chain = TwoBoneChain::new("upper", "root", "fore").with_effector(meters(1.0, 0.0, 0.0));
    assert_eq!(
        code(solve_two_bone(&rig, &bad_chain, &good, &Pose::rest()).unwrap_err()),
        INVALID_CHAIN
    );

    // Degenerate: default effector (fore origin) sits on the
    // fore pivot — the forearm segment has zero length.
    let bad_chain = TwoBoneChain::new("root", "upper", "fore");
    assert_eq!(
        code(solve_two_bone(&rig, &bad_chain, &good, &Pose::rest()).unwrap_err()),
        DEGENERATE_CHAIN
    );

    // Unsupported combinations.
    let fixed_rig = planar_rig(JointKind::Fixed, rev_z(-180.0, 180.0));
    assert_eq!(
        code(solve_two_bone(&fixed_rig, &chain, &good, &Pose::rest()).unwrap_err()),
        UNSUPPORTED_CHAIN
    );
    let prismatic_rig = planar_rig(
        rev_z(-180.0, 180.0),
        JointKind::Prismatic {
            axis: [1.0, 0.0, 0.0],
            min: Meter(0.0),
            max: Meter(1.0),
        },
    );
    assert_eq!(
        code(solve_two_bone(&prismatic_rig, &chain, &good, &Pose::rest()).unwrap_err()),
        UNSUPPORTED_CHAIN
    );
    let skewed_rig = planar_rig(
        rev_z(-180.0, 180.0),
        JointKind::Revolute {
            axis: [0.0, 1.0, 0.0],
            min: Radian::from_degrees(-180.0),
            max: Radian::from_degrees(180.0),
        },
    );
    assert_eq!(
        code(solve_two_bone(&skewed_rig, &chain, &good, &Pose::rest()).unwrap_err()),
        UNSUPPORTED_CHAIN
    );
    // Segment along its hinge axis: fore rest along +Z.
    let mut along_rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    along_rig.bones[2].rest_translation = meters(0.0, 0.0, 1.0);
    assert_eq!(
        code(solve_two_bone(&along_rig, &chain, &good, &Pose::rest()).unwrap_err()),
        UNSUPPORTED_CHAIN
    );

    // Inherited rig defects keep their codes.
    let cyclic = Rig {
        bones: vec![
            Bone::new("a", "i-a", Some(BoneId::new("b")), meters(0.0, 0.0, 0.0)),
            Bone::new("b", "i-b", Some(BoneId::new("a")), meters(1.0, 0.0, 0.0)),
        ],
        joints: vec![
            Joint {
                id: JointId::new("ja"),
                parent_bone: BoneId::new("b"),
                child_bone: BoneId::new("a"),
                kind: JointKind::Fixed,
            },
            Joint {
                id: JointId::new("jb"),
                parent_bone: BoneId::new("a"),
                child_bone: BoneId::new("b"),
                kind: JointKind::Fixed,
            },
        ],
        attachments: vec![],
    };
    let err = solve_two_bone(&cyclic, &chain, &good, &Pose::rest()).unwrap_err();
    assert_eq!(err.code, RIG_CYCLE, "{err}");

    let bad_pose = Pose::rest().with_angle("j1", Radian(f32::NAN));
    assert_eq!(
        code(solve_two_bone(&rig, &chain, &good, &bad_pose).unwrap_err()),
        crate::motion::rig::INVALID_POSE
    );

    let singular_root = Affine3 {
        linear: Mat3::ZERO,
        translation: Vec3::ZERO,
    };
    assert_eq!(
        code(solve_two_bone_from(&rig, &chain, &good, &Pose::rest(), singular_root).unwrap_err()),
        INVALID_ROOT_PLACEMENT
    );
}

/// Orientation targets are verified, not solved for: the
/// orientation FK reports for the position solution passes,
/// an orientation rotated 90° further reports
/// `OrientationUnmet` with the position still reached.
#[test]
fn orientation_target_verified_not_claimed() {
    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let chain = planar_chain(1.0);
    let target = ContactTarget::new(meters(1.0, 1.0, 0.0));
    let first = solve_two_bone(&rig, &chain, &target, &Pose::rest()).unwrap();
    let world = rig.evaluate(&first.pose).unwrap();
    let end_q = Quat::from_mat3(&world.bone("fore").unwrap().world.linear);
    let with_q = [end_q.x, end_q.y, end_q.z, end_q.w];

    let sol = solve_two_bone(
        &rig,
        &chain,
        &target.clone().with_orientation(with_q),
        &Pose::rest(),
    )
    .unwrap();
    assert!(sol.reached, "causes: {:?}", sol.causes);
    assert!(sol.orientation_residual.unwrap() <= ORIENTATION_TOLERANCE);

    let rotated = Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2) * end_q;
    let sol = solve_two_bone(
        &rig,
        &chain,
        &target.with_orientation([rotated.x, rotated.y, rotated.z, rotated.w]),
        &Pose::rest(),
    )
    .unwrap();
    assert!(!sol.reached);
    assert_eq!(sol.causes, vec![IkCause::OrientationUnmet]);
    assert!(sol.residual_distance <= POSITION_TOLERANCE);
    let angle = sol.orientation_residual.unwrap();
    assert!(
        (angle - std::f32::consts::FRAC_PI_2).abs() < 1.0e-3,
        "angle {angle}"
    );
}

fn ball_joint(id: &str, parent: &str, child: &str) -> Joint {
    Joint {
        id: JointId::new(id),
        parent_bone: BoneId::new(parent),
        child_bone: BoneId::new(child),
        kind: JointKind::Spherical {
            twist_axis: [0.0, 1.0, 0.0],
            swing_max: Radian(std::f32::consts::PI),
            twist_min: Radian(-std::f32::consts::PI),
            twist_max: Radian(std::f32::consts::PI),
        },
    }
}

fn hinge_x(id: &str, parent: &str, child: &str) -> Joint {
    Joint {
        id: JointId::new(id),
        parent_bone: BoneId::new(parent),
        child_bone: BoneId::new(child),
        kind: JointKind::Revolute {
            axis: [1.0, 0.0, 0.0],
            min: Radian::from_degrees(-150.0),
            max: Radian::from_degrees(150.0),
        },
    }
}

/// Mini humanoid in rest (limbs pointing down −Y, character
/// facing +Z): pelvis → torso (fixed), spherical hips and
/// shoulders, hinge knees/elbows about X. Legs are 1 m + 1 m
/// with the foot contact point 1 m past the shin origin in
/// the shin frame; arms 0.8 m + 0.8 m likewise.
fn humanoid_rig() -> Rig {
    let down = |id: &str, inst: &str, parent: &str, rest: [Meter; 3]| {
        Bone::new(id, inst, Some(BoneId::new(parent)), rest)
    };
    Rig {
        bones: vec![
            Bone::new("pelvis", "i-pelvis", None, meters(0.0, 0.0, 0.0)),
            down("torso", "i-torso", "pelvis", meters(0.0, 0.5, 0.0)),
            down("thigh_l", "i-thigh-l", "pelvis", meters(-0.25, 0.0, 0.0)),
            down("shin_l", "i-shin-l", "thigh_l", meters(0.0, -1.0, 0.0)),
            down("thigh_r", "i-thigh-r", "pelvis", meters(0.25, 0.0, 0.0)),
            down("shin_r", "i-shin-r", "thigh_r", meters(0.0, -1.0, 0.0)),
            down("upper_l", "i-upper-l", "torso", meters(-0.55, 0.35, 0.0)),
            down("fore_l", "i-fore-l", "upper_l", meters(0.0, -0.8, 0.0)),
            down("upper_r", "i-upper-r", "torso", meters(0.55, 0.35, 0.0)),
            down("fore_r", "i-fore-r", "upper_r", meters(0.0, -0.8, 0.0)),
        ],
        joints: vec![
            Joint {
                id: JointId::new("j_torso"),
                parent_bone: BoneId::new("pelvis"),
                child_bone: BoneId::new("torso"),
                kind: JointKind::Fixed,
            },
            ball_joint("j_hip_l", "pelvis", "thigh_l"),
            hinge_x("j_knee_l", "thigh_l", "shin_l"),
            ball_joint("j_hip_r", "pelvis", "thigh_r"),
            hinge_x("j_knee_r", "thigh_r", "shin_r"),
            ball_joint("j_shoulder_l", "torso", "upper_l"),
            hinge_x("j_elbow_l", "upper_l", "fore_l"),
            ball_joint("j_shoulder_r", "torso", "upper_r"),
            hinge_x("j_elbow_r", "upper_r", "fore_r"),
        ],
        attachments: vec![],
    }
}

fn leg_chain(side: &str) -> TwoBoneChain {
    TwoBoneChain::new("pelvis", format!("thigh_{side}"), format!("shin_{side}"))
        .with_effector(meters(0.0, -1.0, 0.0))
}

fn arm_chain(side: &str) -> TwoBoneChain {
    TwoBoneChain::new("torso", format!("upper_{side}"), format!("fore_{side}"))
        .with_effector(meters(0.0, -0.8, 0.0))
}

fn pelvis_at() -> Affine3 {
    Affine3 {
        linear: Mat3::IDENTITY,
        translation: Vec3::new(0.0, 1.6, 0.0),
    }
}

/// AC2 foot and hand targets: both feet planted and both
/// hands on targets solve together in one multi solve, FK
/// confirms every contact point, and no conflict exists
/// between the four disjoint chains.
#[test]
fn foot_and_hand_targets_solve_together() {
    let rig = humanoid_rig();
    let root = pelvis_at();
    let targets: Vec<(TwoBoneChain, ContactTarget)> = vec![
        (
            leg_chain("l"),
            ContactTarget::new(meters(-0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
        (
            leg_chain("r"),
            ContactTarget::new(meters(0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
        (
            arm_chain("l"),
            ContactTarget::new(meters(-0.85, 1.1, 0.4)).with_pole([0.0, -0.2, -1.0]),
        ),
        (
            arm_chain("r"),
            ContactTarget::new(meters(0.85, 1.1, 0.4)).with_pole([0.0, -0.2, -1.0]),
        ),
    ];
    let multi = solve_targets_from(&rig, &targets, &Pose::rest(), root).unwrap();
    assert!(
        multi.reached,
        "outcomes: {:?}",
        multi.outcomes.iter().map(|o| &o.causes).collect::<Vec<_>>()
    );
    assert!(multi.conflicts.is_empty());
    assert_eq!(multi.outcomes.len(), 4);
    // FK confirms the four contact points on the merged pose.
    assert_vec(
        fk_point(&rig, &multi.pose, root, "shin_l", Vec3::new(0.0, -1.0, 0.0)),
        Vec3::new(-0.25, 0.05, 0.15),
    );
    assert_vec(
        fk_point(&rig, &multi.pose, root, "shin_r", Vec3::new(0.0, -1.0, 0.0)),
        Vec3::new(0.25, 0.05, 0.15),
    );
    assert_vec(
        fk_point(&rig, &multi.pose, root, "fore_l", Vec3::new(0.0, -0.8, 0.0)),
        Vec3::new(-0.85, 1.1, 0.4),
    );
    assert_vec(
        fk_point(&rig, &multi.pose, root, "fore_r", Vec3::new(0.0, -0.8, 0.0)),
        Vec3::new(0.85, 1.1, 0.4),
    );
    // Every reported achieved point matches fresh FK exactly.
    for (i, (_, target)) in targets.iter().enumerate() {
        let bone = ["shin_l", "shin_r", "fore_l", "fore_r"][i];
        let local = if i < 2 {
            Vec3::new(0.0, -1.0, 0.0)
        } else {
            Vec3::new(0.0, -0.8, 0.0)
        };
        assert_eq!(
            fk_point(&rig, &multi.pose, root, bone, local),
            multi.outcomes[i].achieved_position
        );
        assert_vec(
            multi.outcomes[i].achieved_position,
            meters_vec(&target.position),
        );
    }
}

/// AC2 conflicting targets are reported, not silently
/// satisfied: two different targets on the same leg chain
/// conflict by their shared hip joint, both keep the base
/// pose (the rest leg), and the other leg still solves.
#[test]
fn conflicting_targets_are_reported_not_satisfied() {
    let rig = humanoid_rig();
    let root = pelvis_at();
    let targets: Vec<(TwoBoneChain, ContactTarget)> = vec![
        (
            leg_chain("l"),
            ContactTarget::new(meters(-0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
        (
            leg_chain("l"),
            ContactTarget::new(meters(0.4, 0.3, 0.5)).with_pole([0.0, 0.0, 1.0]),
        ),
        (
            leg_chain("r"),
            ContactTarget::new(meters(0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
    ];
    let multi = solve_targets_from(&rig, &targets, &Pose::rest(), root).unwrap();
    assert!(!multi.reached);
    assert_eq!(multi.conflicts.len(), 1, "{:?}", multi.conflicts);
    let conflict = &multi.conflicts[0];
    assert_eq!((conflict.first, conflict.second), (0, 1));
    assert_eq!(conflict.joint, JointId::new("j_hip_l"));
    assert!(!multi.outcomes[0].reached);
    assert!(!multi.outcomes[1].reached);
    assert_eq!(
        multi.outcomes[0].causes,
        vec![IkCause::TargetConflict { other: 1 }]
    );
    assert_eq!(
        multi.outcomes[1].causes,
        vec![IkCause::TargetConflict { other: 0 }]
    );
    // The conflicted leg kept the base (rest) pose: at rest
    // its foot point is (-0.25, -0.4, 0) under this placement.
    assert_vec(
        multi.outcomes[0].achieved_position,
        Vec3::new(-0.25, -0.4, 0.0),
    );
    assert!(!multi.pose.values.contains_key(&JointId::new("j_hip_l")));
    assert!(!multi.pose.values.contains_key(&JointId::new("j_knee_l")));
    // The disjoint right leg solved normally.
    assert!(
        multi.outcomes[2].reached,
        "causes: {:?}",
        multi.outcomes[2].causes
    );
    assert_vec(
        multi.outcomes[2].achieved_position,
        Vec3::new(0.25, 0.05, 0.15),
    );
}

/// AC3 planted feet in side view, arched pose, and wide
/// front stance: feet keep their planted targets while the
/// pelvis placement changes (upright, then rotated −20°
/// about X — an arch), knees bend forward (+Z, the side
/// view's sagittal plane) clear of the hip–foot line, and a
/// wider stance plants the same way in front view.
#[test]
fn planted_feet_arched_wide_and_side_view() {
    let rig = humanoid_rig();
    let foot_l = ContactTarget::new(meters(-0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]);
    let foot_r = ContactTarget::new(meters(0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]);

    let check_planted =
        |root: Affine3, targets: &[(TwoBoneChain, ContactTarget)], sagittal: bool| {
            let multi = solve_targets_from(&rig, targets, &Pose::rest(), root).unwrap();
            assert!(
                multi.reached,
                "causes: {:?}",
                multi.outcomes.iter().map(|o| &o.causes).collect::<Vec<_>>()
            );
            let world = rig.evaluate_from(&multi.pose, root).unwrap();
            for (side, target) in [("l", &targets[0].1), ("r", &targets[1].1)] {
                let shin = format!("shin_{side}");
                let thigh = format!("thigh_{side}");
                let foot = world
                    .bone(&shin)
                    .unwrap()
                    .world
                    .apply_point(Vec3::new(0.0, -1.0, 0.0));
                assert_vec(foot, meters_vec(&target.position));
                let knee = world.bone(&shin).unwrap().world.translation;
                let hip = world.bone(&thigh).unwrap().world.translation;
                {
                    assert!(
                        knee.z > foot.z + 0.1,
                        "knee {knee:?} not forward of foot {foot:?}"
                    );
                    if sagittal {
                        // Side view: the bend stays sagittal —
                        // the knee keeps the hip's x (poles
                        // point +Z, feet below the hips). The
                        // wide front stance legitimately angles
                        // the knee along the hip→foot line.
                        assert!(
                            (knee.x - hip.x).abs() < 0.05,
                            "knee drifted sideways: {knee:?} vs hip {hip:?}"
                        );
                    }
                    // Bent: knee clear of the hip–foot midpoint.
                    let mid = (hip + foot) / 2.0;
                    assert!(
                        (knee - mid).length() > 0.1,
                        "knee nearly straight: {knee:?}"
                    );
                }
            }
            multi
        };

    let upright = pelvis_at();
    let pair: Vec<(TwoBoneChain, ContactTarget)> = vec![
        (leg_chain("l"), foot_l.clone()),
        (leg_chain("r"), foot_r.clone()),
    ];
    check_planted(upright, &pair, true);

    // Arched pelvis: rotated about X, hips moved — the same
    // planted targets still reach with bent knees forward.
    let arched = Affine3 {
        linear: Mat3::from_quat(Quat::from_axis_angle(Vec3::X, -20.0_f32.to_radians())),
        translation: Vec3::new(0.0, 1.55, 0.02),
    };
    check_planted(arched, &pair, true);

    // Wide front stance.
    let wide: Vec<(TwoBoneChain, ContactTarget)> = vec![
        (
            leg_chain("l"),
            ContactTarget::new(meters(-0.5, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
        (
            leg_chain("r"),
            ContactTarget::new(meters(0.5, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
    ];
    check_planted(upright, &wide, false);
}

/// AC3 mirror and reordered samples: the symmetric stance
/// mirrors exactly (knees negate in x, share y and z), a
/// planar target mirrored across the X axis negates its
/// elbow angle, FK-derived targets solved in shuffled
/// order give bit-identical poses to natural order, and
/// swapping a multi-solve's target order merges identically.
#[test]
fn mirror_and_reordered_samples() {
    let rig = humanoid_rig();
    let root = pelvis_at();
    let pair: Vec<(TwoBoneChain, ContactTarget)> = vec![
        (
            leg_chain("l"),
            ContactTarget::new(meters(-0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
        (
            leg_chain("r"),
            ContactTarget::new(meters(0.25, 0.05, 0.15)).with_pole([0.0, 0.0, 1.0]),
        ),
    ];
    let multi = solve_targets_from(&rig, &pair, &Pose::rest(), root).unwrap();
    let world = rig.evaluate_from(&multi.pose, root).unwrap();
    let knee_l = world.bone("shin_l").unwrap().world.translation;
    let knee_r = world.bone("shin_r").unwrap().world.translation;
    assert!(
        (knee_l.x + knee_r.x).abs() < 1.0e-4,
        "{knee_l:?} vs {knee_r:?}"
    );
    assert!((knee_l.y - knee_r.y).abs() < 1.0e-4);
    assert!((knee_l.z - knee_r.z).abs() < 1.0e-4);

    // Swapped multi order merges to the same joint values.
    let swapped: Vec<(TwoBoneChain, ContactTarget)> = vec![pair[1].clone(), pair[0].clone()];
    let multi2 = solve_targets_from(&rig, &swapped, &Pose::rest(), root).unwrap();
    assert_eq!(multi.pose.values, multi2.pose.values);

    // Planar mirror: (1,1,0) → j2 +90°; (1,−1,0) → j2 −90°.
    let prig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let pchain = planar_chain(1.0);
    let up = solve_two_bone(
        &prig,
        &pchain,
        &ContactTarget::new(meters(1.0, 1.0, 0.0)),
        &Pose::rest(),
    )
    .unwrap();
    let down = solve_two_bone(
        &prig,
        &pchain,
        &ContactTarget::new(meters(1.0, -1.0, 0.0)),
        &Pose::rest(),
    )
    .unwrap();
    assert_angle_deg(&up, "j2", 90.0);
    assert_angle_deg(&down, "j2", -90.0);
    assert_angle_deg(&down, "j1", 0.0);

    // Reordered samples: targets derived from FK poses,
    // solved shuffled, must reproduce the natural-order
    // poses bit for bit (the solver keeps no state).
    let samples: [(f32, f32); 5] = [
        (0.0, 90.0),
        (90.0, -90.0),
        (45.0, 30.0),
        (-60.0, 120.0),
        (120.0, -45.0),
    ];
    let mut targets: Vec<ContactTarget> = Vec::new();
    for (a1, a2) in samples {
        let pose = Pose::rest()
            .with_angle("j1", Radian::from_degrees(a1))
            .with_angle("j2", Radian::from_degrees(a2));
        let point = fk_point(&prig, &pose, Affine3::identity(), "fore", Vec3::X);
        let knee = fk_point(&prig, &pose, Affine3::identity(), "fore", Vec3::ZERO);
        targets.push(
            ContactTarget::new(meters(point.x, point.y, point.z))
                .with_pole([knee.x, knee.y, knee.z]),
        );
    }
    let natural: Vec<IkSolution> = targets
        .iter()
        .map(|t| solve_two_bone(&prig, &pchain, t, &Pose::rest()).unwrap())
        .collect();
    for &idx in &[3usize, 0, 4, 1, 2] {
        let shuffled = solve_two_bone(&prig, &pchain, &targets[idx], &Pose::rest()).unwrap();
        assert!(shuffled.reached, "sample {idx}: {:?}", shuffled.causes);
        assert_eq!(
            shuffled.pose.values, natural[idx].pose.values,
            "sample {idx} differs by order"
        );
    }
}

/// SAI-048 seam: a too-small budget and a cancelled token
/// abort single and multi solves with their stable codes
/// and no solution; an unlimited context agrees with the
/// plain entry point exactly.
#[test]
fn context_budget_and_cancellation_abort_solves() {
    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let chain = planar_chain(1.0);
    let target = ContactTarget::new(meters(1.0, 1.0, 0.0));

    let tiny = OperationContext::new(1);
    let err = solve_two_bone_with_context(
        &rig,
        &chain,
        &target,
        &Pose::rest(),
        Affine3::identity(),
        &tiny,
    )
    .unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);

    let ctx = OperationContext::new(100);
    ctx.token().cancel();
    let err = solve_two_bone_with_context(
        &rig,
        &chain,
        &target,
        &Pose::rest(),
        Affine3::identity(),
        &ctx,
    )
    .unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);

    let plain = solve_two_bone(&rig, &chain, &target, &Pose::rest()).unwrap();
    let via_ctx = solve_two_bone_with_context(
        &rig,
        &chain,
        &target,
        &Pose::rest(),
        Affine3::identity(),
        &OperationContext::unlimited(),
    )
    .unwrap();
    assert_eq!(plain, via_ctx);

    let targets = vec![(chain.clone(), target.clone())];
    let tiny = OperationContext::new(1);
    let err = solve_targets_with_context(&rig, &targets, &Pose::rest(), Affine3::identity(), &tiny)
        .unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
}

/// Wire forms round-trip, and an empty multi solve is the
/// base pose reached vacuously (no FK, no charges needed).
#[test]
fn serde_roundtrip_and_empty_multi() {
    let chain = planar_chain(1.0);
    let text = serde_json::to_string(&chain).unwrap();
    let back: TwoBoneChain = serde_json::from_str(&text).unwrap();
    assert_eq!(back, chain);

    let target = ContactTarget::new(meters(1.0, 2.0, 3.0))
        .with_pole([0.0, 1.0, 0.0])
        .with_orientation([0.0, 0.0, 0.0, 1.0]);
    let text = serde_json::to_string(&target).unwrap();
    let back: ContactTarget = serde_json::from_str(&text).unwrap();
    assert_eq!(back, target);

    let rig = planar_rig(rev_z(-180.0, 180.0), rev_z(-180.0, 180.0));
    let base = Pose::rest().with_angle("j1", Radian::from_degrees(10.0));
    let multi = solve_targets(&rig, &[], &base).unwrap();
    assert!(multi.reached);
    assert!(multi.outcomes.is_empty() && multi.conflicts.is_empty());
    assert_eq!(multi.pose, base);
}
