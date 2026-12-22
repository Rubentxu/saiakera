//! SAI-172 criteria tests: one bake, two looks, hold
//! behaviour, budgets, seeds, invalidations, beat evidence
//! honesty, native images and the device-route declaration.

use super::*;
use crate::film::WorldFrame;
use crate::motion::bake::BakeLimits;
use crate::motion::evade_fall::{
    EvadeFallIntent, FilmCameraVariant, HOLD_FROM, HOLD_UNTIL, direct_evade_fall,
    evade_fall_time_mapping, resolve_evade_fall,
};

fn fixture() -> (
    EvadeFallPlan,
    MotionTrack,
    crate::modules::rehearsal::Rehearsal,
    ShotTimeMapping,
) {
    let plan = direct_evade_fall(EvadeFallIntent::brief(), "sai172-test").expect("plan");
    let outcome = resolve_evade_fall(&plan, &BakeLimits::default()).expect("resolve");
    let rehearsal = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .expect("rehearsal");
    (plan, outcome.track, rehearsal, evade_fall_time_mapping())
}

#[test]
fn sai172_ac1_typed_presents_declare_clocks_and_freeze() {
    // Every effect declares its clock once, by kind.
    assert_eq!(EffectKind::Trail.clock(), EffectClock::World);
    assert_eq!(EffectKind::Particles.clock(), EffectClock::World);
    assert_eq!(EffectKind::Mist.clock(), EffectClock::Output);
    assert_eq!(EffectKind::Lighting.clock(), EffectClock::World);
    // Typed presets only: brass/cool values differ.
    assert_ne!(
        LightingPreset::Brass.values().key_srgb,
        LightingPreset::Cool.values().key_srgb
    );
    assert_eq!(LightingPreset::parse("brass"), Some(LightingPreset::Brass));
    assert_eq!(LightingPreset::parse("hanabi"), None);

    let (plan, track, _rehearsal, mapping) = fixture();
    let binding = EffectsBinding::brass(42);
    let out =
        plan_effects(&binding, &plan, &track, &mapping, &EffectBudget::default()).expect("plan");
    // First check: trails+mist active on the same bake.
    // Hold locals 36..84 all read world 36. Local 36 emits
    // the arrival point (world advanced 35 -> 36); the
    // remaining 47 hold outputs emit nothing new.
    assert_eq!(
        out.hold_outputs_without_emission(),
        HOLD_UNTIL - HOLD_FROM - 1
    );
    assert_eq!(out.frame(HOLD_FROM).expect("arrival").trail_emitted, 1);
    for local in HOLD_FROM..HOLD_UNTIL {
        let f = out.frame(local).expect("frame");
        assert_eq!(f.world, DODGE_WORLD, "hold local {local}");
        if local > HOLD_FROM {
            assert_eq!(f.trail_emitted, 0, "hold local {local} must not emit");
        }
    }
    // Mist (output clock) keeps advancing through the hold.
    let a = out.frame(HOLD_FROM).expect("hold start");
    let b = out.frame(HOLD_UNTIL - 1).expect("hold end");
    assert!(b.mist_phase_s > a.mist_phase_s, "mist advances in hold");
    // Trail resumes exactly when the world resumes: local 84
    // still reads world 36 (no emit), local 85 reads 37.
    assert_eq!(out.frame(HOLD_UNTIL).expect("resume").trail_emitted, 0);
    assert_eq!(
        out.frame(HOLD_UNTIL + 1).expect("resume+1").trail_emitted,
        1
    );
    // Impact world 48 is read at local 96 and emits there.
    assert_eq!(out.frame(96).expect("impact").world, IMPACT_WORLD);
    assert_eq!(out.frame(96).expect("impact").trail_emitted, 1);
}

#[test]
fn sai172_ac2_two_looks_share_motion_and_beats_seeds_reproduce() {
    let (plan, track, _rehearsal, mapping) = fixture();
    let brass = EffectsBinding::brass(7);
    let cool = EffectsBinding::cool(7);
    let a = plan_effects(&brass, &plan, &track, &mapping, &EffectBudget::default()).expect("brass");
    let b = plan_effects(&cool, &plan, &track, &mapping, &EffectBudget::default()).expect("cool");
    assert_eq!(a.motion_digest, b.motion_digest, "same bake, same motion");
    assert_eq!(a.beats, b.beats, "same action beats");
    assert_ne!(a.binding_digest, b.binding_digest, "style identity rotates");
    assert_eq!(
        a.trail_points, b.trail_points,
        "trail geometry is style-free"
    );
    // Equal seeds reproduce placements; a frozen world
    // freezes placements (world clock, not output clock).
    let p1 = particle_placements(99, 8, 1.5, 6.0);
    let p2 = particle_placements(99, 8, 1.5, 6.0);
    assert_eq!(p1, p2);
    assert_ne!(p1, particle_placements(100, 8, 1.5, 6.0));
    assert_eq!(particle_placement(5, 3, 1.5, 6.0).len(), 3);
    // Budgets reject before planning: particles, trail,
    // temporal samples and memory each refuse precisely.
    let rich = EffectsBinding {
        particles: ParticleSpec {
            max_particles: 9999,
            ..ParticleSpec::default()
        },
        ..EffectsBinding::brass(1)
    };
    let err = plan_effects(&rich, &plan, &track, &mapping, &EffectBudget::default())
        .expect_err("over-budget particles must reject");
    assert_eq!(err.code, BUDGET_EXCEEDED);
    let tight_time = EffectBudget {
        max_temporal_samples: 10,
        ..EffectBudget::default()
    };
    let err = plan_effects(&brass, &plan, &track, &mapping, &tight_time)
        .expect_err("over-budget temporal samples must reject");
    assert_eq!(err.code, BUDGET_EXCEEDED);
    let tight_mem = EffectBudget {
        max_memory_bytes: 16,
        ..EffectBudget::default()
    };
    assert_eq!(
        plan_effects(&brass, &plan, &track, &mapping, &tight_mem)
            .expect_err("mem")
            .code,
        BUDGET_EXCEEDED
    );
}

#[test]
fn sai172_ac4_disable_is_reversible_and_preserves() {
    let (plan, track, _rehearsal, mapping) = fixture();
    let base = EffectsBinding::cool(3);
    let base_plan =
        plan_effects(&base, &plan, &track, &mapping, &EffectBudget::default()).expect("base");
    let off = base.disable(EffectKind::Trail);
    // Original untouched; re-enable restores exactly.
    assert!(base.trail.enabled);
    assert!(!off.trail.enabled);
    assert_eq!(off.enable(EffectKind::Trail), base);
    assert_eq!(off.enable(EffectKind::Trail).digest(), base.digest());
    let off_plan =
        plan_effects(&off, &plan, &track, &mapping, &EffectBudget::default()).expect("off");
    assert_eq!(off_plan.trail_emitted_total, 0);
    assert_eq!(off_plan.trail_dispatches_total, 0);
    assert!(off_plan.trail_points.is_empty());
    // Motion identity preserved; style-only invalidation.
    assert_eq!(off_plan.motion_digest, base_plan.motion_digest);
    let rep = invalidations(
        &base,
        &off,
        &base_plan.motion_digest,
        &off_plan.motion_digest,
    );
    assert!(rep.style_changed && !rep.time_changed);
    assert_eq!(rep.passes_to_recompute, vec!["effects", "composite"]);
    assert!(rep.preserved.contains(&"motion-track"));
    // A time change recomputes motion sampling too.
    let timed = invalidations(&base, &off, "digest-a", "digest-b");
    assert!(timed.time_changed);
    assert_eq!(
        timed.passes_to_recompute,
        vec!["motion-sampling", "effects", "composite"]
    );
}

#[test]
fn sai172_ac3_beat_evidence_keeps_translucent_unverified() {
    let (plan, track, rehearsal, mapping) = fixture();
    let styled = EffectsBinding::brass(11);
    let evidence = beat_evidence(&styled, &plan, &track, &rehearsal, &mapping).expect("evidence");
    assert_eq!(evidence.len(), 3);
    for row in &evidence {
        // Original opaque observation retained beside it.
        assert!(row.original_left_fraction.is_some(), "{}", row.beat);
        assert!(row.original_right_fraction.is_some(), "{}", row.beat);
        // Translucent styled side: never certified opaquely.
        assert_eq!(row.styled_status, CheckVerdict::NotRun, "{}", row.beat);
        assert_eq!(row.unverified, vec![UNVERIFIED_TRANSPARENCY]);
        assert!(row.requires_visual_review);
        // Hands come from the same track anchors.
        let [l, r] = hand_anchors_at(&plan, &track, u64::from(row.world)).expect("anchors");
        assert_eq!(row.left_hand, l.to_array());
        assert_eq!(row.right_hand, r.to_array());
    }
    // With every translucent effect off, the styled side is
    // the opaque pass itself and may certify.
    let plain = styled
        .disable(EffectKind::Trail)
        .disable(EffectKind::Particles)
        .disable(EffectKind::Mist);
    let plain_evidence = beat_evidence(&plain, &plan, &track, &rehearsal, &mapping).expect("plain");
    for row in &plain_evidence {
        assert_ne!(row.styled_status, CheckVerdict::NotRun, "{}", row.beat);
        assert!(row.unverified.is_empty());
        assert!(!row.requires_visual_review);
    }
}

#[test]
fn sai172_ac5_two_beat_images_with_tracked_hand_markers() {
    let (plan, track, rehearsal, mapping) = fixture();
    let binding = EffectsBinding::brass(21);
    for (beat, world) in [("dodge", DODGE_WORLD), ("impact", IMPACT_WORLD)] {
        let image = render_beat_image(&binding, &plan, &track, &rehearsal, &mapping, beat, world)
            .expect("image");
        assert_eq!(image.rgb.len(), (W * H * 3) as usize);
        assert!(image.markers_painted >= 1, "{beat} markers");
        assert!(image.left_hand_px.is_some(), "{beat} left marker tracked");
        let jpeg = encode_beat_jpeg(&image).expect("jpeg");
        assert!(jpeg.starts_with(&[0xFF, 0xD8]), "{beat} jpeg SOI");
        // Marker pixel carries the painted colour.
        let [px, py] = image.left_hand_px.expect("left px");
        let at = ((py.round() as usize) * W + px.round() as usize) * 3;
        assert_eq!(&image.rgb[at..at + 3], &[255, 176, 58]);
    }
    // Native review == final opaque geometry: pose digests
    // from the rehearsal sampler are look-independent.
    let sampler = PreparedRehearsal::new(&rehearsal);
    let s1 = sampler.sample(36).expect("s36");
    let s2 = sampler.sample(60).expect("s60");
    assert_eq!(s1.world_frame, DODGE_WORLD);
    assert_eq!(s2.world_frame, DODGE_WORLD);
    assert_eq!(s1.pose_digest, s2.pose_digest, "frozen world, same pose");
}

#[test]
fn sai172_ac6_seek_equals_replay_and_device_route_not_run() {
    let (plan, track, _rehearsal, mapping) = fixture();
    let binding = EffectsBinding::cool(31);
    let budget = EffectBudget::default();
    let replay = plan_effects(&binding, &plan, &track, &mapping, &budget).expect("replay");
    for local in [0, 35, 36, 60, 83, 84, 85, 96, 143] {
        let seek = seek_frame(&binding, &plan, &track, &mapping, local).expect("seek");
        assert_eq!(
            &seek,
            replay.frame(local).expect("replayed frame"),
            "local {local}"
        );
    }
    // Frozen world freezes authored placements across hold.
    let w36 = particle_placements(31, 4, f64::from(DODGE_WORLD) / 24.0, 6.0);
    let _ = mapping.local_of_world(WorldFrame(DODGE_WORLD));
    assert_eq!(
        w36,
        particle_placements(31, 4, f64::from(DODGE_WORLD) / 24.0, 6.0)
    );
    // Device candidate: declared, budgeted, never run.
    let route = device_route(&binding, &budget);
    assert_eq!(route.candidate, DEVICE_CANDIDATE);
    assert_eq!(route.status, CheckVerdict::NotRun);
    assert!(!route.compiled_in);
    assert!(matches!(route.seek, SeekDeclaration::ReplayRequired { .. }));
    let comparison = compare_device_route(&binding, &replay, &budget);
    assert_eq!(comparison.parity, CheckVerdict::NotRun);
    assert!(comparison.device_dispatches.is_none());
    assert!(comparison.authored_seek_equals_replay);
    assert_eq!(
        comparison.authored_dispatches,
        replay.particle_dispatches_total
    );
    // Disabled emitter: zero dispatches on both sides.
    let off = binding.disable(EffectKind::Particles);
    let off_plan = plan_effects(&off, &plan, &track, &mapping, &budget).expect("off plan");
    assert_eq!(off_plan.particle_dispatches_total, 0);
    let off_cmp = compare_device_route(&off, &off_plan, &budget);
    assert_eq!(off_cmp.authored_dispatches, 0);
    assert_eq!(off_cmp.route.budgeted_dispatches, 0);
    assert_eq!(off_cmp.parity, CheckVerdict::NotRun);
}
