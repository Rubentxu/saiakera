//! SAI-182 typed consumer: arrange the installed orrery
//! board, publish its animatic range manifest, retime one
//! edit edge and undo it, then encode the held stills as a
//! labelled animatic — with zero new scene renders.
//!
//! ```text
//! cargo run --release --locked --example sai182_animatic -- /tmp/animatic.mp4
//! ```
//!
//! Without an argument the movie goes to
//! `$TMPDIR/saiakera-animatic-example.mp4`. The summary
//! lines are the evidence: exact `[0,84)` coverage by eight
//! held ranges, 84 output frames at 24 fps (3.5 s), eight
//! source stills, zero scene renders, and a decoded frame
//! count read back from the encoded movie.

use saiakera::animatic::{
    AnimaticPlan, AnimaticProfile, AnimaticSession, GapPolicy, prepare_animatic,
};
use saiakera::headless_encode::decode_all_frames;
use saiakera::operation::OperationContext;
use saiakera::procedural::{OrreryParams, ParameterValues};
use saiakera::storyboard::{StoryboardRequest, StoryboardSession};
use std::collections::BTreeMap;
use std::process::ExitCode;

fn main() -> ExitCode {
    let output = std::env::args().nth(1).unwrap_or_else(|| {
        std::env::temp_dir()
            .join("saiakera-animatic-example.mp4")
            .to_string_lossy()
            .into_owned()
    });
    let resolved = OrreryParams::resolve(&ParameterValues::new()).expect("orrery defaults resolve");
    let plan = resolved.expand(7).expect("orrery plan expands");
    let source_rate = plan.document.film.rate();
    let ctx = OperationContext::unlimited();

    let mut board = StoryboardSession::new();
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
    let manifest_board = board.build_manifest(&request, &ctx).expect("board builds");
    for panel in &manifest_board.panels {
        board
            .materialize(panel.index, &ctx)
            .expect("panel materializes");
    }
    let rasterizations = board.rasterizations();

    let mut session = AnimaticSession::new();
    let plan_animatic = AnimaticPlan {
        gap_policy: GapPolicy::Refuse,
        output_rate: None,
        edges: Vec::new(),
        undo_last: false,
    };
    let manifest = prepare_animatic(&mut session, &board, &plan_animatic, source_rate)
        .expect("animatic manifest validates")
        .clone();
    for range in &manifest.ranges {
        println!(
            "range panel={} source=[{},{}) still=F{} world={}",
            range.panel_index,
            range.source_start,
            range.source_end,
            range.source_montage,
            range.world
        );
    }
    // Retime one frame and undo it: the manifest must return
    // byte-identically (digest included) to the first check.
    let revision = manifest.animatic_revision.clone();
    session
        .move_edge(4, 25, &revision)
        .expect("one-frame retime applies");
    let retimed = session.manifest().expect("timeline stands").clone();
    println!(
        "retimed frame24_panel={} duration_s={}",
        retimed.panel_at_source(24).expect("frame 24 covered"),
        retimed.duration.seconds
    );
    session
        .undo_edge(&retimed.animatic_revision)
        .expect("undo applies");
    let restored = session.manifest().expect("timeline stands");
    assert_eq!(restored.manifest_digest, manifest.manifest_digest);
    assert_eq!(restored.ranges, manifest.ranges);

    let profile = AnimaticProfile::board_surface(restored.output_rate);
    let report = session
        .encode(&board, &profile, &ctx, &mut |_| {})
        .expect("animatic encodes from held stills");
    let movie = session
        .last_complete()
        .expect("completion retained")
        .bytes
        .clone();
    std::fs::write(&output, &*movie).expect("movie writes to the named path");
    let decoded =
        decode_all_frames(&movie, profile.width, profile.height).expect("encoded animatic decodes");
    println!(
        "animatic kind={} frames={} decoded={} duration_s={} distinct_stills={} held_frames={} scene_renders={} still_decodes={} rasterizations={} continuous_action={}",
        report.artifact_kind,
        report.output_frames,
        decoded.len(),
        report.duration.seconds,
        report.coverage.distinct_source_stills,
        report.coverage.held_frames,
        report.counters.scene_renders,
        report.counters.still_decodes,
        rasterizations,
        report.certifies_continuous_action,
    );
    println!("movie={output} digest={}", report.movie_digest);
    ExitCode::SUCCESS
}
