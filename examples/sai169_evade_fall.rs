//! SAI-169 runnable example: brief call -> plan -> resolve
//! once -> evaluate against the descriptor's declared
//! tolerances, printing per-constraint evidence. No frames
//! are drawn beyond the visibility raster measure inside
//! the evaluation.
//!
//! ```text
//! cargo run --release --locked --example sai169_evade_fall
//! cargo run --release --locked --example sai169_evade_fall -- \
//!   --write-descriptor tests/fixtures/sai169/descriptor.json \
//!   --write-clip standard/actions/evade-and-fall.json \
//!   --write-film-root tests/fixtures/sai169/film-root.json
//! ```
//!
//! Exit 0 only when every expanded constraint passes; the
//! directed fallback (no Rapier in this build) is reported
//! as such and never as a simulation.

use saiakera::motion::bake::BakeLimits;
use saiakera::motion::evade_fall::{
    EvadeFallIntent, FilmCameraVariant, direct_evade_fall, evade_fall_descriptor,
    evaluate_evade_fall, resolve_evade_fall,
};
use std::process::ExitCode;

fn write_text(path: &str, text: &str) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::write(path, text)?;
    println!("wrote {path}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut intent = EvadeFallIntent::brief();
    let mut write_descriptor: Option<String> = None;
    let mut write_clip: Option<String> = None;
    let mut write_film_root: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--write-descriptor" if i + 1 < args.len() => {
                write_descriptor = Some(args[i + 1].clone());
                i += 2;
            }
            "--write-clip" if i + 1 < args.len() => {
                write_clip = Some(args[i + 1].clone());
                i += 2;
            }
            "--write-film-root" if i + 1 < args.len() => {
                write_film_root = Some(args[i + 1].clone());
                i += 2;
            }
            "--impact" if i + 1 < args.len() => {
                intent.impact_world_frame = args[i + 1].parse().unwrap_or(48);
                i += 2;
            }
            "--height" if i + 1 < args.len() => {
                intent.actor_height_m = args[i + 1].parse().unwrap_or(1.82);
                i += 2;
            }
            other => {
                eprintln!("sai169_evade_fall: unknown or incomplete argument `{other}`");
                eprintln!(
                    "usage: sai169_evade_fall [--impact N] [--height M] [--write-descriptor PATH] [--write-clip PATH] [--write-film-root PATH]"
                );
                return ExitCode::from(2);
            }
        }
    }

    let plan = match direct_evade_fall(intent, "sai169-example") {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("sai169_evade_fall: {error}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = match resolve_evade_fall(&plan, &BakeLimits::default()) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("sai169_evade_fall: resolve failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let rehearsal = match plan.rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit) {
        Ok(r) => r,
        Err(error) => {
            eprintln!("sai169_evade_fall: film root failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let evaluation = match evaluate_evade_fall(&plan, &outcome, &rehearsal) {
        Ok(ev) => ev,
        Err(error) => {
            eprintln!("sai169_evade_fall: evaluation failed: {error}");
            return ExitCode::FAILURE;
        }
    };

    println!(
        "evade-fall source={} simulation={} steps={} digest={} samples={}",
        evaluation.source.name(),
        outcome.is_simulation(),
        outcome.steps_taken(),
        &outcome.track.input_digest()[..16],
        outcome.track.sample_count()
    );
    for check in &evaluation.checks {
        println!(
            "constraint {} status={:?} worst={:?} threshold={:?} detail={}",
            check.name, check.status, check.worst, check.threshold, check.detail
        );
    }
    for beat in &evaluation.beats {
        println!(
            "beat {} world={} pelvis=[{:.3},{:.3},{:.3}] waist_deg={:.1} foot_l={:.4} foot_r={:.4} seg_err={:.2e}",
            beat.name,
            beat.world,
            beat.pelvis[0],
            beat.pelvis[1],
            beat.pelvis[2],
            beat.waist_deg,
            beat.foot_l_clearance_m,
            beat.foot_r_clearance_m,
            beat.segment_error_m
        );
    }
    {
        use saiakera::modules::rehearsal::PreparedRehearsal;
        let sampler = PreparedRehearsal::new(&rehearsal);
        for local in [36_u32, 60, 84] {
            let s = sampler.sample(local).expect("sample");
            let knee = s.transforms.get("lur-shin-l").map(|t| t.world);
            let hand = s.transforms.get("lur-fore-l").map(|t| t.world);
            println!(
                "pose local={local} world={} knee_l={knee:?} fore_l={hand:?} pose_digest={}",
                s.world_frame,
                &s.pose_digest[..12]
            );
        }
    }
    println!(
        "measures penetration={:.4} segment={:.2e} pose_step={:.4} joint_excess={:.4} drift={:.4} final_speed={:.4}",
        evaluation.max_penetration_m,
        evaluation.max_segment_error_m,
        evaluation.max_pose_step_m,
        evaluation.max_joint_excess_rad,
        evaluation.last12_pelvis_drift_m,
        evaluation.final_max_speed_mps
    );
    println!(
        "clock pairs={} distinct_worlds={} hold={} first_resumed={} first_new={} consecutive_readings={}",
        evaluation.time_pairs.len(),
        evaluation.distinct_worlds,
        evaluation.hold_local_frames,
        evaluation.first_resumed_local,
        evaluation.first_new_world_local,
        evaluation.consecutive_dodge_readings
    );
    println!(
        "camera max_step={:.4} span_deg={:.2} impact_gap={:?} projectile_head_gap={:?}",
        evaluation.camera_max_step_m,
        evaluation.camera_span_deg,
        evaluation.impact_gap_m,
        evaluation.projectile_head_gap_m
    );

    let mut failed = false;
    if let Some(path) = &write_descriptor {
        let text =
            serde_json::to_string_pretty(&evade_fall_descriptor()).expect("descriptor serializes");
        if write_text(path, &format!("{text}\n")).is_err() {
            failed = true;
        }
    }
    if let Some(path) = &write_clip {
        match plan.directed_clip() {
            Ok(clip) => {
                let text = serde_json::to_string_pretty(&clip).expect("clip serializes");
                if write_text(path, &format!("{text}\n")).is_err() {
                    failed = true;
                }
            }
            Err(error) => {
                eprintln!("sai169_evade_fall: clip failed: {error}");
                failed = true;
            }
        }
    }
    if let Some(path) = &write_film_root {
        match plan.film_root(&outcome.track, FilmCameraVariant::BulletTimeOrbit) {
            Ok(doc) => {
                let text = serde_json::to_string_pretty(&doc).expect("film root serializes");
                if write_text(path, &format!("{text}\n")).is_err() {
                    failed = true;
                }
            }
            Err(error) => {
                eprintln!("sai169_evade_fall: film root failed: {error}");
                failed = true;
            }
        }
    }
    if failed || !evaluation.all_pass() {
        println!("evade-fall verdict=FAIL");
        return ExitCode::FAILURE;
    }
    println!("evade-fall verdict=PASS");
    ExitCode::SUCCESS
}
