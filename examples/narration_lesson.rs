//! SAI-190 lesson fixture driver: resolves the shared 1,440-frame
//! cue manifest (`examples/narration-lesson-cues.json`) over the
//! lesson film (`examples/narration-lesson-film.json`, world hold
//! on montage [36, 84)) and publishes the exact PCM mix plus its
//! WebVTT sidecar into a scratch directory under the system temp
//! dir (`saiakera-narration-lesson-<pid>/`), printing the report.
//!
//! Until the lesson export exists, the approved voice asset is
//! this fixed deterministic fixture: a stereo 48 kHz `s16le` WAV
//! with a 100 ms 440 Hz burst (amplitude 8000) at every cue start
//! and silence elsewhere. It satisfies the same voice contract as
//! the approved PCM (bounded read, 48 kHz, channel policy), so the
//! real asset drops in without a code change.
//!
//! Run with `cargo run --release --example narration_lesson`.
use saiakera::film;
use saiakera::narration::{self, ChannelPolicy, MixOptions};
use saiakera::operation::OperationContext;
use saiakera::sound;
use std::path::Path;

fn write_voice_fixture(path: &Path, total: u64, cue_starts: &[u64]) {
    let mut interleaved = vec![0i16; (total * 2) as usize];
    for &start in cue_starts {
        for i in 0..4800u64 {
            let at = start + i;
            if at >= total {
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
    std::fs::write(path, bytes).unwrap();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let film_path = root.join("examples/narration-lesson-film.json");
    let cues_path = root.join("examples/narration-lesson-cues.json");
    let film = film::load(film_path.to_str().unwrap())?;
    let manifest = narration::parse_cues_file(&cues_path)?;
    let cues = narration::resolve_cues(&film, &manifest)?;
    // AC1 known answers at 24 fps: F36/F84/F96 onsets.
    assert_eq!(cues[0].end_sample, 72_000, "F36");
    assert_eq!(sound::sample_at_frame(film.rate(), 84), 168_000, "F84");
    assert_eq!(cues[2].start_sample, 192_000, "F96");
    assert!(cues[1].overlaps_hold, "cue-002 spans the freeze");
    assert!(cues[3].spans_cut, "cue-004 crosses the cut at 360");

    let total = sound::total_samples_per_channel(film.rate(), film.frames());
    let starts: Vec<u64> = cues.iter().map(|cue| cue.start_sample).collect();
    let dir =
        std::env::temp_dir().join(format!("saiakera-narration-lesson-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let voice_path = dir.join("lesson-voice.wav");
    write_voice_fixture(&voice_path, total, &starts);
    let options = MixOptions {
        channel_policy: ChannelPolicy::StereoPassthrough,
        ..MixOptions::default()
    };
    let report = narration::publish_pcm_and_vtt(
        film_path.to_str().unwrap(),
        &cues_path,
        Some(&voice_path),
        &dir.join("lesson.mixed.wav"),
        &dir.join("lesson.vtt"),
        &options,
        &OperationContext::unlimited(),
    )?;
    println!(
        "F36={} F84={} F96={}",
        cues[0].end_sample,
        sound::sample_at_frame(film.rate(), 84),
        cues[2].start_sample
    );
    println!("outputs in {}", dir.display());
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
