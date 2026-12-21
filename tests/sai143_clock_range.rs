//! SAI-143: a film clock range read in one call, without drawing
//! frames.
//!
//! The fixture is the `film` field of
//! `examples/one-actor/walk-two-shot-rehearsal.json`: shot A is the
//! identity `[0, 36)` over worlds `[0, 36)`, and shot B `[36, 60)`
//! declares a mapping that reads worlds 36..=41, freezes world 42
//! over locals 6..18 (montage 42..54) and resumes reading 42 at
//! local 18. The expected worlds below are derived from that
//! declared mapping by hand (and cross-checked against doc-006),
//! never from the implementation under test.
//!
//! Zero draw calls is structural: the domain query only locates
//! placements, so these tests first pin the domain result (size
//! included) and only then exercise the CLI subprocess; the MCP
//! stdio round trip lives in `tests/mcp_stdio.rs` (lane `mcp`).

use saiakera::film::{
    ClockPause, FRAME_BUDGET_EXCEEDED, FRAME_OUT_OF_RANGE, Film, FrameInterval, INVALID_ARGUMENT,
    Interpolation, MAX_CLOCK_RANGE_FRAMES, ShotTimeMapping, TimeRate, TimeSegment,
};
use saiakera::operation::{OPERATION_CANCELLED, OperationContext};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn walk_film() -> Film {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("examples/one-actor/walk-two-shot-rehearsal.json");
    let document: Value =
        serde_json::from_reader(fs::File::open(path).expect("walk rehearsal reads"))
            .expect("walk rehearsal parses");
    let film: Film = serde_json::from_value(document["film"].clone()).expect("film field parses");
    film.validate().expect("walk film validates");
    film
}

fn interval(start: u32, end: u32) -> FrameInterval {
    FrameInterval { start, end }
}

fn worlds(range: &saiakera::film::ClockRange) -> Vec<u32> {
    range.rows.iter().map(|row| row.world_frame).collect()
}

#[test]
fn clock_range_reads_the_declared_freeze_in_one_call() {
    let film = walk_film();
    let range = film.clock_range(interval(41, 56)).expect("range reads");

    assert_eq!(range.start, 41);
    assert_eq!(range.end, 56);
    // Counted from the mapping segments: montage 41 -> local 5 ->
    // world 41; montage 42..55 -> locals 6..18 -> world 42 (the
    // twelve frozen locals 6..17 plus the first resumed local 18
    // still reading 42); montage 55 -> local 19 -> world 43.
    assert_eq!(
        worlds(&range),
        vec![41, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 42, 43,]
    );
    assert_eq!(
        range
            .rows
            .iter()
            .map(|row| row.montage_frame)
            .collect::<Vec<_>>(),
        (41..56).collect::<Vec<_>>()
    );
    assert_eq!(
        range
            .rows
            .iter()
            .map(|row| row.local_frame)
            .collect::<Vec<_>>(),
        (5..20).collect::<Vec<_>>()
    );
    assert!(range.rows.iter().all(|row| row.shot == "B"));

    // The declared pause is the zero-rate segment, clipped to the
    // queried window: montage [42, 54) at world 42.
    assert_eq!(
        range.pauses,
        vec![ClockPause {
            shot: "B".into(),
            start: 42,
            end: 54,
            world_frame: 42,
        }]
    );

    // The domain result alone, compactly serialized before any
    // transport framing, stays below 1,024 UTF-8 bytes.
    let compact = serde_json::to_string(&range).expect("range serializes");
    assert!(
        compact.len() < 1024,
        "15-row domain result is {} compact bytes, over the 1,024 bound: {compact}",
        compact.len()
    );
}

#[test]
fn clock_range_crosses_a_cut_and_a_nonidentity_map() {
    let film = walk_film();
    let range = film.clock_range(interval(34, 39)).expect("range reads");

    let projected: Vec<(u32, &str, u32, u32)> = range
        .rows
        .iter()
        .map(|row| {
            (
                row.montage_frame,
                row.shot.as_str(),
                row.local_frame,
                row.world_frame,
            )
        })
        .collect();
    assert_eq!(
        projected,
        vec![
            (34, "A", 34, 34),
            (35, "A", 35, 35),
            (36, "B", 0, 36),
            (37, "B", 1, 37),
            (38, "B", 2, 38),
        ]
    );
    assert!(range.pauses.is_empty(), "the pause segment starts later");
}

#[test]
fn slow_hold_repeats_do_not_create_a_pause() {
    let mut film = walk_film();
    // Shot B at rate 1/4 under Hold: every world frame is sampled
    // four times in a row, but nothing is declared frozen.
    film.shots[1].time_mapping = Some(ShotTimeMapping {
        interpolation: Interpolation::Hold,
        segments: vec![TimeSegment {
            local_start: 0,
            local_end: 24,
            rate: TimeRate {
                numerator: 1,
                denominator: 4,
            },
            world_at_start: 36,
        }],
    });
    film.validate().expect("slow-motion variant validates");

    let range = film.clock_range(interval(36, 48)).expect("range reads");
    assert_eq!(
        worlds(&range),
        vec![36, 36, 36, 36, 37, 37, 37, 37, 38, 38, 38, 38]
    );
    assert!(
        range.pauses.is_empty(),
        "repeated Hold samples at rate 1/4 are not a declared pause: {:?}",
        range.pauses
    );
}

#[test]
fn clock_range_rejects_invalid_intervals() {
    let film = walk_film();
    let code = |range: FrameInterval| {
        film.clock_range(range)
            .expect_err("invalid range must be rejected")
            .code
    };
    assert_eq!(code(interval(41, 41)), INVALID_ARGUMENT, "empty range");
    assert_eq!(code(interval(56, 41)), INVALID_ARGUMENT, "reversed range");
    assert_eq!(
        code(interval(0, MAX_CLOCK_RANGE_FRAMES + 1)),
        FRAME_BUDGET_EXCEEDED,
        "oversized range"
    );
    assert_eq!(
        code(interval(59, 61)),
        FRAME_OUT_OF_RANGE,
        "range leaving the 60-frame assembly"
    );
    assert_eq!(
        code(interval(60, 61)),
        FRAME_OUT_OF_RANGE,
        "range starting past the assembly"
    );
}

#[test]
fn cancelled_clock_range_never_returns_a_completed_range() {
    let film = walk_film();
    let ctx = OperationContext::with_default_budget();
    ctx.token().cancel();
    let err = film
        .clock_range_with_ctx(interval(41, 56), &ctx)
        .expect_err("a cancelled reading publishes nothing");
    assert_eq!(err.code, OPERATION_CANCELLED);
}

/// Writes the walk film field to a fresh temp directory and returns
/// (dir, path); the caller removes the directory.
fn temp_film_file() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("saiakera-sai143-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir creates");
    let path = dir.join("film.json");
    let document: Value = serde_json::from_reader(
        fs::File::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("examples/one-actor/walk-two-shot-rehearsal.json"),
        )
        .expect("walk rehearsal reads"),
    )
    .expect("walk rehearsal parses");
    fs::write(
        &path,
        serde_json::to_string(&document["film"]).expect("film serializes"),
    )
    .expect("temp film writes");
    (dir, path)
}

#[test]
fn cli_clock_range_agrees_with_the_domain_result() {
    let film = walk_film();
    let domain = film.clock_range(interval(41, 56)).expect("range reads");
    let (dir, path) = temp_film_file();
    let path_str = path.to_str().expect("temp path is utf8");

    let output = Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(["clock-range", path_str, "41", "56"])
        .output()
        .expect("cli runs");
    assert!(
        output.status.success(),
        "cli exits 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("cli publishes JSON");
    assert_eq!(report["schema"], "saiakera.film.clock-range.v1");
    assert_eq!(report["film"], film.film.as_str());
    assert_eq!(report["revision"], film.revision());
    assert_eq!(report["selected_take_id"], Value::Null);
    let domain_value = serde_json::to_value(&domain).expect("domain serializes");
    for key in ["start", "end", "rows", "pauses"] {
        assert_eq!(
            report[key], domain_value[key],
            "CLI and domain agree on {key}"
        );
    }
    // No image surface anywhere in the CLI report.
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        !text.contains("media_type"),
        "no image is delivered: {text}"
    );
    assert!(!text.contains("blake3"), "no image is delivered: {text}");

    for (args, code) in [
        (["56", "41"], INVALID_ARGUMENT),
        (["41", "41"], INVALID_ARGUMENT),
        (["0", "257"], FRAME_BUDGET_EXCEEDED),
        (["59", "61"], FRAME_OUT_OF_RANGE),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_saiakera"))
            .args(["clock-range", path_str, args[0], args[1]])
            .output()
            .expect("cli runs");
        assert!(
            !output.status.success(),
            "range {}..{} must fail",
            args[0],
            args[1]
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("\"{code}\"")),
            "stderr names {code}: {stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "a rejected range publishes no report"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
