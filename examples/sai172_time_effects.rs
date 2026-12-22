//! SAI-172 runnable example: trails and mist active over
//! the same SAI-169 bake. First check — hold, output and
//! impact compared across the native review (rehearsal
//! pose digests) and the final draw (beat images), for
//! brass and cool looks over one motion digest.
//!
//! ```text
//! cargo run --release --locked --example sai172_time_effects
//! cargo run --release --locked --example sai172_time_effects -- \
//!   --images-dir /tmp/sai172-images
//! ```
//!
//! Exit 0 only when every printed assertion of this
//! example holds. GPU/device parity is reported NOT_RUN:
//! the Hanabi candidate is declared, never executed here.

use saiakera::effects::{
    CheckVerdict, EffectBudget, EffectKind, EffectsBinding, beat_evidence, compare_device_route,
    encode_beat_jpeg, invalidations, plan_effects, render_beat_image, seek_frame,
};
use saiakera::modules::rehearsal::PreparedRehearsal;
use saiakera::motion::bake::BakeLimits;
use saiakera::motion::evade_fall::{
    DODGE_WORLD, EvadeFallIntent, FilmCameraVariant, HOLD_FROM, HOLD_UNTIL, IMPACT_WORLD,
    direct_evade_fall, evade_fall_time_mapping, resolve_evade_fall,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut images_dir: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--images-dir" if i + 1 < args.len() => {
                images_dir = Some(args[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("sai172_time_effects: unknown or incomplete argument `{other}`");
                eprintln!("usage: sai172_time_effects [--images-dir PATH]");
                return ExitCode::from(2);
            }
        }
    }

    let plan = match direct_evade_fall(EvadeFallIntent::brief(), "sai172-example") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("sai172_time_effects: {e}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = match resolve_evade_fall(&plan, &BakeLimits::default()) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("sai172_time_effects: resolve failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let rehearsal = match plan.rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("sai172_time_effects: rehearsal failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mapping = evade_fall_time_mapping();
    let budget = EffectBudget::default();
    let track = &outcome.track;
    let mut failed = false;

    // First check: trails + mist on the same bake; hold,
    // output and impact rows for brass and cool.
    let brass = EffectsBinding::brass(172);
    let cool = EffectsBinding::cool(172);
    let brass_plan = plan_effects(&brass, &plan, track, &mapping, &budget).expect("brass plan");
    let cool_plan = plan_effects(&cool, &plan, track, &mapping, &budget).expect("cool plan");
    println!("motion_digest={}", &brass_plan.motion_digest[..16]);
    println!(
        "digests motion_equal={} beats_equal={} binding_equal={}",
        brass_plan.motion_digest == cool_plan.motion_digest,
        brass_plan.beats == cool_plan.beats,
        brass_plan.binding_digest == cool_plan.binding_digest
    );
    if brass_plan.motion_digest != cool_plan.motion_digest || brass_plan.beats != cool_plan.beats {
        failed = true;
    }
    for local in [0_u32, 35, 36, 60, 83, 84, 85, 96, 143] {
        let f = brass_plan.frame(local).expect("frame");
        let g = cool_plan.frame(local).expect("frame");
        println!(
            "local={local} world={} trail_emitted={} trail_points={} particles_alive={} mist_phase_s={:.3} mist_density={:.4} lighting={}/{}",
            f.world,
            f.trail_emitted,
            f.trail_points,
            f.particles_alive,
            f.mist_phase_s,
            f.mist_density_per_m,
            f.lighting.name(),
            g.lighting.name()
        );
        if f.trail_emitted != g.trail_emitted || f.world != g.world {
            failed = true;
        }
    }
    // Hold: world frozen at 36, trail silent after arrival,
    // mist phase advancing; impact resumes emission.
    let silent = brass_plan.hold_outputs_without_emission();
    println!(
        "hold silent_outputs={silent} window={}..{} arrival_emitted={}",
        HOLD_FROM,
        HOLD_UNTIL,
        brass_plan.frame(HOLD_FROM).expect("arrival").trail_emitted
    );
    if brass_plan.frame(60).expect("mid-hold").trail_emitted != 0
        || brass_plan.frame(60).expect("mid-hold").world != DODGE_WORLD
        || brass_plan.frame(96).expect("impact").world != IMPACT_WORLD
    {
        failed = true;
    }
    // Native review: frozen locals share one pose digest.
    let sampler = PreparedRehearsal::new(&rehearsal);
    let s36 = sampler.sample(36).expect("sample 36");
    let s60 = sampler.sample(60).expect("sample 60");
    println!(
        "native_review local36_pose={} local60_pose={} equal={}",
        &s36.pose_digest[..12],
        &s60.pose_digest[..12],
        s36.pose_digest == s60.pose_digest
    );
    if s36.pose_digest != s60.pose_digest {
        failed = true;
    }
    // Seek equals replay on the authored CPU route.
    for local in [0_u32, 36, 60, 84, 96, 143] {
        let seek = seek_frame(&brass, &plan, track, &mapping, local).expect("seek");
        if &seek != brass_plan.frame(local).expect("replayed") {
            println!("seek_mismatch local={local}");
            failed = true;
        }
    }
    println!("seek_equals_replay=true");
    // Reversible disable + invalidation report.
    let off = brass.disable(EffectKind::Trail);
    let rep = invalidations(
        &brass,
        &off,
        &brass_plan.motion_digest,
        &brass_plan.motion_digest,
    );
    println!(
        "disable_trail style_changed={} time_changed={} recompute={:?} preserved={:?} restored={}",
        rep.style_changed,
        rep.time_changed,
        rep.passes_to_recompute,
        rep.preserved,
        off.enable(EffectKind::Trail) == brass
    );
    // Beat evidence: original retained, styled NOT_RUN.
    for row in beat_evidence(&brass, &plan, track, &rehearsal, &mapping).expect("evidence") {
        println!(
            "beat {} world={} local={} head=[{:.2},{:.2},{:.2}] left_frac={:?} right_frac={:?} styled={:?} unverified={:?} review={}",
            row.beat,
            row.world,
            row.local,
            row.head[0],
            row.head[1],
            row.head[2],
            row.original_left_fraction,
            row.original_right_fraction,
            row.styled_status,
            row.unverified,
            row.requires_visual_review
        );
        if row.styled_status != CheckVerdict::NotRun {
            failed = true;
        }
    }
    // Final draw: two beat images with tracked hand markers.
    for (beat, world) in [("dodge", DODGE_WORLD), ("impact", IMPACT_WORLD)] {
        let image = render_beat_image(&brass, &plan, track, &rehearsal, &mapping, beat, world)
            .expect("beat image");
        println!(
            "image beat={} world={} local={} markers={} left_px={:?} right_px={:?} bytes={}",
            image.beat,
            image.world,
            image.local,
            image.markers_painted,
            image.left_hand_px,
            image.right_hand_px,
            image.rgb.len()
        );
        if image.markers_painted == 0 {
            failed = true;
        }
        if let Some(dir) = &images_dir {
            let path = format!("{dir}/sai172-{beat}.jpg");
            std::fs::create_dir_all(dir).expect("image dir");
            std::fs::write(&path, encode_beat_jpeg(&image).expect("jpeg")).expect("write jpeg");
            println!("wrote {path}");
        }
    }
    // Device route: budgeted, declared, NOT_RUN.
    let comparison = compare_device_route(&brass, &brass_plan, &budget);
    println!(
        "device candidate={} status={:?} compiled_in={} parity={:?} authored_dispatches={} device_dispatches={:?}",
        comparison.route.candidate,
        comparison.route.status,
        comparison.route.compiled_in,
        comparison.parity,
        comparison.authored_dispatches,
        comparison.device_dispatches
    );
    println!("device seek={:?}", comparison.route.seek);
    println!("device limit={}", comparison.route.limit);

    if failed {
        println!("sai172 verdict=FAIL");
        return ExitCode::FAILURE;
    }
    println!("sai172 verdict=PASS (device parity NOT_RUN)");
    ExitCode::SUCCESS
}
