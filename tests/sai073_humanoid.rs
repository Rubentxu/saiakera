//! SAI-073 public surface exercised from outside the crate:
//! the standard character recipes on disk, the typed humanoid
//! generator over them, the rig it builds (SAI-085) and the
//! wardrobe attachments following forward kinematics.

use glam::{Quat, Vec3};
use saiakera::geometry::{Budget, Radian, TRIANGLE_BUDGET_EXCEEDED};
use saiakera::modules::transforms::effective_actor;
use saiakera::motion::rig::{BoneWorld, LENGTH_TOLERANCE, Pose, RigWorld};
use saiakera::operation::{OPERATION_BUDGET_EXCEEDED, OperationContext};
use saiakera::procedural::humanoid::{
    BOOTS_RECIPE, COAT_RECIPE, HAIR_RECIPE, HAT_RECIPE, HUMANOID_RECIPE, HairStyle, HumanoidSpec,
    INVALID_HUMANOID_PARAMETER, INVALID_PROPORTIONS, generate, generate_proxy, standard_catalog,
};
use saiakera::procedural::{Invocation, RecipeCatalog, RecipeDef, ResolvedPart};
use saiakera::scene::Meter;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn budget() -> Budget {
    Budget::default()
}

fn unlimited() -> OperationContext {
    OperationContext::unlimited()
}

fn full_spec(actor: &str) -> HumanoidSpec {
    let mut spec = HumanoidSpec::new(actor, Meter(1.75));
    spec.coat = true;
    spec.hat = true;
    spec.boots = true;
    spec.hair = HairStyle::Long;
    spec.seed = 3;
    spec
}

fn files() -> Vec<(&'static str, PathBuf)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("standard/characters");
    vec![
        (HUMANOID_RECIPE, root.join("humanoid.json")),
        (COAT_RECIPE, root.join("wardrobe-coat.json")),
        (HAT_RECIPE, root.join("wardrobe-hat.json")),
        (BOOTS_RECIPE, root.join("wardrobe-boots.json")),
        (HAIR_RECIPE, root.join("hair.json")),
    ]
}

/// AC1/AC2 (recipes): every standard character file parses
/// through the bounded reader, validates, registers and
/// resolves with its defaults to the expected part set; the
/// embedded standard catalog is byte-identical in meaning to
/// the files on disk.
#[test]
fn standard_recipe_files_parse_validate_and_resolve_defaults() {
    let mut catalog = RecipeCatalog::new();
    for (id, path) in files() {
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let definition = RecipeDef::parse(&bytes).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        definition.validate(id).unwrap();
        catalog.register(id, definition).unwrap();
    }
    let expected: [(&str, usize); 5] = [
        (HUMANOID_RECIPE, 19),
        (COAT_RECIPE, 2),
        (HAT_RECIPE, 2),
        (BOOTS_RECIPE, 2),
        (HAIR_RECIPE, 2),
    ];
    for (id, parts) in expected {
        let asset = catalog
            .resolve(id, &Invocation::default(), &budget())
            .unwrap();
        assert_eq!(asset.parts.len(), parts, "{id}");
        assert_eq!(asset.recipe_id, id);
    }
    let body = catalog
        .resolve(HUMANOID_RECIPE, &Invocation::default(), &budget())
        .unwrap();
    for name in ["pelvis", "head", "hand-l", "foot-r", "nose", "eye-l"] {
        assert!(body.parts.iter().any(|p| p.part == name), "missing {name}");
    }
    let embedded = standard_catalog().unwrap();
    for (id, path) in files() {
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            embedded.get(id),
            Some(&RecipeDef::parse(&bytes).unwrap()),
            "embedded {id} differs from {path:?}"
        );
    }
}

/// AC (integration): the JSON defaults are the reference adult
/// (1.75 m) the generator lays out — resolving the default
/// invocation lands every bone part on the generator's layout
/// centers, so recipe file and rig cannot drift apart.
#[test]
fn json_defaults_match_generator_reference_layout() {
    let mut catalog = RecipeCatalog::new();
    for (id, path) in files() {
        let bytes = std::fs::read(&path).unwrap();
        catalog
            .register(id, RecipeDef::parse(&bytes).unwrap())
            .unwrap();
    }
    let from_json = catalog
        .resolve(HUMANOID_RECIPE, &Invocation::default(), &budget())
        .unwrap();
    let spec = HumanoidSpec::new("reference", Meter(1.75));
    let generated = generate(&spec, &budget(), &unlimited()).unwrap();
    for part in &generated.body.parts {
        let json_part: &ResolvedPart = from_json
            .parts
            .iter()
            .find(|candidate| candidate.part == part.part)
            .unwrap_or_else(|| panic!("json body lacks {}", part.part));
        for axis in 0..3 {
            let diff = (json_part.placement_translation[axis].0
                - part.placement_translation[axis].0)
                .abs();
            assert!(
                diff <= 1.0e-4,
                "{} axis {axis}: json {} vs generator {}",
                part.part,
                json_part.placement_translation[axis].0,
                part.placement_translation[axis].0
            );
        }
    }
    let crown = from_json
        .anchors
        .iter()
        .find(|anchor| anchor.name == "crown")
        .unwrap();
    assert!((crown.position[1].0 - 1.75).abs() <= 1.0e-3, "{crown:?}");
}

/// AC (determinism): equal specs generate equal fingerprints,
/// byte-identical meshes, assemblies, rigs and bounds on every
/// run, through fresh catalogs.
#[test]
fn determinism_repeat_equality() {
    let spec = HumanoidSpec::harbor_worker();
    let first = generate(&spec, &budget(), &unlimited()).unwrap();
    let second = generate(&spec, &budget(), &unlimited()).unwrap();
    assert_eq!(first.body.fingerprint, second.body.fingerprint);
    let fingerprints: Vec<_> = first
        .wardrobe
        .iter()
        .map(|asset| asset.fingerprint.clone())
        .collect();
    let other: Vec<_> = second
        .wardrobe
        .iter()
        .map(|asset| asset.fingerprint.clone())
        .collect();
    assert_eq!(fingerprints, other);
    for (left, right) in first
        .body
        .parts
        .iter()
        .chain(first.wardrobe.iter().flat_map(|a| a.parts.iter()))
        .zip(
            second
                .body
                .parts
                .iter()
                .chain(second.wardrobe.iter().flat_map(|a| a.parts.iter())),
        )
    {
        assert_eq!(left.part, right.part);
        assert_eq!(left.mesh.canonical_bytes(), right.mesh.canonical_bytes());
    }
    let describe = |character: &saiakera::procedural::GeneratedCharacter| {
        character
            .assembly
            .instances
            .iter()
            .map(|inst| {
                (
                    inst.id.clone(),
                    inst.position,
                    inst.parent.clone(),
                    inst.part.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(describe(&first), describe(&second));
    assert_eq!(first.rig, second.rig);
    assert_eq!(first.bounds, second.bounds);
}

/// AC (validation): boundary-valid specs generate; every bad
/// parameter or proportion invariant rejects with its stable
/// code before geometry is built.
#[test]
fn proportion_and_parameter_bounds() {
    for height in [0.60_f32, 2.60] {
        let spec = HumanoidSpec::new("edge", Meter(height));
        generate(&spec, &budget(), &unlimited()).unwrap();
    }
    // Edge-of-range fractions that still sum to one generate.
    let mut edge = HumanoidSpec::new("edge", Meter(1.70));
    edge.proportions.ankle = 0.025;
    edge.proportions.shin = 0.180;
    edge.proportions.thigh = 0.180;
    edge.proportions.hip_drop = 0.040;
    edge.proportions.pelvis_waist = 0.070;
    edge.proportions.torso = 0.320;
    edge.proportions.neck = 0.060;
    edge.proportions.head = 0.125;
    edge.proportions.shoulder_w = 0.340;
    edge.proportions.torso_w = 0.280;
    edge.proportions.head_w = 0.070;
    edge.proportions.thigh_r = 0.060;
    generate(&edge, &budget(), &unlimited()).unwrap();

    let rejected = |mutate: &dyn Fn(&mut HumanoidSpec), code: &str| {
        let mut spec = HumanoidSpec::new("victim", Meter(1.75));
        mutate(&mut spec);
        let error = generate(&spec, &budget(), &unlimited()).unwrap_err();
        assert_eq!(error.code, code, "{error}");
    };
    rejected(&|s| s.height = Meter(0.50), INVALID_HUMANOID_PARAMETER);
    rejected(&|s| s.height = Meter(f32::NAN), INVALID_HUMANOID_PARAMETER);
    rejected(&|s| s.proportions.shin = 0.310, INVALID_HUMANOID_PARAMETER);
    rejected(
        &|s| s.proportions.shin = f32::NAN,
        INVALID_HUMANOID_PARAMETER,
    );
    rejected(&|s| s.palette.skin[0] = 1.5, INVALID_HUMANOID_PARAMETER);
    rejected(&|s| s.actor = String::new(), INVALID_HUMANOID_PARAMETER);
    rejected(
        &|s| s.actor = "has space".to_string(),
        INVALID_HUMANOID_PARAMETER,
    );
    rejected(&|s| s.actor = "x".repeat(33), INVALID_HUMANOID_PARAMETER);
    rejected(
        &|s| s.facing_yaw = Radian(f32::INFINITY),
        INVALID_HUMANOID_PARAMETER,
    );
    // Vertical fractions no longer sum to one.
    rejected(&|s| s.proportions.torso = 0.280, INVALID_PROPORTIONS);
    // Shoulders narrower than hips.
    rejected(
        &|s| {
            s.proportions.shoulder_w = 0.170;
            s.proportions.hip_w = 0.200;
        },
        INVALID_PROPORTIONS,
    );
    // Head at least as wide as shoulders.
    rejected(
        &|s| {
            s.proportions.head_w = 0.120;
            s.proportions.shoulder_w = 0.170;
        },
        INVALID_PROPORTIONS,
    );
    // Chest wider than shoulders.
    rejected(
        &|s| {
            s.proportions.torso_w = 0.280;
            s.proportions.shoulder_w = 0.170;
        },
        INVALID_PROPORTIONS,
    );
    // Hip spacing does not clear the thigh radius.
    rejected(
        &|s| {
            s.proportions.hip_w = 0.100;
            s.proportions.thigh_r = 0.060;
        },
        INVALID_PROPORTIONS,
    );
}

fn bone_world<'a>(world: &'a RigWorld, bone: &str) -> &'a BoneWorld {
    world
        .bone(bone)
        .unwrap_or_else(|| panic!("missing bone {bone}"))
}

fn pivot_vec(bone: &str, rig: &saiakera::motion::rig::Rig) -> Vec3 {
    let bone = rig
        .bones
        .iter()
        .find(|candidate| candidate.id.as_str() == bone)
        .unwrap();
    Vec3::new(bone.pivot[0].0, bone.pivot[1].0, bone.pivot[2].0)
}

fn anchor(world: &RigWorld, rig: &saiakera::motion::rig::Rig, bone: &str) -> Vec3 {
    bone_world(world, bone)
        .world
        .apply_point(pivot_vec(bone, rig))
}

/// AC (wardrobe/FK): the rig cross-validates against the
/// scene, segment lengths survive every pose, wardrobe and
/// face attachments follow their bones rigidly, and the
/// hand/foot/head pivots are the fixed points of their own
/// joint rotations.
#[test]
fn wardrobe_attachment_and_fk_rigidity() {
    let character = generate(&full_spec("poseur"), &budget(), &unlimited()).unwrap();
    let rig = &character.rig;
    rig.validate_against(&character.assembly).unwrap();
    assert_eq!(rig.bones.len(), 16);
    assert_eq!(rig.attachments.len(), 13, "face 3 + coat/hat/hair/boots");

    let rest = rig.evaluate(&Pose::rest()).unwrap();
    let shoulder_quat = Quat::from_axis_angle(Vec3::Z, 0.8);
    let posed = Pose::rest()
        .with_angle("elbow-l", Radian(-1.2))
        .with_angle("knee-r", Radian(1.1))
        .with_angle("head-turn", Radian(0.9))
        .with_rotation(
            "shoulder-l",
            [
                shoulder_quat.x,
                shoulder_quat.y,
                shoulder_quat.z,
                shoulder_quat.w,
            ],
        )
        .with_angle("ankle-l", Radian(0.4));
    let posed_world = rig.evaluate_on(&character.assembly, &posed).unwrap();
    for bone in &rig.bones {
        assert_eq!(
            bone_world(&posed_world, bone.id.as_str()).actor,
            "poseur",
            "{}",
            bone.id
        );
        let Some(rest_length) = rig.segment_length(bone.id.as_str()) else {
            continue;
        };
        let parent = bone.parent.as_ref().unwrap().as_str();
        let posed_length = (anchor(&posed_world, rig, bone.id.as_str())
            - anchor(&posed_world, rig, parent))
        .length();
        assert!(
            (posed_length - rest_length).abs() <= LENGTH_TOLERANCE + 1.0e-6,
            "{} segment {rest_length} -> {posed_length}",
            bone.id
        );
    }
    // Coat follows the torso rigidly: same rotation, same
    // offset distance, under the combined pose and a waist bend.
    let bent = Pose::rest().with_angle("waist", Radian(0.4));
    for pose in [&posed, &bent] {
        let world = rig.evaluate(pose).unwrap();
        let torso = bone_world(&world, "torso");
        let coat = world.attachment("attach-coat-body").unwrap();
        let rest_coat = rest.attachment("attach-coat-body").unwrap();
        let rest_torso = bone_world(&rest, "torso");
        assert!(
            (coat.world.translation - torso.world.translation).length()
                - (rest_coat.world.translation - rest_torso.world.translation).length()
                < 1.0e-5
        );
        for column in 0..3 {
            for row in 0..3 {
                let a = coat.world.linear.to_cols_array_2d()[column][row];
                let b = torso.world.linear.to_cols_array_2d()[column][row];
                assert!((a - b).abs() < 1.0e-6, "coat linear differs from torso");
            }
        }
    }
    // Hat, nose and boot follow their bones. The brim center
    // sits on the head-turn axis, so the hat follows by
    // rotation rather than translation; its edge point moves.
    let moved = |id: &str| {
        let before = rest.attachment(id).unwrap().world.translation;
        let after = posed_world.attachment(id).unwrap().world.translation;
        (before - after).length()
    };
    let hat_rest = rest.attachment("attach-hat-brim").unwrap();
    let hat_posed = posed_world.attachment("attach-hat-brim").unwrap();
    let edge_rest = hat_rest.world.apply_point(Vec3::new(0.14, 0.0, 0.0));
    let edge_posed = hat_posed.world.apply_point(Vec3::new(0.14, 0.0, 0.0));
    assert!(
        (edge_rest - edge_posed).length() > 0.01,
        "hat did not follow head"
    );
    assert!(moved("attach-nose") > 0.01, "nose did not follow head");
    assert!(
        moved("attach-boot-l-foot") > 0.01,
        "boot did not follow foot"
    );
    // Own-joint pivots are fixed points of their own rotation.
    let cases: [(&str, Pose); 3] = [
        (
            "hand-r",
            Pose::rest().with_rotation("wrist-r", {
                let q = Quat::from_axis_angle(Vec3::X, 0.9);
                [q.x, q.y, q.z, q.w]
            }),
        ),
        ("head", Pose::rest().with_angle("head-turn", Radian(-1.1))),
        ("foot-l", Pose::rest().with_angle("ankle-l", Radian(0.7))),
    ];
    for (bone, pose) in cases {
        assert_ne!(pivot_vec(bone, rig), Vec3::ZERO, "{bone} pivot is zero");
        let world = rig.evaluate(&pose).unwrap();
        let after = anchor(&world, rig, bone);
        let before = anchor(&rest, rig, bone);
        assert!(
            (after - before).length() < 1.0e-5,
            "{bone} anchor moved under its own joint: {before} -> {after}"
        );
        // The bone visibly rotated: its origin moved, or its
        // orientation did (the head center lies on the yaw axis).
        let origin_moved = (bone_world(&world, bone).world.translation
            - bone_world(&rest, bone).world.translation)
            .length();
        let turned = bone_world(&world, bone).world.linear.to_cols_array_2d();
        let turned_rest = bone_world(&rest, bone).world.linear.to_cols_array_2d();
        let orientation_moved = (0..3)
            .flat_map(|c| (0..3).map(move |r| (c, r)))
            .map(|(c, r)| (turned[c][r] - turned_rest[c][r]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            origin_moved > 0.005 || orientation_moved > 1.0e-3,
            "{bone} did not rotate under its own joint"
        );
    }
}

/// AC2 (identity): articulated and proxy share one
/// `(actor, part)` set, parts carry stable named joints and
/// anchors, and bone worlds report the character actor.
#[test]
fn identity_stability_across_representations() {
    let spec = full_spec("twin");
    let articulated = generate(&spec, &budget(), &unlimited()).unwrap();
    let proxy = generate_proxy(&spec, &budget(), &unlimited()).unwrap();
    let identity = |character: &saiakera::procedural::GeneratedCharacter| {
        character
            .assembly
            .instances
            .iter()
            .map(|inst| {
                (
                    effective_actor(&inst.id, inst.actor.as_deref()),
                    inst.part.clone().unwrap_or_default(),
                )
            })
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(identity(&articulated), identity(&proxy));
    assert_eq!(articulated.assembly.instances.len(), 29);
    assert!(proxy.rig.bones.is_empty() && proxy.rig.joints.is_empty());
    assert!(
        articulated
            .assembly
            .instances
            .iter()
            .all(|inst| inst.representation.as_deref() == Some("articulated"))
    );
    assert!(
        proxy
            .assembly
            .instances
            .iter()
            .all(|inst| inst.representation.as_deref() == Some("proxy"))
    );
    let joint_ids: BTreeSet<_> = articulated
        .rig
        .joints
        .iter()
        .map(|joint| joint.id.as_str().to_string())
        .collect();
    for name in [
        "waist",
        "neck",
        "head-turn",
        "shoulder-l",
        "elbow-r",
        "wrist-l",
        "hip-r",
        "knee-l",
        "ankle-r",
    ] {
        assert!(joint_ids.contains(name), "missing joint {name}");
    }
    assert_eq!(joint_ids.len(), 15);
    for anchor_name in ["crown", "face", "wrist-l", "toe-l"] {
        assert!(
            articulated
                .body
                .anchors
                .iter()
                .any(|anchor| anchor.name == anchor_name),
            "missing anchor {anchor_name}"
        );
    }
    let face = articulated
        .body
        .anchors
        .iter()
        .find(|anchor| anchor.name == "face")
        .unwrap();
    assert!(face.position[2].0 > 0.0, "face anchor must sit at +Z front");
}

/// AC1 (two characters): the presets differ in actor,
/// proportions, wardrobe set, hair length, facing and palette,
/// and therefore in fingerprint and bounds.
#[test]
fn two_distinguishable_characters() {
    let worker = generate(&HumanoidSpec::harbor_worker(), &budget(), &unlimited()).unwrap();
    let mapper = generate(&HumanoidSpec::cartographer(), &budget(), &unlimited()).unwrap();
    assert_ne!(worker.actor, mapper.actor);
    assert_ne!(worker.body.fingerprint, mapper.body.fingerprint);
    assert!(worker.part("coat-body").is_some());
    assert!(worker.part("hat-brim").is_none());
    assert!(mapper.part("hat-brim").is_some());
    assert!(mapper.part("coat-body").is_none());
    assert_ne!(worker.spec.palette, mapper.spec.palette);
    assert!((worker.bounds.height() - mapper.bounds.height()).abs() > 0.10);
    let back_extent = |character: &saiakera::procedural::GeneratedCharacter| {
        let part = character.part("hair-back").unwrap();
        let min_y = part
            .mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = part
            .mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        max_y - min_y
    };
    assert!(
        back_extent(&mapper) > back_extent(&worker) * 3.0,
        "long hair must be visibly longer than short hair"
    );
    // The cartographer's 30-degree yaw is carried by the root
    // placement rig evaluation composes under.
    let turned = mapper.root_world().apply_vector(Vec3::Z);
    assert!(turned.x.abs() > 0.4 && turned.z.abs() > 0.4, "{turned:?}");
    let straight = worker.root_world().apply_vector(Vec3::Z);
    assert!((straight - Vec3::Z).length() < 1.0e-6, "{straight:?}");
}

/// AC (catalog): the standard recipes round-trip through the
/// cinematic catalog document and through the folder view,
/// while a legacy document without the `recipes` key keeps its
/// original key set.
#[test]
fn legacy_catalog_round_trip() {
    use saiakera::cinematic_composition::Catalog;
    let mut catalog = Catalog {
        version: 1,
        ..Catalog::default()
    };
    for (id, definition) in standard_catalog().unwrap().recipes() {
        catalog.recipes.insert(id.clone(), definition.clone());
    }
    catalog.validate().unwrap();
    let written = serde_json::to_string(&catalog).unwrap();
    assert!(written.contains("\"recipes\""), "{written}");
    let reread: Catalog = serde_json::from_str(&written).unwrap();
    assert_eq!(reread.recipes, catalog.recipes);
    reread.validate().unwrap();
    let view = RecipeCatalog::from_catalog(&reread);
    let asset = view
        .resolve(HUMANOID_RECIPE, &Invocation::default(), &budget())
        .unwrap();
    assert_eq!(asset.parts.len(), 19);

    let legacy = r#"{"version":1,"characters":{},"props":{}}"#;
    let legacy_catalog: Catalog = serde_json::from_str(legacy).unwrap();
    let rewritten = serde_json::to_string(&legacy_catalog).unwrap();
    assert!(!rewritten.contains("recipes"), "{rewritten}");
    assert!(legacy_catalog.recipes.is_empty());
}

fn aabb(part: &ResolvedPart, extra: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let linear = glam::Mat3::from_cols_array_2d(&part.placement_linear);
    let origin = Vec3::new(
        part.placement_translation[0].0 + extra[0],
        part.placement_translation[1].0 + extra[1],
        part.placement_translation[2].0 + extra[2],
    );
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in &part.mesh.vertices {
        let world = linear * Vec3::from_array(vertex.position) + origin;
        for axis in 0..3 {
            let value = [world.x, world.y, world.z][axis];
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
        }
    }
    (min, max)
}

/// AC3 (bounds evidence, no renderer): front/side/back extents
/// of the reference character — symmetric width at the
/// shoulder line, nose ahead of the head surface at +Z, hair
/// back behind it at −Z, toes ahead of the ankle.
#[test]
fn bounds_front_side_back_evidence() {
    let character = generate(&full_spec("evidence"), &budget(), &unlimited()).unwrap();
    let bounds = character.bounds;
    let shoulder_width = 0.260_f32 * 1.75;
    assert!(
        (bounds.width_x() - shoulder_width).abs() < 0.01,
        "width_x {} vs shoulders {shoulder_width}",
        bounds.width_x()
    );
    assert!(
        (bounds.min[0] + bounds.max[0]).abs() < 1.0e-4,
        "character must be left/right symmetric: {:?}",
        bounds.min
    );
    assert!(bounds.height() > 1.75 * 0.99 && bounds.height() < 1.75 * 1.15);
    assert!(bounds.depth_z() > 0.130 * 1.75 && bounds.depth_z() < bounds.height());
    let head = character.part("head").unwrap();
    let (_, head_max) = aabb(head, [0.0, 0.0, 0.0]);
    let nose = character.part("nose").unwrap();
    let (_, nose_max) = aabb(nose, [0.0, 0.0, 0.0]);
    assert!(nose_max[2] > head_max[2], "nose must lead the face at +Z");
    let head_center_y = character
        .body
        .anchors
        .iter()
        .find(|anchor| anchor.name == "crown")
        .unwrap()
        .position[1]
        .0
        - 0.115 * 1.75 / 2.0;
    let hair_back = character.part("hair-back").unwrap();
    let (back_min, _) = aabb(hair_back, [0.0, head_center_y, 0.0]);
    assert!(
        back_min[2] < 0.0,
        "hair back must sit at -Z: {:?}",
        back_min
    );
    let foot = character.part("foot-l").unwrap();
    let (foot_min, foot_max) = aabb(foot, [0.0, 0.0, 0.0]);
    assert!(foot_max[2] > 0.0, "toe must reach ahead of the ankle");
    assert!(foot_min[2] < foot_max[2]);
}

/// AC (budgets): SAI-069 mesh budgets and the SAI-048 charge
/// both abort generation with their stable codes; the
/// defaults admit the reference character.
#[test]
fn budgets_and_operation_context_abort() {
    let spec = full_spec("bounded");
    let tiny = Budget {
        max_triangles: 10,
        max_vertices: 1_000_000,
        max_total_triangles: 1_000_000,
    };
    let error = generate(&spec, &tiny, &unlimited()).unwrap_err();
    assert_eq!(error.code, TRIANGLE_BUDGET_EXCEEDED, "{error}");
    let starved = OperationContext::new(3);
    let error = generate(&spec, &budget(), &starved).unwrap_err();
    assert_eq!(error.code, OPERATION_BUDGET_EXCEEDED, "{error}");
    assert!(starved.used() > 0);
}
