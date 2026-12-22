//! SAI-169 unit contracts for the evade-and-fall recipe:
//! brief validation with permitted choices, the declared
//! time pairs, and the authored rig's exact height/feet.

use super::*;

#[test]
fn brief_intent_validates_and_unknown_terms_name_choices() {
    let descriptor = evade_fall_descriptor();
    EvadeFallIntent::brief().validate(&descriptor).unwrap();
    for (field, mutate) in [
        ("scene", 0usize),
        ("actor", 1),
        ("action", 2),
        ("camera", 3),
        ("look", 4),
    ] {
        let mut intent = EvadeFallIntent::brief();
        match mutate {
            0 => intent.scene = "studio".into(),
            1 => intent.actor = "Nadia".into(),
            2 => intent.action = "jump".into(),
            3 => intent.camera = "static".into(),
            _ => intent.look = "day".into(),
        }
        let err = intent.validate(&descriptor).unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_TERM, "{field}: {err}");
        assert!(err.message.contains("permitted choices"), "{field}: {err}");
        assert_eq!(
            err.path.as_deref(),
            Some(format!("intent.{field}").as_str())
        );
    }
    let mut intent = EvadeFallIntent::brief();
    intent.constraints.push("be-looking-good".into());
    let err = intent.validate(&descriptor).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_TERM);
    assert!(err.message.contains("continuous-camera"), "{err}");
    let mut intent = EvadeFallIntent::brief();
    intent.rooftop_size_m = 12.0;
    let err = intent.validate(&descriptor).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_SETTING);
    assert!(err.message.contains("30"), "{err}");
    let mut intent = EvadeFallIntent::brief();
    intent.impact_world_frame = 50;
    let err = intent.validate(&descriptor).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_SETTING);
    assert!(err.message.contains("44, 48, 52"), "{err}");
}

#[test]
fn time_pairs_are_the_guide_clock() {
    let pairs = evade_fall_time_pairs();
    assert_eq!(pairs.len(), 144);
    assert_eq!(world_of_local(36), Some(36));
    assert_eq!(world_of_local(60), Some(36));
    assert_eq!(world_of_local(84), Some(36));
    assert_eq!(world_of_local(85), Some(37));
    assert_eq!(world_of_local(96), Some(48));
    assert_eq!(world_of_local(132), Some(84));
    assert_eq!(world_of_local(143), Some(95));
    assert_eq!(world_of_local(144), None);
    let distinct: std::collections::BTreeSet<u32> = pairs.iter().map(|p| p.world).collect();
    assert_eq!(distinct.len(), 96);
    // The engine film mapping agrees on every pair.
    let mapping = evade_fall_time_mapping();
    for pair in &pairs {
        assert_eq!(
            mapping.sampled_at(crate::film::LocalFrame(pair.local)),
            Some(crate::film::WorldFrame(pair.world)),
            "local {}",
            pair.local
        );
    }
}

#[test]
fn authored_rig_is_182_with_feet_on_the_ground() {
    let rig = lur_rig(1.0, OUTFIT_LONG_JACKET);
    let world = rig.evaluate(&Pose::rest()).unwrap();
    let foot_l = world.bone("foot-l").unwrap().world.translation;
    let foot_r = world.bone("foot-r").unwrap().world.translation;
    // Foot part is 0.12 m tall centred on the foot bone:
    // bottoms rest exactly on y=0 at rest pose.
    assert!((foot_l.y - 0.06).abs() < 1e-6, "{foot_l:?}");
    assert!((foot_r.y - 0.06).abs() < 1e-6, "{foot_r:?}");
    let torso = world.bone("torso").unwrap().world;
    let head_top = (torso.apply_point(Vec3::new(0.0, 0.41, 0.0))).y + 0.12;
    assert!((head_top - ACTOR_HEIGHT_M).abs() < 1e-6, "{head_top}");
    // Rig validates against its own instance fixture rows.
    assert_eq!(rig.bones.len(), 12);
    assert_eq!(rig.joints.len(), 11);
    assert_eq!(rig.attachments.len(), 1);
    let bare = lur_rig(1.0, "none");
    assert!(bare.attachments.is_empty());
}

#[test]
fn descriptor_declares_tolerances_before_evaluation() {
    let d = evade_fall_descriptor();
    assert_eq!(d.recipe, "evade-and-fall");
    assert_eq!(d.root, "rooftop");
    assert_eq!(d.constraints.len(), 5);
    assert!(d.tolerances.support_gap_m > 0.0);
    assert!(d.tolerances.penetration_m > 0.0);
    assert!(d.tolerances.hand_visible_fraction_min > 0.0);
    assert!(!d.capabilities.cloth_simulation);
    assert!(!d.capabilities.planar_cutout_rig);
    assert_eq!(d.capabilities.skin_deformation, SKIN_SUPPORT);
}
