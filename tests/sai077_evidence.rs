//! SAI-077: shot subjects and evidence semantics.
//!
//! Covers the evidence contract end to end: group union
//! measurement over SAI-070 actor identity, the applicability
//! matrix per (subject, constraint, window), honest verdict
//! aggregation (`Unknown`/`Inapplicable` never pass), legacy
//! equivalence for documents without subject declarations,
//! declaration validation codes, proxy-vs-detailed comparison
//! keyed by evidence identity, and deterministic reports.
use saiakera::film::{
    Film, FilmRules, FilmSubjectFrameObservation, LocalFrame, MontageFrame, WorldFrame,
    assess_assembly, assess_film_evidence,
};
use saiakera::modules::transforms::{measure_actor, measure_group};
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, Road, resolve};
use saiakera::planner::evidence::{
    APPLICABLE, ConstraintKind, DUPLICATE_OBSERVATION, EvidenceClock, EvidenceKey, EvidenceOrigin,
    EvidenceWindows, IMPOSSIBLE_OBSERVATION_COUNTS, MISSING_OBSERVATION, NOT_DECLARED_FOR_SUBJECT,
    OUTSIDE_WINDOW, OccluderShare, SubjectDeclaration, SubjectFrameObservation, SubjectObservation,
    Verdict, assess_shot_evidence, compare_representations, legacy_declaration,
    observation_from_group, validate_observation_counts,
};
use saiakera::planner::{Brief, Measurement, assess_samples};
use std::collections::BTreeSet;

fn windows() -> EvidenceWindows {
    EvidenceWindows {
        keep_hidden_until: 24,
        max_visible_before_pct: 5,
        show_from: 72,
        min_visible_pct: 90,
        min_screen_pct: 3,
    }
}

fn key(backend: &str) -> EvidenceKey {
    EvidenceKey {
        backend: backend.to_string(),
        asset_digest: "digest-x".to_string(),
        camera: "cam-a".to_string(),
        clock: EvidenceClock::Montage,
        origin: EvidenceOrigin::InternalGenerated,
    }
}

fn declaration(id: &str, actors: &[&str], constraints: &[ConstraintKind]) -> SubjectDeclaration {
    SubjectDeclaration {
        id: id.to_string(),
        actors: actors.iter().map(|a| a.to_string()).collect(),
        constraints: constraints.to_vec(),
    }
}

/// A clean observation: 10 000 px projected, all of them seen
/// (5.3 % of the screen), unclipped.
fn clean(subject: &str) -> SubjectObservation {
    SubjectObservation {
        subject: subject.to_string(),
        isolated_px: 10_000,
        visible_px: 10_000,
        clipped: false,
        occluders: Vec::new(),
    }
}

/// A hidden observation: projected but nothing seen.
fn hidden(subject: &str) -> SubjectObservation {
    SubjectObservation {
        subject: subject.to_string(),
        isolated_px: 10_000,
        visible_px: 0,
        clipped: false,
        occluders: Vec::new(),
    }
}

fn frame(shot: &str, at: u32, observations: Vec<SubjectObservation>) -> SubjectFrameObservation {
    SubjectFrameObservation {
        shot: shot.to_string(),
        at,
        observations,
    }
}

fn cell<'a>(
    evidence: &'a saiakera::planner::evidence::ShotEvidence,
    subject: &str,
    kind: ConstraintKind,
) -> &'a saiakera::planner::evidence::ConstraintVerdict {
    evidence
        .subjects
        .iter()
        .find(|s| s.subject == subject)
        .unwrap_or_else(|| panic!("subject {subject} judged"))
        .cells
        .iter()
        .find(|c| c.constraint == kind)
        .expect("cell present")
}

// ---------------------------------------------------------------------
// Group measurement (real geometry over a resolved assembly)
// ---------------------------------------------------------------------

fn sphere(
    id: &str,
    actor: Option<&str>,
    part: Option<&str>,
    at: [f32; 3],
    radius: f32,
) -> Instance {
    Instance {
        id: id.to_string(),
        form: Form::Sphere,
        size: None,
        radius: Some(radius),
        position: at,
        parent: None,
        trajectory: None,
        transform: None,
        actor: actor.map(str::to_string),
        part: part.map(str::to_string),
        representation: None,
    }
}

#[test]
fn group_measurements_union_parts_and_actors_without_double_counting() {
    let scene = Assembly {
        version: 1,
        name: "sai077-group".to_string(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-1.5, 1.5],
        },
        camera: Camera {
            eye: [0.0, 0.0, 10.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: Some([0.0, 1.0, 0.0]),
            mode: CameraMode::Fixed,
        },
        subject: "torso-1".to_string(),
        instances: vec![
            sphere(
                "torso-1",
                Some("hero"),
                Some("torso"),
                [-0.3, 0.0, 0.0],
                1.0,
            ),
            sphere("head-1", Some("hero"), Some("head"), [0.3, 0.0, 0.0], 1.0),
            sphere(
                "partner-1",
                Some("partner"),
                Some("body"),
                [0.15, 0.2, 0.0],
                1.0,
            ),
            sphere(
                "blocker-1",
                Some("blocker"),
                Some("shell"),
                [0.0, 0.0, 4.0],
                0.8,
            ),
        ],
        rig: None,
        clip: None,
        motion_track: None,
    };
    let resolved = resolve(&scene);
    let camera = saiakera::modules::ResolvedCamera::new(&scene.camera).unwrap();

    // One actor through the group path is exactly measure_actor.
    let hero_group = measure_group(&resolved, &camera, &["hero".to_string()]);
    let hero = measure_actor(&resolved, &camera, "hero");
    assert_eq!(hero_group.parts, 2);
    assert_eq!(hero_group.parts, hero.parts);
    assert_eq!(hero_group.isolated_px, hero.isolated_px);
    assert_eq!(hero_group.visible_px, hero.visible_px);
    assert!(hero_group.isolated_px > 0);
    assert_eq!(
        hero_group.visible_px + hero_group.occluded_px,
        hero_group.isolated_px
    );

    // The cast group unions hero + partner: strictly below the
    // double-counted sum of the singles, at least each single.
    let partner = measure_actor(&resolved, &camera, "partner");
    let cast = measure_group(
        &resolved,
        &camera,
        &["partner".to_string(), "hero".to_string()],
    );
    assert_eq!(cast.parts, 3);
    assert_eq!(cast.actors, vec!["hero".to_string(), "partner".to_string()]);
    assert!(
        cast.isolated_px < hero.isolated_px + partner.isolated_px,
        "union {} must stay below the sum {} + {}",
        cast.isolated_px,
        hero.isolated_px,
        partner.isolated_px
    );
    assert!(cast.isolated_px >= hero.isolated_px);
    assert!(cast.isolated_px >= partner.isolated_px);

    // The blocker in front covers cast pixels: the breakdown
    // names it, sums to the occluded count and stays sorted.
    assert!(cast.occluded_px > 0, "{cast:?}");
    let breakdown_px: u32 = cast.occluders.iter().map(|o| o.px).sum();
    assert_eq!(breakdown_px, cast.occluded_px, "{cast:?}");
    assert!(
        cast.occluders.iter().any(|o| o.by == "blocker-1"),
        "{cast:?}"
    );
    let mut sorted = cast.occluders.clone();
    sorted.sort_by(|a, b| a.by.cmp(&b.by));
    assert_eq!(cast.occluders, sorted);

    // The observation conversion preserves the breakdown.
    let observation = observation_from_group("cast", &cast);
    assert_eq!(observation.subject, "cast");
    assert_eq!(observation.isolated_px, cast.isolated_px);
    assert_eq!(observation.visible_px, cast.visible_px);
    assert_eq!(observation.occluders.len(), cast.occluders.len());
    assert_eq!(
        observation.pct(),
        Some(100.0 * cast.visible_px as f64 / cast.isolated_px as f64)
    );
}

// ---------------------------------------------------------------------
// Applicability matrix
// ---------------------------------------------------------------------

#[test]
fn applicability_matrix_declared_kinds_times_windows() {
    let w = windows();
    let declarations = vec![
        declaration("full", &["hero"], &[]),
        declaration(
            "reveal-only",
            &["heroine"],
            &[
                ConstraintKind::RevealVisibility,
                ConstraintKind::RevealScreen,
            ],
        ),
        declaration("framing-only", &["prop"], &[ConstraintKind::Framing]),
        declaration(
            "hidden-only",
            &["ghost"],
            &[ConstraintKind::HiddenVisibility],
        ),
    ];
    // Hidden frame, gap frame and reveal frame, all clean.
    let frames = vec![
        frame(
            "A",
            0,
            vec![
                hidden("full"),
                hidden("reveal-only"),
                hidden("framing-only"),
                hidden("hidden-only"),
            ],
        ),
        frame(
            "A",
            50,
            vec![
                clean("full"),
                clean("reveal-only"),
                clean("framing-only"),
                clean("hidden-only"),
            ],
        ),
        frame(
            "A",
            72,
            vec![
                clean("full"),
                clean("reveal-only"),
                clean("framing-only"),
                clean("hidden-only"),
            ],
        ),
    ];
    let evidence = assess_shot_evidence("A", &declarations, &frames, &w, &key("cpu"));
    assert_eq!(evidence.verdict, Verdict::Pass, "{evidence:?}");

    // Full declaration: every kind applies and passes.
    for kind in ConstraintKind::ALL {
        let verdict = cell(&evidence, "full", kind);
        assert!(verdict.applicable, "{kind:?}");
        assert_eq!(verdict.applicability_reason, APPLICABLE);
        assert_eq!(verdict.verdict, Verdict::Pass, "{kind:?}");
    }
    // Reveal-only: hidden/framing never declared -> inapplicable,
    // reported as itself, and the subject still passes on its
    // applicable cells.
    for kind in [ConstraintKind::HiddenVisibility, ConstraintKind::Framing] {
        let verdict = cell(&evidence, "reveal-only", kind);
        assert!(!verdict.applicable, "{kind:?}");
        assert_eq!(verdict.applicability_reason, NOT_DECLARED_FOR_SUBJECT);
        assert_eq!(verdict.verdict, Verdict::Inapplicable, "{kind:?}");
    }
    assert_eq!(
        cell(&evidence, "reveal-only", ConstraintKind::RevealVisibility).verdict,
        Verdict::Pass
    );
    assert_eq!(evidence.subject_verdict("reveal-only"), Some(Verdict::Pass));
    // Framing-only sees the gap frame too and passes framing.
    assert_eq!(
        cell(&evidence, "framing-only", ConstraintKind::Framing).verdict,
        Verdict::Pass
    );
    assert_eq!(
        cell(&evidence, "hidden-only", ConstraintKind::HiddenVisibility).verdict,
        Verdict::Pass
    );

    // Same declarations, frames only inside the reveal window:
    // declared kinds without an in-window frame are
    // inapplicable-for-window, not pass.
    let reveal_frames = vec![frame("A", 72, vec![clean("hidden-only")])];
    let evidence = assess_shot_evidence("A", &declarations, &reveal_frames, &w, &key("cpu"));
    let verdict = cell(&evidence, "hidden-only", ConstraintKind::HiddenVisibility);
    assert!(!verdict.applicable);
    assert_eq!(verdict.applicability_reason, OUTSIDE_WINDOW);
    assert_eq!(verdict.verdict, Verdict::Inapplicable);
    assert_eq!(
        evidence.subject_verdict("hidden-only"),
        Some(Verdict::Inapplicable)
    );
}

// ---------------------------------------------------------------------
// Unknown propagation and aggregation
// ---------------------------------------------------------------------

#[test]
fn unknown_never_passes_and_fail_dominates() {
    let w = windows();
    let declarations = vec![declaration("hero", &["hero"], &[])];
    // Reveal starts clean, then the subject is not observed.
    let frames = vec![frame("A", 72, vec![clean("hero")]), frame("A", 73, vec![])];
    let evidence = assess_shot_evidence("A", &declarations, &frames, &w, &key("cpu"));
    let reveal = cell(&evidence, "hero", ConstraintKind::RevealVisibility);
    assert_eq!(reveal.verdict, Verdict::Unknown);
    assert_eq!(reveal.reason, Some(MISSING_OBSERVATION));
    assert_eq!(evidence.subject_verdict("hero"), Some(Verdict::Unknown));
    assert_eq!(evidence.verdict, Verdict::Unknown);
    assert!(!evidence.passed());

    // No observation in the only reveal frame: still Unknown
    // where applicable, never the legacy empty-sweep pass.
    let evidence = assess_shot_evidence("A", &declarations, &frames, &w, &key("cpu"));
    assert_eq!(evidence.verdict, Verdict::Unknown);
    let bare = assess_shot_evidence(
        "A",
        &declarations,
        &[frame("A", 72, vec![])],
        &w,
        &key("cpu"),
    );
    assert_eq!(bare.verdict, Verdict::Unknown);
    assert!(!bare.passed());

    // Fail dominates Unknown across subjects.
    let declarations = vec![
        declaration("hero", &["hero"], &[]),
        declaration("partner", &["partner"], &[]),
    ];
    let frames = vec![
        frame("A", 72, vec![clean("hero"), hidden("partner")]),
        frame("A", 73, vec![clean("partner")]),
    ];
    let evidence = assess_shot_evidence("A", &declarations, &frames, &w, &key("cpu"));
    assert_eq!(evidence.subject_verdict("partner"), Some(Verdict::Fail));
    assert_eq!(evidence.subject_verdict("hero"), Some(Verdict::Unknown));
    assert_eq!(evidence.verdict, Verdict::Fail);
    let partner_cell = cell(&evidence, "partner", ConstraintKind::RevealVisibility);
    assert_eq!(partner_cell.first_failure_frame, Some(72));
    assert_eq!(partner_cell.reason, Some("occluded"));

    // No declared subjects and no frames: inapplicable, empty.
    let evidence = assess_shot_evidence("A", &[], &[], &w, &key("cpu"));
    assert_eq!(evidence.verdict, Verdict::Inapplicable);
    assert!(evidence.subjects.is_empty());
    let evidence = assess_shot_evidence("A", &declarations, &[], &w, &key("cpu"));
    assert_eq!(evidence.verdict, Verdict::Inapplicable);
    assert!(!evidence.passed());
}

#[test]
fn reports_are_deterministic_under_input_reordering() {
    let w = windows();
    let declarations = vec![
        declaration("b-subject", &["partner"], &[]),
        declaration("a-subject", &["hero"], &[ConstraintKind::Framing]),
    ];
    let frames = vec![
        frame("A", 73, vec![clean("b-subject"), clean("a-subject")]),
        frame("A", 72, vec![clean("a-subject"), clean("b-subject")]),
        frame("B", 72, vec![hidden("a-subject")]),
    ];
    let mut shuffled_frames = frames.clone();
    shuffled_frames.reverse();
    for f in &mut shuffled_frames {
        f.observations.reverse();
    }
    let mut reversed = declarations.clone();
    reversed.reverse();
    let first = assess_shot_evidence("A", &declarations, &frames, &w, &key("cpu"));
    let second = assess_shot_evidence("A", &reversed, &shuffled_frames, &w, &key("cpu"));
    assert_eq!(first, second);
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap()
    );
    // Subjects sorted by id regardless of declaration order.
    let ids: Vec<&str> = first.subjects.iter().map(|s| s.subject.as_str()).collect();
    assert_eq!(ids, vec!["a-subject", "b-subject"]);
}

// ---------------------------------------------------------------------
// Legacy equivalence
// ---------------------------------------------------------------------

fn legacy_measurement(frame_no: u16, isolated: u32, visible: u32, clipped: bool) -> Measurement {
    Measurement {
        frame: frame_no,
        isolated_px: isolated,
        visible_px: visible,
        clipped,
        diagnostic: saiakera::planner::Diagnostic::Clear,
        occlusion: None,
    }
}

fn evidence_for_legacy(samples: &[Measurement]) -> saiakera::planner::evidence::ShotEvidence {
    let declarations = vec![legacy_declaration("probe")];
    let frames: Vec<SubjectFrameObservation> = samples
        .iter()
        .map(|m| {
            frame(
                "A",
                u32::from(m.frame),
                vec![SubjectObservation {
                    subject: "probe".to_string(),
                    isolated_px: m.isolated_px,
                    visible_px: m.visible_px,
                    clipped: m.clipped,
                    occluders: Vec::new(),
                }],
            )
        })
        .collect();
    assess_shot_evidence("A", &declarations, &frames, &windows(), &key("cpu"))
}

#[test]
fn legacy_assessment_and_evidence_agree_on_fully_observed_sweeps() {
    let cases: Vec<(&str, Vec<Measurement>)> = vec![
        (
            "pass",
            vec![
                legacy_measurement(0, 10_000, 0, false),
                legacy_measurement(50, 10_000, 10_000, false),
                legacy_measurement(72, 10_000, 10_000, false),
            ],
        ),
        (
            "early_reveal",
            vec![
                legacy_measurement(0, 10_000, 5_000, false),
                legacy_measurement(72, 10_000, 10_000, false),
            ],
        ),
        (
            "occluded_reveal",
            vec![
                legacy_measurement(0, 10_000, 0, false),
                legacy_measurement(72, 10_000, 1_000, false),
            ],
        ),
        (
            "clipped_in_gap",
            vec![
                legacy_measurement(0, 10_000, 0, false),
                legacy_measurement(50, 10_000, 10_000, true),
                legacy_measurement(72, 10_000, 10_000, false),
            ],
        ),
        ("out_of_view", vec![legacy_measurement(72, 0, 0, false)]),
    ];
    for (name, samples) in cases {
        let legacy = assess_samples(&samples, 24, 5, 72, 90, 3);
        let evidence = evidence_for_legacy(&samples);
        assert_eq!(
            evidence.passed(),
            legacy.passed,
            "{name}: evidence {:?} vs legacy passed={}",
            evidence.verdict,
            legacy.passed
        );
        if !legacy.passed {
            assert_eq!(evidence.verdict, Verdict::Fail, "{name}");
        }
    }
    // The early-reveal breach lands on the hidden cell.
    let evidence = evidence_for_legacy(&[legacy_measurement(0, 10_000, 5_000, false)]);
    let verdict = cell(&evidence, "probe", ConstraintKind::HiddenVisibility);
    assert_eq!(verdict.verdict, Verdict::Fail);
    assert_eq!(verdict.reason, Some("early_reveal"));
    assert_eq!(verdict.first_failure_frame, Some(0));

    // Documented divergence, intentional: an empty sweep keeps
    // the legacy boolean (true) while the evidence layer
    // certifies nothing (Inapplicable).
    let legacy = assess_samples(&[], 24, 5, 72, 90, 3);
    assert!(legacy.passed);
    let evidence = evidence_for_legacy(&[]);
    assert_eq!(evidence.verdict, Verdict::Inapplicable);
    assert!(!evidence.passed());
}

#[test]
fn puerto_brief_numbers_are_unchanged_without_subjects() {
    let text =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/puerto.json"))
            .unwrap();
    let brief: Brief = serde_json::from_str(&text).unwrap();
    brief.validate().unwrap();
    let initial = brief.evaluate(200);
    assert!(!initial.passed);
    let pct72 = initial.samples[72].pct().expect("frame 72 projects");
    assert!(
        (pct72 - 14.36).abs() < 0.05,
        "Puerto F72 visibility drifted: {pct72}"
    );
    let proposal = brief.evaluate(550);
    assert!(
        proposal.passed,
        "550 cm must keep complying: {:?}",
        proposal.first_failure
    );
}

#[test]
fn legacy_film_documents_round_trip_without_subjects() {
    let legacy = r#"{"version":1,"film":"legacy-01","fps":24,"shots":[{"id":"A","start":0,"end":120,"world_origin":0,"camera_end_cm":200}],"subject":"probe"}"#;
    let film: Film = serde_json::from_str(legacy).unwrap();
    film.validate().unwrap();
    assert!(film.shots[0].subjects.is_empty());
    let serialized = serde_json::to_string(&film).unwrap();
    assert!(
        !serialized.contains("subjects"),
        "legacy serialization must omit empty subjects: {serialized}"
    );

    let declared = r#"{"version":1,"film":"legacy-01","fps":24,"shots":[{"id":"A","start":0,"end":120,"world_origin":0,"camera_end_cm":200,"subjects":[{"id":"cast","actors":["probe","heroine"],"constraints":["reveal_visibility","framing"]}]}],"subject":"probe"}"#;
    let film: Film = serde_json::from_str(declared).unwrap();
    film.validate().unwrap();
    assert_eq!(film.shots[0].subjects.len(), 1);
    assert_eq!(film.shots[0].subjects[0].id, "cast");
    let serialized = serde_json::to_string(&film).unwrap();
    assert!(serialized.contains("\"cast\""), "{serialized}");

    let duplicated = r#"{"version":1,"film":"legacy-01","fps":24,"shots":[{"id":"A","start":0,"end":120,"world_origin":0,"camera_end_cm":200,"subjects":[{"id":"cast","actors":["probe"]},{"id":"cast","actors":["heroine"]}]}],"subject":"probe"}"#;
    let film: Film = serde_json::from_str(duplicated).unwrap();
    let error = film.validate().unwrap_err();
    assert_eq!(
        error.code,
        saiakera::planner::evidence::DUPLICATE_SUBJECT_ID
    );
    assert!(error.message.contains("$.shots[0].subjects"), "{error}");
}

#[test]
fn legacy_film_assessment_is_unchanged_by_the_evidence_layer() {
    let rules = FilmRules {
        clock: saiakera::film::Clock::Montage,
        keep_hidden_until: 24,
        max_visible_before_pct: 5,
        show_from: 72,
        min_visible_pct: 90,
        min_screen_pct: 3,
        note: None,
    };
    let subject = saiakera::film::ActorId::from("probe");
    let verdict = assess_assembly(&[], &rules, &subject);
    assert!(verdict.passed);
    let json = serde_json::to_string(&verdict).unwrap();
    assert!(!json.contains("subject_evidence"), "{json}");
    assert!(!json.contains("inapplicable"), "{json}");
}

// ---------------------------------------------------------------------
// Declaration validation codes
// ---------------------------------------------------------------------

#[test]
fn declaration_validation_reports_stable_codes() {
    use saiakera::planner::evidence::*;
    let cases: Vec<(Vec<SubjectDeclaration>, &str)> = vec![
        (
            vec![declaration("bad id!", &["hero"], &[])],
            INVALID_SUBJECT_ID,
        ),
        (
            vec![declaration("ok", &["bad actor!"], &[])],
            INVALID_ACTOR_ID,
        ),
        (vec![declaration("ok", &[], &[])], EMPTY_SUBJECT_GROUP),
        (
            vec![
                declaration("dup", &["hero"], &[]),
                declaration("dup", &["partner"], &[]),
            ],
            DUPLICATE_SUBJECT_ID,
        ),
        (
            vec![declaration("ok", &["hero", "hero"], &[])],
            DUPLICATE_ACTOR_IN_GROUP,
        ),
        (
            vec![declaration(
                "ok",
                &["hero"],
                &[ConstraintKind::Framing, ConstraintKind::Framing],
            )],
            DUPLICATE_CONSTRAINT,
        ),
        (
            (0..=MAX_SUBJECTS_PER_SHOT)
                .map(|i| declaration(&format!("s{i}"), &["hero"], &[]))
                .collect(),
            TOO_MANY_SUBJECTS,
        ),
        (
            vec![declaration(
                "ok",
                &(0..=MAX_ACTORS_PER_GROUP)
                    .map(|i| format!("a{i}"))
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                &[],
            )],
            TOO_MANY_ACTORS,
        ),
    ];
    for (declarations, code) in cases {
        let error = validate_subjects(&declarations).unwrap_err();
        assert_eq!(error.code, code, "{error}");
    }
    assert!(validate_subjects(&[declaration("ok", &["hero"], &[])]).is_ok());

    let known: BTreeSet<String> = ["hero".to_string()].into_iter().collect();
    let error =
        validate_subject_actors(&[declaration("ok", &["hero", "ghost"], &[])], &known).unwrap_err();
    assert_eq!(error.code, UNKNOWN_SUBJECT_ACTOR);
    assert!(validate_subject_actors(&[declaration("ok", &["hero"], &[])], &known).is_ok());
}

// ---------------------------------------------------------------------
// Proxy vs detailed, evidence keys, film wrapper
// ---------------------------------------------------------------------

#[test]
fn representation_comparison_never_inherits_a_proxy_pass() {
    let w = windows();
    let declarations = vec![declaration("hero", &["hero"], &[])];
    let proxy_key = EvidenceKey {
        backend: "proxy-simplified".to_string(),
        asset_digest: "box:fallback".to_string(),
        camera: "cam-fp-1".to_string(),
        clock: EvidenceClock::World,
        origin: EvidenceOrigin::InternalGenerated,
    };
    let detailed_key = EvidenceKey {
        backend: "detailed".to_string(),
        asset_digest: "glb:asset-hash-9".to_string(),
        camera: "cam-fp-1".to_string(),
        clock: EvidenceClock::World,
        origin: EvidenceOrigin::InternalGenerated,
    };
    let clean_frames = vec![frame("A", 72, vec![clean("hero")])];
    let occluded_frames = vec![frame("A", 72, vec![hidden("hero")])];
    let proxy = assess_shot_evidence("A", &declarations, &clean_frames, &w, &proxy_key);
    let detailed = assess_shot_evidence("A", &declarations, &occluded_frames, &w, &detailed_key);
    assert_eq!(proxy.verdict, Verdict::Pass);
    assert_eq!(detailed.verdict, Verdict::Fail);
    assert_eq!(detailed.key.asset_digest, "glb:asset-hash-9");
    assert!(detailed.key.is_complete());

    let comparison = compare_representations(&proxy, &detailed);
    assert_eq!(comparison.verdict, Verdict::Fail);
    assert!(comparison.divergent);
    assert_eq!(comparison.subjects.len(), 1);
    assert_eq!(comparison.subjects[0].proxy, Verdict::Pass);
    assert_eq!(comparison.subjects[0].detailed, Verdict::Fail);
    assert!(comparison.subjects[0].divergent);
    assert_eq!(comparison.proxy_key.backend, "proxy-simplified");
    assert_eq!(comparison.detailed_key.backend, "detailed");

    // Detailed Unknown also stands over a proxy Pass.
    let unknown_detailed = assess_shot_evidence(
        "A",
        &declarations,
        &[frame("A", 72, vec![])],
        &w,
        &detailed_key,
    );
    let comparison = compare_representations(&proxy, &unknown_detailed);
    assert_eq!(comparison.verdict, Verdict::Unknown);
    assert!(comparison.divergent);

    // Agreement: same verdict on both sides is not divergent.
    let detailed_clean = assess_shot_evidence("A", &declarations, &clean_frames, &w, &detailed_key);
    let comparison = compare_representations(&proxy, &detailed_clean);
    assert_eq!(comparison.verdict, Verdict::Pass);
    assert!(!comparison.divergent);
}

#[test]
fn film_wrapper_resolves_the_declared_clock_per_shot() {
    let rules = FilmRules {
        clock: saiakera::film::Clock::World,
        keep_hidden_until: 24,
        max_visible_before_pct: 5,
        show_from: 72,
        min_visible_pct: 90,
        min_screen_pct: 3,
        note: None,
    };
    let declarations = vec![
        (
            saiakera::film::ShotId::from("A"),
            vec![declaration("cast", &["hero", "partner"], &[])],
        ),
        (
            saiakera::film::ShotId::from("B"),
            vec![declaration("cast", &["hero"], &[])],
        ),
    ];
    let observations = vec![
        FilmSubjectFrameObservation {
            montage: MontageFrame(0),
            shot: saiakera::film::ShotId::from("A"),
            local: LocalFrame(0),
            world: WorldFrame(0),
            observations: vec![hidden("cast")],
        },
        FilmSubjectFrameObservation {
            montage: MontageFrame(60),
            shot: saiakera::film::ShotId::from("B"),
            local: LocalFrame(0),
            world: WorldFrame(72),
            observations: vec![clean("cast")],
        },
    ];
    let evidences = assess_film_evidence(&observations, &declarations, &rules, &key("cpu"));
    assert_eq!(evidences.len(), 2);
    assert_eq!(evidences[0].shot, "A");
    // Shot A only has a hidden-world frame: reveal kinds are
    // outside their window, framing/hidden pass -> Pass.
    assert_eq!(evidences[0].verdict, Verdict::Pass, "{evidences:?}");
    assert_eq!(
        cell(&evidences[0], "cast", ConstraintKind::RevealVisibility).applicability_reason,
        OUTSIDE_WINDOW
    );
    // Shot B starts at world 72: its reveal frame is observed.
    assert_eq!(evidences[1].shot, "B");
    assert_eq!(evidences[1].verdict, Verdict::Pass, "{evidences:?}");
    assert_eq!(evidences[1].key.clock, EvidenceClock::Montage);
}

// ---------------------------------------------------------------------
// SAI-121: supplied Director observations keep their provenance
// ---------------------------------------------------------------------

#[test]
fn sai121_evidence_key_origin_is_explicit_and_cpu_puerto_is_reserved() {
    // A legacy key JSON without the origin field deserializes
    // as unspecified — never guessed internal — and is not a
    // complete identity.
    let legacy: EvidenceKey = serde_json::from_str(
        r#"{"backend":"cpu-puerto","asset_digest":"rev-1","camera":"cam-a","clock":"world"}"#,
    )
    .unwrap();
    assert_eq!(legacy.origin, EvidenceOrigin::Unspecified);
    assert!(!legacy.is_complete());
    // The built-in renderer name only completes a key whose
    // origin is internal generation; supplied evidence cannot
    // borrow it.
    let mut borrowed = legacy.clone();
    borrowed.origin = EvidenceOrigin::SuppliedExternal;
    assert!(!borrowed.is_complete());
    let mut internal = legacy;
    internal.origin = EvidenceOrigin::InternalGenerated;
    assert!(internal.is_complete());
    assert_eq!(EvidenceOrigin::SuppliedExternal.name(), "supplied_external");
    assert_eq!(EvidenceOrigin::Missing.name(), "missing");
}

#[test]
fn sai121_director_supplied_observations_keep_external_origin() {
    let film: Film = serde_json::from_str(
        r#"{
          "version": 1, "film": "sai121-sdk", "fps": 24, "subject": "probe",
          "shots": [
            {"id": "A", "start": 0, "end": 60, "world_origin": 0, "camera_end_cm": 200},
            {"id": "B", "start": 60, "end": 120, "world_origin": 30, "camera_end_cm": 400,
             "subjects": [{"id": "cast", "actors": ["hero", "partner"],
                           "constraints": ["reveal_visibility"]}]}
          ],
          "rules": {"clock": "world", "keep_hidden_until": 24,
                    "max_visible_before_pct": 5, "show_from": 72,
                    "min_visible_pct": 90, "min_screen_pct": 3}
        }"#,
    )
    .unwrap();
    let supplied = |world: u32, visible_px: u32| FilmSubjectFrameObservation {
        montage: MontageFrame(102),
        shot: saiakera::film::ShotId::from("B"),
        local: LocalFrame(42),
        world: WorldFrame(world),
        observations: vec![SubjectObservation {
            subject: "cast".to_string(),
            isolated_px: 10_000,
            visible_px,
            clipped: false,
            occluders: Vec::new(),
        }],
    };
    // Valid supplied evidence reports under its external
    // origin, never as cpu-puerto.
    let report = saiakera::lab::director_report(&film, &[supplied(72, 10_000)]).unwrap();
    let evidence_b = report.evidence.iter().find(|e| e.shot == "B").unwrap();
    assert_eq!(evidence_b.key.origin, EvidenceOrigin::SuppliedExternal);
    assert_eq!(
        evidence_b.key.backend,
        saiakera::lab::DIRECTOR_SUPPLIED_BACKEND
    );
    assert_ne!(evidence_b.key.backend, "cpu-puerto");
    assert!(
        report
            .scope
            .subjects_measured_supplied
            .contains(&"B:cast".to_string())
    );
    // A stale world claim rejects instead of certifying.
    let err = saiakera::lab::director_report(&film, &[supplied(73, 10_000)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("contradicts the film shot clock"), "{err}");
    // A duplicate subject rejects instead of overwriting.
    let err = saiakera::lab::director_report(&film, &[supplied(72, 0), supplied(72, 10_000)])
        .unwrap_err()
        .to_string();
    assert!(err.contains("duplicate supplied observation"), "{err}");
}

// ---------------------------------------------------------------------
// SAI-129: impossible observation counts never pass
// ---------------------------------------------------------------------

#[test]
fn sai129_impossible_counts_cannot_pass_and_controls_keep_verdicts() {
    // The audit table at the probe threshold (min_visible 90):
    // 80/100 fails, 100/100 passes, 200/100 must not pass.
    let supplied_key = EvidenceKey {
        backend: "external".to_string(),
        asset_digest: String::new(),
        camera: "cam".to_string(),
        clock: EvidenceClock::World,
        origin: EvidenceOrigin::SuppliedExternal,
    };
    let probe_windows = EvidenceWindows {
        keep_hidden_until: 0,
        max_visible_before_pct: 0,
        show_from: 0,
        min_visible_pct: 90,
        min_screen_pct: 0,
    };
    let declarations = vec![declaration(
        "body",
        &["actor"],
        &[ConstraintKind::RevealVisibility],
    )];
    let observation = |subject: &str, isolated_px: u32, visible_px: u32| SubjectObservation {
        subject: subject.to_string(),
        isolated_px,
        visible_px,
        clipped: false,
        occluders: Vec::new(),
    };
    let assess_one = |observations: Vec<SubjectObservation>| {
        assess_shot_evidence(
            "A",
            &declarations,
            &[frame("A", 0, observations)],
            &probe_windows,
            &supplied_key,
        )
    };
    fn reveal_cell(
        evidence: &saiakera::planner::evidence::ShotEvidence,
    ) -> &saiakera::planner::evidence::ConstraintVerdict {
        cell(evidence, "body", ConstraintKind::RevealVisibility)
    }

    // Valid controls keep their existing verdicts and source.
    for (visible, verdict, reason) in [
        (80_u32, Verdict::Fail, Some("occluded")),
        (100_u32, Verdict::Pass, None),
    ] {
        let evidence = assess_one(vec![observation("body", 100, visible)]);
        assert_eq!(evidence.verdict, verdict, "visible={visible}");
        assert_eq!(reveal_cell(&evidence).reason, reason, "visible={visible}");
        assert_eq!(evidence.key, supplied_key, "visible={visible}");
    }

    // 200 visible out of 100 isolated: qualified as a failure
    // with the stable code at the frame, source preserved.
    let evidence = assess_one(vec![observation("body", 100, 200)]);
    assert_eq!(evidence.verdict, Verdict::Fail);
    assert!(!evidence.passed());
    let failed = reveal_cell(&evidence);
    assert_eq!(failed.reason, Some(IMPOSSIBLE_OBSERVATION_COUNTS));
    assert_eq!(failed.first_failure_frame, Some(0));
    assert_eq!(evidence.key, supplied_key);
    let err = validate_observation_counts(&observation("body", 100, 200)).unwrap_err();
    assert_eq!(err.code, IMPOSSIBLE_OBSERVATION_COUNTS);
    assert_eq!(err.subject.as_deref(), Some("body"));
    assert!(
        err.message
            .contains("visible_px 200 exceeds isolated_px 100"),
        "{}",
        err.message
    );

    // Every impossible row fails with the same code instead of
    // being judged (or clamped) as ordinary evidence.
    let impossible: Vec<SubjectObservation> = vec![
        observation("body", 0, 1),
        SubjectObservation {
            subject: "body".to_string(),
            isolated_px: 0,
            visible_px: 0,
            clipped: true,
            occluders: Vec::new(),
        },
        SubjectObservation {
            occluders: vec![OccluderShare {
                by: "pillar".to_string(),
                px: 0,
                depth_cm: 100,
            }],
            ..observation("body", 100, 100)
        },
        SubjectObservation {
            occluders: vec![OccluderShare {
                by: "pillar".to_string(),
                px: 50,
                depth_cm: 100,
            }],
            ..observation("body", 100, 80)
        },
    ];
    for bad in &impossible {
        let err = validate_observation_counts(bad).unwrap_err();
        assert_eq!(err.code, IMPOSSIBLE_OBSERVATION_COUNTS, "{bad:?}");
        let evidence = assess_one(vec![bad.clone()]);
        assert_eq!(evidence.verdict, Verdict::Fail, "{bad:?}");
        assert_eq!(
            reveal_cell(&evidence).reason,
            Some(IMPOSSIBLE_OBSERVATION_COUNTS),
            "{bad:?}"
        );
        assert_eq!(evidence.key, supplied_key, "{bad:?}");
    }

    // Valid accounting keeps the ordinary verdict: a full
    // occluder breakdown (shares sum to isolated - visible)
    // and a dominant-only share (less) are both consistent,
    // and a zero projection is a valid `out_of_view` fact.
    for (bad, reason) in [
        (
            SubjectObservation {
                occluders: vec![OccluderShare {
                    by: "pillar".to_string(),
                    px: 20,
                    depth_cm: 100,
                }],
                ..observation("body", 100, 80)
            },
            "occluded",
        ),
        (
            SubjectObservation {
                occluders: vec![OccluderShare {
                    by: "pillar".to_string(),
                    px: 10,
                    depth_cm: 100,
                }],
                ..observation("body", 100, 80)
            },
            "occluded",
        ),
        (observation("body", 0, 0), "out_of_view"),
    ] {
        assert!(
            validate_observation_counts(&bad).is_ok(),
            "{bad:?}: {:?}",
            validate_observation_counts(&bad)
        );
        let evidence = assess_one(vec![bad]);
        assert_eq!(evidence.verdict, Verdict::Fail);
        assert_eq!(reveal_cell(&evidence).reason, Some(reason));
    }

    // Zero evidence is inapplicable, an absent observation is
    // unknown — neither passes.
    let no_frames = assess_shot_evidence("A", &declarations, &[], &probe_windows, &supplied_key);
    assert_eq!(no_frames.verdict, Verdict::Inapplicable);
    assert!(!no_frames.passed());
    let absent = assess_one(Vec::new());
    assert_eq!(absent.verdict, Verdict::Unknown);
    assert_eq!(reveal_cell(&absent).reason, Some(MISSING_OBSERVATION));

    // An observation for an undeclared subject belongs to no
    // requested subject: it cannot substitute for the missing
    // declared one, create a verdict, or taint a valid one.
    let unknown_only = assess_one(vec![observation("ghost", 100, 100)]);
    assert_eq!(unknown_only.verdict, Verdict::Unknown);
    assert_eq!(unknown_only.subjects.len(), 1);
    assert_eq!(unknown_only.subject_verdict("ghost"), None);
    let unknown_beside_valid = assess_one(vec![
        observation("body", 100, 100),
        observation("ghost", 100, 100),
    ]);
    assert_eq!(unknown_beside_valid.verdict, Verdict::Pass);
    assert_eq!(unknown_beside_valid.subject_verdict("ghost"), None);

    // Duplicate frames are both judged (a clean first frame
    // cannot shadow a hidden duplicate), and two observations
    // for one subject inside a frame fail as a duplicate.
    let duplicate_frame = assess_shot_evidence(
        "A",
        &declarations,
        &[
            frame("A", 0, vec![observation("body", 100, 100)]),
            frame("A", 0, vec![observation("body", 100, 0)]),
        ],
        &probe_windows,
        &supplied_key,
    );
    assert_eq!(duplicate_frame.verdict, Verdict::Fail);
    assert_eq!(reveal_cell(&duplicate_frame).reason, Some("occluded"));
    let duplicate_inside = assess_one(vec![
        observation("body", 100, 100),
        observation("body", 100, 100),
    ]);
    assert_eq!(duplicate_inside.verdict, Verdict::Fail);
    assert_eq!(
        reveal_cell(&duplicate_inside).reason,
        Some(DUPLICATE_OBSERVATION)
    );
    assert_eq!(duplicate_inside.key, supplied_key);
}
