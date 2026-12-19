//! SAI-108 public surface: a declared subject resolves to its
//! semantic actor (SAI-070) and measures the union of the
//! actor's parts (SAI-091 mask-collapse semantics), while
//! single-instance legacy subjects keep their exact v1
//! measurements. The procedural humanoid (SAI-073) is the
//! multi-instance fixture: its generated subject names the
//! pelvis instance, so the old pelvis-only reading and the
//! actor-union reading are measured on the same scene.

use saiakera::geometry::Budget;
use saiakera::modules::transforms::{measure_actor, measure_group};
use saiakera::modules::{
    Assembly, Camera, CameraMode, Form, Instance, Measurement, ResolvedCamera, Road,
    UNKNOWN_INSTANCE, draw, draw_instance, resolve, resolve_subject, resolve_target,
};
use saiakera::operation::OperationContext;
use saiakera::planner::{Diagnostic, Provenance};
use saiakera::procedural::humanoid::{HumanoidSpec, generate};
use saiakera::scene::Meter;

fn pct(m: &Measurement) -> f64 {
    if m.isolated_px == 0 {
        0.0
    } else {
        100.0 * m.visible_px as f64 / m.isolated_px as f64
    }
}

fn assert_same_measure(a: &Measurement, b: &Measurement) {
    assert_eq!(a.diagnostic, b.diagnostic);
    assert_eq!(a.isolated_px, b.isolated_px);
    assert_eq!(a.visible_px, b.visible_px);
    assert_eq!(a.occluded_px, b.occluded_px);
    assert_eq!(a.clipped, b.clipped);
    assert_eq!(a.occluded_by, b.occluded_by);
    assert_eq!(a.depth_cm, b.depth_cm);
    assert_eq!(a.passed, b.passed);
}

/// AC1 legacy identity: the published example scene subjects
/// are single-part actors, so the actor reading must reproduce
/// the v1 pixel counts exactly. Counts below are the values
/// the pre-SAI-108 renderer produced for these fixtures.
#[test]
fn legacy_single_instance_subjects_are_byte_identical() {
    let scene: Assembly = serde_json::from_str(include_str!("../examples/modulos.json")).unwrap();
    scene.validate().unwrap();
    let resolved = resolve(&scene);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();

    let resolution = resolve_subject(&resolved, &scene.subject).unwrap();
    assert_eq!(resolution.declared, "L1");
    assert_eq!(resolution.actor, "L1");
    assert!(!resolution.actor_level, "one part: legacy reading");
    assert_eq!(resolution.parts, ["L1"]);

    let (image, measure) = draw(&resolved, &camera, &scene.road, &scene.subject);
    assert_eq!(measure.subject, "L1");
    assert_eq!(measure.isolated_px, 17);
    assert_eq!(measure.visible_px, 17);
    assert_eq!(measure.occluded_px, 0);
    assert!(!measure.clipped);
    assert_eq!(measure.diagnostic, Diagnostic::Clear);
    assert!(measure.passed);
    assert_eq!(measure.occluded_by, None);
    assert_eq!(measure.depth_cm, None);
    // The explicit per-instance path agrees on a singleton.
    let (instance_image, instance_measure) = draw_instance(&resolved, &camera, &scene.road, "L1");
    assert_eq!(image, instance_image);
    assert_same_measure(&measure, &instance_measure);

    // The covered-subject fixture: same counts, same blocker.
    let mut covered = scene.clone();
    covered.camera = Camera {
        eye: [-20.0, -0.2, 0.0],
        eye_end: None,
        target: [0.0, 0.0, 0.0],
        target_actor: None,
        fov_deg: 30.0,
        up: None,
        mode: CameraMode::Fixed,
    };
    covered.subject = "M2".into();
    covered.validate().unwrap();
    let covered_camera = ResolvedCamera::new(&covered.camera).unwrap();
    let (_, measure) = draw(
        &resolve(&covered),
        &covered_camera,
        &covered.road,
        &covered.subject,
    );
    assert_eq!(measure.isolated_px, 2226);
    assert_eq!(measure.visible_px, 0);
    assert_eq!(measure.occluded_px, 2226);
    assert_eq!(measure.diagnostic, Diagnostic::Covered);
    assert!(!measure.passed);
    assert_eq!(measure.occluded_by.as_deref(), Some("M1"));
    assert_eq!(measure.depth_cm, Some(1100));
}

/// Synthetic two-part actor: the pelvis lies behind the torso
/// from the camera, so its own actor's torso covers it whole.
fn hero_scene(subject: &str, with_pillar: bool) -> Assembly {
    let sphere = |id: &str, radius: f32, position: [f32; 3], part: &str| Instance {
        id: id.into(),
        form: Form::Sphere,
        size: None,
        radius: Some(radius),
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: Some("hero".into()),
        part: Some(part.into()),
        representation: None,
    };
    let mut instances = vec![
        sphere("hero-torso", 1.0, [0.0, 0.3, 0.0], "torso"),
        sphere("hero-pelvis", 0.6, [0.0, 0.3, -0.9], "pelvis"),
    ];
    if with_pillar {
        instances.push(Instance {
            id: "pillar".into(),
            form: Form::Box,
            size: Some([0.5, 3.0, 0.5]),
            radius: None,
            position: [0.0, 0.3, 2.0],
            parent: None,
            trajectory: None,
            transform: None,
            actor: None,
            part: None,
            representation: None,
        });
    }
    Assembly {
        version: 1,
        name: "synth-hero".into(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-1.5, 1.5],
        },
        camera: Camera {
            eye: [0.0, 0.0, 6.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: Some([0.0, 1.0, 0.0]),
            mode: CameraMode::Fixed,
        },
        subject: subject.into(),
        instances,
        rig: None,
        clip: None,
        motion_track: None,
    }
}

/// AC1 union: both declaration forms (actor identity and a
/// legacy part instance id) validate and measure the same
/// actor union; the old pelvis-only reading measured 0% with
/// the character's own torso as the covering instance.
#[test]
fn actor_subject_validates_and_measures_the_union() {
    for declared in ["hero", "hero-pelvis"] {
        let scene = hero_scene(declared, false);
        scene.validate().unwrap();
        let resolved = resolve(&scene);
        let resolution = resolve_subject(&resolved, declared).unwrap();
        assert_eq!(resolution.actor, "hero", "{declared}");
        assert!(resolution.actor_level, "{declared}");
        assert_eq!(
            resolution.parts,
            ["hero-torso", "hero-pelvis"],
            "{declared}"
        );

        let camera = ResolvedCamera::new(&scene.camera).unwrap();
        let (_, measure) = draw(&resolved, &camera, &scene.road, declared);
        // Independent union oracle (SAI-070/077 measure path).
        let oracle = measure_actor(&resolved, &camera, "hero");
        assert_eq!(measure.isolated_px, oracle.isolated_px, "{declared}");
        assert_eq!(measure.visible_px, oracle.visible_px, "{declared}");
        assert_eq!(measure.occluded_px, oracle.occluded_px, "{declared}");
        assert_eq!(measure.isolated_px, 19_890, "{declared}");
        assert_eq!(pct(&measure), 100.0, "{declared}");
        assert_eq!(measure.diagnostic, Diagnostic::Clear, "{declared}");
        assert!(measure.passed, "{declared}");
        assert_eq!(measure.occluded_by, None, "{declared}");
    }

    // Old logic on the same scene, via the compatibility path:
    // pelvis alone is wholly covered by its own torso.
    let scene = hero_scene("hero-pelvis", false);
    let resolved = resolve(&scene);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();
    let (_, old) = draw_instance(&resolved, &camera, &scene.road, "hero-pelvis");
    assert_eq!(old.isolated_px, 5_302);
    assert_eq!(old.visible_px, 0);
    assert_eq!(pct(&old), 0.0);
    assert_eq!(old.diagnostic, Diagnostic::Covered);
    assert!(!old.passed);
    assert_eq!(old.occluded_by.as_deref(), Some("hero-torso"));
    assert_eq!(old.depth_cm, Some(501));
}

/// AC1 with an external occluder: sibling parts are never the
/// covering instance; the attributed occluder is the external
/// instance, agreeing with the group-measure breakdown.
#[test]
fn external_occluder_is_attributed_never_a_sibling_part() {
    let scene = hero_scene("hero", true);
    scene.validate().unwrap();
    let resolved = resolve(&scene);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();
    let (_, measure) = draw(&resolved, &camera, &scene.road, "hero");
    let group = measure_group(&resolved, &camera, &["hero".to_string()]);
    assert_eq!(measure.isolated_px, group.isolated_px);
    assert_eq!(measure.visible_px, group.visible_px);
    assert_eq!(measure.clipped, group.clipped);
    assert!(measure.occluded_px > 0, "{measure:?}");
    assert_eq!(measure.occluded_by.as_deref(), Some("pillar"));
    // Dominant occluder of the independent breakdown: most px,
    // then shallowest depth — the same rule the draw applies.
    let dominant = group
        .occluders
        .iter()
        .max_by(|a, b| a.px.cmp(&b.px).then(b.depth_cm.cmp(&a.depth_cm)));
    assert_eq!(
        measure.occluded_by.as_deref(),
        dominant.map(|o| o.by.as_str())
    );
    assert_eq!(measure.depth_cm, dominant.map(|o| o.depth_cm));
    assert!(!measure.passed, "union is partly covered: {measure:?}");
}

/// AC3 fixture: the generated procedural humanoid as it exists
/// (SAI-073; subject = `<actor>-pelvis`, 21 parts under one
/// actor). From its own frontal camera the torso covers part
/// of the pelvis: pelvis-only reads 78.17% `Partial` (fails a
/// 90% reveal reading), the actor union reads the whole
/// character at 100% `Clear`.
#[test]
fn procedural_humanoid_old_pelvis_only_vs_new_actor_union() {
    let spec = HumanoidSpec::new("hero", Meter(1.75));
    let character = generate(&spec, &Budget::default(), &OperationContext::unlimited()).unwrap();
    let scene = &character.assembly;
    assert_eq!(scene.subject, "hero-pelvis");
    scene.validate().unwrap();
    let resolved = resolve(scene);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();

    let resolution = resolve_subject(&resolved, &scene.subject).unwrap();
    assert_eq!(resolution.actor, "hero");
    assert!(resolution.actor_level);
    assert_eq!(resolution.parts.len(), 21);
    // Naming the actor directly resolves to the same parts.
    let by_actor = resolve_subject(&resolved, "hero").unwrap();
    assert_eq!(by_actor.parts, resolution.parts);
    assert_eq!(by_actor.actor, "hero");

    // Old logic: the pelvis instance alone.
    let (_, old) = draw_instance(&resolved, &camera, &scene.road, &scene.subject);
    assert_eq!(old.isolated_px, 568);
    assert_eq!(old.visible_px, 444);
    assert_eq!(old.occluded_px, 124);
    assert_eq!(old.diagnostic, Diagnostic::Partial);
    assert!(!old.passed);
    assert_eq!(old.occluded_by.as_deref(), Some("hero-torso"));
    assert_eq!(old.depth_cm, Some(392));
    let old_pct = pct(&old);
    assert!((old_pct - 78.169).abs() < 0.01, "old pelvis pct {old_pct}");
    assert!(old_pct < 90.0, "old reading fails a 90% reveal: {old_pct}");

    // New logic: the declared subject as generated (pelvis id)
    // measures the actor union, matching both union oracles.
    let (_, new) = draw(&resolved, &camera, &scene.road, &scene.subject);
    assert_eq!(new.isolated_px, 7_410);
    assert_eq!(new.visible_px, 7_410);
    assert_eq!(new.occluded_px, 0);
    assert_eq!(new.diagnostic, Diagnostic::Clear);
    assert!(new.passed);
    assert_eq!(new.occluded_by, None);
    assert_eq!(pct(&new), 100.0);
    let actor_oracle = measure_actor(&resolved, &camera, "hero");
    assert_eq!(actor_oracle.parts, 21);
    assert_eq!(new.isolated_px, actor_oracle.isolated_px);
    assert_eq!(new.visible_px, actor_oracle.visible_px);
    let group_oracle = measure_group(&resolved, &camera, &["hero".to_string()]);
    assert_eq!(new.isolated_px, group_oracle.isolated_px);
    assert_eq!(new.visible_px, group_oracle.visible_px);
    assert!(group_oracle.occluders.is_empty());

    // Declaring the actor identity measures identically.
    let (_, by_name) = draw(&resolved, &camera, &scene.road, "hero");
    assert_same_measure(&new, &by_name);
    assert_eq!(by_name.subject, "hero");
}

/// AC2 honesty: an unknown subject is rejected at validation
/// (never silently judged later), an unvalidated draw of it
/// observes nothing, and a measurement stays `Measured`
/// evidence — the chain never jumps to `Evaluated`/`Approved`.
#[test]
fn unknown_subject_rejected_and_measurement_stays_measured() {
    let mut scene = hero_scene("ghost", false);
    let err = scene.validate().unwrap_err();
    assert_eq!(err.code, UNKNOWN_INSTANCE);
    assert_eq!(err.path.as_deref(), Some("subject"));

    let resolved = resolve(&scene);
    assert_eq!(resolve_subject(&resolved, "ghost"), None);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();
    let (_, measure) = draw(&resolved, &camera, &scene.road, "ghost");
    assert_eq!(measure.diagnostic, Diagnostic::NoSubject);
    assert_eq!(measure.isolated_px, 0);
    assert!(!measure.passed);

    scene.subject = "hero".into();
    let resolved = resolve(&scene);
    let (_, measure) = draw(&resolved, &camera, &scene.road, "hero");
    assert_eq!(measure.provenance(), Provenance::Measured);
    assert_eq!(measure.provenance().name(), "measured");
    assert_ne!(measure.provenance(), Provenance::Evaluated);
    assert_ne!(measure.provenance(), Provenance::Approved);
}

/// AC2 anchor agreement: `target_actor` accepts an actor
/// identity (anchoring at its first part) while an instance id
/// keeps anchoring at that exact instance.
#[test]
fn target_actor_anchors_by_instance_or_by_actor() {
    let mut scene = hero_scene("hero-pelvis", false);
    let resolved = resolve(&scene);

    scene.camera.target_actor = Some("hero".into());
    scene.validate().unwrap();
    let anchor = resolve_target(&scene.camera, &resolved).unwrap();
    let first_part = resolved
        .iter()
        .find(|r| r.id == "hero-torso")
        .expect("torso resolved");
    assert_eq!(anchor, first_part.world);

    scene.camera.target_actor = Some("hero-pelvis".into());
    scene.validate().unwrap();
    let anchor = resolve_target(&scene.camera, &resolved).unwrap();
    let pelvis = resolved
        .iter()
        .find(|r| r.id == "hero-pelvis")
        .expect("pelvis resolved");
    assert_eq!(anchor, pelvis.world);

    scene.camera.target_actor = Some("ghost".into());
    let err = scene.validate().unwrap_err();
    assert_eq!(err.code, UNKNOWN_INSTANCE);
    assert_eq!(err.path.as_deref(), Some("camera.target_actor"));
}
