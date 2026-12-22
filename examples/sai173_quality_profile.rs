//! SAI-173 executable example: measure the portable CPU
//! quality profile over the declared 256-instance gallery
//! workload and print JSONL evidence rows (spec, measurement,
//! unsupported registry, summary).
//!
//! Run with:
//! `cargo run --release --locked --example sai173_quality_profile`
//! Optional declared overrides: `SAI173_SAMPLES`, `SAI173_WARMUP`
//! (the effective spec digest is printed, so overrides never
//! masquerade as the acceptance spec).
//!
//! The Bevy GPU 3D half of the comparison lives in the spike
//! (`spike/src/profile.rs`); this example is the portable-only
//! run and says so in its `not_run` rows. A timing here grants
//! no publication authority and no universal speed claim.

use saiakera::quality_profile::{ProfileSpec, measure_portable, unsupported_cases};

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
}

fn spec_from_env() -> ProfileSpec {
    let mut spec = ProfileSpec::gallery_256();
    if let Ok(v) = std::env::var("SAI173_SAMPLES")
        && let Ok(n) = v.parse::<u32>()
    {
        spec.samples = n;
    }
    if let Ok(v) = std::env::var("SAI173_WARMUP")
        && let Ok(n) = v.parse::<u32>()
    {
        spec.warmup = n;
    }
    spec
}

fn main() {
    let t0 = std::time::Instant::now();
    let spec = spec_from_env();
    if let Err(e) = spec.validate() {
        println!(
            "{{\"row\":\"limitation\",\"kind\":\"{}\",\"status\":\"unsupported\",\"detail\":\"{}\"}}",
            e.code,
            esc(&e.message)
        );
        std::process::exit(2);
    }
    println!(
        "{{\"row\":\"spec\",\"spec_digest\":\"{}\",\"width\":{},\"height\":{},\"instances\":{},\"seed\":{},\"radius_m\":{},\"warmup\":{},\"samples\":{},\"encoder\":\"{}\",\"crf\":{}}}",
        spec.digest(),
        spec.width,
        spec.height,
        spec.instances,
        spec.seed,
        spec.radius_m,
        spec.warmup,
        spec.samples,
        esc(&spec.encoder),
        spec.crf
    );
    match measure_portable(&spec) {
        Ok(run) => {
            let m = &run.measurement;
            let body = serde_json::to_string(m).expect("measurement serializes");
            println!("{{\"row\":\"measurement\",\"measurement\":{body}}}");
            for case in unsupported_cases() {
                let body = serde_json::to_string(&case).expect("case serializes");
                println!("{{\"row\":\"unsupported\",\"case\":{body}}}");
            }
            println!(
                "{{\"row\":\"summary\",\"mode\":\"portable-cpu\",\"status\":\"pass\",\"duration_ms\":{:.1},\"render_p50_ms\":{},\"render_p95_ms\":{},\"total_p50_ms\":{},\"total_p95_ms\":{},\"ram_peak_kib\":{},\"framing_passed\":{},\"stable\":{}}}",
                t0.elapsed().as_secs_f64() * 1000.0,
                m.summary
                    .render
                    .p50_ms
                    .map_or("null".into(), |v| format!("{v:.3}")),
                m.summary
                    .render
                    .p95_ms
                    .map_or("null".into(), |v| format!("{v:.3}")),
                m.summary
                    .total
                    .p50_ms
                    .map_or("null".into(), |v| format!("{v:.3}")),
                m.summary
                    .total
                    .p95_ms
                    .map_or("null".into(), |v| format!("{v:.3}")),
                m.memory
                    .ram_peak_kib
                    .map_or("null".into(), |v| v.to_string()),
                m.framing.as_ref().is_some_and(|f| f.passed),
                m.stability.as_ref().is_some_and(|s| s.stable)
            );
        }
        Err(e) => {
            println!(
                "{{\"row\":\"failure\",\"kind\":\"{}\",\"detail\":\"{}\"}}",
                e.code,
                esc(&e.message)
            );
            std::process::exit(2);
        }
    }
}
