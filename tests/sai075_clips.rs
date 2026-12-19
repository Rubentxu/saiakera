//! SAI-075 public surface exercised from outside the crate:
//! the seven standard presets on disk over the SAI-073
//! humanoid rig (SAI-085 FK), deterministic random-access
//! sampling, segment-length preservation, the walk foot-slide
//! measurement, root-motion ownership and explicit SAI-086
//! refinement of sampled poses.

use glam::Vec3;
use saiakera::geometry::Budget;
use saiakera::modules::transforms::Affine3;
use saiakera::motion::clip::{
    BonePathQuery, ClipDef, Interpolation, PRESET_IDS, RootMotionPolicy, blend_samples,
    load_standard_clips, measure_bone_path, resolve_sample, standard_catalog,
};
use saiakera::motion::ik::{
    ContactTarget, IkCause, POSITION_TOLERANCE, TwoBoneChain, UNSUPPORTED_CHAIN,
};
use saiakera::motion::rig::{LENGTH_TOLERANCE, Rig};
use saiakera::operation::OperationContext;
use saiakera::procedural::humanoid::{GeneratedCharacter, HumanoidSpec, generate};
use saiakera::scene::Meter;
use std::path::PathBuf;

fn character() -> GeneratedCharacter {
    let spec = HumanoidSpec::new("walker", Meter(1.75));
    generate(&spec, &Budget::default(), &OperationContext::unlimited()).unwrap()
}

fn standard_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("standard")
}

fn pivot_of(rig: &Rig, bone: &str) -> Vec3 {
    let bone = rig.bones.iter().find(|b| b.id.as_str() == bone).unwrap();
    Vec3::new(bone.pivot[0].0, bone.pivot[1].0, bone.pivot[2].0)
}

/// AC1 (presets): every standard file parses, validates
/// against the humanoid rig, and the embedded catalog is
/// identical in meaning (definition + fingerprint) to disk.
#[test]
fn standard_presets_parse_validate_and_match_disk() {
    let character = character();
    let embedded = standard_catalog().unwrap();
    assert_eq!(embedded.len(), PRESET_IDS.len());
    for id in PRESET_IDS {
        let bytes = std::fs::read(standard_dir().join("actions").join(format!("{id}.json")))
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let disk = ClipDef::parse(&bytes).unwrap_or_else(|e| panic!("{id}: {e}"));
        let kept = embedded
            .get(id)
            .unwrap_or_else(|| panic!("missing preset {id}"));
        assert_eq!(kept, &disk, "{id}");
        assert_eq!(kept.fingerprint(), disk.fingerprint(), "{id}");
        disk.validate_against(&character.rig)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    let loaded = load_standard_clips(&standard_dir(), &OperationContext::unlimited()).unwrap();
    for id in PRESET_IDS {
        assert_eq!(
            loaded.fingerprint(id).unwrap(),
            embedded.fingerprint(id).unwrap()
        );
    }
}

/// AC1/AC3 (FK spot-check): at sampled phases of every preset,
/// FK preserves every rest segment length within the SAI-085
/// tolerance — clips never scale or stretch the rig.
#[test]
fn sampled_poses_preserve_segment_lengths() {
    let character = character();
    let catalog = standard_catalog().unwrap();
    let rig = &character.rig;
    for id in PRESET_IDS {
        let clip = catalog.get(id).unwrap();
        for phase in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            let sample = clip.sample_phase(phase).unwrap();
            let world = rig.evaluate(&sample.pose).unwrap();
            for bone in &rig.bones {
                let Some(rest) = rig.segment_length(bone.id.as_str()) else {
                    continue;
                };
                let parent_id = bone.parent.as_ref().unwrap();
                let parent_world = world.bone(parent_id.as_str()).unwrap();
                let child_world = world.bone(bone.id.as_str()).unwrap();
                let parent_anchor = parent_world
                    .world
                    .apply_point(pivot_of(rig, parent_id.as_str()));
                let child_anchor = child_world
                    .world
                    .apply_point(pivot_of(rig, bone.id.as_str()));
                let posed = (child_anchor - parent_anchor).length();
                assert!(
                    (posed - rest).abs() <= LENGTH_TOLERANCE,
                    "{id} phase {phase} bone {}: rest {rest}, posed {posed}",
                    bone.id
                );
            }
        }
    }
}

/// AC3 (determinism): the same instants sampled alone, in
/// sequence and reordered give identical samples on the walk
/// preset; a repeated measurement is identical too.
#[test]
fn walk_sampling_is_order_independent() {
    let catalog = standard_catalog().unwrap();
    let walk = catalog.get("walk").unwrap();
    let times = [0.0, 0.17, 0.83, 1.19, 2.4, 5.03, 0.6];
    let sequential: Vec<_> = times.iter().map(|t| walk.sample(*t).unwrap()).collect();
    for t in [5.03, 0.6, 0.0, 1.19, 0.83, 2.4, 0.17] {
        let alone = walk.sample(t).unwrap();
        let at = times.iter().position(|x| *x == t).unwrap();
        assert_eq!(alone, sequential[at], "time {t}");
    }
}

/// AC2 (walk fixture): under a constant external root the
/// walk cycle closes on itself (net ankle displacement ~0),
/// both ankles travel the same path, and no sample step jumps
/// — the measured slide of this in-place fixture.
#[test]
fn walk_fixture_foot_paths_are_closed_symmetric_and_bounded() {
    let character = character();
    let catalog = standard_catalog().unwrap();
    let walk = catalog.get("walk").unwrap();
    assert_eq!(walk.root_motion, RootMotionPolicy::External);
    let measure = |bone: &str| {
        let pivot = character
            .rig
            .bones
            .iter()
            .find(|b| b.id.as_str() == bone)
            .unwrap()
            .pivot;
        measure_bone_path(BonePathQuery {
            rig: &character.rig,
            clip: walk,
            bone,
            effector: pivot,
            root_world: Affine3::identity(),
            start: 0.0,
            end: 1.2,
            steps: 49,
        })
        .unwrap()
    };
    let left = measure("foot-l");
    let right = measure("foot-r");
    assert!(left.path_length.0 > 0.1, "left path {:?}", left.path_length);
    assert!(
        left.net_displacement.0 < 1e-4,
        "closed cycle, got {:?}",
        left.net_displacement
    );
    assert!(
        (left.path_length.0 - right.path_length.0).abs() < 0.01,
        "mirrored gait: left {:?}, right {:?}",
        left.path_length,
        right.path_length
    );
    assert!(left.max_step.0 < 0.2, "max step {:?}", left.max_step);
    assert!(right.max_step.0 < 0.2, "max step {:?}", right.max_step);
    // Deterministic: re-measuring reproduces the report exactly.
    assert_eq!(measure("foot-l"), left);
}

/// AC2 (root ownership): an External clip never moves the
/// root (FK under a translated placement shifts rigidly by
/// exactly that placement — no hidden clip displacement to
/// double-count); a ClipOwned turn reports its yaw track.
#[test]
fn root_motion_is_never_double_counted() {
    let character = character();
    let catalog = standard_catalog().unwrap();
    let rig = &character.rig;

    let walk = catalog.get("walk").unwrap();
    let sample = walk.sample(0.3).unwrap();
    assert_eq!(sample.root_local_affine(), Affine3::identity());
    let plain = rig.evaluate(&sample.pose).unwrap();
    let shifted_root = Affine3 {
        linear: glam::Mat3::IDENTITY,
        translation: Vec3::new(2.0, 0.0, 0.0),
    };
    let shifted = rig.evaluate_from(&sample.pose, shifted_root).unwrap();
    for bone in &rig.bones {
        let a = plain.bone(bone.id.as_str()).unwrap().world.translation;
        let b = shifted.bone(bone.id.as_str()).unwrap().world.translation;
        assert!(
            (b - a - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5,
            "{}",
            bone.id
        );
    }

    let turn = catalog.get("turn").unwrap();
    assert_eq!(turn.root_motion, RootMotionPolicy::ClipOwned);
    let mid = turn.sample(0.5).unwrap();
    assert!((mid.root_yaw.0 - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
    let rotated = mid.root_local_affine().apply_point(Vec3::X);
    assert!(
        (rotated - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-3,
        "{rotated:?}"
    );
}

/// AC1 (transitions): blending walk into idle at u=0.5 under
/// smoothstep equals the pose blend of the two samples.
#[test]
fn transitions_blend_samples_deterministically() {
    let catalog = standard_catalog().unwrap();
    let walk = catalog.get("walk").unwrap().sample(0.0).unwrap();
    let idle = catalog.get("idle").unwrap().sample(0.0).unwrap();
    let blended = blend_samples(&walk, &idle, 0.5, Interpolation::Smoothstep).unwrap();
    assert_eq!(
        blended.pose,
        saiakera::motion::clip::blend_poses(&walk.pose, &idle.pose, 0.5, Interpolation::Smoothstep)
            .unwrap()
    );
    assert_eq!(
        blended,
        blend_samples(&walk, &idle, 0.5, Interpolation::Smoothstep).unwrap()
    );
}

/// AC3 (IK reconciliation): a sampled walk pose refined
/// against a reachable hand target reaches it through FK
/// with lengths intact; an unreachable target reports its
/// cause without stretching; an unsupported chain rejects
/// with the SAI-086 code. Sampling itself never invokes IK.
#[test]
fn ik_refinement_of_a_sampled_pose_is_explicit_and_bounded() {
    let character = character();
    let rig = &character.rig;
    let catalog = standard_catalog().unwrap();
    let walk = catalog.get("walk").unwrap();

    // Left arm chain (spherical shoulder + revolute elbow,
    // the SAI-086 supported combination whose bend side and
    // hinge limits the humanoid declaration satisfies).
    // Effector: hand anchor in the forearm frame — hand rest
    // + hand pivot, the SAI-085 segment anchor invariant
    // under the wrist.
    let (hand_rest, hand_pivot) = {
        let hand = rig
            .bones
            .iter()
            .find(|b| b.id.as_str() == "hand-l")
            .unwrap();
        (hand.rest_translation, hand.pivot)
    };
    let mut effector = [Meter(0.0); 3];
    for k in 0..3 {
        effector[k] = Meter(hand_rest[k].0 + hand_pivot[k].0);
    }
    let chain = TwoBoneChain::new("torso", "upper-arm-l", "forearm-l").with_effector(effector);

    let base = walk.sample(0.0).unwrap();
    let base_world = rig.evaluate(&base.pose).unwrap();
    let hand_base = base_world
        .bone("hand-l")
        .unwrap()
        .world
        .apply_point(pivot_of(rig, "hand-l"));
    // Reachable by construction: 8 cm from the base hand
    // toward the shoulder anchor (shortening the chain, well
    // inside L1 + L2 even though the sampled arm is extended).
    let shoulder_anchor = base_world
        .bone("upper-arm-l")
        .unwrap()
        .world
        .apply_point(pivot_of(rig, "upper-arm-l"));
    let toward_shoulder = (shoulder_anchor - hand_base).normalize();
    let target_pos = hand_base + toward_shoulder * 0.08;
    // No pole: SAI-086 branch policy (2) keeps the sampled
    // pose's elbow side.
    let target = ContactTarget::new([
        Meter(target_pos.x),
        Meter(target_pos.y),
        Meter(target_pos.z),
    ]);
    let resolved = resolve_sample(
        rig,
        walk,
        0.0,
        &[(chain.clone(), target)],
        Affine3::identity(),
    )
    .unwrap();
    assert_eq!(
        resolved.sample, base,
        "refinement must not mutate the sample"
    );
    assert!(
        resolved.solution.reached,
        "{:?}",
        resolved.solution.outcomes[0].causes
    );
    assert!(resolved.solution.outcomes[0].residual_distance < POSITION_TOLERANCE);
    // Lengths still hold on the merged pose.
    let merged = rig.evaluate(&resolved.pose).unwrap();
    for bone_id in ["upper-arm-l", "forearm-l", "hand-l"] {
        let bone = rig.bones.iter().find(|b| b.id.as_str() == bone_id).unwrap();
        let rest = rig.segment_length(bone_id).unwrap();
        let parent = merged.bone(bone.parent.as_ref().unwrap().as_str()).unwrap();
        let child = merged.bone(bone_id).unwrap();
        let posed = (child.world.apply_point(pivot_of(rig, bone_id))
            - parent
                .world
                .apply_point(pivot_of(rig, bone.parent.as_ref().unwrap().as_str())))
        .length();
        assert!((posed - rest).abs() <= LENGTH_TOLERANCE, "{bone_id}");
    }

    // Unreachable: reported, never stretched to fit.
    let far = ContactTarget::new([Meter(10.0), Meter(0.5), Meter(0.0)]);
    let resolved =
        resolve_sample(rig, walk, 0.0, &[(chain.clone(), far)], Affine3::identity()).unwrap();
    let outcome = &resolved.solution.outcomes[0];
    assert!(!resolved.solution.reached);
    assert!(
        outcome.causes.iter().any(|c| matches!(c, IkCause::TooFar)),
        "{:?}",
        outcome.causes
    );
    let upper = rig.segment_length("upper-arm-l").unwrap();
    let lower = rig.segment_length("hand-l").unwrap();
    let root_anchor = {
        let world = rig.evaluate(&resolved.pose).unwrap();
        world
            .bone("upper-arm-l")
            .unwrap()
            .world
            .apply_point(pivot_of(rig, "upper-arm-l"))
    };
    let achieved = outcome.achieved_position;
    assert!((achieved - root_anchor).length() <= upper + lower + 1e-3);

    // Unsupported combination (revolute waist + spherical
    // neck) rejects with the stable SAI-086 code.
    let bad_chain = TwoBoneChain::new("pelvis", "torso", "neck");
    let err = resolve_sample(
        rig,
        walk,
        0.0,
        &[(
            bad_chain,
            ContactTarget::new([Meter(0.0), Meter(1.2), Meter(0.3)]),
        )],
        Affine3::identity(),
    )
    .unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_CHAIN, "{err}");
}
