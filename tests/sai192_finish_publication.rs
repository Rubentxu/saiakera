//! SAI-192 regression: the SAI-171 finish-visibility
//! evidence published through the shared descriptor — CLI
//! `finish`, MCP recipe `finish-visibility` and the SDK
//! consumer all ride the one
//! [`saiakera::finish_publication`] evaluation — and the
//! Director summary embedded additively in `lab` reports.
//!
//! AC1: the published evaluation returns the same
//! verdicts, counts, evidence keys and rejection codes as
//! the direct Rust finish API for the rear-rail and
//! front-rail fixtures (expectations restated from direct
//! `measure_fixture_frame`/`compare_finish_series` calls
//! here, never read back from the publication output).
//! AC2: the Director report embeds the summary (first
//! divergent index, finish-only-failure flag) without
//! changing pre-existing fields, and eight samples still
//! never certify an 84-frame interval.
use saiakera::finish::{
    DecorationPlacement, FinishPolicy, compare_finish_series, director_summary,
    fixture_declaration, fixture_windows, measure_fixture_frame,
};
use saiakera::finish_publication::{
    DEFAULT_MATERIAL, DEFAULT_REVISION, FinishVisibilityRequest, evaluate, run,
};
use saiakera::planner::evidence::Verdict;
use serde_json::json;

fn direct_frame(
    placement: DecorationPlacement,
    sample: u32,
    representation: &str,
) -> saiakera::finish::FinishFrame {
    measure_fixture_frame(
        placement,
        sample,
        DEFAULT_REVISION,
        DEFAULT_MATERIAL,
        representation,
        "geometry",
    )
    .unwrap()
}

fn request(placements: &[&str]) -> FinishVisibilityRequest {
    FinishVisibilityRequest {
        finish_placements: Some(placements.iter().map(|p| p.to_string()).collect()),
        ..FinishVisibilityRequest::default()
    }
}

/// AC1: for both rail fixtures the published report agrees
/// with the direct Rust API on verdicts, counts (isolated,
/// visible, occluder px, depth) and the full evidence keys.
#[test]
fn sai192_published_front_and_rear_match_the_rust_api() {
    for (word, placement) in [
        ("rear", DecorationPlacement::Rear),
        ("front", DecorationPlacement::Front),
    ] {
        let report = evaluate(&request(&[word])).unwrap();
        let baseline = direct_frame(DecorationPlacement::Absent, 0, "baseline");
        let finish = direct_frame(placement, 0, "finish");
        let policy = FinishPolicy {
            required_samples: Some(1),
            ..FinishPolicy::default()
        };
        let direct = compare_finish_series(
            std::slice::from_ref(&baseline),
            std::slice::from_ref(&finish),
            &[fixture_declaration()],
            &fixture_windows(),
            &policy,
        )
        .unwrap();

        assert_eq!(report["schema"], "saiakera.finish-visibility.v1");
        assert_eq!(
            report["baseline_verdict"],
            direct.baseline_verdict.name(),
            "{word}"
        );
        assert_eq!(
            report["finish_verdict"],
            direct.finish_verdict.name(),
            "{word}"
        );
        assert_eq!(report["verdict"], direct.verdict.name(), "{word}");
        assert_eq!(
            report["first_divergent_index"],
            serde_json::to_value(direct.first_divergent_index).unwrap(),
            "{word}"
        );
        // Evidence keys identical between the published
        // transport and the direct API, field for field.
        assert_eq!(
            report["baseline_keys"][0],
            serde_json::to_value(&baseline.key).unwrap(),
            "{word} baseline key"
        );
        assert_eq!(
            report["finish_keys"][0],
            serde_json::to_value(&finish.key).unwrap(),
            "{word} finish key"
        );
        assert_eq!(
            report["baseline_keys"][0]["asset_digest"],
            baseline.key.asset_digest
        );
        assert_eq!(
            report["finish_keys"][0]["camera"], baseline.key.camera,
            "same camera digest on both sides"
        );
        // Counts identical.
        let base_row = &report["baseline_frames"][0];
        assert_eq!(
            base_row["isolated_px"], baseline.observation.isolated_px,
            "{word}"
        );
        assert_eq!(
            base_row["visible_px"], baseline.observation.visible_px,
            "{word}"
        );
        assert_eq!(
            base_row["subject_depth_cm"], baseline.subject_depth_cm,
            "{word}"
        );
        let fin_row = &report["finish_frames"][0];
        assert_eq!(
            fin_row["isolated_px"], finish.observation.isolated_px,
            "{word}"
        );
        assert_eq!(
            fin_row["visible_px"], finish.observation.visible_px,
            "{word}"
        );
        assert_eq!(
            fin_row["occluders"],
            serde_json::to_value(&finish.observation.occluders).unwrap(),
            "{word}"
        );
        // The embedded Director summary is the direct one.
        assert_eq!(
            report["director_summary"],
            serde_json::to_value(director_summary(&direct)).unwrap(),
            "{word} summary"
        );
    }

    // Fixture verdicts restated: rear certifies its single
    // declared sample, front is a finish-only failure.
    let rear = evaluate(&request(&["rear"])).unwrap();
    assert_eq!(rear["finish_verdict"], "pass");
    assert_eq!(rear["certified"], true);
    let front = evaluate(&request(&["front"])).unwrap();
    assert_eq!(front["baseline_verdict"], "pass");
    assert_eq!(front["finish_verdict"], "fail");
    assert_eq!(front["director_summary"]["finish_only_failure"], true);
    assert_eq!(front["director_summary"]["first_divergent_index"], 0);
}

/// AC1/AC2: the SAI-171 four-sample series publishes its
/// first divergent index (2) and summary flags unchanged.
#[test]
fn sai192_series_first_divergence_and_summary_flags() {
    let report = evaluate(&request(&["rear", "rear", "front", "front"])).unwrap();
    assert_eq!(report["measured_samples"], 4);
    assert_eq!(report["first_divergent_index"], 2);
    assert_eq!(report["divergences"].as_array().unwrap().len(), 2);
    assert_eq!(report["director_summary"]["first_divergent_index"], 2);
    assert_eq!(report["director_summary"]["finish_only_failure"], true);
    assert_eq!(report["director_summary"]["baseline_verdict"], "pass");
    assert_eq!(report["director_summary"]["finish_verdict"], "fail");
    assert!(
        report["divergences"][0]["baseline_ref"]
            .as_str()
            .unwrap()
            .starts_with("baseline/geometry/")
    );
    assert!(
        report["divergences"][0]["finish_ref"]
            .as_str()
            .unwrap()
            .starts_with("finish/geometry/")
    );
}

/// AC2 (certification rule): eight measured rear samples
/// against a declared 84-frame interval stay uncovered
/// and uncertified on the published surface too.
#[test]
fn sai192_eight_samples_never_certify_eighty_four() {
    let mut req = request(&["rear"; 8]);
    req.required_samples = Some(84);
    let outcome = run(&req).unwrap();
    assert_eq!(outcome.comparison.finish_verdict, Verdict::Pass);
    assert!(!outcome.comparison.covers_all_frames);
    assert!(!outcome.comparison.certified());
    let summary = director_summary(&outcome.comparison);
    assert!(!summary.certified);
    assert!(!summary.covers_all_frames);
    assert_eq!(summary.required_samples, Some(84));
    assert!(
        summary
            .unverified_effects
            .contains(&saiakera::finish::UNVERIFIED_COVERAGE)
    );

    let report = evaluate(&req).unwrap();
    assert_eq!(report["covers_all_frames"], false);
    assert_eq!(report["certified"], false);
    assert_eq!(report["director_summary"]["certified"], false);
}

/// AC1 (rejection codes): the published surface returns
/// the Rust API's own codes for the inputs both can name.
#[test]
fn sai192_rejections_keep_the_rust_api_codes() {
    // Empty revision: the finish key validation code.
    let mut req = request(&["rear"]);
    req.revision = Some(String::new());
    assert_eq!(
        evaluate(&req).unwrap_err().code,
        saiakera::finish::INCOMPLETE_ATTRIBUTION
    );
    // Direct API agrees for the same attribution failure.
    assert_eq!(
        measure_fixture_frame(
            DecorationPlacement::Absent,
            0,
            "",
            DEFAULT_MATERIAL,
            "baseline",
            "geometry",
        )
        .unwrap_err()
        .code,
        saiakera::finish::INCOMPLETE_ATTRIBUTION
    );
    // Empty series: the comparison coverage code.
    let empty = FinishVisibilityRequest {
        finish_placements: Some(Vec::new()),
        ..FinishVisibilityRequest::default()
    };
    assert_eq!(
        evaluate(&empty).unwrap_err().code,
        saiakera::finish::INCOMPLETE_COVERAGE
    );
    // Negative tolerance: the comparison tolerance code.
    let mut req = request(&["rear"]);
    req.tolerance_pct = Some(-1.0);
    assert_eq!(evaluate(&req).unwrap_err().code, "invalid_tolerance");
    // Transport-only vocabulary: unknown placement word and
    // an over-cap series refuse as invalid_arguments.
    assert_eq!(
        evaluate(&request(&["sideways"])).unwrap_err().code,
        "invalid_arguments"
    );
    assert_eq!(
        evaluate(&request(&["rear"; 9])).unwrap_err().code,
        "invalid_arguments"
    );
    // Unknown request keys never become a different call:
    // the typed wire refuses them before any measurement.
    let bad = serde_json::from_value::<FinishVisibilityRequest>(
        json!({"finish_placements": ["rear"], "script": "x"}),
    );
    assert!(bad.is_err(), "program-text keys refuse at parse: {bad:?}");
}

/// AC2 (Director surface): a report built with the
/// embedded summary differs from the plain report only by
/// the additive field.
#[test]
fn sai192_director_report_embeds_the_published_summary() {
    let outcome = run(&request(&["rear", "rear", "front", "front"])).unwrap();
    let summary = director_summary(&outcome.comparison);
    assert!(summary.finish_only_failure);
    assert_eq!(summary.first_divergent_index, Some(2));

    // The two-shot film fixture shape the lab tests use
    // (sai077's A/B assembly), parsed through the public
    // Film wire.
    let film: saiakera::film::Film = serde_json::from_str(
        r#"{"version": 1, "film": "sai192", "fps": 24, "subject": "probe",
            "shots": [
              {"id": "A", "start": 0, "end": 60, "world_origin": 0,
               "camera_end_cm": 200, "subjects": []},
              {"id": "B", "start": 60, "end": 120, "world_origin": 30,
               "camera_end_cm": 400, "subjects": []}
            ]}"#,
    )
    .expect("minimal film fixture parses");
    let plain = saiakera::lab::director_report_with_finish(&film, &[], None).unwrap();
    let embedded =
        saiakera::lab::director_report_with_finish(&film, &[], Some(summary.clone())).unwrap();
    let plain_json = serde_json::to_value(&plain).unwrap();
    assert!(plain_json.get("finish_summary").is_none());
    let mut embedded_json = serde_json::to_value(&embedded).unwrap();
    let embedded_summary = embedded_json
        .as_object_mut()
        .unwrap()
        .remove("finish_summary")
        .expect("embedded summary");
    assert_eq!(embedded_summary, serde_json::to_value(&summary).unwrap());
    assert_eq!(embedded_summary["first_divergent_index"], 2);
    assert_eq!(embedded_summary["finish_only_failure"], true);
    assert_eq!(
        serde_json::Value::Object(embedded_json.as_object().unwrap().clone()),
        plain_json,
        "pre-existing Director fields unchanged"
    );
}

/// SAI-220 parity: the published cards describe the
/// transport each one names, and every code a transport
/// demonstrably returns is advertised on its card. The CLI
/// card (surface `cli`, also the SDK alias door) carries the
/// eight typed request fields and the CLI parse code
/// `invalid_input`; the MCP recipe card adds only its
/// transport inputs (`images`, must be 0) and transport
/// codes. Adding a field to `FinishVisibilityRequest` or a
/// reachable refusal code without updating a card fails
/// here. A build without the `mcp` feature must not
/// advertise the recipe transport as available.
#[test]
fn sai220_discovery_cards_match_the_transports() {
    use saiakera::discovery::{
        DiscoveryGrant, MCP_FEATURE_ENABLED, describe_operation, describe_recipe,
    };
    let grant = DiscoveryGrant::cli();
    let names = |card: &serde_json::Value, key: &str| -> Vec<String> {
        card[key]
            .as_array()
            .expect("card list")
            .iter()
            .filter_map(|entry| {
                entry
                    .as_str()
                    .or_else(|| entry["name"].as_str())
                    .map(str::to_string)
            })
            .collect()
    };
    let input_fields = [
        "finish_placements",
        "revision",
        "material",
        "tolerance_pct",
        "required_samples",
        "transparent",
        "blur",
        "style_preference",
    ];
    let operation = describe_operation("finish-visibility", &grant).expect("operation describes");
    assert_eq!(operation["surface"], "cli");
    assert_eq!(operation["available"], true);
    assert_eq!(
        operation["aliases"],
        json!(["sai.finishVisibility", "finish"]),
        "aliases preserved"
    );
    assert_eq!(
        names(&operation, "inputs"),
        input_fields,
        "CLI card inputs are the typed request fields, no `images`"
    );
    let operation_errors = names(&operation, "errors");
    for reachable in [
        "invalid_input",
        "invalid_arguments",
        "incomplete_finish_attribution",
        "incomplete_frame_coverage",
        "invalid_tolerance",
    ] {
        assert!(
            operation_errors.iter().any(|code| code == reachable),
            "CLI card advertises reachable code {reachable}: {operation_errors:?}"
        );
    }

    let recipe = describe_recipe("finish-visibility", &grant).expect("recipe describes");
    assert_eq!(recipe["surface"], "mcp");
    assert_eq!(recipe["kind"], "recipe");
    assert_eq!(recipe["available"], json!(MCP_FEATURE_ENABLED));
    if !MCP_FEATURE_ENABLED {
        assert!(
            recipe["unavailable_reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("mcp")),
            "unsupported transport names its reason: {recipe:?}"
        );
    }
    let mut recipe_fields = input_fields.to_vec();
    recipe_fields.push("images");
    assert_eq!(
        names(&recipe, "inputs"),
        recipe_fields,
        "MCP card adds only its `images` guard input"
    );
    let recipe_errors = names(&recipe, "errors");
    for reachable in [
        "invalid_arguments",
        "program_text_not_allowed",
        "images_not_supported",
        "result_too_large",
        "incomplete_finish_attribution",
        "incomplete_frame_coverage",
        "invalid_tolerance",
    ] {
        assert!(
            recipe_errors.iter().any(|code| code == reachable),
            "MCP card advertises reachable code {reachable}: {recipe_errors:?}"
        );
    }

    // The real CLI binary agrees with the card and with the
    // library report byte for byte on success; its parse
    // refusal carries the advertised `invalid_input`.
    let run_cli = |stdin: &str| {
        use std::io::Write as _;
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(["finish", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn finish CLI");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin.as_bytes())
            .expect("feed request");
        child.wait_with_output().expect("finish CLI exits")
    };
    let front = run_cli(r#"{"finish_placements":["front"]}"#);
    assert!(
        front.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&front.stderr)
    );
    let library = evaluate(&request(&["front"])).unwrap();
    assert_eq!(
        String::from_utf8(front.stdout).unwrap().trim(),
        serde_json::to_string(&library).unwrap(),
        "CLI stdout is the library report, byte-identical"
    );
    let bogus = run_cli(r#"{"bogus":1}"#);
    assert!(!bogus.status.success());
    let refused: serde_json::Value =
        serde_json::from_slice(&bogus.stderr).expect("structured CLI refusal");
    assert_eq!(refused["error"]["code"], "invalid_input");
    assert!(
        operation_errors.iter().any(|code| code == "invalid_input"),
        "the code the CLI returns is the code its card advertises"
    );
}
