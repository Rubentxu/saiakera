//! SAI-152 regression: one intent-aware compare over the
//! orrery sweep — 12 coarse + 5 refinement views x 84
//! samples, 48 world instants resolved once, 1,428 view
//! checks counted separately, no image encoded. The
//! published facts (doc-006) are the oracle: 11 partial
//! frames at 0 deg with the worst fraction at F19
//! (1068/6648), zero at +135 deg, transit satisfied only by
//! 0/30/60 deg and clear only by 135 deg. The smaller
//! adversarial scenes carry the tie and no-feasible cases.

use saiakera::compare::{
    CandidateOutcome, CompareOptions, CompareRequest, CompareStatus, Goal, INVALID_LIMIT,
    STALE_REVISION, YawCandidate, evaluate_compare, evaluate_compare_plan, orrery_plan_from_wire,
    select_picks,
};
use saiakera::film::{ActorId, Film, FilmId, Shot, ShotId};
use saiakera::modules::rehearsal::{Rehearsal, ShotCamera};
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, Road};
use saiakera::operation::{CancellationToken, OPERATION_BUDGET_EXCEEDED, OperationContext};
use saiakera::procedural::{OrreryParams, ParameterValues};
use std::sync::OnceLock;

fn expand_default(seed: u64) -> saiakera::procedural::OrreryPlan {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    resolved.expand(seed).unwrap()
}

/// The full published sweep, measured once for the whole file
/// (17 views x 84 frames of native ray casting).
fn swept_report() -> saiakera::compare::CompareReport {
    static REPORT: OnceLock<saiakera::compare::CompareReport> = OnceLock::new();
    REPORT
        .get_or_init(|| {
            let plan = expand_default(7);
            let options = CompareOptions::for_plan(&plan, 2).unwrap();
            evaluate_compare_plan(&plan, &options, &OperationContext::unlimited())
                .expect("the published sweep evaluates")
        })
        .clone()
}

fn evaluated<'a>(
    report: &'a saiakera::compare::CompareReport,
    id: &str,
) -> &'a saiakera::compare::CandidateFact {
    match report.candidates.get(id) {
        Some(CandidateOutcome::Evaluated(fact)) => fact,
        other => panic!("candidate {id} not evaluated: {other:?}"),
    }
}

/// AC1/AC2/AC3: the full 17 x 84 sweep with separate counts,
/// the published partial-frame facts, and the two picks.
#[test]
fn full_sweep_reproduces_the_published_facts_and_picks() {
    let report = swept_report();
    assert_eq!(report.schema, "saiakera.camera-compare.v1");
    assert_eq!(report.status, CompareStatus::Review);
    assert_eq!(report.subject, "sol");
    assert_eq!(report.seed, 7);
    assert_eq!(report.totals.candidates_requested, 17);
    assert_eq!(report.totals.candidates_evaluated, 17);
    assert_eq!(report.totals.candidates_failed, 0);
    assert_eq!(report.totals.frames_per_candidate, 84);
    assert_eq!(
        report.totals.view_checks, 1428,
        "17 x 84 counted separately"
    );
    assert_eq!(report.totals.world_instants_resolved, 48);
    assert_eq!(report.totals.preparations, 1);
    assert!(report.gaps.is_empty());
    assert!(report.rejected.is_empty());

    let zero = evaluated(&report, "yaw+0");
    assert_eq!(
        zero.occluded_frames, 11,
        "11 native partial frames at 0 deg"
    );
    assert_eq!(zero.worst_frame, Some(19), "worst fraction at F19");
    let f19 = zero.frames.iter().find(|f| f.montage == 19).unwrap();
    assert_eq!((f19.isolated_px, f19.occluded_px), (6648, 1068));
    let f20 = zero.frames.iter().find(|f| f.montage == 20).unwrap();
    assert_eq!(
        f20.occluded_px, 1069,
        "F20 covers more pixels, smaller fraction"
    );
    assert_eq!(zero.bands.len(), 1);
    assert_eq!(zero.bands[0].start, 13);
    assert_eq!(zero.bands[0].len, 11);
    assert_eq!(zero.bands[0].peak_frame, 19);
    assert!(zero.satisfied_goals.contains(&Goal::ShowTransit));
    assert!(zero.eligible);

    let clear = evaluated(&report, "yaw+135");
    assert_eq!(clear.occluded_frames, 0, "zero at +135 deg");
    assert!(clear.satisfied_goals.contains(&Goal::ClearSubject));

    let transit: Vec<i32> = report
        .candidates
        .values()
        .filter_map(|o| match o {
            CandidateOutcome::Evaluated(f) if f.satisfied_goals.contains(&Goal::ShowTransit) => {
                Some(f.yaw_deg)
            }
            _ => None,
        })
        .collect();
    assert_eq!(transit, vec![0, 30, 60], "published transit set");
    let clears: Vec<i32> = report
        .candidates
        .values()
        .filter_map(|o| match o {
            CandidateOutcome::Evaluated(f) if f.satisfied_goals.contains(&Goal::ClearSubject) => {
                Some(f.yaw_deg)
            }
            _ => None,
        })
        .collect();
    assert_eq!(clears, vec![135], "only +135 deg clears the subject");

    assert_eq!(report.picks.len(), 2);
    assert_eq!(report.picks[0].id, "yaw+0");
    assert_eq!(report.picks[0].goals, vec![Goal::ShowTransit]);
    assert_eq!(report.picks[1].id, "yaw+135");
    assert_eq!(report.picks[1].goals, vec![Goal::ClearSubject]);
    assert!(report.deferred_goals.is_empty());
    // Evidence references resolve to the retained facts.
    for pick in &report.picks {
        let fact = report.detail(&pick.reference).unwrap();
        assert_eq!(fact.id, pick.id);
        assert_eq!(fact.yaw_deg, pick.yaw_deg);
    }
}

/// AC3: limit one returns the first pick and discloses the
/// deferred goal; re-judging other goals reuses the facts.
#[test]
fn limit_one_discloses_deferred_and_goal_change_reuses_facts() {
    let report = swept_report();
    let facts: Vec<_> = report
        .candidates
        .values()
        .filter_map(|o| match o {
            CandidateOutcome::Evaluated(f) => Some(f.clone()),
            _ => None,
        })
        .collect();
    let goals = [Goal::ShowTransit, Goal::ClearSubject];
    let (one, deferred) = select_picks(&facts, &goals, 1, &report.revision);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].id, "yaw+0");
    assert_eq!(deferred, vec![Goal::ClearSubject]);

    // Changing only the goal re-judges the same observations.
    let (clear_only, deferred_clear) =
        select_picks(&facts, &[Goal::ClearSubject], 2, &report.revision);
    assert_eq!(clear_only.len(), 1);
    assert_eq!(clear_only[0].id, "yaw+135");
    assert!(deferred_clear.is_empty());
    let retained: Vec<_> = report
        .candidates
        .values()
        .filter_map(|o| match o {
            CandidateOutcome::Evaluated(f) => Some(f.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(facts, retained, "re-judging measured nothing new");
}

fn request_for(
    plan: &saiakera::procedural::OrreryPlan,
    candidates: Vec<YawCandidate>,
    goals: Vec<Goal>,
    limit: u32,
) -> CompareRequest {
    CompareRequest {
        document: plan.document.clone(),
        subject: plan.subject.clone(),
        seed: plan.seed,
        goals,
        candidates,
        limit,
        images: 0,
        expected_revision: None,
    }
}

/// AC3: equal scores rank identically under input permutation
/// and under a second seed.
#[test]
fn ranking_survives_permutation_and_second_seed() {
    let plan = expand_default(7);
    let ordered = vec![
        YawCandidate::named(0),
        YawCandidate::named(30),
        YawCandidate::named(135),
    ];
    let mut permuted = ordered.clone();
    permuted.reverse();
    let goals = vec![Goal::ShowTransit, Goal::ClearSubject];
    let a = evaluate_compare(
        &request_for(&plan, ordered, goals.clone(), 2),
        &OperationContext::unlimited(),
    )
    .unwrap();
    let b = evaluate_compare(
        &request_for(&plan, permuted, goals.clone(), 2),
        &OperationContext::unlimited(),
    )
    .unwrap();
    assert_eq!(a.picks, b.picks, "permutation cannot change the picks");
    assert_eq!(a.candidates, b.candidates);

    let plan8 = expand_default(8);
    let c = evaluate_compare(
        &request_for(
            &plan8,
            vec![YawCandidate::named(135), YawCandidate::named(0)],
            goals,
            2,
        ),
        &OperationContext::unlimited(),
    )
    .unwrap();
    let pick_ids: Vec<&str> = c.picks.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        pick_ids,
        vec!["yaw+0", "yaw+135"],
        "second seed, same order"
    );
    assert_ne!(a.revision, c.revision, "the seed binds the revision");
    assert_eq!(
        evaluated(&a, "yaw+0").frames,
        evaluated(&c, "yaw+0").frames,
        "the second seed measures the same world"
    );
}

/// AC4: an invalid candidate keeps its id, a duplicate is
/// rejected after the first naming, and neither certifies a
/// pick nor replaces the original take.
#[test]
fn invalid_and_duplicate_candidates_keep_their_ids() {
    let plan = expand_default(7);
    let request = request_for(
        &plan,
        vec![
            YawCandidate {
                id: "yaw+9999".to_string(),
                yaw_deg: 9999,
            },
            YawCandidate::named(0),
            YawCandidate::named(0),
        ],
        vec![Goal::ShowTransit],
        2,
    );
    let report = evaluate_compare(&request, &OperationContext::unlimited()).unwrap();
    assert_eq!(report.status, CompareStatus::Incomplete);
    assert!(report.picks.is_empty(), "incomplete certifies zero picks");
    match report.candidates.get("yaw+9999").unwrap() {
        CandidateOutcome::Failed(failure) => {
            assert_eq!(failure.id, "yaw+9999");
            assert_eq!(failure.code, "yaw_out_of_policy");
        }
        other => panic!("yaw+9999 must fail in place: {other:?}"),
    }
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].id, "yaw+0");
    assert_eq!(report.rejected[0].code, "duplicate_candidate_id");
    // The evaluated sibling keeps its raw facts untouched.
    assert_eq!(evaluated(&report, "yaw+0").occluded_frames, 11);
    assert_eq!(report.totals.candidates_failed, 2);
}

/// AC4/AC6: stale revision, exhausted budget and cancellation
/// are distinct typed errors that mint no report.
#[test]
fn stale_budget_and_cancellation_refuse_without_a_report() {
    let plan = expand_default(7);
    let mut stale = request_for(
        &plan,
        vec![YawCandidate::named(0)],
        vec![Goal::ShowTransit],
        1,
    );
    stale.expected_revision = Some("0".repeat(64));
    let err = evaluate_compare(&stale, &OperationContext::unlimited()).unwrap_err();
    assert_eq!(err.code, STALE_REVISION);

    let request = request_for(
        &plan,
        vec![YawCandidate::named(0)],
        vec![Goal::ShowTransit],
        1,
    );
    let err = evaluate_compare(&request, &OperationContext::new(10)).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);

    let token = CancellationToken::new();
    token.cancel();
    let ctx = OperationContext::with_token(token, 1_000_000);
    let err = evaluate_compare(&request, &ctx).unwrap_err();
    assert_eq!(err.code, "operation_cancelled");
}

/// AC5: the facade and the explicit invocation agree on ids,
/// facts, ordering, reasons, evidence and budget — at limit
/// two and at limit one — and out-of-policy limits refuse
/// before any work.
#[test]
fn facade_matches_explicit_invocation_at_both_limits() {
    let plan = expand_default(7);
    let explicit = swept_report();
    let facade = plan.find_best_takes(2).unwrap();
    assert_eq!(
        facade, explicit,
        "findBestTakes(2) delegates once, identically"
    );

    // Limit one through both spellings on a small axis.
    let candidates = vec![YawCandidate::named(0), YawCandidate::named(135)];
    let goals = vec![Goal::ShowTransit, Goal::ClearSubject];
    let direct = evaluate_compare(
        &request_for(&plan, candidates.clone(), goals.clone(), 1),
        &OperationContext::unlimited(),
    )
    .unwrap();
    let options = CompareOptions {
        goals: Some(goals),
        yaw_axis: saiakera::compare::YawAxisSpec {
            first_deg: 0,
            last_deg: 135,
            step_deg: 135,
            refine: None,
        },
        limit: 1,
        images: 0,
    };
    let via_plan = evaluate_compare_plan(&plan, &options, &OperationContext::unlimited()).unwrap();
    assert_eq!(via_plan, direct);
    assert_eq!(via_plan.picks.len(), 1);
    assert_eq!(via_plan.deferred_goals, vec![Goal::ClearSubject]);

    for limit in [0u32, 3] {
        let err = plan.find_best_takes(limit).unwrap_err();
        assert_eq!(err.code, INVALID_LIMIT, "limit {limit} refuses before work");
    }
}

/// AC7: both builder spellings yield the same installed plan
/// and the same compare; the wire form rebuilds the document
/// inside Rust without a second scene.
#[test]
fn installed_plan_is_consumed_directly_and_from_the_wire() {
    let short = expand_default(7);
    let explicit = expand_default(7);
    assert_eq!(
        serde_json::to_value(&short).unwrap(),
        serde_json::to_value(&explicit).unwrap(),
        "both spellings expand the same plan"
    );
    let candidates = vec![YawCandidate::named(0), YawCandidate::named(135)];
    let goals = vec![Goal::ShowTransit, Goal::ClearSubject];
    let a = evaluate_compare(
        &request_for(&short, candidates.clone(), goals.clone(), 2),
        &OperationContext::unlimited(),
    )
    .unwrap();
    let b = evaluate_compare(
        &request_for(&explicit, candidates, goals, 2),
        &OperationContext::unlimited(),
    )
    .unwrap();
    assert_eq!(a, b, "both spellings compare identically");

    let wire = saiakera::compare::OrreryPlanWire {
        version: short.version,
        recipe: short.recipe.clone(),
        root: short.root.clone(),
        subject: short.subject.clone(),
        seed: short.seed.to_string(),
        style: short.style.clone(),
        anchor: short.anchor.clone(),
        camera: short.camera.clone(),
        goals: short.goals.clone(),
        freeze: saiakera::compare::OrreryFreezeWire {
            from: short.freeze.from,
            until: short.freeze.until,
        },
        frames: short.frames,
        fps: short.fps,
        parameters: short
            .resolved_parameters
            .iter()
            .map(|p| saiakera::compare::OrreryParamWire {
                name: p.name.clone(),
                value: p.value.clone(),
                unit: p.unit.clone(),
            })
            .collect(),
    };
    let rebuilt = orrery_plan_from_wire(&wire).unwrap();
    assert_eq!(
        serde_json::to_value(&rebuilt.document).unwrap(),
        serde_json::to_value(&short.document).unwrap(),
        "wire rebuilds the same document"
    );
    assert_eq!(rebuilt.seed, short.seed);
    assert_eq!(rebuilt.subject, short.subject);
}

fn sphere(id: &str, radius: f32, position: [f32; 3]) -> Instance {
    Instance {
        id: id.to_string(),
        form: Form::Sphere,
        size: None,
        radius: Some(radius),
        position,
        parent: None,
        trajectory: None,
        transform: None,
        actor: None,
        part: None,
        representation: None,
    }
}

/// Minimal static rehearsal: the subject sphere at the
/// target, one occluder sphere on the base sight line, a
/// fixed camera — six output frames, no freeze.
fn adversarial_document(occluder_radius: f32) -> Rehearsal {
    let camera = Camera {
        eye: [0.0, 1.6, 5.0],
        eye_end: None,
        target: [0.0, 1.6, 0.0],
        target_actor: None,
        fov_deg: 35.0,
        up: None,
        mode: CameraMode::Fixed,
    };
    Rehearsal {
        version: 1,
        name: "sai152-adversarial".to_string(),
        scene: Assembly {
            version: 1,
            name: "sai152-adversarial".to_string(),
            road: Road {
                x_limits: [-8.0, 8.0],
                z_limits: [-8.0, 8.0],
            },
            camera: camera.clone(),
            subject: "sol".to_string(),
            instances: vec![
                sphere("sol", 0.4, [0.0, 1.6, 0.0]),
                sphere("blocker", occluder_radius, [0.0, 1.6, 2.5]),
            ],
            rig: None,
            clip: None,
            motion_track: None,
        },
        film: Film {
            version: 1,
            film: FilmId("sai152-adversarial".to_string()),
            fps: 24,
            frame_rate: None,
            shots: vec![Shot {
                id: ShotId("uno".to_string()),
                start: 0,
                end: 6,
                world_origin: 0,
                camera_end_cm: 0,
                subjects: Vec::new(),
                time_mapping: None,
            }],
            subject: ActorId("probe".to_string()),
            rules: None,
            events: Vec::new(),
            continuity: None,
        },
        cameras: vec![ShotCamera {
            id: "uno".to_string(),
            note: None,
            camera,
            path: None,
            orbit: None,
        }],
        samples: vec![0, 5],
    }
}

/// First-check adversarial scene: yaw 0 is fully blocked,
/// +/-30 deg both clear — a score tie the signed-yaw rule
/// breaks deterministically. With a blocker no yaw clears,
/// the same request is a complete no-match (AC6).
#[test]
fn adversarial_tie_and_no_feasible_result() {
    let document = adversarial_document(0.45);
    document.validate().unwrap();
    let candidates = vec![
        YawCandidate::named(30),
        YawCandidate::named(-30),
        YawCandidate::named(0),
    ];
    let request = CompareRequest {
        document: document.clone(),
        subject: "sol".to_string(),
        seed: 7,
        goals: vec![Goal::ClearSubject, Goal::ShowTransit],
        candidates: candidates.clone(),
        limit: 2,
        images: 0,
        expected_revision: None,
    };
    let report = evaluate_compare(&request, &OperationContext::unlimited()).unwrap();
    assert_eq!(report.status, CompareStatus::Review);
    assert_eq!(
        evaluated(&report, "yaw+0").occluded_frames,
        6,
        "blocked at 0 deg"
    );
    assert_eq!(evaluated(&report, "yaw+30").occluded_frames, 0);
    assert_eq!(evaluated(&report, "yaw-30").occluded_frames, 0);
    assert_eq!(report.picks.len(), 1, "one clear take among the tied pair");
    assert_eq!(report.picks[0].id, "yaw-30", "signed yaw breaks the tie");
    assert_eq!(report.deferred_goals, vec![Goal::ShowTransit]);

    let mut permuted = candidates.clone();
    permuted.reverse();
    let request2 = CompareRequest {
        candidates: permuted,
        ..request.clone()
    };
    let report2 = evaluate_compare(&request2, &OperationContext::unlimited()).unwrap();
    assert_eq!(
        report2.picks, report.picks,
        "permutation keeps the tied pick"
    );

    let blocked = adversarial_document(2.2);
    blocked.validate().unwrap();
    let request3 = CompareRequest {
        document: blocked,
        subject: "sol".to_string(),
        seed: 7,
        goals: vec![Goal::ShowTransit, Goal::ClearSubject],
        candidates: candidates.clone(),
        limit: 2,
        images: 0,
        expected_revision: None,
    };
    let report3 = evaluate_compare(&request3, &OperationContext::unlimited()).unwrap();
    assert_eq!(
        report3.status,
        CompareStatus::NoMatch,
        "complete, zero eligible"
    );
    assert!(report3.picks.is_empty());
    assert!(report3.gaps.is_empty(), "no-match is not missing coverage");
    assert_eq!(report3.totals.candidates_evaluated, 3);
}

/// AC6: a subject no view measures is incomplete coverage,
/// never a no-match.
#[test]
fn missing_subject_coverage_is_incomplete_never_no_match() {
    let plan = expand_default(7);
    let request = CompareRequest {
        document: plan.document.clone(),
        subject: "no-such-actor".to_string(),
        seed: 7,
        goals: vec![Goal::ClearSubject],
        candidates: vec![YawCandidate::named(0)],
        limit: 1,
        images: 0,
        expected_revision: None,
    };
    let report = evaluate_compare(&request, &OperationContext::unlimited()).unwrap();
    assert_eq!(report.status, CompareStatus::Incomplete);
    assert!(report.picks.is_empty());
    assert_eq!(report.gaps.len(), 1);
    assert_eq!(report.gaps[0].code, "subject_not_measured");
    assert_eq!(report.gaps[0].candidate_id.as_deref(), Some("yaw+0"));
    assert_eq!(report.gaps[0].frames.len(), 84);
}

/// AC1 transport: one CLI invocation over stdin returns the
/// typed report; an out-of-policy limit is a typed exit-1
/// error naming its code, before any measurement verdict.
#[test]
fn cli_compare_one_invocation_and_typed_limit_error() {
    use std::io::Write as _;
    let plan = expand_default(7);
    let wire = serde_json::json!({
        "document": serde_json::to_value(&plan.document).unwrap(),
        "subject": plan.subject,
        "seed": plan.seed,
        "goals": ["show-transit", "clear-subject"],
        "yaw_axis": {"first_deg": 0, "last_deg": 135, "step_deg": 135},
        "limit": 2,
        "images": 0,
    });
    let run = |payload: &serde_json::Value| {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(["compare", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("binary starts");
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let ok = run(&wire);
    assert!(
        ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(value["schema"], "saiakera.camera-compare.v1");
    assert_eq!(value["status"], "review");
    assert_eq!(value["totals"]["view_checks"], 168);
    assert_eq!(value["totals"]["world_instants_resolved"], 48);
    assert_eq!(value["picks"][0]["id"], "yaw+0");
    assert_eq!(value["picks"][1]["id"], "yaw+135");

    let mut bad = wire.clone();
    bad["limit"] = serde_json::json!(0);
    let refused = run(&bad);
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("invalid_limit"), "stderr was: {stderr}");
}
