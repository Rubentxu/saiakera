use super::*;
use crate::geometry::Radian;
use crate::modules::{Assembly, Camera, CameraMode, Form, Instance, Road, resolve};
use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};

const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
const HALF_PI: f32 = std::f32::consts::FRAC_PI_2;

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn assert_vec(actual: Vec3, expected: Vec3) {
    assert!(
        (actual - expected).length() < 1e-5,
        "expected {expected:?}, got {actual:?}"
    );
}

fn inst(id: &str, form: Form, position: [f32; 3]) -> Instance {
    let (size, radius) = match form {
        Form::Box => (Some([1.0, 1.0, 1.0]), None),
        Form::Sphere => (None, Some(0.5)),
    };
    Instance {
        id: id.to_string(),
        form,
        size,
        radius,
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    }
}

fn assembly(instances: Vec<Instance>) -> Assembly {
    Assembly {
        version: 1,
        name: "t".to_string(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-1.5, 1.5],
        },
        camera: Camera {
            eye: [0.0, 24.0, 0.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: Some([0.0, 0.0, -1.0]),
            mode: CameraMode::Fixed,
        },
        subject: instances[0].id.clone(),
        instances,
        rig: None,
        clip: None,
        motion_track: None,
    }
}

/// Root at the origin and one child at rest `x` along +X,
/// driven by `kind` through joint `j1`.
fn two_bone_rig(kind: JointKind) -> Rig {
    Rig {
        bones: vec![
            Bone::new("root", "i-root", None, meters(0.0, 0.0, 0.0)),
            Bone::new(
                "child",
                "i-child",
                Some(BoneId::new("root")),
                meters(1.0, 0.0, 0.0),
            ),
        ],
        joints: vec![Joint {
            id: JointId::new("j1"),
            parent_bone: BoneId::new("root"),
            child_bone: BoneId::new("child"),
            kind,
        }],
        attachments: vec![],
    }
}

fn revolute_z(min_deg: f32, max_deg: f32) -> JointKind {
    JointKind::Revolute {
        axis: [0.0, 0.0, 1.0],
        min: Radian::from_degrees(min_deg),
        max: Radian::from_degrees(max_deg),
    }
}

fn chain_scene() -> Assembly {
    let mut torso = inst("torso-1", Form::Box, [0.0, 0.0, 0.0]);
    torso.actor = Some("hero".to_string());
    torso.part = Some("torso".to_string());
    let mut arm = inst("arm-1", Form::Sphere, [1.0, 0.0, 0.0]);
    arm.parent = Some("torso-1".to_string());
    arm.actor = Some("hero".to_string());
    arm.part = Some("arm".to_string());
    let mut tool = inst("tool-1", Form::Box, [5.0, 5.0, 5.0]);
    tool.actor = Some("hero".to_string());
    tool.part = Some("tool".to_string());
    assembly(vec![torso, arm, tool])
}

fn chain_rig() -> Rig {
    let mut rig = two_bone_rig(revolute_z(-180.0, 180.0));
    rig.bones[0] = Bone::new("torso", "torso-1", None, meters(0.0, 0.0, 0.0));
    rig.bones[1] = Bone::new(
        "arm",
        "arm-1",
        Some(BoneId::new("torso")),
        meters(1.0, 0.0, 0.0),
    );
    rig.joints[0].parent_bone = BoneId::new("torso");
    rig.joints[0].child_bone = BoneId::new("arm");
    rig.attachments = vec![Attachment::new(
        "tool",
        "torso",
        "tool-1",
        meters(0.0, 1.0, 0.0),
    )];
    rig
}

/// AC1: the rig reuses canonical TRS, pivots and actor
/// identity — bones name host instances, the rest pose
/// reproduces the SAI-070 resolver worlds exactly, identity
/// comes from the hosts, and a bone pivot stays invariant
/// under its joint rotation (the proximal joint anchor).
#[test]
fn rig_reuses_pivots_and_actor_identity_rest_pose_matches_resolver() {
    let scene = chain_scene();
    let rig = chain_rig();
    scene.validate().unwrap();
    rig.validate().unwrap();
    rig.validate_against(&scene).unwrap();

    let resolved = resolve(&scene);
    let world = rig.evaluate_on(&scene, &Pose::rest()).unwrap();
    for (bone_id, instance_id) in [("torso", "torso-1"), ("arm", "arm-1")] {
        let bone_world = world.bone(bone_id).unwrap();
        assert_eq!(bone_world.instance, instance_id);
        let expected = resolved.iter().find(|r| r.id == instance_id).unwrap();
        assert_vec(bone_world.world.translation, expected.world);
        assert_eq!(bone_world.world.linear, expected.world_linear);
        assert_eq!(bone_world.actor, expected.actor);
        assert_eq!(bone_world.part, expected.part);
    }
    // The attachment follows the torso bone frame rigidly.
    assert_vec(
        world.attachment("tool").unwrap().world.translation,
        Vec3::new(0.0, 1.0, 0.0),
    );

    // Pivot reuse: child rest (2,0,0), pivot (1,0,0), joint
    // 180 degrees about Y. The pivot lands at rest+pivot
    // (3,0,0) — invariant — while the origin orbits to (4,0,0).
    let mut pivoted = two_bone_rig(revolute_z(-180.0, 180.0));
    pivoted.bones[1].rest_translation = meters(2.0, 0.0, 0.0);
    pivoted.bones[1].pivot = meters(1.0, 0.0, 0.0);
    pivoted.joints[0].kind = JointKind::Revolute {
        axis: [0.0, 1.0, 0.0],
        min: Radian(-std::f32::consts::PI),
        max: Radian(std::f32::consts::PI),
    };
    let pose = Pose::rest().with_angle("j1", Radian(std::f32::consts::PI));
    let out = pivoted.evaluate(&pose).unwrap();
    let child = out.bone("child").unwrap().world;
    assert_vec(child.translation, Vec3::new(4.0, 0.0, 0.0));
    assert_vec(child.apply_point(Vec3::X), Vec3::new(3.0, 0.0, 0.0));
}

/// AC1 bounded: anything that would make the rig a second
/// scene graph — a parent chain that does not mirror the
/// instances', a rest translation or pivot the host does not
/// declare, foreign identity, an attachment target that is
/// not a scene root — is rejected against the scene.
#[test]
fn validate_against_rejects_second_graph_and_identity_mismatch() {
    let scene = chain_scene();
    // Parent mirror: claim the arm bone is a root.
    let mut rig = chain_rig();
    rig.bones[1].parent = None;
    rig.joints.clear();
    let err = rig.validate_against(&scene).unwrap_err();
    assert_eq!(err.code, INVALID_RIG);
    assert!(err.path.as_deref().unwrap().ends_with(".parent"), "{err}");

    // Rest translation must be the host position.
    let mut rig = chain_rig();
    rig.bones[1].rest_translation = meters(2.0, 0.0, 0.0);
    let err = rig.validate_against(&scene).unwrap_err();
    assert_eq!(err.code, INVALID_RIG);
    assert!(
        err.path.as_deref().unwrap().contains("rest_translation"),
        "{err}"
    );

    // Declared actor must be the host effective actor.
    let mut rig = chain_rig();
    rig.bones[0].actor = Some("villain".to_string());
    let err = rig.validate_against(&scene).unwrap_err();
    assert_eq!(err.code, INVALID_RIG);
    assert!(err.path.as_deref().unwrap().ends_with(".actor"), "{err}");

    // Attachment target must be a scene root, not parented.
    let mut scene = chain_scene();
    scene.instances[2].parent = Some("torso-1".to_string());
    let err = chain_rig().validate_against(&scene).unwrap_err();
    assert_eq!(err.code, INVALID_RIG);
    assert!(
        err.path.as_deref().unwrap().contains("attachments[0]"),
        "{err}"
    );

    // Unknown host instance.
    let mut rig = chain_rig();
    rig.bones[0].instance = "ghost".to_string();
    let err = rig.validate_against(&scene).unwrap_err();
    assert_eq!(err.code, INVALID_RIG);
}

/// AC2: joint kinds validate their explicit local axes and
/// typed limits — zero/non-finite axes, inverted or
/// out-of-range angular limits, negative swing, inverted
/// twist/prismatic limits — each with its stable code.
#[test]
fn joint_axes_and_limits_are_validated() {
    let mut rig = two_bone_rig(JointKind::Revolute {
        axis: [0.0, 0.0, 0.0],
        min: Radian(-1.0),
        max: Radian(1.0),
    });
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = JointKind::Revolute {
        axis: [f32::NAN, 0.0, 0.0],
        min: Radian(-1.0),
        max: Radian(1.0),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = revolute_z(45.0, -45.0);
    let err = rig.validate().unwrap_err();
    assert_eq!(err.code, INVALID_JOINT);
    assert!(err.path.as_deref().unwrap().ends_with(".min"), "{err}");

    rig.joints[0].kind = JointKind::Revolute {
        axis: [0.0, 0.0, 1.0],
        min: Radian(-4.0),
        max: Radian(1.0),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = JointKind::Spherical {
        twist_axis: [0.0, 0.0, 0.0],
        swing_max: Radian(1.0),
        twist_min: Radian(-1.0),
        twist_max: Radian(1.0),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = JointKind::Spherical {
        twist_axis: [0.0, 0.0, 1.0],
        swing_max: Radian(-0.5),
        twist_min: Radian(-1.0),
        twist_max: Radian(1.0),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = JointKind::Spherical {
        twist_axis: [0.0, 0.0, 1.0],
        swing_max: Radian(1.0),
        twist_min: Radian(1.0),
        twist_max: Radian(-1.0),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = JointKind::Prismatic {
        axis: [1.0, 0.0, 0.0],
        min: Meter(0.5),
        max: Meter(-0.5),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    rig.joints[0].kind = JointKind::Prismatic {
        axis: [1.0, 0.0, 0.0],
        min: Meter(f32::INFINITY),
        max: Meter(1.0),
    };
    assert_eq!(rig.validate().unwrap_err().code, INVALID_JOINT);

    // A non-unit (but finite, non-zero) axis is admitted and
    // normalized before use, like SAI-070 quaternions.
    rig.joints[0].kind = JointKind::Revolute {
        axis: [0.0, 0.0, 5.0],
        min: Radian(-HALF_PI),
        max: Radian(HALF_PI),
    };
    rig.validate().unwrap();
    let pose = Pose::rest().with_angle("j1", Radian::from_degrees(90.0));
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(
        out.bone("child").unwrap().world.apply_vector(Vec3::X),
        Vec3::Y,
    );
}

/// AC2 bounded rejection: cycles, over-deep chains, over-count
/// rigs, non-finite rest data, duplicate hosts/ids, unknown
/// bones in joints and attachments, and an attachment claiming
/// a bone host — each with its stable code, never a hang.
#[test]
fn cycles_depth_counts_and_invalid_anchors_rejected() {
    // Cycle: a -> b -> a.
    let mut rig = Rig {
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
    assert_eq!(rig.validate().unwrap_err().code, RIG_CYCLE);

    // Depth: a 40-bone chain exceeds the reused cap of 32.
    let mut bones = Vec::new();
    let mut joints = Vec::new();
    for k in 0..40 {
        let parent = (k > 0).then(|| BoneId::new(format!("n{}", k - 1)));
        bones.push(Bone::new(
            format!("n{k}"),
            format!("i{k}"),
            parent,
            meters(1.0, 0.0, 0.0),
        ));
        if k > 0 {
            joints.push(Joint {
                id: JointId::new(format!("j{k}")),
                parent_bone: BoneId::new(format!("n{}", k - 1)),
                child_bone: BoneId::new(format!("n{k}")),
                kind: JointKind::Fixed,
            });
        }
    }
    rig = Rig {
        bones,
        joints,
        attachments: vec![],
    };
    assert_eq!(
        rig.validate().unwrap_err().code,
        transforms::HIERARCHY_TOO_DEEP
    );

    // Count: 65 bones exceed the reused v1 cap of 64.
    rig.bones
        .push(Bone::new("extra", "i-extra", None, meters(0.0, 0.0, 0.0)));
    for k in 0..25 {
        rig.bones.push(Bone::new(
            format!("x{k}"),
            format!("ix{k}"),
            None,
            meters(0.0, 0.0, 0.0),
        ));
    }
    assert_eq!(rig.bones.len(), 66);
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);

    // Non-finite rest translation and pivot.
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.bones[1].rest_translation = meters(f32::NAN, 0.0, 0.0);
    assert_eq!(rig.validate().unwrap_err().code, INVALID_REST);
    rig.bones[1].rest_translation = meters(1.0, 0.0, 0.0);
    rig.bones[1].pivot = meters(f32::INFINITY, 0.0, 0.0);
    assert_eq!(rig.validate().unwrap_err().code, INVALID_REST);

    // Duplicate host instance and duplicate bone id.
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.bones[1].instance = "i-root".to_string();
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.bones[1].id = BoneId::new("root");
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);

    // Joint naming an unknown bone; attachment on an unknown
    // bone; attachment claiming a bone host.
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.joints[0].child_bone = BoneId::new("ghost");
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.attachments = vec![Attachment::new(
        "a1",
        "ghost",
        "prop",
        meters(0.0, 0.0, 0.0),
    )];
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.attachments = vec![Attachment::new(
        "a1",
        "root",
        "i-child",
        meters(0.0, 0.0, 0.0),
    )];
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);

    // Non-root bone without its joint; joint parent mismatch.
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.joints.clear();
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);
    let mut rig = two_bone_rig(JointKind::Fixed);
    rig.joints[0].parent_bone = BoneId::new("child");
    assert_eq!(rig.validate().unwrap_err().code, INVALID_RIG);
}

/// AC2: pose validation rejects unknown joints, wrong-kind
/// values, values for fixed joints and non-finite values —
/// before evaluation; and a fixed joint holds its rest frame
/// exactly under any (empty) pose.
#[test]
fn pose_values_validated_against_joint_kinds() {
    let rig = two_bone_rig(revolute_z(-90.0, 90.0));
    let bad = Pose::rest().with_angle("nope", Radian(0.5));
    assert_eq!(rig.evaluate(&bad).unwrap_err().code, INVALID_POSE);
    let bad = Pose::rest().with_rotation("j1", [0.0, 0.0, S, S]);
    assert_eq!(rig.evaluate(&bad).unwrap_err().code, INVALID_POSE);
    let bad = Pose::rest().with_angle("j1", Radian(f32::NAN));
    assert_eq!(rig.evaluate(&bad).unwrap_err().code, INVALID_POSE);
    let bad = Pose::rest().with_displacement("j1", Meter(f32::INFINITY));
    assert_eq!(rig.evaluate(&bad).unwrap_err().code, INVALID_POSE);

    let rig = two_bone_rig(JointKind::Fixed);
    let bad = Pose::rest().with_angle("j1", Radian(0.0));
    assert_eq!(rig.evaluate(&bad).unwrap_err().code, INVALID_POSE);
    let out = rig.evaluate(&Pose::rest()).unwrap();
    let child = out.bone("child").unwrap().world;
    assert_vec(child.translation, Vec3::X);
    assert_eq!(child.linear, glam::Mat3::IDENTITY);
}

/// AC2 limit enforcement (known answers): a revolute pose past
/// its limits clamps to the limit angle about its axis; a
/// spherical pose decomposes into swing and twist and each
/// part clamps to its own limit (twist about Z here).
#[test]
fn revolute_and_spherical_limits_clamp_known_answers() {
    // Revolute: 90 degrees requested, limit 45 degrees about Z.
    // Child rest (1,0,0) rotates to (cos45, sin45, 0) about
    // its pivot at the origin.
    let rig = two_bone_rig(revolute_z(-45.0, 45.0));
    let pose = Pose::rest().with_angle("j1", Radian::from_degrees(90.0));
    let out = rig.evaluate(&pose).unwrap();
    let child = out.bone("child").unwrap().world;
    assert_vec(child.apply_vector(Vec3::X), Vec3::new(S, S, 0.0));
    // The origin sits on the pivot (zero pivot): it stays at
    // the rest offset while the frame rotates about it.
    assert_vec(child.translation, Vec3::X);
    assert_vec(child.apply_point(Vec3::X), Vec3::new(1.0 + S, S, 0.0));
    // Negative side clamps symmetrically.
    let pose = Pose::rest().with_angle("j1", Radian::from_degrees(-90.0));
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(
        out.bone("child").unwrap().world.apply_vector(Vec3::X),
        Vec3::new(S, -S, 0.0),
    );

    // Spherical twist: twist axis Z, twist limit plus/minus
    // 45 degrees, swing free. A 90-degree Z twist clamps to
    // 45 degrees.
    let rig = two_bone_rig(JointKind::Spherical {
        twist_axis: [0.0, 0.0, 1.0],
        swing_max: Radian(std::f32::consts::PI),
        twist_min: Radian::from_degrees(-45.0),
        twist_max: Radian::from_degrees(45.0),
    });
    let pose = Pose::rest().with_rotation("j1", [0.0, 0.0, S, S]);
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(
        out.bone("child").unwrap().world.apply_vector(Vec3::X),
        Vec3::new(S, S, 0.0),
    );

    // Spherical swing: twist axis Z (a pure X rotation has no
    // twist about Z), swing limit 45 degrees. A 90-degree X
    // swing clamps to 45 degrees about X: +Y maps to
    // (0, cos45, sin45).
    let rig = two_bone_rig(JointKind::Spherical {
        twist_axis: [0.0, 0.0, 1.0],
        swing_max: Radian::from_degrees(45.0),
        twist_min: Radian(-std::f32::consts::PI),
        twist_max: Radian(std::f32::consts::PI),
    });
    let pose = Pose::rest().with_rotation("j1", [S, 0.0, 0.0, S]);
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(
        out.bone("child").unwrap().world.apply_vector(Vec3::Y),
        Vec3::new(0.0, S, S),
    );

    // In-range spherical rotation passes through: 90 degrees
    // about Z with a 90-degree twist limit is exact.
    let pose = Pose::rest().with_rotation("j1", [0.0, 0.0, S, S]);
    let rig = two_bone_rig(JointKind::Spherical {
        twist_axis: [0.0, 0.0, 1.0],
        swing_max: Radian(std::f32::consts::PI),
        twist_min: Radian(-HALF_PI),
        twist_max: Radian(HALF_PI),
    });
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(
        out.bone("child").unwrap().world.apply_vector(Vec3::X),
        Vec3::Y,
    );
}

/// AC2: prismatic exists only as a mechanism fixture — it
/// slides the child along its declared axis, clamped to its
/// meter limits, and is the one kind that changes a segment
/// length (by exactly the clamped displacement).
#[test]
fn prismatic_fixture_slides_and_clamps_along_axis() {
    let rig = two_bone_rig(JointKind::Prismatic {
        axis: [0.0, 1.0, 0.0],
        min: Meter(0.0),
        max: Meter(0.3),
    });
    // Rest (1,0,0) plus a requested 0.5 m slide clamps to 0.3 m.
    let pose = Pose::rest().with_displacement("j1", Meter(0.5));
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(
        out.bone("child").unwrap().world.translation,
        Vec3::new(1.0, 0.3, 0.0),
    );
    // Below the minimum clamps to zero displacement (rest).
    let pose = Pose::rest().with_displacement("j1", Meter(-1.0));
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(out.bone("child").unwrap().world.translation, Vec3::X);
}

/// Three-bone chain root → mid → tip, unit segments along +X,
/// revolute joints about Z at mid and tip.
fn three_bone_rig() -> Rig {
    Rig {
        bones: vec![
            Bone::new("root", "i-root", None, meters(0.0, 0.0, 0.0)),
            Bone::new(
                "mid",
                "i-mid",
                Some(BoneId::new("root")),
                meters(1.0, 0.0, 0.0),
            ),
            Bone::new(
                "tip",
                "i-tip",
                Some(BoneId::new("mid")),
                meters(1.0, 0.0, 0.0),
            ),
        ],
        joints: vec![
            Joint {
                id: JointId::new("j1"),
                parent_bone: BoneId::new("root"),
                child_bone: BoneId::new("mid"),
                kind: revolute_z(-180.0, 180.0),
            },
            Joint {
                id: JointId::new("j2"),
                parent_bone: BoneId::new("mid"),
                child_bone: BoneId::new("tip"),
                kind: revolute_z(-180.0, 180.0),
            },
        ],
        attachments: vec![Attachment::new(
            "tool",
            "tip",
            "prop",
            meters(0.5, 0.0, 0.0),
        )],
    }
}

/// Distance between the world joint anchors of a child bone:
/// parent pivot image to child pivot image.
fn posed_segment_length(rig: &Rig, world: &RigWorld, child: &str) -> f32 {
    let bone = rig.bones.iter().find(|b| b.id.as_str() == child).unwrap();
    let parent = bone.parent.as_ref().unwrap();
    let parent_bone = rig.bones.iter().find(|b| &b.id == parent).unwrap();
    let child_anchor = world
        .bone(child)
        .unwrap()
        .world
        .apply_point(bone.pivot_vec());
    let parent_anchor = world
        .bone(parent.as_str())
        .unwrap()
        .world
        .apply_point(parent_bone.pivot_vec());
    (child_anchor - parent_anchor).length()
}

/// AC3 (known answers): FK composes joint rotations down the
/// chain — j1 = +90° about Z with j2 = −90° puts the tip at
/// (1,1,0) with identity orientation — and every segment
/// keeps its rest length within LENGTH_TOLERANCE at every pose.
#[test]
fn fk_preserves_segment_lengths_under_parent_rotation() {
    let rig = three_bone_rig();
    rig.validate().unwrap();
    assert!((rig.segment_length("mid").unwrap() - 1.0).abs() < 1e-6);
    assert!((rig.segment_length("tip").unwrap() - 1.0).abs() < 1e-6);
    assert_eq!(rig.segment_length("root"), None);

    let pose = Pose::rest()
        .with_angle("j1", Radian::from_degrees(90.0))
        .with_angle("j2", Radian::from_degrees(-90.0));
    let out = rig.evaluate(&pose).unwrap();
    assert_vec(out.bone("mid").unwrap().world.translation, Vec3::X);
    let tip = out.bone("tip").unwrap().world;
    assert_vec(tip.translation, Vec3::new(1.0, 1.0, 0.0));
    assert_vec(tip.apply_vector(Vec3::X), Vec3::X);

    // j2 = +90° instead: tip orientation is 180° about Z.
    let pose = Pose::rest()
        .with_angle("j1", Radian::from_degrees(90.0))
        .with_angle("j2", Radian::from_degrees(90.0));
    let out = rig.evaluate(&pose).unwrap();
    let tip = out.bone("tip").unwrap().world;
    assert_vec(tip.translation, Vec3::new(1.0, 1.0, 0.0));
    assert_vec(tip.apply_vector(Vec3::X), Vec3::NEG_X);

    // Length preservation across poses, rotation about two
    // different axes included via the root placement.
    let root_y90 = Affine3 {
        linear: glam::Mat3::from_quat(Quat::from_axis_angle(Vec3::Y, HALF_PI)),
        translation: Vec3::new(2.0, 0.0, 0.0),
    };
    for pose in [
        Pose::rest(),
        Pose::rest().with_angle("j1", Radian::from_degrees(37.0)),
        Pose::rest()
            .with_angle("j1", Radian::from_degrees(-123.0))
            .with_angle("j2", Radian::from_degrees(81.0)),
    ] {
        for root in [Affine3::identity(), root_y90] {
            let out = rig.evaluate_from(&pose, root).unwrap();
            for child in ["mid", "tip"] {
                let posed = posed_segment_length(&rig, &out, child);
                let rest = rig.segment_length(child).unwrap();
                assert!(
                    (posed - rest).abs() <= LENGTH_TOLERANCE,
                    "{child}: posed {posed} vs rest {rest}"
                );
            }
        }
    }
}

/// AC3: an attachment is rigid under parent rotation — its
/// world is always the bone world composed with the one fixed
/// local map, its distance to the bone anchor never changes,
/// and known answers hold at rest and at +90° about Z.
#[test]
fn attachments_are_rigid_under_parent_rotation() {
    let rig = three_bone_rig();
    let local = rig.attachments[0].local_affine();

    let rest = rig.evaluate(&Pose::rest()).unwrap();
    assert_vec(
        rest.attachment("tool").unwrap().world.translation,
        Vec3::new(2.5, 0.0, 0.0),
    );

    let pose = Pose::rest()
        .with_angle("j1", Radian::from_degrees(90.0))
        .with_angle("j2", Radian::from_degrees(-90.0));
    let posed = rig.evaluate(&pose).unwrap();
    assert_vec(
        posed.attachment("tool").unwrap().world.translation,
        Vec3::new(1.5, 1.0, 0.0),
    );
    assert_eq!(
        posed.attachment("tool").unwrap().world,
        posed.bone("tip").unwrap().world.compose(&local)
    );
    assert_eq!(
        rest.attachment("tool").unwrap().world,
        rest.bone("tip").unwrap().world.compose(&local)
    );
    let rest_gap = (rest.attachment("tool").unwrap().world.translation
        - rest.bone("tip").unwrap().world.translation)
        .length();
    let posed_gap = (posed.attachment("tool").unwrap().world.translation
        - posed.bone("tip").unwrap().world.translation)
        .length();
    assert!((posed_gap - rest_gap).abs() <= LENGTH_TOLERANCE);
    assert!((rest_gap - 0.5).abs() <= LENGTH_TOLERANCE);
}

/// AC3: legacy flat documents are unchanged by the rig layer —
/// the published v1 example (no `transform`/`actor` fields,
/// no rig) resolves to the same worlds as before SAI-085, and
/// serializing it introduces no rig keys.
#[test]
fn legacy_flat_documents_resolve_unchanged() {
    let scene: Assembly =
        serde_json::from_str(include_str!("../../../examples/modulos.json")).unwrap();
    scene.validate().unwrap();
    let out = resolve(&scene);
    for (id, expected) in [
        ("M1", Vec3::new(-6.0, -0.3, 0.0)),
        ("M2", Vec3::new(0.0, -0.3, 0.0)),
        ("M3", Vec3::new(6.0, -0.3, 0.0)),
        ("L1", Vec3::new(-6.0, 1.0, 1.25)),
        ("L2", Vec3::new(0.0, 1.0, 1.25)),
        ("L3", Vec3::new(6.0, 1.0, 1.25)),
    ] {
        let r = out.iter().find(|r| r.id == id).unwrap();
        assert_vec(r.world, expected);
        assert_eq!(r.world_linear, glam::Mat3::IDENTITY, "{id}");
    }
    let value = serde_json::to_value(&scene.instances[0]).unwrap();
    for key in ["rig", "bone", "joint"] {
        assert!(value.get(key).is_none(), "legacy keys stay absent: {key}");
    }
}

/// AC3 determinism: poses derived from world-clock frames
/// evaluate identically in sequential and shuffled order
/// (random access), and re-evaluating a pose is bit-stable —
/// FK keeps no playback state, the clock is the caller's input.
#[test]
fn random_access_matches_sequential_and_is_bit_stable() {
    let rig = three_bone_rig();
    let pose_at = |frame: u32| {
        Pose::rest()
            .with_angle("j1", Radian::from_degrees(frame as f32 * 9.0))
            .with_angle("j2", Radian::from_degrees(-(frame as f32) * 4.5))
    };
    let sequential: Vec<RigWorld> = (0..=10u32)
        .map(|f| rig.evaluate(&pose_at(f)).unwrap())
        .collect();
    for &frame in &[7u32, 0, 10, 3, 7, 1, 10, 0, 5] {
        let out = rig.evaluate(&pose_at(frame)).unwrap();
        assert_eq!(out, sequential[frame as usize], "frame {frame}");
        // Bit-stability: translation components identical bits.
        let again = rig.evaluate(&pose_at(frame)).unwrap();
        for (a, b) in out.bones.iter().zip(&again.bones) {
            for k in 0..3 {
                assert_eq!(
                    a.world.translation[k].to_bits(),
                    b.world.translation[k].to_bits()
                );
            }
            let (la, lb) = (
                a.world.linear.to_cols_array(),
                b.world.linear.to_cols_array(),
            );
            for k in 0..9 {
                assert_eq!(la[k].to_bits(), lb[k].to_bits());
            }
        }
    }
}

/// SAI-048 seam: FK charges one shared-budget unit per bone
/// and per attachment; a too-small budget and a cancelled
/// token abort with their stable codes and no partial result,
/// and an unlimited context agrees with the plain entry point.
#[test]
fn context_budget_and_cancellation_abort_fk() {
    let rig = three_bone_rig();
    let pose = Pose::rest().with_angle("j1", Radian::from_degrees(30.0));

    let tiny = OperationContext::new(1);
    let err = rig.evaluate_with_context(&pose, &tiny).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);

    let ctx = OperationContext::new(100);
    ctx.token().cancel();
    let err = rig.evaluate_with_context(&pose, &ctx).unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);

    let plain = rig.evaluate(&pose).unwrap();
    let via_ctx = rig
        .evaluate_with_context(&pose, &OperationContext::unlimited())
        .unwrap();
    assert_eq!(plain, via_ctx);
}

/// The wire form round-trips (typed units as plain numbers,
/// snake_case kinds), declaration order is irrelevant to
/// evaluation order, and unknown fields are rejected.
#[test]
fn rig_serde_roundtrip_declaration_order_and_unknown_fields() {
    let rig = three_bone_rig();
    let text = serde_json::to_string(&rig).unwrap();
    let back: Rig = serde_json::from_str(&text).unwrap();
    assert_eq!(back, rig);
    back.validate().unwrap();

    // Bones declared child-first evaluate identically.
    let mut shuffled = three_bone_rig();
    shuffled.bones.reverse();
    shuffled.joints.reverse();
    let pose = Pose::rest().with_angle("j1", Radian::from_degrees(90.0));
    let a = rig.evaluate(&pose).unwrap();
    let b = shuffled.evaluate(&pose).unwrap();
    for id in ["root", "mid", "tip"] {
        assert_eq!(a.bone(id).unwrap().world, b.bone(id).unwrap().world);
    }

    let bad = r#"{"bones":[],"joints":[],"attachments":[],"surprise":1}"#;
    assert!(serde_json::from_str::<Rig>(bad).is_err());
    let bad = r#"{"id":"j1","parent_bone":"a","child_bone":"b","kind":{"kind":"slider"}}"#;
    assert!(serde_json::from_str::<Joint>(bad).is_err());
}
