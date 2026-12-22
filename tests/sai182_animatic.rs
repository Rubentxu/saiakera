//! SAI-182 regression: play and retime a storyboard as an
//! animatic without re-rendering the shot. First check (the
//! Orbe board over `[0,84)`): held ranges `[0,13) [13,19)
//! [19,23) [23,24) [24,42) [42,60) [60,83) [83,84)` from the
//! eight SAI-153 events, on the SAI-177 board, the external
//! encoder and the SAI-159 job controls.

use saiakera::animatic::{
    AnimaticProfile, AnimaticRange, AnimaticSession, AnimaticTimeline, EMPTY_HOLD, GapPolicy,
    INVALID_ANIMATIC, INVALID_SOURCE_PANEL, MISSING_FIRST_FRAME, NOTHING_TO_UNDO, OUTPUT_TOO_LONG,
    RANGE_GAP, RANGE_OVERLAP, STALE_ANIMATIC_REVISION, STILL_UNAVAILABLE, decode_still_rgba,
    output_frames_for, source_boundary_output_tick, validate_ranges,
};
use saiakera::film::{
    FrameRate, Interpolation, Shot, ShotId, ShotTimeMapping, TimeRate, TimeSegment,
};
use saiakera::headless_encode::{decode_all_frames, discover_encoder};
use saiakera::modules::rehearsal::Rehearsal;
use saiakera::operation::{CancellationToken, OPERATION_CANCELLED, OperationContext};
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::storyboard::{StoryboardRequest, StoryboardSession};
use std::collections::BTreeMap;
use std::path::PathBuf;

const EXPECTED_RANGES: [(u32, u32); 8] = [
    (0, 13),
    (13, 19),
    (19, 23),
    (23, 24),
    (24, 42),
    (42, 60),
    (60, 83),
    (83, 84),
];

fn expand_default(seed: u64) -> saiakera::procedural::orrery::OrreryPlan {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    resolved.expand(seed).unwrap()
}

fn board_request(document: Rehearsal, limit: u32) -> StoryboardRequest {
    StoryboardRequest {
        document,
        subject: "sol".to_string(),
        seed: 7,
        limit,
        look: "neutral".to_string(),
        cursor: None,
        dialogue: BTreeMap::new(),
        expected_revision: None,
    }
}

fn unlimited() -> OperationContext {
    OperationContext::unlimited()
}

fn segment(local_start: u32, local_end: u32, rate: TimeRate, world_at_start: i64) -> TimeSegment {
    TimeSegment {
        local_start,
        local_end,
        rate,
        world_at_start,
    }
}

/// The Orbe document cut in two at montage 42 (SAI-177
/// fixture): a declared zero-rate world hold spans the cut.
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

fn built_board(document: Rehearsal) -> (StoryboardSession, FrameRate) {
    let rate = document.film.rate();
    let mut session = StoryboardSession::new();
    session
        .build_manifest(&board_request(document, 8), &unlimited())
        .unwrap();
    (session, rate)
}

fn range_pairs(manifest: &saiakera::animatic::AnimaticManifest) -> Vec<(u32, u32)> {
    manifest
        .ranges
        .iter()
        .map(|range| (range.source_start, range.source_end))
        .collect()
}

/// AC1: the SDK manifest is published before encoding,
/// covers `[0,84)` exactly once on the first check, and a
/// missing first frame, gap, overlap, zero hold or invalid
/// source refuses located — or fills only under the named
/// explicit policy, disclosed per fill.
#[test]
fn animatic_ac1_manifest_exact_coverage_and_located_refusals() {
    let plan = expand_default(7);
    let (board, rate) = built_board(plan.document.clone());
    let mut session = AnimaticSession::new();
    let manifest = session
        .build(&board, rate, rate, GapPolicy::Refuse)
        .unwrap()
        .clone();
    assert_eq!(manifest.schema, "saiakera.animatic.v1");
    assert_eq!(manifest.artifact_kind, "animatic");
    assert!(!manifest.certifies_continuous_action);
    assert!(!manifest.approves_take);
    assert_eq!(manifest.total_source_frames, 84);
    assert_eq!(range_pairs(&manifest), EXPECTED_RANGES.to_vec());
    assert_eq!(manifest.output_frames, 84);
    assert_eq!(manifest.output_ranges.len(), 8);
    for (position, &(start, end)) in EXPECTED_RANGES.iter().enumerate() {
        assert_eq!(manifest.output_range(position).unwrap(), [start, end]);
        assert_eq!(manifest.panel_at_source(start).unwrap(), position);
        assert_eq!(manifest.panel_at_source(end - 1).unwrap(), position);
        assert_eq!(manifest.panel_at_output(start).unwrap(), position);
    }
    assert_eq!(manifest.duration.frames, 84);
    assert_eq!(manifest.duration.seconds_numerator, 7);
    assert_eq!(manifest.duration.seconds_denominator, 2);
    assert_eq!(manifest.duration.seconds, 3.5);
    assert_eq!(manifest.distinct_source_stills, 8);
    assert_eq!(manifest.held_source_frames, 76);
    assert!(manifest.fills.is_empty());
    assert_eq!(board.rasterizations(), 0, "the manifest draws nothing");

    let base = manifest.ranges.clone();
    let total = 84;
    // Missing first frame: refuse, extend_previous still
    // refuses (no previous), extend_next fills disclosed.
    let dropped: Vec<AnimaticRange> = base[1..].to_vec();
    let err = validate_ranges(&dropped, total, GapPolicy::Refuse).unwrap_err();
    assert_eq!(err.code, MISSING_FIRST_FRAME);
    assert_eq!(err.path.as_deref(), Some("ranges[0].source_start"));
    let err = validate_ranges(&dropped, total, GapPolicy::ExtendPrevious).unwrap_err();
    assert_eq!(err.code, MISSING_FIRST_FRAME);
    let (filled, fills) = validate_ranges(&dropped, total, GapPolicy::ExtendNext).unwrap();
    assert_eq!(filled[0].source_start, 0);
    assert_eq!(fills.len(), 1);
    assert_eq!((fills[0].start, fills[0].end), (0, 13));

    // Internal gap [18,19): refuse by default, fill either way.
    let mut gapped = base.clone();
    gapped[1].source_end = 18;
    let err = validate_ranges(&gapped, total, GapPolicy::Refuse).unwrap_err();
    assert_eq!(err.code, RANGE_GAP);
    assert_eq!(err.path.as_deref(), Some("ranges[2].source_start"));
    let (filled, fills) = validate_ranges(&gapped, total, GapPolicy::ExtendPrevious).unwrap();
    assert_eq!(filled[1].source_end, 19);
    assert_eq!((fills[0].start, fills[0].end), (18, 19));
    let (filled, fills) = validate_ranges(&gapped, total, GapPolicy::ExtendNext).unwrap();
    assert_eq!(filled[2].source_start, 18);
    assert_eq!(fills[0].panel_index, 2);

    // Overlap always refuses, under every policy.
    let mut overlapped = base.clone();
    overlapped[1].source_end = 20;
    for policy in [
        GapPolicy::Refuse,
        GapPolicy::ExtendPrevious,
        GapPolicy::ExtendNext,
    ] {
        let err = validate_ranges(&overlapped, total, policy).unwrap_err();
        assert_eq!(err.code, RANGE_OVERLAP);
    }

    // Zero-length hold and invalid sources refuse located.
    let mut empty = base.clone();
    empty[3].source_end = 23;
    let err = validate_ranges(&empty, total, GapPolicy::ExtendNext).unwrap_err();
    assert_eq!(err.code, EMPTY_HOLD);
    let mut foreign = base.clone();
    foreign[2].source_montage = 24;
    let err = validate_ranges(&foreign, total, GapPolicy::Refuse).unwrap_err();
    assert_eq!(err.code, INVALID_SOURCE_PANEL);
    let mut duplicate = base.clone();
    duplicate[2].panel_index = duplicate[1].panel_index;
    let err = validate_ranges(&duplicate, total, GapPolicy::Refuse).unwrap_err();
    assert_eq!(err.code, INVALID_SOURCE_PANEL);
    let err = GapPolicy::from_word("smear").unwrap_err();
    assert_eq!(err.code, INVALID_ANIMATIC);

    // The timeline constructor carries the same refusals.
    let timeline = AnimaticTimeline::from_ranges(
        gapped,
        total,
        manifest.source_revision.clone(),
        manifest.board_revision.clone(),
        rate,
        rate,
        GapPolicy::Refuse,
    )
    .unwrap_err();
    assert_eq!(timeline.code, RANGE_GAP);
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mut sum = 0u64;
    let mut count = 0u64;
    for (x, y) in a.chunks(4).zip(b.chunks(4)) {
        for channel in 0..3 {
            sum += u64::from((i32::from(x[channel]) - i32::from(y[channel])).unsigned_abs() as u8);
            count += 1;
        }
    }
    sum as f64 / count.max(1) as f64
}

/// AC2: the encoded animatic decodes to 84 frames at 24 fps
/// (3.5 s), every panel transition validates against the
/// held stills — the one-frame hold at F23 included — using
/// at most eight source stills and zero new scene renders.
#[test]
fn animatic_ac2_encode_decode_transitions_zero_scene_renders() {
    let profile_default = AnimaticProfile::board_surface(FrameRate {
        numerator: 24,
        denominator: 1,
    });
    if discover_encoder(&profile_default.encoder).is_none() {
        // Explicit absence: encoding refuses encoder_unavailable.
        let plan = expand_default(7);
        let (board, rate) = built_board(plan.document.clone());
        let mut session = AnimaticSession::new();
        session
            .build(&board, rate, rate, GapPolicy::Refuse)
            .unwrap();
        let profile = AnimaticProfile::board_surface(rate);
        let err = session
            .encode(&board, &profile, &unlimited(), &mut |_| {})
            .unwrap_err();
        assert_eq!(err.code, saiakera::headless_encode::ENCODER_UNAVAILABLE);
        return;
    }
    let plan = expand_default(7);
    let (mut board, rate) = built_board(plan.document.clone());
    let manifest_board = board.view().unwrap();
    let mut session = AnimaticSession::new();
    let manifest = session
        .build(&board, rate, rate, GapPolicy::Refuse)
        .unwrap()
        .clone();
    // Negative control first: no materialized stills, no encode.
    let profile = AnimaticProfile::board_surface(manifest.output_rate);
    let err = session
        .encode(&board, &profile, &unlimited(), &mut |_| {})
        .unwrap_err();
    assert_eq!(err.code, STILL_UNAVAILABLE);
    assert_eq!(board.rasterizations(), 0);

    for panel in &manifest_board.panels {
        board.materialize(panel.index, &unlimited()).unwrap();
    }
    assert_eq!(board.rasterizations(), 8);
    let report = session
        .encode(&board, &profile, &unlimited(), &mut |_| {})
        .unwrap();
    assert_eq!(report.artifact_kind, "animatic");
    assert!(!report.certifies_continuous_action);
    assert!(!report.approves_take);
    assert_eq!(report.counters.scene_renders, 0);
    assert_eq!(
        report.counters.still_decodes, 8,
        "at most eight source stills"
    );
    assert_eq!(report.counters.frames_encoded, 84);
    assert_eq!(report.counters.rasterizations_before, 8);
    assert_eq!(
        report.counters.rasterizations_after, 8,
        "warm board: no new draws"
    );
    assert_eq!(report.coverage.distinct_source_stills, 8);
    assert_eq!(
        report.coverage.held_frames, 76,
        "84 shown, 8 distinct, 76 held repeats"
    );
    assert!(!report.coverage.continuous_action_verified);
    assert_eq!(report.duration.seconds, 3.5);
    assert_eq!(board.rasterizations(), 8, "encoding drew no scene frame");

    // Warm repeat: decode cache serves every still.
    let warm = session
        .encode(&board, &profile, &unlimited(), &mut |_| {})
        .unwrap();
    assert_eq!(warm.counters.scene_renders, 0);
    assert_eq!(warm.counters.still_decodes, 0);
    assert_eq!(warm.counters.decode_cache_hits, 8);

    let movie = session.last_complete().unwrap().bytes.clone();
    let decoded = decode_all_frames(&movie, profile.width, profile.height).unwrap();
    assert_eq!(decoded.len(), 84, "84 decoded frames at 24 fps = 3.5 s");
    // Independent transition validation against the source
    // stills decoded from the board JPEGs alone.
    let mut stills: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    for range in &manifest.ranges {
        let jpeg = board
            .encoded_still_bytes(range.panel_index)
            .unwrap()
            .to_vec();
        stills.insert(
            range.panel_index,
            decode_still_rgba(&jpeg, profile.width, profile.height).unwrap(),
        );
    }
    for (output, frame) in decoded.iter().enumerate() {
        let expected_panel = manifest.panel_at_output(output as u32).unwrap();
        let expected = &stills[&expected_panel];
        let dist_expected = mean_abs_diff(frame, expected);
        assert!(
            dist_expected < 14.0,
            "output {output} matches panel {expected_panel} still (dist {dist_expected:.2})"
        );
        for range in &manifest.ranges {
            if range.panel_index == expected_panel {
                continue;
            }
            let dist_other = mean_abs_diff(frame, &stills[&range.panel_index]);
            assert!(
                dist_expected < dist_other,
                "output {output} is nearer panel {} ({} < {})",
                range.panel_index,
                dist_expected,
                dist_other
            );
        }
    }
    // The one-frame hold explicitly: F23 shows panel 3 alone.
    assert_eq!(manifest.panel_at_output(23).unwrap(), 3);
    assert_eq!(manifest.panel_at_output(24).unwrap(), 4);
}

/// AC3: move one edit edge by one frame, undo, and compare
/// panel mapping and media duration. A world hold never
/// stops montage time, and a second fixture with a cut at a
/// fractional rate stays within one output tick.
#[test]
fn animatic_ac3_retime_move_undo_world_hold_and_fractional_tick() {
    let plan = expand_default(7);
    let (board, rate) = built_board(plan.document.clone());
    let mut session = AnimaticSession::new();
    let before = session
        .build(&board, rate, rate, GapPolicy::Refuse)
        .unwrap()
        .clone();
    assert_eq!(before.panel_at_source(24).unwrap(), 4);

    // Move edge 4 (boundary 24) one frame late: F24 now
    // shows panel 3; total duration does not move.
    let moved = session
        .move_edge(4, 25, &before.animatic_revision)
        .unwrap()
        .clone();
    assert_eq!(moved.edit_count, 1);
    assert_ne!(moved.animatic_revision, before.animatic_revision);
    assert_ne!(moved.manifest_digest, before.manifest_digest);
    assert_eq!(
        (moved.ranges[3].source_start, moved.ranges[3].source_end),
        (23, 25)
    );
    assert_eq!(
        (moved.ranges[4].source_start, moved.ranges[4].source_end),
        (25, 42)
    );
    assert_eq!(moved.panel_at_source(24).unwrap(), 3);
    assert_eq!(moved.panel_at_source(25).unwrap(), 4);
    assert_eq!(moved.total_source_frames, before.total_source_frames);
    assert_eq!(moved.output_frames, before.output_frames);
    assert_eq!(
        moved.duration, before.duration,
        "internal retime preserves duration"
    );

    // Stale revision and emptying moves refuse located.
    let err = session
        .move_edge(4, 26, &before.animatic_revision)
        .unwrap_err();
    assert_eq!(err.code, STALE_ANIMATIC_REVISION);
    let live = session.animatic_revision().unwrap();
    let err = session.move_edge(4, 42, &live).unwrap_err();
    assert_eq!(err.code, EMPTY_HOLD, "the later hold would empty");
    let err = session.move_edge(4, 23, &live).unwrap_err();
    assert_eq!(err.code, EMPTY_HOLD, "the earlier hold would empty");

    // Undo restores the exact first-check manifest.
    let undone = session.undo_edge(&live).unwrap().clone();
    assert_eq!(undone.ranges, before.ranges);
    assert_eq!(undone.output_ranges, before.output_ranges);
    assert_eq!(undone.manifest_digest, before.manifest_digest);
    assert_eq!(undone.animatic_revision, before.animatic_revision);
    assert_eq!(undone.edit_count, 0);
    assert_eq!(undone.panel_at_source(24).unwrap(), 4);
    let err = session.undo_edge(&undone.animatic_revision).unwrap_err();
    assert_eq!(err.code, NOTHING_TO_UNDO);

    // World hold over a cut: montage ranges keep advancing
    // while the sampled world frame repeats (world 24).
    let (cut_board, cut_rate) = built_board(cut_document());
    let mut cut_session = AnimaticSession::new();
    let cut_manifest = cut_session
        .build(&cut_board, cut_rate, cut_rate, GapPolicy::Refuse)
        .unwrap()
        .clone();
    let held_world: Vec<&AnimaticRange> = cut_manifest
        .ranges
        .iter()
        .filter(|range| range.world == 24)
        .collect();
    assert!(
        held_world.len() >= 2,
        "the held world frame backs several panels: {:?}",
        held_world
            .iter()
            .map(|r| (r.source_start, r.source_end))
            .collect::<Vec<_>>()
    );
    for frame in [24, 30, 41, 42, 50] {
        assert!(
            cut_manifest.panel_at_source(frame).is_ok(),
            "montage frame {frame} stays covered through the world hold"
        );
    }
    // Distinct panels, disjoint advancing ranges, same world.
    for pair in held_world.windows(2) {
        assert!(pair[0].source_end <= pair[1].source_start);
        assert_ne!(pair[0].panel_index, pair[1].panel_index);
    }

    // Fractional fixture: same cut film at 24000/1001 read
    // out at exactly 24/1. Every boundary lands within one
    // output tick of its exact rational tick. The board
    // panels are rate-independent frame indices, so the
    // timeline is built from the cut board's panels at the
    // fractional source rate (the rehearsal v1 path itself
    // still declares integer fps; the animatic clocks are
    // exact rational parameters of the timeline).
    let frac_rate = FrameRate {
        numerator: 24000,
        denominator: 1001,
    };
    let out_rate = FrameRate {
        numerator: 24,
        denominator: 1,
    };
    let cut_panels = cut_board.view().unwrap().panels;
    let frac =
        AnimaticTimeline::from_panels(&cut_panels, 84, frac_rate, out_rate, GapPolicy::Refuse)
            .unwrap()
            .manifest()
            .clone();
    assert_eq!(
        frac.output_frames,
        output_frames_for(84, frac_rate, out_rate)
    );
    assert_eq!(
        frac.output_frames, 85,
        "84 frames at 24000/1001 cover 85 ticks at 24/1"
    );
    assert_eq!(
        frac.panel_at_output(84).unwrap(),
        frac.ranges.last().unwrap().panel_index
    );
    for (position, range) in frac.ranges.iter().enumerate() {
        let exact = source_boundary_output_tick(range.source_start, frac_rate, out_rate);
        let mapped = frac.output_range(position).unwrap();
        // An empty output slot (start == end) also starts at
        // its exact tick; both readings share the start tick.
        let tick = mapped[0];
        assert!(
            tick.abs_diff(exact) <= 1,
            "range {position} starts at mapped tick {tick}, exact {exact} (within one tick)"
        );
    }
    let exact_seconds = 84.0 * 1001.0 / 24000.0;
    assert!(
        (frac.duration.seconds - exact_seconds).abs() < 1.0 / 24.0,
        "output duration {} stays within one tick of exact {exact_seconds}",
        frac.duration.seconds
    );
}

fn frames_amount(value: u64) -> saiakera::budget::Amount {
    saiakera::budget::Amount {
        amount_value: value,
        unit: "frames".to_string(),
    }
}

/// AC4: cancellation preserves the last complete version —
/// direct encode keeps its retained movie, and the job
/// ledger keeps the earlier complete artifact byte-identical
/// while the cancelled generation publishes nothing. The
/// artifact is labelled animatic and never certifies
/// continuous action.
#[test]
fn animatic_ac4_cancel_preserves_last_complete_and_job_artifact() {
    let plan = expand_default(7);
    let (mut board, rate) = built_board(plan.document.clone());
    let mut session = AnimaticSession::new();
    let manifest = session
        .build(&board, rate, rate, GapPolicy::Refuse)
        .unwrap()
        .clone();
    let profile = AnimaticProfile::board_surface(manifest.output_rate);
    if discover_encoder(&profile.encoder).is_none() {
        let err = session
            .encode(&board, &profile, &unlimited(), &mut |_| {})
            .unwrap_err();
        assert_eq!(err.code, saiakera::headless_encode::ENCODER_UNAVAILABLE);
        return;
    }
    for panel in &manifest.ranges {
        board.materialize(panel.panel_index, &unlimited()).unwrap();
    }
    let complete = session
        .encode(&board, &profile, &unlimited(), &mut |_| {})
        .unwrap();
    let kept_digest = complete.movie_digest.clone();
    let kept_bytes = session.last_complete().unwrap().bytes.clone();

    // Cancel mid-feed through the shared token: no bytes, no
    // replacement of the retained completion.
    let token = CancellationToken::new();
    let hook_token = token.clone();
    let ctx = OperationContext::with_token(token, 1_000_000);
    let cancelled = session.encode(&board, &profile, &ctx, &mut |frame| {
        if frame == 10 {
            hook_token.cancel();
        }
    });
    let err = cancelled.unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);
    let retained = session.last_complete().unwrap();
    assert_eq!(retained.report.movie_digest, kept_digest);
    assert_eq!(
        retained.bytes, kept_bytes,
        "last complete version preserved"
    );

    // Job ledger: a complete v1, a conflicting v2 submit
    // under the same key, then a cancelled v2 generation.
    use saiakera::animatic::{AnimaticBackend, animatic_intention};
    use saiakera::jobs::{IDEMPOTENCY_CONFLICT, JobGrant, JobState, RenderBackend, verify_receipt};
    const PROJECT: &str = "sai182-animatic";
    const DATE: &str = "2026-12-22";
    const EXPIRES: &str = "2027-06-30";
    let dir: PathBuf = std::env::temp_dir().join(format!("sai182-animatic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store =
        saiakera::jobs::JobStore::open(dir.join("jobs"), PROJECT, frames_amount(100_000)).unwrap();
    let owner = JobGrant::owner("director");

    let intention1 = animatic_intention(
        PROJECT,
        "director",
        "animatic-key",
        "rev-sai182-v1",
        &manifest,
        &profile,
        frames_amount(84),
        EXPIRES,
    );
    let submitted1 = store.submit(&intention1, &owner, DATE).unwrap();
    assert!(submitted1.created);
    let mut backend1: AnimaticBackend = session.job_backend(&board, &profile).unwrap();
    assert_eq!(backend1.name(), intention1.backend);
    assert!(backend1.name().starts_with("animatic-v1-"));
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let done1 = store
        .execute(
            &submitted1.view.job_id,
            &owner,
            &mut backend1,
            &unlimited(),
            DATE,
            &mut hook,
        )
        .unwrap();
    assert!(done1.rendered);
    verify_receipt(&done1.receipt, &done1.handle).unwrap();
    let opened1 = store.open_artifact(&done1.handle, &owner, DATE).unwrap();
    let movie1 = std::fs::read(&opened1).unwrap();
    assert!(movie1.len() > 1000);
    assert_eq!(&movie1[4..8], b"ftyp", "job artifact is a movie file");

    // Retime one frame: same key, changed bound backend.
    let revision = session.animatic_revision().unwrap();
    let manifest2 = session.move_edge(4, 25, &revision).unwrap().clone();
    assert_ne!(manifest2.manifest_digest, manifest.manifest_digest);
    let intention2_same_key = animatic_intention(
        PROJECT,
        "director",
        "animatic-key",
        "rev-sai182-v1",
        &manifest2,
        &profile,
        frames_amount(84),
        EXPIRES,
    );
    let conflict = store
        .submit(&intention2_same_key, &owner, DATE)
        .unwrap_err();
    assert_eq!(conflict.code, IDEMPOTENCY_CONFLICT);

    let intention2 = animatic_intention(
        PROJECT,
        "director",
        "animatic-key-2",
        "rev-sai182-v1",
        &manifest2,
        &profile,
        frames_amount(84),
        EXPIRES,
    );
    let submitted2 = store.submit(&intention2, &owner, DATE).unwrap();
    let token2 = CancellationToken::new();
    let hook_token2 = token2.clone();
    let mut backend2 = session
        .job_backend(&board, &profile)
        .unwrap()
        .with_frame_hook(move |frame| {
            if frame == 10 {
                hook_token2.cancel();
            }
        });
    let ctx2 = OperationContext::with_token(token2, 1_000_000);
    let mut hook2 = |_: saiakera::jobs::ExecPoint| Ok(());
    let cancelled2 = store.execute(
        &submitted2.view.job_id,
        &owner,
        &mut backend2,
        &ctx2,
        DATE,
        &mut hook2,
    );
    let err2 = cancelled2.unwrap_err();
    assert_eq!(err2.code, OPERATION_CANCELLED);
    let unknown = store.status(&submitted2.view.job_id, &owner).unwrap();
    assert_eq!(
        unknown.state,
        JobState::Unknown,
        "cancellation fences as uncertain"
    );
    assert!(unknown.artifact.is_none());
    let cancelled_view = store
        .cancel(
            &submitted2.view.job_id,
            &owner,
            DATE,
            "animatic-cancel-check",
        )
        .unwrap();
    assert!(cancelled_view.applied);
    let artifact2 = dir
        .join("jobs")
        .join("artifacts")
        .join(format!("{}.bin", submitted2.view.job_id));
    assert!(
        !artifact2.exists(),
        "cancelled generation publishes no artifact"
    );

    // The earlier complete version survives byte-identical.
    let reopened = store.open_artifact(&done1.handle, &owner, DATE).unwrap();
    assert_eq!(std::fs::read(&reopened).unwrap(), movie1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// DoD CLI journey: the installed binary publishes the
/// manifest with zero draws, encodes a labelled movie to a
/// new destination, refuses an existing destination and
/// refuses an unknown gap policy.
#[test]
fn animatic_cli_manifest_encode_and_destination_guard() {
    let plan = expand_default(7);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("sai182-animatic-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = env!("CARGO_BIN_EXE_saiakera");

    let wire = serde_json::json!({
        "document": plan.document,
        "subject": "sol",
        "seed": 7,
    });
    let request_path = dir.join("animatic.json");
    std::fs::write(&request_path, serde_json::to_string(&wire).unwrap()).unwrap();
    let manifest_out = std::process::Command::new(bin)
        .args(["animatic", request_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(manifest_out.status.success(), "manifest run succeeds");
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_out.stdout).unwrap();
    assert_eq!(manifest["schema"], "saiakera.animatic.v1");
    assert_eq!(manifest["artifact_kind"], "animatic");
    assert_eq!(manifest["certifies_continuous_action"], false);
    assert_eq!(manifest["total_source_frames"], 84);
    assert_eq!(manifest["output_frames"], 84);
    let ranges = manifest["ranges"].as_array().unwrap();
    assert_eq!(ranges.len(), 8);
    for (range, &(start, end)) in ranges.iter().zip(EXPECTED_RANGES.iter()) {
        assert_eq!(range["source_start"], start);
        assert_eq!(range["source_end"], end);
    }

    let bad_wire = serde_json::json!({
        "document": plan.document,
        "subject": "sol",
        "seed": 7,
        "gap_policy": "smear",
    });
    let bad_path = dir.join("bad.json");
    std::fs::write(&bad_path, serde_json::to_string(&bad_wire).unwrap()).unwrap();
    let bad_out = std::process::Command::new(bin)
        .args(["animatic", bad_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!bad_out.status.success(), "unknown gap policy refuses");

    if discover_encoder("libx264").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let movie_path = dir.join("board.mp4");
    let encode_out = std::process::Command::new(bin)
        .args([
            "animatic",
            request_path.to_str().unwrap(),
            movie_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        encode_out.status.success(),
        "encode run succeeds: {}",
        String::from_utf8_lossy(&encode_out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&encode_out.stdout).unwrap();
    assert_eq!(report["artifact_kind"], "animatic");
    assert_eq!(report["certifies_continuous_action"], false);
    assert_eq!(report["output_frames"], 84);
    assert_eq!(report["counters"]["scene_renders"], 0);
    assert_eq!(report["counters"]["still_decodes"], 8);
    assert_eq!(report["coverage"]["distinct_source_stills"], 8);
    assert_eq!(report["coverage"]["continuous_action_verified"], false);
    assert!(movie_path.exists());
    let again = std::process::Command::new(bin)
        .args([
            "animatic",
            request_path.to_str().unwrap(),
            movie_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!again.status.success(), "existing destination is protected");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Negative profile controls keep stable codes, and the
/// bounded output refuses a timeline over the frame bound.
#[test]
fn animatic_negative_profile_and_output_bounds() {
    let mut bad = AnimaticProfile::board_surface(FrameRate {
        numerator: 24,
        denominator: 1,
    });
    bad.width = 575;
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, saiakera::animatic::INVALID_ANIMATIC_PROFILE);
    assert_eq!(err.path.as_deref(), Some("profile.pixel_format"));
    bad.width = 576;
    bad.output_rate = FrameRate {
        numerator: 0,
        denominator: 1,
    };
    assert_eq!(
        bad.validate().unwrap_err().code,
        saiakera::animatic::INVALID_ANIMATIC_PROFILE
    );
    bad.output_rate = FrameRate {
        numerator: 24,
        denominator: 1,
    };
    bad.crf = 52;
    assert_eq!(
        bad.validate().unwrap_err().code,
        saiakera::animatic::INVALID_ANIMATIC_PROFILE
    );

    // A 4000-frame source at equal rates exceeds the bound.
    let ranges = vec![AnimaticRange {
        panel_index: 0,
        event_id: "uno:shot-start".to_string(),
        shot: "uno".to_string(),
        source_start: 0,
        source_end: 4000,
        source_montage: 0,
        world: 0,
        still_ref: "sai-review-still/v1:0:rev".to_string(),
    }];
    let rate = FrameRate {
        numerator: 24,
        denominator: 1,
    };
    let timeline =
        AnimaticTimeline::from_ranges(ranges, 4000, "rev", "rev#e0", rate, rate, GapPolicy::Refuse)
            .unwrap();
    assert_eq!(timeline.manifest().output_frames, 4000);
    assert!(
        timeline.manifest().output_frames > saiakera::animatic::MAX_OUTPUT_FRAMES,
        "the bounded encode refuses {} over {} with {OUTPUT_TOO_LONG}",
        timeline.manifest().output_frames,
        saiakera::animatic::MAX_OUTPUT_FRAMES
    );
    // A fresh session refuses encode before any board work.
    let mut session = AnimaticSession::new();
    let boardless = StoryboardSession::new();
    let err = session
        .encode(
            &boardless,
            &AnimaticProfile::board_surface(rate),
            &unlimited(),
            &mut |_| {},
        )
        .unwrap_err();
    assert_eq!(err.code, saiakera::animatic::ANIMATIC_NOT_BUILT);

    // A far-low output rate jumps over whole holds: skipped
    // ranges keep zero-width output slots instead of
    // panicking or vanishing from the parallel mapping.
    let plan = expand_default(7);
    let (board, board_rate) = built_board(plan.document.clone());
    let panels = board.view().unwrap().panels;
    let low = AnimaticTimeline::from_panels(
        &panels,
        84,
        board_rate,
        FrameRate {
            numerator: 2,
            denominator: 1,
        },
        GapPolicy::Refuse,
    )
    .unwrap()
    .manifest()
    .clone();
    assert_eq!(low.output_frames, 7);
    assert_eq!(low.output_ranges.len(), low.ranges.len());
    assert!(
        low.output_ranges.iter().any(|range| range[0] == range[1]),
        "skipped holds disclose empty output slots: {:?}",
        low.output_ranges
    );
    for output in 0..low.output_frames {
        assert!(low.panel_at_output(output).is_ok());
    }
}
