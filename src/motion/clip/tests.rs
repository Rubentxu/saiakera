use super::*;
use crate::film::FrameRate;
use crate::geometry::Radian;
use crate::motion::rig::{Bone, BoneId, INVALID_POSE, Joint, JointKind};
use crate::operation::{OPERATION_BUDGET_EXCEEDED, OperationContext};

const HALF_PI: f32 = std::f32::consts::FRAC_PI_2;
const S: f32 = std::f32::consts::FRAC_1_SQRT_2;

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn assert_vec(actual: Vec3, expected: Vec3) {
    assert!(
        (actual - expected).length() < 1e-5,
        "expected {expected:?}, got {actual:?}"
    );
}

/// Root at the origin, one child at rest `x = 1.0` driven by
/// joint `j1` (the SAI-085 fixture shape).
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

/// One-revolute clip: angle 0 at t=0 to `end` at t=duration.
fn angle_clip(end: f32, mode: LoopMode, interpolation: Interpolation) -> ClipDef {
    ClipDef::new(
        "swing",
        1.0,
        mode,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()).with_interpolation(interpolation),
            Keyframe::new(1.0, Pose::rest().with_angle("j1", Radian(end))),
        ],
    )
}

fn angle_of(sample: &ClipSample) -> f32 {
    match sample.pose.values[&JointId::new("j1")] {
        JointValue::Angle(a) => a.0,
        other => panic!("expected an angle, got {other:?}"),
    }
}

/// AC (known answer): linear interpolation midpoint through
/// FK lands exactly where the rig contract puts it, and the
/// segment length is preserved.
#[test]
fn linear_midpoint_matches_fk_known_answer() {
    let rig = two_bone_rig(revolute_z(-180.0, 180.0));
    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    clip.validate_against(&rig).unwrap();
    let sample = clip.sample(0.5).unwrap();
    assert!((angle_of(&sample) - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
    let world = clip
        .evaluate_for_rig(&rig, 0.5, Affine3::identity())
        .unwrap();
    // The bone origin sits on the pivot (zero pivot), so the
    // origin stays at rest; the rotated direction is the
    // linear part — a distal point lands at 1 + (cos45, sin45).
    let child = world.bone("child").unwrap().world;
    assert_vec(child.translation, Vec3::new(1.0, 0.0, 0.0));
    assert_vec(child.apply_point(Vec3::X), Vec3::new(1.0 + S, S, 0.0));
    assert_eq!(rig.segment_length("child"), Some(1.0));
}

/// AC (explicit curves): smoothstep at u=0.25 is exactly
/// 0.15625 of the way; step holds the start key all segment.
#[test]
fn easing_curves_are_exact_and_explicit() {
    let smooth = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Smoothstep);
    let at_quarter = smooth.sample(0.25).unwrap();
    assert!((angle_of(&at_quarter) - HALF_PI * 0.15625).abs() < 1e-6);

    let step = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Step);
    assert_eq!(angle_of(&step.sample(0.25).unwrap()), 0.0);
    assert_eq!(angle_of(&step.sample(0.999).unwrap()), 0.0);
    assert_eq!(angle_of(&step.sample(1.0).unwrap()), HALF_PI);
}

/// AC (boundaries): Once holds outside the range; Loop wraps
/// at the seam to the first key (forwards and backwards);
/// PingPong mirrors with period 2·duration.
#[test]
fn boundary_times_follow_declared_looping() {
    let once = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    assert_eq!(once.sample(-5.0).unwrap().pose, Pose::rest());
    assert_eq!(angle_of(&once.sample(99.0).unwrap()), HALF_PI);
    // Exact keyframe times return the authored pose verbatim
    // (the first key authored the empty rest pose).
    assert_eq!(once.sample(0.0).unwrap().pose, Pose::rest());
    assert_eq!(clip_time(&once.sample(1.0).unwrap()), 1.0);

    let looping = angle_clip(HALF_PI, LoopMode::Loop, Interpolation::Linear);
    assert_eq!(
        looping.sample(1.0).unwrap().pose,
        looping.sample(0.0).unwrap().pose,
        "the loop seam shows the first keyframe"
    );
    assert_eq!(
        looping.sample(1.5).unwrap().pose,
        looping.sample(0.5).unwrap().pose
    );
    assert_eq!(
        looping.sample(-0.25).unwrap().pose,
        looping.sample(0.75).unwrap().pose
    );
    assert_eq!(
        looping.sample_phase(1.0).unwrap().pose,
        looping.sample(0.0).unwrap().pose
    );

    let pong = angle_clip(HALF_PI, LoopMode::PingPong, Interpolation::Linear);
    assert_eq!(angle_of(&pong.sample(1.0).unwrap()), HALF_PI);
    assert_eq!(
        pong.sample(1.5).unwrap().pose,
        pong.sample(0.5).unwrap().pose
    );
    assert_eq!(pong.sample(2.0).unwrap().pose, Pose::rest());
    assert_eq!(
        pong.sample(-0.5).unwrap().pose,
        pong.sample(0.5).unwrap().pose
    );
}

fn clip_time(sample: &ClipSample) -> f64 {
    sample.time
}

/// AC (phase control): phase sampling is time sampling scaled
/// by the duration; out-of-range phases are rejected.
#[test]
fn phase_sampling_scales_time_and_rejects_out_of_range() {
    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    assert_eq!(
        clip.sample_phase(0.5).unwrap().pose,
        clip.sample(0.5).unwrap().pose
    );
    assert_eq!(angle_of(&clip.sample_phase(1.0).unwrap()), HALF_PI);
    for bad in [-0.1_f32, 1.1, f32::NAN, f32::INFINITY] {
        let err = clip.sample_phase(bad).unwrap_err();
        assert_eq!(err.code, INVALID_CLIP_TIME, "{bad}: {err}");
    }
    let err = clip.sample(f64::NAN).unwrap_err();
    assert_eq!(err.code, INVALID_CLIP_TIME);
}

/// AC (determinism): random-access sampling equals sequential
/// sampling, bit for bit, and a context-bounded range agrees
/// with the singles.
#[test]
fn random_access_equals_sequential_evaluation() {
    let clip = ClipDef::new(
        "gait",
        1.2,
        LoopMode::Loop,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest().with_angle("j1", Radian(0.2))),
            Keyframe::new(0.6, Pose::rest().with_angle("j1", Radian(-0.4))),
            Keyframe::new(1.2, Pose::rest().with_angle("j1", Radian(0.2))),
        ],
    );
    let times = [0.0, 0.17, 0.83, 1.19, 2.4, 5.03, 0.6, 0.17];
    let singles: Vec<ClipSample> = times.iter().map(|t| clip.sample(*t).unwrap()).collect();
    // Reordered single evaluations reproduce the same samples.
    for (k, t) in times.iter().enumerate() {
        assert_eq!(clip.sample(*t).unwrap(), singles[k], "time {t}");
    }
    let range = clip
        .sample_range_with_context(0.0, 1.0, 0.25, &OperationContext::unlimited())
        .unwrap();
    for (k, sample) in range.iter().enumerate() {
        assert_eq!(*sample, clip.sample(k as f64 * 0.25).unwrap());
    }
}

/// AC (limits): an out-of-limit key is admitted (SAI-085) and
/// FK clamps it to the declared bound — the known-answer
/// clamp position.
#[test]
fn out_of_limit_keys_admit_and_clamp_at_fk() {
    let rig = two_bone_rig(JointKind::Revolute {
        axis: [0.0, 0.0, 1.0],
        min: Radian(-0.5),
        max: Radian(0.5),
    });
    let clip = angle_clip(2.0, LoopMode::Once, Interpolation::Linear);
    clip.validate_against(&rig).unwrap();
    assert_eq!(angle_of(&clip.sample(1.0).unwrap()), 2.0);
    let world = clip
        .evaluate_for_rig(&rig, 1.0, Affine3::identity())
        .unwrap();
    let child = world.bone("child").unwrap().world;
    assert_vec(
        child.apply_point(Vec3::X),
        Vec3::new(1.0 + 0.5_f32.cos(), 0.5_f32.sin(), 0.0),
    );
}

/// AC (pose validation): wrong-kind, unknown-joint and
/// fixed-joint values reject with the SAI-085 pose code;
/// non-finite and kind-changing values reject standalone.
#[test]
fn invalid_poses_reject_with_rig_and_clip_codes() {
    let rig = two_bone_rig(revolute_z(-180.0, 180.0));
    let wrong_kind = ClipDef::new(
        "bad",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest().with_rotation("j1", [0.0, 0.0, 0.0, 1.0])),
            Keyframe::new(1.0, Pose::rest()),
        ],
    );
    let err = wrong_kind.validate_against(&rig).unwrap_err();
    assert_eq!(err.code, INVALID_POSE, "{err}");

    let unknown = ClipDef::new(
        "bad",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest().with_angle("nope", Radian(0.1))),
            Keyframe::new(1.0, Pose::rest()),
        ],
    );
    assert_eq!(
        unknown.validate_against(&rig).unwrap_err().code,
        INVALID_POSE
    );

    let fixed_rig = two_bone_rig(JointKind::Fixed);
    let fixed = angle_clip(0.5, LoopMode::Once, Interpolation::Linear);
    assert_eq!(
        fixed.validate_against(&fixed_rig).unwrap_err().code,
        INVALID_POSE
    );

    let nonfinite = ClipDef::new(
        "bad",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest().with_angle("j1", Radian(f32::NAN))),
            Keyframe::new(1.0, Pose::rest()),
        ],
    );
    assert_eq!(nonfinite.validate().unwrap_err().code, INVALID_CLIP);

    let kind_change = ClipDef::new(
        "bad",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest().with_angle("j1", Radian(0.0))),
            Keyframe::new(1.0, Pose::rest().with_rotation("j1", [0.0, 0.0, 0.0, 1.0])),
        ],
    );
    assert_eq!(kind_change.validate().unwrap_err().code, INVALID_CLIP);
}

/// AC (spherical): quaternions slerp shortest-path; the exact
/// key returns the authored value verbatim, interiors are
/// normalized.
#[test]
fn spherical_keys_slerp_shortest_path() {
    let rig = two_bone_rig(JointKind::Spherical {
        twist_axis: [0.0, 0.0, 1.0],
        swing_max: Radian(std::f32::consts::PI),
        twist_min: Radian(-std::f32::consts::PI),
        twist_max: Radian(std::f32::consts::PI),
    });
    let quarter_turn = [0.0, 0.0, S, S];
    let clip = ClipDef::new(
        "ball",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest().with_rotation("j1", [0.0, 0.0, 0.0, 2.0])),
            Keyframe::new(1.0, Pose::rest().with_rotation("j1", quarter_turn)),
        ],
    );
    clip.validate_against(&rig).unwrap();
    // Verbatim at the key, even un-normalized.
    assert_eq!(
        clip.sample(0.0).unwrap().pose.values[&JointId::new("j1")],
        JointValue::Rotation([0.0, 0.0, 0.0, 2.0])
    );
    let mid = clip.sample(0.5).unwrap();
    let JointValue::Rotation(q) = mid.pose.values[&JointId::new("j1")] else {
        panic!("expected a rotation");
    };
    // Halfway (in slerp) to the 90-degree turn: 45 degrees.
    assert!((q[2] - 0.3826834).abs() < 1e-5, "got {q:?}");
    assert!((q[3] - 0.9238795).abs() < 1e-5, "got {q:?}");
    let world = rig.evaluate(&mid.pose).unwrap();
    assert_vec(
        world.bone("child").unwrap().world.apply_point(Vec3::X),
        Vec3::new(1.0 + S, S, 0.0),
    );
}

/// AC (root policy): the declared owner is enforced against
/// the tracks; External samples are root-silent; ClipOwned
/// yaw composes as a rigid placement.
#[test]
fn root_motion_policy_is_enforced_and_silent_when_external() {
    let root = RootPose {
        translation: meters(0.0, -0.3, 0.0),
        yaw: Radian(HALF_PI),
    };
    let stray = ClipDef::new(
        "stray",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()).with_root(root),
            Keyframe::new(1.0, Pose::rest()),
        ],
    );
    assert_eq!(stray.validate().unwrap_err().code, INVALID_CLIP);

    let bare = ClipDef::new(
        "bare",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::ClipOwned,
        vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(1.0, Pose::rest()),
        ],
    );
    assert_eq!(bare.validate().unwrap_err().code, INVALID_CLIP);

    let owned = ClipDef::new(
        "owned",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::ClipOwned,
        vec![
            Keyframe::new(0.0, Pose::rest()).with_root(RootPose {
                translation: meters(0.0, 0.0, 0.0),
                yaw: Radian::ZERO,
            }),
            Keyframe::new(1.0, Pose::rest()).with_root(root),
        ],
    );
    let end = owned.sample(1.0).unwrap();
    assert_eq!(end.root_yaw, Radian(HALF_PI));
    assert_vec(
        end.root_local_affine().apply_point(Vec3::X),
        Vec3::new(0.0, -0.3, -1.0),
    );

    let external = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    let sample = external.sample(0.5).unwrap();
    assert_eq!(sample.root_translation, [Meter::default(); 3]);
    assert_eq!(sample.root_yaw, Radian::ZERO);
    assert_eq!(sample.root_local_affine(), Affine3::identity());
}

/// AC (transitions): blends are exact at their factors under
/// the declared curves; sparse poses fade through neutral;
/// bad factors and kind mismatches are explicit errors.
#[test]
fn blends_are_the_transition_primitive() {
    let a = Pose::rest().with_angle("j1", Radian(0.0));
    let b = Pose::rest().with_angle("j1", Radian(HALF_PI));
    let j1 = JointId::new("j1");
    let mid = blend_poses(&a, &b, 0.5, Interpolation::Linear).unwrap();
    assert_eq!(mid.values[&j1], JointValue::Angle(Radian(HALF_PI * 0.5)));
    let quarter = blend_poses(&a, &b, 0.25, Interpolation::Smoothstep).unwrap();
    assert_eq!(
        quarter.values[&j1],
        JointValue::Angle(Radian(HALF_PI * 0.15625))
    );
    // Absent side blends from neutral (0), matching Pose semantics.
    let sparse = blend_poses(&Pose::rest(), &b, 0.5, Interpolation::Linear).unwrap();
    assert_eq!(sparse.values[&j1], JointValue::Angle(Radian(HALF_PI * 0.5)));

    let err = blend_poses(&a, &b, f32::NAN, Interpolation::Linear).unwrap_err();
    assert_eq!(err.code, INVALID_CLIP_TIME);
    let c = Pose::rest().with_rotation("j1", [0.0, 0.0, 0.0, 1.0]);
    let err = blend_poses(&a, &c, 0.5, Interpolation::Linear).unwrap_err();
    assert_eq!(err.code, INVALID_CLIP);

    // Sample blends carry the root track along.
    let s0 = ClipSample::rest();
    let s1 = ClipSample {
        pose: b.clone(),
        root_translation: meters(0.0, -0.4, 0.0),
        root_yaw: Radian(HALF_PI),
        time: 1.0,
        phase: 1.0,
    };
    let blended = blend_samples(&s0, &s1, 0.5, Interpolation::Linear).unwrap();
    assert_eq!(blended.root_translation[1], Meter(-0.2));
    assert_eq!(blended.root_yaw, Radian(HALF_PI * 0.5));
    assert_eq!(blended.phase, 0.5);
}

/// AC (bounded evaluation): a starved context aborts before
/// publishing a sample or a range, with the SAI-048 code; the
/// range cap rejects oversized sweeps.
#[test]
fn bounded_evaluation_charges_and_aborts_cleanly() {
    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    let starved = OperationContext::new(2);
    let err = clip.sample_with_context(0.5, &starved).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");

    let err = clip
        .sample_range_with_context(0.0, 100_000.0, 0.01, &OperationContext::unlimited())
        .unwrap_err();
    assert_eq!(err.code, INVALID_CLIP_TIME);

    let err = clip
        .sample_range_with_context(1.0, 0.0, 0.1, &OperationContext::unlimited())
        .unwrap_err();
    assert_eq!(err.code, INVALID_CLIP_TIME);
}

/// AC (catalog round-trip): serialization parses back equal
/// with an equal fingerprint; an edit rotates the
/// fingerprint; duplicate registration preserves the first.
#[test]
fn catalog_round_trip_fingerprint_and_duplicates() {
    let clip = angle_clip(HALF_PI, LoopMode::Loop, Interpolation::Smoothstep);
    let bytes = serde_json::to_vec(&clip).unwrap();
    let parsed = ClipDef::parse(&bytes).unwrap();
    assert_eq!(parsed, clip);
    assert_eq!(parsed.fingerprint(), clip.fingerprint());

    let edited = angle_clip(HALF_PI * 0.9, LoopMode::Loop, Interpolation::Smoothstep);
    assert_ne!(edited.fingerprint(), clip.fingerprint());

    let mut catalog = ClipCatalog::new();
    catalog.register("swing", clip.clone()).unwrap();
    let err = catalog.register("swing", edited).unwrap_err();
    assert_eq!(err.code, DUPLICATE_CLIP, "{err}");
    assert_eq!(catalog.get("swing").unwrap(), &clip);
    assert_eq!(catalog.fingerprint("swing").unwrap(), clip.fingerprint());
    assert!(catalog.fingerprint("ghost").is_err());
}

/// AC (data only): executable keys, unknown fields and
/// duplicated keys never parse into a clip.
#[test]
fn parse_rejects_execution_keys_and_unknown_fields() {
    let smuggled = br#"{"version":1,"id":"x","duration":1.0,"keyframes":[
        {"time":0.0,"pose":{"values":{}}},
        {"time":1.0,"script":"run()","pose":{"values":{}}}]}"#;
    assert_eq!(ClipDef::parse(smuggled).unwrap_err().code, INVALID_CLIP);

    let unknown = br#"{"version":1,"id":"x","duration":1.0,"surprise":true,"keyframes":[
        {"time":0.0,"pose":{"values":{}}},{"time":1.0,"pose":{"values":{}}}]}"#;
    assert!(ClipDef::parse(unknown).is_err());

    let duplicate = br#"{"version":1,"version":1,"id":"x","duration":1.0,"keyframes":[
        {"time":0.0,"pose":{"values":{}}},{"time":1.0,"pose":{"values":{}}}]}"#;
    assert!(ClipDef::parse(duplicate).is_err());
}

/// Structural validation names its defects.
#[test]
fn structural_validation_rejects_bad_shapes() {
    let mut clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    clip.keyframes[0].time = 0.1;
    assert_eq!(clip.validate().unwrap_err().code, INVALID_CLIP);

    let mut clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    clip.keyframes[1].time = 0.0;
    assert_eq!(clip.validate().unwrap_err().code, INVALID_CLIP);

    let mut clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    clip.duration = 2.0;
    assert_eq!(clip.validate().unwrap_err().code, INVALID_CLIP);

    let mut clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    clip.version = 2;
    assert_eq!(clip.validate().unwrap_err().code, INVALID_CLIP);

    let mut clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    clip.keyframes = (0..=MAX_KEYFRAMES)
        .map(|i| Keyframe::new(i as f32 * 0.01, Pose::rest()))
        .collect();
    clip.duration = MAX_KEYFRAMES as f32 * 0.01;
    assert_eq!(clip.validate().unwrap_err().code, INVALID_CLIP);
}

/// AC (world clock): a world frame converts through the exact
/// rational rate to the identical sample as the same seconds;
/// montage time never enters the clip.
#[test]
fn world_frame_sampling_uses_exact_rate_conversion() {
    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    let rate = FrameRate {
        numerator: 24,
        denominator: 1,
    };
    assert_eq!(
        clip.sample_world_frame(WorldFrame::from(12_u32), rate)
            .unwrap()
            .pose,
        clip.sample(0.5).unwrap().pose
    );
    // 24000/1001: frame 24000 starts at exactly 1001 s.
    let ntsc = FrameRate {
        numerator: 24000,
        denominator: 1001,
    };
    let looping = angle_clip(HALF_PI, LoopMode::Loop, Interpolation::Linear);
    assert_eq!(
        looping
            .sample_world_frame(WorldFrame::from(24000_u32), ntsc)
            .unwrap()
            .pose,
        looping.sample(0.0).unwrap().pose
    );
}

/// Absent joints blend from neutral inside a clip segment.
#[test]
fn absent_joints_blend_from_neutral() {
    let clip = ClipDef::new(
        "sparse",
        1.0,
        LoopMode::Once,
        RootMotionPolicy::External,
        vec![
            Keyframe::new(0.0, Pose::rest()),
            Keyframe::new(1.0, Pose::rest().with_angle("j1", Radian(HALF_PI))),
        ],
    );
    assert_eq!(angle_of(&clip.sample(0.5).unwrap()), HALF_PI * 0.5);
}

/// SAI-115 scratch folder layout `<root>/actions/` for the
/// folder-loader tests, unique per call and removed by the
/// caller.
fn clip_temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("sai115-clip-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(dir.join("actions")).unwrap();
    dir
}

/// Copies the seven on-disk presets into `<root>/actions/`.
fn write_standard_presets(root: &std::path::Path) {
    for id in PRESET_IDS {
        let bytes = std::fs::read(format!(
            "{}/standard/actions/{id}.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        std::fs::write(root.join("actions").join(format!("{id}.json")), bytes).unwrap();
    }
}

/// SAI-115 AC1/AC2 (in-memory cap): exactly at the shared cap
/// a valid document parses; cap plus one rejects with the
/// shared `input_too_large` code before the execution-key
/// scan, so an oversized smuggled document is cap-rejected,
/// never execution-rejected. Under the cap the execution-key
/// and duplicate-key rejections are unchanged.
#[test]
fn parse_enforces_document_cap_before_execution_scan() {
    use crate::cinematic_composition::{INPUT_TOO_LARGE, MAX_DOCUMENT_BYTES};
    let cap = MAX_DOCUMENT_BYTES as usize;
    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    let valid = serde_json::to_vec(&clip).unwrap();

    let mut at_cap = valid.clone();
    at_cap.resize(cap, b' ');
    assert_eq!(ClipDef::parse(&at_cap).unwrap(), clip);

    let mut over_cap = valid.clone();
    over_cap.resize(cap + 1, b' ');
    assert_eq!(ClipDef::parse(&over_cap).unwrap_err().code, INPUT_TOO_LARGE);

    let smuggled = br#"{"version":1,"id":"x","duration":1.0,"keyframes":[
        {"time":0.0,"script":"run()","pose":{"values":{}}},
        {"time":1.0,"pose":{"values":{}}}]}"#;
    let mut smuggled_over = smuggled.to_vec();
    smuggled_over.resize(cap + 1, b' ');
    assert_eq!(
        ClipDef::parse(&smuggled_over).unwrap_err().code,
        INPUT_TOO_LARGE,
        "the cap wins before any JSON value is built"
    );
    assert_eq!(ClipDef::parse(smuggled).unwrap_err().code, INVALID_CLIP);

    let duplicate = br#"{"version":1,"version":1,"id":"x","duration":1.0,"keyframes":[
        {"time":0.0,"pose":{"values":{}}},{"time":1.0,"pose":{"values":{}}}]}"#;
    assert_eq!(
        ClipDef::parse(duplicate).unwrap_err().code,
        crate::cinematic_composition::DUPLICATE_KEY
    );
}

/// SAI-115 AC3 (range counts): zero span, inclusive
/// endpoints, the maximum count and one beyond it, plus
/// spans whose quotient is infinite or unrepresentable,
/// reject with `invalid_clip_time` before any conversion or
/// allocation — in debug and release alike. Cancellation
/// still aborts a range with the SAI-048 code.
#[test]
fn sample_range_count_boundaries_are_checked_before_conversion() {
    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    let ctx = OperationContext::unlimited();

    let one = clip.sample_range_with_context(0.5, 0.5, 0.1, &ctx).unwrap();
    assert_eq!(one.len(), 1, "zero span is the single endpoint");

    let five = clip
        .sample_range_with_context(0.0, 1.0, 0.25, &ctx)
        .unwrap();
    assert_eq!(five.len(), 5, "both endpoints are inclusive");
    assert_eq!(five[4], clip.sample(1.0).unwrap());

    let maxed = clip
        .sample_range_with_context(0.0, f64::from(MAX_RANGE_SAMPLES - 1), 1.0, &ctx)
        .unwrap();
    assert_eq!(maxed.len(), MAX_RANGE_SAMPLES as usize);

    let err = clip
        .sample_range_with_context(0.0, f64::from(MAX_RANGE_SAMPLES), 1.0, &ctx)
        .unwrap_err();
    assert_eq!(err.code, INVALID_CLIP_TIME, "one beyond the maximum");

    for (start, end, step) in [
        (-1.7e308, 1.7e308, 1.0),
        (0.0, 1.0e308, 1.0),
        (0.0, 1.0, f64::MIN_POSITIVE),
        (0.0, f64::INFINITY, 1.0),
        (f64::NAN, 1.0, 1.0),
        (0.0, 1.0, f64::NAN),
    ] {
        let err = clip
            .sample_range_with_context(start, end, step, &ctx)
            .unwrap_err();
        assert_eq!(
            err.code, INVALID_CLIP_TIME,
            "start {start}, end {end}, step {step}"
        );
    }

    let err = clip
        .sample_range_with_context(0.0, 1.0, 0.25, &OperationContext::new(2))
        .unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED, "{err}");
}

/// SAI-130 (inclusive decimal endpoints): the count is the
/// number of emitted instants `start + k * step` that do not
/// pass `end`, found by a bounded search for the first index
/// past `end` up to the cap — not by floating division. A
/// quotient just below an integer must not drop the last
/// emitted sample, a 4097-point grid must not fit the 4096
/// cap, and an endpoint one representable value on either
/// side of a grid point must move the count by exactly that
/// point. Oversized grids reject before sampling (a starved
/// context still reports `invalid_clip_time`, never the
/// budget code), and every range sample equals the
/// single-sample result at its counted grid instant.
#[test]
fn sample_range_counts_emitted_grid_points() {
    // One representable step for the positive finite endpoints
    // used below (no `next_up`/`next_down` version dependency).
    fn next_up(value: f64) -> f64 {
        f64::from_bits(value.to_bits() + 1)
    }
    fn next_down(value: f64) -> f64 {
        f64::from_bits(value.to_bits() - 1)
    }
    // Independent bounded enumeration oracle: the first index
    // whose emitted instant passes `end`, searching only up
    // to the cap. `None` means even the cap index is still
    // inside the range, so the true count exceeds the cap.
    fn oracle_count(start: f64, end: f64, step: f64) -> Option<u64> {
        (0..=u64::from(MAX_RANGE_SAMPLES))
            .find(|&k| start + k as f64 * step > end)
            .filter(|&first_outside| first_outside > 0)
    }

    let clip = angle_clip(HALF_PI, LoopMode::Once, Interpolation::Linear);
    let ctx = OperationContext::unlimited();
    // The emitted instant of the last sample of a 4096-point
    // grid starting at 16.92 with step 0.04.
    let last_of_4096 = 16.92 + 4095.0 * 0.04;
    let cases = [
        // AC1: decimal endpoints a floating quotient drops.
        (0.0, 1.16, 0.04, Some(30)),
        (0.0, 1.0, 0.25, Some(5)),
        // Zero span stays the single endpoint (SAI-115).
        (0.5, 0.5, 0.1, Some(1)),
        // AC2: 4097 emitted points exceed the cap; exactly
        // 4096 (its last emitted instant as the end) succeed.
        (16.92, 180.76, 0.04, None),
        (16.92, last_of_4096, 0.04, Some(4096)),
        // One representable value on either side of an
        // endpoint: below drops that grid point, above keeps
        // exactly the grid — never a blanket epsilon.
        (0.0, next_down(1.16), 0.04, Some(29)),
        (0.0, next_up(1.16), 0.04, Some(30)),
        (16.92, next_down(last_of_4096), 0.04, Some(4095)),
        (16.92, next_up(last_of_4096), 0.04, Some(4096)),
        // Cancellation at a large offset: `end - start` is not
        // what's counted; the emitted instants are.
        (1.0e16, 1.0e16 + 2.0, 1.0, Some(3)),
        // Non-progress: a step below the offset's spacing
        // repeats emitted instants, and the count follows
        // those emitted instants until they pass `end`.
        (1.0e16, 1.0e16 + 2.0, 0.5, Some(6)),
        // Non-progress at a huge offset: no emitted instant
        // up to the cap passes the end, so the grid exceeds
        // the cap instead of counting forever.
        (1.0e308, 1.0e308, 1.0, None),
        // Tiny steps: the bounded search stops at the cap
        // instead of traversing the whole duration.
        (0.0, 1.0, f64::MIN_POSITIVE, None),
        (1.0e16, 1.0e16 + 2.0, f64::MIN_POSITIVE, None),
    ];
    for (start, end, step, expected) in cases {
        assert_eq!(
            oracle_count(start, end, step),
            expected,
            "oracle for {start}..{end} step {step}"
        );
        match expected {
            Some(count) => {
                let samples = clip
                    .sample_range_with_context(start, end, step, &ctx)
                    .unwrap_or_else(|err| panic!("{start}..{end} step {step}: {err}"));
                assert_eq!(samples.len() as u64, count, "{start}..{end} step {step}");
                for (k, sample) in samples.iter().enumerate() {
                    let at = start + k as f64 * step;
                    assert!(at <= end, "emitted {at} passes {end} at k={k}");
                    assert_eq!(*sample, clip.sample(at).unwrap(), "k={k} at {at}");
                }
                let next = start + count as f64 * step;
                assert!(next > end, "next emitted {next} must pass {end}");
            }
            None => {
                // A starved context proves the rejection
                // happens before any per-sample charge.
                let err = clip
                    .sample_range_with_context(start, end, step, &OperationContext::new(2))
                    .unwrap_err();
                assert_eq!(
                    err.code, INVALID_CLIP_TIME,
                    "{start}..{end} step {step}: {err}"
                );
            }
        }
    }
}

/// SAI-115 AC1/AC2 (folder loader): ordinary presets load
/// unchanged, a preset padded to exactly the cap still
/// loads, and cap plus one on any preset rejects the whole
/// load with `input_too_large` — no partial catalog.
#[test]
fn folder_loader_enforces_cap_and_returns_no_partial_catalog() {
    use crate::cinematic_composition::{INPUT_TOO_LARGE, MAX_DOCUMENT_BYTES};
    let cap = MAX_DOCUMENT_BYTES as usize;
    let ctx = OperationContext::unlimited();

    let dir = clip_temp_dir("ordinary");
    write_standard_presets(&dir);
    let loaded = load_standard_clips(&dir, &ctx).unwrap();
    assert_eq!(loaded.len(), PRESET_IDS.len());
    assert!(loaded.get("idle").is_some());

    let idle_path = dir.join("actions").join("idle.json");
    let mut at_cap = std::fs::read(&idle_path).unwrap();
    at_cap.resize(cap, b' ');
    std::fs::write(&idle_path, &at_cap).unwrap();
    let loaded = load_standard_clips(&dir, &ctx).unwrap();
    assert_eq!(loaded.len(), PRESET_IDS.len(), "exactly at the cap loads");

    std::fs::write(dir.join("actions").join("evade.json"), vec![b' '; cap + 1]).unwrap();
    let err = load_standard_clips(&dir, &ctx).unwrap_err();
    assert_eq!(err.code, INPUT_TOO_LARGE, "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// SAI-115 AC1/AC2 (growing reader, observed): the first
/// preset is a FIFO fed far beyond the cap. The bounded
/// reader stops after cap plus one byte, the load rejects
/// with `input_too_large`, and the writer observes a broken
/// pipe instead of being drained to the end of its input.
#[test]
fn folder_loader_stops_reading_a_growing_file_at_the_cap() {
    use crate::cinematic_composition::{INPUT_TOO_LARGE, MAX_DOCUMENT_BYTES};
    use std::io::Write;
    let cap = MAX_DOCUMENT_BYTES as usize;
    let dir = clip_temp_dir("growing");
    let fifo = dir.join("actions").join("idle.json");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success(), "mkfifo failed: {status}");

    let attempt_total = cap + 1 + 256 * 1024;
    let (tx, rx) = std::sync::mpsc::channel();
    let writer_path = fifo.clone();
    let writer = std::thread::spawn(move || {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&writer_path)
            .unwrap();
        let chunk = [b'x'; 8192];
        let mut written = 0usize;
        let mut failure = None;
        while written < attempt_total {
            match file.write_all(&chunk) {
                Ok(()) => written += chunk.len(),
                Err(error) => {
                    failure = Some(error.kind());
                    break;
                }
            }
        }
        let _ = tx.send((written, failure));
    });

    let err = load_standard_clips(&dir, &OperationContext::unlimited()).unwrap_err();
    assert_eq!(err.code, INPUT_TOO_LARGE, "{err}");

    let (written, failure) = rx
        .recv_timeout(std::time::Duration::from_secs(15))
        .expect("the writer must observe the closed reader");
    writer.join().unwrap();
    assert!(
        written < attempt_total,
        "the reader drained the whole growing input ({written} of {attempt_total})"
    );
    assert_eq!(failure, Some(std::io::ErrorKind::BrokenPipe));

    let _ = std::fs::remove_dir_all(&dir);
}
