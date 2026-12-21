//! SAI-153 regression: review eight decisive images and
//! request a reversible correction. The published Orbe
//! facts (doc-006, SAI-152) are the oracle: the occlusion
//! band starts at F13 with its worst fraction at F19, the
//! declared pause is [24, 60), and the decisive frames are
//! 0, 13, 19, 23, 24, 42, 60 and 83 — derived here from the
//! clock and the measured series, never listed by hand.

use saiakera::compare::document_revision;
use saiakera::film::{Interpolation, Shot, ShotId, ShotTimeMapping, TimeRate, TimeSegment};
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use saiakera::operation::OperationContext;
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::review::{
    CameraPatch, FOREIGN_REVIEW_REFERENCE, FRAME_OUT_OF_RANGE, INVALID_CURSOR, INVALID_LIMIT,
    INVALID_LOOK, PATCH_OUT_OF_SCOPE, ReviewFrameFact, ReviewRequest, ReviewSession,
    ReviewWireRequest, STALE_REVIEW_REFERENCE, STALE_REVISION, ShotSpan, YAW_OUT_OF_POLICY,
    apply_camera_patch, preview_review, reverse_camera_patch, review_clock,
    select_review_candidates,
};

fn expand_default(seed: u64) -> saiakera::procedural::OrreryPlan {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    resolved.expand(seed).unwrap()
}

fn request(document: Rehearsal, frames: Option<Vec<u32>>) -> ReviewRequest {
    ReviewRequest {
        document,
        subject: "sol".to_string(),
        seed: 7,
        frames,
        limit: 8,
        images: 0,
        look: "neutral".to_string(),
        cursor: None,
        expected_revision: None,
    }
}

fn unlimited() -> OperationContext {
    OperationContext::unlimited()
}

fn event_montages(report: &saiakera::review::ReviewReport) -> Vec<u32> {
    report.events.iter().map(|event| event.montage).collect()
}

fn event_reasons(report: &saiakera::review::ReviewReport) -> Vec<&str> {
    report
        .events
        .iter()
        .map(|event| event.reason.as_str())
        .collect()
}

/// AC1: the default review of the original Orbe names the
/// eight published decisive frames, each with its
/// event-derived reason; the camera-patched take (all
/// clear, as at yaw+135 in SAI-152) drops the occlusion
/// reasons and keeps the clock events.
#[test]
fn ac1_default_review_derives_the_published_eight() {
    let plan = expand_default(7);
    let report = preview_review(&request(plan.document.clone(), None), &unlimited()).unwrap();
    assert_eq!(report.schema, "saiakera.review.v1");
    assert_eq!(report.mode, "default_selection");
    assert_eq!(
        event_montages(&report),
        vec![0, 13, 19, 23, 24, 42, 60, 83],
        "distinct decisive indices"
    );
    assert_eq!(
        event_reasons(&report),
        vec![
            "shot-start",
            "occlusion-onset",
            "occlusion-peak",
            "pre-hold",
            "hold-start",
            "hold-mid",
            "hold-end",
            "shot-end",
        ]
    );
    assert_eq!(report.counters.worlds_resolved, 48);
    assert_eq!(report.counters.projections, 84);
    assert_eq!(report.counters.encodings, 0);
    assert_eq!(report.counters.bytes_attached, 0);
    assert_eq!(report.counters.preparations, 1);
    assert!(report.omitted.is_empty());
    assert!(report.continuation.is_none());
    assert_eq!(report.coverage.checked_frames, 84);
    assert_eq!(report.coverage.total_frames, 84);
    assert!(!report.coverage.covers_all_frames);
    assert!(
        !report.coverage.complete_interval_check,
        "eight stills never satisfy a full-interval check"
    );

    // Same rules, different facts: +135 deg is fully clear
    // (SAI-152), so no onset or peak candidate exists.
    let revision = document_revision(&plan.document, "sol", 7);
    let patch = CameraPatch {
        base_revision: revision,
        shot: None,
        yaw_deg: 135,
    };
    let patched = apply_camera_patch(&plan.document, &patch, "sol", 7).unwrap();
    let clear = preview_review(&request(patched, None), &unlimited()).unwrap();
    assert_eq!(event_montages(&clear), vec![0, 23, 24, 42, 60, 83]);
    assert!(
        event_reasons(&clear)
            .iter()
            .all(|reason| !reason.starts_with("occlusion")),
        "no occlusion event survives a clear series"
    );
}

/// AC2: references by default, one requested still only,
/// and a limit that hides events discloses them with a
/// bounded cursor continuation.
#[test]
fn ac2_references_one_still_and_bounded_continuation() {
    let plan = expand_default(7);
    let mut session = ReviewSession::new();
    let mut page = request(plan.document.clone(), None);
    page.limit = 3;
    let first = session.preview(&page, &unlimited()).unwrap();
    assert_eq!(event_montages(&first), vec![0, 13, 83]);
    assert_eq!(first.omitted.len(), 5, "hidden evidence is disclosed");
    assert_eq!(first.continuation.as_deref(), Some("cursor:3"));
    assert!(
        first.next_step.as_deref().unwrap().contains("cursor:3"),
        "bounded continuation names the next page"
    );
    assert!(first.stills.iter().all(|still| !still.encoded));
    assert!(
        first
            .stills
            .iter()
            .all(|still| still.payload_digest.is_none())
    );
    assert_eq!(first.counters.bytes_attached, 0);

    let mut page2 = request(plan.document.clone(), None);
    page2.limit = 3;
    page2.cursor = Some(3);
    let second = session.preview(&page2, &unlimited()).unwrap();
    assert_eq!(event_montages(&second), vec![19, 24, 60]);
    assert_eq!(second.counters.projections, 0, "page two reuses the facts");
    assert_eq!(second.omitted.len(), 2);
    assert_eq!(second.continuation.as_deref(), Some("cursor:6"));

    let mut page3 = request(plan.document.clone(), None);
    page3.limit = 3;
    page3.cursor = Some(6);
    let third = session.preview(&page3, &unlimited()).unwrap();
    assert_eq!(event_montages(&third), vec![23, 42]);
    assert!(third.omitted.is_empty());
    assert!(third.continuation.is_none());

    let mut seen: Vec<u32> = Vec::new();
    for report in [&first, &second, &third] {
        seen.extend(event_montages(report));
    }
    seen.sort_unstable();
    assert_eq!(
        seen,
        vec![0, 13, 19, 23, 24, 42, 60, 83],
        "pages tile the set"
    );

    // One still requested: only that still, references only.
    let mut one_session = ReviewSession::new();
    let one = one_session
        .preview(
            &request(plan.document.clone(), Some(vec![42])),
            &unlimited(),
        )
        .unwrap();
    assert_eq!(one.stills.len(), 1);
    assert_eq!(one.stills[0].montage, 42);
    assert!(!one.stills[0].encoded);
    assert_eq!(one.counters.projections, 1);
    assert_eq!(one.counters.encodings, 0);
}

fn pose_digests(document: &Rehearsal) -> Vec<String> {
    let prepared = PreparedRehearsal::new(document);
    (0..84)
        .map(|montage| prepared.sample(montage).unwrap().pose_digest)
        .collect()
}

/// AC3: session counters prove each invalidation scope —
/// preference-only reuse, camera re-projection over reused
/// worlds, appearance re-encoding over reused facts, and
/// physics re-sampling of dependent worlds.
#[test]
fn ac3_session_counters_separate_each_invalidation() {
    let plan = expand_default(7);
    let mut session = ReviewSession::new();
    let base = session
        .preview(&request(plan.document.clone(), None), &unlimited())
        .unwrap();
    assert_eq!(base.counters.projections, 84);
    assert_eq!(base.counters.worlds_resolved, 48);

    // Preference only (smaller page): nothing redrawn.
    let mut paged = request(plan.document.clone(), None);
    paged.limit = 2;
    let repaged = session.preview(&paged, &unlimited()).unwrap();
    assert_eq!(repaged.counters.projections, 0);
    assert_eq!(repaged.counters.worlds_resolved, 0);
    assert_eq!(repaged.counters.preparations, 0);
    assert!(repaged.reuse.worlds_reused);
    assert!(repaged.reuse.facts_reused);

    // Appearance only: facts reused, still re-encoded, and
    // the neutral and blue-night payloads differ.
    let mut night = request(plan.document.clone(), Some(vec![19]));
    night.images = 1;
    night.look = "blue-night".to_string();
    let night_report = session.preview(&night, &unlimited()).unwrap();
    assert_eq!(night_report.counters.projections, 0);
    assert_eq!(night_report.counters.encodings, 1);
    assert!(night_report.counters.encoded_bytes > 0);
    assert_eq!(night_report.counters.bytes_attached, 0);
    let mut neutral = request(plan.document.clone(), Some(vec![19]));
    neutral.images = 1;
    let neutral_report = session.preview(&neutral, &unlimited()).unwrap();
    assert_eq!(neutral_report.counters.encodings, 1);
    assert_ne!(
        night_report.stills[0].payload_digest, neutral_report.stills[0].payload_digest,
        "appearance change invalidates the encoded image"
    );

    // Camera only: worlds reused, projections redone.
    let revision = document_revision(&plan.document, "sol", 7);
    let patch = CameraPatch {
        base_revision: revision,
        shot: None,
        yaw_deg: 30,
    };
    let moved = apply_camera_patch(&plan.document, &patch, "sol", 7).unwrap();
    let moved_report = session
        .preview(&request(moved, None), &unlimited())
        .unwrap();
    assert_eq!(moved_report.counters.worlds_resolved, 0);
    assert!(moved_report.reuse.worlds_reused);
    assert!(!moved_report.reuse.facts_reused);
    assert_eq!(moved_report.counters.projections, 84);

    // Physics (action): dependent worlds re-resolved.
    let mut acted = plan.document.clone();
    let sol = acted
        .scene
        .instances
        .iter_mut()
        .find(|instance| instance.id == "sol")
        .unwrap();
    sol.position[1] += 0.1;
    let acted_report = session
        .preview(&request(acted, None), &unlimited())
        .unwrap();
    assert_eq!(acted_report.counters.worlds_resolved, 48);
    assert_eq!(acted_report.counters.preparations, 1);
    assert_eq!(acted_report.counters.projections, 84);
}

/// AC4: a preview patch retains the source revision and
/// the subject ids, refuses stale and out-of-scope edits,
/// and reverses without persistence or approval.
#[test]
fn ac4_patch_binds_revision_keeps_subjects_and_reverses() {
    let plan = expand_default(7);
    let before = serde_json::to_vec(&plan.document).unwrap();
    let revision = document_revision(&plan.document, "sol", 7);
    let patch = CameraPatch {
        base_revision: revision.clone(),
        shot: None,
        yaw_deg: 135,
    };
    let patched = apply_camera_patch(&plan.document, &patch, "sol", 7).unwrap();
    assert_eq!(
        serde_json::to_vec(&plan.document).unwrap(),
        before,
        "applying a patch never mutates its input (no implicit persistence)"
    );
    let ids = |document: &Rehearsal| -> Vec<String> {
        document
            .scene
            .instances
            .iter()
            .map(|instance| instance.id.clone())
            .collect()
    };
    assert_eq!(ids(&patched), ids(&plan.document), "subject ids retained");
    assert_eq!(
        serde_json::to_value(&patched.scene).unwrap(),
        serde_json::to_value(&plan.document.scene).unwrap(),
        "scene untouched"
    );
    assert_eq!(
        serde_json::to_value(&patched.film).unwrap(),
        serde_json::to_value(&plan.document.film).unwrap(),
        "action clock untouched"
    );
    assert_eq!(
        pose_digests(&patched),
        pose_digests(&plan.document),
        "camera change keeps the action: every pose digest identical"
    );

    // Reversal restores the original eyes (trig round-trip
    // tolerance; poses stay bit-identical above).
    let patched_revision = document_revision(&patched, "sol", 7);
    let reverse = reverse_camera_patch(&patch, &patched_revision);
    assert_eq!(reverse.yaw_deg, -135);
    let restored = apply_camera_patch(&patched, &reverse, "sol", 7).unwrap();
    let original_path = plan.document.cameras[0].path.as_ref().unwrap();
    let restored_path = restored.cameras[0].path.as_ref().unwrap();
    assert_eq!(original_path.keys.len(), restored_path.keys.len());
    for (original, round_tripped) in original_path.keys.iter().zip(&restored_path.keys) {
        for channel in 0..3 {
            assert!(
                (original.eye[channel] - round_tripped.eye[channel]).abs() < 1e-4,
                "reversed eye restores within float tolerance"
            );
        }
    }

    let stale = CameraPatch {
        base_revision: "0".repeat(64),
        shot: None,
        yaw_deg: 10,
    };
    let error = apply_camera_patch(&plan.document, &stale, "sol", 7).unwrap_err();
    assert_eq!(error.code, STALE_REVISION);
    assert_eq!(error.path.as_deref(), Some("patch.base_revision"));

    let foreign_shot = CameraPatch {
        base_revision: revision.clone(),
        shot: Some("dos".to_string()),
        yaw_deg: 10,
    };
    let error = apply_camera_patch(&plan.document, &foreign_shot, "sol", 7).unwrap_err();
    assert_eq!(error.code, PATCH_OUT_OF_SCOPE);
    assert_eq!(error.path.as_deref(), Some("patch.shot"));
    assert!(error.message.contains("uno"), "permitted choices are named");

    let wild = CameraPatch {
        base_revision: revision,
        shot: None,
        yaw_deg: 999,
    };
    let error = apply_camera_patch(&plan.document, &wild, "sol", 7).unwrap_err();
    assert_eq!(error.code, YAW_OUT_OF_POLICY);
    assert_eq!(error.path.as_deref(), Some("patch.yaw_deg"));
}

/// AC5: located diagnostics with a safe next action for an
/// unreachable frame and a misspelled look; unknown wire
/// fields refuse by name; inspection alone changes neither
/// the report nor the session counters.
#[test]
fn ac5_located_diagnostics_and_pure_inspection() {
    let plan = expand_default(7);
    let mut session = ReviewSession::new();
    let totals_before = session.totals();

    let unreachable = request(plan.document.clone(), Some(vec![84]));
    let error = session.preview(&unreachable, &unlimited()).unwrap_err();
    assert_eq!(error.code, FRAME_OUT_OF_RANGE);
    assert_eq!(error.path.as_deref(), Some("frames[0]"));
    assert!(
        error.next_action.as_deref().unwrap().contains("0..84"),
        "safe next action names the admitted range"
    );
    assert_eq!(
        session.totals(),
        totals_before,
        "invalid indices refuse before drawing anything"
    );

    let mut misspelled = request(plan.document.clone(), None);
    misspelled.look = "noir".to_string();
    let error = session.preview(&misspelled, &unlimited()).unwrap_err();
    assert_eq!(error.code, INVALID_LOOK);
    assert_eq!(error.path.as_deref(), Some("look"));
    assert!(error.message.contains("neutral"), "permitted choices named");
    assert_eq!(session.totals(), totals_before);

    let mut bad_limit = request(plan.document.clone(), None);
    bad_limit.limit = 0;
    let error = session.preview(&bad_limit, &unlimited()).unwrap_err();
    assert_eq!(error.code, INVALID_LIMIT);
    assert_eq!(session.totals(), totals_before);

    let wire_error = serde_json::from_str::<ReviewWireRequest>(r#"{"frams":[1]}"#).unwrap_err();
    assert!(
        wire_error.to_string().contains("frams"),
        "unknown field refuses by name: {wire_error}"
    );

    let report = session
        .preview(&request(plan.document.clone(), None), &unlimited())
        .unwrap();
    let snapshot = serde_json::to_string(&report).unwrap();
    let totals_after_preview = session.totals();
    let handle = report.stills[2].reference.clone();
    let detail = report.inspect(&handle).unwrap();
    assert_eq!(detail.fact.montage, detail.still.montage);
    assert_eq!(detail.event.as_ref().unwrap().montage, detail.fact.montage);
    let again = report.inspect(&handle).unwrap();
    assert_eq!(again, detail);
    assert_eq!(
        serde_json::to_string(&report).unwrap(),
        snapshot,
        "inspection changes no geometry, warnings or evidence"
    );
    assert_eq!(session.totals(), totals_after_preview);

    let stale = format!("sai-review-still/v1:0:{}", "0".repeat(64));
    assert_eq!(
        report.inspect(&stale).unwrap_err().code,
        STALE_REVIEW_REFERENCE
    );
    assert_eq!(
        report.inspect("bogus-handle").unwrap_err().code,
        FOREIGN_REVIEW_REFERENCE
    );
    let mut beyond = request(plan.document.clone(), None);
    beyond.cursor = Some(99);
    let error = session.preview(&beyond, &unlimited()).unwrap_err();
    assert_eq!(error.code, INVALID_CURSOR);
}

/// AC6: a clock-only read draws nothing; an explicit image
/// request may draw and encode but attaches no payload.
/// Sampling, projection, encoding and attached bytes are
/// published as distinct counters.
#[test]
fn ac6_clock_reads_nothing_and_images_attach_nothing() {
    let plan = expand_default(7);
    let clock = review_clock(&plan.document, "sol", 7).unwrap();
    assert_eq!(clock.rows.len(), 84);
    assert_eq!(clock.counters.clock_rows, 84);
    assert_eq!(clock.counters.preparations, 0);
    assert_eq!(clock.counters.worlds_resolved, 0);
    assert_eq!(clock.counters.projections, 0);
    assert_eq!(clock.counters.encodings, 0);
    assert_eq!(clock.counters.bytes_attached, 0);
    assert_eq!(clock.pauses.len(), 1);
    assert_eq!(clock.pauses[0].start, 24);
    assert_eq!(clock.pauses[0].end, 60);
    assert_eq!(clock.pauses[0].world, 24);
    assert_eq!(clock.rows[24].world, 24);
    assert_eq!(clock.rows[60].world, 24);
    assert_eq!(clock.rows[83].world, 47);

    let mut session = ReviewSession::new();
    let mut imaged = request(plan.document.clone(), Some(vec![19]));
    imaged.images = 1;
    let report = session.preview(&imaged, &unlimited()).unwrap();
    assert_eq!(
        report.counters.worlds_resolved, 48,
        "sampling counted apart"
    );
    assert_eq!(report.counters.projections, 1, "projection counted apart");
    assert_eq!(report.counters.encodings, 1, "encoding counted apart");
    assert!(report.counters.encoded_bytes > 0);
    assert_eq!(report.counters.bytes_attached, 0, "payload omitted");
    assert!(report.stills[0].encoded);
    let digest = report.stills[0].payload_digest.clone().unwrap();
    assert_eq!(digest.len(), 64, "blake3 hex digest, not the payload");
    let wire = serde_json::to_string(&report).unwrap();
    assert!(!wire.contains("data:image"), "no image payload travels");
    assert!(!wire.contains("/9j/"), "no base64 JPEG travels");
}

/// AC7: an explicit ordered list is deduplicated in
/// request order, invalid indices refuse before drawing,
/// and only the requested references return with exact
/// (never full-interval) coverage.
#[test]
fn ac7_explicit_order_dedupe_and_exact_coverage() {
    let plan = expand_default(7);
    let mut session = ReviewSession::new();
    let report = session
        .preview(
            &request(plan.document.clone(), Some(vec![83, 0, 42, 42, 13])),
            &unlimited(),
        )
        .unwrap();
    assert_eq!(report.mode, "explicit_frames");
    let still_montages: Vec<u32> = report.stills.iter().map(|still| still.montage).collect();
    assert_eq!(
        still_montages,
        vec![83, 0, 42, 13],
        "order kept, duplicates dropped"
    );
    assert_eq!(event_montages(&report), vec![83, 0, 42, 13]);
    assert!(report.events.iter().all(|event| event.reason == "explicit"));
    assert_eq!(report.coverage.kind, "review_selection");
    assert_eq!(report.coverage.checked_frames, 4);
    assert_eq!(report.coverage.total_frames, 84);
    assert!(!report.coverage.covers_all_frames);
    assert!(!report.coverage.complete_interval_check);

    let mut rejecting = ReviewSession::new();
    let invalid = request(plan.document.clone(), Some(vec![200]));
    let error = rejecting.preview(&invalid, &unlimited()).unwrap_err();
    assert_eq!(error.code, FRAME_OUT_OF_RANGE);
    assert_eq!(
        rejecting.totals(),
        saiakera::review::ReviewTotals::default(),
        "rejected before any sampling, projection or encoding"
    );
}

fn segment(local_start: u32, local_end: u32, rate: TimeRate, world_at_start: i64) -> TimeSegment {
    TimeSegment {
        local_start,
        local_end,
        rate,
        world_at_start,
    }
}

/// The Orbe document cut in two at montage 42: shot `uno`
/// carries the approach and the first half of the pause,
/// shot `dos` resumes the same held world and moves on.
/// Built from the expanded plan; no new fixture file.
fn cut_document() -> Rehearsal {
    let plan = expand_default(7);
    let mut document = plan.document.clone();
    document.film.shots = vec![
        Shot {
            id: ShotId::new("uno"),
            start: 0,
            end: 42,
            world_origin: 0,
            camera_end_cm: 0,
            subjects: Vec::new(),
            time_mapping: Some(ShotTimeMapping {
                interpolation: Interpolation::Hold,
                segments: vec![
                    segment(0, 24, TimeRate::IDENTITY, 0),
                    segment(24, 42, TimeRate::ZERO, 24),
                ],
            }),
        },
        Shot {
            id: ShotId::new("dos"),
            start: 42,
            end: 84,
            world_origin: 24,
            camera_end_cm: 0,
            subjects: Vec::new(),
            time_mapping: Some(ShotTimeMapping {
                interpolation: Interpolation::Hold,
                segments: vec![
                    segment(0, 18, TimeRate::ZERO, 24),
                    segment(18, 42, TimeRate::IDENTITY, 24),
                ],
            }),
        },
    ];
    let base = document.cameras[0].clone();
    let mut uno = base.clone();
    uno.id = "uno".to_string();
    let mut dos = base;
    dos.id = "dos".to_string();
    document.cameras = vec![uno, dos];
    document.samples.clear();
    document
}

/// AC1/AC8 selector proof on synthetic spans: a different
/// duration and hold placement move every derived index.
#[test]
fn ac1_selector_follows_duration_and_hold_placement() {
    let spans = vec![ShotSpan {
        shot: "a".to_string(),
        start: 0,
        end: 48,
        holds: vec![(12, 36)],
    }];
    let facts: Vec<ReviewFrameFact> = (0..48)
        .map(|montage| {
            let occluded_px = match montage {
                5 => 200,
                9 => 500,
                _ => 0,
            };
            ReviewFrameFact {
                montage,
                world: if montage < 12 {
                    montage
                } else if montage < 36 {
                    12
                } else {
                    montage - 24
                },
                isolated_px: 1000,
                visible_px: 1000 - occluded_px,
                occluded_px,
                clipped: false,
            }
        })
        .collect();
    let candidates = select_review_candidates(&spans, &facts);
    let by_montage: std::collections::BTreeMap<u32, &str> = candidates
        .iter()
        .map(|candidate| (candidate.montage, candidate.reason))
        .collect();
    assert_eq!(
        by_montage,
        std::collections::BTreeMap::from([
            (0, "shot-start"),
            (5, "occlusion-onset"),
            (9, "occlusion-peak"),
            (11, "pre-hold"),
            (12, "hold-start"),
            (24, "hold-mid"),
            (36, "hold-end"),
            (47, "shot-end"),
        ]),
        "every index follows the synthetic clock, none is the Orbe list"
    );
}

/// AC8: selected events are image-free stable rows; during
/// the hold the views stay distinct although the pose
/// repeats; a correction bound to the original revision
/// invalidates only the patched shot's references.
#[test]
fn ac8_image_free_events_hold_views_and_cut_invalidation() {
    let plan = expand_default(7);
    let report = preview_review(&request(plan.document.clone(), None), &unlimited()).unwrap();
    for event in &report.events {
        assert_eq!(event.shot, "uno");
        assert_eq!(event.subject, "sol");
        assert_eq!(event.shot_range, [0, 84]);
        assert!(
            event
                .evidence_ref
                .starts_with(&format!("sai-review-evidence/v1:{}:", event.event_id))
        );
        assert!(!event.pose_digest.is_empty());
    }
    let hold_events: Vec<_> = report
        .events
        .iter()
        .filter(|event| [24, 42, 60].contains(&event.montage))
        .collect();
    assert_eq!(hold_events.len(), 3);
    assert!(hold_events.iter().all(|event| event.world == 24));
    assert!(
        hold_events
            .iter()
            .all(|event| event.pose_digest == hold_events[0].pose_digest),
        "the held pose repeats across the pause"
    );
    let hold_refs: Vec<&str> = hold_events
        .iter()
        .map(|event| {
            report
                .stills
                .iter()
                .find(|still| still.montage == event.montage)
                .unwrap()
                .reference
                .as_str()
        })
        .collect();
    assert_eq!(
        hold_refs
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3,
        "distinct views survive the repeated pose"
    );

    // Across a cut the selector names both sides of the
    // boundary, and patching one camera re-measures only
    // that shot (42 frames), reusing the other shot's facts.
    let cut = cut_document();
    let mut session = ReviewSession::new();
    let cut_report = session
        .preview(&request(cut.clone(), None), &unlimited())
        .unwrap();
    let montages = event_montages(&cut_report);
    assert!(
        montages.contains(&41),
        "last frame before the cut: {montages:?}"
    );
    assert!(
        montages.contains(&42),
        "first frame after the cut: {montages:?}"
    );
    assert!(
        !cut_report.omitted.is_empty(),
        "the two-shot candidate set overflows one page and says so"
    );

    let revision = document_revision(&cut, "sol", 7);
    let patch = CameraPatch {
        base_revision: revision,
        shot: Some("dos".to_string()),
        yaw_deg: 30,
    };
    let patched = apply_camera_patch(&cut, &patch, "sol", 7).unwrap();
    let patched_report = session
        .preview(&request(patched, None), &unlimited())
        .unwrap();
    assert_eq!(patched_report.counters.worlds_resolved, 0);
    assert!(patched_report.reuse.facts_reused, "shot uno facts survived");
    assert_eq!(
        patched_report.counters.projections, 42,
        "only the patched shot (42 frames) was re-measured"
    );
}
