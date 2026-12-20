//! SAI-108 public surface: a declared subject resolves to its
//! semantic actor (SAI-070) and measures the union of the
//! actor's parts (SAI-091 mask-collapse semantics), while
//! single-instance legacy subjects keep their exact v1
//! measurements. The procedural humanoid (SAI-073) is the
//! multi-instance fixture: its generated subject names the
//! pelvis instance, so the old pelvis-only reading and the
//! actor-union reading are measured on the same scene.
//!
//! SAI-120 carries the same resolution through rehearsal:
//! camera validation, the documented anchor, cut center-ray
//! membership, measurement and key samples all read the one
//! resolved subject (the walker fixture, fourteen parts and
//! no instance called `walker`), exercised pre-codec.

use saiakera::geometry::Budget;
use saiakera::modules::rehearsal::{Rehearsal, cut_sample, subject_screen_position};
use saiakera::modules::transforms::{measure_actor, measure_group};
use saiakera::modules::{
    Assembly, Camera, CameraMode, Form, Instance, Measurement, ResolvedCamera, Road,
    UNKNOWN_INSTANCE, camera_at, draw, draw_instance, draw_with, resolve, resolve_at,
    resolve_subject, resolve_target, subject_anchor,
};
use saiakera::operation::OperationContext;
use saiakera::planner::{
    CUT_DISPLACEMENT_THRESHOLD_PX, CutSample, CutVerdict, Diagnostic, Provenance, assess_cut,
};
use saiakera::procedural::humanoid::{HumanoidSpec, generate};
use saiakera::render::Appearance;
use saiakera::scene::{H, Meter, W};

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

// ---------------------------------------------------------------------------
// SAI-120: actor identity through rehearsal tracking, cuts and samples.
// All measures below are pre-codec: no frame is encoded per case.

fn walk_rehearsal() -> Rehearsal {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sai107/walk-rehearsal.json"
    ))
    .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// One pre-codec cut sample of the document at an output frame,
/// through the production helpers rehearsal encoding uses:
/// locate -> resolve_at -> camera_at -> draw_with -> cut_sample.
fn precodec_sample(doc: &Rehearsal, frame: u32) -> (CutSample, Measurement, Option<[f32; 2]>) {
    let p = doc.film.locate(frame).unwrap();
    let len = p.shot.end - p.shot.start;
    let u = if len <= 1 {
        0.0
    } else {
        p.local_frame as f32 / (len - 1) as f32
    };
    let resolved = resolve_at(&doc.scene, p.world_frame);
    let declared = &doc
        .cameras
        .iter()
        .find(|c| c.id == p.shot.id)
        .expect("one camera per shot")
        .camera;
    let camera = camera_at(declared, &resolved, u).unwrap();
    let (_, measure, _) = draw_with(
        &resolved,
        &camera,
        &doc.scene.road,
        &doc.scene.subject,
        &Appearance::no_effects(),
        false,
    );
    let screen = subject_screen_position(&resolved, &camera, &doc.scene.subject);
    let sample = cut_sample(frame, &p, &resolved, &camera, &doc.scene.subject, &measure);
    (sample, measure, screen)
}

fn assert_center_sample(
    sample: &CutSample,
    measure: &Measurement,
    screen: &Option<[f32; 2]>,
    context: &str,
) {
    let projected = sample
        .projected
        .unwrap_or_else(|| panic!("{context}: center exists"));
    assert!(
        (0.0..W as f32).contains(&projected.x_px) && (0.0..H as f32).contains(&projected.y_px),
        "{context}: center inside frame: {projected:?}"
    );
    assert!(
        sample.center_visible,
        "{context}: center ray hits the actor"
    );
    assert_eq!(
        *screen,
        Some([projected.x_px, projected.y_px]),
        "{context}: key sample reads the same resolved center"
    );
    assert!(measure.isolated_px > 0, "{context}: union measured");
    assert_eq!(
        measure.visible_px, measure.isolated_px,
        "{context}: whole union visible"
    );
    assert_eq!(measure.occluded_px, 0, "{context}: nothing occluded");
    assert_eq!(
        measure.occluded_by, None,
        "{context}: no sibling part counts as an external occluder"
    );
    assert_eq!(sample.isolated_px, measure.isolated_px, "{context}");
    assert_eq!(sample.visible_px, measure.visible_px, "{context}");
    assert_eq!(sample.provenance(), Provenance::Measured, "{context}");
}

/// SAI-120 AC1 camera validation: tracking (and orbital) shot
/// cameras accept the walker actor identity with no instance
/// of that id, anchor at its first part, keep instance-id
/// targets anchoring at the instance, and still reject an
/// unknown actor at its documented path.
#[test]
fn walker_rehearsal_tracking_and_orbital_accept_the_actor() {
    let doc = walk_rehearsal();
    doc.validate().unwrap();
    assert!(
        doc.scene.instances.iter().all(|i| i.id != "walker"),
        "fixture premise: fourteen parts, no instance called walker"
    );
    let resolved = resolve_at(&doc.scene, 0);
    let resolution = resolve_subject(&resolved, "walker").unwrap();
    assert_eq!(resolution.actor, "walker");
    assert!(resolution.actor_level);
    assert_eq!(resolution.parts.len(), 14);
    assert_eq!(resolution.parts[0], "i-pelvis");
    let pelvis_world = resolved.iter().find(|r| r.id == "i-pelvis").unwrap().world;
    assert_eq!(subject_anchor(&resolved, "walker"), Some(pelvis_world));

    // Tracking on the actor identity validates and anchors there.
    let mut tracking = doc.clone();
    tracking.cameras[0].camera.mode = CameraMode::Tracking;
    tracking.cameras[0].camera.eye_end = Some(tracking.cameras[0].camera.eye);
    tracking.cameras[0].camera.target_actor = Some("walker".into());
    tracking.validate().unwrap();
    assert_eq!(
        resolve_target(&tracking.cameras[0].camera, &resolved).unwrap(),
        pelvis_world,
        "actor target anchors at the first resolved part"
    );
    camera_at(&tracking.cameras[0].camera, &resolved, 0.5).unwrap();

    // Orbital on the actor identity validates; the orbit turns
    // around the same documented anchor (SAI-076 via camera_at).
    let mut orbital = doc.clone();
    orbital.cameras[0].camera.mode = CameraMode::Orbital;
    orbital.cameras[0].camera.eye_end = Some([2.4, 1.5, -3.4]);
    orbital.cameras[0].camera.target_actor = Some("walker".into());
    orbital.validate().unwrap();
    let at_start = camera_at(&orbital.cameras[0].camera, &resolved, 0.0).unwrap();
    let at_end = camera_at(&orbital.cameras[0].camera, &resolved, 1.0).unwrap();
    let r_start = (at_start.eye - pelvis_world).length();
    let r_end = (at_end.eye - pelvis_world).length();
    assert!(
        (r_start - r_end).abs() < 1e-4,
        "orbital endpoints keep one radius around the anchor: {r_start} vs {r_end}"
    );

    // An instance-id target keeps anchoring at that instance.
    let mut by_instance = doc.clone();
    by_instance.cameras[0].camera.mode = CameraMode::Tracking;
    by_instance.cameras[0].camera.eye_end = Some(by_instance.cameras[0].camera.eye);
    by_instance.cameras[0].camera.target_actor = Some("i-pelvis".into());
    by_instance.validate().unwrap();

    // An unknown actor is rejected at validation, at its path.
    let mut ghost = doc.clone();
    ghost.cameras[0].camera.mode = CameraMode::Tracking;
    ghost.cameras[0].camera.eye_end = Some(ghost.cameras[0].camera.eye);
    ghost.cameras[0].camera.target_actor = Some("ghost".into());
    let err = ghost.validate().unwrap_err();
    assert_eq!(err.code, UNKNOWN_INSTANCE);
    assert_eq!(err.path.as_deref(), Some("camaras[0].camera.target_actor"));
}

/// SAI-120 AC2 samples: every requested center of the walker
/// fixture exists pre-codec when visible, reads the resolved
/// union whole, and agrees between cut sample and key sample.
#[test]
fn walker_five_requested_centers_exist_precodec() {
    let doc = walk_rehearsal();
    doc.validate().unwrap();
    assert_eq!(doc.samples, [0, 18, 36, 54, 71]);
    for frame in doc.samples.clone() {
        let (sample, measure, screen) = precodec_sample(&doc, frame);
        assert_center_sample(&sample, &measure, &screen, &format!("F{frame}"));
        assert_eq!(measure.diagnostic, Diagnostic::Clear, "F{frame}");
        assert!(measure.passed, "F{frame}: {measure:?}");
        assert_eq!(measure.subject, "walker", "F{frame}");
    }
}

/// SAI-120 AC2 cut: the walker across two cameras keeps a
/// center on both sides of the cut; its in-place gait leaves
/// the pelvis anchor still, so direction stays honestly
/// indeterminate (`below_threshold`) and never certified —
/// measured samples, evaluated verdict, no approval jump.
#[test]
fn walker_two_camera_cut_centers_exist_and_stay_indeterminate() {
    let mut value: serde_json::Value = serde_json::from_slice(
        std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/sai107/walk-rehearsal.json"
        ))
        .unwrap()
        .as_slice(),
    )
    .unwrap();
    value["pelicula"]["shots"] = serde_json::json!([
        {"id": "S01", "start": 0, "end": 36, "world_origin": 0, "camera_end_cm": 0},
        {"id": "S02", "start": 36, "end": 72, "world_origin": 36, "camera_end_cm": 0}
    ]);
    value["camaras"] = serde_json::json!([
        {"id": "S01", "camera": {"eye": [2.4, 1.5, 3.4], "target": [0, 0.85, 0], "fov_deg": 36}},
        {"id": "S02", "camera": {"eye": [2.4, 1.5, -3.4], "target": [0, 0.85, 0], "fov_deg": 36}}
    ]);
    let doc: Rehearsal = serde_json::from_value(value).unwrap();
    doc.validate().unwrap();

    let (s34, m34, scr34) = precodec_sample(&doc, 34);
    let (s35, m35, scr35) = precodec_sample(&doc, 35);
    let (s36, m36, scr36) = precodec_sample(&doc, 36);
    let (s37, m37, scr37) = precodec_sample(&doc, 37);
    assert_center_sample(&s34, &m34, &scr34, "S01 F34");
    assert_center_sample(&s35, &m35, &scr35, "S01 F35");
    assert_center_sample(&s36, &m36, &scr36, "S02 F36");
    assert_center_sample(&s37, &m37, &scr37, "S02 F37");

    let cut = assess_cut(
        Some(s34),
        Some(s35),
        Some(s36),
        Some(s37),
        CUT_DISPLACEMENT_THRESHOLD_PX,
        true,
    );
    assert_eq!(cut.from_shot, "S01");
    assert_eq!(cut.to_shot, "S02");
    assert_eq!(cut.verdict, CutVerdict::Indeterminate);
    assert_eq!(cut.reason, Some("below_threshold"));
    assert!(
        !cut.certified,
        "indeterminate never certifies a required cut"
    );
    assert_eq!(cut.provenance(), Provenance::Evaluated);
    assert!(
        cut.displacement_before
            .is_some_and(|d| d.magnitude_px < CUT_DISPLACEMENT_THRESHOLD_PX)
            && cut
                .displacement_after
                .is_some_and(|d| d.magnitude_px < CUT_DISPLACEMENT_THRESHOLD_PX),
        "in-place pelvis anchor does not travel: {cut:?}"
    );
}

/// SAI-120 AC2 external blocker: a foreign pillar over the
/// walker center makes the center ray external (and the union
/// measure attributes the pillar), while the cut still reports
/// an explicit indeterminate reason instead of a direction.
#[test]
fn external_blocker_covers_the_walker_center() {
    let mut blocked = walk_rehearsal();
    blocked.scene.instances.push(Instance {
        id: "pillar".into(),
        form: Form::Box,
        size: Some([0.7, 0.7, 0.7]),
        radius: None,
        position: [1.2, 1.3, 1.7],
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    });
    blocked.validate().unwrap();
    let (sample, measure, screen) = precodec_sample(&blocked, 0);
    assert!(sample.projected.is_some(), "anchor still projects");
    assert!(screen.is_some(), "key sample still locates the anchor");
    assert!(!sample.center_visible, "external pillar covers the center");
    assert_eq!(measure.occluded_by.as_deref(), Some("pillar"));
    assert!(measure.occluded_px > 0, "{measure:?}");
    assert!(measure.visible_px < measure.isolated_px, "{measure:?}");
    assert!(
        measure.visible_px > 0,
        "the rest of the actor stays visible"
    );

    let (good, _, _) = precodec_sample(&walk_rehearsal(), 1);
    let cut = assess_cut(
        Some(sample.clone()),
        Some(sample),
        Some(good.clone()),
        Some(good),
        CUT_DISPLACEMENT_THRESHOLD_PX,
        true,
    );
    assert_eq!(cut.verdict, CutVerdict::Indeterminate);
    assert_eq!(cut.reason, Some("center_occluded"));
    assert!(!cut.certified);
}

/// SAI-120 AC2 sibling rule, sharp form: the anchor part lies
/// behind its own torso, so the center ray's first hit is the
/// sibling torso — still the actor, never an external
/// occlusion — while explicit per-instance inspection of the
/// pelvis alone keeps reporting the torso as its cover.
#[test]
fn sibling_first_hit_is_the_actor_not_an_external_occluder() {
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
    let scene = Assembly {
        version: 1,
        name: "sibling-first".into(),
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
        subject: "hero".into(),
        // Pelvis first: it is the documented anchor, behind the torso.
        instances: vec![
            sphere("hero-pelvis", 0.6, [0.0, 0.3, -0.9], "pelvis"),
            sphere("hero-torso", 1.0, [0.0, 0.3, 0.0], "torso"),
        ],
        rig: None,
        clip: None,
        motion_track: None,
    };
    let doc: Rehearsal = serde_json::from_value(serde_json::json!({
        "version": 1,
        "name": "sibling-first",
        "escena": scene,
        "pelicula": {
            "version": 1, "film": "sibling-first", "fps": 24, "subject": "probe",
            "continuity": {"preserve_direction": true, "min_displacement_px": 0.5},
            "shots": [{"id": "S01", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0}]
        },
        "camaras": [
            {"id": "S01", "camera": {"eye": [0, 0, 6], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 1, 0]}}
        ],
        "muestras": [0]
    }))
    .unwrap();
    doc.validate().unwrap();

    let resolved = resolve_at(&doc.scene, 0);
    let resolution = resolve_subject(&resolved, "hero").unwrap();
    assert_eq!(resolution.parts, ["hero-pelvis", "hero-torso"]);
    assert_eq!(resolution.parts[0], "hero-pelvis", "anchor is the pelvis");

    let (sample, measure, screen) = precodec_sample(&doc, 0);
    assert_center_sample(&sample, &measure, &screen, "sibling-first F0");

    // Explicit per-instance inspection stays distinct.
    let camera = ResolvedCamera::new(&doc.scene.camera).unwrap();
    let (_, part_only) = draw_instance(&resolved, &camera, &doc.scene.road, "hero-pelvis");
    assert_eq!(part_only.visible_px, 0);
    assert_eq!(part_only.occluded_by.as_deref(), Some("hero-torso"));
}

/// SAI-120 AC3 missing evidence: a camera looking away (and an
/// unresolvable subject) yields no center at all — cut and key
/// sample report absence explicitly and the planner verdict is
/// indeterminate `missing_sample`, never certified.
#[test]
fn missing_center_reports_missing_evidence() {
    let mut away = walk_rehearsal();
    away.cameras[0].camera.target = [0.0, 0.85, 10.0];
    away.validate().unwrap();
    let mut samples = Vec::new();
    for frame in 0..4u32 {
        let (sample, measure, screen) = precodec_sample(&away, frame);
        assert_eq!(sample.projected, None, "F{frame}: anchor behind the camera");
        assert!(!sample.center_visible, "F{frame}");
        assert_eq!(screen, None, "F{frame}: no key-sample center");
        assert_eq!(measure.isolated_px, 0, "F{frame}: union out of view");
        samples.push(sample);
    }
    let mut iter = samples.into_iter();
    let cut = assess_cut(
        Some(iter.next().unwrap()),
        Some(iter.next().unwrap()),
        Some(iter.next().unwrap()),
        Some(iter.next().unwrap()),
        CUT_DISPLACEMENT_THRESHOLD_PX,
        true,
    );
    assert_eq!(cut.verdict, CutVerdict::Indeterminate);
    assert_eq!(cut.reason, Some("missing_sample"));
    assert!(!cut.certified);
    assert_eq!(cut.provenance(), Provenance::Evaluated);

    // Unresolvable subject: no anchor, no screen position.
    let ghost = hero_scene("ghost", false);
    let resolved = resolve(&ghost);
    assert_eq!(resolve_subject(&resolved, "ghost"), None);
    assert_eq!(subject_anchor(&resolved, "ghost"), None);
    let camera = ResolvedCamera::new(&ghost.camera).unwrap();
    assert_eq!(subject_screen_position(&resolved, &camera, "ghost"), None);
}

/// SAI-120 AC1/AC2 direction: a travelling two-part actor
/// declared by actor identity certifies a preserved cut
/// pre-codec through the same helpers, and a legacy
/// single-instance subject anchors exactly at its instance.
#[test]
fn travelling_actor_cut_is_preserved_and_legacy_anchor_unchanged() {
    let doc: Rehearsal = serde_json::from_value(serde_json::json!({
        "version": 1,
        "name": "hero-crossing",
        "escena": {
            "version": 1,
            "name": "hero-crossing",
            "road": {"x_limits": [-9, 9], "z_limits": [-1.5, 1.5]},
            "camera": {"eye": [0, 24, 0], "target": [0, 0, 0], "fov_deg": 38, "up": [0, 0, -1]},
            "subject": "hero",
            "instances": [
                {"id": "hero-a", "form": "box", "size": [1, 1, 1], "position": [-3.5, 0, 0],
                 "actor": "hero", "part": "a",
                 "trayectoria": {"claves": [
                    {"fotograma": 0, "posicion": [-3.5, 0, 0]},
                    {"fotograma": 7, "posicion": [3.5, 0, 0]}]}},
                {"id": "hero-b", "form": "box", "size": [1, 1, 1], "position": [-3.5, 1.4, 0],
                 "actor": "hero", "part": "b",
                 "trayectoria": {"claves": [
                    {"fotograma": 0, "posicion": [-3.5, 1.4, 0]},
                    {"fotograma": 7, "posicion": [3.5, 1.4, 0]}]}}
            ]
        },
        "pelicula": {
            "version": 1, "film": "hero-crossing", "fps": 24, "subject": "probe",
            "continuity": {"preserve_direction": true, "min_displacement_px": 0.5},
            "shots": [
                {"id": "A", "start": 0, "end": 4, "world_origin": 0, "camera_end_cm": 0},
                {"id": "B", "start": 4, "end": 8, "world_origin": 4, "camera_end_cm": 0}
            ]
        },
        "camaras": [
            {"id": "A", "camera": {"eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38}},
            {"id": "B", "camera": {"eye": [0, 1, 8], "target": [0, 0, 0], "fov_deg": 38}}
        ],
        "muestras": [3, 4]
    }))
    .unwrap();
    doc.validate().unwrap();

    let mut samples = Vec::new();
    for frame in [2u32, 3, 4, 5] {
        let (sample, measure, screen) = precodec_sample(&doc, frame);
        assert_center_sample(&sample, &measure, &screen, &format!("hero F{frame}"));
        samples.push(sample);
    }
    let mut iter = samples.into_iter();
    let cut = assess_cut(
        Some(iter.next().unwrap()),
        Some(iter.next().unwrap()),
        Some(iter.next().unwrap()),
        Some(iter.next().unwrap()),
        0.5,
        true,
    );
    assert_eq!(cut.verdict, CutVerdict::Preserved, "{cut:?}");
    assert_eq!(cut.reason, None);
    assert!(cut.certified);
    assert_eq!(cut.provenance(), Provenance::Evaluated);

    // Documented anchor: first resolved part, neither a union
    // centroid nor the declared string looked up as an id.
    let resolved3 = resolve_at(&doc.scene, 3);
    let hero_a = resolved3.iter().find(|r| r.id == "hero-a").unwrap().world;
    assert_eq!(subject_anchor(&resolved3, "hero"), Some(hero_a));

    // Legacy single-instance subject: anchor and resolution are
    // exactly the one instance, as v1 read them.
    let mut legacy = hero_scene("hero-pelvis", false);
    legacy.instances.retain(|i| i.id == "hero-pelvis");
    legacy.instances[0].actor = None;
    legacy.instances[0].part = None;
    legacy.subject = "hero-pelvis".into();
    legacy.validate().unwrap();
    let resolved_legacy = resolve(&legacy);
    let resolution = resolve_subject(&resolved_legacy, "hero-pelvis").unwrap();
    assert!(!resolution.actor_level);
    assert_eq!(resolution.parts, ["hero-pelvis"]);
    let only = resolved_legacy[0].world;
    assert_eq!(subject_anchor(&resolved_legacy, "hero-pelvis"), Some(only));
}
