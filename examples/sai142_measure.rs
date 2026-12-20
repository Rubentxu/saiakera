//! SAI-142 measurement harness (not a test gate): compares the
//! stateless reference resolution against the prepared candidate
//! across the four original SAI-124 scenarios — static, legacy,
//! walk and freeze — plus one amplified-clip sensitivity scenario.
//!
//! Phases are timed separately at fixed resolution (576x324,
//! `scene::W`/`H`, the rehearsal encoder size) and fixed frame
//! counts: clip validation, scene setup, the sampling sweep
//! (resolved poses only), the drawing sweep (resolve + `draw_with`)
//! and encoding (pre-drawn frames fed to FFmpeg with the exact
//! `rehearsal::encode` arguments). Equivalence is exact: every
//! resolved pose field, every drawn pixel byte and every
//! visibility measurement field must match between the paths.
//! Five alternating warm rounds are reported by median; the cold
//! first sweep of a fresh process is reported separately (`--cold`
//! exits right after it, for external process-start timing).
//!
//! Usage: `sai142_measure [--rounds N] [--cold] [--out PATH]`

use saiakera::modules::rehearsal::{Rehearsal, generate};
use saiakera::modules::{
    Assembly, Camera, Measurement, PreparedScene, ResolvedCamera, camera_at, draw_with, resolve_at,
};
use saiakera::motion::clip::{ClipDef, Keyframe, LoopMode, RootMotionPolicy};
use saiakera::motion::rig::Pose;
use saiakera::operation::{
    CancellationToken, OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext,
};
use saiakera::render::Appearance;
use std::hint::black_box;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

const SAMPLE_FRAMES: u32 = 240;
const DRAW_FRAMES: u32 = 60;

/// One drawn frame's inputs: world frame to resolve, optional
/// per-shot camera (freeze scenario) and its progress `u`.
struct DrawSpec {
    world: u32,
    shot_camera: Option<Camera>,
    u: f32,
}

struct Scenario {
    name: String,
    assembly: Assembly,
    sampling_worlds: Vec<u32>,
    draw_specs: Vec<DrawSpec>,
    fps: u32,
    /// Articulated clip + rig, when the scenario declares one.
    clip_keys: usize,
}

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn plain(name: &str, assembly: Assembly, fps: u32) -> Scenario {
    let clip_keys = assembly.clip.as_ref().map_or(0, |b| b.clip.keyframes.len());
    Scenario {
        name: name.to_string(),
        assembly,
        sampling_worlds: (0..SAMPLE_FRAMES).collect(),
        draw_specs: (0..DRAW_FRAMES)
            .map(|world| DrawSpec {
                world,
                shot_camera: None,
                u: 0.0,
            })
            .collect(),
        fps,
        clip_keys,
    }
}

fn amplified_clip(walk: &ClipDef) -> ClipDef {
    let poses: Vec<Pose> = walk.keyframes.iter().map(|k| k.pose.clone()).collect();
    let keyframes: Vec<Keyframe> = (0..256)
        .map(|i| Keyframe::new(i as f32 * 0.04, poses[i % poses.len()].clone()))
        .collect();
    ClipDef::new(
        "sai142-amplified",
        10.2,
        LoopMode::Loop,
        RootMotionPolicy::External,
        keyframes,
    )
}

fn freeze_scenario() -> (Scenario, Rehearsal) {
    let doc: Rehearsal =
        serde_json::from_slice(&fixture("examples/one-actor/walk-two-shot-rehearsal.json"))
            .unwrap();
    let mut draw_specs = Vec::new();
    for montage in 0..doc.film.frames() {
        let p = doc.film.locate(montage).unwrap();
        let len = p.shot.end - p.shot.start;
        let u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        let camera = doc
            .cameras
            .iter()
            .find(|c| c.id == p.shot.id)
            .map(|c| c.camera.clone());
        draw_specs.push(DrawSpec {
            world: p.world_frame,
            shot_camera: camera,
            u,
        });
    }
    let clip_keys = doc
        .scene
        .clip
        .as_ref()
        .map_or(0, |b| b.clip.keyframes.len());
    let scenario = Scenario {
        name: "freeze".to_string(),
        assembly: doc.scene.clone(),
        sampling_worlds: draw_specs.iter().map(|d| d.world).collect(),
        draw_specs,
        fps: u32::from(doc.film.fps),
        clip_keys,
    };
    (scenario, doc)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

fn resolved_checksum(resolved: &[saiakera::modules::Resolved]) -> u64 {
    let mut acc: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        acc ^= v;
        acc = acc.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for r in resolved {
        for v in r.world.to_array() {
            mix(u64::from(v.to_bits()));
        }
        for v in r.local.to_array() {
            mix(u64::from(v.to_bits()));
        }
        for v in r.world_linear.to_cols_array() {
            mix(u64::from(v.to_bits()));
        }
    }
    acc
}

fn image_checksum(bytes: &[u8]) -> u64 {
    let mut acc: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        acc ^= u64::from(b);
        acc = acc.wrapping_mul(0x0000_0100_0000_01b3);
    }
    acc
}

fn measurement_key(m: &Measurement) -> String {
    format!(
        "{}|{:?}|{}|{}|{}|{}|{:?}|{:?}|{}",
        m.subject,
        m.diagnostic,
        m.isolated_px,
        m.visible_px,
        m.occluded_px,
        m.clipped,
        m.occluded_by,
        m.depth_cm,
        m.passed
    )
}

fn draw_one(
    assembly: &Assembly,
    resolved: &[saiakera::modules::Resolved],
    spec: &DrawSpec,
    scene_camera: Option<&ResolvedCamera>,
) -> Option<(Vec<u8>, Measurement)> {
    let appearance = Appearance::no_effects();
    if let Some(cam) = &spec.shot_camera {
        let camera = camera_at(cam, resolved, spec.u).ok()?;
        let (image, measure, _) = draw_with(
            resolved,
            &camera,
            &assembly.road,
            &assembly.subject,
            &appearance,
            false,
        );
        Some((image, measure))
    } else {
        let camera = scene_camera?;
        let (image, measure, _) = draw_with(
            resolved,
            camera,
            &assembly.road,
            &assembly.subject,
            &appearance,
            false,
        );
        Some((image, measure))
    }
}

/// One stateless sampling sweep; returns its checksum.
fn sweep_stateless(assembly: &Assembly, worlds: &[u32]) -> u64 {
    let mut acc = 0u64;
    for &f in worlds {
        acc ^= resolved_checksum(&resolve_at(assembly, f));
    }
    black_box(acc)
}

/// One prepared sampling sweep; returns its checksum.
fn sweep_prepared(prepared: &PreparedScene<'_>, worlds: &[u32]) -> u64 {
    let mut acc = 0u64;
    for &f in worlds {
        acc ^= resolved_checksum(&prepared.resolve_at(f));
    }
    black_box(acc)
}

/// Encodes pre-drawn frames with the exact `rehearsal::encode`
/// FFmpeg arguments; returns elapsed milliseconds.
fn encode_frames(frames: &[Vec<u8>], fps: u32, dest: &str) -> f64 {
    let start = Instant::now();
    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgb24",
            "-video_size",
            "576x324",
            "-framerate",
            &fps.to_string(),
            "-i",
            "pipe:0",
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(dest)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("ffmpeg spawns");
    let mut stdin = child.stdin.take().expect("stdin piped");
    for frame in frames {
        stdin.write_all(frame).expect("ffmpeg accepts frames");
    }
    drop(stdin);
    let status = child.wait().expect("ffmpeg waits");
    assert!(status.success(), "ffmpeg succeeded: {status}");
    ms(start)
}

fn run_scenario(scenario: &Scenario, rounds: usize) -> serde_json::Value {
    let assembly = &scenario.assembly;
    let worlds = &scenario.sampling_worlds;
    println!(
        "== {} (sampling {}f, drawing {}f, clip keys {}, fps {})",
        scenario.name,
        worlds.len(),
        scenario.draw_specs.len(),
        scenario.clip_keys,
        scenario.fps
    );

    // Setup: scene validation once, prepared-scene setup per call.
    let validate_times: Vec<f64> = (0..5)
        .map(|_| {
            let t = Instant::now();
            black_box(assembly.validate().is_ok());
            ms(t)
        })
        .collect();
    let assembly_validate_ms = median(validate_times);
    let setup_times: Vec<f64> = (0..51)
        .map(|_| {
            let t = Instant::now();
            black_box(PreparedScene::new(assembly).scene().name.len());
            ms(t)
        })
        .collect();
    let prepared_setup_ms = median(setup_times);

    // Validation-only cost: the two passes `sample_for_rig` runs
    // per point sample (validate_against, then sample's validate).
    let (validation_ms, validation_calls) = match (&assembly.clip, &assembly.rig) {
        (Some(binding), Some(rig)) => {
            let frames = worlds.len() as u64;
            let t = Instant::now();
            for _ in 0..frames {
                black_box(binding.clip.validate_against(rig).is_ok());
                black_box(binding.clip.validate().is_ok());
            }
            // Per point sample: 2 clip.validate + 1 rig.validate
            // + keys pose checks, times the sweep length.
            (ms(t), 2 * frames)
        }
        _ => (0.0, 0),
    };

    // Equivalence pass (untimed): exact pose fields, pixel bytes
    // and visibility measurement per frame, stateless vs prepared.
    let prepared = PreparedScene::new(assembly);
    let scene_camera = ResolvedCamera::new(&assembly.camera).ok();
    let mut mismatches = 0u32;
    for &f in worlds {
        let expected = resolve_at(assembly, f);
        let actual = prepared.resolve_at(f);
        if expected.len() != actual.len() {
            mismatches += 1;
            continue;
        }
        for (e, a) in expected.iter().zip(&actual) {
            if e.id != a.id
                || e.local != a.local
                || e.world != a.world
                || e.world_linear != a.world_linear
                || e.parent != a.parent
                || e.actor != a.actor
                || e.part != a.part
            {
                mismatches += 1;
            }
        }
    }
    let mut drawn_frames: Vec<Vec<u8>> = Vec::new();
    let mut draw_checked = 0u32;
    for spec in &scenario.draw_specs {
        let expected_resolved = resolve_at(assembly, spec.world);
        let actual_resolved = prepared.resolve_at(spec.world);
        if let (Some((e_img, e_m)), Some((a_img, a_m))) = (
            draw_one(assembly, &expected_resolved, spec, scene_camera.as_ref()),
            draw_one(assembly, &actual_resolved, spec, scene_camera.as_ref()),
        ) {
            draw_checked += 1;
            if e_img != a_img || measurement_key(&e_m) != measurement_key(&a_m) {
                mismatches += 1;
            }
            drawn_frames.push(a_img);
        }
    }
    assert_eq!(
        mismatches, 0,
        "{}: {} equivalence mismatches",
        scenario.name, mismatches
    );

    // Warm alternating rounds: sampling sweeps.
    let mut stateless_ms = Vec::new();
    let mut prepared_ms = Vec::new();
    for round in 0..rounds {
        if round % 2 == 0 {
            let t = Instant::now();
            black_box(sweep_stateless(assembly, worlds));
            stateless_ms.push(ms(t));
            let t = Instant::now();
            black_box(sweep_prepared(&prepared, worlds));
            prepared_ms.push(ms(t));
        } else {
            let t = Instant::now();
            black_box(sweep_prepared(&prepared, worlds));
            prepared_ms.push(ms(t));
            let t = Instant::now();
            black_box(sweep_stateless(assembly, worlds));
            stateless_ms.push(ms(t));
        }
    }

    // Warm alternating rounds: drawing sweeps (resolve + draw).
    let mut draw_stateless_ms = Vec::new();
    let mut draw_prepared_ms = Vec::new();
    if draw_checked == scenario.draw_specs.len() as u32 {
        for round in 0..rounds {
            let run_stateless = |acc: &mut Vec<f64>| {
                let t = Instant::now();
                let mut sum = 0u64;
                for spec in &scenario.draw_specs {
                    let r = resolve_at(assembly, spec.world);
                    if let Some((img, _)) = draw_one(assembly, &r, spec, scene_camera.as_ref()) {
                        sum ^= image_checksum(&img);
                    }
                }
                black_box(sum);
                acc.push(ms(t));
            };
            let run_prepared = |acc: &mut Vec<f64>| {
                let t = Instant::now();
                let mut sum = 0u64;
                for spec in &scenario.draw_specs {
                    let r = prepared.resolve_at(spec.world);
                    if let Some((img, _)) = draw_one(assembly, &r, spec, scene_camera.as_ref()) {
                        sum ^= image_checksum(&img);
                    }
                }
                black_box(sum);
                acc.push(ms(t));
            };
            if round % 2 == 0 {
                run_stateless(&mut draw_stateless_ms);
                run_prepared(&mut draw_prepared_ms);
            } else {
                run_prepared(&mut draw_prepared_ms);
                run_stateless(&mut draw_stateless_ms);
            }
        }
    }

    // Encoding-only: pre-drawn frames through the encoder pipe.
    let encode_ms = if drawn_frames.is_empty() {
        f64::NAN
    } else {
        let dest = format!("target/tmp/sai142-{}-encode.mp4", scenario.name);
        encode_frames(&drawn_frames, scenario.fps, &dest)
    };

    let result = serde_json::json!({
        "scenario": scenario.name,
        "sampling_frames": worlds.len(),
        "drawing_frames": scenario.draw_specs.len(),
        "clip_keys": scenario.clip_keys,
        "fps": scenario.fps,
        "resolution": "576x324",
        "assembly_validate_ms": assembly_validate_ms,
        "prepared_setup_ms": prepared_setup_ms,
        "validation_only_ms": validation_ms,
        "validation_clip_validate_calls_per_sweep": validation_calls,
        "sampling_stateless_ms_median": median(stateless_ms.clone()),
        "sampling_prepared_ms_median": median(prepared_ms.clone()),
        "sampling_stateless_ms_rounds": stateless_ms,
        "sampling_prepared_ms_rounds": prepared_ms,
        "drawing_stateless_ms_median": median(draw_stateless_ms.clone()),
        "drawing_prepared_ms_median": median(draw_prepared_ms.clone()),
        "drawing_stateless_ms_rounds": draw_stateless_ms,
        "drawing_prepared_ms_rounds": draw_prepared_ms,
        "drawing_checked_frames": draw_checked,
        "encoding_only_ms": encode_ms,
        "pose_mismatches": mismatches,
    });
    println!(
        "  validate={:.3}ms setup={:.4}ms validation_only={:.3}ms ({} clip.validate calls/sweep)",
        assembly_validate_ms, prepared_setup_ms, validation_ms, validation_calls
    );
    println!(
        "  sampling stateless={:.3}ms prepared={:.3}ms | drawing stateless={:.3}ms prepared={:.3}ms | encoding={:.3}ms",
        result["sampling_stateless_ms_median"]
            .as_f64()
            .unwrap_or(f64::NAN),
        result["sampling_prepared_ms_median"]
            .as_f64()
            .unwrap_or(f64::NAN),
        result["drawing_stateless_ms_median"]
            .as_f64()
            .unwrap_or(f64::NAN),
        result["drawing_prepared_ms_median"]
            .as_f64()
            .unwrap_or(f64::NAN),
        encode_ms
    );
    result
}

/// Invalid input and cancellation must still fail promptly with
/// their stable codes; timings are reported, never asserted.
fn invalid_and_cancellation(walk: &Assembly) -> serde_json::Value {
    let mut invalid = walk.clone();
    if let Some(binding) = &mut invalid.clip {
        binding.clip.duration = f32::NAN;
    }
    let t = Instant::now();
    let invalid_validate = invalid.validate().unwrap_err();
    let invalid_ms = ms(t);
    // The unvalidated invalid scene resolves identically through
    // both paths (documented legacy fallback in the resolver).
    let prepared = PreparedScene::new(&invalid);
    let mut fallback_equal = true;
    for f in [0u32, 9, 18, 27, 36] {
        let expected = resolve_at(&invalid, f);
        let actual = prepared.resolve_at(f);
        if expected.len() != actual.len()
            || expected
                .iter()
                .zip(&actual)
                .any(|(e, a)| e.world != a.world || e.local != a.local)
        {
            fallback_equal = false;
        }
    }

    let binding = walk.clip.as_ref().expect("walk clip");
    let token = CancellationToken::new();
    token.cancel();
    let cancelled_ctx = OperationContext::with_token(token, u64::MAX);
    let t = Instant::now();
    let cancelled_range = binding
        .clip
        .sample_range_with_context(0.0, 1.0, 0.1, &cancelled_ctx)
        .unwrap_err();
    let cancelled_ms = ms(t);
    assert_eq!(cancelled_range.code, OPERATION_CANCELLED);

    let t = Instant::now();
    let budget_range = binding
        .clip
        .sample_range_with_context(0.0, 1.0, 0.1, &OperationContext::new(0))
        .unwrap_err();
    let budget_ms = ms(t);
    assert_eq!(budget_range.code, OPERATION_BUDGET_EXCEEDED);

    let token = CancellationToken::new();
    token.cancel();
    let resolve_ctx = OperationContext::with_token(token, u64::MAX);
    let t = Instant::now();
    let cancelled_resolve =
        saiakera::modules::resolve_at_with_context(walk, 18, &resolve_ctx).unwrap_err();
    let cancelled_resolve_ms = ms(t);

    println!(
        "== invalid/cancellation: invalid_validate={:.3}ms code={} fallback_equal={} | cancelled_range={:.3}ms code={} | budget_range={:.3}ms code={} | cancelled_resolve={:.3}ms code={}",
        invalid_ms,
        invalid_validate.code,
        fallback_equal,
        cancelled_ms,
        cancelled_range.code,
        budget_ms,
        budget_range.code,
        cancelled_resolve_ms,
        cancelled_resolve.code
    );
    assert!(fallback_equal, "invalid-clip fallback identical");
    serde_json::json!({
        "invalid_validate_ms": invalid_ms,
        "invalid_validate_code": invalid_validate.code,
        "invalid_fallback_equal": fallback_equal,
        "cancelled_range_ms": cancelled_ms,
        "cancelled_range_code": cancelled_range.code,
        "budget_range_ms": budget_ms,
        "budget_range_code": budget_range.code,
        "cancelled_resolve_ms": cancelled_resolve_ms,
        "cancelled_resolve_code": cancelled_resolve.code,
    })
}

fn main() {
    let process_start = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let mut rounds = 5usize;
    let mut cold_only = false;
    let mut out_path: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--rounds" => {
                rounds = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(5);
                i += 2;
            }
            "--cold" => {
                cold_only = true;
                i += 1;
            }
            "--out" => {
                out_path = args.get(i + 1).cloned();
                i += 2;
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }

    let walk: Assembly =
        serde_json::from_slice(&fixture("tests/fixtures/sai107/walk-scene.json")).unwrap();
    let worlds: Vec<u32> = (0..SAMPLE_FRAMES).collect();

    if cold_only {
        // Cold startup: fixture load + validation + first sweep
        // of a fresh process, from main entry (the shell wrapper
        // adds exec/loader time around the whole invocation).
        let t = Instant::now();
        black_box(walk.validate().is_ok());
        black_box(sweep_stateless(&walk, &worlds));
        println!(
            "cold_first_sweep_ms={:.3} since_main_ms={:.3}",
            ms(t),
            ms(process_start)
        );
        return;
    }

    // Cold first sweep inside this process, reported separately
    // from the warm rounds below.
    let cold_t = Instant::now();
    black_box(sweep_stateless(&walk, &worlds));
    let cold_first_sweep_ms = ms(cold_t);

    let mut static_scene = walk.clone();
    static_scene.clip = None;
    let legacy: Assembly =
        serde_json::from_slice(&fixture("examples/paso-trayectorias.json")).unwrap();
    let mut amplified = walk.clone();
    if let Some(binding) = &mut amplified.clip {
        binding.clip = amplified_clip(&binding.clip);
    }
    let (freeze, freeze_doc) = freeze_scenario();

    let scenarios = [
        plain("static", static_scene, 30),
        plain("legacy", legacy, 24),
        plain("walk", walk.clone(), 30),
        freeze,
        plain("walk-amplified-256key", amplified, 30),
    ];
    let mut results = Vec::new();
    for scenario in &scenarios {
        results.push(run_scenario(scenario, rounds));
    }

    // Complete actor rehearsal end to end (freeze document):
    // the production generate() path, five rounds.
    let mut e2e_ms = Vec::new();
    let mut e2e_verdicts = Vec::new();
    for round in 0..rounds {
        let dest = format!("target/tmp/sai142-e2e-{round}.mp4");
        let manifest = dest.replace(".mp4", ".manifest.json");
        let _ = std::fs::remove_file(&dest);
        let _ = std::fs::remove_file(&manifest);
        let t = Instant::now();
        let report = generate(&freeze_doc, &dest, &Appearance::no_effects())
            .expect("freeze rehearsal generates");
        e2e_ms.push(ms(t));
        e2e_verdicts.push(report.passed);
    }
    println!(
        "== freeze e2e generate(): median={:.3}ms rounds={:?} passed={:?}",
        median(e2e_ms.clone()),
        e2e_ms,
        e2e_verdicts
    );

    let invalid = invalid_and_cancellation(&walk);
    let report = serde_json::json!({
        "tool": "sai142_measure",
        "resolution": "576x324",
        "sampling_frames": SAMPLE_FRAMES,
        "drawing_frames": DRAW_FRAMES,
        "rounds": rounds,
        "cold_first_sweep_ms": cold_first_sweep_ms,
        "scenarios": results,
        "freeze_e2e_generate_ms_median": median(e2e_ms.clone()),
        "freeze_e2e_generate_ms_rounds": e2e_ms,
        "freeze_e2e_passed_per_round": e2e_verdicts,
        "invalid_and_cancellation": invalid,
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    match &out_path {
        Some(path) => std::fs::write(path, &text).expect("evidence writes"),
        None => println!("{text}"),
    }
}
