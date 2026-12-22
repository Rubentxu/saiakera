//! SAI-189 acceptance: one typed brief becomes a 60 s / 24 fps
//! narrated Kubernetes request-path lesson. AC1 one traced
//! request without fan-out or guaranteed order; AC2 moved
//! anchors, readable code and honest safe-area verdicts at
//! 640x360 and 1280x720; AC3 zero-encode cues/bounds, bounded
//! preview and the `[480, 600)` correction; AC4 explicit
//! local-job encode decoded back at 1,440 outputs, cue
//! endpoints, the portable manifest, the SAI-190 fixture and
//! voice consumer, and a missing encoder that can never look
//! complete. Run with `./scripts/gates.sh g1 sai189`.

use saiakera::film;
use saiakera::headless_encode::{decode_all_frames, discover_encoder};
use saiakera::jobs::{JobGrant, JobState, JobStore};
use saiakera::lesson::{self, LessonBrief, NodeOffset};
use saiakera::narration;
use saiakera::operation::OperationContext;
use saiakera::vector::FrameLayerKind;
use saiakera::vector::render::{FontSet, FrameBuffer, VelloCpuDevice, render_plan};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn fixture(relative: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn fonts() -> FontSet {
    let mut set = FontSet::new();
    set.add_bytes(
        lesson::FONT_ID,
        fixture("fixtures/fonts/LiberationSans-Regular.ttf"),
    );
    set
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "saiakera-sai189-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    dir
}

fn brief_640() -> LessonBrief {
    let mut brief = lesson::sample_brief();
    brief.width_px = 640;
    brief.height_px = 360;
    brief
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6
}

fn pixel_close(px: [u8; 4], expected: [u8; 4]) -> bool {
    px.iter()
        .zip(expected.iter())
        .all(|(a, b)| a.abs_diff(*b) <= 48)
}

fn render_frame(plan: &lesson::LessonPlan, fonts: &FontSet, frame: u32) -> FrameBuffer {
    let vplan = saiakera::vector::plan(&plan.recipe, fonts).expect("lesson plans");
    let mut device = VelloCpuDevice::new(plan.brief.width_px, plan.brief.height_px);
    let mut out = FrameBuffer::new(plan.brief.width_px, plan.brief.height_px);
    render_plan(&vplan, &mut device, fonts, frame, &mut out, 1.0).expect("frame renders");
    out
}

fn layer_bounds(plan: &lesson::LessonPlan, frame: u32, id: &str) -> saiakera::vector::Bounds {
    let sampled = plan.plan.sample(frame).expect("frame in range");
    sampled
        .layers
        .iter()
        .find(|layer| layer.id == id)
        .unwrap_or_else(|| panic!("layer {id} at frame {frame}"))
        .bounds
        .clone()
}

fn layer_glyph_count(plan: &lesson::LessonPlan, frame: u32, id: &str) -> usize {
    let sampled = plan.plan.sample(frame).expect("frame in range");
    let layer = sampled
        .layers
        .iter()
        .find(|layer| layer.id == id)
        .unwrap_or_else(|| panic!("layer {id} at frame {frame}"));
    match &layer.kind {
        FrameLayerKind::Caption { glyphs, .. } => glyphs.len(),
        _ => panic!("layer {id} is not a caption"),
    }
}

/// AC1: a single typed brief produces the 60 s / 24 fps plan;
/// the trace reaches ONE eligible Pod, alternatives appear one
/// at a time (pixel-proved), and no text implies fan-out or a
/// guaranteed round-robin order.
#[test]
fn sai189_brief_produces_one_minute_plan_without_fanout() {
    let plan = lesson::direct_lesson_declared(lesson::sample_brief()).expect("brief plans");
    let report = lesson::lesson_report(&plan);
    assert_eq!(report.frames, 1440);
    assert_eq!(report.fps, [24, 1]);
    assert_eq!(report.beats.len(), 6);
    for (i, (_, start, end)) in report.beats.iter().enumerate() {
        assert_eq!(*start, (i as u32) * 240, "beat {i} start");
        assert_eq!(*end, *start + 240, "beat {i} length");
    }
    // Cues: monotone, exclusive ends, SAI-015 samples at 24 fps
    // (2000 samples per frame), WebVTT milliseconds.
    assert_eq!(report.cues.len(), 6);
    for (i, cue) in report.cues.iter().enumerate() {
        assert_eq!(cue.start_frame, (i as u32) * 240);
        assert_eq!(cue.end_frame, cue.start_frame + 240);
        assert_eq!(cue.start_sample, u64::from(cue.start_frame) * 2000);
        assert_eq!(cue.end_sample, u64::from(cue.end_frame) * 2000);
        assert_eq!(cue.start_ms, u64::from(cue.start_frame) * 1000 / 24);
        assert_eq!(cue.end_ms, u64::from(cue.end_frame) * 1000 / 24);
    }
    assert_eq!(report.counters.images_encoded, 0);
    assert_eq!(report.counters.frames_encoded, 0);
    assert!(!report.implies_fan_out);
    assert!(!report.guarantees_round_robin);
    assert_eq!(report.chosen_pod_label, "pod-2");
    let texts: Vec<&str> = report.cues.iter().map(|cue| cue.text.as_str()).collect();
    assert!(
        texts[2].contains("UN solo Pod: pod-2"),
        "trace names one Pod: {}",
        texts[2]
    );
    assert!(
        texts[3].contains("nunca a todas las réplicas"),
        "no fan-out stated: {}",
        texts[3]
    );
    assert!(
        texts[5].contains("sin abanico ni orden round-robin garantizado"),
        "no guaranteed order stated: {}",
        texts[5]
    );

    // Pixel proof: at the trace mid-frame only the amber trace
    // is drawn towards pod-2; at each alternatives sub-phase
    // only that destination's sky arrow is inked in its
    // corridor (the others stay background).
    let fonts = fonts();
    let geo = &plan.geometry;
    let mid = |pod: usize| -> (u32, u32) {
        let tip = geo.in_anchor(&format!("pod-{pod}"));
        let src = geo.out_anchor("service");
        (
            ((src[0] + tip[0]) / 2.0) as u32,
            ((src[1] + tip[1]) / 2.0) as u32,
        )
    };
    let alt_mid = |pod: usize| -> (u32, u32) {
        let tip = geo.in_anchor(&format!("pod-{pod}"));
        let src = geo.out_anchor("service");
        let center = [(src[0] + tip[0]) / 2.0, (src[1] + tip[1]) / 2.0];
        let point = lesson::lane_point(src, tip, center, geo.lane_px());
        (point[0] as u32, point[1] as u32)
    };
    let trace_frame = render_frame(&plan, &fonts, 600);
    let (x1, y1) = mid(1);
    assert!(
        pixel_close(trace_frame.pixel(x1, y1), [245, 180, 60, 255]),
        "trace ink towards pod-2 at ({x1},{y1}): {:?}",
        trace_frame.pixel(x1, y1)
    );
    for (frame, expected_pod) in [(760u32, 0usize), (840, 1), (920, 2)] {
        let rendered = render_frame(&plan, &fonts, frame);
        for pod in 0..3 {
            let (x, y) = alt_mid(pod);
            let px = rendered.pixel(x, y);
            if pod == expected_pod {
                assert!(
                    pixel_close(px, [96, 186, 248, 255]),
                    "alternative ink pod-{pod} at frame {frame}: {px:?}"
                );
            } else {
                assert!(
                    pixel_close(px, [24, 28, 38, 255]),
                    "no simultaneous ink pod-{pod} at frame {frame}: {px:?}"
                );
            }
        }
    }
    // Negative controls on the brief contract.
    let mut two_pods = lesson::sample_brief();
    two_pods.pods.pop();
    assert_eq!(
        lesson::direct_lesson_declared(two_pods).unwrap_err().code,
        lesson::INVALID_POD_COUNT
    );
    let mut bad_choice = lesson::sample_brief();
    bad_choice.chosen_pod = 3;
    assert_eq!(
        lesson::direct_lesson_declared(bad_choice).unwrap_err().code,
        lesson::CHOSEN_POD_OUT_OF_RANGE
    );
}

/// AC2: at both canvases, moved nodes carry their arrow
/// endpoints, the highlighted code line stays inside its
/// panel at a readable size, and every caption verdict is
/// consistent — long Spanish text either fits the declared
/// safe area or reports overflow (never a silent shrink).
#[test]
fn sai189_moved_anchors_safe_area_and_code_readability() {
    let fonts = fonts();
    for (mut brief, dx, dy) in [
        (lesson::sample_brief(), 48.0, -24.0),
        (brief_640(), 24.0, -12.0),
    ] {
        let base = lesson::direct_lesson(brief.clone(), &fonts).expect("base plans");
        brief.node_offsets = vec![NodeOffset {
            id: "service".into(),
            dx_px: dx,
            dy_px: dy,
        }];
        let moved = lesson::direct_lesson(brief.clone(), &fonts).expect("moved plans");
        let base_arrows: std::collections::BTreeMap<&str, &lesson::ArrowReport> = base
            .arrows
            .iter()
            .map(|arrow| (arrow.id.as_str(), arrow))
            .collect();
        for arrow in &moved.arrows {
            let before = base_arrows[arrow.id.as_str()];
            if arrow.id == "client-service" {
                assert!(
                    close(arrow.to[0] - before.to[0], dx) && close(arrow.to[1] - before.to[1], dy),
                    "client-service tip follows the moved Service: {:?} -> {:?}",
                    before.to,
                    arrow.to
                );
                assert!(
                    close(arrow.from[0], before.from[0]) && close(arrow.from[1], before.from[1]),
                    "client anchor stays"
                );
            } else {
                assert!(
                    close(arrow.from[0] - before.from[0], dx)
                        && close(arrow.from[1] - before.from[1], dy),
                    "arrow {} origin follows the moved Service: {:?} -> {:?}",
                    arrow.id,
                    before.from,
                    arrow.from
                );
                assert!(
                    close(arrow.to[0], before.to[0]) && close(arrow.to[1], before.to[1]),
                    "arrow {} tip stays on its Pod",
                    arrow.id
                );
            }
        }
        let client_arrow = moved
            .arrows
            .iter()
            .find(|a| a.id == "client-service")
            .unwrap();
        let base_client = base
            .arrows
            .iter()
            .find(|a| a.id == "client-service")
            .unwrap();
        assert!(
            close(client_arrow.from[0], base_client.from[0])
                && close(client_arrow.from[1], base_client.from[1]),
            "client anchor unmoved"
        );
        // Sampled trace geometry ends exactly at the moved tip.
        let moved_plan = &moved.plan;
        let sampled = moved_plan.sample(600).expect("sample");
        let trace = sampled
            .layers
            .iter()
            .find(|l| l.id == lesson::TRACE_LAYER)
            .expect("trace layer");
        let tip = moved.geometry.in_anchor("pod-1");
        let ends_at_tip = match &trace.kind {
            FrameLayerKind::Path { segments, .. } => segments
                .iter()
                .any(|seg| close(seg.to[0], tip[0]) && close(seg.to[1], tip[1])),
            _ => false,
        };
        assert!(ends_at_tip, "sampled trace ends at moved anchor {tip:?}");

        // Caption verdicts recomputed independently.
        let safe = &moved.geometry.safe_area;
        for bounds in &moved.caption_bounds {
            let b = &bounds.bounds;
            let fits = b.x_min >= safe.x_min - 1e-9
                && b.x_max <= safe.x_max + 1e-9
                && b.y_min >= safe.y_min - 1e-9
                && b.y_max <= safe.y_max + 1e-9;
            assert_eq!(bounds.fits_safe_area, fits, "verdict for {}", bounds.cue_id);
            assert_eq!(
                bounds.overflow_x_px > 0.0,
                b.x_min < safe.x_min || b.x_max > safe.x_max
            );
        }
        // Code: highlighted line inside the panel, readable
        // size, inert text present only in its beat.
        let panel = &moved.geometry.panel;
        let hl = &moved.highlight_bounds;
        assert!(
            hl.x_min >= panel.x_min
                && hl.x_max <= panel.x_max
                && hl.y_min >= panel.y_min
                && hl.y_max <= panel.y_max,
            "highlight inside panel at {}px: {hl:?} panel {panel:?}",
            moved.brief.width_px
        );
        assert!(
            moved.code_font_px >= lesson::MIN_CODE_FONT_PX,
            "code font {}px at {}px wide",
            moved.code_font_px,
            moved.brief.width_px
        );
        let in_beat = layer_bounds(
            &moved,
            1080,
            &lesson::highlight_layer_id(moved.brief.highlight_line),
        );
        let before_beat = layer_bounds(
            &moved,
            100,
            &lesson::highlight_layer_id(moved.brief.highlight_line),
        );
        assert!(
            in_beat.x_max - in_beat.x_min > before_beat.x_max - before_beat.x_min + 1.0,
            "highlight ink exists only in its beat"
        );
        assert!(
            layer_glyph_count(
                &moved,
                1080,
                &lesson::highlight_layer_id(moved.brief.highlight_line)
            ) > 1
        );
    }

    // Default captions fit the safe area at 1280x720 with the
    // real font; at 640x360 the verdicts stay consistent.
    let plan1280 = lesson::direct_lesson(lesson::sample_brief(), &fonts).expect("1280 plans");
    for bounds in &plan1280.caption_bounds {
        assert!(
            bounds.fits_safe_area,
            "default caption fits at 1280: {} {:?}",
            bounds.cue_id, bounds.bounds
        );
    }
    // Long Spanish text reports overflow at both canvases
    // (planning still succeeds; nothing is shrunk silently).
    for mut brief in [lesson::sample_brief(), brief_640()] {
        let mut captions: Vec<String> =
            (0..6).map(|i| lesson::default_caption(i, &brief)).collect();
        captions[5] = "Cada petición va a un único Pod elegible y ninguna petición se reparte entre todas las réplicas al mismo tiempo, además el destino de la siguiente petición no sigue un orden fijo garantizado.".into();
        brief.captions = Some(captions);
        let plan = lesson::direct_lesson(brief.clone(), &fonts).expect("long caption still plans");
        let last = &plan.caption_bounds[5];
        assert!(
            !last.fits_safe_area,
            "long caption overflows at {}px",
            brief.width_px
        );
        assert!(
            last.overflow_x_px > 0.0,
            "overflow quantified at {}px",
            brief.width_px
        );
    }
    // Negative controls: unknown node, box pushed out, bad canvas.
    let mut unknown = lesson::sample_brief();
    unknown.node_offsets = vec![NodeOffset {
        id: "pod-9".into(),
        dx_px: 1.0,
        dy_px: 1.0,
    }];
    assert_eq!(
        lesson::validate_brief(&unknown).unwrap_err().code,
        lesson::INVALID_NODE_OFFSET
    );
    let mut pushed = brief_640();
    pushed.node_offsets = vec![NodeOffset {
        id: "service".into(),
        dx_px: 400.0,
        dy_px: 0.0,
    }];
    assert_eq!(
        lesson::validate_brief(&pushed).unwrap_err().code,
        lesson::INVALID_NODE_OFFSET
    );
    let mut bad_canvas = lesson::sample_brief();
    bad_canvas.width_px = 800;
    bad_canvas.height_px = 450;
    assert_eq!(
        lesson::validate_brief(&bad_canvas).unwrap_err().code,
        lesson::INVALID_CANVAS
    );
}

/// AC3: cue times and text bounds cost zero image encodes;
/// preview rasterizes only the selected transition frames;
/// the `[480, 600)` correction changes exactly that window,
/// preserves graph, other layers and the approved source,
/// and charges only the 120 recomposed frames.
#[test]
fn sai189_zero_encode_preview_and_bounded_correction() {
    let plan = lesson::direct_lesson_declared(lesson::sample_brief()).expect("plans");
    assert_eq!(plan.counters.images_encoded, 0);
    assert_eq!(plan.counters.frames_encoded, 0);
    assert_eq!(plan.counters.frames_recomposed, 0);
    assert!(
        plan.counters.frames_sampled > 0,
        "bounds sampling counted apart"
    );

    let fonts = fonts();
    let selected = [0u32, 479, 480, 504, 719, 1439];
    let preview = lesson::preview_frames(&plan, &fonts, &selected).expect("preview");
    assert_eq!(preview.frames_rasterized, selected.len() as u64);
    assert_eq!(preview.images_encoded, selected.len() as u64);
    assert_eq!(
        preview.frames.iter().map(|f| f.frame).collect::<Vec<_>>(),
        selected.to_vec()
    );
    assert_ne!(preview.frames[0].digest, preview.frames[5].digest);
    assert_eq!(
        lesson::preview_frames(&plan, &fonts, &[480, 480])
            .unwrap_err()
            .code,
        lesson::INVALID_BRIEF
    );
    assert_eq!(
        lesson::preview_frames(&plan, &fonts, &[1440])
            .unwrap_err()
            .code,
        saiakera::vector::FRAME_OUT_OF_RANGE
    );

    let (corrected, report) = lesson::correct_caption(
        &plan,
        &lesson::DeclaredMeasurer,
        "cue-003",
        (480, 600),
        "Texto corregido: una petición, un único Pod elegible.",
    )
    .expect("correction applies");
    assert_eq!(report.window, [480, 600]);
    assert_eq!(
        report.corrected_text,
        "Texto corregido: una petición, un único Pod elegible."
    );
    assert_eq!(report.affected_frames, (480..600).collect::<Vec<_>>());
    assert_eq!(report.frames_recomposed, 120);
    assert_eq!(report.images_encoded, 0);
    assert_eq!(report.graph_digest_before, report.graph_digest_after);
    assert_eq!(report.source_digest_before, report.source_digest_after);
    assert_eq!(corrected.graph_digest, plan.graph_digest);
    assert_eq!(corrected.source_digest, plan.source_digest);
    assert_eq!(corrected.counters.frames_recomposed, 120);
    assert_eq!(corrected.counters.images_encoded, 0);
    assert!(
        report
            .reused_layer_ids
            .iter()
            .any(|id| id == lesson::TRACE_LAYER)
    );
    assert!(
        !report
            .reused_layer_ids
            .iter()
            .any(|id| id == lesson::CAPTION_LAYER)
    );
    assert_eq!(report.new_world_simulation_steps, 0);
    // Inside the window the corrected wording shapes; after
    // it the original wording returns; outside, nothing moved.
    let inside = layer_bounds(&corrected, 540, lesson::CAPTION_LAYER);
    let after = layer_bounds(&corrected, 660, lesson::CAPTION_LAYER);
    let original_after = layer_bounds(&plan, 660, lesson::CAPTION_LAYER);
    assert!(
        close(after.x_min, original_after.x_min) && close(after.x_max, original_after.x_max),
        "after-window wording preserved"
    );
    assert!(
        !close(inside.x_min, after.x_min) || !close(inside.x_max, after.x_max),
        "corrected wording differs inside the window"
    );
    // The approved manifest is byte-identical after correction.
    assert_eq!(
        lesson::export_cue_manifest(&corrected),
        lesson::export_cue_manifest(&plan)
    );
    // Refusals: window outside [480,600), wrong cue, empty text.
    assert_eq!(
        lesson::correct_caption(&plan, &lesson::DeclaredMeasurer, "cue-003", (600, 720), "x")
            .unwrap_err()
            .code,
        "correction_out_of_window"
    );
    assert_eq!(
        lesson::correct_caption(&plan, &lesson::DeclaredMeasurer, "cue-001", (480, 600), "x")
            .unwrap_err()
            .code,
        "correction_out_of_window"
    );
    assert_eq!(
        lesson::correct_caption(
            &plan,
            &lesson::DeclaredMeasurer,
            "cue-003",
            (480, 600),
            "  "
        )
        .unwrap_err()
        .code,
        "cue_invalid_text"
    );
}

fn write_voice_fixture(path: &Path, total_per_channel: u64, starts: &[u64]) {
    let mut interleaved = vec![0i16; (total_per_channel * 2) as usize];
    for &start in starts {
        for i in 0..4800u64 {
            let at = start + i;
            if at >= total_per_channel {
                break;
            }
            let value =
                (8000.0 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin()) as i16;
            interleaved[(at * 2) as usize] = value;
            interleaved[(at * 2 + 1) as usize] = value;
        }
    }
    let data_len = (interleaved.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for value in &interleaved {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes).expect("voice fixture");
}

fn digest(frame: &[u8]) -> String {
    blake3::hash(frame).to_hex().to_string()
}

/// AC4: after explicit local submission the job encodes 1,440
/// outputs that decode back in the expected event order; cue
/// endpoints verify; the manifest is portable and matches
/// the SAI-190 fixture contract; the installed narration
/// consumer mixes over the lesson; and a missing encoder
/// fails the job with no artifact (never a complete video).
#[test]
fn sai189_encode_decode_voices_and_missing_encoder() {
    let dir = tmpdir("encode");
    let brief = brief_640();
    let plan = lesson::direct_lesson_declared(brief.clone()).expect("plans");

    // Portable manifest: parses standalone, contract shape is
    // the shared SAI-190 schema with exclusive ends.
    let exported = lesson::export_cue_manifest(&plan);
    let parsed = narration::parse_cues(&exported).expect("manifest parses standalone");
    assert_eq!(parsed.film.as_deref(), Some(lesson::FILM_ID));
    assert_eq!(parsed.cues.len(), 6);
    let resolved = narration::resolve_cues(&lesson::lesson_film(), &parsed).expect("resolves");
    for cue in &resolved {
        assert_eq!(cue.end_sample - cue.start_sample, 480_000);
    }
    let vtt = narration::render_webvtt(&resolved);
    let reparsed = narration::parse_webvtt(&vtt).expect("webvtt round-trips");
    assert_eq!(reparsed.len(), 6);
    for (expected, actual) in resolved.iter().zip(reparsed.iter()) {
        assert_eq!(actual.start_ms, expected.start_ms);
        assert_eq!(actual.end_ms, expected.end_ms);
        assert_eq!(actual.text, expected.text);
    }

    // SAI-190 fixture contract: the same parser, rounding
    // rule and known answers over its own 1,440-frame film.
    let fixture_film = film::load(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/narration-lesson-film.json")
            .to_str()
            .expect("utf8 path"),
    )
    .expect("fixture film loads");
    let fixture_manifest = narration::parse_cues_file(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/narration-lesson-cues.json"),
    )
    .expect("fixture cues parse");
    let fixture_resolved =
        narration::resolve_cues(&fixture_film, &fixture_manifest).expect("fixture resolves");
    assert_eq!(fixture_resolved[0].end_sample, 72_000, "F36 known answer");
    assert_eq!(
        fixture_resolved[2].start_sample, 192_000,
        "F96 known answer"
    );
    assert!(fixture_resolved[1].overlaps_hold);
    assert!(fixture_resolved[3].spans_cut);

    // Missing-encoder negative control, through a real job:
    // the backend bound to an undiscoverable encoder fails at
    // execute, the job ends failed, and no artifact exists.
    let mut bogus_profile = lesson::encode_profile(&brief);
    bogus_profile.encoder = "libnope189".to_string();
    let mut bogus_backend =
        lesson::LessonBackend::new_with_profile(&brief, fonts(), bogus_profile).expect("backend");
    let bogus_intention = bogus_backend.intention(
        "k8s-service-lesson",
        "director",
        lesson::source_revision(),
        "2027-06-22",
    );
    let cap = saiakera::budget::Amount {
        amount_value: 100_000,
        unit: "frame".into(),
    };
    let store = JobStore::open(dir.join("jobs"), "k8s-service-lesson", cap.clone()).expect("store");
    let grant = JobGrant::owner("director");
    let submitted = store
        .submit(&bogus_intention, &grant, "2026-12-22")
        .expect("submit");
    let ctx = OperationContext::unlimited();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let failed = store
        .execute(
            &submitted.view.job_id,
            &grant,
            &mut bogus_backend,
            &ctx,
            "2026-12-22",
            &mut hook,
        )
        .unwrap_err();
    assert_eq!(failed.code, saiakera::headless_encode::ENCODER_UNAVAILABLE);
    let view = store
        .status(&submitted.view.job_id, &grant)
        .expect("status");
    assert_eq!(view.state, JobState::Failed);
    assert!(view.artifact.is_none(), "no artifact from a failed encode");
    let artifact = dir
        .join("jobs")
        .join("artifacts")
        .join(format!("{}.bin", submitted.view.job_id));
    assert!(
        !artifact.exists(),
        "no apparent complete video without an encoder"
    );

    // Full delivery when the encoder is discovered (explicit
    // absence above is the NOT_RUN branch when it is not).
    if discover_encoder("libx264").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let mut backend = lesson::LessonBackend::new(&brief, fonts()).expect("backend");
    let rasterized = backend.frames_rasterized();
    let intention = backend.intention(
        "k8s-service-lesson",
        "director",
        lesson::source_revision(),
        "2027-06-22",
    );
    // A separate store: the brief-derived idempotency key is
    // shared with the bogus-profile intention above, whose
    // different backend binding is a conflict by design.
    let store = JobStore::open(dir.join("jobs-real"), "k8s-service-lesson", cap).expect("store");
    let submitted = store
        .submit(&intention, &grant, "2026-12-22")
        .expect("submit");
    assert!(submitted.created, "first submission creates the job");
    let done = store
        .execute(
            &submitted.view.job_id,
            &grant,
            &mut backend,
            &ctx,
            "2026-12-22",
            &mut hook,
        )
        .expect("execute");
    assert!(done.rendered);
    assert_eq!(rasterized.load(Ordering::SeqCst), 1440);
    // Replay is not duplicate work.
    let replay = store
        .submit(&intention, &grant, "2026-12-22")
        .expect("replay");
    assert!(!replay.created);
    let opened = store
        .open_artifact(&done.handle, &grant, "2026-12-22")
        .expect("open");
    let movie = std::fs::read(&opened).expect("movie bytes");
    assert!(!movie.is_empty());
    let lesson_mp4 = dir.join("lesson.mp4");
    std::fs::write(&lesson_mp4, &movie).expect("movie file");

    let decoded = decode_all_frames(&movie, brief.width_px, brief.height_px).expect("decode");
    assert_eq!(decoded.len(), 1440, "every output decodes");
    let digests: Vec<String> = decoded.iter().map(|f| digest(f)).collect();
    let mids = [120usize, 360, 600, 840, 1080, 1320];
    let mut seen = std::collections::BTreeSet::new();
    for &frame in &mids {
        assert!(
            seen.insert(digests[frame].clone()),
            "beat mid {frame} distinct"
        );
    }
    assert_eq!(digests[60], digests[180], "reveal beat static");
    assert_eq!(digests[540], digests[660], "trace beat static");
    assert_eq!(digests[1260], digests[1400], "recap beat static");

    // The installed SAI-190 voice consumer over the lesson:
    // fixture voice in, muxed delivery out, cues aligned.
    let film_path = dir.join("lesson-film.json");
    std::fs::write(
        &film_path,
        serde_json::to_string(&lesson::lesson_film()).expect("film json"),
    )
    .expect("film file");
    let cues_path = dir.join("lesson-cues.json");
    std::fs::write(&cues_path, &exported).expect("cues file");
    let starts: Vec<u64> = resolved.iter().map(|cue| cue.start_sample).collect();
    let voice_path = dir.join("lesson-voice.wav");
    write_voice_fixture(&voice_path, 1440 * 2000, &starts);
    let options = narration::MixOptions {
        channel_policy: narration::ChannelPolicy::StereoPassthrough,
        ..narration::MixOptions::default()
    };
    let report = narration::run(
        film_path.to_str().expect("utf8 path"),
        &cues_path,
        Some(&voice_path),
        &lesson_mp4,
        &dir.join("lesson-narrated.mp4"),
        &narration::RunParams {
            options: &options,
            ffmpeg: Path::new("ffmpeg"),
            ffprobe: Path::new("ffprobe"),
            ctx: &OperationContext::unlimited(),
        },
    )
    .expect("narration consumer mixes the lesson");
    assert_eq!(report.film, lesson::FILM_ID);
    assert_eq!(report.frames, 1440);
    assert_eq!(report.mode, "with_voice");
    assert_eq!(report.cues.len(), 6);
    assert_eq!(report.drift.pcm_max_abs_error_samples, 0);
    assert!(dir.join("lesson-narrated.mp4").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
