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

use saiakera::budget::Amount;
use saiakera::finish::{
    DecorationPlacement, FinishPolicy, compare_finish_series, fixture_declaration, fixture_windows,
    measure_fixture_frame,
};
use saiakera::geometry::inspect::SurfaceExpectation;
use saiakera::geometry::meshgen::support_layout;
use saiakera::headless_encode::{
    DeviceInfo, ENCODER_UNAVAILABLE, EncodeProfile, FfmpegEncoder, SOFTWARE_FALLBACK_REJECTED,
    assess_hardware_device, discover_encoder, encode_intention,
};
use saiakera::jobs::{JobGrant, JobState, JobStore, RenderInput};
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use saiakera::motion::bake::BakeLimits;
use saiakera::motion::evade_fall::{
    CheckStatus, EvadeFallIntent, FilmCameraVariant, direct_evade_fall, evade_fall_descriptor,
    evaluate_evade_fall, resolve_evade_fall,
};
use saiakera::procedural::resolve::inspect_asset;
use saiakera::procedural::schema::{Invocation, ParamValue};
use saiakera::procedural::{DIAL_ID, dial_catalog};
use saiakera::scene::Meter;
use serde_json::Value;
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
        RenderInput {
            frame: 0,
            count: 24,
            fps: 24,
            end_cm: 500,
        },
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
