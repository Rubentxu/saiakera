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
//! sai189. Run with `./scripts/gates.sh g1 sai213`.

use saiakera::discovery::{self, LessonFontState};
use saiakera::jobs::{JobGrant, JobState, JobStore};
use saiakera::lesson::{self, LessonBrief};
use saiakera::operation::OperationContext;
use saiakera::vector::render::FontSet;
use std::path::{Path, PathBuf};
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
