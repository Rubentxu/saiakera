//! SAI-190 public surface: the typed library consumer and the
//! `narration` CLI family over the lesson-scale contracts.
//!
//! The library tests in `src/narration.rs` prove the sample-exact
//! PCM path, the priming-accounted mux at both rates, the WebVTT
//! rules and the publication boundaries. This file proves the
//! same through the public API only and through the installed
//! binary: the AC1 sample answers, a full CLI mix (+ guide-only
//! negative-mode control), stderr-typed rejection of a
//! conflicting manifest, and text-only subtitle correction with
//! the muxed MP4 byte-identical.
use saiakera::film;
use saiakera::narration::{self, ChannelPolicy, MixOptions};
use saiakera::operation::OperationContext;
use saiakera::sound;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static SEQ: AtomicU32 = AtomicU32::new(0);

fn scratch(name: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!(
            "saiakera-sai190-cli-{name}-{}-{n}",
            std::process::id()
        ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

fn binary(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_saiakera"))
        .args(args)
        .output()
        .expect("run saiakera")
}

fn ffmpeg_present() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
        && Command::new("ffprobe")
            .arg("-version")
            .output()
            .is_ok_and(|o| o.status.success())
}

/// 132-frame hold+cut film (24 fps), same shape as the unit tests.
fn film_json() -> String {
    r#"{
  "version": 1, "film": "sai190-cli", "fps": 24, "subject": "probe",
  "shots": [
    {"id": "A", "start": 0, "end": 72, "world_origin": 0, "camera_end_cm": 0,
     "time_mapping": {"interpolation": "hold", "segments": [
       {"local_start": 0, "local_end": 12, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 0},
       {"local_start": 12, "local_end": 36, "rate": {"numerator": 0, "denominator": 1}, "world_at_start": 12},
       {"local_start": 36, "local_end": 72, "rate": {"numerator": 1, "denominator": 1}, "world_at_start": 12}]}},
    {"id": "B", "start": 72, "end": 132, "world_origin": 72, "camera_end_cm": 0}
  ]
}"#
    .to_string()
}

fn write_wav(path: &Path, total: u64, cue_starts: &[u64]) {
    let mut interleaved = vec![0i16; (total * 2) as usize];
    for &start in cue_starts {
        for at in start..(start + 4800).min(total) {
            interleaved[(at * 2) as usize] = 8000;
            interleaved[(at * 2 + 1) as usize] = 8000;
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
    fs::write(path, bytes).unwrap();
}

/// AC1 through the public API alone: lesson fixture samples.
#[test]
fn sai190_public_api_ac1_lesson_samples() {
    let film = film::load(example("narration-lesson-film.json").to_str().unwrap()).unwrap();
    assert_eq!(film.frames(), 1440);
    let manifest = narration::parse_cues_file(&example("narration-lesson-cues.json")).unwrap();
    let cues = narration::resolve_cues(&film, &manifest).unwrap();
    assert_eq!(cues[1].start_sample, 72_000);
    assert_eq!(sound::sample_at_frame(film.rate(), 84), 168_000);
    assert_eq!(cues[2].start_sample, 192_000);
    assert!(cues[1].overlaps_hold && cues[3].spans_cut);
    let vtt = narration::render_webvtt(&cues);
    let parsed = narration::parse_webvtt(&vtt).unwrap();
    assert_eq!(parsed.len(), cues.len());
    for (parsed_cue, cue) in parsed.iter().zip(cues.iter()) {
        assert_eq!(parsed_cue.id.as_deref(), Some(cue.id.as_str()));
        assert_eq!(
            (parsed_cue.start_ms, parsed_cue.end_ms),
            (cue.start_ms, cue.end_ms)
        );
        assert_eq!(parsed_cue.text, cue.text);
    }
}

/// Full CLI journey: guide encode, narration mix (voice and
/// guide-only), typed negative control, text-only correction.
#[test]
fn sai190_cli_mix_guide_only_negative_and_correct() {
    if !ffmpeg_present() {
        eprintln!("NOT_RUN sai190_cli_mix_guide_only_negative_and_correct: ffmpeg absent");
        return;
    }
    let dir = scratch("journey");
    let inputs = dir.join("inputs");
    fs::create_dir_all(&inputs).unwrap();
    let film_path = inputs.join("film.json");
    fs::write(&film_path, film_json()).unwrap();
    let cues_path = inputs.join("cues.json");
    fs::write(
        &cues_path,
        serde_json::json!({
            "schema": narration::CUES_SCHEMA, "film": "sai190-cli",
            "cues": [
                {"id": "cue-before", "start": 0, "end": 12, "text": "Before."},
                {"id": "cue-span", "start": 12, "end": 48, "text": "Span the freeze."},
                {"id": "cue-after", "start": 48, "end": 60, "text": "After."},
                {"id": "cue-cut", "start": 60, "end": 84, "text": "Across the cut."}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let film = film::load(film_path.to_str().unwrap()).unwrap();
    let total = sound::total_samples_per_channel(film.rate(), film.frames());
    let starts: Vec<u64> = [0u32, 12, 48, 60]
        .iter()
        .map(|f| sound::sample_at_frame(film.rate(), u64::from(*f)))
        .collect();
    let voice_path = inputs.join("voice.wav");
    write_wav(&voice_path, total, &starts);
    let guide_dest = dir.join("guide.mp4");
    saiakera::guide::run_with_ctx(
        film_path.to_str().unwrap(),
        guide_dest.to_str().unwrap(),
        None,
        &OperationContext::unlimited(),
    )
    .unwrap();

    // Full mix through the binary.
    let dest = dir.join("lesson.mp4");
    let output = binary(&[
        "narration",
        "mix",
        film_path.to_str().unwrap(),
        cues_path.to_str().unwrap(),
        voice_path.to_str().unwrap(),
        guide_dest.to_str().unwrap(),
        dest.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], narration::SCHEMA);
    assert_eq!(report["mode"], "with_voice");
    assert_eq!(report["alignment"]["status"], "pass");
    assert_eq!(report["alignment"]["priming_samples"], 1024);
    assert_eq!(report["drift"]["pcm_max_abs_error_samples"], 0);
    assert!(dest.is_file());
    assert!(narration::mixed_wav_path_for(&dest).is_file());
    assert!(narration::webvtt_path_for(&dest).is_file());

    // Guide-only mode: `-` voice with --guide-only.
    let dest2 = dir.join("lesson-guide.mp4");
    let output = binary(&[
        "narration",
        "mix",
        film_path.to_str().unwrap(),
        cues_path.to_str().unwrap(),
        "-",
        guide_dest.to_str().unwrap(),
        dest2.to_str().unwrap(),
        "--guide-only",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report2: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report2["mode"], "guide_only");
    assert_eq!(report2["alignment"]["status"], "pass");

    // Negative control: overlapping cues fail typed, publish nothing.
    let bad_cues = inputs.join("cues-conflict.json");
    fs::write(
        &bad_cues,
        serde_json::json!({
            "film": "sai190-cli",
            "cues": [
                {"id": "cue-a", "start": 0, "end": 20, "text": "A."},
                {"id": "cue-b", "start": 10, "end": 30, "text": "B."}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let rejected = dir.join("rejected.mp4");
    let output = binary(&[
        "narration",
        "mix",
        film_path.to_str().unwrap(),
        bad_cues.to_str().unwrap(),
        voice_path.to_str().unwrap(),
        guide_dest.to_str().unwrap(),
        rejected.to_str().unwrap(),
    ]);
    assert!(!output.status.success(), "conflict must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cue_conflict"), "typed stderr: {stderr}");
    assert!(!rejected.exists());
    assert!(!narration::mixed_wav_path_for(&rejected).exists());
    assert!(!narration::webvtt_path_for(&rejected).exists());

    // Text-only correction through the binary: MP4 bytes identical.
    let mp4_before = fs::read(&dest).unwrap();
    let corrections = inputs.join("corrections.json");
    fs::write(
        &corrections,
        serde_json::json!({
            "schema": narration::CORRECTIONS_SCHEMA,
            "corrections": [{"id": "cue-span", "text": "Corrected span."}]
        })
        .to_string(),
    )
    .unwrap();
    let fixed_vtt = dir.join("lesson-fixed.vtt");
    let output = binary(&[
        "narration",
        "correct",
        dest.to_str().unwrap(),
        narration::webvtt_path_for(&dest).to_str().unwrap(),
        corrections.to_str().unwrap(),
        fixed_vtt.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report3: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report3["schema"], narration::CORRECT_SCHEMA);
    assert_eq!(report3["muxed_mp4"]["unchanged"], true);
    assert_eq!(report3["timings_preserved"], true);
    assert_eq!(fs::read(&dest).unwrap(), mp4_before);
    let parsed = narration::parse_webvtt(&fs::read_to_string(&fixed_vtt).unwrap()).unwrap();
    let span = parsed
        .iter()
        .find(|c| c.id.as_deref() == Some("cue-span"))
        .unwrap();
    assert_eq!(span.text, "Corrected span.");
    let options = MixOptions {
        channel_policy: ChannelPolicy::StereoPassthrough,
        ..MixOptions::default()
    };
    assert_eq!(options.voice_gain_permille, 1000);
    let _ = fs::remove_dir_all(&dir);
}
