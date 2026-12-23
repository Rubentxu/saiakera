//! SAI-189 lesson driver: reads the typed brief
//! (`examples/k8s-lesson-brief.json`), plans the 60 s / 24 fps
//! Kubernetes Service lesson with zero image encodes, and —
//! with `--features vector-render` — previews only the
//! selected transition frames, encodes the full lesson
//! through an explicit local job, streams all 1,440 outputs
//! back in bounded memory, verifies the requested lesson
//! content (SAI-198) and mixes the fixture voice through
//! the SAI-190 narration consumer. Without the feature it
//! prints the plan and the typed `device_unavailable` refusal.
//!
//! Run with `cargo run --release --example k8s_lesson` (plan
//! only) or `cargo run --release --features vector-render
//! --example k8s_lesson` (full local delivery).
use saiakera::lesson;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let brief_path = root.join("examples/k8s-lesson-brief.json");
    let bytes = std::fs::read(&brief_path)?;
    let brief: lesson::LessonBrief = serde_json::from_slice(&bytes)?;
    let plan = lesson::direct_lesson_declared(brief.clone())?;
    let report = lesson::lesson_report(&plan);
    println!(
        "lesson {}x{} frames={} fps={} cues={} images_encoded={} implies_fan_out={} guarantees_round_robin={}",
        report.canvas[0],
        report.canvas[1],
        report.frames,
        report.fps[0],
        report.cues.len(),
        report.counters.images_encoded,
        report.implies_fan_out,
        report.guarantees_round_robin
    );
    for bounds in &report.caption_bounds {
        println!(
            "cue {} beat={} fits_safe_area={} overflow_x={:.1}",
            bounds.cue_id, bounds.beat, bounds.fits_safe_area, bounds.overflow_x_px
        );
    }
    println!(
        "--- portable cue manifest ---\n{}",
        lesson::export_cue_manifest(&plan)
    );

    #[cfg(feature = "vector-render")]
    {
        use saiakera::jobs::{JobGrant, JobStore};
        use saiakera::narration;
        use saiakera::operation::OperationContext;
        use saiakera::vector::render::FontSet;
        use std::sync::atomic::Ordering;

        let dir = std::env::temp_dir().join(format!("saiakera-k8s-lesson-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut fonts = FontSet::new();
        fonts.add_bytes(
            lesson::FONT_ID,
            std::fs::read(root.join("fixtures/fonts/LiberationSans-Regular.ttf"))?,
        );
        let selected = [0u32, 479, 480, 720, 960, 1200, 1439];
        let preview = lesson::preview_frames(&plan, &fonts, &selected)?;
        println!(
            "preview rasterized={} frames={}",
            preview.frames_rasterized,
            preview.frames.len()
        );
        for frame in &preview.frames {
            println!("  F{} {}", frame.frame, frame.digest);
        }

        let mut small = brief.clone();
        small.width_px = 640;
        small.height_px = 360;
        let mut backend = lesson::LessonBackend::new(&small, fonts)?;
        let rasterized = backend.frames_rasterized();
        let intention = backend.intention(
            "k8s-service-lesson",
            "director",
            lesson::source_revision(),
            "2027-06-22",
        );
        let cap = saiakera::budget::Amount {
            amount_value: 100_000,
            unit: "frame".into(),
        };
        let store = JobStore::open(dir.join("jobs"), "k8s-service-lesson", cap)?;
        let grant = JobGrant::owner("director");
        let submitted = store.submit(&intention, &grant, "2026-12-22")?;
        let ctx = OperationContext::unlimited();
        let mut hook = |_: saiakera::jobs::ExecPoint| Ok(());
        let done = store.execute(
            &submitted.view.job_id,
            &grant,
            &mut backend,
            &ctx,
            "2026-12-22",
            &mut hook,
        )?;
        let opened = store.open_artifact(&done.handle, &grant, "2026-12-22")?;
        let movie = std::fs::read(&opened)?;
        let lesson_mp4 = dir.join("lesson.mp4");
        std::fs::write(&lesson_mp4, &movie)?;
        // Bounded streaming evidence (SAI-198): one frame in
        // flight, the movie is never collected to count it.
        let streamed = saiakera::headless_encode::stream_decode_frames(
            &lesson_mp4,
            small.width_px,
            small.height_px,
            u64::from(lesson::FRAMES),
            lesson::VERIFY_DEADLINE,
            |_, _| Ok(()),
        );
        if let Some(error) = &streamed.error {
            return Err(Box::new(error.clone()));
        }
        let verified = lesson::verify_movie(&small, &lesson_mp4, lesson::VERIFY_DEADLINE)?;
        println!(
            "job {} state={} rasterized={} decoded={} peak_bytes={} verified={} failure={:?} in {}",
            done.view.job_id,
            done.view.state.name(),
            rasterized.load(Ordering::SeqCst),
            streamed.stats.frames_decoded,
            streamed.stats.peak_resident_bytes,
            verified.passed,
            verified.failure_code,
            dir.display()
        );
        let film_path = dir.join("lesson-film.json");
        std::fs::write(&film_path, serde_json::to_string(&lesson::lesson_film())?)?;
        let cues_path = dir.join("lesson-cues.json");
        std::fs::write(&cues_path, lesson::export_cue_manifest(&plan))?;
        let starts: Vec<u64> = plan.cues.iter().map(|cue| cue.start_sample).collect();
        let voice_path = dir.join("lesson-voice.wav");
        write_voice(&voice_path, 1440 * 2000, &starts);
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
        )?;
        println!(
            "narration mode={} cues={} pcm_drift_samples={}",
            report.mode,
            report.cues.len(),
            report.drift.pcm_max_abs_error_samples
        );
    }
    #[cfg(not(feature = "vector-render"))]
    {
        match lesson::require_device() {
            Ok(()) => println!("device available"),
            Err(error) => println!("render refused: {} ({})", error.code, error.message),
        }
    }
    Ok(())
}

#[cfg(feature = "vector-render")]
fn write_voice(path: &Path, total_per_channel: u64, starts: &[u64]) {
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
