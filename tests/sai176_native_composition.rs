//! SAI-176: deliver a complete native Orbe shot and a settled
//! action from local artifacts — the composition proof over
//! the already-delivered pieces. Each test names the
//! acceptance criteria it certifies and re-measures from
//! primary surfaces (library resolution, the built binary,
//! ffprobe/ffmpeg decode); nothing here reuses a prior
//! task's verdict as its own evidence.
//!
//! AC1/AC6: the 84-frame Orbe rehearsal and the 144-frame
//! evade-and-fall action encode to MP4 through the installed
//! binary surface, decode independently (probe + per-frame
//! RGB review at [0, 24, 36, 60, 84, 96, 132, 143] for the
//! action), and keep their declared identities, selected
//! look and final rest — with no implicit approval or upload.
//! AC2: the hollow dial and repeated support set keep their
//! openings and stable identities, and the subject is
//! re-measured after decoration (front rail) instead of
//! reusing the undecorated verdict. AC3: camera/palette
//! changes reuse the same resolved track (pose digest
//! unchanged), the original take is recoverable, a pending
//! local render job cancels safely, and unsupported
//! encoder/finish requests fail precisely without silently
//! changing the requested profile. AC4 (slice): deliberate
//! failures refuse with stable codes and capability claims
//! stay feature-exact. AC5 (Rust slice): two independent
//! expansions of the evade plan and the orrery descriptor
//! normalize identical, with the same digest and counters;
//! the cold-process SDK equivalence runs are the recorded
//! evidence beside this suite. AC7 (slice): the selected
//! encode profile, its backend name and encoder capability
//! are explicit and printed; a software device is refused
//! by name. Encode stages need ffmpeg and report NOT_RUN
//! (sai125 pattern) when it is absent; every pre-encoding
//! check above still runs.
//! SAI-224 (agent journey): bounded CLI discovery names the
//! supported storyboard door, one CLI invocation corrects one
//! Orbe panel caption and delivers the sheet HTML, and the
//! delivered file is verified against the matched typed-SDK
//! route with calls/bytes/elapsed/world/render counters on one
//! `SAI224_EVIDENCE` line (tokens unknown: no telemetry exists
//! on this path). The delivered sheet proves caption text and
//! still identity only — never continuous action or approval.

use saiakera::budget::Amount;
use saiakera::finish::{
    DecodedDeliveredFrame, DecorationPlacement, DeliveredGradeBinding, DeliveredGradePolicy,
    FinishPolicy, FinishReceipt, STALE_FINISH_RECEIPT, UNRELATED_FINISH_RECEIPT,
    UNVERIFIED_FINISH_CLAIM, compare_delivered_grades, compare_finish_series,
    finish_receipt_from_manifest_json, fixture_declaration, fixture_windows, measure_fixture_frame,
};
use saiakera::geometry::inspect::SurfaceExpectation;
use saiakera::geometry::meshgen::support_layout;
use saiakera::headless_encode::{
    DeviceInfo, ENCODER_UNAVAILABLE, EncodeProfile, FfmpegEncoder, SOFTWARE_FALLBACK_REJECTED,
    assess_hardware_device, discover_encoder, encode_intention,
};
use saiakera::jobs::{CinematicInput, JobGrant, JobInput, JobState, JobStore};
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal, subject_screen_position};
use saiakera::motion::bake::BakeLimits;
use saiakera::motion::evade_fall::{
    CheckStatus, EvadeFallIntent, FilmCameraVariant, direct_evade_fall, evade_fall_descriptor,
    evaluate_evade_fall, resolve_evade_fall,
};
use saiakera::operation::OperationContext;
use saiakera::procedural::resolve::inspect_asset;
use saiakera::procedural::schema::{Invocation, ParamValue};
use saiakera::procedural::{DIAL_ID, dial_catalog};
use saiakera::scene::Meter;
use saiakera::storyboard::{StoryboardRequest, StoryboardSession};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_saiakera")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run saiakera")
}

fn run_with_path(args: &[&str], path: &Path) -> Output {
    Command::new(bin())
        .args(args)
        .env("PATH", path)
        .output()
        .expect("run saiakera with a controlled PATH")
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8(output.stdout.clone()).expect("stdout is utf8");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {text}"))
}

fn stderr_code(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let value: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {text}"));
    value["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("stderr JSON carries no error.code: {value}"))
        .to_string()
}

fn stage(name: &str, started: Instant, output: &Output) {
    eprintln!(
        "sai176 stage {name}: exit={:?} elapsed_ms={}",
        output.status.code(),
        started.elapsed().as_millis()
    );
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

/// Scratch in the shared temp root, unique per test and per
/// process; removed by the caller at the end of each stage.
fn scratch_dir(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sai176-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn fixture(rel: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(rel)
        .display()
        .to_string()
}

fn ffmpeg_present() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn ffprobe_present() -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn world_of(report: &Value, id: &str) -> Value {
    report["instances"]
        .as_array()
        .unwrap_or_else(|| panic!("instances array in {report}"))
        .iter()
        .find(|inst| inst["id"] == id)
        .unwrap_or_else(|| panic!("{id} resolved in {report}"))["world"]
        .clone()
}

/// Decoded frame count and rate through ffprobe: the
/// independent decode of the published MP4 (never the
/// manifest's own claim).
fn probe_frames(movie: &Path) -> (u64, String) {
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames,r_frame_rate",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(movie)
        .output()
        .expect("run ffprobe");
    assert_eq!(probe.status.code(), Some(0), "ffprobe on {movie:?}");
    let text = String::from_utf8_lossy(&probe.stdout).to_string();
    let frames = text
        .lines()
        .find_map(|l| l.strip_prefix("nb_read_frames="))
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("nb_read_frames in ffprobe output: {text}"));
    let rate = text
        .lines()
        .find_map(|l| l.strip_prefix("r_frame_rate="))
        .unwrap_or_default()
        .to_string();
    (frames, rate)
}

/// One decoded frame as packed RGB24 through ffmpeg's raw
/// pipe: the review stills are read pixels, not file sizes.
fn decode_frame_rgb(movie: &Path, frame: u32, width: u32, height: u32) -> Vec<u8> {
    let filter = format!("select='eq(n\\,{frame})'");
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(movie)
        .args(["-vf", &filter, "-fps_mode", "passthrough", "-frames:v", "1"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .expect("run ffmpeg decode");
    assert_eq!(out.status.code(), Some(0), "ffmpeg decode of frame {frame}");
    let expected = (width * height * 3) as usize;
    assert_eq!(
        out.stdout.len(),
        expected,
        "frame {frame} decodes to exactly {width}x{height} rgb24"
    );
    out.stdout
}

/// Decoded interval as packed rgb24 frames through one
/// ffmpeg pipe: frames `[from, until)` in delivered order.
fn decode_interval_rgb(
    movie: &Path,
    from: u32,
    until: u32,
    width: u32,
    height: u32,
) -> Vec<Vec<u8>> {
    let filter = format!("select='between(n\\,{from}\\,{})'", until - 1);
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(movie)
        .args([
            "-vf",
            &filter,
            "-fps_mode",
            "passthrough",
            "-frames:v",
            &(until - from).to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ])
        .output()
        .expect("run ffmpeg interval decode");
    assert_eq!(
        out.status.code(),
        Some(0),
        "ffmpeg decode of [{from},{until})"
    );
    let frame_bytes = (width * height * 3) as usize;
    assert_eq!(
        out.stdout.len(),
        (until - from) as usize * frame_bytes,
        "interval [{from},{until}) decodes to exactly {} rgb24 frames at {width}x{height}",
        until - from
    );
    out.stdout.chunks(frame_bytes).map(|c| c.to_vec()).collect()
}

fn file_digest(path: &Path) -> String {
    blake3::hash(&std::fs::read(path).expect("delivered file reads"))
        .to_hex()
        .to_string()
}

/// Mean and population standard deviation of luma over the
/// square crop of half-size `half` around a screen point:
/// the protected-subject region check on decoded pixels.
fn crop_luma_stats(rgb: &[u8], width: u32, height: u32, cx: i32, cy: i32, half: i32) -> (f64, f64) {
    let (mut sum, mut sumsq, mut n) = (0f64, 0f64, 0u64);
    for y in (cy - half)..=(cy + half) {
        for x in (cx - half)..=(cx + half) {
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let i = ((y as u32 * width + x as u32) * 3) as usize;
            let luma = 0.2126 * f64::from(rgb[i])
                + 0.7152 * f64::from(rgb[i + 1])
                + 0.0722 * f64::from(rgb[i + 2]);
            sum += luma;
            sumsq += luma * luma;
            n += 1;
        }
    }
    assert!(n > 0, "subject crop lies inside the delivered surface");
    let mean = sum / n as f64;
    let variance = (sumsq / n as f64 - mean * mean).max(0.0);
    (mean, variance.sqrt())
}

fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let total: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    total as f64 / a.len() as f64
}

fn load_orbe() -> Rehearsal {
    serde_json::from_str(&std::fs::read_to_string(fixture("examples/orbe-ensayo.json")).unwrap())
        .expect("committed orbe rehearsal parses")
}

fn resolve_evade() -> (
    saiakera::motion::evade_fall::EvadeFallPlan,
    saiakera::motion::evade_fall::EvadeFallOutcome,
) {
    let plan = direct_evade_fall(EvadeFallIntent::brief(), "sai176").unwrap();
    let outcome = resolve_evade_fall(&plan, &BakeLimits::default()).unwrap();
    (plan, outcome)
}

/// AC1/AC6 first check, pre-encoding (unconditional): the
/// Orbe hold freezes the world while the camera moves, and
/// the evade action holds world 36 over local [36, 84),
/// settles at the rest pelvis, and keeps its selected look
/// identity (`wet-night`) and actor scope — measured from
/// fresh resolution, never from a stored verdict.
#[test]
fn sai176_orbe_hold_and_evade_settle_measure_before_encoding() {
    let orbe = load_orbe();
    let prepared = PreparedRehearsal::new(&orbe);
    let at_24 = prepared.sample(24).expect("orbe sample 24");
    let at_59 = prepared.sample(59).expect("orbe sample 59");
    assert_eq!(at_24.world_frame, 24);
    assert_eq!(at_59.world_frame, 24, "world frozen inside the hold");
    assert_eq!(
        at_24.pose_digest, at_59.pose_digest,
        "same world pose across the hold"
    );
    assert_eq!(
        at_24.transforms["jade"].world, at_59.transforms["jade"].world,
        "planet identity keeps its world position under the freeze"
    );
    assert_ne!(
        at_24.camera.eye, at_59.camera.eye,
        "the camera keeps moving while the world holds"
    );
    let at_83 = prepared.sample(83).expect("orbe sample 83");
    assert_eq!(at_83.world_frame, 47);
    assert_ne!(
        at_83.pose_digest, at_24.pose_digest,
        "motion resumes after the hold"
    );

    let descriptor = evade_fall_descriptor();
    assert_eq!(descriptor.look, "wet-night", "selected look identity");
    assert_eq!(descriptor.actor, "Lur");
    assert_eq!(descriptor.fps, 24);
    assert_eq!(descriptor.local_frames, 144);
    assert_eq!(descriptor.hold.from, 36);
    assert_eq!(descriptor.hold.until, 84);

    let (plan, outcome) = resolve_evade();
    // Mode honesty: the default build resolves the directed
    // fallback and never labels it a simulation (SAI-169).
    #[cfg(not(feature = "rapier-backend"))]
    assert!(!outcome.is_simulation(), "directed fallback stays labelled");
    let rehearsal = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let evaluation = evaluate_evade_fall(&plan, &outcome, &rehearsal).unwrap();
    #[cfg(not(feature = "rapier-backend"))]
    assert!(
        evaluation.all_pass(),
        "directed fallback meets every declared constraint"
    );
    for check in &evaluation.checks {
        assert_ne!(
            check.status,
            CheckStatus::Fail,
            "{}: {}",
            check.name,
            check.detail
        );
    }
    let settle = evaluation
        .beats
        .iter()
        .find(|b| b.name == "settle")
        .expect("settle beat");
    let rest = evaluation
        .beats
        .iter()
        .find(|b| b.name == "rest")
        .expect("rest beat");
    assert_eq!(settle.world, 84);
    assert_eq!(rest.world, 95);
    assert_eq!(
        settle.pelvis, rest.pelvis,
        "settled pelvis reaches the rest pose"
    );
    assert!(
        evaluation.last12_pelvis_drift_m < 0.05,
        "final drift within declared tolerance: {}",
        evaluation.last12_pelvis_drift_m
    );
    assert!(
        evaluation.final_max_speed_mps < 0.10,
        "final speed settled: {}",
        evaluation.final_max_speed_mps
    );

    let sampler = PreparedRehearsal::new(&rehearsal);
    let held: Vec<_> = [36_u32, 60, 84]
        .iter()
        .map(|&l| sampler.sample(l).expect("evade hold sample"))
        .collect();
    for s in &held {
        assert_eq!(
            s.world_frame, 36,
            "local {} reads frozen world 36",
            s.local_frame
        );
    }
    assert_eq!(held[0].pose_digest, held[1].pose_digest);
    assert_eq!(held[1].pose_digest, held[2].pose_digest);
    let last = sampler.sample(143).expect("evade last sample");
    assert_eq!(last.world_frame, 95);
    assert_ne!(
        last.pose_digest, held[0].pose_digest,
        "the fall lands after the hold"
    );
    eprintln!(
        "sai176 evade digest={} samples={} steps={} source={}",
        &outcome.track.input_digest()[..16],
        outcome.track.sample_count(),
        outcome.steps_taken(),
        evaluation.source.name()
    );
}

/// AC1/AC6 encoded half: both movies publish through the
/// binary, decode independently at 24 fps with the exact
/// frame counts, and the action's required review frames
/// [0, 24, 36, 60, 84, 96, 132, 143] are explicit decoded
/// stills whose interval attribution (manifest, pre-codec)
/// and end-rest pixel agreement are checked here. The
/// rehearsal scope wording is asserted on the artifact:
/// technical evidence only, never an implicit approval.
#[test]
fn sai176_orbe_and_evade_movies_encode_and_decode() {
    if !ffmpeg_present() || !ffprobe_present() {
        eprintln!(
            "sai176 NOT_RUN: ffmpeg/ffprobe absent on PATH; encode/decode stages skipped \
             (pre-encoding hold/settle checks in the sibling test still ran)"
        );
        return;
    }
    let dir = scratch_dir("movies");

    // --- Orbe: 84 frames at 24 fps, explicit libx264 codec.
    let orbe_dest = dir.join("orbe.mp4");
    let started = Instant::now();
    let out = run(&[
        "modules",
        &fixture("examples/orbe-ensayo.json"),
        "--rehearsal",
        orbe_dest.to_str().expect("dest is utf8"),
    ]);
    stage("orbe-encode", started, &out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = stdout_json(&out);
    let ensayo = &report["ensayo"];
    assert_eq!(ensayo["frames"], 84);
    assert_eq!(ensayo["fps"], 24);
    assert_eq!(ensayo["passed"], true, "avisos: {}", ensayo["avisos"]);
    assert_eq!(ensayo["sujeto"], "sol");
    assert!(
        ensayo["scope"]
            .as_str()
            .expect("scope")
            .contains("not director approval"),
        "rehearsal scope separates approval: {ensayo}"
    );
    assert_eq!(report["measurement"]["subject"], "sol");
    eprintln!(
        "sai176 device_route rehearsal=cpu-draw_with manifest={} frames={} fps={}",
        ensayo["manifest"], ensayo["frames"], ensayo["fps"]
    );

    let manifest_path = PathBuf::from(ensayo["manifest"].as_str().expect("manifest path"));
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).expect("orbe manifest reads"))
            .expect("orbe manifest is JSON");
    assert_eq!(manifest["schema"], "saiakera.ensayo-manifest.v1");
    assert_eq!(manifest["frames"], 84);
    assert_eq!(
        manifest["codec"]["name"], "libx264",
        "explicit encoder in the artifact"
    );
    let attribution = manifest["frame_attribution"]
        .as_array()
        .expect("attribution");
    assert_eq!(attribution.len(), 84);
    for (i, entry) in attribution.iter().enumerate().take(60).skip(24) {
        assert_eq!(
            entry["world_frame"], 24,
            "orbe attribution {i} inside the hold"
        );
    }
    assert_eq!(attribution[83]["world_frame"], 47);

    let (frames, rate) = probe_frames(&orbe_dest);
    assert_eq!(frames, 84, "decoded orbe frame count");
    assert_eq!(rate, "24/1");
    let orbe_0 = decode_frame_rgb(&orbe_dest, 0, 576, 324);
    let orbe_83 = decode_frame_rgb(&orbe_dest, 83, 576, 324);
    assert!(
        mean_abs_diff(&orbe_0, &orbe_83) > 5.0,
        "orbe first/last decoded frames differ (camera path exercised)"
    );

    // --- Evade-and-fall: the settled 144-frame action.
    let (plan, outcome) = resolve_evade();
    let film_root = plan
        .film_root(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .expect("evade film root");
    let root_path = dir.join("evade-film-root.json");
    std::fs::write(
        &root_path,
        serde_json::to_string_pretty(&film_root).unwrap(),
    )
    .expect("write evade film root");
    let evade_dest = dir.join("evade.mp4");
    let started = Instant::now();
    let out = run(&[
        "modules",
        root_path.to_str().expect("root is utf8"),
        "--rehearsal",
        evade_dest.to_str().expect("dest is utf8"),
    ]);
    stage("evade-encode", started, &out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = stdout_json(&out);
    let ensayo = &report["ensayo"];
    assert_eq!(ensayo["frames"], 144);
    assert_eq!(ensayo["fps"], 24);
    assert_eq!(ensayo["passed"], true, "avisos: {}", ensayo["avisos"]);
    assert_eq!(ensayo["sujeto"], "Lur");
    assert!(
        ensayo["scope"]
            .as_str()
            .expect("scope")
            .contains("not director approval"),
        "no implicit approval in the artifact scope: {ensayo}"
    );

    let manifest_path = PathBuf::from(ensayo["manifest"].as_str().expect("manifest path"));
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).expect("evade manifest reads"))
            .expect("evade manifest is JSON");
    assert_eq!(manifest["frames"], 144);
    assert_eq!(manifest["codec"]["name"], "libx264");
    let attribution = manifest["frame_attribution"]
        .as_array()
        .expect("attribution");
    assert_eq!(attribution.len(), 144);
    for local in [36_u32, 60, 84] {
        assert_eq!(
            attribution[local as usize]["world_frame"], 36,
            "evade local {local} reads frozen world 36"
        );
    }
    assert_eq!(attribution[96]["world_frame"], 48);
    assert_eq!(attribution[143]["world_frame"], 95);

    let (frames, rate) = probe_frames(&evade_dest);
    assert_eq!(frames, 144, "decoded evade frame count");
    assert_eq!(rate, "24/1");

    // Explicit review frames (AC6): every listed frame
    // decodes; orbit movement separates 36/60, the settled
    // rest agrees between 132/143, and the action's ends
    // are plainly different pictures.
    let review: Vec<u32> = vec![0, 24, 36, 60, 84, 96, 132, 143];
    let stills: std::collections::BTreeMap<u32, Vec<u8>> = review
        .iter()
        .map(|&f| (f, decode_frame_rgb(&evade_dest, f, 576, 324)))
        .collect();
    assert!(
        mean_abs_diff(&stills[&0], &stills[&143]) > 5.0,
        "evade first/rest decoded frames differ"
    );
    assert!(
        mean_abs_diff(&stills[&36], &stills[&60]) > 1.0,
        "bullet-time orbit moves between hold frames 36 and 60"
    );
    let rest_diff = mean_abs_diff(&stills[&132], &stills[&143]);
    assert!(
        rest_diff < 2.0,
        "settled rest: frames 132/143 agree up to codec noise (mad={rest_diff})"
    );
    eprintln!(
        "sai176 evade review mad_36_60={:.3} mad_132_143={rest_diff:.3} mad_0_143={:.3}",
        mean_abs_diff(&stills[&36], &stills[&60]),
        mean_abs_diff(&stills[&0], &stills[&143])
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// AC2: the hollow dial keeps its intended opening and the
/// stable part/anchor identities across an edit, the
/// repeated support set keeps its station identities under
/// resampling, and the subject is re-measured after
/// decoration — the front rail's verdict comes from the
/// decorated measurement (fewer visible pixels, named
/// occluders), never from the undecorated clearance.
#[test]
fn sai176_ac2_dial_repeated_set_and_remeasure_after_decoration() {
    fn dial_invocation() -> Invocation {
        let mut invocation = Invocation::default();
        invocation
            .parameters
            .insert("inner_radius".to_string(), ParamValue::Length(Meter(0.30)));
        invocation
            .parameters
            .insert("outer_radius".to_string(), ParamValue::Length(Meter(0.50)));
        invocation
            .parameters
            .insert("thickness".to_string(), ParamValue::Length(Meter(0.08)));
        invocation
            .parameters
            .insert("bevel".to_string(), ParamValue::Length(Meter(0.015)));
        invocation
            .parameters
            .insert("segments".to_string(), ParamValue::Count(48));
        invocation
    }
    let asset = dial_catalog()
        .unwrap()
        .resolve(
            DIAL_ID,
            &dial_invocation(),
            &saiakera::geometry::Budget::default(),
        )
        .unwrap();
    assert_eq!(asset.parts.len(), 1);
    assert_eq!(asset.parts[0].id, "rim");
    // Repeated elements: 48 rim segments x 8 closed bands.
    assert_eq!(asset.parts[0].mesh.triangles(), 8 * 2 * 48);
    let anchors: Vec<&str> = asset.anchors.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(anchors, ["outer_rim", "inner_rim", "centre"]);
    let min_radius = asset.parts[0]
        .mesh
        .vertices
        .iter()
        .map(|v| f64::from(v.position[0]).hypot(f64::from(v.position[2])))
        .fold(f64::INFINITY, f64::min);
    assert!(
        (min_radius - 0.30).abs() < 1e-6,
        "hollow opening: closest surface sits at the inner radius, got {min_radius}"
    );
    let report = inspect_asset(
        &asset,
        SurfaceExpectation::ClosedSolid,
        &saiakera::geometry::Budget::default(),
    )
    .unwrap();
    assert!(report.parts[0].admissible, "{:?}", report.parts[0]);
    assert_eq!(report.parts[0].connected_components, Some(1));
    assert_eq!(report.parts[0].open_edges, Some(0));

    // Identities survive an edit: same part, same anchors in
    // the same order, moved rim, different fingerprint.
    let mut edited = dial_invocation();
    edited
        .parameters
        .insert("outer_radius".to_string(), ParamValue::Length(Meter(0.80)));
    edited
        .parameters
        .insert("segments".to_string(), ParamValue::Count(24));
    let edited_asset = dial_catalog()
        .unwrap()
        .resolve(DIAL_ID, &edited, &saiakera::geometry::Budget::default())
        .unwrap();
    assert_ne!(edited_asset.fingerprint, asset.fingerprint);
    assert_eq!(edited_asset.parts[0].id, "rim");
    assert_eq!(
        edited_asset
            .anchors
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        anchors
    );
    assert_eq!(edited_asset.anchors[0].position[0], Meter(0.80));

    // Repeated set: supports by travelled arc keep index,
    // arc and position when the same bend is resampled.
    let sparse = vec![
        [Meter(0.0), Meter(1.0), Meter(0.0)],
        [Meter(2.0), Meter(1.0), Meter(0.0)],
        [Meter(2.0), Meter(1.0), Meter(2.0)],
    ];
    let uneven = vec![
        [Meter(0.0), Meter(1.0), Meter(0.0)],
        [Meter(0.7), Meter(1.0), Meter(0.0)],
        [Meter(1.9), Meter(1.0), Meter(0.0)],
        [Meter(2.0), Meter(1.0), Meter(0.0)],
        [Meter(2.0), Meter(1.0), Meter(0.3)],
        [Meter(2.0), Meter(1.0), Meter(1.7)],
        [Meter(2.0), Meter(1.0), Meter(2.0)],
    ];
    let a = support_layout(&sparse, Meter(1.5)).unwrap();
    let b = support_layout(&uneven, Meter(1.5)).unwrap();
    assert_eq!(a.supports.len(), 3);
    assert_eq!(a.supports.len(), b.supports.len());
    for (x, y) in a.supports.iter().zip(&b.supports) {
        assert_eq!(x.index, y.index, "repeated station identity is stable");
        assert_eq!(x.arc, y.arc);
        assert_eq!(x.position, y.position);
    }

    // Re-measure after decoration: the front rail is
    // measured in front of the subject at the same sample;
    // its visible count and occluders — not the baseline
    // clearance — decide the finish verdict.
    let revision = "sai176-fixture-r1";
    let baseline = measure_fixture_frame(
        DecorationPlacement::Absent,
        0,
        revision,
        "concrete",
        "baseline",
        "geometry",
    )
    .unwrap();
    let front = measure_fixture_frame(
        DecorationPlacement::Front,
        0,
        revision,
        "concrete",
        "finish",
        "geometry",
    )
    .unwrap();
    assert_eq!(
        front.observation.isolated_px,
        baseline.observation.isolated_px
    );
    assert!(
        front.observation.visible_px < baseline.observation.visible_px,
        "decorated measurement sees less of the subject: {} < {}",
        front.observation.visible_px,
        baseline.observation.visible_px
    );
    assert!(
        !front.observation.occluders.is_empty(),
        "front rail names its occluders: {:?}",
        front.observation.occluders
    );
    let policy = FinishPolicy {
        required_samples: Some(1),
        ..FinishPolicy::default()
    };
    let comparison = compare_finish_series(
        std::slice::from_ref(&baseline),
        std::slice::from_ref(&front),
        &[fixture_declaration()],
        &fixture_windows(),
        &policy,
    )
    .unwrap();
    assert_eq!(comparison.baseline_verdict.name(), "pass");
    assert_eq!(comparison.finish_verdict.name(), "fail");
    assert_eq!(comparison.first_divergent_index, Some(0));
    let rear = measure_fixture_frame(
        DecorationPlacement::Rear,
        0,
        revision,
        "concrete",
        "finish",
        "geometry",
    )
    .unwrap();
    assert_eq!(rear.observation.visible_px, baseline.observation.visible_px);
    let rear_comparison = compare_finish_series(
        std::slice::from_ref(&baseline),
        std::slice::from_ref(&rear),
        &[fixture_declaration()],
        &fixture_windows(),
        &policy,
    )
    .unwrap();
    assert_eq!(rear_comparison.finish_verdict.name(), "pass");
}

/// AC3: changing the camera variant or the palette reuses
/// the one resolved track (identical pose digest and world
/// transforms; no physics repeat), the original take stays
/// recoverable through the takes surface, a pending local
/// render job cancels with no artifact and retries as the
/// next generation, and an unknown encoder or finish
/// placement fails precisely with the requested profile
/// untouched.
#[test]
fn sai176_ac3_camera_palette_recover_cancel_and_unsupported() {
    // Camera variant over one resolved track.
    let (plan, outcome) = resolve_evade();
    let orbit = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let fixed = plan
        .rehearsal(&outcome.track, FilmCameraVariant::FixedFront)
        .unwrap();
    let orbit_sampler = PreparedRehearsal::new(&orbit);
    let fixed_sampler = PreparedRehearsal::new(&fixed);
    let a = orbit_sampler.sample(60).expect("orbit sample 60");
    let b = fixed_sampler.sample(60).expect("fixed sample 60");
    assert_eq!(
        a.pose_digest, b.pose_digest,
        "camera change preserves the pose"
    );
    assert_eq!(a.world_frame, b.world_frame);
    assert_eq!(
        a.transforms["lur-pelvis"].world, b.transforms["lur-pelvis"].world,
        "world transforms are the track's, independent of the camera"
    );
    assert_ne!(a.camera.eye, b.camera.eye, "the camera itself changed");
    // Recovering the original variant reproduces its digest.
    let recovered = orbit_sampler.sample(60).expect("recovered orbit sample");
    assert_eq!(recovered.pose_digest, a.pose_digest);
    assert_eq!(recovered.camera.eye, a.camera.eye);

    // Palette through the binary: same world, other view.
    let scene = fixture("tests/fixtures/sai107/walk-scene.json");
    let plain = run(&["modules", &scene, "--frame=18"]);
    assert_eq!(plain.status.code(), Some(0));
    let plain = stdout_json(&plain);
    let night = run(&["modules", &scene, "--frame=18", "--view=blue-night"]);
    assert_eq!(night.status.code(), Some(0));
    let night = stdout_json(&night);
    assert_eq!(
        world_of(&plain, "i-pelvis"),
        world_of(&night, "i-pelvis"),
        "palette change does not move the world"
    );
    assert_ne!(
        plain["appearance"]["vista"], night["appearance"]["vista"],
        "the palette itself changed: {} -> {}",
        plain["appearance"]["vista"], night["appearance"]["vista"]
    );

    // Recover the original take ruling (empty store: the
    // original is the ruling selection, reported as such).
    let dir = scratch_dir("ac3");
    let store = dir.join("store");
    let takes = run(&[
        "takes",
        &fixture("examples/two-views.json"),
        &format!("--store={}", store.display()),
    ]);
    assert_eq!(
        takes.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&takes.stderr)
    );
    assert_eq!(stdout_json(&takes)["selected_take_id"], Value::Null);
    let select = run(&[
        "select",
        &fixture("examples/two-views.json"),
        "--original",
        &format!("--store={}", store.display()),
    ]);
    assert_eq!(
        select.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&select.stderr)
    );
    let selection = stdout_json(&select);
    assert_eq!(selection["schema"], "saiakera.selection-report.v1");
    assert_eq!(
        selection["selected_take_id"],
        Value::Null,
        "original take recovered"
    );

    // Cancel a pending local render job safely: cancelled
    // record, no artifact bytes, retry is generation 2 of
    // the same base intention (never a silent new profile).
    let amount = |v: u64| Amount {
        amount_value: v,
        unit: "frames".to_string(),
    };
    let jobs = JobStore::open(dir.join("jobs"), "sai176-ac3", amount(10_000)).unwrap();
    let owner = JobGrant::owner("director");
    let profile = EncodeProfile::h264_broadcast_24();
    let intention = encode_intention(
        "sai176-ac3",
        "director",
        "sai176-cancel-key",
        "revision-sai176-v1",
        &profile,
        JobInput::Cinematic(CinematicInput {
            frame: 0,
            count: 24,
            fps: 24,
            end_cm: 500,
        }),
        amount(24),
        "2027-06-30",
    );
    let submitted = jobs.submit(&intention, &owner, "2026-12-22").unwrap();
    assert!(submitted.created);
    let cancelled = jobs
        .cancel(
            &submitted.view.job_id,
            &owner,
            "2026-12-22",
            "sai176-ac3-cancel-check",
        )
        .unwrap();
    assert!(cancelled.applied);
    let view = jobs.status(&submitted.view.job_id, &owner).unwrap();
    assert_eq!(view.state, JobState::Cancelled);
    assert!(view.artifact.is_none(), "cancelled job holds no artifact");
    assert!(
        !dir.join("jobs")
            .join("artifacts")
            .join(format!("{}.bin", submitted.view.job_id))
            .exists(),
        "no bytes published after cancellation"
    );
    let retry = jobs.submit(&intention, &owner, "2026-12-22").unwrap();
    assert!(retry.created);
    assert_eq!(retry.view.base_id, submitted.view.base_id);
    assert!(
        retry.view.job_id.ends_with("-g2"),
        "retry is the next generation: {}",
        retry.view.job_id
    );

    // No encoder on PATH: the rehearsal refuses and
    // publishes neither movie nor manifest.
    let empty_bin = dir.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let noenc_dest = dir.join("noenc.mp4");
    let out = run_with_path(
        &[
            "modules",
            &fixture("examples/one-actor/walk-two-shot-rehearsal.json"),
            "--rehearsal",
            noenc_dest.to_str().expect("dest is utf8"),
        ],
        &empty_bin,
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_code(&out), "encoder_unavailable");
    assert!(!noenc_dest.exists(), "no partial movie without an encoder");
    assert!(
        !dir.join("noenc.manifest.json").exists(),
        "no partial manifest"
    );

    // Unsupported encoder: precise refusal, requested
    // profile byte-identical afterwards (no silent change).
    let mut bogus = EncodeProfile::h264_broadcast_24();
    bogus.encoder = "libopenh264-sai176-does-not-exist".to_string();
    let digest_before = bogus.digest();
    let encoder_before = bogus.encoder.clone();
    assert!(discover_encoder(&bogus.encoder).is_none());
    let err = FfmpegEncoder::start(&bogus).unwrap_err();
    assert_eq!(err.code, ENCODER_UNAVAILABLE);
    assert_eq!(
        bogus.digest(),
        digest_before,
        "profile unchanged after refusal"
    );
    assert_eq!(bogus.encoder, encoder_before);

    // Unsupported finish placement: precise code and the
    // permitted choices, through the published evaluation.
    let request = saiakera::finish_publication::FinishVisibilityRequest {
        finish_placements: Some(vec!["diagonal".to_string()]),
        ..Default::default()
    };
    let err = saiakera::finish_publication::evaluate(&request).unwrap_err();
    assert_eq!(err.code, saiakera::finish_publication::INVALID_ARGUMENTS);
    assert!(err.message.contains("permitted choices"), "{}", err.message);

    let _ = std::fs::remove_dir_all(&dir);
}

/// AC4 (slice): a deliberate schema failure refuses with
/// its stable code and publishes nothing, and the binary's
/// capability claims stay exact for this build (revision
/// agreement, MCP availability iff the feature compiled).
/// The packaged-artifact/hash/Puerto guarantees themselves
/// are the clean-consumer script's evidence (see the task
/// report); this test pins the in-process slice only.
#[test]
fn sai176_ac4_deliberate_failure_and_capability_honesty() {
    let dir = scratch_dir("ac4");
    let mut doc: Value =
        serde_json::from_slice(&std::fs::read(fixture("examples/puerto.json")).unwrap()).unwrap();
    doc["schema"] = Value::String("saiakera.bogus.v99".to_string());
    let bogus = dir.join("bogus-schema.json");
    std::fs::write(&bogus, serde_json::to_string(&doc).unwrap()).unwrap();
    let out = run(&["inspect", bogus.to_str().expect("bogus is utf8")]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(stderr_code(&out), "invalid_input");

    let version = stdout_json(&run(&["version", "--json"]));
    let started = Instant::now();
    let caps_out = run(&["capabilities", "--json"]);
    stage("capabilities", started, &caps_out);
    assert_eq!(caps_out.status.code(), Some(0));
    let caps = stdout_json(&caps_out);
    assert_eq!(caps["build_revision"], version["build_revision"]);
    assert_eq!(caps["mcp"]["available"], cfg!(feature = "mcp"));
    let fingerprint = caps["discovery"]["schema_fingerprint"]
        .as_str()
        .expect("schema fingerprint present");
    assert!(!fingerprint.is_empty());
    eprintln!(
        "sai176 ac4 revision={} schema_fingerprint={} mcp={}",
        version["build_revision"], fingerprint, caps["mcp"]["available"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// AC5 (Rust slice): two independent expansions of the
/// evade brief and of the orrery descriptor normalize to
/// the same JSON, the same action/track digest and the
/// same counters; a deliberate miss (unknown look) refuses
/// at planning with the permitted choices. The equivalent
/// cold-process SDK runs (fresh consumer installs, separate
/// node processes) are recorded evidence beside this suite;
/// this test proves the Rust normalization both runs read.
#[test]
fn sai176_ac5_two_expansions_normalize_identical() {
    let (plan_a, outcome_a) = resolve_evade();
    let (plan_b, outcome_b) = resolve_evade();
    assert_eq!(
        outcome_a.track.input_digest(),
        outcome_b.track.input_digest(),
        "action digest identical across expansions"
    );
    assert_eq!(
        outcome_a.track.sample_count(),
        outcome_b.track.sample_count()
    );
    assert_eq!(outcome_a.steps_taken(), outcome_b.steps_taken());
    let doc_a = plan_a
        .film_root(&outcome_a.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let doc_b = plan_b
        .film_root(&outcome_b.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    assert_eq!(
        doc_a, doc_b,
        "normalized film root identical across expansions"
    );

    // Descriptor normalization is byte-stable against the
    // committed fixture mirror (SAI-169).
    let descriptor = evade_fall_descriptor();
    let fixture_doc: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("tests/fixtures/sai169/descriptor.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&serde_json::to_string(&descriptor).unwrap()).unwrap(),
        fixture_doc
    );

    // Orrery: two descriptor reads normalize identical and
    // keep the published 84-frame / 24 fps / freeze shape
    // the offline starter's findBestTakes(2) consumes.
    let first = serde_json::to_value(saiakera::procedural::orrery_descriptor()).unwrap();
    let second = serde_json::to_value(saiakera::procedural::orrery_descriptor()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first["recipe"], "orrery");
    assert_eq!(first["frames"], 84);
    assert_eq!(first["fps"], 24);
    assert_eq!(first["freeze"]["from"], 24);
    assert_eq!(first["freeze"]["until"], 60);

    // Deliberate miss: an unknown look term refuses at
    // planning, naming the permitted choices.
    let mut miss = EvadeFallIntent::brief();
    miss.look = "bogus-look".to_string();
    let err = direct_evade_fall(miss, "sai176-miss").unwrap_err();
    assert!(
        err.message.contains("wet-night"),
        "miss names the permitted look: {}",
        err.message
    );
    eprintln!(
        "sai176 ac5 digest={} samples={} steps={}",
        &outcome_a.track.input_digest()[..16],
        outcome_a.track.sample_count(),
        outcome_a.steps_taken()
    );
}

/// AC7 (slice): the selected render/encode profile resolves
/// explicitly — dimensions, rate, digest, backend name and
/// the discovered external encoder are printed facts of
/// this run; a software rasterizer is refused by name
/// instead of being substituted behind a GPU claim. The
/// live Bevy device receipt (job API submit/cancel/retry,
/// decoded order) is spike-output evidence recorded beside
/// this suite, because the adapter is a separate package
/// that the clean archive declares but does not bundle.
#[test]
fn sai176_ac7_profile_backend_and_encoder_are_explicit() {
    let profile = EncodeProfile::h264_broadcast_24();
    profile.validate().expect("broadcast profile validates");
    assert_eq!(profile.width, 576);
    assert_eq!(profile.height, 324);
    assert_eq!(profile.fps, 24);
    assert_eq!(profile.frames, 24);
    let digest = profile.digest();
    assert_eq!(digest.len(), 64);
    assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));
    let backend = profile.backend_name();
    assert!(backend.starts_with("bevy-encode-v1-"), "backend={backend}");
    assert!(backend.ends_with(&digest[..16]), "backend={backend}");

    match discover_encoder(&profile.encoder) {
        Some(info) => {
            assert_eq!(info.name, "libx264");
            assert!(!info.ffmpeg_version.is_empty());
            eprintln!(
                "sai176 selected_profile={}x{}@{} frames={} range={} encoder={} ffmpeg={:?}",
                profile.width,
                profile.height,
                profile.fps,
                profile.frames,
                profile.range.name(),
                info.name,
                info.ffmpeg_version.clone()
            );
        }
        None => {
            // Explicit absence: starting must refuse with
            // encoder_unavailable; nothing is substituted.
            eprintln!(
                "sai176 NOT_RUN: encoder {} not discovered on this host",
                profile.encoder
            );
            let err = FfmpegEncoder::start(&profile).unwrap_err();
            assert_eq!(err.code, ENCODER_UNAVAILABLE);
        }
    }

    let software = DeviceInfo {
        name: "llvmpipe (LLVM 15.0)".to_string(),
        device_type: "Cpu".to_string(),
        driver: "llvmpipe".to_string(),
    };
    let err = assess_hardware_device(&software).unwrap_err();
    assert_eq!(err.code, SOFTWARE_FALLBACK_REJECTED);
    eprintln!(
        "sai176 selected_backend={backend} profile_digest={digest} software_device_refused={}",
        err.code
    );
}

/// SAI-218: prove the selected `wet-night` finish reaches
/// the delivered Lur frames, not only the descriptor.
/// The cue is defined here, before any candidate is
/// produced, from the portable grade itself
/// (`crate::render::grade`, WetNight): channel multipliers
/// (0.16, 0.22, 0.42), amber reinforcement and fog 0.55
/// toward dark blue-grey (10, 14, 23) must, on the decoded
/// pixels of the declared interval `[36, 84)` at the
/// delivered 576x324 surface, darken every frame (mean
/// luma ratio at most 0.60), change pixels (mean abs diff
/// at least 12 per channel byte) and shift the blue share
/// (gain at least 0.02) against the neutral baseline at
/// the same clock, framing and codec profile. Reference
/// regions: full-frame aggregates, plus a 49x49 crop at
/// the projected Lur anchor (protected subject: the grade
/// must reach it without flattening it to fog). Geometry,
/// camera, timing, codec profile and exposure controls
/// are held constant; only the appearance pass differs
/// (neutral no-effects vs `--look wet-night`). A
/// relabelled neutral and an unrelated channel-swap must
/// both fail the cue. Observations bind to both file
/// digests, the resolved track revision, the effective
/// pass and this method; the first divergent frame is
/// recorded. The GPU look pass stays NOT_RUN for this
/// interval: the Bevy companion exposes no mode that
/// consumes this rehearsal document (see
/// docs/DISTRIBUTION.md, SAI-218); the portable pass is
/// the genuine positive control. SAI-219 seals the
/// effective finish in both delivered manifests
/// (requested look vs effective pass, artifact digest,
/// evidence scope) and this test verifies the wet
/// receipt against this same decoded interval; the GPU
/// look pass remains NOT_RUN.
#[test]
fn sai218_delivered_wet_night_reaches_decoded_frames() {
    if !ffmpeg_present() || !ffprobe_present() {
        eprintln!("sai218 NOT_RUN: ffmpeg/ffprobe absent on PATH; delivered-grade stages skipped");
        return;
    }
    const W: u32 = 576;
    const H: u32 = 324;
    const FROM: u32 = 36;
    const UNTIL: u32 = 84;
    let dir = scratch_dir("sai218");

    // Descriptor promise vs delivery report: the selected
    // look is wet-night; only the --look encode may claim
    // it reached the pixels (measured below).
    assert_eq!(evade_fall_descriptor().look, "wet-night");
    let (plan, outcome) = resolve_evade();
    let film_root = plan
        .film_root(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .expect("evade film root");
    let root_path = dir.join("evade-film-root.json");
    std::fs::write(
        &root_path,
        serde_json::to_string_pretty(&film_root).unwrap(),
    )
    .expect("write evade film root");
    let root_s = root_path.to_str().expect("root is utf8");

    let neutral_dest = dir.join("neutral.mp4");
    let started = Instant::now();
    let out = run(&[
        "modules",
        root_s,
        "--rehearsal",
        neutral_dest.to_str().unwrap(),
    ]);
    stage("sai218-neutral-encode", started, &out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let neutral_report = stdout_json(&out);
    assert_eq!(neutral_report["appearance"]["vista"], "neutra");
    assert_eq!(neutral_report["ensayo"]["passed"], true);
    assert_eq!(neutral_report["ensayo"]["frames"], 144);

    let wet_dest = dir.join("wet.mp4");
    let started = Instant::now();
    let out = run(&[
        "modules",
        root_s,
        "--rehearsal",
        wet_dest.to_str().unwrap(),
        "--look",
        "wet-night",
    ]);
    stage("sai218-wet-encode", started, &out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let wet_report = stdout_json(&out);
    assert_eq!(wet_report["appearance"]["vista"], "wet-night");
    assert!((wet_report["appearance"]["niebla"].as_f64().unwrap() - 0.55).abs() < 1e-6);
    assert_eq!(wet_report["appearance"]["agua_simple"], true);
    assert_eq!(wet_report["ensayo"]["passed"], true);
    assert_eq!(wet_report["ensayo"]["frames"], 144);

    let (neutral_frames_count, rate) = probe_frames(&neutral_dest);
    assert_eq!(neutral_frames_count, 144, "decoded neutral frames");
    assert_eq!(rate, "24/1");
    let (wet_frames_count, rate) = probe_frames(&wet_dest);
    assert_eq!(wet_frames_count, 144, "decoded wet frames");
    assert_eq!(rate, "24/1");

    // Same clock, framing and geometry on both artifacts:
    // grade is appearance only, so attribution, shots and
    // key samples must be identical between manifests.
    let read_manifest = |dest: &Path| -> Value {
        let path = dest.with_extension("manifest.json");
        serde_json::from_slice(&std::fs::read(&path).expect("manifest reads"))
            .expect("manifest is JSON")
    };
    let neutral_manifest = read_manifest(&neutral_dest);
    let wet_manifest = read_manifest(&wet_dest);
    assert_eq!(
        neutral_manifest["frame_attribution"], wet_manifest["frame_attribution"],
        "same clock attribution on both deliveries"
    );
    assert_eq!(
        neutral_manifest["shots"], wet_manifest["shots"],
        "same shots and cameras on both deliveries"
    );
    assert_eq!(
        neutral_manifest["muestras_clave"], wet_manifest["muestras_clave"],
        "same pre-codec subject positions on both deliveries"
    );

    // Decode the delivered interval on both sides and
    // measure the cue over decoded pixels only.
    let neutral_rgb = decode_interval_rgb(&neutral_dest, FROM, UNTIL, W, H);
    let wet_rgb = decode_interval_rgb(&wet_dest, FROM, UNTIL, W, H);
    assert_eq!(neutral_rgb.len(), 48);
    assert_eq!(wet_rgb.len(), 48);
    let binding = DeliveredGradeBinding {
        revision: outcome.track.input_digest().to_string(),
        effective_pass: "appearance/wet-night (portable)".to_string(),
        baseline_file_digest: file_digest(&neutral_dest),
        finish_file_digest: file_digest(&wet_dest),
    };
    assert_ne!(
        binding.baseline_file_digest, binding.finish_file_digest,
        "the finished delivery is not the neutral file relabelled"
    );
    let baseline: Vec<_> = neutral_rgb
        .iter()
        .zip(FROM..UNTIL)
        .map(|(rgb, frame)| DecodedDeliveredFrame { frame, rgb })
        .collect();
    let finish: Vec<_> = wet_rgb
        .iter()
        .zip(FROM..UNTIL)
        .map(|(rgb, frame)| DecodedDeliveredFrame { frame, rgb })
        .collect();
    let policy = DeliveredGradePolicy::default();
    let comparison = compare_delivered_grades(&baseline, &finish, W, H, &policy, &binding).unwrap();
    assert_eq!(comparison.frame_count, 48);
    assert_eq!(comparison.first_frame, FROM);
    assert!(
        comparison.cue_met,
        "wet-night cue holds on every interval frame: luma_ratio={} mad_min={} blue_gain_min={}",
        comparison.mean_luma_ratio, comparison.min_mean_abs_diff, comparison.min_blue_share_gain
    );
    assert_eq!(
        comparison.first_divergent_frame,
        Some(FROM),
        "treatment already present at the interval head"
    );
    assert_eq!(
        comparison.binding.finish_file_digest,
        file_digest(&wet_dest)
    );

    // Negative controls: a relabelled neutral (zero change
    // against itself) and an unrelated channel swap must
    // both fail the cue even though a file exists for each.
    let relabelled =
        compare_delivered_grades(&baseline, &baseline, W, H, &policy, &binding).unwrap();
    assert!(!relabelled.cue_met, "relabelled neutral must fail the cue");
    assert_eq!(relabelled.first_divergent_frame, None);
    assert_eq!(relabelled.mean_abs_diff, 0.0);
    let swapped: Vec<Vec<u8>> = neutral_rgb
        .iter()
        .map(|frame| {
            let mut out = frame.clone();
            for px in out.as_chunks_mut::<3>().0 {
                px.swap(0, 2);
            }
            out
        })
        .collect();
    let swapped_finish: Vec<_> = swapped
        .iter()
        .zip(FROM..UNTIL)
        .map(|(rgb, frame)| DecodedDeliveredFrame { frame, rgb })
        .collect();
    let swapped_cmp =
        compare_delivered_grades(&baseline, &swapped_finish, W, H, &policy, &binding).unwrap();
    assert!(
        !swapped_cmp.cue_met,
        "unrelated channel swap must fail the darkening cue (ratio={})",
        swapped_cmp.mean_luma_ratio
    );
    // Protected subject on decoded pixels: the grade must
    // reach the Lur anchor region without flattening it
    // to fog (a visible treatment obscuring the subject
    // would fail here).
    let rehearsal = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let sampler = PreparedRehearsal::new(&rehearsal);
    let mut crop_report = String::new();
    for f in [36_u32, 60, 83] {
        let sampled = sampler.sample(f).expect("hold sample");
        let projected = subject_screen_position(&sampled.resolved, &sampled.resolved_camera, "Lur")
            .unwrap_or_else(|| panic!("Lur anchor projects at frame {f}"));
        let idx = (f - FROM) as usize;
        let (wet_mean, wet_sd) = crop_luma_stats(
            &wet_rgb[idx],
            W,
            H,
            projected[0].round() as i32,
            projected[1].round() as i32,
            24,
        );
        assert!(
            wet_sd >= 3.0,
            "protected subject crop at {f} keeps structure above fog flatness (sd={wet_sd:.2})"
        );
        assert!(
            wet_mean > 8.0,
            "protected subject crop at {f} stays above the fog floor (mean={wet_mean:.2})"
        );
        crop_report.push_str(&format!(" f{f}:mean={wet_mean:.1}/sd={wet_sd:.1}"));
    }

    // Continuity at target speed over the decoded wet
    // interval: the orbiting hold keeps changing (no
    // frozen or black stretch) without any glitch-sized
    // jump between consecutive delivered frames.
    let consec: Vec<f64> = wet_rgb
        .windows(2)
        .map(|pair| mean_abs_diff(&pair[0], &pair[1]))
        .collect();
    let consec_min = consec.iter().cloned().fold(f64::INFINITY, f64::min);
    let consec_max = consec.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let consec_mean = consec.iter().sum::<f64>() / consec.len() as f64;
    // A frozen stretch would read exactly 0 between
    // consecutive frames; the orbiting hold stays above
    // that by a wide margin despite the dark grade
    // compressing absolute differences. The upper bound
    // only rejects a glitch- or cut-sized jump.
    assert!(
        consec_min > 0.02 && consec_mean > 0.2 && consec_max < 30.0,
        "wet interval continuity at 24 fps: consec mad min={consec_min:.3} mean={consec_mean:.3} max={consec_max:.3}"
    );
    assert!(
        comparison
            .frames
            .iter()
            .all(|f| f.finish.mean_luma > 2.0 && f.finish.dark_share < 0.99),
        "no black delivered frame inside the wet interval"
    );

    // The treatment is present across the movie, not only
    // inside the measured interval (spot frames 0 and 143
    // meet the same cue against their neutral counterparts).
    for spot in [0_u32, 143] {
        let n1 = decode_frame_rgb(&neutral_dest, spot, W, H);
        let w1 = decode_frame_rgb(&wet_dest, spot, W, H);
        let one_base = vec![DecodedDeliveredFrame {
            frame: spot,
            rgb: &n1,
        }];
        let one_finish = vec![DecodedDeliveredFrame {
            frame: spot,
            rgb: &w1,
        }];
        let spot_cmp =
            compare_delivered_grades(&one_base, &one_finish, W, H, &policy, &binding).unwrap();
        assert!(
            spot_cmp.cue_met,
            "spot frame {spot} carries the wet-night cue (ratio={} mad={} gain={})",
            spot_cmp.mean_luma_ratio, spot_cmp.mean_abs_diff, spot_cmp.mean_blue_share_gain
        );
    }

    // SAI-219: both delivered manifests seal a finish
    // receipt distinguishing requested look, effective
    // pass, artifact digest and evidence scope. The wet
    // receipt is credited against this same decoded
    // interval [36, 84) — reused, not re-decoded.
    let wet_manifest_bytes =
        std::fs::read(wet_dest.with_extension("manifest.json")).expect("wet manifest bytes read");
    let wet_receipt = finish_receipt_from_manifest_json(&wet_manifest_bytes)
        .expect("wet manifest receipt parses")
        .expect("wet manifest seals a finish receipt");
    assert_eq!(wet_receipt.schema, "saiakera.finish-receipt.v1");
    assert_eq!(wet_receipt.requested_look, "wet-night");
    assert_eq!(
        wet_receipt.effective_pass,
        "appearance/wet-night (portable)"
    );
    assert_eq!(wet_receipt.artifact_digest, file_digest(&wet_dest));
    assert!(
        wet_receipt
            .evidence_scope
            .contains("encode-time applied pass"),
        "{}",
        wet_receipt.evidence_scope
    );
    assert_eq!(wet_receipt.gpu_look_pass, "NOT_RUN");
    wet_receipt
        .verify_artifact(&file_digest(&wet_dest))
        .unwrap();
    wet_receipt.verify_delivered(&comparison).unwrap();
    let credited = FinishReceipt::from_delivered_comparison("wet-night", &comparison).unwrap();
    credited.verify_delivered(&comparison).unwrap();
    assert_eq!(credited.artifact_digest, wet_receipt.artifact_digest);
    assert!(
        credited.evidence_scope.contains("[36, 84)"),
        "{}",
        credited.evidence_scope
    );

    let neutral_manifest_bytes = std::fs::read(neutral_dest.with_extension("manifest.json"))
        .expect("neutral manifest bytes read");
    let neutral_receipt = finish_receipt_from_manifest_json(&neutral_manifest_bytes)
        .expect("neutral manifest receipt parses")
        .expect("neutral manifest seals a finish receipt");
    assert_eq!(neutral_receipt.requested_look, "neutra");
    assert_eq!(
        neutral_receipt.effective_pass,
        "appearance/neutral (portable)"
    );
    assert_eq!(neutral_receipt.artifact_digest, file_digest(&neutral_dest));

    // Negative controls (SAI-219 AC2): a neutral receipt
    // cannot claim the wet pass, a stale digest is
    // rejected, a pass-tampered receipt is unrelated, and
    // the relabelled neutral credits no receipt at all. A
    // legacy manifest without the field reads as none.
    assert_eq!(
        neutral_receipt
            .verify_delivered(&comparison)
            .unwrap_err()
            .code,
        STALE_FINISH_RECEIPT
    );
    let mut tampered = wet_receipt.clone();
    tampered.effective_pass = "appearance/neutral (portable)".to_string();
    assert_eq!(
        tampered.verify_delivered(&comparison).unwrap_err().code,
        UNRELATED_FINISH_RECEIPT
    );
    assert_eq!(
        wet_receipt
            .verify_artifact(&file_digest(&neutral_dest))
            .unwrap_err()
            .code,
        STALE_FINISH_RECEIPT
    );
    assert_eq!(
        FinishReceipt::from_delivered_comparison("wet-night", &relabelled)
            .unwrap_err()
            .code,
        UNVERIFIED_FINISH_CLAIM
    );
    let mut legacy_manifest = wet_manifest.clone();
    legacy_manifest
        .as_object_mut()
        .expect("manifest is an object")
        .remove("finish_receipt");
    assert_eq!(
        finish_receipt_from_manifest_json(serde_json::to_vec(&legacy_manifest).unwrap().as_slice())
            .unwrap(),
        None,
        "legacy manifest reads without inventing evidence"
    );

    // Compact delivery evidence: measured cue separated
    // from the retained choice, its tradeoff and the
    // smallest repair. The GPU look pass stays NOT_RUN
    // for this interval (see the fn doc); no judge here
    // claims perceived quality from these numbers.
    eprintln!(
        "sai218 delivered interval=[{FROM},{UNTIL}) frames={} size={W}x{H} fps=24 codec=libx264",
        comparison.frame_count
    );
    eprintln!(
        "sai218 binding revision_track={} effective_pass={} baseline_blake3={} finish_blake3={}",
        &binding.revision[..16],
        binding.effective_pass,
        &binding.baseline_file_digest[..16],
        &binding.finish_file_digest[..16]
    );
    eprintln!(
        "sai218 cue mean_luma neutral={:.2} wet={:.2} ratio={:.4} (max {:.2}) mad_mean={:.2} mad_min={:.2} (min {:.1}) blue_gain_mean={:.4} blue_gain_min={:.4} (min {:.2}) first_divergent_frame={:?} cue_met={}",
        comparison.mean_luma_baseline,
        comparison.mean_luma_finish,
        comparison.mean_luma_ratio,
        policy.max_luma_ratio,
        comparison.mean_abs_diff,
        comparison.min_mean_abs_diff,
        policy.min_mean_abs_diff,
        comparison.mean_blue_share_gain,
        comparison.min_blue_share_gain,
        policy.min_blue_share_gain,
        comparison.first_divergent_frame,
        comparison.cue_met
    );
    eprintln!(
        "sai218 negatives relabelled_neutral cue_met=false mad=0.00 first_divergent=None channel_swap cue_met=false ratio={:.4}",
        swapped_cmp.mean_luma_ratio
    );
    eprintln!(
        "sai218 continuity wet consec_mad min={consec_min:.3} mean={consec_mean:.3} max={consec_max:.3} protected_subject_crop wet{crop_report}"
    );
    eprintln!(
        "sai218 choice=retained(wet-night portable grade reaches delivered pixels) tradeoff=night grade darkens subject region, kept legible per crop check smallest_repair=done-by-sai219(rehearsal manifest seals finish_receipt: requested vs effective, artifact digest, evidence scope; verified against this decoded interval) gpu_look_pass=NOT_RUN(no companion mode consumes this rehearsal at this revision)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// One timed CLI call of the SAI-224 journey, counted apart.
struct Sai224Call {
    name: &'static str,
    bytes_in: usize,
    bytes_out: usize,
    bytes_err: usize,
    elapsed_ms: u128,
    ok: bool,
}

fn sai224_cli(
    calls: &mut Vec<Sai224Call>,
    name: &'static str,
    args: &[&str],
    bytes_in: usize,
) -> Output {
    let started = Instant::now();
    let out = run(args);
    calls.push(Sai224Call {
        name,
        bytes_in,
        bytes_out: out.stdout.len(),
        bytes_err: out.stderr.len(),
        elapsed_ms: started.elapsed().as_millis(),
        ok: out.status.success(),
    });
    out
}

/// SAI-224: the smallest verified agent journey over the Orbe
/// fixture through the installed binary — discover, correct,
/// deliver, verify, with counters.
///
/// Discovery is bounded and public: `--topic storyboard` names
/// the `orrery-animatic` recipe (operation `animatic`) and
/// `--describe` publishes its card (the recipe door itself is
/// not callable under the CLI grant; the card names the local
/// CLI surface as the delivery route, which is the route this
/// journey then takes). One `storyboard` invocation applies
/// the caption correction to panel 2 and delivers the sheet
/// HTML; the matched existing route is the typed SDK session
/// (build + `edit_caption`) over the same document, and the
/// delivered summary must bind to it revision-for-revision and
/// still-reference-for-still-reference while pose/camera
/// geometry stays unchanged. The approved source fixture and
/// the request file keep their digests. Negative controls: an
/// unknown operation refuses discovery and an unknown panel
/// refuses the edit without creating the destination. Tokens
/// stay `unknown` — no telemetry exists on this path (SAI-209
/// precedent) — and the evidence scope below limits the claim
/// to the delivered sheet's caption text and still identity.
#[test]
fn sai224_discover_correct_deliver_orbe_sheet() {
    const CORRECTED: &str = "Corrected: occlusion-peak label clear of the protected route";
    const PANEL: usize = 2;

    let mut calls: Vec<Sai224Call> = Vec::new();
    let fixture_path = fixture("examples/orbe-ensayo.json");
    let fixture_digest_before = file_digest(Path::new(&fixture_path));

    // Discover: one bounded topic query, then the recipe card.
    let topic_out = sai224_cli(
        &mut calls,
        "topic_storyboard",
        &["capabilities", "--topic", "storyboard"],
        0,
    );
    assert_eq!(topic_out.status.code(), Some(0), "topic discovery succeeds");
    let topic = stdout_json(&topic_out);
    assert_eq!(topic["schema"], "saiakera.discovery.topic.v1");
    let build_revision = topic["build_revision"]
        .as_str()
        .expect("topic publishes the build revision")
        .to_string();
    let discovered = topic["results"]
        .as_array()
        .expect("topic results")
        .iter()
        .find(|r| r["recipe_id"] == "orrery-animatic")
        .expect("storyboard topic discovers the orrery-animatic recipe")
        .clone();
    assert_eq!(discovered["operation"], "animatic");

    let describe_out = sai224_cli(
        &mut calls,
        "describe_orrery_animatic",
        &["capabilities", "--describe", "orrery-animatic"],
        0,
    );
    assert_eq!(describe_out.status.code(), Some(0), "describe succeeds");
    let card = stdout_json(&describe_out);
    assert_eq!(card["schema"], "saiakera.discovery.describe.v1");
    assert_eq!(card["descriptor"], "orrery");
    assert_eq!(
        card["callable"], false,
        "recipe door stays MCP-only under the CLI grant; the card names the local CLI surface"
    );
    assert!(
        card["effects"].as_str().expect("effects").contains("CLI"),
        "card names the local delivery surface: {}",
        card["effects"]
    );

    // Negative control: discovery refuses an unknown operation.
    let bogus_out = sai224_cli(
        &mut calls,
        "describe_unknown_operation",
        &["capabilities", "--describe", "sai224-nonexistent-operation"],
        0,
    );
    assert_ne!(
        bogus_out.status.code(),
        Some(0),
        "unknown operation refuses"
    );
    assert_eq!(stderr_code(&bogus_out), "usage_error");
    assert!(
        String::from_utf8_lossy(&bogus_out.stderr).contains("unknown_operation"),
        "refusal names the stable discovery code"
    );

    // Correct + deliver over the wire request carrying the
    // Orbe fixture document and the one caption edit.
    let dir = scratch_dir("sai224");
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&fixture_path).expect("Orbe fixture reads"))
            .expect("Orbe fixture is JSON");
    let wire = serde_json::json!({
        "document": document,
        "subject": "sol",
        "seed": 7,
        "limit": 8,
        "look": "neutral",
        "operation": "sheet",
        "edits": [{"panel": PANEL, "caption": CORRECTED}],
    });
    let wire_path = dir.join("storyboard-request.json");
    let wire_bytes = serde_json::to_string(&wire).expect("wire serializes");
    std::fs::write(&wire_path, &wire_bytes).expect("wire request writes");
    let wire_digest_before = file_digest(&wire_path);
    let html_path = dir.join("orbe-sheet.html");

    // Negative control: an unknown panel refuses the edit and
    // creates no destination.
    let bad_wire = serde_json::json!({
        "document": document,
        "subject": "sol",
        "seed": 7,
        "limit": 8,
        "look": "neutral",
        "operation": "sheet",
        "edits": [{"panel": 99, "caption": "bogus panel"}],
    });
    let bad_path = dir.join("storyboard-request-bad.json");
    let bad_bytes = serde_json::to_string(&bad_wire).expect("bad wire serializes");
    std::fs::write(&bad_path, &bad_bytes).expect("bad wire writes");
    let bad_out = sai224_cli(
        &mut calls,
        "storyboard_unknown_panel",
        &[
            "storyboard",
            bad_path.to_str().expect("bad path utf8"),
            html_path.to_str().expect("html path utf8"),
        ],
        bad_bytes.len(),
    );
    assert_ne!(bad_out.status.code(), Some(0), "unknown panel refuses");
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("unknown_panel"),
        "refusal names the stable panel code: {}",
        String::from_utf8_lossy(&bad_out.stderr)
    );
    assert!(!html_path.exists(), "refused edit delivers nothing");

    let deliver_out = sai224_cli(
        &mut calls,
        "storyboard_sheet_delivery",
        &[
            "storyboard",
            wire_path.to_str().expect("wire path utf8"),
            html_path.to_str().expect("html path utf8"),
        ],
        wire_bytes.len(),
    );
    assert_eq!(
        deliver_out.status.code(),
        Some(0),
        "delivery succeeds: {}",
        String::from_utf8_lossy(&deliver_out.stderr)
    );
    let summary = stdout_json(&deliver_out);
    assert_eq!(summary["schema"], "saiakera.storyboard.v1");
    assert_eq!(summary["edit_count"], 1);
    assert_eq!(summary["invalidated_panels"], serde_json::json!([PANEL]));
    assert_eq!(summary["approves_take"], false, "delivery approves no take");
    assert_eq!(summary["rasterizations"], 8, "eight stills materialized");

    // Matched existing route: the typed SDK session over the
    // same document applies the same correction directly.
    let typed_started = Instant::now();
    let request = StoryboardRequest {
        document: load_orbe(),
        subject: "sol".to_string(),
        seed: 7,
        limit: 8,
        look: "neutral".to_string(),
        cursor: None,
        dialogue: BTreeMap::new(),
        expected_revision: None,
    };
    let mut typed = StoryboardSession::new();
    let manifest = typed
        .build_manifest(&request, &OperationContext::unlimited())
        .expect("typed board builds over the Orbe fixture");
    assert_eq!(manifest.panels.len(), 8, "eight-panel Orbe board");
    assert_eq!(manifest.counters.encodings, 0);
    assert_eq!(manifest.counters.encoded_bytes, 0);
    let panel_before = manifest.panels[PANEL].clone();
    let derived_caption = panel_before.caption.clone();
    let view = typed
        .edit_caption(PANEL, CORRECTED, &manifest.board_revision)
        .expect("typed caption edit");
    let typed_elapsed_ms = typed_started.elapsed().as_millis();
    assert_eq!(view.edit_count, 1);
    assert_eq!(view.invalidated_panels, vec![PANEL]);
    let edited = &view.panels[PANEL];
    assert_eq!(edited.caption, CORRECTED);
    assert!(edited.caption_edited);
    assert_eq!(edited.still_ref, panel_before.still_ref);
    assert_eq!(
        edited.pose_digest, panel_before.pose_digest,
        "geometry reused"
    );
    assert_eq!(
        edited.camera_digest, panel_before.camera_digest,
        "camera reused"
    );
    for (before, after) in manifest.panels.iter().zip(&view.panels) {
        assert_eq!(
            after.still_ref, before.still_ref,
            "edit moves no still reference"
        );
        assert_eq!(after.pose_digest, before.pose_digest);
        assert_eq!(after.camera_digest, before.camera_digest);
    }

    // The delivered summary binds to the matched typed route.
    assert_eq!(summary["source_revision"], manifest.source_revision);
    assert_eq!(summary["board_revision"], view.board_revision);
    let summary_panels = summary["panels"].as_array().expect("summary panels");
    assert_eq!(summary_panels.len(), 8);
    for (given, expected) in summary_panels.iter().zip(&view.panels) {
        assert_eq!(given["materialized"], true, "delivered still materialized");
        assert!(
            given["payload_digest"]
                .as_str()
                .is_some_and(|d| !d.is_empty()),
            "delivered payload digest present"
        );
        assert_eq!(given["still_ref"], expected.still_ref);
        assert_eq!(given["montage"].as_u64(), Some(u64::from(expected.montage)));
    }

    // Verify the delivered artifact itself, never the summary's
    // word for it: the file on disk carries the corrected
    // caption inside panel 2's figure and its eight stills.
    let html_bytes = std::fs::read(&html_path).expect("delivered sheet reads");
    let html_digest = file_digest(&html_path);
    let html = String::from_utf8(html_bytes.clone()).expect("sheet is utf8");
    assert_eq!(html.matches("<figure class=\"panel\"").count(), 8);
    assert_eq!(html.matches("data:image/jpeg;base64,").count(), 8);
    assert_eq!(
        html.matches(CORRECTED).count(),
        1,
        "corrected caption delivered once"
    );
    assert!(!html.contains(&derived_caption), "derived caption replaced");
    let figure_start = html
        .find("id=\"panel-2\"")
        .expect("panel 2 figure delivered");
    let figure = &html[figure_start..];
    let figure = &figure[..figure.find("</figure>").expect("figure closes")];
    assert!(
        figure.contains(CORRECTED),
        "correction lands in panel 2's figure"
    );
    assert!(
        html.contains(&manifest.source_revision),
        "sheet header binds the source revision"
    );

    // Approved source preserved: fixture and request bytes are
    // exactly what they were before every call above.
    assert_eq!(file_digest(Path::new(&fixture_path)), fixture_digest_before);
    assert_eq!(file_digest(&wire_path), wire_digest_before);

    let montages: Vec<u32> = view.panels.iter().map(|p| p.montage).collect();
    let counters = serde_json::json!({
        "cli_calls": calls.len(),
        "typed_invocations": 1,
        "bytes_in": calls.iter().map(|c| c.bytes_in).sum::<usize>(),
        "bytes_out": calls.iter().map(|c| c.bytes_out).sum::<usize>(),
        "bytes_err": calls.iter().map(|c| c.bytes_err).sum::<usize>(),
        "cli_elapsed_ms": calls.iter().map(|c| c.elapsed_ms).sum::<u128>(),
        "typed_elapsed_ms": typed_elapsed_ms,
        "calls": calls.iter().map(|c| serde_json::json!({
            "name": c.name, "ok": c.ok, "bytes_in": c.bytes_in,
            "bytes_out": c.bytes_out, "bytes_err": c.bytes_err,
            "elapsed_ms": c.elapsed_ms,
        })).collect::<Vec<_>>(),
        "world_samples": {
            "preparations": manifest.counters.preparations,
            "worlds_resolved": manifest.counters.worlds_resolved,
            "projections": manifest.counters.projections,
            "panel_montages": montages,
            "corrected_panel_montage": edited.montage,
            "corrected_panel_world": edited.world,
        },
        "renders": {
            "cli_sheet_rasterizations": summary["rasterizations"],
            "typed_rasterizations": view.rasterizations,
            "movie_encodes": 0,
            "encodings_on_edit_path": manifest.counters.encodings,
        },
        "tokens": "unknown",
    });
    eprintln!(
        "SAI224_EVIDENCE {}",
        serde_json::json!({
            "verdict": "PASS",
            "revision": build_revision,
            "journey": ["discover_topic", "describe_recipe", "negative_describe_unknown_operation", "negative_edit_unknown_panel", "cli_correct_and_deliver_sheet", "typed_matched_route", "verify_delivered_file"],
            "discovered": {"recipe_id": "orrery-animatic", "operation": "animatic", "recipe_callable_under_cli_grant": false},
            "corrected_panel": PANEL,
            "artifact": {"kind": "sheet_html", "bytes": html_bytes.len(), "blake3": html_digest, "figures": 8, "materialized_stills": 8},
            "scope": {
                "proves": ["supported operation discovered through bounded public discovery", "one caption correction applied in one delivery invocation", "corrected caption present in the delivered file's panel figure", "still references and geometry digests unchanged by the edit", "summary revisions bind CLI and typed routes"],
                "does_not_prove": ["continuous action between stills", "movie encode or playback", "overlay clearance in pixels", "director approval of any take"],
            },
            "negatives": {"describe_unknown_operation": "PASS", "edit_unknown_panel_no_destination": "PASS"},
            "counters": counters,
        })
    );
    let _ = std::fs::remove_dir_all(&dir);
}
