//! SAI-213 acceptance: a vector lesson is reproducible from
//! an installed CPU build. AC1 vector-render is exposed from
//! the actual compilation in shared discovery and the lesson
//! doctor identifies missing build support before the font
//! and encoder, preserving `device_unavailable`, the portable
//! plan and cue output; an absent font is a separate
//! actionable failure. AC3 (library half): a broken font and
//! an undiscoverable encoder fail the encode job before the
//! first frame with no artifact — the full 1,440-frame
//! decode leg runs in the clean-consumer verifier and in
//! sai189. The CLI token `doctor --for lesson.encode
//! [--font=PATH]` wires the same assessment into the v1
//! doctor report (additive `lesson` object plus rows) and
//! is exercised below against the built binary. Run with
//! `./scripts/gates.sh g1 sai213`.

use saiakera::discovery::{self, LessonFontState};
use saiakera::jobs::{JobGrant, JobState, JobStore};
use saiakera::lesson::{self, LessonBrief};
use saiakera::operation::OperationContext;
use saiakera::vector::render::FontSet;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::Ordering;

fn fixture_bytes() -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/fonts/LiberationSans-Regular.ttf");
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn usable_fonts() -> FontSet {
    let mut set = FontSet::new();
    set.add_bytes(lesson::FONT_ID, fixture_bytes());
    set
}

fn broken_fonts() -> FontSet {
    let mut set = FontSet::new();
    set.add_bytes(lesson::FONT_ID, b"not a font at all".to_vec());
    set
}

fn truncated_fonts() -> FontSet {
    let mut set = FontSet::new();
    let mut bytes = fixture_bytes();
    bytes.truncate(64);
    set.add_bytes(lesson::FONT_ID, bytes);
    set
}

fn brief_640() -> LessonBrief {
    let mut brief = lesson::sample_brief();
    brief.width_px = 640;
    brief.height_px = 360;
    brief
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "saiakera-sai213-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    dir
}

/// AC1: shared discovery exposes the compiled rasterizer, and
/// the doctor assessment orders build before font before
/// encoder in every combination — including the FIRST CHECK
/// pair (baseline build and vector build with no usable
/// font), simulated by the parameterized build leg.
#[test]
fn sai213_doctor_orders_build_font_encoder() {
    // Compilation truth, shared across surfaces.
    assert_eq!(
        discovery::enabled_features()
            .iter()
            .any(|f| f == lesson::VECTOR_RENDER_FEATURE),
        discovery::VECTOR_RENDER_FEATURE_ENABLED
    );
    assert!(discovery::VECTOR_RENDER_FEATURE_ENABLED);
    let limits = discovery::limits_value();
    assert_eq!(limits["vector_render_feature_enabled"], serde_json::json!(true));
    assert_eq!(limits["lesson_encode_operation"], "lesson.encode");

    // Baseline build + no font + no encoder: build named
    // first, later legs unchecked, portable surface intact.
    let baseline =
        discovery::lesson_encode_doctor_value(false, LessonFontState::Missing, false);
    assert_eq!(baseline["first_failure"], discovery::LESSON_BUILD_CHECK);
    assert_eq!(baseline["checks"][0]["reason"], "device_unavailable");
    assert_eq!(baseline["checks"][1]["status"], "not_checked");
    assert_eq!(baseline["checks"][2]["status"], "not_checked");
    assert_eq!(baseline["portable"]["plan"], serde_json::json!(true));

    // Vector build + no usable font: the font failure is
    // separate and actionable, encoder still unreached.
    let no_font =
        discovery::lesson_encode_doctor_value(true, LessonFontState::Missing, false);
    assert_eq!(no_font["first_failure"], discovery::LESSON_FONT_CHECK);
    assert_eq!(no_font["checks"][1]["reason"], discovery::LESSON_FONT_MISSING);
    assert_eq!(no_font["checks"][2]["status"], "not_checked");

    // Vector build + usable font + no encoder: encoder named.
    let no_encoder =
        discovery::lesson_encode_doctor_value(true, LessonFontState::Usable, false);
    assert_eq!(no_encoder["first_failure"], discovery::LESSON_ENCODER_CHECK);
    assert_eq!(no_encoder["checks"][2]["reason"], "encoder_unavailable");

    // All legs present: ready.
    let ready =
        discovery::lesson_encode_doctor_value(true, LessonFontState::Usable, true);
    assert_eq!(ready["overall"], "ready");
}

/// AC1/AC3 (library): font classification and the ordered
/// preflight mirror the doctor — absent and broken fonts are
/// distinct codes, and neither reaches the encoder leg.
#[test]
fn sai213_font_state_and_preflight_ordering() {
    assert_eq!(lesson::font_state(&FontSet::new()), LessonFontState::Missing);
    assert_eq!(lesson::font_state(&broken_fonts()), LessonFontState::Unusable);
    assert_eq!(lesson::font_state(&truncated_fonts()), LessonFontState::Unusable);
    assert_eq!(lesson::font_state(&usable_fonts()), LessonFontState::Usable);

    // Font legs fail before the encoder leg is consulted.
    let absent = lesson::encode_preflight(LessonFontState::Missing, false).unwrap_err();
    assert_eq!(absent.code, saiakera::vector::MISSING_FONT);
    let broken = lesson::encode_preflight(LessonFontState::Unusable, false).unwrap_err();
    assert_eq!(broken.code, lesson::FONT_UNUSABLE);
    // Only a usable font reaches the encoder leg.
    let no_encoder = lesson::encode_preflight(LessonFontState::Usable, false).unwrap_err();
    assert_eq!(no_encoder.code, saiakera::headless_encode::ENCODER_UNAVAILABLE);
    assert!(lesson::encode_preflight(LessonFontState::Usable, true).is_ok());
    // The preserved baseline refusal stays first of all.
    assert!(lesson::device_available());
}

/// AC3 (negative controls): a broken font and an
/// undiscoverable encoder each fail the real encode job
/// before the first frame, publish no artifact, and leave
/// the portable plan/cues usable.
#[test]
fn sai213_broken_font_and_missing_encoder_fail_without_artifact() {
    let dir = tmpdir("negative");
    let brief = brief_640();
    let plan = lesson::direct_lesson_declared(brief.clone()).expect("portable plan works");
    assert_eq!(lesson::lesson_report(&plan).frames, 1440);
    assert!(lesson::export_cue_manifest(&plan).contains(lesson::FILM_ID));

    let cap = saiakera::budget::Amount {
        amount_value: 100_000,
        unit: "frame".into(),
    };
    let grant = JobGrant::owner("director");
    let ctx = OperationContext::unlimited();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());

    // Broken font: planning through the font set refuses in
    // render, before frame 0 is rasterized.
    let mut broken_backend =
        lesson::LessonBackend::new(&brief, broken_fonts()).expect("backend");
    let broken_rasterized = broken_backend.frames_rasterized();
    let intention = broken_backend.intention(
        "k8s-service-lesson",
        "director",
        lesson::source_revision(),
        "2027-06-22",
    );
    let store = JobStore::open(dir.join("jobs-broken"), "k8s-service-lesson", cap.clone())
        .expect("store");
    let submitted = store
        .submit(&intention, &grant, "2026-12-22")
        .expect("submit");
    let failed = store
        .execute(&submitted.view.job_id, &grant, &mut broken_backend, &ctx, "2026-12-22", &mut hook)
        .unwrap_err();
    assert_eq!(failed.code, saiakera::vector::MISSING_FONT, "{failed:?}");
    assert_eq!(broken_rasterized.load(Ordering::SeqCst), 0);
    let view = store.status(&submitted.view.job_id, &grant).expect("status");
    assert_eq!(view.state, JobState::Failed);
    assert!(view.artifact.is_none(), "broken font publishes no artifact");

    // Undiscoverable encoder: fails at encoder start, also
    // before frame 0, also with no artifact.
    let mut bogus_profile = lesson::encode_profile(&brief);
    bogus_profile.encoder = "libnope213".to_string();
    let mut bogus_backend =
        lesson::LessonBackend::new_with_profile(&brief, usable_fonts(), bogus_profile)
            .expect("backend");
    let bogus_rasterized = bogus_backend.frames_rasterized();
    let bogus_intention = bogus_backend.intention(
        "k8s-service-lesson",
        "director",
        lesson::source_revision(),
        "2027-06-22",
    );
    let store =
        JobStore::open(dir.join("jobs-noencoder"), "k8s-service-lesson", cap).expect("store");
    let submitted = store
        .submit(&bogus_intention, &grant, "2026-12-22")
        .expect("submit");
    let failed = store
        .execute(&submitted.view.job_id, &grant, &mut bogus_backend, &ctx, "2026-12-22", &mut hook)
        .unwrap_err();
    assert_eq!(failed.code, saiakera::headless_encode::ENCODER_UNAVAILABLE);
    assert_eq!(bogus_rasterized.load(Ordering::SeqCst), 0);
    let view = store.status(&submitted.view.job_id, &grant).expect("status");
    assert_eq!(view.state, JobState::Failed);
    assert!(view.artifact.is_none(), "missing encoder publishes no artifact");

    let _ = std::fs::remove_dir_all(&dir);
}

fn run_doctor_cli(args: &[&str], empty_path: &Path, cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .current_dir(cwd)
        .env("PATH", empty_path)
        .output()
        .expect("run saiakera doctor")
}

fn doctor_cli_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn doctor_cli_setup(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = tmpdir(name);
    let empty_bin = dir.join("bin");
    let work = dir.join("work");
    std::fs::create_dir_all(&empty_bin).expect("empty bin");
    std::fs::create_dir_all(&work).expect("work");
    (dir, empty_bin, work)
}

fn lesson_check<'a>(lesson: &'a Value, code: &str) -> &'a Value {
    lesson["checks"]
        .as_array()
        .unwrap_or_else(|| panic!("lesson assessment has no checks array: {lesson}"))
        .iter()
        .find(|c| c["code"] == code)
        .unwrap_or_else(|| panic!("no {code} check in {lesson}"))
}

/// The additive `lesson` object must be the exact SAI-213
/// API value for the binary's own compilation and the
/// scenario font state (a baseline binary cannot classify
/// font bytes, so its font leg stays `Missing` by
/// construction behind the failing build leg). Returns the
/// compilation flag the binary itself reported.
fn assert_doctor_lesson_matches_api(report: &Value, font: LessonFontState) -> bool {
    let lesson = &report["lesson"];
    let compiled = lesson["vector_render_compiled"]
        .as_bool()
        .unwrap_or_else(|| panic!("lesson.vector_render_compiled is not a bool: {lesson}"));
    let effective = if compiled {
        font
    } else {
        LessonFontState::Missing
    };
    let expected = discovery::lesson_encode_doctor_value(compiled, effective, false);
    assert_eq!(lesson, &expected);
    assert_eq!(lesson["schema"], discovery::LESSON_DOCTOR_SCHEMA);
    assert_eq!(lesson["operation"], discovery::LESSON_ENCODE_OPERATION);
    compiled
}

/// CLI token (SAI-213 wiring): `doctor --for lesson.encode`
/// and `--for=lesson.encode` emit the v1 doctor report with
/// the additive lesson assessment, in JSON and plain text,
/// writing nothing. A baseline binary names
/// `device_unavailable` first with both later legs
/// `not_checked`; a vector binary names the missing font.
#[test]
fn sai213_doctor_cli_lesson_encode_token() {
    let (dir, empty_bin, work) = doctor_cli_setup("doctor-cli");
    let output = run_doctor_cli(
        &["doctor", "--for", "lesson.encode", "--json"],
        &empty_bin,
        &work,
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = doctor_cli_json(&output);
    // The v1 doctor fields are preserved around the
    // additive lesson object.
    assert_eq!(report["schema"], "saiakera.doctor.v1");
    assert!(report["name"].as_str().is_some());
    assert!(report["version"].as_str().is_some());
    assert!(report["build_revision"].as_str().is_some());
    assert!(report["overall"].as_str().is_some());
    assert!(report["mcp_feature_enabled"].is_boolean());
    let codes: Vec<&str> = report["checks"]
        .as_array()
        .expect("doctor checks array")
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert_eq!(
        &codes[..5],
        [
            "binary_version",
            "ffmpeg",
            "ffprobe",
            "mcp_configuration",
            "disk_space"
        ],
        "{report}"
    );
    let compiled = assert_doctor_lesson_matches_api(&report, LessonFontState::Missing);
    let lesson = &report["lesson"];
    assert_eq!(
        lesson["portable"],
        serde_json::json!({"plan": true, "cues": true})
    );
    if compiled {
        assert_eq!(
            lesson_check(lesson, discovery::LESSON_BUILD_CHECK)["status"],
            "pass"
        );
        let font = lesson_check(lesson, discovery::LESSON_FONT_CHECK);
        assert_eq!(font["status"], "fail", "{font}");
        assert_eq!(font["reason"], discovery::LESSON_FONT_MISSING);
        assert_eq!(font["state"], "missing");
        assert!(!font["remedy"].is_null(), "{font}");
        assert_eq!(
            lesson_check(lesson, discovery::LESSON_ENCODER_CHECK)["status"],
            "not_checked"
        );
        assert_eq!(lesson["first_failure"], discovery::LESSON_FONT_CHECK);
    } else {
        let build = lesson_check(lesson, discovery::LESSON_BUILD_CHECK);
        assert_eq!(build["status"], "fail", "{build}");
        assert_eq!(build["reason"], "device_unavailable");
        assert_eq!(
            lesson_check(lesson, discovery::LESSON_FONT_CHECK)["status"],
            "not_checked"
        );
        assert_eq!(
            lesson_check(lesson, discovery::LESSON_ENCODER_CHECK)["status"],
            "not_checked"
        );
        assert_eq!(lesson["first_failure"], discovery::LESSON_BUILD_CHECK);
    }
    // The `=` form answers identically.
    let equals = run_doctor_cli(
        &["doctor", "--for=lesson.encode", "--json"],
        &empty_bin,
        &work,
    );
    assert_eq!(equals.status.code(), Some(0));
    assert_eq!(doctor_cli_json(&equals)["lesson"], report["lesson"]);
    // Plain text carries the same ordered verdict.
    let plain = run_doctor_cli(&["doctor", "--for", "lesson.encode"], &empty_bin, &work);
    assert_eq!(plain.status.code(), Some(0));
    let text = String::from_utf8_lossy(&plain.stdout);
    assert!(text.contains("lesson_build_support"), "{text}");
    assert!(text.contains("next_action:"), "{text}");
    if compiled {
        assert!(text.contains("missing_font"), "{text}");
    } else {
        assert!(text.contains("device_unavailable"), "{text}");
    }
    assert_eq!(
        std::fs::read_dir(&work).expect("work dir").count(),
        0,
        "doctor writes nothing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// CLI font leg (SAI-213 wiring): with a vector binary a
/// broken `--font` file is the actionable `font_unusable`
/// failure and an absent one is `missing_font`, each with
/// its remedy and the encoder leg `not_checked`; a baseline
/// binary names the build leg first for every font argument.
#[test]
fn sai213_doctor_cli_font_classification() {
    let (dir, empty_bin, work) = doctor_cli_setup("doctor-font");
    let broken = dir.join("broken.ttf");
    std::fs::write(&broken, b"not a font at all").expect("broken font");
    let absent = dir.join("absent.ttf");
    let cases: Vec<(Vec<String>, LessonFontState)> = vec![
        (
            vec![format!("--font={}", broken.display())],
            LessonFontState::Unusable,
        ),
        (
            vec![format!("--font={}", absent.display())],
            LessonFontState::Missing,
        ),
        (
            vec!["--font".to_string(), broken.to_string_lossy().into_owned()],
            LessonFontState::Unusable,
        ),
    ];
    for (font_args, state) in &cases {
        let mut args: Vec<&str> = vec!["doctor", "--for", "lesson.encode"];
        args.extend(font_args.iter().map(String::as_str));
        args.push("--json");
        let output = run_doctor_cli(&args, &empty_bin, &work);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report = doctor_cli_json(&output);
        let compiled = assert_doctor_lesson_matches_api(&report, *state);
        let lesson = &report["lesson"];
        if compiled {
            let font = lesson_check(lesson, discovery::LESSON_FONT_CHECK);
            assert_eq!(font["status"], "fail", "{args:?}: {font}");
            match state {
                LessonFontState::Unusable => {
                    assert_eq!(font["reason"], discovery::LESSON_FONT_UNUSABLE, "{font}");
                    assert_eq!(font["state"], "unusable");
                }
                LessonFontState::Missing => {
                    assert_eq!(font["reason"], discovery::LESSON_FONT_MISSING, "{font}");
                    assert_eq!(font["state"], "missing");
                }
                LessonFontState::Usable => unreachable!("no usable-font case here"),
            }
            assert!(!font["remedy"].is_null(), "{font}");
            assert_eq!(lesson["next_action"], font["remedy"]);
            assert_eq!(lesson["first_failure"], discovery::LESSON_FONT_CHECK);
            assert_eq!(
                lesson_check(lesson, discovery::LESSON_ENCODER_CHECK)["status"],
                "not_checked"
            );
        } else {
            eprintln!("NOT_RUN sai213 font classification leg: binary built without vector-render");
            assert_eq!(
                lesson_check(lesson, discovery::LESSON_BUILD_CHECK)["reason"],
                "device_unavailable",
                "{args:?}: {lesson}"
            );
            assert_eq!(
                lesson_check(lesson, discovery::LESSON_FONT_CHECK)["status"],
                "not_checked"
            );
            assert_eq!(
                lesson_check(lesson, discovery::LESSON_ENCODER_CHECK)["status"],
                "not_checked"
            );
        }
    }
    // Plain text names the font reason and the remedy.
    let plain = run_doctor_cli(
        &[
            "doctor",
            "--for",
            "lesson.encode",
            &format!("--font={}", broken.display()),
        ],
        &empty_bin,
        &work,
    );
    assert_eq!(plain.status.code(), Some(0));
    let text = String::from_utf8_lossy(&plain.stdout);
    assert!(text.contains("next_action:"), "{text}");
    if text.contains("font_unusable") || text.contains("device_unavailable") {
        // The applicable stable reason reached plain text.
    } else {
        panic!("plain doctor names neither font_unusable nor device_unavailable: {text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Negative control (SAI-211 preserved): `--for guide.mp4`
/// still answers the guide question with no lesson object.
#[test]
fn sai213_doctor_cli_guide_target_unchanged() {
    let (dir, empty_bin, work) = doctor_cli_setup("doctor-guide");
    let output = run_doctor_cli(
        &["doctor", "--for", "guide.mp4", "--json"],
        &empty_bin,
        &work,
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = doctor_cli_json(&output);
    assert_eq!(report["schema"], "saiakera.doctor.v1");
    assert!(report.get("lesson").is_none(), "no lesson object: {report}");
    assert_eq!(report["guide"]["target"], "guide.mp4");
    assert_eq!(report["guide"]["muxed_track"], false);
    let codes: Vec<&str> = report["checks"]
        .as_array()
        .expect("doctor checks array")
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    assert!(codes.contains(&"guide_encoder"), "{report}");
    assert!(!codes.contains(&discovery::LESSON_BUILD_CHECK), "{report}");
    let _ = std::fs::remove_dir_all(&dir);
}
