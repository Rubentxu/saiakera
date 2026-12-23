//! SAI-187 regression: the typed face-focus night preset
//! resolved from the SDK before any job, with portable
//! sharpness/halo/coverage measurement over measured
//! frames.
//!
//! AC1: the named `face-focus` preset resolves its anchor,
//! explicit metres, aperture, colour space, exposure and
//! bloom threshold; a missing anchor, an out-of-range
//! setting or an unadvertised capability rejects typed
//! before any job exists, and unsupported requests
//! (custom shader text, particle emission) reject typed.
//! AC2 (portable half): the two-target fixture reverses
//! relative sharpness by at least the declared minimum
//! under near/far blur, bloom grows the bright halo, and
//! a disabled bloom pass leaves the plan and preserves
//! the baseline halo exactly. The 24-sample device run
//! over one recorded motion is the spike `focus` mode,
//! reported separately and never inferred from this file.
//! AC3 (portable half): the temporal policy (warm-up per
//! history boundary) is declared in settings/descriptor;
//! the cut/seek device segment proves no stale history.
//! AC4: pre-effect and final face coverage stay separate,
//! the first affected frame returns by reference,
//! certification is declined, unmeasurable final coverage
//! requires explicit review, and settings edits are
//! reversible with zero new simulation steps.
//! SAI-208: the verified custom headless gather and the
//! unsupported builtin native depth mapping project as
//! two separate capability verdicts — sampled outcomes
//! replayed offline, unsampled modes preserved NOT_RUN,
//! and both motion-gate decisions (0.98 previous /
//! 0.99 current) reported on the same measurement.

use saiakera::focus::{
    CAPABILITY_BUILTIN_DOF_DEPTH_MAPPING, CAPABILITY_CUSTOM_DOF_GATHER, CAPABILITY_VERDICT_BLOCKED,
    CAPABILITY_VERDICT_NOT_RUN, CAPABILITY_VERDICT_PASS, CERTIFICATION_DECLINED,
    DEVICE_CAPABILITY_MISSING, DOF_PASS_BUILTIN_GAUSSIAN, DOF_PASS_CUSTOM_GATHER,
    FIXTURE_BRIGHT_ID, FIXTURE_FACE_ID, FIXTURE_FAR_ID, FIXTURE_NEAR_ID, FocusDeviceCapabilities,
    FocusSettings, FocusTargetIds, INVALID_APERTURE, MISSING_ANCHOR, MOTION_GATE_THRESHOLD_CURRENT,
    MOTION_GATE_THRESHOLD_PREVIOUS, MOTION_GATE_VERSION, SampleMeasure, UNKNOWN_FOCUS_PRESET,
    UNSUPPORTED_COLOUR_SPACE, UNSUPPORTED_SETTING, UNSUPPORTED_WORLD_UNITS,
    bevy_spike_capabilities, check_capability_request, compare_focus_evidence,
    evaluate_focus_measurements, face_coverage, face_focus_settings, far_focus_settings,
    focus_descriptor, focus_motion_gate_decisions, measure_sample, named_focus_settings, pass_plan,
    project_dof_capability_verdicts, resolve_focus_job, two_target_fixture,
};

fn anchors() -> Vec<(String, [f32; 3])> {
    vec![("face".to_string(), [0.0, 1.55, 0.3])]
}

fn fixture_ids() -> FocusTargetIds {
    FocusTargetIds {
        near_id: FIXTURE_NEAR_ID,
        far_id: FIXTURE_FAR_ID,
        face_id: FIXTURE_FACE_ID,
        bright_id: FIXTURE_BRIGHT_ID,
    }
}

fn slice(label_prefix: &str, near_blur: u32, far_blur: u32, halo: bool) -> Vec<SampleMeasure> {
    (0..24)
        .map(|i| {
            let frame = two_target_fixture(288, 162, near_blur, far_blur, halo);
            measure_sample(format!("{label_prefix}-{i}"), &frame, fixture_ids()).unwrap()
        })
        .collect()
}

#[test]
fn sai187_named_preset_resolves_and_rejections_are_typed_before_any_job() {
    let settings = named_focus_settings("face-focus").unwrap();
    assert_eq!(settings.anchor_id.as_deref(), Some("face"));
    assert_eq!(settings.world_units, "m");
    assert_eq!(settings.colour_space, "srgb");
    assert!(settings.aperture_f_stops >= 1.0 && settings.aperture_f_stops <= 16.0);
    assert_eq!(settings.exposure_ev, 0.0);
    assert!(settings.bloom_threshold > 0.0);
    assert_eq!(
        focus_descriptor().min_sharpness_reversal_ratio,
        saiakera::focus::MIN_SHARPNESS_REVERSAL_RATIO
    );

    // Resolves against the declared anchor + device caps.
    let job = resolve_focus_job(&settings, &anchors(), &bevy_spike_capabilities()).unwrap();
    assert_eq!(job.anchor_id.as_deref(), Some("face"));
    let d = job.focal_distance_m([0.0, 1.7, 5.3]).unwrap();
    assert!(d > 4.9 && d < 5.1, "anchor focal distance {d} m");

    // Missing anchor: typed, before any job.
    assert_eq!(
        resolve_focus_job(&settings, &[], &bevy_spike_capabilities())
            .unwrap_err()
            .code,
        MISSING_ANCHOR
    );
    // No-device declaration: typed capability absence.
    assert_eq!(
        resolve_focus_job(&settings, &anchors(), &FocusDeviceCapabilities::default())
            .unwrap_err()
            .code,
        DEVICE_CAPABILITY_MISSING
    );
    // Out-of-range aperture and unsupported declarations.
    let mut bad = settings.clone();
    bad.aperture_f_stops = 32.0;
    assert_eq!(bad.validate().unwrap_err().code, INVALID_APERTURE);
    let mut bad = settings.clone();
    bad.world_units = "centimetres".to_string();
    assert_eq!(bad.validate().unwrap_err().code, UNSUPPORTED_WORLD_UNITS);
    let mut bad = settings.clone();
    bad.colour_space = "display-p3".to_string();
    assert_eq!(bad.validate().unwrap_err().code, UNSUPPORTED_COLOUR_SPACE);
    assert_eq!(
        named_focus_settings("golden-hour").unwrap_err().code,
        UNKNOWN_FOCUS_PRESET
    );
    // Unsupported requests reject typed, never silently.
    assert_eq!(
        check_capability_request(&["particle_emission"]).unwrap_err().code,
        UNSUPPORTED_SETTING
    );
    assert_eq!(
        check_capability_request(&["custom_shader"]).unwrap_err().code,
        UNSUPPORTED_SETTING
    );
    assert!(check_capability_request(&["dof", "bloom_hdr", "motion_blur", "grade"]).is_ok());
    // Typed settings JSON refuses unknown fields (shader text).
    let json = serde_json::to_string(&settings).unwrap();
    let with_shader = json.replace(
        "\"preset_id\"",
        "\"shader_text\":\"void main() {}\",\"preset_id\"",
    );
    let parsed: Result<FocusSettings, _> = serde_json::from_str(&with_shader);
    assert!(parsed.is_err(), "shader_text field must reject: {with_shader}");
}

#[test]
fn sai187_fixture_reversal_bloom_and_disabled_baseline() {
    let near_preset = slice("sample", 0, 6, true);
    let far_preset = slice("sample", 6, 0, true);
    let bloom_off = slice("sample", 0, 6, false);
    let baseline = slice("sample", 0, 6, false);
    assert_eq!(near_preset.len(), 24);
    let cmp = compare_focus_evidence(&near_preset, &far_preset, &bloom_off, &baseline).unwrap();
    assert!(
        cmp.reversal,
        "reversal by declared minimum 1.25: near_preset near={:?} far={:?} far_preset near={:?} far={:?}",
        cmp.near_preset_near_sharpness,
        cmp.near_preset_far_sharpness,
        cmp.far_preset_near_sharpness,
        cmp.far_preset_far_sharpness
    );
    assert!(cmp.bloom_changes_bright_region, "bloom grows halo");
    assert!(
        cmp.bloom_disabled_preserves_baseline,
        "disabled pass preserves baseline"
    );
    assert_eq!(cmp.first_affected_frame.as_deref(), Some("sample-0"));

    // Disabling bloom removes its pass and buffer.
    let mut off = face_focus_settings();
    off.bloom_intensity = 0.0;
    let plan = pass_plan(&off);
    assert!(!plan.passes.iter().any(|p| p == "bloom-hdr"));
    assert!(!plan.buffers.iter().any(|b| b == "bloom-mips"));
    let plan_on = pass_plan(&face_focus_settings());
    assert!(plan_on.passes.iter().any(|p| p == "bloom-hdr"));
}

#[test]
fn sai187_coverage_separate_review_gate_and_reversible_zero_step_edit() {
    let settings = face_focus_settings();
    let near_preset = slice("sample", 0, 6, true);
    let far_preset = slice("sample", 6, 0, true);
    let bloom_off = slice("sample", 0, 6, false);
    let baseline = slice("sample", 0, 6, false);
    let steps_before = 41_337u64;
    let (result, evidence, job) = evaluate_focus_measurements(
        &settings,
        &anchors(),
        &bevy_spike_capabilities(),
        &["dof", "bloom", "motion_blur"],
        &near_preset,
        &far_preset,
        &bloom_off,
        &baseline,
        steps_before,
    )
    .unwrap();
    assert_eq!(result.recipe_id, "face-focus");
    assert_eq!(result.sample_count, 24);
    assert_eq!(result.simulation_steps_before, steps_before);
    assert_eq!(result.simulation_steps_after, steps_before);
    assert_eq!(result.simulation_steps_delta, 0, "look edits step no solver");
    assert_eq!(result.device_run.status, "not_run", "portable pass claims no device run");
    assert!(!result.device_run.transport_exposed, "absence branch, never live");
    assert!(!result.device_run.user_shader_text);
    assert_eq!(evidence.certification, CERTIFICATION_DECLINED);
    assert!(!evidence.neutral_verdict_copied);
    assert!(!evidence.certified());
    assert!(!evidence.requires_review, "fixture face is measurable");
    assert!(evidence.face_pre_px_mean > 100.0);
    let final_mean = evidence.face_final_px_mean.expect("final coverage measured");
    assert!(
        (final_mean - evidence.face_pre_px_mean).abs() <= evidence.face_pre_px_mean * 0.15 + 8.0,
        "final {final_mean} tracks pre {} on the sharp fixture",
        evidence.face_pre_px_mean
    );
    assert_eq!(job.anchor_id.as_deref(), Some("face"));
    assert_eq!(result.temporal_warmup_frames, settings.temporal_warmup_frames);
    assert!(
        result
            .capability_requirements
            .iter()
            .any(|c| c == "depth-of-field")
    );

    // Reversible edit: aperture rotates the fingerprint,
    // restoring it restores the fingerprint exactly.
    let original = settings.fingerprint();
    let mut edited = settings.clone();
    edited.aperture_f_stops = 4.0;
    assert_ne!(edited.fingerprint(), original);
    edited.aperture_f_stops = settings.aperture_f_stops;
    assert_eq!(edited.fingerprint(), original, "inverse edit restores");

    // Far counterpart differs only by the focus target.
    let far = far_focus_settings(&settings, 13.5);
    assert!(far.fixed_distance_m == Some(13.5) && far.anchor_id.is_none());
    assert_ne!(far.fingerprint(), original);

    // Unmeasurable final coverage (face recoloured to the
    // surround) requires explicit review at frame level.
    let mut ambiguous = two_target_fixture(288, 162, 0, 0, false);
    for (p, id) in ambiguous.ids.iter_mut().enumerate() {
        if *id == FIXTURE_FACE_ID {
            ambiguous.rgba[p * 4..p * 4 + 3].copy_from_slice(&[36, 42, 56]);
        }
    }
    let cov = face_coverage(&ambiguous, FIXTURE_FACE_ID, 12);
    assert!(cov.requires_review && cov.final_px.is_none() && !cov.measurable);
    assert!(cov.pre_px > 100, "pre-effect count still reported separately");
}

#[test]
fn sai208_custom_and_native_verdicts_project_separately_offline() {
    // Known positive evidence, replayed offline: the
    // sharp fixture preset pair reverses by >= 1.25.
    let near_preset = slice("sample", 0, 6, true);
    let far_preset = slice("sample", 6, 0, true);
    let bloom_off = slice("sample", 0, 6, false);
    let positive =
        compare_focus_evidence(&near_preset, &far_preset, &bloom_off, &bloom_off).unwrap();
    assert!(positive.reversal, "positive fixture evidence reverses");
    // Known negative evidence: identical presets cannot
    // reverse, however sharp each slice reads alone.
    let flat = slice("sample", 3, 3, true);
    let negative = compare_focus_evidence(&flat, &flat, &flat, &flat).unwrap();
    assert!(
        !negative.reversal,
        "negative fixture evidence never reverses"
    );

    // The retained pair projects as two verdicts beside
    // each other: custom pass, builtin blocked — each
    // bound to its mechanism and to this run's scope.
    let verdicts = project_dof_capability_verdicts(
        DOF_PASS_CUSTOM_GATHER,
        Some(positive.reversal),
        Some(negative.reversal),
        24,
        "headless",
        "image_target",
        "off",
    );
    assert_eq!(verdicts.len(), 2);
    let (custom, builtin) = (&verdicts[0], &verdicts[1]);
    assert_eq!(custom.capability, CAPABILITY_CUSTOM_DOF_GATHER);
    assert_eq!(custom.pass_id, DOF_PASS_CUSTOM_GATHER);
    assert_eq!(custom.verdict, CAPABILITY_VERDICT_PASS);
    assert!(custom.effective && custom.sampled_this_run);
    assert_eq!(builtin.capability, CAPABILITY_BUILTIN_DOF_DEPTH_MAPPING);
    assert_eq!(builtin.pass_id, DOF_PASS_BUILTIN_GAUSSIAN);
    assert_eq!(builtin.verdict, CAPABILITY_VERDICT_BLOCKED);
    assert!(!builtin.effective && builtin.sampled_this_run);
    for v in &verdicts {
        assert_eq!(v.presentation, "headless");
        assert_eq!(v.render_target, "image_target");
        assert_eq!(v.msaa, "off");
        assert_eq!(v.sample_count, 24);
    }

    // Negative controls: one mechanism's outcome never
    // fills in the other's verdict.
    let builtin_only = project_dof_capability_verdicts(
        DOF_PASS_BUILTIN_GAUSSIAN,
        None,
        Some(negative.reversal),
        24,
        "headless",
        "image_target",
        "off",
    );
    assert_eq!(builtin_only[0].verdict, CAPABILITY_VERDICT_NOT_RUN);
    assert!(!builtin_only[0].sampled_this_run && builtin_only[0].sample_count == 0);
    assert_eq!(builtin_only[1].verdict, CAPABILITY_VERDICT_BLOCKED);
    assert!(builtin_only[1].effective);
    let custom_only = project_dof_capability_verdicts(
        DOF_PASS_CUSTOM_GATHER,
        Some(positive.reversal),
        None,
        24,
        "headless",
        "image_target",
        "off",
    );
    assert_eq!(custom_only[0].verdict, CAPABILITY_VERDICT_PASS);
    assert_eq!(custom_only[1].verdict, CAPABILITY_VERDICT_NOT_RUN);
    // Without a device nothing is sampled: NOT_RUN kept.
    let unsampled = project_dof_capability_verdicts(
        DOF_PASS_CUSTOM_GATHER,
        None,
        None,
        24,
        "windowed",
        "image_target",
        "off",
    );
    assert!(
        unsampled
            .iter()
            .all(|v| v.verdict == CAPABILITY_VERDICT_NOT_RUN && !v.sampled_this_run)
    );

    // Offline portable evidence never publishes a device
    // capability: reversal measured, device run NOT_RUN.
    let (result, evidence, _) = evaluate_focus_measurements(
        &face_focus_settings(),
        &anchors(),
        &bevy_spike_capabilities(),
        &["dof", "bloom", "motion_blur"],
        &near_preset,
        &far_preset,
        &bloom_off,
        &bloom_off,
        7,
    )
    .unwrap();
    assert!(evidence.reversal);
    assert_eq!(result.device_run.status, "not_run");
}

#[test]
fn sai208_motion_gate_reports_both_thresholds_on_same_measurement() {
    // Measured SAI-194 gather triple (spike focus_motion):
    // the earlier 0.98 gate and the current 0.99 gate
    // disagree on these exact numbers, traceably.
    let d = focus_motion_gate_decisions(Some(0.105932), Some(0.104373), Some(0.105932));
    assert_eq!(d.threshold_previous, MOTION_GATE_THRESHOLD_PREVIOUS);
    assert_eq!(d.threshold_current, MOTION_GATE_THRESHOLD_CURRENT);
    assert_eq!(d.threshold_version, MOTION_GATE_VERSION);
    assert!(
        !d.passes_previous_gate,
        "earlier 0.98 gate rejects this measurement"
    );
    assert!(d.passes_current_gate, "current 0.99 gate retains it");
    let absolute = d.absolute_drop.expect("absolute drop reported");
    assert!(
        absolute > 0.0015 && absolute < 0.0017,
        "absolute drop {absolute}"
    );
    let relative = d.relative_drop.expect("relative drop reported");
    assert!(
        relative > 0.01 && relative < 0.02,
        "relative drop {relative}"
    );
    assert_eq!(d.static_drift, Some(0.0));
    // Agreement cases: strong smear passes both, none fails both.
    let strong = focus_motion_gate_decisions(Some(0.105932), Some(0.05), Some(0.105932));
    assert!(strong.passes_previous_gate && strong.passes_current_gate);
    let still = focus_motion_gate_decisions(Some(0.105932), Some(0.105932), Some(0.105932));
    assert!(!still.passes_previous_gate && !still.passes_current_gate);
}
