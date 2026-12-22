//! SAI-188 regression: lay out two comic pages with
//! anchored dialogue and accessible reading order. The
//! oracle is the SAI-177 eight-panel board (montages 0, 13,
//! 19, 23, 24, 42, 60, 83 over the orrery) consumed by
//! reference — never re-selected or redrawn.

use saiakera::comic::{
    ComicRequest, ComicSession, INSUFFICIENT_PANELS, INVALID_DECLARATION, PREVIEW_SCALE, Rect,
    STALE_COMIC_REVISION, STALE_SOURCE_REVISION, SpeakerDecl, UNKNOWN_SPEAKER,
    UNSAFE_EXTERNAL_RESOURCE, export_pages_html, layout_comic_pages, wrap_text,
};
use saiakera::operation::OperationContext;
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::storyboard::{BoardView, StoryboardRequest, StoryboardSession};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn expand_default(seed: u64) -> saiakera::procedural::OrreryPlan {
    let resolved = OrreryParams::resolve(&ParameterValues::new()).unwrap();
    resolved.expand(seed).unwrap()
}

fn board_view() -> BoardView {
    let plan = expand_default(7);
    let mut session = StoryboardSession::new();
    let request = StoryboardRequest {
        document: plan.document.clone(),
        subject: "sol".to_string(),
        seed: 7,
        limit: 8,
        look: "neutral".to_string(),
        cursor: None,
        dialogue: BTreeMap::new(),
        expected_revision: None,
    };
    session
        .build_manifest(&request, &OperationContext::unlimited())
        .unwrap();
    session.view().unwrap()
}

/// Declared speaker over the lower-left of the panel with a
/// large protected face the lettering must not cover.
fn sol_speaker() -> SpeakerDecl {
    SpeakerDecl {
        speaker: "sol".to_string(),
        anchor: [0.27, 0.72],
        protected_face: Some(Rect::new(0.05, 0.35, 0.50, 0.60)),
        external_ref: None,
    }
}

fn request_for(view: &BoardView, panel_index: usize, text: &str) -> ComicRequest {
    let panel = &view.panels[panel_index];
    let mut speakers = BTreeMap::new();
    speakers.insert(panel.event_id.clone(), sol_speaker());
    let mut dialogue = BTreeMap::new();
    dialogue.insert(panel.event_id.clone(), text.to_string());
    ComicRequest {
        speakers,
        dialogue,
        ..Default::default()
    }
}

/// AC1: eight panels on two self-contained pages with
/// explicit reading order, crop transforms, gutters and an
/// ordered transcript; original subject/still identities
/// reused; verified at print and half-size preview scales.
#[test]
fn ac1_two_pages_reading_order_crops_gutters_transcript() {
    let view = board_view();
    let layout =
        layout_comic_pages(&view, &request_for(&view, 2, "No cruces aún, espera.")).unwrap();
    assert_eq!(layout.schema, "saiakera.comic.v1");
    assert_eq!(layout.pages.len(), 2, "two pages");
    assert_eq!(layout.reading_order, vec![0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(!layout.approves_take);
    assert!(!layout.certifies_source_shot);
    assert_eq!(layout.measurer, "declared_estimate_v1");
    assert_eq!(layout.counters.pose_renders, 0);
    assert_eq!(layout.counters.still_renders, 0);
    assert_eq!(layout.counters.panels_placed, 8);
    assert_eq!(layout.counters.balloons_placed, 1);

    let montages: Vec<u32> = layout
        .pages
        .iter()
        .flat_map(|page| page.panels.iter().map(|panel| panel.montage))
        .collect();
    assert_eq!(montages, vec![0, 13, 19, 23, 24, 42, 60, 83]);

    for (page_index, page) in layout.pages.iter().enumerate() {
        assert_eq!(page.page, page_index + 1);
        assert_eq!(page.panels.len(), 4);
        assert_eq!(page.gutters.len(), 2, "explicit gutters per page");
        assert!(
            page.page_ref.starts_with("sai-comic-page/v1:"),
            "opaque page reference"
        );
        assert!((page.trim_w_pt - 595.28).abs() < 0.01);
        assert!((page.trim_h_pt - 841.89).abs() < 0.01);
        for (slot, placed) in page.panels.iter().enumerate() {
            let board = &view.panels[placed.panel_index];
            assert_eq!(placed.reading_order, page_index * 4 + slot + 1);
            assert_eq!(placed.page, page.page);
            // Original identities reused verbatim.
            assert_eq!(placed.event_id, board.event_id);
            assert_eq!(placed.shot, board.shot);
            assert_eq!(placed.subject, board.subject, "original subject id");
            assert_eq!(placed.still_ref, board.still_ref);
            assert_eq!(placed.pose_digest, board.pose_digest);
            assert_eq!(placed.source_revision, board.source_revision);
            assert_eq!(placed.caption, board.caption);
            assert!(placed.panel_ref.starts_with("sai-comic-panel/v1:"));
            // Crop transform: full still into the dest rect.
            assert_eq!(placed.crop.source, Rect::new(0.0, 0.0, 1.0, 1.0));
            assert_eq!(placed.crop.dest, placed.dest);
            assert_eq!(placed.crop.clip, placed.dest);
            assert!((placed.crop.scale_x - placed.dest.w).abs() < 1e-9);
            assert!((placed.crop.scale_y - placed.dest.h).abs() < 1e-9);
            assert!((placed.crop.translate_x - placed.dest.x).abs() < 1e-9);
            assert!((placed.crop.translate_y - placed.dest.y).abs() < 1e-9);
            assert!(page.safe_rect.contains(&placed.dest));
            for gutter in &page.gutters {
                assert_eq!(
                    placed.dest.overlap_area(gutter),
                    0.0,
                    "panels never enter gutters"
                );
            }
        }
        // Row-major reading order: TL, TR, BL, BR.
        let dests: Vec<Rect> = page.panels.iter().map(|p| p.dest).collect();
        assert!(dests[0].x < dests[1].x && dests[0].y == dests[1].y);
        assert!(dests[2].y > dests[0].y && dests[2].x == dests[0].x);
    }

    // Ordered transcript across both pages.
    assert_eq!(layout.transcript.len(), 8);
    for (index, entry) in layout.transcript.iter().enumerate() {
        assert_eq!(entry.reading_order, index + 1);
        assert_eq!(entry.page, index / 4 + 1);
        assert_eq!(entry.panel_index, index);
        assert_eq!(entry.event_id, view.panels[index].event_id);
    }
    assert_eq!(layout.transcript[2].speaker.as_deref(), Some("sol"));
    assert_eq!(
        layout.transcript[2].text.as_deref(),
        Some("No cruces aún, espera.")
    );
    assert!(
        layout.transcript[0].text.is_none(),
        "undeclared stays absent"
    );

    // Export at print scale and half-size preview scale.
    let print_html = export_pages_html(&layout, &BTreeMap::new(), 1.0);
    assert!(print_html.contains("width:595.28pt"), "print trim width");
    assert!(
        print_html.contains("height:841.89pt") || print_html.contains("height:841.89"),
        "print trim height"
    );
    let preview_html = export_pages_html(&layout, &BTreeMap::new(), PREVIEW_SCALE);
    assert!(
        preview_html.contains("width:297.64pt"),
        "half-size trim width"
    );
    let balloon = &layout.pages[0].balloons[0];
    let half = balloon.rect.scaled(PREVIEW_SCALE);
    let expected = format!("left:{:.2}pt;top:{:.2}pt", half.x, half.y);
    assert!(
        preview_html.contains(&expected),
        "balloon scales linearly: {expected}"
    );
    assert!(
        print_html.contains("reading-order"),
        "accessible reading order nav"
    );
    assert!(
        print_html.contains("Transcript"),
        "ordered transcript section"
    );
    assert_eq!(
        print_html.matches("data-reading-order=").count(),
        16,
        "nav + transcript"
    );
}

/// AC2 + first check: anchor the tail to the declared
/// speaker in page coordinates; a short Spanish line fits
/// clear of the protected face, and lengthening it until
/// every bounded candidate collides with the face yields a
/// located overflow with the offending text intact.
#[test]
fn ac2_anchored_tail_and_face_collision_overflow() {
    let view = board_view();

    // Short line: placed cleanly, tail anchored to `sol`.
    let short =
        layout_comic_pages(&view, &request_for(&view, 2, "No cruces aún, espera.")).unwrap();
    let balloon = &short.pages[0].balloons[0];
    assert_eq!(balloon.status, "placed");
    assert_eq!(balloon.speaker, "sol");
    assert_eq!(balloon.measurer, "declared_estimate_v1");
    let placed_panel = short.pages[0]
        .panels
        .iter()
        .find(|p| p.panel_index == 2)
        .unwrap();
    let expected_anchor = [
        placed_panel.dest.x + 0.27 * placed_panel.dest.w,
        placed_panel.dest.y + 0.72 * placed_panel.dest.h,
    ];
    assert!((balloon.anchor_page[0] - expected_anchor[0]).abs() < 1e-9);
    assert!((balloon.anchor_page[1] - expected_anchor[1]).abs() < 1e-9);
    assert_eq!(
        balloon.tail.to, balloon.anchor_page,
        "tail ends at the speaker"
    );
    // Tail foot lies on the balloon edge.
    let from = balloon.tail.from;
    assert!(from[0] >= balloon.rect.x - 1e-9 && from[0] <= balloon.rect.right() + 1e-9);
    assert!(from[1] >= balloon.rect.y - 1e-9 && from[1] <= balloon.rect.bottom() + 1e-9);
    assert!(
        (from[0] - balloon.rect.x).abs() < 1e-9
            || (from[0] - balloon.rect.right()).abs() < 1e-9
            || (from[1] - balloon.rect.y).abs() < 1e-9
            || (from[1] - balloon.rect.bottom()).abs() < 1e-9,
        "tail foot on the balloon edge: {from:?} vs {:?}",
        balloon.rect
    );
    // Glyph bounds inside the balloon; balloon inside safe area.
    assert!(balloon.rect.contains(&balloon.glyph_bounds));
    assert!(short.pages[0].safe_rect.contains(&balloon.rect));
    assert!(balloon.alternatives.iter().any(|alt| alt.accepted));
    let accepted = balloon
        .alternatives
        .iter()
        .find(|alt| alt.accepted)
        .unwrap();
    assert!(!accepted.collides_face && !accepted.exceeds_safe_area && !accepted.exceeds_trim);
    assert_eq!(accepted.rect, balloon.rect);
    assert_eq!(balloon.lines.join(" "), "No cruces aún, espera.");

    // Lengthened Spanish line: every candidate hits the face.
    let long_text = "Espera, no cruces todavía: la sonda sigue oculta tras el pilar \
y si avanzamos ahora perderemos el plano aprobado, así que aguanta un momento más \
y mira bien antes de moverte, porque el borde apenas se distingue con esta luz \
y la cámara no perdona un medio paso en falso aquí, respira hondo y cuenta \
hasta diez antes de dar la siguiente orden al equipo de esfera \
y espera a que la luz verde confirme que el camino vuelve a estar limpio";
    assert!(long_text.chars().count() > 400);
    let long = layout_comic_pages(&view, &request_for(&view, 2, long_text)).unwrap();
    let balloon = &long.pages[0].balloons[0];
    assert_eq!(
        balloon.status, "overflow",
        "located overflow, not a refusal"
    );
    assert_eq!(balloon.text, long_text, "offending text intact");
    assert_eq!(
        balloon.lines.join(" "),
        long_text,
        "wrapped lines rejoin intact"
    );
    assert_eq!(balloon.alternatives.len(), 4, "bounded alternatives");
    assert!(
        balloon.alternatives.iter().all(|alt| alt.collides_face),
        "every candidate collides with the protected face: {:?}",
        balloon.alternatives
    );
    assert!(balloon.alternatives.iter().all(|alt| !alt.accepted));
    assert_eq!(
        balloon.rect, balloon.alternatives[0].rect,
        "overflow located at preferred candidate"
    );
    assert_eq!(long.counters.balloons_overflow, 1);
    assert_eq!(long.counters.balloons_placed, 0);
    assert_eq!(long.counters.pose_renders, 0);
    assert_eq!(long.counters.still_renders, 0);
    // The transcript still carries the full line.
    assert_eq!(long.transcript[2].text.as_deref(), Some(long_text));

    // Glyph bounds stay inside the trim even in overflow.
    let trim = Rect::new(0.0, 0.0, 595.28, 841.89);
    assert!(trim.contains(&balloon.glyph_bounds));
}

/// AC3: edit one balloon, reflow only its page at zero new
/// pose/still renders; undo restores layout and prior text;
/// a stale source cannot be silently rebound.
#[test]
fn ac3_single_balloon_edit_reflows_one_page_and_undoes() {
    let view = board_view();
    let mut session = ComicSession::new();
    let built = session
        .build(&view, &request_for(&view, 6, "Ya casi se ve la sonda."))
        .unwrap();
    assert_eq!(built.comic_revision, format!("{}#c0", view.source_revision));
    let page1_before = serde_json::to_string(&built.pages[0]).unwrap();
    let page2_before = serde_json::to_string(&built.pages[1]).unwrap();
    let balloon_before = built.pages[1].balloons[0].text.clone();
    assert_eq!(balloon_before, "Ya casi se ve la sonda.");

    let outcome = session
        .edit_balloon(
            6,
            "¡Ahora sí: la sonda cruza el pilar!",
            &built.comic_revision,
        )
        .unwrap();
    assert_eq!(
        outcome.reflowed_pages,
        vec![2],
        "only the affected page reflows"
    );
    assert_eq!(outcome.pose_renders, 0);
    assert_eq!(outcome.still_renders, 0);
    let edited = session.layout().unwrap().clone();
    assert_eq!(edited.edit_count, 1);
    assert_eq!(
        edited.comic_revision,
        format!("{}#c1", view.source_revision)
    );
    assert_eq!(
        serde_json::to_string(&edited.pages[0]).unwrap(),
        page1_before,
        "page 1 byte-identical"
    );
    assert_ne!(
        serde_json::to_string(&edited.pages[1]).unwrap(),
        page2_before,
        "page 2 reflowed"
    );
    assert_eq!(
        edited.pages[1].balloons[0].text,
        "¡Ahora sí: la sonda cruza el pilar!"
    );
    assert_eq!(
        edited.transcript[6].text.as_deref(),
        Some("¡Ahora sí: la sonda cruza el pilar!")
    );
    assert_eq!(edited.counters.pose_renders, 0);
    assert_eq!(edited.counters.still_renders, 0);
    // Fixed layout: panel geometry and identities untouched.
    for (before, after) in built.pages.iter().zip(&edited.pages) {
        for (b_panel, a_panel) in before.panels.iter().zip(&after.panels) {
            assert_eq!(b_panel.dest, a_panel.dest, "fixed layout geometry");
            assert_eq!(b_panel.still_ref, a_panel.still_ref);
            assert_eq!(b_panel.pose_digest, a_panel.pose_digest);
            assert_eq!(b_panel.caption, a_panel.caption, "board caption untouched");
        }
    }

    // Stale comic revision refuses before any change.
    let stale = session
        .edit_balloon(6, "Late edit.", &built.comic_revision)
        .unwrap_err();
    assert_eq!(stale.code, STALE_COMIC_REVISION);
    assert_eq!(
        session.layout().unwrap().pages[1].balloons[0].text,
        "¡Ahora sí: la sonda cruza el pilar!"
    );

    // Undo restores layout, prior balloon text and revision.
    let live = session.comic_revision().unwrap();
    let undone = session.undo_balloon(&live).unwrap();
    assert_eq!(undone.reflowed_pages, vec![2]);
    assert_eq!(undone.pose_renders, 0);
    let restored = session.layout().unwrap().clone();
    assert_eq!(restored.edit_count, 0);
    assert_eq!(restored.comic_revision, built.comic_revision);
    assert_eq!(
        serde_json::to_string(&restored.pages[1]).unwrap(),
        page2_before
    );
    assert_eq!(
        serde_json::to_string(&restored.pages[0]).unwrap(),
        page1_before
    );
    assert_eq!(restored.pages[1].balloons[0].text, balloon_before);
    assert_eq!(
        restored.transcript[6].text.as_deref(),
        Some("Ya casi se ve la sonda.")
    );
    let again = session.undo_balloon(&restored.comic_revision).unwrap_err();
    assert_eq!(again.code, "nothing_to_undo");

    // A stale source cannot be silently rebound: a request
    // bound to another revision refuses, and the standing
    // layout survives the refused build unchanged.
    let mut stale_request = request_for(&view, 6, "Texto nuevo.");
    stale_request.expected_source_revision = Some("some-other-revision".to_string());
    let err = layout_comic_pages(&view, &stale_request).unwrap_err();
    assert_eq!(err.code, STALE_SOURCE_REVISION);
    let err = session.build(&view, &stale_request).unwrap_err();
    assert_eq!(err.code, STALE_SOURCE_REVISION);
    assert_eq!(
        session.layout().unwrap().comic_revision,
        built.comic_revision,
        "refused rebind leaves the standing layout in place"
    );
}

/// AC4: unsafe external resources refuse by opaque
/// reference, untrusted text is escaped on export (and
/// intact in the layout), and optional ink treatment
/// certifies nothing about the source shot.
#[test]
fn ac4_unsafe_external_escape_and_ink_never_certifies() {
    let view = board_view();
    let event_id = view.panels[2].event_id.clone();

    // Unsafe external resource keyed by the panel event.
    let mut request = request_for(&view, 2, "Hola.");
    request.external_refs.insert(
        event_id.clone(),
        "https://evil.example/face.png".to_string(),
    );
    let err = layout_comic_pages(&view, &request).unwrap_err();
    assert_eq!(err.code, UNSAFE_EXTERNAL_RESOURCE);
    let page_ref = err.page_ref.clone().expect("page by opaque reference");
    let panel_ref = err.panel_ref.clone().expect("panel by opaque reference");
    assert!(page_ref.starts_with("sai-comic-page/v1:"));
    assert!(panel_ref.starts_with("sai-comic-panel/v1:"));
    assert!(
        !err.message.contains("evil.example"),
        "opaque only: {}",
        err.message
    );
    assert!(!page_ref.contains("evil") && !panel_ref.contains("evil"));

    // Unsafe external resource inside the speaker declaration.
    let mut request = request_for(&view, 2, "Hola.");
    request.speakers.get_mut(&event_id).unwrap().external_ref =
        Some("file:///etc/passwd".to_string());
    let err = layout_comic_pages(&view, &request).unwrap_err();
    assert_eq!(err.code, UNSAFE_EXTERNAL_RESOURCE);
    assert!(err.panel_ref.unwrap().starts_with("sai-comic-panel/v1:"));

    // Untrusted dialogue: intact in the layout, escaped on export.
    let hostile = "<script>alert(\"x\")</script> & <b>hola</b>";
    let layout = layout_comic_pages(&view, &request_for(&view, 2, hostile)).unwrap();
    assert_eq!(
        layout.pages[0].balloons[0].text, hostile,
        "text intact in the layout"
    );
    let html = export_pages_html(&layout, &BTreeMap::new(), 1.0);
    assert!(html.contains("&lt;script&gt;"), "escaped on export");
    assert!(!html.contains("<script>alert"), "no live injected markup");
    assert!(html.contains("&amp;"), "ampersand escaped");
    assert!(html.contains("&quot;x&quot;"), "quotes escaped");

    // Ink + halftone: applied locally, certifies nothing.
    let mut request = request_for(&view, 2, "Con tinta, sin certificar nada.");
    request.ink = true;
    request.halftone = true;
    let layout = layout_comic_pages(&view, &request).unwrap();
    assert!(layout.ink_applied && layout.halftone_applied);
    assert!(
        !layout.certifies_source_shot,
        "ink certifies no source-shot fact"
    );
    let html = export_pages_html(&layout, &BTreeMap::new(), 1.0);
    assert!(
        html.contains("comic-page ink halftone"),
        "local treatment classes"
    );
    assert!(html.contains("certifies no source-shot fact"));
    assert!(
        !html.contains("http://") && !html.contains("https://"),
        "self-contained export"
    );
}

/// Negative controls: dialogue without a speaker, an anchor
/// outside the panel and an empty board keep stable codes.
#[test]
fn negative_controls_keep_codes_and_opaque_refs() {
    let view = board_view();
    let event_id = view.panels[2].event_id.clone();

    // Dialogue without a declared speaker.
    let mut request = ComicRequest::default();
    request
        .dialogue
        .insert(event_id.clone(), "¿Quién habla?".to_string());
    let err = layout_comic_pages(&view, &request).unwrap_err();
    assert_eq!(err.code, UNKNOWN_SPEAKER);
    assert!(err.page_ref.unwrap().starts_with("sai-comic-page/v1:"));

    // Anchor outside the panel.
    let mut request = request_for(&view, 2, "Hola.");
    request.speakers.get_mut(&event_id).unwrap().anchor = [1.4, 0.5];
    let err = layout_comic_pages(&view, &request).unwrap_err();
    assert_eq!(err.code, INVALID_DECLARATION);

    // Protected face outside the panel.
    let mut request = request_for(&view, 2, "Hola.");
    request.speakers.get_mut(&event_id).unwrap().protected_face =
        Some(Rect::new(0.8, 0.8, 0.5, 0.5));
    let err = layout_comic_pages(&view, &request).unwrap_err();
    assert_eq!(err.code, INVALID_DECLARATION);

    // Empty board.
    let empty = BoardView {
        schema: "saiakera.storyboard.v1".to_string(),
        source_revision: "rev".to_string(),
        board_revision: "rev#e0".to_string(),
        edit_count: 0,
        approves_take: false,
        panels: Vec::new(),
        invalidated_panels: Vec::new(),
        rasterizations: 0,
    };
    let err = layout_comic_pages(&empty, &ComicRequest::default()).unwrap_err();
    assert_eq!(err.code, INSUFFICIENT_PANELS);

    // The declared measurer wraps Spanish accents as glyphs.
    let lines = wrap_text("El pingüino cruzó el río aún así.", 60.0, 11.0);
    assert!(lines.len() >= 2);
    for line in &lines {
        assert!(
            saiakera::comic::estimate_text_width_pt(line, 11.0) <= 60.0 + 11.0,
            "line within the wrap bound (one-glyph tolerance): {line:?}"
        );
    }
}

/// CLI journey (DoD): the installed binary lays out the
/// eight panels with zero draws, exports the two pages to
/// a new destination, protects existing destinations, and
/// refuses an export operation without its output path.
#[test]
fn cli_layout_export_and_destination_guard() {
    let plan = expand_default(7);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("sai188-comic-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = env!("CARGO_BIN_EXE_saiakera");

    let speakers = serde_json::json!({
        "uno:occlusion-peak": {
            "speaker": "sol",
            "anchor": [0.27, 0.72],
            "protected_face": {"x": 0.05, "y": 0.35, "w": 0.5, "h": 0.6},
        }
    });
    let dialogue = serde_json::json!({
        "uno:occlusion-peak": "No cruces aún, espera."
    });
    let base = serde_json::json!({
        "document": plan.document,
        "subject": "sol",
        "seed": 7,
        "speakers": speakers,
        "dialogue": dialogue,
    });

    // Layout only: zero renders, two pages, eight panels.
    let layout_path = dir.join("layout.json");
    std::fs::write(&layout_path, serde_json::to_string(&base).unwrap()).unwrap();
    let out = std::process::Command::new(bin)
        .args(["comic", layout_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "layout CLI: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let layout: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON line");
    assert_eq!(layout["schema"], "saiakera.comic.v1");
    assert_eq!(layout["pages"].as_array().unwrap().len(), 2);
    assert_eq!(layout["counters"]["panels_placed"], 8);
    assert_eq!(layout["counters"]["pose_renders"], 0);
    assert_eq!(layout["counters"]["still_renders"], 0);
    assert_eq!(layout["transcript"][2]["text"], "No cruces aún, espera.");

    // Export: materializes once, writes the self-contained pages.
    let mut export_wire = base.clone();
    export_wire["operation"] = serde_json::json!("export");
    let export_path = dir.join("export.json");
    std::fs::write(&export_path, serde_json::to_string(&export_wire).unwrap()).unwrap();
    let html_path = dir.join("pages.html");
    let out = std::process::Command::new(bin)
        .args([
            "comic",
            export_path.to_str().unwrap(),
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "export CLI: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("summary JSON line");
    assert_eq!(summary["pages"], 2);
    assert_eq!(summary["panels"], 8);
    assert_eq!(summary["pose_renders"], 0);
    assert_eq!(summary["still_renders"], 0);
    assert_eq!(summary["rasterizations"], 8);
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(html.contains("id=\"comic-page-1\"") && html.contains("id=\"comic-page-2\""));
    assert!(html.contains("width:595.28pt"), "print-scale export");
    assert!(
        html.contains("No cruces aún, espera."),
        "balloon text exported"
    );
    assert!(
        html.contains("data:image/jpeg;base64,"),
        "materialized stills embedded"
    );

    // Existing destination is protected (create_new).
    let out = std::process::Command::new(bin)
        .args([
            "comic",
            export_path.to_str().unwrap(),
            html_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "existing destination refuses");

    // Export operation without an output path refuses typed.
    let out = std::process::Command::new(bin)
        .args(["comic", export_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success(), "export without path refuses");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("invalid_operation"),
        "typed refusal: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
