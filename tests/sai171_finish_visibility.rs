//! SAI-171 regression: detect a visibility change introduced
//! by the native finish.
//!
//! Covers the acceptance criteria against real native opaque
//! renders (the SAI-163 mesh view over the fixture scene):
//! matching subject ids with isolated/visible counts, depth
//! and camera bound to revision, renderer, resolution,
//! sample, material and digest (AC1); a front rail creating
//! a finish-only failure while a rear rail changes nothing
//! within tolerance, judged by the reused SAI-077 assessment
//! with the first divergent index reported (AC2); rejection
//! of impossible counts, identity/revision mismatches and
//! invalid or incompatible resolutions (AC3); transparency,
//! blur and partial coverage staying explicitly unverified
//! (AC4, unit-tested in `finish::tests`); and representation
//! plus pass in the evidence key with an opaque caption
//! control whose pre-overlay mask cannot certify the
//! composite (AC5).
use saiakera::finish::{
    CAMERA_MISMATCH, CaptionRect, DecorationPlacement, FinishEffects, FinishPolicy,
    IDENTITY_MISMATCH, INVALID_RESOLUTION, REVISION_MISMATCH, caption_composite_frame,
    certify_composite, compare_finish_series, director_summary, fixture_declaration,
    fixture_windows, measure_fixture_frame,
};
use saiakera::geometry::{Budget, MeshData, ShapeDescriptor, meshgen};
use saiakera::modules::meshview::{
    MeshViewEvidence, MeshViewLimits, MeshViewSubject, render_mesh_view,
};
use saiakera::modules::{ResolvedCamera, resolve};
use saiakera::planner::evidence::Verdict;
use saiakera::scene::{H, Meter, W};

const REVISION: &str = "sai171-fixture-r1";
const MATERIAL: &str = "concrete";

fn measure(
    placement: DecorationPlacement,
    sample: u32,
    representation: &str,
) -> saiakera::finish::FinishFrame {
    measure_fixture_frame(
        placement,
        sample,
        REVISION,
        MATERIAL,
        representation,
        "geometry",
    )
    .unwrap()
}

fn quad_mesh(half_width: f32, half_height: f32) -> saiakera::geometry::Mesh {
    let vertices = vec![
        [Meter(-half_width), Meter(-half_height), Meter(0.0)],
        [Meter(half_width), Meter(-half_height), Meter(0.0)],
        [Meter(half_width), Meter(half_height), Meter(0.0)],
        [Meter(-half_width), Meter(half_height), Meter(0.0)],
    ];
    meshgen::generate(
        &ShapeDescriptor::IndexedMesh(MeshData {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
        }),
        &Budget::default(),
    )
    .unwrap()
}

/// AC1: a real native opaque view — matching subject ids in
/// the isolated and combined renders, isolated and visible
/// counts, depth and camera — with revision, actual
/// renderer, resolution, sample, material and digest bound
/// to the evidence and stamped through the reused
/// assessment.
#[test]
fn sai171_native_opaque_view_binds_ids_counts_depth_camera_and_digest() {
    let declarations = vec![fixture_declaration()];
    let windows = fixture_windows();

    let baseline = measure(DecorationPlacement::Absent, 0, "baseline");
    assert_eq!(baseline.observation.subject, "subject");
    assert!(baseline.observation.isolated_px > 0);
    assert_eq!(
        baseline.observation.visible_px,
        baseline.observation.isolated_px
    );
    assert_eq!(baseline.visible_pct(), Some(100.0));
    assert!(!baseline.observation.clipped);
    // Subject plane at z = 0, eye at z = 6: forward depth 6 m.
    assert_eq!(baseline.subject_depth_cm, 600, "{baseline:?}");

    let key = &baseline.key;
    assert_eq!(key.revision, REVISION);
    assert_eq!(key.renderer, "cpu-meshview-native");
    assert_eq!(key.representation, "baseline");
    assert_eq!(key.pass, "geometry");
    assert_eq!((key.width, key.height), (576, 324));
    assert_eq!(key.sample, 0);
    assert_eq!(key.material, MATERIAL);
    assert_eq!(key.camera.len(), 64, "camera digest: {}", key.camera);
    assert_eq!(
        key.asset_digest.len(),
        64,
        "frame digest: {}",
        key.asset_digest
    );
    assert!(key.is_complete() && key.is_native_reference());
    assert!(key.reference().starts_with("baseline/geometry/"));

    // The reused assessment stamps the base key verbatim.
    let evidence =
        saiakera::finish::assess_finish_frame(&baseline, &declarations, &windows).unwrap();
    assert_eq!(evidence.verdict, Verdict::Pass);
    assert_eq!(evidence.key.backend, "cpu-meshview-native");
    assert_eq!(evidence.key.camera, key.camera);
    assert_eq!(evidence.key.asset_digest, key.asset_digest);
    assert_eq!(evidence.subject_verdict("subject"), Some(Verdict::Pass));

    // Front rail: nearer than the subject (z = 2, depth 4 m),
    // covering the subject centre; the occluder breakdown
    // sums exactly to the occluded remainder.
    let front = measure(DecorationPlacement::Front, 0, "finish");
    assert!(front.observation.visible_px < front.observation.isolated_px);
    assert_eq!(
        front.observation.isolated_px, baseline.observation.isolated_px,
        "the isolated union is the same subject in both views"
    );
    let rail = front
        .observation
        .occluders
        .iter()
        .find(|o| o.by == "rail-1")
        .expect("the front rail is named as occluder");
    assert_eq!(
        rail.px,
        front.observation.isolated_px - front.observation.visible_px
    );
    assert_eq!(
        rail.depth_cm, 400,
        "rail plane depth from the eye: {rail:?}"
    );
    assert!(front.visible_pct().unwrap() < 90.0);
    assert_ne!(front.key.asset_digest, baseline.key.asset_digest);
    assert_eq!(front.key.camera, baseline.key.camera, "same camera digest");

    // Rear rail: behind the subject, nothing covered.
    let rear = measure(DecorationPlacement::Rear, 0, "finish");
    assert_eq!(rear.observation.visible_px, rear.observation.isolated_px);
    assert!(rear.observation.occluders.is_empty());
    assert_eq!(rear.visible_pct(), Some(100.0));
}

/// AC2: the front rail creates a finish-only failure at the
/// first divergent sample, with both references; the rear
/// rail leaves visibility unchanged within tolerance.
#[test]
fn sai171_front_rail_is_a_finish_only_failure_at_the_first_divergent_sample() {
    let declarations = vec![fixture_declaration()];
    let windows = fixture_windows();
    let placements = [
        DecorationPlacement::Rear,
        DecorationPlacement::Rear,
        DecorationPlacement::Front,
        DecorationPlacement::Front,
    ];
    let baseline: Vec<_> = (0..4)
        .map(|s| measure(DecorationPlacement::Absent, s, "baseline"))
        .collect();
    let finish: Vec<_> = placements
        .iter()
        .enumerate()
        .map(|(s, p)| measure(*p, s as u32, "finish"))
        .collect();
    let policy = FinishPolicy {
        required_samples: Some(4),
        ..FinishPolicy::default()
    };
    let comparison =
        compare_finish_series(&baseline, &finish, &declarations, &windows, &policy).unwrap();
    assert_eq!(comparison.baseline_verdict, Verdict::Pass);
    assert_eq!(comparison.finish_verdict, Verdict::Fail);
    assert_eq!(comparison.verdict, Verdict::Fail);
    assert!(comparison.is_finish_only_failure());
    assert!(!comparison.certified());
    assert_eq!(comparison.first_divergent_index, Some(2));
    assert_eq!(comparison.divergences.len(), 2);
    let first = &comparison.divergences[0];
    assert_eq!(
        (first.index, first.sample, first.subject.as_str()),
        (2, 2, "subject")
    );
    assert!(
        first.baseline_ref.starts_with("baseline/geometry/"),
        "{}",
        first.baseline_ref
    );
    assert!(
        first.finish_ref.starts_with("finish/geometry/"),
        "{}",
        first.finish_ref
    );
    assert_eq!(first.baseline_pct, Some(100.0));
    assert!(first.finish_pct.unwrap() < 90.0);
    // The reused representation comparison agrees: verdict
    // is the detailed (finish) side.
    assert!(comparison.representation.divergent);
    assert_eq!(comparison.representation.verdict, Verdict::Fail);
    assert!(comparison.covers_all_frames);

    // Rear-only finish: no divergence at all within tolerance.
    let rear_finish: Vec<_> = (0..4)
        .map(|s| measure(DecorationPlacement::Rear, s, "finish"))
        .collect();
    let rear_comparison =
        compare_finish_series(&baseline, &rear_finish, &declarations, &windows, &policy).unwrap();
    assert!(!rear_comparison.divergent);
    assert_eq!(rear_comparison.first_divergent_index, None);
    assert_eq!(rear_comparison.finish_verdict, Verdict::Pass);
    assert!(!rear_comparison.is_finish_only_failure());
    assert!(rear_comparison.certified());
}

/// AC3: identity, revision and camera mismatches reject;
/// invalid and incompatible resolutions reject; impossible
/// counts reject (unit-tested in `finish::tests`).
#[test]
fn sai171_mismatches_and_bad_resolutions_reject() {
    let declarations = vec![fixture_declaration()];
    let windows = fixture_windows();
    let baseline = measure(DecorationPlacement::Absent, 0, "baseline");

    let mut other_subject = measure(DecorationPlacement::Absent, 0, "finish");
    other_subject.observation.subject = "other".to_string();
    let err = compare_finish_series(
        std::slice::from_ref(&baseline),
        &[other_subject],
        &declarations,
        &windows,
        &FinishPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(err.code, IDENTITY_MISMATCH);

    let mut other_revision = measure(DecorationPlacement::Absent, 0, "finish");
    other_revision.key.revision = "moved-on".to_string();
    assert_eq!(
        compare_finish_series(
            std::slice::from_ref(&baseline),
            &[other_revision],
            &declarations,
            &windows,
            &FinishPolicy::default(),
        )
        .unwrap_err()
        .code,
        REVISION_MISMATCH
    );

    let mut other_camera = measure(DecorationPlacement::Absent, 0, "finish");
    other_camera.key.camera = "0".repeat(64);
    assert_eq!(
        compare_finish_series(
            std::slice::from_ref(&baseline),
            &[other_camera],
            &declarations,
            &windows,
            &FinishPolicy::default(),
        )
        .unwrap_err()
        .code,
        CAMERA_MISMATCH
    );

    // Two resolutions: the native reference assesses; a
    // larger well-formed output is rejected as incompatible
    // rather than judged against the reference screen area.
    let mut larger = measure(DecorationPlacement::Absent, 0, "finish");
    larger.key.width = 1152;
    larger.key.height = 648;
    assert_eq!(
        compare_finish_series(
            std::slice::from_ref(&baseline),
            &[larger],
            &declarations,
            &windows,
            &FinishPolicy::default(),
        )
        .unwrap_err()
        .code,
        saiakera::finish::INCOMPATIBLE_RESOLUTION
    );

    let mut zero = measure(DecorationPlacement::Absent, 0, "finish");
    zero.key.width = 0;
    assert_eq!(zero.validate().unwrap_err().code, INVALID_RESOLUTION);
}

/// AC5 + Director summary: an opaque caption over the
/// subject in a real control image is a different evidence
/// (representation and pass in the key); the pre-overlay
/// mask cannot certify the composite, and without composite
/// coverage the interval returns unmeasured with the
/// original observation intact.
#[test]
fn sai171_caption_composite_cannot_inherit_the_pre_overlay_mask() {
    let declarations = vec![fixture_declaration()];
    let windows = fixture_windows();
    let baseline = measure(DecorationPlacement::Absent, 0, "baseline");

    // Real control ids: the subject alone through the
    // native mesh view over the fixture scene.
    let scene = saiakera::finish::fixture_scene(DecorationPlacement::Absent);
    let resolved = resolve(&scene);
    let camera = ResolvedCamera::new(&scene.camera).unwrap();
    let mesh = quad_mesh(0.6, 0.6);
    let subjects = [MeshViewSubject {
        instance_id: saiakera::finish::FIXTURE_SUBJECT_INSTANCE,
        mesh: &mesh,
        color_rgb: [210, 120, 60],
        evidence: MeshViewEvidence::Measured,
    }];
    let control =
        render_mesh_view(&resolved, &camera, &subjects, &MeshViewLimits::default()).unwrap();
    let subject_render_id = control
        .report
        .subject(saiakera::finish::FIXTURE_SUBJECT_INSTANCE)
        .unwrap()
        .render_id;
    assert_eq!(
        control
            .ids
            .iter()
            .filter(|&&id| id == subject_render_id)
            .count() as u32,
        baseline.observation.isolated_px,
        "the control image and the measured frame agree on the subject"
    );

    let caption = CaptionRect {
        x: (W / 4) as u32,
        y: (H / 4) as u32,
        width: (W / 2) as u32,
        height: (H / 2) as u32,
        render_id: 99,
    };
    let composite = caption_composite_frame(
        &control.ids,
        &baseline,
        subject_render_id,
        &caption,
        "caption",
    )
    .unwrap();
    assert_eq!(composite.key.representation, "finish");
    assert_eq!(composite.key.pass, "overlay-composite");
    assert_eq!(composite.key.revision, baseline.key.revision);
    assert_eq!(composite.key.camera, baseline.key.camera);
    assert_ne!(composite.key.asset_digest, baseline.key.asset_digest);
    assert!(
        composite
            .key
            .reference()
            .starts_with("finish/overlay-composite/"),
        "{}",
        composite.key.reference()
    );
    assert!(composite.observation.visible_px < baseline.observation.visible_px);
    assert!(
        composite
            .observation
            .occluders
            .iter()
            .any(|o| o.by == "caption" && o.px > 0),
        "{:?}",
        composite.observation.occluders
    );

    // Judged as its own evidence, the composite fails where
    // the pre-overlay pass passed: a finish-only failure
    // carried by the overlay pass, not by geometry.
    let comparison = compare_finish_series(
        std::slice::from_ref(&baseline),
        std::slice::from_ref(&composite),
        &declarations,
        &windows,
        &FinishPolicy {
            required_samples: Some(1),
            ..FinishPolicy::default()
        },
    )
    .unwrap();
    assert!(comparison.is_finish_only_failure());
    assert_eq!(comparison.first_divergent_index, Some(0));
    assert!(
        comparison.divergences[0]
            .finish_ref
            .starts_with("finish/overlay-composite/"),
        "{}",
        comparison.divergences[0].finish_ref
    );

    // Director summary of the same comparison.
    let summary = director_summary(&comparison);
    assert!(summary.finish_only_failure);
    assert_eq!(summary.baseline_verdict, "pass");
    assert_eq!(summary.finish_verdict, "fail");
    let json = serde_json::to_string(&summary).unwrap();
    assert!(json.contains("finish_only_failure"), "{json}");

    // Without composite coverage: unmeasured interval, and
    // the original observation stays byte-identical.
    let kept = baseline.clone();
    let certification = certify_composite(&baseline, None, (0, 0));
    assert!(!certification.composite_available());
    assert_eq!(certification.original, kept);
    assert_eq!(baseline, kept);
    let interval = certification
        .affected_interval
        .expect("unmeasured interval");
    assert_eq!((interval.start_sample, interval.end_sample), (0, 0));
    assert_eq!(
        interval.reason,
        saiakera::finish::COMPOSITE_COVERAGE_UNAVAILABLE
    );

    // With coverage, the composite is retained as itself.
    let with_coverage = certify_composite(&baseline, Some(&composite), (0, 0));
    assert!(with_coverage.composite_available());
    assert_eq!(with_coverage.composite.as_ref().unwrap(), &composite);
    assert!(with_coverage.affected_interval.is_none());
}

/// AC4 on the real path: declared transparency or blur
/// stays explicitly unverified and blocks certification
/// even when coverage is complete and the verdict passes.
#[test]
fn sai171_transparency_and_blur_block_certification_on_the_real_path() {
    let declarations = vec![fixture_declaration()];
    let windows = fixture_windows();
    let baseline = measure(DecorationPlacement::Absent, 0, "baseline");
    let rear = measure(DecorationPlacement::Rear, 0, "finish");
    let policy = FinishPolicy {
        required_samples: Some(1),
        effects: FinishEffects {
            transparent: true,
            blur: true,
        },
        ..FinishPolicy::default()
    };
    let comparison =
        compare_finish_series(&[baseline], &[rear], &declarations, &windows, &policy).unwrap();
    assert_eq!(comparison.finish_verdict, Verdict::Pass);
    assert!(comparison.covers_all_frames);
    assert!(!comparison.certified());
    let summary = director_summary(&comparison);
    assert!(summary.notes.contains(&"transparency_unverified"));
    assert!(summary.notes.contains(&"blur_unverified"));
}
