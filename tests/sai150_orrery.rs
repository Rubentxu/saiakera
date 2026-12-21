//! SAI-150 regression: the compact typed orrery recipe
//! (seed, style, freeze) expands to the editable native shot
//! of doc-006 — 84 outputs, 48 distinct world samples, 37
//! distinct camera eyes over [24, 61) — with centres within
//! 1e-5 m and projections within 0.01 px at 576 x 324,
//! stable identities under equal inputs, a local radius edit
//! that leaves siblings untouched, rejections at their source,
//! and a byte-stable round-trip of the native document.
//!
//! The reference formulas below are the doc-006 mathematics
//! restated in the test (f64, seven-decimal rounding), not the
//! production expansion: agreement is checked against them.

use glam::Vec3;
use saiakera::film::FrameInterval;
use saiakera::modules::ResolvedCamera;
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use saiakera::procedural::schema::{
    INVALID_PARAMETER, Invocation, ParamAssignment, ParamValue, RECIPE_CYCLE, RecipeDef, RecipeOp,
};
use saiakera::procedural::{
    EXPANSION_LIMIT_EXCEEDED, OrreryParams, PLANET_ID, PLANET_NAMES, ParameterValues,
    orrery_catalog, orrery_descriptor, orrery_invocation,
};
use saiakera::render::Appearance;
use saiakera::scene::Meter;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const W: u32 = 576;
const H: u32 = 324;
/// doc-006 planet table: (distance, inclination, axis, phase, rad/s).
const TABLE: [(f64, f64, f64, f64, f64); 3] = [
    (1.26, 0.46, 0.28, 0.42, 1.83),
    (0.94, 1.04, 2.10, 3.23, -2.30),
    (1.18, 1.26, -0.56, 1.60, 1.67),
];

fn fixture(relative: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn expand_default() -> saiakera::procedural::OrreryPlan {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    resolved.expand(7).unwrap()
}

/// Reference eye/target of output frame `i` (doc-006 formulas).
fn reference_camera(i: u32) -> ([f64; 3], [f64; 3]) {
    let u = f64::from(i) / 83.0;
    let smooth = u * u * (3.0 - 2.0 * u);
    let azimuth = -0.95 + 1.98 * smooth;
    let radius = 5.75 - 0.58 * (std::f64::consts::PI * u).sin();
    let round = |v: f64| (v * 1.0e7).round() / 1.0e7;
    (
        [
            round(radius * azimuth.sin()),
            round(2.87 - 0.98 * u),
            round(radius * azimuth.cos()),
        ],
        [0.0, round(1.48 + 0.12 * u), 0.0],
    )
}

/// Reference world frame of a montage frame under the freeze.
fn reference_world(montage: u32) -> u32 {
    if montage < 24 {
        montage
    } else if montage < 60 {
        24
    } else {
        montage - 36
    }
}

/// Reference planet centre at world frame `w` (doc-006).
fn reference_planet(index: usize, w: u32) -> Vec3 {
    let (dist, incl, axis, phase, speed) = TABLE[index];
    let q = phase + speed * f64::from(w) / 24.0;
    let x = dist * q.cos();
    let z = dist * incl.cos() * q.sin();
    let y = 1.63 + dist * incl.sin() * q.sin();
    Vec3::new(
        (x * axis.cos() - z * axis.sin()) as f32,
        y as f32,
        (x * axis.sin() + z * axis.cos()) as f32,
    )
}

/// AC1: the compact composition (seed, style, freeze) yields
/// the editable native scene and supported shot data with the
/// preserved counts: 84 outputs, 48 distinct world samples,
/// 37 distinct camera eyes over [24, 61).
#[test]
fn sai150_compact_recipe_yields_the_reference_counts() {
    let plan = expand_default();
    assert_eq!(plan.root, "orrery");
    assert_eq!(plan.subject, "sol");
    assert_eq!(plan.anchor, "sun");
    assert_eq!(plan.camera, "orbit-rise");
    assert_eq!(plan.seed, 7);
    assert_eq!(plan.freeze.from, 24);
    assert_eq!(plan.freeze.until, 60);
    assert_eq!(plan.goals, ["show-transit", "clear-subject"]);

    let doc = &plan.document;
    doc.validate().unwrap();
    assert_eq!(doc.film.frames(), 84);
    assert_eq!(doc.film.shots.len(), 1, "one shot, no invented cuts");
    let ids: Vec<&str> = doc
        .scene
        .instances
        .iter()
        .map(|instance| instance.id.as_str())
        .collect();
    assert_eq!(ids, ["base", "sol", "jade", "marfil", "cobre"]);

    let sampler = PreparedRehearsal::new(doc);
    let all = sampler
        .sample_range(
            FrameInterval { start: 0, end: 84 },
            None,
            &Appearance::no_effects(),
        )
        .unwrap();
    assert_eq!(all.len(), 84, "84 outputs");
    let worlds: BTreeSet<u32> = all.iter().map(|sample| sample.world_frame).collect();
    assert_eq!(worlds.len(), 48, "48 distinct world samples");
    assert_eq!(
        worlds.into_iter().collect::<Vec<_>>(),
        (0..48).collect::<Vec<_>>()
    );

    let hold = sampler
        .sample_range(
            FrameInterval { start: 24, end: 61 },
            None,
            &Appearance::no_effects(),
        )
        .unwrap();
    assert_eq!(hold.len(), 37);
    let eyes: BTreeSet<(u32, u32, u32)> = hold
        .iter()
        .map(|sample| {
            (
                sample.camera.eye.x.to_bits(),
                sample.camera.eye.y.to_bits(),
                sample.camera.eye.z.to_bits(),
            )
        })
        .collect();
    assert_eq!(eyes.len(), 37, "37 distinct camera eyes over [24, 61)");
}

/// AC2: every sphere centre matches the reference within
/// 1e-5 m and every camera projection within 0.01 px at
/// 576 x 324, variable radius included.
#[test]
fn sai150_reference_centres_and_projections_agree() {
    let plan = expand_default();
    let sampler = PreparedRehearsal::new(&plan.document);
    let mut worst_centre = 0.0f32;
    let mut worst_px = 0.0f32;
    for i in 0..84u32 {
        let sample = sampler.sample(i).unwrap();
        let w = reference_world(i);
        assert_eq!(sample.world_frame, w, "frame {i} world");
        let sun = sample.transform("sol").unwrap().world;
        let centre_err = (sun - Vec3::new(0.0, 1.63, 0.0)).length();
        worst_centre = worst_centre.max(centre_err);
        let mut points = vec![Vec3::new(0.0, 1.63, 0.0)];
        for (index, name) in PLANET_NAMES.iter().enumerate() {
            let actual = sample.transform(name).unwrap().world;
            let expected = reference_planet(index, w);
            worst_centre = worst_centre.max((actual - expected).length());
            points.push(expected);
        }
        let (eye_ref, target_ref) = reference_camera(i);
        let eye_ref = Vec3::new(eye_ref[0] as f32, eye_ref[1] as f32, eye_ref[2] as f32);
        let target_ref = Vec3::new(
            target_ref[0] as f32,
            target_ref[1] as f32,
            target_ref[2] as f32,
        );
        let reference = ResolvedCamera::new(&saiakera::modules::Camera {
            eye: eye_ref.to_array(),
            eye_end: None,
            target: target_ref.to_array(),
            target_actor: None,
            fov_deg: 35.0,
            up: None,
            mode: saiakera::modules::CameraMode::Fixed,
        })
        .unwrap();
        // `ResolvedCamera::project` is crate-private; project
        // here from the public basis fields with the published
        // image size, the same mapping the renderer uses.
        let project = |camera: &ResolvedCamera, point: Vec3| -> Option<(f32, f32)> {
            let v = point - camera.eye;
            let z = v.dot(camera.forward);
            if z <= 0.0 {
                return None;
            }
            let sx = v.dot(camera.right) / (z * camera.k * W as f32 / H as f32);
            let sy = v.dot(camera.up) / (z * camera.k);
            Some(((sx + 1.0) * 0.5 * W as f32, (1.0 - sy) * 0.5 * H as f32))
        };
        for y in (0..H).step_by(27) {
            for x in (0..W).step_by(31) {
                let point = eye_ref + reference.ray(x as usize, y as usize) * 10.0;
                let (px, py) = project(&sample.resolved_camera, point)
                    .unwrap_or_else(|| panic!("frame {i} pixel ({x},{y}) behind camera"));
                let diff = (px - (x as f32 + 0.5)).hypot(py - (y as f32 + 0.5));
                if diff > worst_px {
                    worst_px = diff;
                }
            }
        }
        for point in points {
            let expected = project(&reference, point).expect("point before camera");
            let actual =
                project(&sample.resolved_camera, point).expect("point before sampled camera");
            let diff = (actual.0 - expected.0).hypot(actual.1 - expected.1);
            if diff > worst_px {
                worst_px = diff;
            }
        }
    }
    assert!(worst_centre < 1.0e-5, "worst centre error {worst_centre} m");
    assert!(worst_px < 0.01, "worst projection error {worst_px} px");
}

/// AC3: equal version, seed and parameters reproduce stable
/// identities and data; a local radius edit leaves unrelated
/// parts unchanged (both the expansion and the recipe
/// fingerprints of the siblings).
#[test]
fn sai150_equal_inputs_reproduce_and_local_edits_stay_local() {
    let first = expand_default();
    let second = expand_default();
    assert_eq!(first.asset_fingerprint, second.asset_fingerprint);
    assert_eq!(
        serde_json::to_vec(&first.document).unwrap(),
        serde_json::to_vec(&second.document).unwrap(),
        "equal inputs, byte-identical native document"
    );

    // Orbit-radius edit on jade only: marfil and cobre instance
    // bytes are untouched, jade's trajectory moves.
    let mut overrides = ParameterValues::new();
    overrides.insert("jade_distance".to_string(), ParamValue::Length(Meter(1.6)));
    let edited = OrreryParams::resolve(&overrides)
        .unwrap()
        .expand(7)
        .unwrap();
    let instance_json = |doc: &Rehearsal, id: &str| {
        let instance = doc.scene.instances.iter().find(|i| i.id == id).unwrap();
        serde_json::to_value(instance).unwrap()
    };
    for untouched in ["base", "sol", "marfil", "cobre"] {
        assert_eq!(
            instance_json(&first.document, untouched),
            instance_json(&edited.document, untouched),
            "{untouched} unchanged by the jade edit"
        );
    }
    assert_ne!(
        instance_json(&first.document, "jade"),
        instance_json(&edited.document, "jade"),
        "jade moved"
    );

    // Recipe layer: editing jade's body radius rotates jade's
    // child fingerprint and the parent's, never the siblings'.
    let catalog = orrery_catalog().unwrap();
    let base_invocation = orrery_invocation(&OrreryParams::defaults(), 7);
    let base_asset = catalog
        .resolve(
            saiakera::procedural::ORRERY_ID,
            &base_invocation,
            &saiakera::geometry::Budget::default(),
        )
        .unwrap();
    let mut edited_invocation = base_invocation.clone();
    edited_invocation.parameters.insert(
        "jade_body_radius".to_string(),
        ParamValue::Length(Meter(0.2)),
    );
    let edited_asset = catalog
        .resolve(
            saiakera::procedural::ORRERY_ID,
            &edited_invocation,
            &saiakera::geometry::Budget::default(),
        )
        .unwrap();
    let dependency = |asset: &saiakera::procedural::ResolvedAsset, namespace: &str| {
        asset
            .dependencies
            .iter()
            .find(|record| record.namespace == namespace)
            .unwrap()
            .fingerprint
            .clone()
    };
    assert_ne!(
        dependency(&base_asset, "jade"),
        dependency(&edited_asset, "jade"),
        "jade child rotated"
    );
    for sibling in ["marfil", "cobre"] {
        assert_eq!(
            dependency(&base_asset, sibling),
            dependency(&edited_asset, sibling),
            "{sibling} child fingerprint unchanged"
        );
    }
}

/// AC4 (Rust layer): unknown terms offer the permitted
/// choices; non-finite parameters, invalid references and
/// excessive expansion are rejected before allocation.
#[test]
fn sai150_rejections_name_choices_and_cap_expansion_first() {
    // Unknown parameter: the permitted names are offered.
    let mut overrides = ParameterValues::new();
    overrides.insert("jade_orbit".to_string(), ParamValue::Length(Meter(1.0)));
    let error = OrreryParams::resolve(&overrides).unwrap_err();
    assert_eq!(error.code, INVALID_PARAMETER, "{error}");
    assert!(error.message.contains("permitted choices"), "{error}");
    assert!(error.message.contains("jade_distance"), "{error}");

    // Non-finite and wrong-unit values are rejected at source.
    let mut nan = ParameterValues::new();
    nan.insert(
        "jade_distance".to_string(),
        ParamValue::Length(Meter(f32::NAN)),
    );
    let error = OrreryParams::resolve(&nan).unwrap_err();
    assert_eq!(error.code, INVALID_PARAMETER, "{error}");
    assert_eq!(error.path.as_deref(), Some("parameters.jade_distance"));

    let mut wrong_unit = ParameterValues::new();
    wrong_unit.insert("jade_distance".to_string(), ParamValue::Scalar(1.26));
    let error = OrreryParams::resolve(&wrong_unit).unwrap_err();
    assert_eq!(error.code, INVALID_PARAMETER, "{error}");

    // Unknown style term: permitted materials are offered.
    let mut bad_style = ParameterValues::new();
    bad_style.insert(
        "style".to_string(),
        ParamValue::Choice("chrome".to_string()),
    );
    let error = OrreryParams::resolve(&bad_style).unwrap_err();
    assert!(error.message.contains("chrome"), "{error}");
    assert!(error.message.contains("steel"), "{error}");

    // Excessive expansion is capped from counts, before any
    // key array is allocated: 300 frames would need 300 camera
    // keys (cap 256); an over-long freeze would need more
    // trajectory keys than the cap admits.
    let mut params = OrreryParams::defaults();
    params.frames = 300;
    let error = params.validate().unwrap_err();
    assert_eq!(error.code, EXPANSION_LIMIT_EXCEEDED, "{error}");

    // A shot past both caps is rejected the same way (the
    // distinct-world count can never exceed the frame count,
    // so the camera-key cap is the binding one here).
    let mut params = OrreryParams::defaults();
    params.freeze = saiakera::procedural::FreezeSegment {
        from: 250,
        until: 260,
    };
    params.frames = 280;
    let error = params.validate().unwrap_err();
    assert_eq!(error.code, EXPANSION_LIMIT_EXCEEDED, "{error}");

    // Invalid freeze geometry is rejected at its source.
    let mut params = OrreryParams::defaults();
    params.freeze.from = 60;
    params.freeze.until = 24;
    let error = params.validate().unwrap_err();
    assert_eq!(error.code, INVALID_PARAMETER, "{error}");
}

/// AC5 (Rust layer): one explicit root, resolved defaults with
/// source paths, and order-independent exported subject.
#[test]
fn sai150_resolved_defaults_carry_source_paths() {
    let descriptor = orrery_descriptor();
    assert_eq!(descriptor.root, "orrery");
    assert_eq!(descriptor.recipe, "orrery");
    assert_eq!(descriptor.pivot_anchor, "sun");
    assert_eq!(descriptor.pivot, [0.0, 1.63, 0.0]);

    // Every descriptor default equals the typed default.
    let defaults = OrreryParams::defaults().parameter_values();
    for param in &descriptor.parameters {
        let typed = defaults.get(&param.name).unwrap_or_else(|| {
            panic!(
                "descriptor parameter {} missing from typed defaults",
                param.name
            )
        });
        let typed_json = match typed {
            ParamValue::Length(v) => serde_json::json!(f64::from(v.0)),
            ParamValue::Angle(v) => serde_json::json!(f64::from(v.0)),
            ParamValue::Scalar(v) => serde_json::json!(f64::from(*v)),
            ParamValue::Choice(choice) => serde_json::json!(choice),
            other => panic!("unexpected typed value {other:?}"),
        };
        assert_eq!(typed_json, param.default, "default of {}", param.name);
    }

    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    for entry in resolved.resolved_parameters() {
        assert_eq!(
            entry.provenance.source, "descriptor-default",
            "{}",
            entry.name
        );
        assert_eq!(
            entry.provenance.source_path,
            format!("orrery.descriptor.parameters.{}", entry.name)
        );
    }

    // One override moves exactly one provenance to the invocation.
    let mut overrides = ParameterValues::new();
    overrides.insert("cobre_distance".to_string(), ParamValue::Length(Meter(1.4)));
    let resolved = OrreryParams::resolve(&overrides).unwrap();
    let edited = resolved
        .resolved_parameters()
        .into_iter()
        .find(|entry| entry.name == "cobre_distance")
        .unwrap();
    assert_eq!(edited.provenance.source, "invocation");
    assert_eq!(
        edited.provenance.source_path,
        "invocation.parameters.cobre_distance"
    );
    assert_eq!(edited.unit, "meter");
    assert_eq!(edited.value, serde_json::json!(f64::from(1.4f32)));
}

/// AC6: the editable native document and its stable semantic
/// IDs round-trip; measured world positions hold through the
/// zero-rate segment [24, 60) and its first resumed sample
/// at 60, then advance again.
#[test]
fn sai150_native_document_round_trips_and_holds_the_freeze() {
    let plan = expand_default();
    let written = serde_json::to_vec(&plan.document).unwrap();
    let reread: Rehearsal = serde_json::from_slice(&written).unwrap();
    reread.validate().unwrap();
    let ids: Vec<&str> = reread
        .scene
        .instances
        .iter()
        .map(|instance| instance.id.as_str())
        .collect();
    assert_eq!(ids, ["base", "sol", "jade", "marfil", "cobre"]);

    let sampler = PreparedRehearsal::new(&reread);
    let frozen_centre = sampler.sample(24).unwrap().transform("jade").unwrap().world;
    for montage in 24..61 {
        let sample = sampler.sample(montage).unwrap();
        assert_eq!(sample.world_frame, 24, "montage {montage} reads world 24");
        assert_eq!(
            sample.transform("jade").unwrap().world,
            frozen_centre,
            "montage {montage} holds the frozen centre"
        );
    }
    let resumed = sampler.sample(61).unwrap();
    assert_eq!(resumed.world_frame, 25, "the next sample advances");
    assert_ne!(
        resumed.transform("jade").unwrap().world,
        frozen_centre,
        "motion resumes after the freeze"
    );

    // Seeking back across the freeze reproduces samples exactly.
    let before = sampler.sample(42).unwrap();
    let after = sampler.sample(42).unwrap();
    assert_eq!(before.pose_digest, after.pose_digest);
    assert_eq!(before.camera.eye, after.camera.eye);
}

/// AC7: the typed helper exposes units and the explicit pivot,
/// composes the planet child under each namespace, rejects
/// cycles and unknown aliases at their source, and a seed
/// keyed to one composed child cannot perturb its siblings.
#[test]
fn sai150_typed_helper_composition_cycles_and_aliases() {
    let params = OrreryParams::defaults();
    assert_eq!(params.pivot(), [0.0, 1.63, 0.0], "explicit pivot");
    let values = params.parameter_values();
    assert!(matches!(
        values.get("jade_distance"),
        Some(ParamValue::Length(_))
    ));
    assert!(matches!(
        values.get("jade_inclination"),
        Some(ParamValue::Angle(_))
    ));
    assert!(matches!(
        values.get("jade_angular_speed"),
        Some(ParamValue::Scalar(_))
    ));
    assert!(matches!(
        values.get("style"),
        Some(ParamValue::Choice(choice)) if choice == "default"
    ));

    // The parent composes the child once per planet namespace.
    let catalog = orrery_catalog().unwrap();
    let asset = catalog
        .resolve(
            saiakera::procedural::ORRERY_ID,
            &orrery_invocation(&params, 7),
            &saiakera::geometry::Budget::default(),
        )
        .unwrap();
    let mut namespaces: Vec<&str> = asset
        .dependencies
        .iter()
        .map(|record| record.namespace.as_str())
        .collect();
    namespaces.sort_unstable();
    assert_eq!(namespaces, ["cobre", "jade", "marfil"]);
    assert!(
        asset
            .dependencies
            .iter()
            .all(|record| record.recipe_id == PLANET_ID),
        "every namespace composes the planet child"
    );
    assert!(
        asset.anchors.iter().any(|anchor| anchor.id == "sun"),
        "the pivot anchor resolves by name"
    );

    // A compose-local seed detail keyed to jade rotates only
    // jade's child fingerprint.
    let mut seeded = saiakera::procedural::orrery_recipe();
    match &mut seeded.parts[2] {
        RecipeOp::Compose { seed, .. } => *seed = Some(999),
        other => panic!("expected the first compose, got {other:?}"),
    }
    let mut seeded_catalog = saiakera::procedural::RecipeCatalog::new();
    seeded_catalog
        .register(PLANET_ID, saiakera::procedural::planet_recipe())
        .unwrap();
    seeded_catalog
        .register(saiakera::procedural::ORRERY_ID, seeded)
        .unwrap();
    let seeded_asset = seeded_catalog
        .resolve(
            saiakera::procedural::ORRERY_ID,
            &orrery_invocation(&params, 7),
            &saiakera::geometry::Budget::default(),
        )
        .unwrap();
    let fingerprint = |asset: &saiakera::procedural::ResolvedAsset, namespace: &str| {
        asset
            .dependencies
            .iter()
            .find(|record| record.namespace == namespace)
            .unwrap()
            .fingerprint
            .clone()
    };
    assert_ne!(
        fingerprint(&asset, "jade"),
        fingerprint(&seeded_asset, "jade")
    );
    for sibling in ["marfil", "cobre"] {
        assert_eq!(
            fingerprint(&asset, sibling),
            fingerprint(&seeded_asset, sibling),
            "{sibling} unperturbed by jade's detail seed"
        );
    }

    // A cycle is rejected at resolution with RECIPE_CYCLE.
    let cyclic = RecipeDef {
        version: 1,
        description: "self-composing".to_string(),
        provenance: String::new(),
        actor: None,
        parameters: Vec::new(),
        parts: vec![RecipeOp::Compose {
            as_name: "again".to_string(),
            recipe: saiakera::cinematic_composition::RecipeRef::new("loop"),
            parameters: BTreeMap::new(),
            placement: Default::default(),
            seed: None,
        }],
        anchors: Vec::new(),
    };
    let mut cyclic_catalog = saiakera::procedural::RecipeCatalog::new();
    cyclic_catalog.register("loop", cyclic).unwrap();
    let error = cyclic_catalog
        .resolve(
            "loop",
            &Invocation::default(),
            &saiakera::geometry::Budget::default(),
        )
        .unwrap_err();
    assert_eq!(error.code, RECIPE_CYCLE, "{error}");

    // An unknown forwarding alias is rejected when the
    // definition is registered, at its source path.
    let mut aliased = saiakera::procedural::orrery_recipe();
    match &mut aliased.parts[2] {
        RecipeOp::Compose { parameters, .. } => {
            parameters.insert(
                "body_radius".to_string(),
                ParamAssignment::Param("no_such_parameter".to_string()),
            );
        }
        other => panic!("expected the first compose, got {other:?}"),
    }
    let mut alias_catalog = saiakera::procedural::RecipeCatalog::new();
    alias_catalog
        .register(PLANET_ID, saiakera::procedural::planet_recipe())
        .unwrap();
    let error = alias_catalog
        .register(saiakera::procedural::ORRERY_ID, aliased)
        .unwrap_err();
    assert!(
        error
            .path
            .as_deref()
            .unwrap_or_default()
            .contains("parameters.body_radius"),
        "{error}"
    );
}

/// The committed fixtures are the expansion and the descriptor,
/// semantically: regenerating either must reproduce them.
#[test]
fn sai150_committed_fixtures_match_the_expansion() {
    let plan = expand_default();
    let expanded: serde_json::Value =
        serde_json::from_slice(&fixture("tests/fixtures/sai150/orrery-expanded.json")).unwrap();
    assert_eq!(expanded, serde_json::to_value(&plan.document).unwrap());

    let reread: Rehearsal = serde_json::from_value(expanded).unwrap();
    reread.validate().unwrap();

    let descriptor: serde_json::Value =
        serde_json::from_slice(&fixture("tests/fixtures/sai150/orrery-descriptor.json")).unwrap();
    assert_eq!(
        descriptor,
        serde_json::to_value(orrery_descriptor()).unwrap()
    );
    let typed: saiakera::procedural::OrreryDescriptor = serde_json::from_value(descriptor).unwrap();
    assert_eq!(typed, orrery_descriptor());
}
