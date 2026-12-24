//! SAI-189 acceptance: one typed brief becomes a 60 s / 24 fps
//! narrated Kubernetes request-path lesson. AC1 one traced
//! request without fan-out or guaranteed order; AC2 moved
//! anchors, readable code and honest safe-area verdicts at
//! 640x360 and 1280x720; AC3 zero-encode cues/bounds, bounded
//! preview and the `[480, 600)` correction; AC4 explicit
//! local-job encode decoded back at 1,440 outputs, cue
//! endpoints, the portable manifest, the SAI-190 fixture and
//! voice consumer, and a missing encoder that can never look
//! complete. SAI-197 adds identity binding: the lesson job id
//! binds brief (traced Pod, cues), font, profile and clock, so
//! a completed movie replays only with its own cues.
//! Run with `./scripts/gates.sh g1 sai189`.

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
    // A separate store keeps this delivery leg independent:
    // the material fingerprint (hence the derived retry key
    // and the bound backend) already differs with the bogus
    // profile submitted above (SAI-197).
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

/// Stub backend bound under a lesson intention's own backend
/// name: renders fixed stand-in movie bytes (no encoder), so
/// the store pair/receipt behaviour is exercised without
/// encoding. The render counter proves replay renders nothing.
struct StubBackend {
    name: String,
    bytes: Vec<u8>,
    renders: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl saiakera::jobs::RenderBackend for StubBackend {
    fn name(&self) -> &str {
        &self.name
    }
    fn render(
        &mut self,
        _input: &saiakera::jobs::JobInput,
        _ctx: &OperationContext,
    ) -> Result<Vec<u8>, saiakera::jobs::JobError> {
        self.renders.fetch_add(1, Ordering::SeqCst);
        Ok(self.bytes.clone())
    }
}

/// SAI-197: the job identity of a lesson binds its material
/// result — validated brief (traced Pod and captions/cues),
/// effective font, profile and clock — beside client and
/// project. Two valid briefs tracing different Pods under one
/// client never share a job id, so a completed movie is only
/// ever replayed with the cues it was rendered with; identical
/// material replays one job with no extra render, under any
/// retry key. A partial publication exposes no handle until
/// reconciliation adopts what verifies, a stale receipt never
/// verifies against another job's handle, and unrelated job
/// types keep their identity.
#[test]
fn sai197_lesson_identity_binds_pod_cues_and_font() {
    let dir = tmpdir("sai197");
    let mut brief_a = brief_640();
    brief_a.chosen_pod = 0;
    let mut brief_b = brief_640();
    brief_b.chosen_pod = 1;
    assert_eq!(brief_a.pods[0].label, "pod-1");
    assert_eq!(brief_b.pods[1].label, "pod-2");
    let backend_a = lesson::LessonBackend::new(&brief_a, fonts()).expect("backend A plans");
    let backend_b = lesson::LessonBackend::new(&brief_b, fonts()).expect("backend B plans");
    let intention = |backend: &lesson::LessonBackend, owner: &str| {
        backend.intention(
            "k8s-service-lesson",
            owner,
            lesson::source_revision(),
            "2027-06-22",
        )
    };
    let int_a = intention(&backend_a, "director");
    let int_b = intention(&backend_b, "director");
    // First check (no encoding): Pod 1 vs Pod 2 under one client.
    assert_ne!(
        saiakera::jobs::job_id_for(&int_a),
        saiakera::jobs::job_id_for(&int_b),
        "traced Pod selection must change the job identity"
    );
    assert_ne!(
        int_a.backend, int_b.backend,
        "material rides in the bound backend"
    );
    assert_ne!(int_a.idempotency_key, int_b.idempotency_key);
    // Repeat of the exact first request: identical identity.
    let backend_a2 = lesson::LessonBackend::new(&brief_a, fonts()).expect("backend A repeat plans");
    let int_a2 = intention(&backend_a2, "director");
    assert_eq!(
        saiakera::jobs::job_id_for(&int_a2),
        saiakera::jobs::job_id_for(&int_a)
    );
    assert_eq!(int_a2.idempotency_key, int_a.idempotency_key);
    // A cue-text change is a different belongs-together pair.
    let mut brief_c = brief_a.clone();
    let mut captions: Vec<String> = (0..6)
        .map(|i| lesson::default_caption(i, &brief_a))
        .collect();
    captions[5] = "Cada petición va a un único Pod elegible.".into();
    brief_c.captions = Some(captions);
    let int_c = intention(
        &lesson::LessonBackend::new(&brief_c, fonts()).expect("backend C"),
        "director",
    );
    assert_ne!(
        saiakera::jobs::job_id_for(&int_c),
        saiakera::jobs::job_id_for(&int_a),
        "cue change must change the job identity"
    );
    // A font-byte change invalidates reuse of the same brief.
    let mut font_bytes = fixture("fixtures/fonts/LiberationSans-Regular.ttf");
    let last = font_bytes.len() - 1;
    font_bytes[last] ^= 0xFF;
    let mut alt_fonts = FontSet::new();
    alt_fonts.add_bytes(lesson::FONT_ID, font_bytes);
    let int_font = intention(
        &lesson::LessonBackend::new(&brief_a, alt_fonts).expect("backend font"),
        "director",
    );
    assert_ne!(
        saiakera::jobs::job_id_for(&int_font),
        saiakera::jobs::job_id_for(&int_a),
        "font change must change the job identity"
    );
    // Another client is another identity for the same material.
    assert_ne!(
        saiakera::jobs::job_id_for(&intention(&backend_a, "other-teacher")),
        saiakera::jobs::job_id_for(&int_a)
    );

    // Small store: complete A, then B must render its own movie
    // instead of replaying A's bytes under B's cues.
    let cap = saiakera::budget::Amount {
        amount_value: 100_000,
        unit: "frame".into(),
    };
    let store = JobStore::open(dir.join("jobs"), "k8s-service-lesson", cap).expect("store");
    let grant = JobGrant::owner("director");
    let sub_a = store
        .submit(&int_a, &grant, "2026-12-22")
        .expect("submit A");
    assert!(sub_a.created, "first A submission creates its job");
    let sub_b = store
        .submit(&int_b, &grant, "2026-12-22")
        .expect("submit B");
    assert!(sub_b.created, "B is its own job, never a replay of A");
    assert_ne!(sub_b.view.job_id, sub_a.view.job_id);

    let renders_a = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut stub_a = StubBackend {
        name: int_a.backend.clone(),
        bytes: b"movie tracing pod-1 with its own cues".to_vec(),
        renders: renders_a.clone(),
    };
    let ctx = OperationContext::unlimited();
    let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
    let done_a = store
        .execute(
            &sub_a.view.job_id,
            &grant,
            &mut stub_a,
            &ctx,
            "2026-12-22",
            &mut hook,
        )
        .expect("execute A");
    assert!(done_a.rendered);
    saiakera::jobs::verify_receipt(&done_a.receipt, &done_a.handle).expect("A receipt verifies");

    // Partial publication of B: interrupted with the artifact
    // linked but unmarked — no handle exists, nothing completes.
    let renders_b = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut stub_b = StubBackend {
        name: int_b.backend.clone(),
        bytes: b"movie tracing pod-2 with its own cues".to_vec(),
        renders: renders_b.clone(),
    };
    let mut dying_hook = |point: saiakera::jobs::ExecPoint| {
        if point == saiakera::jobs::ExecPoint::DuringPublication {
            Err(saiakera::jobs::JobError {
                code: saiakera::jobs::INTERRUPTED,
                message: "simulated crash during publication".into(),
                path: None,
            })
        } else {
            Ok(())
        }
    };
    assert!(
        store
            .execute(
                &sub_b.view.job_id,
                &grant,
                &mut stub_b,
                &ctx,
                "2026-12-22",
                &mut dying_hook,
            )
            .is_err(),
        "interrupted publication fails the attempt"
    );
    let view_b = store.status(&sub_b.view.job_id, &grant).expect("status B");
    assert_eq!(view_b.state, JobState::Unknown);
    assert!(
        view_b.artifact.is_none(),
        "partial publication exposes no handle"
    );
    // Safe recovery: reconcile adopts the verified linked bytes
    // without re-rendering; A's accepted pair is unaltered.
    let settled_b = store
        .reconcile(&sub_b.view.job_id, &grant, "2026-12-22")
        .expect("reconcile B");
    assert_eq!(settled_b.state, JobState::Complete);
    let handle_b = settled_b.artifact.clone().expect("adopted handle");
    assert_eq!(
        renders_b.load(Ordering::SeqCst),
        1,
        "recovery renders nothing new"
    );
    assert_eq!(
        saiakera::jobs::verify_receipt(&done_a.receipt, &handle_b)
            .unwrap_err()
            .code,
        saiakera::jobs::RECEIPT_MISMATCH,
        "A's stale receipt never verifies against B's handle"
    );
    let opened_a = store
        .open_artifact(&done_a.handle, &grant, "2026-12-22")
        .expect("open A");
    let opened_b = store
        .open_artifact(&handle_b, &grant, "2026-12-22")
        .expect("open B");
    assert_eq!(std::fs::read(&opened_a).expect("A bytes"), stub_a.bytes);
    assert_eq!(std::fs::read(&opened_b).expect("B bytes"), stub_b.bytes);
    assert_ne!(opened_a, opened_b, "each job recovers by its own identity");
    let view_a_after = store
        .status(&sub_a.view.job_id, &grant)
        .expect("status A after B");
    assert_eq!(view_a_after.artifact, Some(done_a.handle.clone()));

    // Replay of the exact first request: same job, no extra render.
    let rendered_before = renders_a.load(Ordering::SeqCst);
    let replay_a = store
        .submit(&int_a, &grant, "2026-12-22")
        .expect("replay A");
    assert!(!replay_a.created);
    assert_eq!(replay_a.view.job_id, sub_a.view.job_id);
    let done_replay = store
        .execute(
            &replay_a.view.job_id,
            &grant,
            &mut stub_a,
            &ctx,
            "2026-12-22",
            &mut hook,
        )
        .expect("execute replay A");
    assert!(!done_replay.rendered, "complete replay renders nothing");
    assert_eq!(done_replay.receipt, done_a.receipt);
    assert_eq!(renders_a.load(Ordering::SeqCst), rendered_before);
    // Retries stay separate from material identity: a fresh
    // retry key over identical material is the same job.
    let mut retry_a = int_a.clone();
    retry_a.idempotency_key = "retry-second-attempt".into();
    assert_eq!(
        saiakera::jobs::job_id_for(&retry_a),
        saiakera::jobs::job_id_for(&int_a)
    );
    let retried = store
        .submit(&retry_a, &grant, "2026-12-22")
        .expect("retry submit");
    assert!(!retried.created);
    assert_eq!(retried.view.job_id, sub_a.view.job_id);

    // Injected clock: expiry is inclusive, then the handle dies;
    // another principal cannot even read the job (isolation).
    assert!(
        store
            .open_artifact(&done_a.handle, &grant, "2027-06-22")
            .is_ok()
    );
    assert_eq!(
        store
            .open_artifact(&done_a.handle, &grant, "2027-06-23")
            .unwrap_err()
            .code,
        saiakera::jobs::HANDLE_EXPIRED
    );
    assert_eq!(
        store
            .status(&sub_a.view.job_id, &JobGrant::owner("other-teacher"))
            .unwrap_err()
            .code,
        saiakera::jobs::PERMISSION_DENIED
    );

    // Unrelated job types keep their identity contract intact.
    let generic = |key: &str| saiakera::jobs::JobIntention {
        project_id: "k8s-service-lesson".into(),
        owner: "director".into(),
        idempotency_key: key.into(),
        base_revision: "rev-generic".into(),
        backend: saiakera::jobs::FAKE_BACKEND.into(),
        input: saiakera::jobs::JobInput::Cinematic(saiakera::jobs::CinematicInput {
            frame: 0,
            count: 10,
            fps: 24,
            end_cm: 0,
        }),
        input_digest: saiakera::jobs::job_input_digest(&saiakera::jobs::JobInput::Cinematic(
            saiakera::jobs::CinematicInput {
                frame: 0,
                count: 10,
                fps: 24,
                end_cm: 0,
            },
        )),
        quota: saiakera::budget::Amount {
            amount_value: 10,
            unit: "frame".into(),
        },
        expires_on: "2027-06-22".into(),
    };
    assert_eq!(
        saiakera::jobs::job_id_for(&generic("g1")),
        saiakera::jobs::job_id_for(&generic("g2"))
    );
    let generic_sub = store
        .submit(&generic("g1"), &grant, "2026-12-22")
        .expect("generic submit");
    let mut fake = saiakera::jobs::FakeRenderer;
    let generic_done = store
        .execute(
            &generic_sub.view.job_id,
            &grant,
            &mut fake,
            &ctx,
            "2026-12-22",
            &mut hook,
        )
        .expect("generic execute");
    assert!(generic_done.rendered);
    let _ = std::fs::remove_dir_all(&dir);
}

/// SAI-197 (AC3): the installed command accepts its documented
/// `--date` and `--client` flags (the dispatch normalizes them
/// to `--fecha`/`--cliente`; lesson must accept both). Under
/// one client and store, Pod 1 and Pod 2 encode to distinct
/// jobs whose published cue sidecars name their own traced
/// Pod, an exact replay renders nothing new, and another
/// client cannot claim the same material in that store.
#[test]
fn sai197_installed_lesson_encode_accepts_date_and_client_flags() {
    if discover_encoder("libx264").is_none() {
        return; // explicit NOT_RUN leg, as in AC4 above
    }
    let dir = tmpdir("sai197-cli");
    let font_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/fonts/LiberationSans-Regular.ttf");
    let write_brief = |name: &str, chosen_pod: usize| {
        let mut brief = brief_640();
        brief.chosen_pod = chosen_pod;
        let path = dir.join(name);
        std::fs::write(&path, serde_json::to_string(&brief).expect("brief json"))
            .expect("brief file");
        path
    };
    let brief_pod1 = write_brief("brief-pod1.json", 0);
    let brief_pod2 = write_brief("brief-pod2.json", 1);
    let store = dir.join("store");
    let encode = |brief: &Path, dest: &Path, client: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .arg("lesson")
            .arg("encode")
            .arg(brief)
            .arg(dest)
            .arg(format!("--font={}", font_path.display()))
            .arg(format!("--store={}", store.display()))
            .arg("--expires=2027-06-22")
            .arg("--date=2026-12-22")
            .arg(format!("--client={client}"))
            .output()
            .expect("installed lesson encode runs")
    };
    let dest_pod1 = dir.join("pod1.mp4");
    let out1 = encode(&brief_pod1, &dest_pod1, "director");
    assert!(
        out1.status.success(),
        "documented --date/--client flags are accepted: {}",
        String::from_utf8_lossy(&out1.stdout)
    );
    let report1: serde_json::Value =
        serde_json::from_slice(&out1.stdout).expect("encode report parses");
    assert_eq!(report1["frames_rasterized"], 1440);
    let dest_pod2 = dir.join("pod2.mp4");
    let out2 = encode(&brief_pod2, &dest_pod2, "director");
    assert!(out2.status.success(), "Pod 2 encodes under the same client");
    let report2: serde_json::Value =
        serde_json::from_slice(&out2.stdout).expect("encode report parses");
    assert_ne!(
        report1["job_id"], report2["job_id"],
        "Pod 1 and Pod 2 are distinct jobs under one client"
    );
    assert_ne!(
        report1["material_fingerprint"],
        report2["material_fingerprint"]
    );
    // Each published pair belongs together: the cues beside
    // each movie name that movie's traced Pod.
    let cues1 = std::fs::read_to_string(format!("{}.cues.json", dest_pod1.display()))
        .expect("pod1 cues published");
    let cues2 = std::fs::read_to_string(format!("{}.cues.json", dest_pod2.display()))
        .expect("pod2 cues published");
    assert!(cues1.contains("UN solo Pod: pod-1"), "pod1 pair: {cues1}");
    assert!(cues2.contains("UN solo Pod: pod-2"), "pod2 pair: {cues2}");
    // Exact replay (to a fresh destination: publishing over
    // an existing file is refused by design): same job, zero
    // frames rasterized again, identical movie bytes.
    let dest_replay = dir.join("pod1-replay.mp4");
    let out1_replay = encode(&brief_pod1, &dest_replay, "director");
    assert!(
        out1_replay.status.success(),
        "exact replay succeeds: {}",
        String::from_utf8_lossy(&out1_replay.stdout)
    );
    let replay: serde_json::Value =
        serde_json::from_slice(&out1_replay.stdout).expect("replay report parses");
    assert_eq!(replay["job_id"], report1["job_id"]);
    assert_eq!(replay["frames_rasterized"], 0, "replay renders nothing new");
    assert_eq!(
        std::fs::read(&dest_replay).expect("replay movie"),
        std::fs::read(&dest_pod1).expect("first movie")
    );
    // Isolation: another client cannot take the same material
    // in this store (the derived key is already bound there).
    let dest_other = dir.join("other.mp4");
    let out_other = encode(&brief_pod1, &dest_other, "other-teacher");
    assert!(!out_other.status.success(), "foreign client is refused");
    let refusal = format!(
        "{}{}",
        String::from_utf8_lossy(&out_other.stdout),
        String::from_utf8_lossy(&out_other.stderr)
    );
    assert!(
        refusal.contains(saiakera::jobs::IDEMPOTENCY_CONFLICT),
        "refusal names the binding conflict: {refusal}"
    );
    assert!(!dest_other.exists(), "refused encode publishes no movie");
    let _ = std::fs::remove_dir_all(&dir);
}

fn run_ffmpeg(args: &[&str]) {
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .output()
        .expect("ffmpeg runs");
    assert!(
        out.status.success(),
        "ffmpeg {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn encode_lesson_movie(brief: &LessonBrief, fonts: FontSet, dest: &Path) {
    use saiakera::jobs::RenderBackend as _;
    let mut backend = lesson::LessonBackend::new(brief, fonts).expect("backend plans");
    let ctx = OperationContext::unlimited();
    let bytes = backend
        .render(
            &saiakera::jobs::JobInput::Cinematic(saiakera::jobs::CinematicInput {
                frame: 0,
                count: lesson::FRAMES,
                fps: 24,
                end_cm: 0,
            }),
            &ctx,
        )
        .expect("lesson renders and encodes");
    std::fs::write(dest, bytes).expect("movie file");
}

fn verify_report(brief: &LessonBrief, movie: &Path) -> lesson::LessonVerifyReport {
    lesson::verify_movie(brief, movie, lesson::VERIFY_DEADLINE).expect("verification reports")
}

fn check_named<'a>(report: &'a lesson::LessonVerifyReport, name: &str) -> &'a lesson::VerifyCheck {
    report
        .checks
        .iter()
        .find(|check| check.name == name)
        .unwrap_or_else(|| panic!("check {name} present in {report:?}"))
}

/// SAI-198: verification rejects unrelated movies by checking
/// the requested content, in bounded memory. Six flat colours
/// at a supported size (accepted as an ordered lesson before
/// the fix: decodable, distinct mids, stable beats) now fail
/// as `verify_unrelated_movie`; a switched traced Pod fails
/// as `verify_selected_target_mismatch`; swapped beats as
/// `verify_beat_order_mismatch`; dimensions, rate, frame
/// count, truncation, the deadline and a missing final
/// caption each fail their own named check; an invalid brief
/// is refused before any probe or decoder runs. Legitimate
/// exports pass at both canvases with the declared streaming
/// bound (one frame in flight; peak resident bytes =
/// frame buffer + fixed reader capacity at any duration),
/// boundary evidence at 1199/1200/1439, and extra output
/// rejected early without collecting the movie.
#[test]
fn sai198_verify_rejects_unrelated_and_checks_requested_lesson() {
    if discover_encoder("libx264").is_none() {
        return; // explicit NOT_RUN leg, as in AC4 above
    }
    let dir = tmpdir("sai198");
    let mut brief_a = brief_640();
    brief_a.chosen_pod = 0;
    let brief_b = brief_640(); // traces pod-2 (index 1)
    let movie_a = dir.join("lesson-a640.mp4");
    encode_lesson_movie(&brief_a, fonts(), &movie_a);

    // The invalid control of the plan, repeated: six flat
    // colours, valid size, 1,440 frames — ten seconds each.
    let six = dir.join("six-colors.mp4");
    let colors = ["red", "green", "blue", "yellow", "magenta", "cyan"];
    let mut six_args: Vec<String> = Vec::new();
    for color in colors {
        six_args.push("-f".into());
        six_args.push("lavfi".into());
        six_args.push("-i".into());
        six_args.push(format!("color=c={color}:s=640x360:r=24:d=10"));
    }
    six_args.push("-filter_complex".into());
    six_args.push("[0][1][2][3][4][5]concat=n=6:v=1:a=0".into());
    six_args.push("-c:v".into());
    six_args.push("libx264".into());
    six_args.push("-pix_fmt".into());
    six_args.push("yuv420p".into());
    six_args.push(six.to_string_lossy().into_owned());
    let six_refs: Vec<&str> = six_args.iter().map(String::as_str).collect();
    run_ffmpeg(&six_refs);
    let rejected = verify_report(&brief_b, &six);
    assert!(!rejected.passed, "six flat colours are no lesson");
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_UNRELATED_MOVIE)
    );
    assert!(!check_named(&rejected, "background").passed);
    assert_eq!(rejected.stream_stats.frames_decoded, 1440);

    // The installed command carries the same verdicts: the
    // six-colour control fails with its code on stdout, an
    // invalid brief fails with its code before decoding. This
    // leg runs first, while the just-built binary is the one
    // on disk (the target directory is shared between
    // worktrees; a later parallel build must not be mistaken
    // for this tree's binary).
    let brief_path = dir.join("brief.json");
    std::fs::write(
        &brief_path,
        serde_json::to_string(&brief_b).expect("brief json"),
    )
    .expect("brief file");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .arg("lesson")
        .arg("verify")
        .arg(&brief_path)
        .arg(&six)
        .output()
        .expect("installed verify runs");
    assert!(!out.status.success(), "six colours rejected by the CLI");
    let report: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("verify report parses");
    assert_eq!(report["passed"], false);
    assert_eq!(report["failure_code"], lesson::VERIFY_UNRELATED_MOVIE);
    assert_eq!(report["stream_stats"]["peak_in_flight_frames"], 1);
    let mut bad_brief = brief_b.clone();
    bad_brief.chosen_pod = 9;
    let bad_path = dir.join("brief-bad.json");
    std::fs::write(
        &bad_path,
        serde_json::to_string(&bad_brief).expect("brief json"),
    )
    .expect("brief file");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .arg("lesson")
        .arg("verify")
        .arg(&bad_path)
        .arg(&six)
        .output()
        .expect("installed verify runs");
    assert!(!out.status.success(), "invalid brief rejected by the CLI");
    let refusal = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        refusal.contains(lesson::CHOSEN_POD_OUT_OF_RANGE),
        "brief code precedes decoding: {refusal}"
    );

    // A different valid-size file (test pattern) is unrelated
    // by the same measured background.
    let pattern = dir.join("testsrc.mp4");
    run_ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=640x360:rate=24:duration=60",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        pattern.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_b, &pattern);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_UNRELATED_MOVIE)
    );

    // Legitimate export passes at 640x360; the switched Pod
    // (movie traced pod-1, brief tracing pod-2) fails the
    // selected-target check and only that measured check
    // family.
    let valid = verify_report(&brief_a, &movie_a);
    assert!(valid.passed, "legitimate 640 export verifies: {valid:?}");
    assert_eq!(valid.frames_decoded, 1440);
    assert_eq!(valid.stream_stats.peak_in_flight_frames, 1);
    assert_eq!(
        valid.stream_stats.peak_resident_bytes,
        640 * 360 * 4 + saiakera::headless_encode::STREAM_READER_CAPACITY as u64
    );
    assert_eq!(
        valid.stream_stats.bytes_decoded,
        1440 * 640 * 360 * 4,
        "every frame streamed exactly once, none collected"
    );
    assert!(valid.caption_ink_by_frame[&1439] > 0, "final caption ink");
    assert!(valid.caption_ink_by_frame[&1199] > 0);
    assert!(valid.caption_ink_by_frame[&1200] > 0);
    assert!(
        check_named(&valid, "beat_order").passed,
        "1199 != 1200 boundary inside"
    );
    assert_eq!(valid.chosen_pod_label, "pod-1");
    assert_eq!(
        valid.not_assessed,
        vec!["human_readability".to_string()],
        "no readability claim beyond ink presence"
    );
    let kinds: std::collections::BTreeSet<&str> =
        valid.checks.iter().map(|c| c.kind.as_str()).collect();
    assert!(kinds.contains("structural") && kinds.contains("measured"));
    let switched = verify_report(&brief_b, &movie_a);
    assert!(!switched.passed);
    assert_eq!(
        switched.failure_code.as_deref(),
        Some(lesson::VERIFY_SELECTED_TARGET_MISMATCH)
    );
    assert!(!check_named(&switched, "selected_target").passed);

    // Legitimate export at 1280x720: same in-flight bound,
    // resident peak scaled by the frame size only.
    let brief_1280 = lesson::sample_brief();
    let movie_1280 = dir.join("lesson-1280.mp4");
    encode_lesson_movie(&brief_1280, fonts(), &movie_1280);
    let valid1280 = verify_report(&brief_1280, &movie_1280);
    assert!(valid1280.passed, "legitimate 1280 export verifies");
    assert_eq!(valid1280.stream_stats.peak_in_flight_frames, 1);
    assert_eq!(
        valid1280.stream_stats.peak_resident_bytes,
        1280 * 720 * 4 + saiakera::headless_encode::STREAM_READER_CAPACITY as u64
    );
    assert!(valid1280.caption_ink_by_frame[&1439] > 0);

    // Swapped beats (select before reveal) fail beat order.
    let swapped = dir.join("swapped.mp4");
    run_ffmpeg(&[
        "-i",
        movie_a.to_str().expect("utf8 path"),
        "-filter_complex",
        "[0:v]trim=end_frame=240,setpts=PTS-STARTPTS[b1];[0:v]trim=start_frame=240:end_frame=480,setpts=PTS-STARTPTS[b0];[0:v]trim=start_frame=480,setpts=PTS-STARTPTS[rest];[b0][b1][rest]concat=n=3:v=1:a=0",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-pix_fmt",
        "yuv420p",
        swapped.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_a, &swapped);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_BEAT_ORDER_MISMATCH)
    );

    // A clean short stream fails the frame count; a
    // physically cut file fails as truncated.
    let short = dir.join("short.mp4");
    run_ffmpeg(&[
        "-i",
        movie_a.to_str().expect("utf8 path"),
        "-frames:v",
        "1000",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-pix_fmt",
        "yuv420p",
        short.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_a, &short);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_FRAME_COUNT_MISMATCH)
    );
    assert_eq!(rejected.frames_decoded, 1000);
    let cut = dir.join("cut.mp4");
    let bytes = std::fs::read(&movie_a).expect("movie bytes");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).expect("cut file");
    let rejected = verify_report(&brief_a, &cut);
    assert!(!rejected.passed);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_TRUNCATED_STREAM),
        "physically truncated movie: {rejected:?}"
    );

    // Extra output is rejected at the bound: exactly the
    // declared frames were streamed, the surplus never
    // collected, and the peak bound is unchanged.
    let extra = dir.join("extra.mp4");
    run_ffmpeg(&[
        "-i",
        movie_a.to_str().expect("utf8 path"),
        "-f",
        "lavfi",
        "-i",
        "color=c=white:s=640x360:r=24:d=5",
        "-filter_complex",
        "[0][1]concat=n=2:v=1:a=0",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-pix_fmt",
        "yuv420p",
        extra.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_a, &extra);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_FRAME_COUNT_MISMATCH)
    );
    assert_eq!(rejected.frames_decoded, 1440);
    assert_eq!(
        rejected.stream_stats.bytes_decoded,
        1440 * 640 * 360 * 4,
        "surplus frames were never streamed into evidence"
    );
    assert_eq!(
        rejected.stream_stats.peak_resident_bytes, valid.stream_stats.peak_resident_bytes,
        "the resident bound does not grow with duration"
    );

    // The total deadline names itself.
    let timed_out = lesson::verify_movie(&brief_a, &movie_a, std::time::Duration::from_millis(1))
        .expect("deadline is a failed report, not an error");
    assert!(!timed_out.passed);
    assert_eq!(
        timed_out.failure_code.as_deref(),
        Some(lesson::VERIFY_DEADLINE_EXCEEDED)
    );

    // Dimensions and rate are gated on the probe, before any
    // frame is decoded.
    let big = dir.join("big.mp4");
    run_ffmpeg(&[
        "-i",
        movie_a.to_str().expect("utf8 path"),
        "-vf",
        "scale=1280:720",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-pix_fmt",
        "yuv420p",
        big.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_a, &big);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_DIMENSION_MISMATCH)
    );
    assert_eq!(rejected.frames_decoded, 0, "no decoder launched");
    let slow = dir.join("slow.mp4");
    run_ffmpeg(&[
        "-i",
        movie_a.to_str().expect("utf8 path"),
        "-r",
        "12",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-pix_fmt",
        "yuv420p",
        slow.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_a, &slow);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_RATE_MISMATCH)
    );
    assert_eq!(rejected.frames_decoded, 0, "no decoder launched");

    // Missing final caption: the safe band is blanked from
    // the recap beat on; beat signatures above the band
    // still stand, the caption checks fail by their own code.
    let nocaption = dir.join("nocaption.mp4");
    run_ffmpeg(&[
        "-i",
        movie_a.to_str().expect("utf8 path"),
        "-vf",
        "drawbox=x=26:y=303:w=588:h=50:color=0x18202A:t=fill:enable='gte(t,50)'",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-pix_fmt",
        "yuv420p",
        nocaption.to_str().expect("utf8 path"),
    ]);
    let rejected = verify_report(&brief_a, &nocaption);
    assert!(!rejected.passed);
    assert_eq!(
        rejected.failure_code.as_deref(),
        Some(lesson::VERIFY_MISSING_CAPTION)
    );
    assert!(!check_named(&rejected, "final_caption").passed);
    assert_eq!(rejected.caption_ink_by_frame[&1439], 0);

    // Brief validation precedes probe and decoder: an invalid
    // brief is refused even against a nonexistent movie.
    let mut invalid = brief_a.clone();
    invalid.chosen_pod = 9;
    let err = lesson::verify_movie(
        &invalid,
        &dir.join("does-not-exist.mp4"),
        lesson::VERIFY_DEADLINE,
    )
    .unwrap_err();
    assert_eq!(err.code, lesson::CHOSEN_POD_OUT_OF_RANGE);
    let mut bad_canvas = brief_a.clone();
    bad_canvas.width_px = 800;
    bad_canvas.height_px = 450;
    let err = lesson::verify_movie(&bad_canvas, &movie_a, lesson::VERIFY_DEADLINE).unwrap_err();
    assert_eq!(err.code, lesson::INVALID_CANVAS);

    let _ = std::fs::remove_dir_all(&dir);
}
