//! SAI-145 measurement harness (not a test gate): instruments
//! preparation and steady resolved sampling separately over the
//! 60-frame actor journey, and checks the sampler against the
//! pre-existing stateless rehearsal computation frame by frame.
//!
//! Preparation is `PreparedRehearsal::new` (trajectory keys plus
//! camera/pivot indexes, once per sweep); steady sampling is a
//! chunked sweep of the whole montage through one prepared
//! sampler. The stateless reference replays the encoder's
//! original per-frame computation (`locate` + `resolve_at` +
//! `camera_at`) with no preparation. Timings are reported by
//! median over warm rounds, never asserted; equivalence is exact
//! (every transform field, camera field and pose digest).
//!
//! Usage: `sai145_measure [--rounds N]`

use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use saiakera::modules::{camera_at, pose_digest, resolve_at};
use saiakera::operation::OperationContext;
use saiakera::render::Appearance;
use std::hint::black_box;
use std::time::Instant;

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

fn main() {
    let rounds: usize = std::env::args()
        .skip(1)
        .position(|a| a == "--rounds")
        .and_then(|i| std::env::args().nth(i + 2))
        .and_then(|v| v.parse().ok())
        .unwrap_or(7)
        .max(1);
    let bytes = std::fs::read("examples/one-actor/walk-two-shot-rehearsal.json")
        .expect("walk rehearsal fixture reads");
    let doc: Rehearsal = serde_json::from_slice(&bytes).expect("walk rehearsal parses");
    doc.validate().expect("walk rehearsal validates");
    let frames = doc.film.frames();
    let base = Appearance::no_effects();
    let unlimited = OperationContext::unlimited();

    // Equivalence (untimed): sampler vs the stateless path.
    let sampler = PreparedRehearsal::new(&doc);
    let mut mismatches = 0u32;
    for montage in 0..frames {
        let p = doc.film.locate(montage).unwrap();
        let len = p.shot.end - p.shot.start;
        let u = if len <= 1 {
            0.0
        } else {
            p.local_frame as f32 / (len - 1) as f32
        };
        let resolved = resolve_at(&doc.scene, p.world_frame);
        let shot_cam = doc
            .cameras
            .iter()
            .find(|c| c.id == p.shot.id.as_str())
            .expect("one camera per shot");
        let camera = camera_at(&shot_cam.camera, &resolved, u).unwrap();
        let sample = sampler
            .sample_montage_with_context(saiakera::film::MontageFrame(montage), &unlimited, &base)
            .expect("sample resolves");
        if sample.world_frame != p.world_frame
            || sample.camera.eye != camera.eye
            || sample.pose_digest != pose_digest(&resolved)
            || sample.resolved.len() != resolved.len()
            || sample.resolved.iter().zip(&resolved).any(|(a, e)| {
                a.world != e.world || a.local != e.local || a.world_linear != e.world_linear
            })
        {
            mismatches += 1;
        }
    }
    assert_eq!(mismatches, 0, "sampler/stateless mismatches");

    // Preparation, timed apart: one immutable scene prepared
    // once per sampler, median of 25 fresh preparations.
    let preparation_ms = median(
        (0..25)
            .map(|_| {
                let t = Instant::now();
                black_box(PreparedRehearsal::new(&doc).preparation_count());
                ms(t)
            })
            .collect(),
    );

    // Steady sampling: chunked sweeps through the one prepared
    // sampler (chunk of 7, the regression's shape), alternating
    // with stateless sweeps. Preparation is not in these numbers.
    let mut prepared_ms = Vec::new();
    let mut stateless_ms = Vec::new();
    for round in 0..rounds {
        let sweep_prepared = |acc: &mut Vec<f64>| {
            let t = Instant::now();
            let mut seen = 0u32;
            sampler
                .for_each_chunk(
                    saiakera::film::FrameInterval {
                        start: 0,
                        end: frames,
                    },
                    7,
                    Some(&unlimited),
                    &base,
                    |chunk| {
                        seen += chunk.len() as u32;
                        for s in chunk {
                            black_box(s.pose_digest.len());
                        }
                        Ok(())
                    },
                )
                .expect("sweep resolves");
            assert_eq!(seen, frames);
            acc.push(ms(t));
        };
        let sweep_stateless = |acc: &mut Vec<f64>| {
            let t = Instant::now();
            for montage in 0..frames {
                let p = doc.film.locate(montage).unwrap();
                let resolved = resolve_at(&doc.scene, p.world_frame);
                black_box(pose_digest(&resolved));
            }
            acc.push(ms(t));
        };
        if round % 2 == 0 {
            sweep_prepared(&mut prepared_ms);
            sweep_stateless(&mut stateless_ms);
        } else {
            sweep_stateless(&mut stateless_ms);
            sweep_prepared(&mut prepared_ms);
        }
    }

    let result = serde_json::json!({
        "scenario": "walk-two-shot",
        "frames": frames,
        "preparation_ms_median": preparation_ms,
        "preparations_per_sweep": sampler.preparation_count(),
        "steady_sampling_ms_median": median(prepared_ms.clone()),
        "steady_sampling_ms_rounds": prepared_ms,
        "stateless_sampling_ms_median": median(stateless_ms.clone()),
        "stateless_sampling_ms_rounds": stateless_ms,
        "samples_resolved_total": sampler.samples_resolved(),
        "pose_mismatches": mismatches,
    });
    println!(
        "sai145 preparation={:.4}ms steady_prepared={:.3}ms stateless={:.3}ms mismatches={} total_samples={}",
        result["preparation_ms_median"].as_f64().unwrap_or(f64::NAN),
        result["steady_sampling_ms_median"]
            .as_f64()
            .unwrap_or(f64::NAN),
        result["stateless_sampling_ms_median"]
            .as_f64()
            .unwrap_or(f64::NAN),
        mismatches,
        result["samples_resolved_total"],
    );
    println!("{result}");
}
