//! SAI-094 articulated-motion academy steps, from outside the crate.
//!
//! Each test executes one numbered lesson under
//! `docs/examples/action-cinema/articulated-motion/` against the
//! committed JSON fixtures and prints its measured numbers (run
//! with `--nocapture` to see them; the certification quotes them).
//! These surfaces are library-level today (SAI-075/085/086/087/089):
//! there is no CLI Film<->MotionTrack binding, so the lessons say
//! so instead of faking a command. Step 05 additionally checks the
//! CLI-real freeze/orbit rehearsal fixtures and manifests.
//!
//! Determinism scope (declared by the engine): same-platform
//! bit-identical evaluation; physics cross-platform tolerance
//! 1e-3 m / directed 1e-4 m. No cross-platform bit-identity is
//! claimed here, and the bounds below carry margin over the
//! measured values printed by each test.

use saiakera::film::{
    Interpolation as FrameInterpolation, LocalFrame, ShotTimeMapping, TimeRate, TimeSegment,
};
use saiakera::geometry::Radian;
use saiakera::modules::transforms::Affine3;
use saiakera::motion::bake::{
    BakeLimits, DirectedBakeRequest, MotionTrack, TrackSourceKind, bake_directed,
};
use saiakera::motion::clip::ClipDef;
use saiakera::motion::contact::{Collider, ground_query};
use saiakera::motion::ik::{
    ContactTarget, IkCause, POSITION_TOLERANCE, TwoBoneChain, solve_two_bone,
};
use saiakera::motion::rig::{JointValue, LENGTH_TOLERANCE, Pose, Rig};
use saiakera::scene::Meter;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const AM: &str = "docs/examples/action-cinema/articulated-motion";

fn fixture(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read_json(relative: &str) -> Value {
    let bytes = fs::read(fixture(relative)).expect("fixture reads");
    serde_json::from_slice(&bytes).expect("fixture parses")
}

fn load_rig(relative: &str) -> Rig {
    serde_json::from_slice(&fs::read(fixture(relative)).expect("rig reads")).expect("rig parses")
}

fn meters(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [Meter(x), Meter(y), Meter(z)]
}

fn vec3(p: [f32; 3]) -> glam::Vec3 {
    glam::Vec3::from_array(p)
}

/// Effector point: `(1,0,0)` in the fore bone frame.
fn effector(pose: &Pose, rig: &Rig) -> glam::Vec3 {
    let world = rig.evaluate(pose).expect("FK evaluates");
    world
        .bone("fore")
        .expect("fore bone")
        .world
        .apply_point(glam::Vec3::X)
}

fn fore_origin(pose: &Pose, rig: &Rig) -> glam::Vec3 {
    let world = rig.evaluate(pose).expect("FK evaluates");
    world.bone("fore").expect("fore bone").world.translation
}

/// Step 01 — forward kinematics from the committed rig + poses:
/// rest, a 90-degree fore bend, and an over-limit angle clamped
/// to the declared joint limit (±170 degrees in the fixture).
#[test]
fn step01_fk_from_fixture() {
    let rig = load_rig(&format!("{AM}/01-fk/leg-arm-rig.json"));
    rig.validate().expect("rig validates");
    let poses: Value = read_json(&format!("{AM}/01-fk/poses.json"));
    let pose =
        |name: &str| -> Pose { serde_json::from_value(poses[name].clone()).expect("pose parses") };

    let rest_eff = effector(&pose("rest"), &rig);
    assert!(
        (rest_eff - glam::Vec3::new(2.0, 0.0, 0.0)).length() < 1.0e-5,
        "rest {rest_eff:?}"
    );

    let bent = pose("fore_bent_90");
    let bent_eff = effector(&bent, &rig);
    assert!(
        (bent_eff - glam::Vec3::new(1.0, 1.0, 0.0)).length() < 1.0e-5,
        "bent {bent_eff:?}"
    );
    let elbow = fore_origin(&bent, &rig);
    let seg_err = (bent_eff - elbow).length() - 1.0;
    assert!(
        seg_err.abs() <= LENGTH_TOLERANCE,
        "segment length err {seg_err}"
    );

    // 3.0 rad requested, 170-degree (2.9670597 rad) limit admitted:
    // effector = elbow (1,0,0) + Rz(170°)(1,0,0).
    let clamped = effector(&pose("over_limit"), &rig);
    let expected = glam::Vec3::new(
        1.0 + 170f32.to_radians().cos(),
        170f32.to_radians().sin(),
        0.0,
    );
    assert!(
        (clamped - expected).length() < 1.0e-5,
        "clamped {clamped:?} vs {expected:?}"
    );
    println!(
        "sai094 step01 fk: rest_eff={rest_eff:?} bent_eff={bent_eff:?} seg_err={seg_err:.3e} clamped_eff={clamped:?}"
    );
}

/// Step 02 — bounded analytic IK over the same rig, with the
/// FK-measured residual and the unreachable-target honesty case.
#[test]
fn step02_ik_from_fixture() {
    let rig = load_rig(&format!("{AM}/01-fk/leg-arm-rig.json"));
    let targets: Value = read_json(&format!("{AM}/02-ik/ik-targets.json"));
    let chain = TwoBoneChain::new("root", "upper", "fore").with_effector(meters(1.0, 0.0, 0.0));
    let target_of = |name: &str| {
        let a = targets[name]["target"].as_array().expect("target array");
        let v: Vec<f32> = a
            .iter()
            .map(|x| x.as_f64().expect("number") as f32)
            .collect();
        ContactTarget::new(meters(v[0], v[1], v[2]))
    };

    let sol = solve_two_bone(&rig, &chain, &target_of("reached"), &Pose::rest()).expect("solves");
    assert!(sol.reached, "causes: {:?}", sol.causes);
    assert!(
        sol.residual_distance <= POSITION_TOLERANCE,
        "residual {}",
        sol.residual_distance
    );
    let round_trip = effector(&sol.pose, &rig);
    let fk_residual = (round_trip - glam::Vec3::new(1.0, 1.0, 0.0)).length();
    assert!(
        fk_residual <= POSITION_TOLERANCE,
        "FK round-trip residual {fk_residual}"
    );
    let (j1, j2) = match (sol.joint_value("j1"), sol.joint_value("j2")) {
        (Some(JointValue::Angle(a)), Some(JointValue::Angle(b))) => {
            (a.to_degrees(), b.to_degrees())
        }
        other => panic!("expected angles, got {other:?}"),
    };
    assert!(
        (j1 - 0.0).abs() < 1.0e-3 && (j2 - 90.0).abs() < 1.0e-3,
        "j1={j1} j2={j2}"
    );

    let far =
        solve_two_bone(&rig, &chain, &target_of("unreachable"), &Pose::rest()).expect("solves");
    assert!(!far.reached);
    assert_eq!(far.causes, vec![IkCause::TooFar]);
    assert!(
        (far.residual_distance - 1.0).abs() < 1.0e-4,
        "shortfall {}",
        far.residual_distance
    );
    // No silent stretching: the elbow still sits one segment out.
    let elbow_dist = effector(&far.pose, &rig).length();
    assert!(
        (elbow_dist - 2.0).abs() < 1.0e-5,
        "effector dist {elbow_dist}"
    );
    println!(
        "sai094 step02 ik: reached j1={j1:.4}deg j2={j2:.4}deg residual={:.3e} fk_residual={fk_residual:.3e} unreachable_residual={:.6}",
        sol.residual_distance, far.residual_distance
    );
}

fn root_at(x: f32, y: f32, z: f32) -> Affine3 {
    Affine3 {
        linear: glam::Mat3::IDENTITY,
        translation: glam::Vec3::new(x, y, z),
    }
}

/// Step 03 — contact: a capsule fitted to the bent fore segment
/// (FK-placed, radius 0.09 m) measured against the ground plane
/// y = 0 from three root heights: airborne, exactly touching,
/// and penetrating.
#[test]
fn step03_contact_from_fixture() {
    let rig = load_rig(&format!("{AM}/01-fk/leg-arm-rig.json"));
    let poses: Value = read_json(&format!("{AM}/01-fk/poses.json"));
    let bent: Pose = serde_json::from_value(poses["fore_bent_90"].clone()).expect("pose parses");

    let mut clearances = Vec::new();
    for height in [0.44f32, 0.09, 0.07] {
        let world = rig
            .evaluate_from(&bent, root_at(0.0, height, 0.0))
            .expect("FK evaluates");
        let fore = world.bone("fore").expect("fore bone").world;
        let seg_a = fore.translation;
        let seg_b = fore.apply_point(glam::Vec3::X);
        let capsule = Collider::capsule(
            "fore-capsule",
            "academy-leg",
            Some("fore".into()),
            seg_a,
            seg_b,
            Meter(0.09),
        )
        .expect("capsule builds");
        let report = ground_query(&capsule, Meter(0.0)).expect("ground query");
        clearances.push((height, report.clearance.0, report.penetrating));
    }
    assert!(
        (clearances[0].1 - 0.35).abs() < 1.0e-6,
        "airborne {:?}",
        clearances[0]
    );
    assert!(
        (clearances[1].1 - 0.0).abs() < 1.0e-6,
        "touching {:?}",
        clearances[1]
    );
    assert!(
        (clearances[2].1 + 0.02).abs() < 1.0e-6,
        "penetrating {:?}",
        clearances[2]
    );
    assert!(!clearances[0].2 && !clearances[1].2 && clearances[2].2);
    println!(
        "sai094 step03 contact: airborne={:.6} touching={:.6} penetrating={:.6} (bound 1e-6)",
        clearances[0].1, clearances[1].1, clearances[2].1
    );
}

fn fall_track() -> (Rig, ClipDef, MotionTrack) {
    let rig = load_rig(&format!("{AM}/01-fk/leg-arm-rig.json"));
    let clip: ClipDef = serde_json::from_slice(
        &fs::read(fixture(&format!("{AM}/04-fall/fall-clip.json"))).expect("clip reads"),
    )
    .expect("clip parses");
    clip.validate().expect("clip validates");
    clip.validate_against(&rig).expect("clip agrees with rig");
    let request = DirectedBakeRequest::new(
        "sai094-academy-fall",
        rig.clone(),
        clip.clone(),
        1.0 / 60.0,
        72,
    );
    let track = bake_directed(&request, &BakeLimits::default()).expect("directed bake resolves");
    (rig, clip, track)
}

/// Step 04 — directed fall: the committed fall clip baked once
/// into a MotionTrack. Stored samples must match direct clip+FK
/// evaluation, segment lengths stay preserved, and the settled
/// final pose rests its fore capsule exactly on the ground.
#[test]
fn step04_fall_directed_bake() {
    let (rig, clip, track) = fall_track();
    assert_eq!(track.sample_count(), 73);
    assert_eq!(track.header().source_kind, TrackSourceKind::Directed);

    // Bake vs direct evaluation at t = 0 (same FK path, stored).
    let direct = clip
        .evaluate_for_rig(&rig, 0.0, Affine3::identity())
        .expect("direct FK");
    let stored0 = track.sample_exact(0).expect("sample 0");
    let mut max_diff = 0.0f32;
    for bone in &direct.bones {
        let stored = stored0.body(bone.bone.as_str()).expect("body stored");
        max_diff = max_diff.max((vec3(stored.translation) - bone.world.translation).length());
    }
    assert!(max_diff <= 1.0e-6, "bake-vs-direct {max_diff}");

    // Connected segments in every stored sample.
    let mut max_seg_err = 0.0f32;
    for i in 0..track.sample_count() {
        let frame = track.sample_exact(i).expect("sample");
        let upper = vec3(frame.body("upper").expect("upper").translation);
        let fore = vec3(frame.body("fore").expect("fore").translation);
        max_seg_err = max_seg_err.max((fore - upper).length() - 1.0);
    }
    assert!(max_seg_err.abs() <= 1.0e-3, "segment err {max_seg_err}");

    // The fall happened (fore origin drops) and settles on ground.
    let first = track.sample_exact(0).expect("first");
    let last = track.sample_exact(72).expect("last");
    let drop = first.body("fore").expect("fore").translation[1]
        - last.body("fore").expect("fore").translation[1];
    assert!(drop > 0.5, "fore drop {drop}");
    let fore_affine = last.affine_of("fore").expect("fore affine");
    let capsule = Collider::capsule(
        "fore-capsule",
        "academy-leg",
        Some("fore".into()),
        fore_affine.translation,
        fore_affine.apply_point(glam::Vec3::X),
        Meter(0.09),
    )
    .expect("capsule builds");
    let settled = ground_query(&capsule, Meter(0.0)).expect("ground query");
    assert!(
        settled.clearance.0.abs() <= 1.0e-3,
        "settled clearance {}",
        settled.clearance.0
    );
    assert!(!settled.penetrating);
    println!(
        "sai094 step04 fall: samples=73 bake_vs_direct={max_diff:.3e} max_seg_err={max_seg_err:.3e} fore_drop={drop:.4} settled_clearance={:.6}",
        settled.clearance.0
    );
}

/// Step 05 — freeze/orbit, library half: mapped replay over the
/// stored fall track reads the same sample for every frozen
/// local frame (pure reading, never re-simulated). The CLI half
/// (rehearsal fixtures, manifests, MP4 headers) is checked here
/// without ffmpeg; ffprobe facts live in the certification.
#[test]
fn step05_freeze_mapping_and_cli_fixtures() {
    let (_, _, track) = fall_track();
    let frozen = ShotTimeMapping {
        interpolation: FrameInterpolation::Hold,
        segments: vec![TimeSegment {
            local_start: 0,
            local_end: 10,
            rate: TimeRate {
                numerator: 0,
                denominator: 1,
            },
            world_at_start: 30,
        }],
    };
    let held = track.sample_exact(30).expect("sample 30");
    for local in 0..10u32 {
        let frame = track
            .sample_mapped(&frozen, LocalFrame(local))
            .expect("mapped sample");
        assert_eq!(
            frame.bodies, held.bodies,
            "local {local} must read stored sample 30"
        );
    }

    let dir = fixture(&format!("{AM}/05-freeze-orbit"));
    let bullet: Value =
        serde_json::from_slice(&fs::read(dir.join("bullet.json")).unwrap()).unwrap();
    assert_eq!(
        bullet["film"]["shots"][1]["time_mapping"]["segments"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(bullet["cameras"][1]["camera"]["mode"], "orbital");
    for name in ["bullet", "bullet-wide"] {
        let manifest: Value =
            serde_json::from_slice(&fs::read(dir.join(format!("{name}.manifest.json"))).unwrap())
                .unwrap();
        assert_eq!(manifest["frames"], 120, "{name} manifest frames");
        assert_eq!(
            manifest["shots"][1]["modo"].as_str().unwrap_or_default() == "orbital",
            name == "bullet",
            "{name} modo"
        );
        let mp4 = fs::read(dir.join(format!("{name}.mp4"))).unwrap();
        assert_eq!(&mp4[4..8], b"ftyp", "{name} is an MP4 container");
    }
    println!(
        "sai094 step05 freeze: locals 0..10 all read stored sample 30 verbatim; bullet manifests 120 frames, shot B modo orbital"
    );
}

/// Step 06 — one baked motion, two cameras: the same stored
/// sample placed under two different rigid camera transforms.
/// Rigid placement preserves every inter-body distance (the
/// motion data is identical; only the viewpoint moved), and
/// pure-read sampling returns identical bytes in any order.
#[test]
fn step06_same_track_two_cameras() {
    let (_, _, track) = fall_track();
    let frame = track.sample_exact(36).expect("mid-fall sample");
    let cam_b = Affine3 {
        linear: glam::Mat3::from_quat(glam::Quat::from_axis_angle(
            glam::Vec3::Y,
            Radian::from_degrees(40.0).0,
        )),
        translation: glam::Vec3::new(1.5, 0.4, -2.0),
    };
    let ids = ["root", "upper", "fore"];
    let mut max_dist_delta = 0.0f32;
    let mut max_move = 0.0f32;
    for i in 0..ids.len() {
        for j in (i + 1)..ids.len() {
            let a = frame.affine_of(ids[i]).expect("body a");
            let b = frame.affine_of(ids[j]).expect("body b");
            let d_world = (a.translation - b.translation).length();
            let d_cam =
                (cam_b.apply_point(a.translation) - cam_b.apply_point(b.translation)).length();
            max_dist_delta = max_dist_delta.max((d_world - d_cam).abs());
        }
        let p = frame.affine_of(ids[i]).expect("body").translation;
        max_move = max_move.max((cam_b.apply_point(p) - p).length());
    }
    assert!(max_dist_delta <= 1.0e-5, "distance delta {max_dist_delta}");
    assert!(
        max_move > 0.1,
        "camera B must actually move the viewpoint: {max_move}"
    );

    // Pure reading: sample 36 after touching other samples is
    // still the stored sample, byte for byte.
    let _ = track.sample_exact(5).expect("sample 5");
    let _ = track.sample_exact(70).expect("sample 70");
    let again = track.sample_exact(36).expect("sample 36 again");
    assert_eq!(again.bodies, frame.bodies);
    println!(
        "sai094 step06 multi-camera: max_cross_camera_distance_delta={max_dist_delta:.3e} max_viewpoint_move={max_move:.4}"
    );
}

/// Step 07 — generic rig mechanism (no humanoid anywhere): a
/// crane-style chain base → boom → stick → piston whose last
/// joint is prismatic, the fixture-only joint kind. The piston
/// extends the chain by exactly its displacement (clamped at
/// its declared limits); the revolute segments never stretch.
#[test]
fn step07_mechanism_generic_rig() {
    let rig = load_rig(&format!("{AM}/07-mechanism-rig/mechanism-rig.json"));
    rig.validate().expect("mechanism rig validates");
    let origin = |pose: &Pose, bone: &str| {
        rig.evaluate(pose)
            .expect("FK evaluates")
            .bone(bone)
            .expect("bone exists")
            .world
            .translation
    };

    let rest_piston = origin(&Pose::rest(), "piston");
    assert!(
        (rest_piston - glam::Vec3::new(2.0, 0.0, 0.0)).length() < 1.0e-5,
        "rest {rest_piston:?}"
    );

    let extended = Pose::rest().with_displacement("piston_j", Meter(0.25));
    let ext = origin(&extended, "piston");
    assert!(
        (ext - glam::Vec3::new(2.25, 0.0, 0.0)).length() < 1.0e-5,
        "extended {ext:?}"
    );
    assert!(((ext - rest_piston).length() - 0.25).abs() < 1.0e-6);

    // Over-travel clamps at the declared 0.4 m maximum.
    let clamped = Pose::rest().with_displacement("piston_j", Meter(9.0));
    let cl = origin(&clamped, "piston");
    assert!(
        (cl - glam::Vec3::new(2.4, 0.0, 0.0)).length() < 1.0e-5,
        "clamped {cl:?}"
    );

    // Folded crane carrying the piston: boom +90°, stick −90°.
    let folded = Pose::rest()
        .with_angle("boom_j", Radian::from_degrees(90.0))
        .with_angle("stick_j", Radian::from_degrees(-90.0))
        .with_displacement("piston_j", Meter(0.4));
    let stick = origin(&folded, "stick");
    let piston = origin(&folded, "piston");
    assert!(
        (piston - glam::Vec3::new(1.7, 0.7, 0.0)).length() < 1.0e-5,
        "folded piston {piston:?}"
    );
    let extension = (piston - stick).length();
    assert!((extension - 0.9).abs() < 1.0e-5, "chain length {extension}");
    let boom_len = (stick - origin(&folded, "boom")).length();
    assert!(
        (boom_len - 0.7).abs() <= LENGTH_TOLERANCE,
        "boom segment {boom_len}"
    );
    println!(
        "sai094 step07 mechanism: rest_piston={rest_piston:?} extended={ext:?} clamped={cl:?} folded_piston={piston:?} extension={extension:.6}"
    );
}
