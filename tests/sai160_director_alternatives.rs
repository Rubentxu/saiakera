//! SAI-160 regression: inspect shot alternatives in Director
//! with optional WebMCP actions. The offline page embeds an
//! alternatives index derived from the two Director reports:
//! one selection names the same montage frame in both
//! candidates, native verdicts and coverage travel verbatim,
//! and a side without a retained measure stays absent (its
//! final visibility was not measured) instead of reading as
//! zero. Event references travel exactly as SAI-153 minted
//! them. A mock or a present template proves no browser
//! WebMCP support: that part is exercised separately against
//! a real Chromium by `tests/sai160_browser_check.py`.

use saiakera::film::load as load_film;
use saiakera::lab::{
    ALTERNATIVES_INDEX_SCHEMA, DirectorCompareReport, alternatives_index,
    alternatives_index_with_review, director_compare_report, write_director_compare_with_ctx,
    write_director_compare_with_review_ctx, write_director_with_ctx,
};
use saiakera::operation::OperationContext;
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::review::{ReviewRequest, preview_review, still_handle};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn harbor(rel: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("docs/examples/action-cinema/harbor")
        .join(rel)
        .display()
        .to_string()
}

fn harbor_compare() -> DirectorCompareReport {
    let before = load_film(&harbor("film.json")).expect("harbor film loads");
    let after = load_film(&harbor("film-repaired.json")).expect("repaired film loads");
    director_compare_report(&before, &after, &[], &[]).expect("director compare builds")
}

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var("CARGO_TARGET_DIR").map_or_else(
        |_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"),
        PathBuf::from,
    );
    let dir = base.join(format!("sai160-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn orrery_review() -> saiakera::review::ReviewReport {
    let plan = OrreryParams::resolve(&ParameterValues::new())
        .expect("orrery params resolve")
        .expand(7)
        .expect("orrery expands");
    let request = ReviewRequest {
        document: plan.document,
        subject: "sol".to_string(),
        seed: 7,
        frames: None,
        limit: 8,
        images: 0,
        look: "neutral".to_string(),
        cursor: None,
        expected_revision: None,
    };
    preview_review(&request, &OperationContext::unlimited()).expect("review previews")
}

/// AC1 (data half): one index names the same retained montage
/// frames in both candidates; verdicts and coverage equal the
/// Director reports; a frame retained on one side only stays
/// absent on the other, never zeroed.
#[test]
fn sai160_ac1_index_names_same_frames_with_verbatim_verdicts_and_coverage() {
    let compare = harbor_compare();
    let index = alternatives_index(&compare);

    assert_eq!(index.schema, ALTERNATIVES_INDEX_SCHEMA);
    assert_eq!(index.film, compare.compare.film);
    assert_eq!(index.before_revision, compare.before.revision);
    assert_eq!(index.after_revision, compare.after.revision);
    assert_eq!(index.candidates.len(), 2);
    for (candidate, report) in [
        (&index.candidates[0], &compare.before),
        (&index.candidates[1], &compare.after),
    ] {
        assert_eq!(candidate.revision, report.revision);
        assert_eq!(
            candidate.legacy_passed,
            report.legacy_verdict.as_ref().map(|v| v.passed)
        );
        assert_eq!(
            candidate.legacy_failed_frames,
            report.legacy_verdict.as_ref().map(|v| v.failed_frames)
        );
        assert_eq!(candidate.first_failure, report.first_failure);
        assert_eq!(candidate.measured_frames, report.scope.measured_frames);
        assert_eq!(candidate.total_frames, report.frames);
        assert_eq!(
            candidate.contact_sheet_candidates,
            report.scope.contact_sheet_candidates
        );
        assert_eq!(
            candidate.contact_frames_included,
            report.scope.contact_frames_included
        );
        assert_eq!(candidate.subjects_unknown, report.scope.subjects_unknown);
        assert_eq!(candidate.subjects_measured, report.scope.subjects_measured);
    }
    assert_eq!(index.candidates[0].role, "before");
    assert_eq!(index.candidates[1].role, "after");

    // Frame union derived independently from retained contact
    // frames and comparison samples of both candidates.
    let mut expected: BTreeSet<u32> = BTreeSet::new();
    for frame in &compare.before.contact_sheet {
        expected.insert(frame.montage_frame);
    }
    for frame in &compare.after.contact_sheet {
        expected.insert(frame.montage_frame);
    }
    for sample in &compare.compare.samples {
        expected.insert(sample.montage_frame);
    }
    let montages: Vec<u32> = index.frames.iter().map(|f| f.montage_frame).collect();
    assert_eq!(montages, expected.into_iter().collect::<Vec<u32>>());
    assert!(montages.windows(2).all(|w| w[0] < w[1]), "ascending");

    // F102 is retained on both sides: before fails occluded,
    // after passes clear; measures equal the contact sheet and
    // still references use the SDK handle for the same inputs.
    let f102 = index
        .frames
        .iter()
        .find(|f| f.montage_frame == 102)
        .expect("F102 retained");
    let before102 = f102.before.as_ref().expect("before measured at F102");
    let after102 = f102.after.as_ref().expect("after measured at F102");
    let contact_before = compare
        .before
        .contact_sheet
        .iter()
        .find(|c| c.montage_frame == 102)
        .unwrap();
    assert_eq!(before102.source, "contact_sheet");
    assert_eq!(before102.visible_pct, contact_before.visible_pct);
    assert_eq!(before102.visible_px, contact_before.visible_px);
    assert_eq!(before102.reason.as_deref(), Some("occluded"));
    assert_eq!(
        before102.still_ref,
        still_handle(102, &compare.before.revision)
    );
    assert_eq!(
        after102.still_ref,
        still_handle(102, &compare.after.revision)
    );
    assert_ne!(before102.still_ref, after102.still_ref);

    // Some retained frame is measured on one side only: the
    // other side stays absent (not measured), never a zero.
    let one_sided = index
        .frames
        .iter()
        .find(|f| f.before.is_some() != f.after.is_some())
        .expect("fixture retains a one-sided frame");
    let present = one_sided
        .before
        .as_ref()
        .or(one_sided.after.as_ref())
        .unwrap();
    assert_eq!(present.source, "compare_sample");
    assert!(provide_absent_is_none(one_sided));

    // The index carries no image payload anywhere.
    fn assert_no_image_key(value: &serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                assert!(!map.contains_key("image"), "no image payload in index");
                for child in map.values() {
                    assert_no_image_key(child);
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(assert_no_image_key),
            _ => {}
        }
    }
    assert_no_image_key(&serde_json::to_value(&index).unwrap());

    // Without a review, no event section at all: the payload
    // degrades to frames only and omits the optional fields.
    assert!(index.events.is_empty());
    assert!(index.review_coverage.is_none());
    let value = serde_json::to_value(&index).unwrap();
    assert!(value.get("events").is_none(), "events omitted when absent");
    assert!(
        value.get("review_coverage").is_none(),
        "review coverage omitted when absent"
    );
}

fn provide_absent_is_none(frame: &saiakera::lab::AlternativeFrame) -> bool {
    frame.before.is_none() || frame.after.is_none()
}

/// AC4 (data half): with a review report the index carries its
/// events verbatim — same ids, shot, montage, reason, evidence
/// and still references, and the exact coverage claim — and a
/// reference bound to a moved-on revision travels stale,
/// never repaired.
#[test]
fn sai160_ac4_events_travel_verbatim_and_stale_refs_are_not_repaired() {
    let compare = harbor_compare();
    let review = orrery_review();
    let index = alternatives_index_with_review(&compare, &review);

    let montages: Vec<u32> = index.events.iter().map(|e| e.montage).collect();
    assert_eq!(montages, vec![0, 13, 19, 23, 24, 42, 60, 83]);
    assert_eq!(
        index.review_revision.as_deref(),
        Some(review.revision.as_str())
    );
    assert_eq!(index.review_coverage, Some(review.coverage.clone()));
    assert!(!review.coverage.covers_all_frames);
    assert!(!review.coverage.complete_interval_check);

    for (event, source) in index.events.iter().zip(review.events.iter()) {
        assert_eq!(event.event_id, source.event_id);
        assert_eq!(event.shot, source.shot);
        assert_eq!(event.subject, source.subject);
        assert_eq!(event.montage, source.montage);
        assert_eq!(event.local, source.local);
        assert_eq!(event.world, source.world);
        assert_eq!(event.reason, source.reason);
        assert_eq!(event.evidence_ref, source.evidence_ref);
        assert_eq!(event.pose_digest, source.pose_digest);
        let still = review.stills.iter().find(|s| s.montage == source.montage);
        assert_eq!(event.still_ref.as_ref(), still.map(|s| &s.reference));
    }
    let peak = index
        .events
        .iter()
        .find(|e| e.montage == 19)
        .expect("F19 event");
    assert_eq!(peak.event_id, "uno:occlusion-peak");
    assert_eq!(peak.shot, "uno");
    assert_eq!(peak.reason, "occlusion-peak");

    // A stale panel reference stays stale in the index: the
    // builder copies, it does not re-mint against a new revision.
    let mut stale_review = review.clone();
    let moved = "0".repeat(64);
    stale_review.events[0].evidence_ref = format!(
        "sai-review-evidence/v1:{}:{moved}",
        stale_review.events[0].event_id
    );
    let stale_index = alternatives_index_with_review(&compare, &stale_review);
    assert_eq!(
        stale_index.events[0].evidence_ref, stale_review.events[0].evidence_ref,
        "expired reference travels verbatim and can only be denied"
    );
    assert_ne!(
        stale_index.events[0].evidence_ref,
        index.events[0].evidence_ref
    );
}

/// AC2/AC3 (template half): the written two-take sheet embeds
/// the index and the bounded WebMCP adapter (inspect and
/// selection only, feature-detected, no network or code
/// execution), while the single-take sheet embeds no index
/// and keeps the existing local review untouched.
#[test]
fn sai160_ac2_ac3_html_embeds_bounded_adapter_and_degrades_without_index() {
    let dir = scratch("html");
    let compare_out = dir.join("compare.html");
    let before = load_film(&harbor("film.json")).expect("harbor film loads");
    let after = load_film(&harbor("film-repaired.json")).expect("repaired film loads");
    write_director_compare_with_ctx(
        &before,
        &after,
        &[],
        &[],
        &compare_out.to_string_lossy(),
        &OperationContext::unlimited(),
    )
    .expect("compare sheet writes");
    let html = std::fs::read_to_string(&compare_out).expect("sheet reads");
    assert!(
        html.contains(&format!("\"schema\":\"{ALTERNATIVES_INDEX_SCHEMA}\"")),
        "index embedded in payload"
    );
    assert!(html.contains("\"alternatives\":{"), "index key embedded");
    assert!(html.contains("saiakera_inspect_alternative"));
    assert!(html.contains("saiakera_select_review_frame"));
    assert!(html.contains("modelContext"));
    assert!(html.contains("registerTool"));
    assert!(html.contains("provideContext"));
    assert!(html.contains("alt-detail"), "accessible detail region");
    assert!(
        html.contains("has not been measured"),
        "unmeasured side is named, never zeroed"
    );
    assert!(html.contains("renderAlternatives"), "selector renderer");
    for forbidden in [
        "fetch(",
        "XMLHttpRequest",
        "WebSocket",
        "eval(",
        "innerHTML",
        "new Function",
    ] {
        assert!(
            !html.contains(forbidden),
            "template carries no {forbidden}: no external request or arbitrary code"
        );
    }
    assert!(
        !html.contains("saiakera_render"),
        "no render tool exists to start from a panel"
    );

    // With a review supplied, the same writer embeds its events.
    let review = orrery_review();
    let with_events_out = dir.join("compare-events.html");
    write_director_compare_with_review_ctx(
        &before,
        &after,
        &[],
        &[],
        Some(&review),
        &with_events_out.to_string_lossy(),
        &OperationContext::unlimited(),
    )
    .expect("compare sheet with events writes");
    let html_events = std::fs::read_to_string(&with_events_out).expect("sheet reads");
    assert!(html_events.contains("\"event_id\":\"uno:occlusion-peak\""));
    assert!(html_events.contains("sai-review-evidence/v1:uno:occlusion-peak:"));

    // Single-take Director sheet: no index key, existing local
    // review only (degradation when the optional index is absent).
    let single_out = dir.join("single.html");
    write_director_with_ctx(
        &before,
        &[],
        &single_out.to_string_lossy(),
        &OperationContext::unlimited(),
    )
    .expect("single sheet writes");
    let single = std::fs::read_to_string(&single_out).expect("sheet reads");
    assert!(
        !single.contains("\"alternatives\":{"),
        "single-take payload embeds no alternatives index"
    );
    assert!(single.contains("renderDirectorInto"), "local review intact");

    let _ = std::fs::remove_dir_all(&dir);
}
