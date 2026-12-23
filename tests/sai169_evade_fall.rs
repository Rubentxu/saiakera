//! SAI-169 acceptance by criterion (AC1–AC9). The fixture
//! declares its tolerances in the descriptor before any
//! measurement here; this file only measures.
//!
//! Mode honesty (AC4): without the `rapier-backend` feature
//! the outcome is the directed fallback, labelled as such,
//! and every constraint is asserted on it. With the feature
//! the outcome is simulated (one transfer). Revolute limits
//! are normalized to the template frame at the
//! recipe-to-physics boundary (SAI-207, `solver_rig` in the
//! module): the Rapier seam measures angles from the pose it
//! builds bodies at, so shifting each authored bound by the
//! template angle makes the solver enforce the rig's absolute
//! limits while evaluation reads the authored rest frame.
//! The joint-range sub-measure is asserted per joint on all
//! 96 samples against the original thresholds. Segment
//! stretch and drawn-box penetration transients in the
//! dynamic interval are reported localized (bone/body and
//! sample) in the same check's detail — a failure there is
//! precise evidence, never a bare expectation.

use glam::{Mat3, Quat, Vec3};
use saiakera::film::{FrameInterval, LocalFrame, WorldFrame};
use saiakera::modules::rehearsal::{EffectiveCamera, PreparedRehearsal, Rehearsal};
use saiakera::modules::{Assembly, draw_with_instance};
use saiakera::motion::bake::{BakeLimits, DirectedBakeRequest, MotionTrackStore, TrackSourceKind};
use saiakera::motion::contact::{
    Collider, ContactCheckStatus, ContactClock, ContactExpectation, ContactFrame,
    check_contact_interval,
};
use saiakera::motion::evade_fall::{
    ACTOR_HEIGHT_M, CheckStatus, ConstraintId, EvadeFallIntent, EvadeFallPlan, FilmCameraVariant,
    PlanarSupport, anchor_reading, direct_evade_fall, evade_fall_descriptor, evaluate_evade_fall,
    hand_anchors_at, resolve_evade_fall, verify_replay, world_of_local,
};
#[cfg(not(feature = "rapier-backend"))]
use saiakera::motion::physics::BACKEND_DISABLED;
use saiakera::render::Appearance;
use saiakera::scene::Meter as ContactMeter;

fn brief_plan() -> EvadeFallPlan {
    direct_evade_fall(EvadeFallIntent::brief(), "sai169-test").unwrap()
}

fn resolve_brief() -> (
    EvadeFallPlan,
    saiakera::motion::evade_fall::EvadeFallOutcome,
) {
    let plan = brief_plan();
    let outcome = resolve_evade_fall(&plan, &BakeLimits::default()).unwrap();
    (plan, outcome)
}

fn evaluate_brief(
    plan: &EvadeFallPlan,
    outcome: &saiakera::motion::evade_fall::EvadeFallOutcome,
) -> saiakera::motion::evade_fall::EvadeFallEvaluation {
    let rehearsal = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    evaluate_evade_fall(plan, outcome, &rehearsal).unwrap()
}

/// AC1: brief call expands to the typed descriptor (mirrored
/// by tests/fixtures/sai169/descriptor.json) and the
/// standard-action clip file carries the same authored clip.
#[test]
fn sai169_ac1_brief_descriptor_and_standard_clip() {
    let descriptor = evade_fall_descriptor();
    let fixture: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/fixtures/sai169/descriptor.json").unwrap(),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&serde_json::to_string(&descriptor).unwrap())
            .unwrap(),
        fixture,
        "descriptor JSON mirror (string round-trip normalizes f32->f64)"
    );
    assert_eq!(descriptor.recipe, "evade-and-fall");
    assert_eq!(descriptor.root, "rooftop");
    assert_eq!(descriptor.environment, "urban-rooftop");
    assert_eq!(descriptor.actor, "Lur");
    assert_eq!(descriptor.camera, "bullet-time");
    assert_eq!(descriptor.look, "wet-night");
    assert_eq!(descriptor.fps, 24);
    assert_eq!(descriptor.local_frames, 144);
    assert_eq!(descriptor.world_frames, 96);
    assert_eq!(descriptor.hold.from, 36);
    assert_eq!(descriptor.hold.until, 84);
    assert_eq!(
        descriptor.constraints,
        [
            "continuous-camera",
            "natural-body-motion",
            "visible-hands",
            "grounded-feet",
            "remain-grounded"
        ]
    );
    // Tolerances are declared data, present before evaluation.
    assert!(descriptor.tolerances.support_gap_m > 0.0);
    assert!(descriptor.tolerances.penetration_m > 0.0);
    assert!(descriptor.tolerances.hand_visible_fraction_min > 0.0);

    let plan = brief_plan();
    let file = std::fs::read_to_string("standard/actions/evade-and-fall.json").unwrap();
    let parsed = saiakera::motion::clip::ClipDef::parse(file.as_bytes()).unwrap();
    assert_eq!(parsed, plan.directed_clip().unwrap());
    // Native timing and identities: 95 steps at 24 fps, the
    // existing humanoid bone/joint names in declaration order.
    let request = plan.directed_request().unwrap();
    assert_eq!(request.steps, 95);
    assert!((request.dt_secs - 1.0 / 24.0).abs() < 1e-9);
    assert_eq!(
        descriptor.rig_bones,
        [
            "pelvis", "torso", "thigh-l", "shin-l", "foot-l", "thigh-r", "shin-r", "foot-r",
            "upper-l", "fore-l", "upper-r", "fore-r"
        ]
    );
}

/// AC4 (feature-off lane): the missing solver is exposed and
/// the directed fallback is never labelled a simulation.
#[cfg(not(feature = "rapier-backend"))]
#[test]
fn sai169_ac4_solver_absent_is_explicit_directed_fallback() {
    let (_plan, outcome) = resolve_brief();
    assert!(!outcome.is_simulation());
    let saiakera::motion::evade_fall::EvadeFallSource::DirectedFallback {
        missing_capability,
        solver_feature,
    } = &outcome.source
    else {
        panic!("expected directed fallback, got {:?}", outcome.source)
    };
    assert_eq!(missing_capability, BACKEND_DISABLED);
    assert_eq!(*solver_feature, "rapier-backend");
    let header = outcome.track.header();
    assert_eq!(header.source_kind, TrackSourceKind::Directed);
    assert_eq!(header.solver_version, "saiakera-clip-fk-v1");
    assert_ne!(
        header.solver_version,
        saiakera::motion::bake::PHYSICS_SOLVER_VERSION
    );
    assert_eq!(outcome.track.sample_count(), 96);
    assert_eq!(outcome.steps_taken(), 95);
}

/// AC3/AC4 (Rapier lane): exactly one transfer at the impact
/// boundary, simulated source kind.
#[cfg(feature = "rapier-backend")]
#[test]
fn sai169_ac3_ac4_simulated_transfer_once() {
    let (plan, outcome) = resolve_brief();
    assert!(outcome.is_simulation());
    let saiakera::motion::evade_fall::EvadeFallSource::Simulated {
        boundary_sample,
        transitions,
    } = outcome.source
    else {
        panic!("expected simulated, got {:?}", outcome.source)
    };
    assert_eq!(transitions, 1);
    // Single bake per accepted take (SAI-207 AC3): the
    // directed interval plus the dynamic interval step the
    // track exactly once — 48 + 47 = 95 steps, no rebake.
    assert_eq!(outcome.steps_taken(), 95);
    assert_eq!(boundary_sample, u64::from(plan.intent.impact_world_frame));
    assert_eq!(outcome.track.header().source_kind, TrackSourceKind::Physics);
    let report = outcome.residual.as_ref().unwrap();
    assert_eq!(report.transitions.len(), 1);
    assert_eq!(
        report.transitions[0].boundary_sample,
        u64::from(plan.intent.impact_world_frame)
    );
    let tr = &report.transitions[0];
    assert!(
        tr.pose_error_m <= 1e-3 && tr.rotation_error_rad <= 1e-3,
        "held impact pose transfers exactly (pose {} m, rotation {} rad)",
        tr.pose_error_m,
        tr.rotation_error_rad
    );
}

/// AC2/AC8: the five constraints expanded over intervals,
/// judged against the descriptor's declared tolerances.
/// Beats are read at anticipation, dodge/hold, impact,
/// settle and rest; the last 12 world samples are settled
/// with no return to standing.
#[test]
fn sai169_ac2_ac8_five_constraints_and_beats() {
    let (plan, outcome) = resolve_brief();
    let ev = evaluate_brief(&plan, &outcome);
    let tol = plan.descriptor.tolerances;
    let ids: Vec<ConstraintId> = ev.checks.iter().map(|c| c.id).collect();
    assert_eq!(ids, ConstraintId::all());
    for check in &ev.checks {
        assert!(!check.evidence_scope.is_empty(), "{}", check.name);
    }
    assert_eq!(
        ev.check(ConstraintId::ContinuousCamera).unwrap().status,
        CheckStatus::Pass
    );
    assert_eq!(
        ev.check(ConstraintId::VisibleHands).unwrap().status,
        CheckStatus::Pass
    );
    assert_eq!(
        ev.check(ConstraintId::GroundedFeet).unwrap().status,
        CheckStatus::Pass
    );
    assert_eq!(
        ev.check(ConstraintId::RemainGrounded).unwrap().status,
        CheckStatus::Pass
    );
    let natural = ev.check(ConstraintId::NaturalBodyMotion).unwrap();
    assert!(
        natural.human_review_required,
        "perceived naturalness stays human review, never inferred from limits"
    );
    #[cfg(not(feature = "rapier-backend"))]
    assert_eq!(natural.status, CheckStatus::Pass, "{}", natural.detail);
    #[cfg(feature = "rapier-backend")]
    {
        // SAI-207: joint limits now pass the original
        // thresholds on the simulated take — worst excess
        // 0.0018 rad at waist sample 66 (90.1 deg vs authored
        // [-90, 90]), knees peak 150.06 deg against the 150 deg
        // authored bound, all inside the declared 0.01 rad
        // tolerance. The check still fails overall, precisely
        // localized to the two dynamic-interval transients:
        // segment stretch at foot-l sample 59 (3.08e-2 m vs tol
        // 1e-3) and drawn-box penetration at fore-r sample 85
        // (0.2101 m vs tol 0.01). No threshold was relaxed.
        assert_eq!(ev.transfers, 1);
        assert!(
            ev.max_joint_excess_rad <= tol.joint_limit_tolerance_rad,
            "joint excess {} rad (tol {})",
            ev.max_joint_excess_rad,
            tol.joint_limit_tolerance_rad
        );
        assert!(
            ev.max_pose_step_m <= tol.pose_step_m,
            "pose step {} (tol {})",
            ev.max_pose_step_m,
            tol.pose_step_m
        );
        assert_eq!(natural.status, CheckStatus::Fail, "{}", natural.detail);
        assert!(
            natural.detail.contains("worst joint-limit excess at"),
            "{}",
            natural.detail
        );
        assert!(
            natural.detail.contains("worst segment foot-"),
            "{}",
            natural.detail
        );
        assert!(natural.detail.contains("sample 59"), "{}", natural.detail);
        assert!(
            natural.detail.contains("worst penetration fore-r"),
            "{}",
            natural.detail
        );
        assert!(
            ev.max_segment_error_m > tol.segment_error_m && ev.max_segment_error_m < 0.05,
            "segment {} m in localized fail band",
            ev.max_segment_error_m
        );
        assert!(
            ev.max_penetration_m > tol.penetration_m && ev.max_penetration_m < 0.25,
            "penetration {} m in localized fail band",
            ev.max_penetration_m
        );
    }
    // SAI-168 grounded intervals [0, impact) passed for both feet.
    assert_eq!(ev.contact_reports.len(), 2);
    for report in &ev.contact_reports {
        assert_eq!(report.status, ContactCheckStatus::Passed, "{report:?}");
        assert_eq!(report.expectation.start_seconds, 0.0);
        assert!((report.expectation.end_seconds - 2.0).abs() < 1e-6);
    }
    // Beats: feet supported (clearance within gap, no
    // penetration) at anticipation and dodge; pelvis low and
    // still at rest.
    let by_world = |w: u32| ev.beats.iter().find(|b| b.world == w).unwrap();
    for w in [0, 12, 36, 48] {
        let b = by_world(w);
        assert!(
            b.foot_l_clearance_m >= -tol.penetration_m,
            "world {w}: {:?}",
            b.foot_l_clearance_m
        );
        assert!(b.foot_r_clearance_m >= -tol.penetration_m, "world {w}");
        assert!(
            b.foot_l_clearance_m <= tol.support_gap_m + 0.001,
            "world {w}: {}",
            b.foot_l_clearance_m
        );
        assert!(
            b.segment_error_m <= tol.segment_error_m || ev.source.is_simulation(),
            "world {w} segment {} (directed must be exact)",
            b.segment_error_m
        );
    }
    assert!(
        (by_world(36).waist_deg - 42.0).abs() < 1.0,
        "dodge waist {}",
        by_world(36).waist_deg
    );
    let rest = by_world(95);
    assert!(
        rest.pelvis[1] < 0.4,
        "rest pelvis height {}",
        rest.pelvis[1]
    );
    assert!(ev.last12_pelvis_drift_m <= tol.settle_drift_m);
    assert!(
        ev.final_max_speed_mps <= tol.settle_speed_mps,
        "final speed {} (tol {})",
        ev.final_max_speed_mps,
        tol.settle_speed_mps
    );
    // Hands, hips, spine at named beats are finite readings.
    for b in &ev.beats {
        assert!(b.left_hand.iter().all(|v| v.is_finite()));
        assert!(b.right_hand.iter().all(|v| v.is_finite()));
        assert!(b.pelvis.iter().all(|v| v.is_finite()));
    }
    // SAI-207 posture proof: per-joint ranges over all 96
    // samples of the settled trajectory, measured here from
    // stored affines against the authored rig limits (an
    // independent replication of the evaluator's frame).
    // Simulated-lane measured ranges (deg): waist
    // [-5.0, 90.1], knee-l/r [30.3, 150.1], ankle-l
    // [-30.1, 9.2], ankle-r [-30.1, 10.6], elbow-l
    // [-40.0, -10.0], elbow-r [-50.0, -12.0].
    for joint in &plan.rig.joints {
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for idx in 0..96u64 {
            let frame = outcome.track.sample_exact(idx).unwrap();
            let p = frame.affine_of(joint.parent_bone.as_str()).unwrap().linear;
            let c = frame.affine_of(joint.child_bone.as_str()).unwrap().linear;
            let qp = Quat::from_mat3(&p).normalize();
            let qc = Quat::from_mat3(&c).normalize();
            let mut rel = qp.conjugate() * qc;
            if rel.w < 0.0 {
                rel = -rel;
            }
            match &joint.kind {
                saiakera::motion::rig::JointKind::Revolute { axis, min, max } => {
                    let a = Vec3::from_array(*axis).normalize();
                    let signed = 2.0 * (rel.xyz().dot(a)).atan2(rel.w);
                    lo = lo.min(signed.to_degrees());
                    hi = hi.max(signed.to_degrees());
                    assert!(
                        signed >= min.0 - tol.joint_limit_tolerance_rad
                            && signed <= max.0 + tol.joint_limit_tolerance_rad,
                        "{} sample {idx}: {:.2} deg outside [{:.1}, {:.1}] deg (tol {:.4} rad)",
                        joint.id.as_str(),
                        signed.to_degrees(),
                        min.0.to_degrees(),
                        max.0.to_degrees(),
                        tol.joint_limit_tolerance_rad
                    );
                }
                saiakera::motion::rig::JointKind::Spherical { swing_max, .. } => {
                    let total = 2.0 * rel.w.abs().min(1.0).acos();
                    assert!(
                        total <= swing_max.0 + tol.joint_limit_tolerance_rad,
                        "{} sample {idx}: swing {:.2} deg over {:.1}",
                        joint.id.as_str(),
                        total.to_degrees(),
                        swing_max.0.to_degrees()
                    );
                }
                _ => {}
            }
        }
        eprintln!(
            "joint {} range [{lo:.1}, {hi:.1}] deg",
            joint.id.as_str()
        );
    }
}

/// AC7: the 6 s / 24 fps clock — 144 pairs, 96 worlds, the
/// hold distinction, impact at world 48, settled 132–143,
/// overhead projectile and the second impact shown.
#[test]
fn sai169_ac7_clock_pairs_hold_impact_projectile() {
    assert_eq!(world_of_local(36), Some(36));
    assert_eq!(world_of_local(60), Some(36));
    assert_eq!(world_of_local(84), Some(36));
    assert_eq!(world_of_local(85), Some(37));
    assert_eq!(world_of_local(96), Some(48));
    assert_eq!(world_of_local(132), Some(84));
    assert_eq!(world_of_local(143), Some(95));
    let (plan, outcome) = resolve_brief();
    let ev = evaluate_brief(&plan, &outcome);
    assert_eq!(ev.time_pairs.len(), 144);
    assert_eq!(ev.distinct_worlds, 96);
    assert_eq!(ev.hold_local_frames, 48, "48-frame hold [36, 84)");
    assert_eq!(ev.first_resumed_local, 84, "first resumed-segment output");
    assert_eq!(ev.first_new_world_local, 85, "first new world sample");
    assert_eq!(
        ev.consecutive_dodge_readings, 49,
        "world 36 is read 49 consecutive times incl. the resumed output"
    );
    // Engine film mapping agrees with the pure clock.
    let rehearsal = plan
        .rehearsal(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let mapping = rehearsal.film.shots[0].time_mapping.as_ref().unwrap();
    for pair in &ev.time_pairs {
        assert_eq!(
            mapping.sampled_at(LocalFrame(pair.local)),
            Some(WorldFrame(pair.world))
        );
    }
    // Local 96 reads world 48: the impact beat.
    assert_eq!(world_of_local(96), Some(48));
    assert!(ev.beats.iter().any(|b| b.name == "impact" && b.world == 48));
    // Overhead projectile clears the ducked head at the dodge;
    // the striker touches the torso at the second impact.
    let tol = plan.descriptor.tolerances;
    let clearance = ev
        .projectile_head_gap_m
        .expect("projectile vs head at dodge");
    assert!(
        clearance > 0.1,
        "projectile clears overhead by {clearance} m"
    );
    let gap = ev.impact_gap_m.expect("striker vs torso at impact");
    assert!(
        gap <= tol.impact_gap_m,
        "striker gap {gap} beyond declared tol {}",
        tol.impact_gap_m
    );
    assert!(gap >= -0.02, "striker penetrates torso by {} m", -gap);
    // Settled range locals 132..143 read worlds 84..95.
    for local in 132..144u32 {
        assert_eq!(world_of_local(local), Some(local - 48));
    }
    let sampler = PreparedRehearsal::new(&rehearsal);
    let settled = sampler
        .sample_range(
            FrameInterval {
                start: 132,
                end: 144,
            },
            None,
            &Appearance::no_effects(),
        )
        .unwrap();
    assert_eq!(settled.len(), 12);
    for s in &settled {
        assert!((132..144).contains(&s.local_frame));
        assert!(s.transforms.contains_key("lur-pelvis"));
    }
}

/// AC3: camera-only edits take zero new physics steps (the
/// track input digest and the stored track object are
/// untouched across camera variants); changing the impact
/// rotates the digest and misses the store; repeated seeks
/// are order-independent.
#[test]
fn sai169_ac3_camera_only_zero_steps_impact_invalidates() {
    let limits = BakeLimits::default();
    let (plan, outcome) = resolve_brief();
    let mut store = MotionTrackStore::with_default_capacity();
    let stored_digest = store.insert(outcome.track.clone()).unwrap();
    let digest_before = outcome.track.input_digest().to_string();
    assert_eq!(stored_digest, digest_before);
    let steps_before = outcome.steps_taken();
    for variant in [
        FilmCameraVariant::BulletTimeOrbit,
        FilmCameraVariant::FixedFront,
        FilmCameraVariant::FixedSide,
    ] {
        let doc = plan.film_root(&outcome.track, variant).unwrap();
        assert_eq!(
            doc["scene"]["motion_track"]["header"]["input_digest"], digest_before,
            "camera variant {variant:?} must not rebake"
        );
    }
    let hit = store
        .get_by_input(&digest_before)
        .expect("track stored by input digest");
    assert_eq!(hit.header().steps_taken, steps_before);
    assert_eq!(
        hit.header().content_digest,
        outcome.track.header().content_digest
    );
    // Changing the impact invalidates the track identity.
    let mut intent52 = EvadeFallIntent::brief();
    intent52.impact_world_frame = 52;
    let plan52 = direct_evade_fall(intent52, "sai169-test").unwrap();
    let outcome52 = resolve_evade_fall(&plan52, &limits).unwrap();
    assert_ne!(outcome52.track.input_digest(), digest_before);
    assert!(
        store.get_by_input(outcome52.track.input_digest()).is_none(),
        "impact-changed bake must miss the old store entry"
    );
    // Repeated seeks: identical bodies out of order.
    let track = &outcome.track;
    let idx = [95u64, 0, 36, 60, 84, 36, 95];
    let mut first: std::collections::BTreeMap<u64, Vec<[f32; 3]>> = Default::default();
    for i in idx {
        let sample = track.sample_exact(i).unwrap();
        let positions: Vec<[f32; 3]> = sample.bodies.iter().map(|b| b.translation).collect();
        if let Some(prev) = first.get(&i) {
            assert_eq!(*prev, positions, "repeated seek {i} changed the pose");
        } else {
            first.insert(i, positions);
        }
    }
}

/// AC5: the validated track replays in the native actor
/// consumer at two camera angles with the same rigid part
/// ids, pivots and root motion; mismatched actor/rig/bake
/// are refused; skinning stays explicitly unsupported.
#[test]
fn sai169_ac5_native_replay_two_angles_and_refusals() {
    let (plan, outcome) = resolve_brief();
    let track = &outcome.track;
    let orbit = plan
        .rehearsal(track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let front = plan
        .rehearsal(track, FilmCameraVariant::FixedFront)
        .unwrap();
    let sampler_a = PreparedRehearsal::new(&orbit);
    let sampler_b = PreparedRehearsal::new(&front);
    for local in [0u32, 36, 60, 84, 96, 132, 143] {
        let a = sampler_a.sample(local).unwrap();
        let b = sampler_b.sample(local).unwrap();
        assert_eq!(
            a.pose_digest, b.pose_digest,
            "local {local}: same pose, different camera"
        );
        assert_eq!(a.world_frame, b.world_frame);
        for (id, t) in &a.transforms {
            if id.starts_with("lur-") {
                assert_eq!(t.pivot, Vec3::ZERO, "{id} pivot");
                assert_eq!(
                    t.pivot_world(),
                    t.world,
                    "{id} pivot point coincides at zero pivot"
                );
            }
        }
        // Root motion: pelvis world equals the track sample.
        let world = world_of_local(local).unwrap();
        let pelvis_track = track
            .sample_exact(u64::from(world))
            .unwrap()
            .affine_of("pelvis")
            .unwrap()
            .translation;
        let pelvis_replay = a.transforms["lur-pelvis"].world;
        assert!(
            (pelvis_replay - pelvis_track).length() < 1e-4,
            "local {local}: root motion {} vs {}",
            pelvis_replay,
            pelvis_track
        );
    }
    // Typed replay verification over the assembly.
    let verification = verify_replay(&plan, &orbit.scene, track, track.input_digest()).unwrap();
    assert_eq!(
        verification.skin_deformation,
        "unsupported_rigid_part_pose_mapping_only"
    );
    assert!(
        verification.root_motion_max_error_m < 1e-4,
        "{}",
        verification.root_motion_max_error_m
    );
    assert!(
        verification.pose_max_error_m < 1e-3,
        "{}",
        verification.pose_max_error_m
    );
    assert!(verification.body_ids.iter().any(|b| b == "pelvis"));
    // Bake mismatch refused.
    let err = verify_replay(&plan, &orbit.scene, track, &"0".repeat(64)).unwrap_err();
    assert_eq!(err.code, saiakera::motion::evade_fall::REPLAY_MISMATCH);
    assert_eq!(err.path.as_deref(), Some("bake.input_digest"));
    // Rig mismatch refused.
    let mut rigged: Assembly = orbit.scene.clone();
    rigged.rig.as_mut().unwrap().bones[0].id = saiakera::motion::rig::BoneId::new("pelvis-x");
    let err = verify_replay(&plan, &rigged, track, track.input_digest()).unwrap_err();
    assert_eq!(err.code, saiakera::motion::evade_fall::REPLAY_MISMATCH);
    assert_eq!(err.path.as_deref(), Some("rig"));
    // Actor mismatch refused.
    let mut acted: Assembly = orbit.scene.clone();
    acted
        .instances
        .iter_mut()
        .find(|i| i.id == "lur-pelvis")
        .unwrap()
        .actor = Some("other".to_string());
    let err = verify_replay(&plan, &acted, track, track.input_digest()).unwrap_err();
    assert_eq!(err.code, saiakera::motion::evade_fall::REPLAY_MISMATCH);
    assert_eq!(err.path.as_deref(), Some("actor"));
}

/// AC6: rooftop / urban-rooftop / Lur registered on the
/// composition path and bound through the one film root;
/// the 30 m setting, named details and 1.82 m actor resolve
/// to authored assets or a precise capability error. The
/// outfit is a rigid preset with no cloth simulation.
#[test]
fn sai169_ac6_composition_registration_and_film_root() {
    let (plan, outcome) = resolve_brief();
    let catalog = plan.catalog();
    catalog.validate().unwrap();
    let lur = &catalog.characters["Lur"];
    assert!(
        (lur.size[1] - f64::from(ACTOR_HEIGHT_M)).abs() < 1e-9,
        "Lur catalog height {}",
        lur.size[1]
    );
    assert!(lur.description.contains("long-jacket"));
    assert!(lur.description.contains("no cloth simulation"));
    let env = &catalog.environments["urban-rooftop"];
    assert_eq!(env.road.x_limits, [-15.0, 15.0]);
    assert_eq!(env.road.z_limits, [-15.0, 15.0]);
    assert!(catalog.actions.contains_key("evade-and-fall"));
    assert!(catalog.cameras.contains_key("bullet-time"));
    // Authored height is exact at rest (feet 0, head top 1.82).
    let rest = plan
        .rig
        .evaluate(&saiakera::motion::rig::Pose::rest())
        .unwrap();
    let torso = rest.bone("torso").unwrap().world;
    let head_top = torso.apply_point(Vec3::new(0.0, 0.41, 0.0)).y + 0.12;
    assert!((head_top - ACTOR_HEIGHT_M).abs() < 1e-6, "{head_top}");
    // Film root: one explicit root binding everything.
    let doc = plan
        .film_root(&outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    assert_eq!(
        doc["scene"]["road"]["x_limits"],
        serde_json::json!([-15.0, 15.0])
    );
    assert_eq!(doc["scene"]["subject"], "Lur");
    assert_eq!(doc["film"]["film"], "rooftop");
    assert_eq!(doc["film"]["shots"][0]["end"], 144);
    let ids: Vec<&str> = doc["scene"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    for expected in [
        "ground",
        "parapet-north",
        "parapet-south",
        "parapet-west",
        "parapet-east",
        "skyline-0",
        "antenna-0",
        "projectile",
        "striker",
        "lur-pelvis",
        "lur-head",
        "lur-jacket",
    ] {
        assert!(ids.contains(&expected), "film root misses {expected}");
    }
    assert_eq!(
        doc["scene"]["motion_track"]["header"]["input_digest"],
        outcome.track.input_digest()
    );
    // Height scales uniformly; unsupported settings fail precisely.
    let mut taller = EvadeFallIntent::brief();
    taller.actor_height_m = 1.65;
    let plan165 = direct_evade_fall(taller, "sai169-test").unwrap();
    let rest165 = plan165
        .rig
        .evaluate(&saiakera::motion::rig::Pose::rest())
        .unwrap();
    let torso165 = rest165.bone("torso").unwrap().world;
    let top165 = torso165
        .apply_point(Vec3::new(0.0, 0.41 * plan165.scale, 0.0))
        .y
        + 0.12 * plan165.scale;
    assert!((top165 - 1.65).abs() < 1e-5, "{top165}");
    let mut wrong_size = EvadeFallIntent::brief();
    wrong_size.rooftop_size_m = 12.0;
    let err = direct_evade_fall(wrong_size, "sai169-test").unwrap_err();
    assert_eq!(err.code, saiakera::motion::evade_fall::UNSUPPORTED_SETTING);
    assert!(err.message.contains("30"), "{err}");
    // Outfit none: no jacket part, no attachment. Bogus outfit: precise refusal.
    let mut bare = EvadeFallIntent::brief();
    bare.outfit = "none".into();
    let bare_plan = direct_evade_fall(bare, "sai169-test").unwrap();
    assert!(bare_plan.rig.attachments.is_empty());
    let mut bogus = EvadeFallIntent::brief();
    bogus.outfit = "cape".into();
    let err = direct_evade_fall(bogus, "sai169-test").unwrap_err();
    assert_eq!(err.code, saiakera::motion::evade_fall::UNSUPPORTED_TERM);
    assert!(err.message.contains("long-jacket"), "{err}");
}

/// AC8 independent controls: a foot gap fails grounded-feet
/// alone, an occluder fails visible-hands alone, and a
/// standing final pose fails remain-grounded alone — each
/// while the other controls stay green on the same track.
#[test]
fn sai169_ac8_independent_controls() {
    let (plan, outcome) = resolve_brief();
    let track = &outcome.track;
    let tol = plan.descriptor.tolerances;
    let ev = evaluate_brief(&plan, &outcome);
    assert_eq!(
        ev.check(ConstraintId::GroundedFeet).unwrap().status,
        CheckStatus::Pass
    );
    // (a) Foot-gap control: raise the foot-l box 10 cm in the
    // contact frames; the same SAI-168 interval must fail.
    let ground = Collider::cuboid(
        "ground-slab",
        "urban-rooftop",
        Some("ground".into()),
        Vec3::new(0.0, -0.1, 0.0),
        Mat3::IDENTITY,
        Vec3::new(15.0, 0.1, 15.0),
    )
    .unwrap();
    let frames_for = |lift: f32| -> Vec<ContactFrame> {
        (0..48u64)
            .map(|i| {
                let frame = track.sample_exact(i).unwrap();
                let aff = frame.affine_of("foot-l").unwrap();
                let foot = Collider::cuboid(
                    "foot-l",
                    "Lur",
                    Some("foot-l".into()),
                    aff.translation + Vec3::new(0.0, lift, 0.0),
                    aff.linear,
                    Vec3::new(0.055, 0.06, 0.135),
                )
                .unwrap();
                ContactFrame::new(frame.time_seconds, vec![foot, ground.clone()])
            })
            .collect()
    };
    let expectation = ContactExpectation::new(
        "foot-l",
        "ground-slab",
        ContactClock::TrackSeconds,
        0.0,
        2.0,
        ContactMeter(tol.support_gap_m),
    )
    .unwrap();
    let ok = check_contact_interval(&expectation, &frames_for(0.0), &Default::default()).unwrap();
    assert_eq!(ok.status, ContactCheckStatus::Passed, "{ok:?}");
    let gap = check_contact_interval(&expectation, &frames_for(0.10), &Default::default()).unwrap();
    assert_eq!(
        gap.status,
        ContactCheckStatus::Failed,
        "10 cm foot gap must fail grounded-feet: {gap:?}"
    );
    assert!(
        ev.max_segment_error_m <= tol.segment_error_m || ev.source.is_simulation(),
        "motion facts stay green while the gap control fails"
    );
    // (b) Occluded-hand control: insert an occluder between
    // the orbit camera and Lur; the same sample's fore-l
    // visibility collapses while the track is untouched.
    let rehearsal = plan
        .rehearsal(track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let sampler = PreparedRehearsal::new(&rehearsal);
    let clear = sampler.sample(60).unwrap();
    let (_, clear_measure, _) = draw_with_instance(
        &clear.resolved,
        &clear.resolved_camera,
        &rehearsal.scene.road,
        "lur-fore-l",
        &Appearance::no_effects(),
        false,
    );
    let clear_fraction = clear_measure.visible_px as f32 / clear_measure.isolated_px.max(1) as f32;
    assert!(
        clear_fraction > 0.1,
        "clear fore-l fraction {clear_fraction}"
    );
    let mut doc = plan
        .film_root(track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    doc["scene"]["instances"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "occluder", "form": "box", "size": [0.2, 2.6, 2.6], "position": [2.0, 1.3, 0.0],
        }));
    let occluded_doc: Rehearsal = serde_json::from_value(doc).unwrap();
    let occluded_sampler = PreparedRehearsal::new(&occluded_doc);
    let hidden = occluded_sampler.sample(60).unwrap();
    assert_eq!(
        hidden.transforms["lur-fore-l"].world, clear.transforms["lur-fore-l"].world,
        "same actor pose, only the occluder added"
    );
    let (_, hidden_measure, _) = draw_with_instance(
        &hidden.resolved,
        &hidden.resolved_camera,
        &occluded_doc.scene.road,
        "lur-fore-l",
        &Appearance::no_effects(),
        false,
    );
    assert_eq!(
        hidden_measure.visible_px, 0,
        "occluder hides fore-l completely (isolated {} px)",
        hidden_measure.isolated_px
    );
    // (c) Failed-rest control: a bake that stays standing to
    // the last sample violates remain-grounded's height rule.
    let standing = saiakera::motion::clip::ClipDef::new(
        saiakera::motion::clip::ClipId::new("standing-control"),
        95.0 / 24.0,
        saiakera::motion::clip::LoopMode::Once,
        saiakera::motion::clip::RootMotionPolicy::ClipOwned,
        vec![
            saiakera::motion::clip::Keyframe::new(0.0, saiakera::motion::rig::Pose::rest())
                .with_root(saiakera::motion::clip::RootPose {
                    translation: [saiakera::scene::Meter(0.0); 3],
                    yaw: saiakera::geometry::Radian::ZERO,
                }),
            saiakera::motion::clip::Keyframe::new(95.0 / 24.0, saiakera::motion::rig::Pose::rest())
                .with_root(saiakera::motion::clip::RootPose {
                    translation: [saiakera::scene::Meter(0.0); 3],
                    yaw: saiakera::geometry::Radian::ZERO,
                }),
        ],
    );
    let req =
        DirectedBakeRequest::new("sai169-control", plan.rig.clone(), standing, 1.0 / 24.0, 95);
    let control_track =
        saiakera::motion::bake::bake_directed(&req, &BakeLimits::default()).unwrap();
    let final_pelvis = control_track
        .sample_exact(95)
        .unwrap()
        .affine_of("pelvis")
        .unwrap()
        .translation
        .y;
    assert!(
        final_pelvis > 0.55 * 0.97,
        "standing control pelvis {final_pelvis} would fail remain-grounded height"
    );
    assert!(
        ev.beats.last().unwrap().pelvis[1] < 0.55 * 0.97,
        "real fixture settles low"
    );
    // (d) Impossible-pose control (SAI-207 AC1): knee-l at
    // 170 deg against the authored 150 deg limit, baked on a
    // wide-limit rig so FK does not clamp it away. Evaluated
    // against the authored rig it must fail
    // natural-body-motion localized to knee-l with its
    // measured angle — the negative control proving the
    // joint-limit measure can still fail precisely.
    let mut wide = plan.rig.clone();
    for joint in &mut wide.joints {
        if let saiakera::motion::rig::JointKind::Revolute { min, max, .. } = &mut joint.kind {
            if joint.id.as_str().starts_with("knee") {
                *min = saiakera::geometry::Radian(-std::f32::consts::PI);
                *max = saiakera::geometry::Radian(std::f32::consts::PI);
            }
        }
    }
    let bad_pose = saiakera::motion::rig::Pose::rest()
        .with_angle("knee-l", saiakera::geometry::Radian(170.0f32.to_radians()));
    let root0 = saiakera::motion::clip::RootPose {
        translation: [ContactMeter(0.0); 3],
        yaw: saiakera::geometry::Radian::ZERO,
    };
    let bad_clip = saiakera::motion::clip::ClipDef::new(
        saiakera::motion::clip::ClipId::new("impossible-control"),
        95.0 / 24.0,
        saiakera::motion::clip::LoopMode::Once,
        saiakera::motion::clip::RootMotionPolicy::ClipOwned,
        vec![
            saiakera::motion::clip::Keyframe::new(0.0, bad_pose.clone()).with_root(root0),
            saiakera::motion::clip::Keyframe::new(95.0 / 24.0, bad_pose).with_root(root0),
        ],
    );
    let bad_req =
        DirectedBakeRequest::new("sai207-control", wide, bad_clip, 1.0 / 24.0, 95);
    let bad_track = saiakera::motion::bake::bake_directed(&bad_req, &BakeLimits::default())
        .unwrap();
    let bad_outcome = saiakera::motion::evade_fall::EvadeFallOutcome {
        track: bad_track,
        source: saiakera::motion::evade_fall::EvadeFallSource::DirectedFallback {
            missing_capability: "impossible_pose_control".to_string(),
            solver_feature: "rapier-backend",
        },
        residual: None,
    };
    let bad_rehearsal = plan
        .rehearsal(&bad_outcome.track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let bad_ev = evaluate_evade_fall(&plan, &bad_outcome, &bad_rehearsal).unwrap();
    let bad_nat = bad_ev.check(ConstraintId::NaturalBodyMotion).unwrap();
    assert_eq!(bad_nat.status, CheckStatus::Fail, "{}", bad_nat.detail);
    assert!(
        bad_nat.detail.contains("knee-l"),
        "failure localized to knee-l: {}",
        bad_nat.detail
    );
    assert!(
        bad_nat.detail.contains("170"),
        "measured angle in detail: {}",
        bad_nat.detail
    );
}

/// AC9: the same resolved joints, hand anchors and bake
/// identity at F36/F60/F84 against three distinct cameras;
/// anchors are pure readings (no physics started); the
/// planar mapping is explicitly absent; no cutout is built.
#[test]
fn sai169_ac9_anchors_three_cameras_planar_absent() {
    let (plan, outcome) = resolve_brief();
    let track = &outcome.track;
    let reading = anchor_reading(&plan, track, 36).unwrap();
    assert_eq!(reading.world_frame, 36);
    assert_eq!(reading.bake_identity, track.input_digest());
    assert_eq!(reading.resolved_joints.len(), plan.rig.joints.len());
    assert!(matches!(reading.planar, PlanarSupport::Absent { reason }
        if reason.contains("planar")));
    assert!(!plan.descriptor.capabilities.planar_cutout_rig);
    let [lh, rh] = hand_anchors_at(&plan, track, 36).unwrap();
    assert_eq!(reading.left_hand, lh.to_array());
    assert_eq!(reading.right_hand, rh.to_array());
    // Pure reading: a second call needs only the sealed track.
    let again = anchor_reading(&plan, track, 36).unwrap();
    assert_eq!(reading, again);
    // Three distinct cameras at the same world pose (local
    // 36/60/84 all read world 36 under the hold): identical
    // 3D anchors, distinct projections.
    let orbit = plan
        .rehearsal(track, FilmCameraVariant::BulletTimeOrbit)
        .unwrap();
    let side = plan.rehearsal(track, FilmCameraVariant::FixedSide).unwrap();
    let orbit_sampler = PreparedRehearsal::new(&orbit);
    let side_sampler = PreparedRehearsal::new(&side);
    let project = |camera: &EffectiveCamera, p: Vec3| {
        let d = p - camera.eye;
        let z = d.dot(camera.forward);
        if z <= 1e-6 {
            return None;
        }
        Some((
            (d.dot(camera.right) / (z * camera.k)),
            (d.dot(camera.up) / (z * camera.k)),
        ))
    };
    let mut projections = Vec::new();
    for local in [36u32, 60, 84] {
        let s = orbit_sampler.sample(local).unwrap();
        assert_eq!(s.world_frame, 36);
        assert_eq!(s.pose_digest, orbit_sampler.sample(36).unwrap().pose_digest);
        projections.push(project(&s.camera, lh).expect("left hand in orbit frame"));
        projections.push(project(&s.camera, rh).expect("right hand in orbit frame"));
    }
    let side_sample = side_sampler.sample(36).unwrap();
    projections.push(project(&side_sample.camera, lh).expect("left hand in side frame"));
    // Distinct cameras give distinct projections of the same anchors.
    let mut unique: Vec<(i32, i32)> = projections
        .iter()
        .map(|(x, y)| ((x * 1000.0) as i32, (y * 1000.0) as i32))
        .collect();
    unique.sort();
    unique.dedup();
    assert!(
        unique.len() >= 3,
        "expected >=3 distinct projections, got {projections:?}"
    );
    // Anchor identity is camera-independent (same reading).
    let reading84 = anchor_reading(&plan, track, 36).unwrap();
    assert_eq!(reading84.left_hand, reading.left_hand);
    assert_eq!(reading84.bake_identity, track.input_digest());
}
