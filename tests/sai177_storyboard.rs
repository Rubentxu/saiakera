//! SAI-177 regression: turn selected shot events into an
//! editable eight-panel storyboard. The oracle is the
//! SAI-153 Orbe facts (montages 0, 13, 19, 23, 24, 42, 60,
//! 83) arranged — never re-selected — plus the two-shot cut
//! document of SAI-153 for repeated world time.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use saiakera::film::{Interpolation, Shot, ShotId, ShotTimeMapping, TimeRate, TimeSegment};
use saiakera::modules::rehearsal::Rehearsal;
use saiakera::operation::OperationContext;
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::storyboard::{
    BOARD_NOT_BUILT, BoardPlan, CaptionEdit, INVALID_CAPTION, INVALID_OPERATION, OP_MANIFEST,
    OP_SHEET, STALE_BOARD_REVISION, StoryboardRequest, StoryboardSession, StoryboardWireRequest,
    UNKNOWN_PANEL,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn expand_default(seed: u64) -> saiakera::procedural::OrreryPlan {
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

fn montages(panels: &[saiakera::storyboard::BoardPanel]) -> Vec<u32> {
    panels.iter().map(|panel| panel.montage).collect()
}

fn segment(local_start: u32, local_end: u32, rate: TimeRate, world_at_start: i64) -> TimeSegment {
    TimeSegment {
        local_start,
        local_end,
        rate,
        world_at_start,
    }
}

/// The Orbe document cut in two at montage 42 (SAI-153 AC8
/// fixture): shot `uno` carries the approach and the first
/// half of the pause; shot `dos` resumes the same held world.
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

/// AC1: the board manifest preserves the eight SAI-153
/// reference frames in order, shows every declared field
/// per panel, carries optional dialogue only when declared,
/// and encodes zero images.
#[test]
fn ac1_manifest_preserves_eight_with_zero_encodes() {
    let plan = expand_default(7);
    let mut session = StoryboardSession::new();
    let mut request = board_request(plan.document.clone(), 8);
    request.dialogue.insert(
        "uno:occlusion-peak".to_string(),
        "Hold on the probe.".to_string(),
    );
    let manifest = session.build_manifest(&request, &unlimited()).unwrap();
    assert_eq!(manifest.schema, "saiakera.storyboard.v1");
    assert_eq!(manifest.mode, "default_selection");
    assert_eq!(
        montages(&manifest.panels),
        vec![0, 13, 19, 23, 24, 42, 60, 83],
        "SAI-153 frames, in order"
    );
    assert_eq!(manifest.counters.encodings, 0, "zero image encodes");
    assert_eq!(manifest.counters.bytes_attached, 0);
    assert_eq!(manifest.counters.rasterizations, 0);
    assert!(!manifest.approves_take);
    assert!(manifest.omitted.is_empty());
    assert_eq!(
        manifest.board_revision,
        format!("{}#e0", manifest.source_revision)
    );
    assert_eq!(manifest.coverage.kind, "review_selection");
    assert!(!manifest.coverage.covers_all_frames);
    assert!(!manifest.coverage.complete_interval_check);
    for panel in &manifest.panels {
        assert_eq!(panel.shot, "uno");
        assert_eq!(panel.subject, "sol");
        assert!(!panel.event_id.is_empty());
        assert!(!panel.reason.is_empty());
        assert_eq!(panel.camera.shot, panel.shot);
        assert!(!panel.camera.mode.is_empty());
        assert!(!panel.action.is_empty());
        assert_eq!(panel.duration.frames, 84);
        assert!(panel.duration.seconds > 0.0);
        assert_eq!(panel.source_revision, manifest.source_revision);
        assert!(
            panel
                .evidence_ref
                .starts_with(&format!("sai-review-evidence/v1:{}:", panel.event_id))
        );
        assert!(
            panel
                .still_ref
                .starts_with(&format!("sai-review-still/v1:{}:", panel.montage))
        );
        assert!(!panel.pose_digest.is_empty());
        assert!(!panel.camera_digest.is_empty());
        assert!(!panel.caption_edited);
    }
    let peak = manifest
        .panels
        .iter()
        .find(|panel| panel.montage == 19)
        .unwrap();
    assert_eq!(peak.event_id, "uno:occlusion-peak");
    assert_eq!(peak.reason, "occlusion-peak");
    assert_eq!(peak.dialogue.as_deref(), Some("Hold on the probe."));
    assert!(
        manifest
            .panels
            .iter()
            .filter(|panel| panel.montage != 19)
            .all(|panel| panel.dialogue.is_none()),
        "dialogue stays absent where undeclared"
    );
}

/// AC2: materialize F19 alone, then the remaining panels —
/// eight source rasterizations in total, zero on a warm
/// repeat — and verify captions, frame-to-panel links and
/// embedded bytes independently on the exported sheet.
#[test]
fn ac2_materialize_sheet_and_warm_repeat() {
    let plan = expand_default(7);
    let mut session = StoryboardSession::new();
    let manifest = session
        .build_manifest(&board_request(plan.document.clone(), 8), &unlimited())
        .unwrap();
    let f19 = session
        .panel_index_of_montage(19)
        .expect("F19 is a board panel (first check)");
    let first = session.materialize(f19, &unlimited()).unwrap();
    assert!(first.drawn_this_call);
    assert_eq!(first.montage, 19);
    assert!(first.encoded_bytes > 0);
    assert_eq!(session.rasterizations(), 1, "F19 alone costs one draw");

    for index in 0..manifest.panels.len() {
        if index != f19 {
            assert!(
                session
                    .materialize(index, &unlimited())
                    .unwrap()
                    .drawn_this_call
            );
        }
    }
    assert_eq!(session.rasterizations(), 8, "eight draws including F19");

    let warm = session.materialize(f19, &unlimited()).unwrap();
    assert!(!warm.drawn_this_call, "warm repeat draws nothing");
    assert_eq!(warm.payload_digest, first.payload_digest);
    assert_eq!(session.rasterizations(), 8);

    let summary = session
        .sheet_summary(Some("sheet.html".to_string()))
        .unwrap();
    assert_eq!(summary.rasterizations, 8);
    assert!(!summary.approves_take);
    assert!(summary.panels.iter().all(|panel| panel.materialized));

    let html = session.export_sheet().unwrap();
    assert_eq!(session.rasterizations(), 8, "composing draws nothing");
    // Independent sheet verification: frame order, anchors,
    // visible captions and decoded bytes, read back from the
    // exported page alone.
    let sheet_montages: Vec<u32> = html
        .split("data-montage=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().parse::<u32>().unwrap())
        .collect();
    assert_eq!(sheet_montages, montages(&manifest.panels));
    let anchor_targets: std::collections::BTreeSet<&str> = html
        .split("href=\"#")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    for panel in &manifest.panels {
        assert!(html.contains(&format!("id=\"panel-{}\"", panel.index)));
        assert!(anchor_targets.contains(format!("panel-{}", panel.index).as_str()));
        assert!(
            html.contains(&panel.caption),
            "caption visible: {}",
            panel.caption
        );
        assert!(
            html.contains(&panel.still_ref),
            "frame-to-panel link names its still"
        );
    }
    let payloads: Vec<Vec<u8>> = html
        .split("base64,")
        .skip(1)
        .map(|rest| STANDARD.decode(rest.split('"').next().unwrap()).unwrap())
        .collect();
    assert_eq!(payloads.len(), 8);
    for (panel, bytes) in manifest.panels.iter().zip(&payloads) {
        let hit = session.materialized(panel.index).unwrap();
        assert_eq!(blake3::hash(bytes).to_hex().to_string(), hit.payload_digest);
        assert_eq!(bytes.len(), hit.encoded_bytes);
        assert_eq!(&bytes[..2], b"\xff\xd8", "JPEG starts");
        assert_eq!(&bytes[bytes.len() - 2..], b"\xff\xd9", "JPEG ends");
    }
    assert_eq!(
        session.export_sheet().unwrap(),
        html,
        "a warm repeat exports the same page"
    );
    assert_eq!(session.rasterizations(), 8);
}

/// AC3: change one caption and undo it. Camera, pose and raw
/// still keys survive; only the panel and page invalidate;
/// a stale board revision refuses; editing approves nothing.
#[test]
fn ac3_caption_edit_undo_and_stale_refusal() {
    let plan = expand_default(7);
    let mut session = StoryboardSession::new();
    let manifest = session
        .build_manifest(&board_request(plan.document.clone(), 8), &unlimited())
        .unwrap();
    let before = manifest.panels[2].clone();
    assert_eq!(before.montage, 19);

    let edited = session
        .edit_caption(2, "The probe clears the pillar.", &manifest.board_revision)
        .unwrap();
    assert_eq!(edited.edit_count, 1);
    assert_eq!(
        edited.board_revision,
        format!("{}#e1", manifest.source_revision)
    );
    assert_eq!(edited.invalidated_panels, vec![2]);
    assert!(!edited.approves_take);
    let panel = &edited.panels[2];
    assert_eq!(panel.caption, "The probe clears the pillar.");
    assert!(panel.caption_edited);
    // Identity keys preserved byte-identical.
    assert_eq!(panel.camera, before.camera);
    assert_eq!(panel.camera_digest, before.camera_digest);
    assert_eq!(panel.pose_digest, before.pose_digest);
    assert_eq!(panel.still_ref, before.still_ref);
    assert_eq!(panel.evidence_ref, before.evidence_ref);
    assert_eq!(panel.source_revision, before.source_revision);
    for (other, original) in edited.panels.iter().zip(&manifest.panels) {
        if other.index != 2 {
            assert_eq!(other.caption, original.caption, "only panel 2 changed");
            assert!(!other.caption_edited);
        }
    }
    assert_eq!(edited.rasterizations, 0, "editing draws nothing");

    // Stale revision refuses before any change.
    let stale = session
        .edit_caption(2, "Late edit.", &manifest.board_revision)
        .unwrap_err();
    assert_eq!(stale.code, STALE_BOARD_REVISION);
    assert_eq!(
        session.view().unwrap().panels[2].caption,
        "The probe clears the pillar."
    );

    // Unknown panel and overlong caption refuse with codes.
    let live = session.board_revision().unwrap();
    let unknown = session.edit_caption(99, "Nowhere.", &live).unwrap_err();
    assert_eq!(unknown.code, UNKNOWN_PANEL);
    let long = session
        .edit_caption(2, &"x".repeat(201), &live)
        .unwrap_err();
    assert_eq!(long.code, INVALID_CAPTION);

    // The exported page shows the edited caption.
    let html = session.export_sheet().unwrap();
    assert!(html.contains("The probe clears the pillar."));

    // Undo restores caption and board revision exactly.
    let undone = session.undo_caption(&live).unwrap();
    assert_eq!(undone.board_revision, manifest.board_revision);
    assert_eq!(undone.edit_count, 0);
    assert_eq!(undone.panels[2].caption, before.caption);
    assert!(!undone.panels[2].caption_edited);
    assert_eq!(undone.panels[2].still_ref, before.still_ref);
    assert_eq!(undone.panels[2].pose_digest, before.pose_digest);
    let again = session.undo_caption(&undone.board_revision).unwrap_err();
    assert_eq!(again.code, "nothing_to_undo");
}

/// AC4: a second film with a cut, repeated world time and a
/// smaller limit. Omitted events are disclosed, distinct
/// views survive the repeated pose, and selected stills are
/// never presented as interval evidence.
#[test]
fn ac4_cut_repeated_world_and_smaller_limit() {
    let mut session = StoryboardSession::new();
    let small = session
        .build_manifest(&board_request(cut_document(), 3), &unlimited())
        .unwrap();
    assert_eq!(small.panels.len(), 3);
    assert!(
        !small.omitted.is_empty(),
        "the limit hides events and says so"
    );
    assert_eq!(small.continuation.as_deref(), Some("cursor:3"));
    assert_eq!(small.counters.encodings, 0);

    let mut full_session = StoryboardSession::new();
    let full = full_session
        .build_manifest(&board_request(cut_document(), 8), &unlimited())
        .unwrap();
    let montages = montages(&full.panels);
    assert!(
        montages.contains(&41) && montages.contains(&42),
        "both sides of the cut stand: {montages:?}"
    );
    let before_cut = full
        .panels
        .iter()
        .find(|panel| panel.montage == 41)
        .unwrap();
    let after_cut = full
        .panels
        .iter()
        .find(|panel| panel.montage == 42)
        .unwrap();
    assert_eq!(before_cut.shot, "uno");
    assert_eq!(after_cut.shot, "dos");
    assert_ne!(before_cut.still_ref, after_cut.still_ref, "distinct views");
    assert_eq!(before_cut.camera.shot, "uno");
    assert_eq!(after_cut.camera.shot, "dos");

    // Repeated world time: one world frame backs several
    // panels with distinct still references and captions.
    let mut by_world: BTreeMap<u32, Vec<&saiakera::storyboard::BoardPanel>> = BTreeMap::new();
    for panel in &full.panels {
        by_world.entry(panel.world).or_default().push(panel);
    }
    let repeated = by_world
        .values()
        .find(|panels| panels.len() > 1)
        .expect("the held world frame repeats across panels");
    let refs: std::collections::BTreeSet<&str> = repeated
        .iter()
        .map(|panel| panel.still_ref.as_str())
        .collect();
    assert_eq!(refs.len(), repeated.len(), "repeated pose, distinct views");
    assert!(
        repeated.iter().all(|panel| !panel.caption.is_empty()),
        "each repeated view keeps its own panel"
    );

    // Selected stills are not interval evidence, on either board.
    for board in [&small, &full] {
        assert_eq!(board.coverage.kind, "review_selection");
        assert!(!board.coverage.covers_all_frames);
        assert!(!board.coverage.complete_interval_check);
    }
}

/// Negative controls: policy refusals keep stable codes and
/// refused edits certify nothing (the board stands unchanged).
#[test]
fn negative_controls_keep_codes_and_state() {
    let plan = expand_default(7);
    let mut session = StoryboardSession::new();
    let mut bad_limit = board_request(plan.document.clone(), 0);
    bad_limit.limit = 0;
    let err = session
        .build_manifest(&bad_limit, &unlimited())
        .unwrap_err();
    assert_eq!(err.code, "invalid_limit");

    let mut stale = board_request(plan.document.clone(), 8);
    stale.expected_revision = Some("not-the-revision".to_string());
    let err = session.build_manifest(&stale, &unlimited()).unwrap_err();
    assert_eq!(err.code, "stale_revision");

    let mut fresh = StoryboardSession::new();
    let err = fresh.materialize(0, &unlimited()).unwrap_err();
    assert_eq!(err.code, BOARD_NOT_BUILT);
    let err = fresh
        .edit_caption(0, "Too soon.", "board:none#e0")
        .unwrap_err();
    assert_eq!(err.code, BOARD_NOT_BUILT);

    // An unknown wire operation refuses at decode time.
    let wire = StoryboardWireRequest {
        document: Some(plan.document.clone()),
        orrery_plan: None,
        subject: Some("sol".to_string()),
        seed: Some(7),
        limit: None,
        cursor: None,
        look: None,
        expected_revision: None,
        dialogue: None,
        operation: Some("film".to_string()),
        materialize: None,
        edits: Vec::new(),
        undo_last: None,
    };
    let err = wire.into_native().unwrap_err();
    assert_eq!(err.code, INVALID_OPERATION);
    assert_eq!(INVALID_OPERATION, "invalid_operation");
    let _ = (
        OP_MANIFEST,
        OP_SHEET,
        BoardPlan {
            operation: OP_MANIFEST.to_string(),
            materialize: None,
            edits: Vec::<CaptionEdit>::new(),
            undo_last: false,
        },
    );
}

/// CLI journey (SAI-177 DoD): the installed binary serves
/// the manifest with zero encodes, materializes F19 alone
/// into one sheet, refuses an existing destination, and
/// rejects a sheet operation without its output path.
#[test]
fn cli_manifest_sheet_and_destination_guard() {
    let plan = expand_default(7);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("sai177-storyboard-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = env!("CARGO_BIN_EXE_saiakera");

    let manifest_wire = serde_json::json!({
        "document": plan.document,
        "subject": "sol",
        "seed": 7,
        "operation": "manifest",
    });
    let manifest_path = dir.join("manifest.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_string(&manifest_wire).unwrap(),
    )
    .unwrap();
    let out = std::process::Command::new(bin)
        .args(["storyboard", manifest_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "manifest exit: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["schema"], "saiakera.storyboard.v1");
    assert_eq!(value["counters"]["encodings"], 0);
    assert_eq!(value["counters"]["bytes_attached"], 0);
    let panels = value["panels"].as_array().unwrap();
    assert_eq!(panels.len(), 8);
    assert_eq!(panels[2]["montage"], 19);
    assert_eq!(panels[2]["event_id"], "uno:occlusion-peak");
    assert!(!panels[0]["camera"]["mode"].as_str().unwrap().is_empty());
    assert!(panels[0]["duration"]["seconds"].as_f64().unwrap() > 0.0);

    // First check through the CLI: sheet with only F19 drawn.
    let sheet_wire = serde_json::json!({
        "document": plan.document,
        "subject": "sol",
        "seed": 7,
        "operation": "sheet",
        "materialize": [19],
    });
    let sheet_path = dir.join("sheet.json");
    std::fs::write(&sheet_path, serde_json::to_string(&sheet_wire).unwrap()).unwrap();
    let html_path = dir.join("board.html");
    let out = std::process::Command::new(bin)
        .args([
            "storyboard",
            sheet_path.to_str().unwrap(),
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "sheet exit: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(summary["rasterizations"], 1, "F19 alone through the CLI");
    assert_eq!(summary["panels"][2]["materialized"], true);
    assert_eq!(summary["panels"][0]["materialized"], false);
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("data-montage=\"19\""));
    assert!(html.contains("data:image/jpeg;base64,"));
    assert!(html.contains("F19"), "visible frame label on the sheet");

    // Existing destination is protected.
    let again = std::process::Command::new(bin)
        .args([
            "storyboard",
            sheet_path.to_str().unwrap(),
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!again.status.success(), "existing output refuses");

    // Sheet operation without OUTPUT.html refuses with code.
    let no_path = std::process::Command::new(bin)
        .args(["storyboard", sheet_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!no_path.status.success());
    let stderr = String::from_utf8_lossy(&no_path.stderr).to_string()
        + &String::from_utf8_lossy(&no_path.stdout);
    assert!(
        stderr.contains(INVALID_OPERATION),
        "stderr/stdout: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
