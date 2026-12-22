//! SAI-187 runnable example: resolve the named
//! `face-focus` preset from the SDK, reject a missing
//! anchor typed, and evaluate the portable measurement
//! over synthetic two-target fixtures (24 labelled
//! samples per preset), printing the bounded recipe
//! result as JSON. No device is claimed: the GPU half is
//! the spike `focus` mode and reports separately; no
//! transport is exposed by this task.
//!
//! ```text
//! cargo run --release --locked --example sai187_focus
//! ```
//!
//! Exit 0 only when the fixture evidence reverses by at
//! least the declared minimum, bloom changes the bright
//! region with its disabled baseline preserved, final
//! face coverage is measurable without review, the
//! settings edit is reversible, and the evaluation
//! creates zero new simulation steps.

use saiakera::focus::{
    FIXTURE_BRIGHT_ID, FIXTURE_FACE_ID, FIXTURE_FAR_ID, FIXTURE_NEAR_ID, FocusTargetIds,
    SampleMeasure, bevy_spike_capabilities, face_focus_settings, far_focus_settings,
    evaluate_focus_measurements, measure_sample, resolve_focus_job, two_target_fixture,
};
use std::process::ExitCode;

fn fixture_ids() -> FocusTargetIds {
    FocusTargetIds {
        near_id: FIXTURE_NEAR_ID,
        far_id: FIXTURE_FAR_ID,
        face_id: FIXTURE_FACE_ID,
        bright_id: FIXTURE_BRIGHT_ID,
    }
}

fn slice(near_blur: u32, far_blur: u32, halo: bool) -> Vec<SampleMeasure> {
    (0..24)
        .map(|i| {
            let frame = two_target_fixture(288, 162, near_blur, far_blur, halo);
            measure_sample(format!("sample-{i}"), &frame, fixture_ids()).unwrap()
        })
        .collect()
}

fn main() -> ExitCode {
    let settings = face_focus_settings();
    let anchors = vec![("face".to_string(), [0.0, 1.55, 0.3])];
    let capabilities = bevy_spike_capabilities();

    // AC1 negative control, reported in-band: a missing
    // anchor rejects typed before any job exists.
    let missing_anchor = resolve_focus_job(&settings, &[], &capabilities)
        .unwrap_err()
        .code
        .to_string();

    let near_preset = slice(0, 6, true);
    let far_preset = slice(6, 0, true);
    let bloom_off = slice(0, 6, false);
    let baseline = slice(0, 6, false);
    let steps_before = 187_000u64;
    let (result, evidence, _job) = match evaluate_focus_measurements(
        &settings,
        &anchors,
        &capabilities,
        &["dof", "bloom_hdr", "motion_blur", "grade"],
        &near_preset,
        &far_preset,
        &bloom_off,
        &baseline,
        steps_before,
    ) {
        Ok(triple) => triple,
        Err(error) => {
            eprintln!("sai187_focus: evaluation failed: {error}");
            return ExitCode::FAILURE;
        }
    };

    // Reversible edit (AC4): aperture rotates the
    // fingerprint; restoring it restores it exactly.
    let original_fp = settings.fingerprint();
    let mut edited = settings.clone();
    edited.aperture_f_stops = 4.0;
    let edited_rotates = edited.fingerprint() != original_fp;
    edited.aperture_f_stops = settings.aperture_f_stops;
    let edit_restores = edited.fingerprint() == original_fp;
    let far_differs = far_focus_settings(&settings, 13.5).fingerprint() != original_fp;

    let ok = evidence.reversal
        && evidence.bloom_changes_bright_region
        && evidence.bloom_disabled_preserves_baseline
        && !evidence.requires_review
        && evidence.first_affected_frame.as_deref() == Some("sample-0")
        && result.simulation_steps_delta == 0
        && result.device_run.status == "not_run"
        && !result.device_run.transport_exposed
        && missing_anchor == "missing_anchor"
        && edited_rotates
        && edit_restores
        && far_differs;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "saiakera.focus-example.v1",
            "evidence_source": "synthetic_fixture_portable (device run: spike focus mode, reported separately)",
            "preset": {
                "preset_id": settings.preset_id,
                "anchor_id": settings.anchor_id,
                "world_units": settings.world_units,
                "colour_space": settings.colour_space,
                "aperture_f_stops": settings.aperture_f_stops,
                "exposure_ev": settings.exposure_ev,
                "bloom_threshold": settings.bloom_threshold,
                "bloom_intensity": settings.bloom_intensity,
                "motion_blur_shutter_angle": settings.motion_blur_shutter_angle,
                "temporal_warmup_frames": settings.temporal_warmup_frames,
                "settings_fingerprint_prefix": &original_fp[..16],
            },
            "missing_anchor_rejection": missing_anchor,
            "edit_rotates_fingerprint": edited_rotates,
            "edit_restores_fingerprint": edit_restores,
            "far_preset_differs": far_differs,
            "recipe": serde_json::to_value(&result).unwrap_or(serde_json::Value::Null),
            "verdict": if ok { "pass" } else { "fail" },
        }))
        .unwrap()
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
