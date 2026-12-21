//! SAI-152 example: two camera alternatives for the orrery
//! shot from one intent-aware compare request. With no
//! arguments it runs the published 17-view sweep through the
//! `findBestTakes` facade; with degree arguments it measures
//! only those yaws (for example `0 135`):
//!
//! `cargo run --release --locked --example sai152_compare`
//! `cargo run --release --locked --example sai152_compare -- 0 135`

use saiakera::compare::{
    CandidateOutcome, CompareRequest, CompareStatus, Goal, YawCandidate, evaluate_compare,
};
use saiakera::operation::OperationContext;
use saiakera::procedural::{OrreryParams, ParameterValues};
use std::time::Instant;

fn main() {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).expect("orrery defaults resolve");
    let plan = resolved.expand(7).expect("orrery plan expands");

    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = Instant::now();
    let report = if args.is_empty() {
        plan.find_best_takes(2).expect("compare evaluates")
    } else {
        let candidates: Vec<YawCandidate> = args
            .iter()
            .map(|arg| YawCandidate::named(arg.parse::<i32>().expect("yaw degrees are integers")))
            .collect();
        let request = CompareRequest {
            document: plan.document.clone(),
            subject: plan.subject.clone(),
            seed: plan.seed,
            goals: vec![Goal::ShowTransit, Goal::ClearSubject],
            candidates,
            limit: 2,
            images: 0,
            expected_revision: None,
        };
        evaluate_compare(&request, &OperationContext::unlimited()).expect("compare evaluates")
    };
    let elapsed_ms = started.elapsed().as_millis();

    println!(
        "status={:?} revision={} subject={} seed={} elapsed_ms={elapsed_ms}",
        report.status, report.revision, report.subject, report.seed
    );
    println!(
        "totals requested={} evaluated={} failed={} frames={} view_checks={} worlds={} preparations={}",
        report.totals.candidates_requested,
        report.totals.candidates_evaluated,
        report.totals.candidates_failed,
        report.totals.frames_per_candidate,
        report.totals.view_checks,
        report.totals.world_instants_resolved,
        report.totals.preparations,
    );
    for pick in &report.picks {
        println!(
            "pick {} yaw={} goals={:?} worst_frame={:?} worst_fraction={:.6} ref={}",
            pick.id,
            pick.yaw_deg,
            pick.goals
                .iter()
                .map(|g| g.word())
                .collect::<Vec<_>>()
                .join(","),
            pick.worst_frame,
            pick.worst_fraction,
            pick.reference,
        );
    }
    if !report.deferred_goals.is_empty() {
        println!(
            "deferred={}",
            report
                .deferred_goals
                .iter()
                .map(|g| g.word())
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    for (id, outcome) in &report.candidates {
        match outcome {
            CandidateOutcome::Evaluated(fact) => {
                println!(
                    "candidate {id} yaw={} occluded_frames={} measured={} clipped={:?} worst_frame={:?} worst_fraction={:.6} bands={} satisfied={:?} eligible={}",
                    fact.yaw_deg,
                    fact.occluded_frames,
                    fact.measured_frames,
                    fact.clipped_frames,
                    fact.worst_frame,
                    fact.worst_fraction,
                    fact.bands.len(),
                    fact.satisfied_goals
                        .iter()
                        .map(|g| g.word())
                        .collect::<Vec<_>>(),
                    fact.eligible,
                );
                if fact.yaw_deg == 0 {
                    for frame in fact.frames.iter().filter(|f| f.occluded_px > 0) {
                        println!(
                            "  yaw+0 frame {} world {} isolated {} occluded {} fraction {:.6}",
                            frame.montage,
                            frame.world,
                            frame.isolated_px,
                            frame.occluded_px,
                            frame.covered_fraction().unwrap_or(0.0),
                        );
                    }
                }
            }
            CandidateOutcome::Failed(failure) => {
                println!(
                    "candidate {id} failed {}: {}",
                    failure.code, failure.message
                );
            }
        }
    }
    for gap in &report.gaps {
        println!(
            "gap {} candidate={:?} frames={:?}: {} next: {}",
            gap.code, gap.candidate_id, gap.frames, gap.message, gap.next_step
        );
    }
    if args.is_empty() {
        assert_eq!(
            report.status,
            CompareStatus::Review,
            "the reference sweep reviews two takes"
        );
    }
}
