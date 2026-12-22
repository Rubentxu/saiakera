//! SAI-181 regression through the public API: three
//! palettes against two roof silhouettes in one batch
//! (AC1), explicit framing with bounded picks and
//! image-free thumbnails plus an honest no-match (AC2),
//! palette-only geometry reuse, silhouette invalidation
//! and reorder replay (AC3), and the reversible selected
//! proposal with stale/product refusals before work (AC4).

use saiakera::concept_sheet::{
    CONCEPT_SCHEMA, ConceptAxes, ConceptRequest, ConceptSheetSession, FramingRule,
    INVALID_DISPLAY_LIMIT, INVALID_THUMBNAILS, NOTHING_TO_UNDO, PRODUCT_OVERFLOW,
    STALE_PROJECTED_BOUNDS, STALE_SOURCE, UNKNOWN_CONCEPT, installed_axes, installed_palettes,
    installed_silhouettes, replay_selected, source_revision, station_catalog,
};
use saiakera::geometry::Budget;
use saiakera::operation::OperationContext;
use saiakera::procedural::ResolutionCache;
use saiakera::scene::Meter;

fn build(request: &ConceptRequest) -> (ConceptSheetSession, OperationContext) {
    let catalog = station_catalog();
    let ctx = OperationContext::unlimited();
    let mut cache = ResolutionCache::new();
    let session =
        ConceptSheetSession::build(&catalog, request, &Budget::default(), &ctx, &mut cache)
            .unwrap();
    (session, ctx)
}

fn ids(session: &ConceptSheetSession) -> Vec<&str> {
    session
        .report()
        .candidates
        .iter()
        .map(|candidate| candidate.concept_id.as_str())
        .collect()
}

/// AC1: one base and two named axes return six stable
/// identities and measured bounds in one batch; changing
/// the display limit never reduces charged variation work.
#[test]
fn six_stable_concepts_in_one_batch_and_display_never_reduces_work() {
    let request = ConceptRequest::installed(7);
    let (session, ctx) = build(&request);
    let report = session.report();
    assert_eq!(report.schema, CONCEPT_SCHEMA);
    assert!(report.complete);
    assert_eq!(
        ids(&session),
        [
            "flat-canopy-dusk",
            "flat-canopy-dusk-painted",
            "flat-canopy-wet-night",
            "raised-canopy-dusk",
            "raised-canopy-dusk-painted",
            "raised-canopy-wet-night",
        ]
    );
    assert_eq!(report.counters.concepts, 6);
    assert_eq!(report.counters.charged_variants, 6);
    assert_eq!(report.counters.encodings, 0);
    assert_eq!(ctx.usage().calls.used, 1, "one host operation");
    assert_eq!(ctx.usage().variants.used, 6);
    for candidate in &report.candidates {
        let bounds = candidate.bounds.as_ref().expect("bounds measured");
        assert_eq!(
            bounds.geometry_fingerprint, candidate.geometry_fingerprint,
            "bounds bound to geometry: {}",
            candidate.concept_id
        );
        assert!(!candidate.geometry_fingerprint.is_empty());
        assert!(candidate.reference.starts_with("sai-batch-detail/v1:"));
    }
    let flat = session.candidate("flat-canopy-dusk").unwrap();
    let raised = session.candidate("raised-canopy-dusk").unwrap();
    assert!(
        raised.bounds.as_ref().unwrap().max[1] > flat.bounds.as_ref().unwrap().max[1],
        "raised roof measures taller: {} > {}",
        raised.bounds.as_ref().unwrap().max[1],
        flat.bounds.as_ref().unwrap().max[1]
    );

    // Display limit 2: same charged work, fewer rows shown.
    let mut narrow = ConceptRequest::installed(7);
    narrow.display_limit = 2;
    let (narrow_session, narrow_ctx) = build(&narrow);
    assert_eq!(narrow_session.report().counters.charged_variants, 6);
    assert_eq!(narrow_ctx.usage().variants.used, 6);
    assert_eq!(narrow_session.report().displayed_count, 2);
    assert_eq!(narrow_session.report().omitted_count, 4);
    assert_eq!(narrow_session.report().candidates.len(), 6);
}

/// AC2: explicit framing rule, at most three reasons and
/// three thumbnails; the incompatible envelope reports the
/// failed rule instead of a winner.
#[test]
fn framing_rule_bounds_picks_and_thumbnails_and_no_match_is_honest() {
    let mut request = ConceptRequest::installed(7);
    request.thumbnails = 3;
    let (session, _) = build(&request);
    let report = session.report();
    assert_eq!(report.status, "selected");
    assert_eq!(report.picks.len(), 3);
    for pick in &report.picks {
        assert!(!pick.reasons.is_empty());
        assert!(pick.reasons.len() <= 3, "at most three reasons retained");
        assert!(
            pick.reasons
                .iter()
                .any(|reason| reason == "fits-frame-envelope")
        );
    }
    assert_eq!(report.thumbnails.len(), 3);
    assert!(report.thumbnails.iter().all(|thumb| !thumb.encoded));
    assert_eq!(report.counters.thumbnails_rendered, 3);
    assert_eq!(report.counters.encodings, 0);
    assert!(report.failed_rule.is_none());

    // Deliberately incompatible: no silhouette fits.
    let mut incompatible = ConceptRequest::installed(7);
    incompatible.thumbnails = 3;
    incompatible.framing = FramingRule {
        id: "fits-frame-envelope".to_string(),
        max_size_m: [10.0, 2.0, 2.0],
    };
    let (session, _) = build(&incompatible);
    let report = session.report();
    assert_eq!(report.status, "no_match");
    assert!(report.picks.is_empty(), "no winner invented");
    assert!(report.thumbnails.is_empty());
    assert_eq!(report.failed_rule.as_deref(), Some("fits-frame-envelope"));
    assert_eq!(
        report.missing_capability.as_deref(),
        Some("thumbnail-without-pick")
    );
    assert!(
        report
            .candidates
            .iter()
            .all(|candidate| !candidate.fits_frame)
    );

    // Negative controls refuse before evaluation.
    let catalog = station_catalog();
    let mut bad = ConceptRequest::installed(7);
    bad.thumbnails = 4;
    let err = ConceptSheetSession::build(
        &catalog,
        &bad,
        &Budget::default(),
        &OperationContext::unlimited(),
        &mut ResolutionCache::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, INVALID_THUMBNAILS);

    let mut bad = ConceptRequest::installed(7);
    bad.display_limit = 7;
    let err = ConceptSheetSession::build(
        &catalog,
        &bad,
        &Budget::default(),
        &OperationContext::unlimited(),
        &mut ResolutionCache::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, INVALID_DISPLAY_LIMIT);
}

/// AC3: palette-only switch reuses geometry (one
/// fingerprint, cache hits counted); a silhouette edit
/// invalidates projected bounds; reordered axes replay the
/// selection with same seed, companions and material keys.
#[test]
fn palette_reuse_silhouette_invalidation_and_reorder_replay() {
    let request = ConceptRequest::installed(7);
    let (mut session, _) = build(&request);
    let report = session.report();
    assert_eq!(
        report.counters.generations, 2,
        "one geometry per silhouette"
    );
    assert_eq!(
        report.counters.cache_hits, 4,
        "palette copies reuse geometry"
    );
    assert_eq!(report.counters.visits, 6);

    let dusk = session.candidate("flat-canopy-dusk").unwrap().clone();
    let wet = session.candidate("flat-canopy-wet-night").unwrap().clone();
    assert_eq!(dusk.geometry_fingerprint, wet.geometry_fingerprint);
    assert_ne!(dusk.look_fingerprint, wet.look_fingerprint);
    assert_eq!(dusk.bounds, wet.bounds);
    assert!(
        !dusk.cache_hit && wet.cache_hit,
        "first copy generates, palette copies hit"
    );
    assert_ne!(
        dusk.material_keys["platform"], wet.material_keys["platform"],
        "palette switch rotates material keys only"
    );

    // Projected bounds are bound to their fingerprint: the
    // raised silhouette's fingerprint denies flat bounds.
    let raised = session.candidate("raised-canopy-dusk").unwrap().clone();
    let ok = session
        .bounds_for("flat-canopy-dusk", &dusk.geometry_fingerprint)
        .unwrap();
    assert_eq!(ok, dusk.bounds.clone().unwrap());
    let err = session
        .bounds_for("flat-canopy-dusk", &raised.geometry_fingerprint)
        .unwrap_err();
    assert_eq!(err.code, STALE_PROJECTED_BOUNDS);

    // Reorder inputs: reversed axes, same sheet, same replay.
    let first = session.select("raised-canopy-wet-night").unwrap();
    let mut reversed_axes = installed_axes();
    reversed_axes.silhouettes.reverse();
    reversed_axes.palettes.reverse();
    let mut reordered = ConceptRequest::installed(7);
    reordered.axes = reversed_axes;
    let (mut reordered_session, _) = build(&reordered);
    assert_eq!(
        reordered_session.report().sheet_revision,
        session.report().sheet_revision,
        "axis order never rotates the sheet"
    );
    assert_eq!(ids(&reordered_session), ids(&session));
    let replayed_proposal = reordered_session.select("raised-canopy-wet-night").unwrap();
    assert_eq!(replayed_proposal.fingerprint, first.fingerprint);
    assert_eq!(replayed_proposal.seed, first.seed);
    assert_eq!(replayed_proposal.companions, first.companions);
    assert_eq!(replayed_proposal.material_keys, first.material_keys);

    let proof = replay_selected(&station_catalog(), &first, &Budget::default()).unwrap();
    assert_eq!(proof.seed, 7);
    assert_eq!(proof.geometry_fingerprint, first.geometry_fingerprint);
    assert_eq!(proof.look_fingerprint, first.look_fingerprint);
    assert_eq!(proof.companions, first.companions);
    assert_eq!(proof.material_keys, first.material_keys);
    assert!(
        !proof.companions.is_empty(),
        "station companions (composed bench) travel with the replay"
    );

    // Editing the silhouette delta diverges from the minted
    // claim: replay refuses instead of blessing the edit.
    let mut edited = first.clone();
    edited.delta.parameters.insert(
        "canopy_y".to_string(),
        saiakera::procedural::ParamValue::Length(Meter(4.40)),
    );
    let err = replay_selected(&station_catalog(), &edited, &Budget::default()).unwrap_err();
    assert_eq!(err.code, "replay_mismatch");
}

/// AC4: editable proposal with bounded reference and
/// omitted count; undo restores the previous fingerprint;
/// stale source and excessive product refuse before work.
#[test]
fn proposal_undo_and_pre_expansion_refusals() {
    let mut request = ConceptRequest::installed(7);
    request.display_limit = 2;
    let (mut session, _) = build(&request);

    let first = session.select("flat-canopy-dusk").unwrap();
    assert_eq!(first.omitted_count, 4);
    assert!(
        first
            .reference
            .starts_with("sai-batch-detail/v1:flat-canopy-dusk:")
    );
    assert_eq!(
        first.delta.parameters["canopy_y"],
        saiakera::procedural::ParamValue::Length(Meter(3.85))
    );
    assert!(!first.companions.is_empty());
    let reopened = session.reopen(&first.reference).unwrap();
    assert_eq!(reopened.fingerprint.to_string(), first.geometry_fingerprint);
    assert_eq!(
        session.current_fingerprint(),
        Some(first.fingerprint.as_str())
    );

    let second = session.select("flat-canopy-dusk-painted").unwrap();
    assert_ne!(second.fingerprint, first.fingerprint);
    let undone = session.undo().unwrap();
    assert_eq!(
        undone.fingerprint, first.fingerprint,
        "undo restores exactly"
    );
    assert_eq!(
        session.current_fingerprint(),
        Some(first.fingerprint.as_str())
    );
    // Only one step stands in history now.
    let err = session.undo().unwrap_err();
    assert_eq!(err.code, NOTHING_TO_UNDO);

    let err = session.select("no-such-concept").unwrap_err();
    assert_eq!(err.code, UNKNOWN_CONCEPT);
    let err = session.reopen("sai-batch-detail/v1:ghost:00").unwrap_err();
    assert_eq!(err.code, "foreign_detail_reference");

    // Stale source refuses before any charge.
    let catalog = station_catalog();
    let ctx = OperationContext::unlimited();
    let mut stale = ConceptRequest::installed(7);
    stale.expected_source_revision = Some("0".repeat(64));
    let err = ConceptSheetSession::build(
        &catalog,
        &stale,
        &Budget::default(),
        &ctx,
        &mut ResolutionCache::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, STALE_SOURCE);
    assert_eq!(ctx.usage().calls.used, 0, "stale rejects before expansion");
    assert_eq!(ctx.usage().variants.used, 0);

    // The current source revision is accepted.
    let mut current = ConceptRequest::installed(7);
    current.expected_source_revision = Some(source_revision(&catalog).unwrap());
    let (session, _) = build(&current);
    assert_eq!(
        session.report().source_revision,
        current.expected_source_revision.clone().unwrap()
    );

    // Excessive Cartesian product refuses from lengths alone.
    let ctx = OperationContext::unlimited();
    let mut huge = ConceptRequest::installed(7);
    huge.axes = ConceptAxes {
        silhouettes: installed_silhouettes(),
        palettes: (0..300)
            .map(|index| {
                let mut palette = installed_palettes()[0].clone();
                palette.id = format!("palette-{index}");
                palette
            })
            .collect(),
    };
    let err = ConceptSheetSession::build(
        &catalog,
        &huge,
        &Budget::default(),
        &ctx,
        &mut ResolutionCache::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, PRODUCT_OVERFLOW);
    assert_eq!(
        ctx.usage().variants.used,
        0,
        "product rejects before expansion"
    );
}

/// Wire shape: the serialized report is the bounded summary
/// (no retained assets), in English contract terms.
#[test]
fn wire_shape_is_bounded_summary() {
    let (session, _) = build(&ConceptRequest::installed(7));
    let value = serde_json::to_value(session.report()).unwrap();
    assert_eq!(value["schema"], CONCEPT_SCHEMA);
    assert_eq!(value["status"], "selected");
    assert_eq!(value["counters"]["charged_variants"], 6);
    assert_eq!(value["counters"]["encodings"], 0);
    assert_eq!(value["picks"].as_array().unwrap().len(), 3);
    assert!(value.get("assets").is_none(), "summary is bounded");
    let serialized = serde_json::to_string(&value).unwrap();
    assert!(
        serialized.len() < 65536,
        "bounded summary, got {} bytes",
        serialized.len()
    );
}
