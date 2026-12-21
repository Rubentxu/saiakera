//! SAI-150 offline runnable example: expand the compact orrery
//! recipe (seed, style, freeze) into the editable native shot
//! and report the reference counts without drawing anything.
//!
//! ```text
//! cargo run --release --locked --example sai150_orrery
//! cargo run --release --locked --example sai150_orrery -- \
//!     --write-doc tests/fixtures/sai150/orrery-expanded.json \
//!     --write-descriptor tests/fixtures/sai150/orrery-descriptor.json
//! ```
//!
//! The summary line is the AC1 evidence: 84 outputs, 48
//! distinct world samples, 37 distinct camera eyes over
//! [24, 61). The `--write-*` forms regenerate the committed
//! fixtures deterministically (equal inputs, equal bytes).

use saiakera::film::FrameInterval;
use saiakera::modules::rehearsal::PreparedRehearsal;
use saiakera::procedural::{OrreryParams, ParameterValues, orrery_descriptor};
use saiakera::render::Appearance;
use std::collections::BTreeSet;
use std::process::ExitCode;

fn write_json(path: &str, value: &serde_json::Value) -> Result<(), Box<dyn std::error::Error>> {
    let text = serde_json::to_string_pretty(value)?;
    std::fs::write(path, format!("{text}\n"))?;
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut write_doc: Option<String> = None;
    let mut write_descriptor: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--write-doc" if i + 1 < args.len() => {
                write_doc = Some(args[i + 1].clone());
                i += 2;
            }
            "--write-descriptor" if i + 1 < args.len() => {
                write_descriptor = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("sai150_orrery: unknown or incomplete argument `{other}`");
                eprintln!("usage: sai150_orrery [--write-doc PATH] [--write-descriptor PATH]");
                return ExitCode::from(2);
            }
        }
    }

    let resolved = match OrreryParams::resolve(&ParameterValues::new()) {
        Ok(resolved) => resolved,
        Err(error) => {
            eprintln!("sai150_orrery: {error}");
            return ExitCode::FAILURE;
        }
    };
    let plan = match resolved.expand(7) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("sai150_orrery: {error}");
            return ExitCode::FAILURE;
        }
    };

    let sampler = PreparedRehearsal::new(&plan.document);
    let all = sampler
        .sample_range(
            FrameInterval { start: 0, end: 84 },
            None,
            &Appearance::no_effects(),
        )
        .expect("the expanded shot samples");
    let worlds: BTreeSet<u32> = all.iter().map(|sample| sample.world_frame).collect();
    let hold = sampler
        .sample_range(
            FrameInterval { start: 24, end: 61 },
            None,
            &Appearance::no_effects(),
        )
        .expect("the hold window samples");
    let eyes: BTreeSet<(u32, u32, u32)> = hold
        .iter()
        .map(|sample| {
            (
                sample.camera.eye.x.to_bits(),
                sample.camera.eye.y.to_bits(),
                sample.camera.eye.z.to_bits(),
            )
        })
        .collect();

    println!(
        "orrery seed={} outputs={} distinct_worlds={} distinct_eyes_24_61={} fingerprint={}",
        plan.seed,
        all.len(),
        worlds.len(),
        eyes.len(),
        &plan.asset_fingerprint[..12.min(plan.asset_fingerprint.len())]
    );

    if let Some(path) = &write_doc {
        match serde_json::to_value(&plan.document)
            .map_err(|e| e.to_string())
            .and_then(|value| write_json(path, &value).map_err(|e| e.to_string()))
        {
            Ok(()) => println!("wrote {path}"),
            Err(error) => {
                eprintln!("sai150_orrery: cannot write {path}: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    if let Some(path) = &write_descriptor {
        match serde_json::to_value(orrery_descriptor())
            .map_err(|e| e.to_string())
            .and_then(|value| write_json(path, &value).map_err(|e| e.to_string()))
        {
            Ok(()) => println!("wrote {path}"),
            Err(error) => {
                eprintln!("sai150_orrery: cannot write {path}: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
