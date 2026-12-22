//! SAI-183 regression through the public API: a typed
//! recipe builds the layered biped (torso, head, upper
//! and lower arms, hands, legs, feet, eye and mouth
//! slots) and poses neutral/anticipated/evasive beats
//! with inspectable pivots and projected anchors (AC1);
//! parent-child attachment holds at first/mid/last
//! samples and after reversed seeks, draw order is
//! stable, and an expression swap leaves limb keys and
//! hand anchors unchanged (AC2); actor and hand-anchor
//! ids reuse in a second shot at a different scale
//! while unmapped joints, cyclic parents, out-of-range
//! angles and unsupported viewpoints refuse with a
//! repair, and no 3D contact is inferred (AC3); a
//! refusal returns the compact per-part failure with
//! exactly one corrected-still request, and session
//! undo restores the previous appearance (AC4).
//! Expected projections are restated from the recipe
//! arithmetic here, not read back from the evaluator.

use saiakera::character2d::{
    ANGLE_OUT_OF_RANGE, CONTACT_CLAIM, CYCLIC_PARENT, CharacterRecipe, CharacterSession,
    INSTALLED_CANVAS, INSTALLED_POSITION, LEFT_HAND_ANCHOR, RIGHT_HAND_ANCHOR, SUPPORTED_VIEWPOINT,
    UNMAPPED_JOINT, UNSUPPORTED_VIEWPOINT, evaluate_character, installed_recipe, to_vector_recipe,
};
use saiakera::vector::{CanvasSize, FontMetrics, GlyphMetric, TextMeasurer, plan};
use std::collections::HashSet;

fn installed() -> CharacterRecipe {
    installed_recipe(1.0, INSTALLED_POSITION, INSTALLED_CANVAS)
}

fn part<'a>(
    report: &'a saiakera::character2d::CharacterReport,
    id: &str,
) -> &'a saiakera::character2d::PartPose {
    report
        .parts
        .iter()
        .find(|p| p.part_id == id)
        .unwrap_or_else(|| panic!("part {id} present"))
}

fn anchor<'a>(
    report: &'a saiakera::character2d::CharacterReport,
    id: &str,
) -> &'a saiakera::character2d::AnchorPose {
    report
        .hand_anchors
        .iter()
        .find(|a| a.anchor_id == id)
        .unwrap_or_else(|| panic!("anchor {id} present"))
}

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Rotation in output space (y down), restated: the
/// evaluator's `rotate_deg` convention written out so
/// the attachment checks below are not read-backs.
fn rot(deg: f64, p: [f64; 2]) -> [f64; 2] {
    let (sin, cos) = deg.to_radians().sin_cos();
    [cos * p[0] - sin * p[1], sin * p[0] + cos * p[1]]
}

#[test]
fn ac1_recipe_builds_every_slot_and_poses_three_beats_without_images() {
    let recipe = installed();
    let ids: HashSet<&str> = recipe.parts.iter().map(|p| p.id.as_str()).collect();
    for slot in [
        "torso",
        "head",
        "upper-arm-l",
        "upper-arm-r",
        "forearm-l",
        "forearm-r",
        "hand-l",
        "hand-r",
        "thigh-l",
        "thigh-r",
        "shin-l",
        "shin-r",
        "foot-l",
        "foot-r",
        "eye-l",
        "eye-r",
        "mouth",
    ] {
        assert!(ids.contains(slot), "slot {slot} built");
    }
    // Neutral projection restated by hand at scale 1,
    // root [320, 262]: shoulder-l [30,-68], elbow after
    // 56px, wrist after 50px, leftHand 16px into hand-l.
    let neutral = evaluate_character(&recipe, 0, None).unwrap();
    assert_eq!(neutral.beat, "neutral");
    assert_eq!(neutral.actor_id, "Mira");
    assert_eq!(neutral.viewpoint, SUPPORTED_VIEWPOINT);
    assert_eq!(neutral.counters.parts, 17);
    assert_eq!(neutral.counters.joints, 13);
    assert_eq!(neutral.counters.encodings, 0);
    let torso = part(&neutral, "torso").pivot_world;
    assert!(approx(torso[0], 320.0, 1e-9) && approx(torso[1], 262.0, 1e-9));
    let shoulder = part(&neutral, "upper-arm-l").pivot_world;
    assert!(
        approx(shoulder[0], 350.0, 1e-9) && approx(shoulder[1], 194.0, 1e-9),
        "{shoulder:?}"
    );
    let left = anchor(&neutral, LEFT_HAND_ANCHOR).world;
    let right = anchor(&neutral, RIGHT_HAND_ANCHOR).world;
    assert!(
        approx(left[0], 350.0, 1e-9) && approx(left[1], 316.0, 1e-9),
        "leftHand {left:?}"
    );
    assert!(
        approx(right[0], 290.0, 1e-9) && approx(right[1], 316.0, 1e-9),
        "rightHand {right:?}"
    );

    let anticipated = evaluate_character(&recipe, 16, None).unwrap();
    assert_eq!(anticipated.beat, "anticipated");
    assert!(
        part(&anticipated, "thigh-l").pivot_world[1] > part(&neutral, "thigh-l").pivot_world[1]
    );
    let evasive = evaluate_character(&recipe, 32, None).unwrap();
    assert_eq!(evasive.beat, "evasive");
    assert_eq!(evasive.expression, "surprised");
    assert!(dist(anchor(&evasive, LEFT_HAND_ANCHOR).world, left) > 5.0);
    // Local pivots are inspectable per part without images.
    let forearm = part(&neutral, "forearm-l");
    assert_eq!(forearm.parent.as_deref(), Some("upper-arm-l"));
    assert_eq!(forearm.joint.as_deref(), Some("elbow-l"));
    assert_eq!(forearm.offset_in_parent, [0.0, 56.0]);
}

#[test]
fn ac2_attachment_draw_order_and_expression_swap_hold() {
    let recipe = installed();
    for frame in [0u32, 23, 47] {
        let report = evaluate_character(&recipe, frame, None).unwrap();
        for pose in &report.parts {
            if let Some(parent_id) = &pose.parent {
                let parent = part(&report, parent_id);
                let attached = parent.world.apply(pose.offset_in_parent);
                let error = dist(attached, pose.pivot_world);
                assert!(
                    error <= 1.0,
                    "F{frame} {} attachment error {error:.6}px over 1px",
                    pose.part_id
                );
            }
        }
    }

    // Independent FK restatement for the left arm at the
    // evasive key (frame 32): root offset [-36, 8] and
    // rotation -13, shoulder-l -72, elbow-l 38, wrist-l
    // 12, segments 56 / 50, anchor 16 into hand-l.
    let evasive = evaluate_character(&recipe, 32, None).unwrap();
    let root_pos = [320.0 - 36.0, 262.0 + 8.0];
    let r_root = rot(-13.0, [30.0, -68.0]);
    let shoulder = [root_pos[0] + r_root[0], root_pos[1] + r_root[1]];
    let seg = |deg: f64, len: f64| rot(deg, [0.0, len]);
    let elbow = {
        let s = seg(-13.0 - 72.0, 56.0);
        [shoulder[0] + s[0], shoulder[1] + s[1]]
    };
    let wrist = {
        let s = seg(-13.0 - 72.0 + 38.0, 50.0);
        [elbow[0] + s[0], elbow[1] + s[1]]
    };
    let expected_anchor = {
        let s = seg(-13.0 - 72.0 + 38.0 + 12.0, 16.0);
        [wrist[0] + s[0], wrist[1] + s[1]]
    };
    let measured = anchor(&evasive, LEFT_HAND_ANCHOR).world;
    assert!(
        dist(measured, expected_anchor) <= 1.0,
        "hand-computed {expected_anchor:?} vs evaluated {measured:?}"
    );

    // Reversed seeks: same reports, byte-stable values.
    let forward: Vec<_> = [0u32, 23, 47]
        .iter()
        .map(|f| evaluate_character(&recipe, *f, None).unwrap())
        .collect();
    let mut reverse: Vec<_> = [47u32, 23, 0]
        .iter()
        .map(|f| evaluate_character(&recipe, *f, None).unwrap())
        .collect();
    reverse.reverse();
    assert_eq!(forward, reverse, "seek order never changes a pose");

    // Occlusion order stable across frames and swaps.
    let order0 = evaluate_character(&recipe, 0, None).unwrap().draw_order;
    for frame in [16u32, 23, 32, 47] {
        assert_eq!(
            evaluate_character(&recipe, frame, None).unwrap().draw_order,
            order0,
            "draw order at F{frame}"
        );
    }
    // Expression swap at the evasive frame: face geometry
    // changes, every limb/body key and both hand anchors
    // stay exactly unchanged.
    let neutral_face = evaluate_character(&recipe, 32, Some("neutral")).unwrap();
    assert_eq!(evasive.hand_anchors, neutral_face.hand_anchors);
    assert_eq!(evasive.draw_order, neutral_face.draw_order);
    for (a, b) in evasive.parts.iter().zip(&neutral_face.parts) {
        if ["eye-l", "eye-r", "mouth"].contains(&a.part_id.as_str()) {
            assert_ne!(a.geometry, b.geometry, "slot {} swaps", a.part_id);
        } else {
            assert_eq!(a.world, b.world, "{} world unchanged", a.part_id);
            assert_eq!(a.angle_deg, b.angle_deg, "{} angle unchanged", a.part_id);
            assert_eq!(a.pivot_world, b.pivot_world);
            assert_eq!(a.geometry, b.geometry, "{} geometry unchanged", a.part_id);
        }
    }
}

#[test]
fn ac3_second_shot_reuses_ids_and_domain_refusals_repair() {
    let shot1 = installed();
    let shot2 = installed_recipe(
        1.7,
        [480.0, 300.0],
        CanvasSize {
            width_px: 960,
            height_px: 760,
        },
    );
    assert_eq!(shot1.actor_id, shot2.actor_id, "same performer");
    assert_eq!(
        shot1.hand_anchors, shot2.hand_anchors,
        "same anchor ids and parts"
    );
    let r1 = evaluate_character(&shot1, 0, None).unwrap();
    let r2 = evaluate_character(&shot2, 0, None).unwrap();
    assert_eq!(r1.actor_id, r2.actor_id);
    assert_eq!(
        r1.hand_anchors
            .iter()
            .map(|a| a.anchor_id.as_str())
            .collect::<Vec<_>>(),
        r2.hand_anchors
            .iter()
            .map(|a| a.anchor_id.as_str())
            .collect::<Vec<_>>()
    );
    // Restated scale arithmetic: rest leftHand offset
    // from the torso pivot is [30, -68+56+50+16] = [30, 54].
    let expected2 = [480.0 + 1.7 * 30.0, 300.0 + 1.7 * 54.0];
    let got2 = anchor(&r2, LEFT_HAND_ANCHOR).world;
    assert!(
        approx(got2[0], expected2[0], 1e-9) && approx(got2[1], expected2[1], 1e-9),
        "{got2:?} vs {expected2:?}"
    );
    let d1 = dist(
        anchor(&r1, LEFT_HAND_ANCHOR).world,
        part(&r1, "torso").pivot_world,
    );
    let d2 = dist(got2, part(&r2, "torso").pivot_world);
    assert!(
        approx(d2, 1.7 * d1, 1e-9),
        "anchor distance scales: {d1} -> {d2}"
    );
    // No measured 3D contact is ever claimed from 2D.
    assert_eq!(r1.contact, CONTACT_CLAIM);
    assert_eq!(r2.contact, CONTACT_CLAIM);

    let mut bad = installed();
    bad.viewpoint = "three-quarter".to_string();
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_VIEWPOINT);
    assert!(err.next_action.as_deref().unwrap().contains("front"));

    let mut bad = installed();
    bad.parts
        .iter_mut()
        .find(|p| p.id == "hand-l")
        .unwrap()
        .joint = Some("toe-l".to_string());
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, UNMAPPED_JOINT);
    assert!(err.next_action.as_deref().unwrap().contains("toe-l"));

    let mut bad = installed();
    bad.parts
        .iter_mut()
        .find(|p| p.id == "head")
        .unwrap()
        .parent = Some("mouth".to_string());
    let failure = evaluate_character(&bad, 0, None).unwrap_err();
    assert!(failure.failures.iter().any(|f| f.code == CYCLIC_PARENT));

    let mut bad = installed();
    bad.beats[1].angles.insert("hip-l".to_string(), 999.0);
    let err = bad.validate().unwrap_err();
    assert_eq!(err.code, ANGLE_OUT_OF_RANGE);
    assert!(err.next_action.as_deref().unwrap().contains("120"));
}

#[test]
fn ac4_per_part_failure_one_still_and_undo() {
    let mut bad = installed();
    bad.beats[0].angles.insert("wrist-r".to_string(), -999.0);
    bad.beats[0].angles.insert("toe-r".to_string(), 3.0);
    let failure = evaluate_character(&bad, 0, None).unwrap_err();
    let wire = serde_json::to_value(&failure).unwrap();
    assert_eq!(wire["schema"], saiakera::character2d::SCHEMA);
    assert_eq!(wire["actor_id"], "Mira");
    assert_eq!(wire["encodings"], 0);
    let failures = wire["failures"].as_array().unwrap();
    assert!(
        failures
            .iter()
            .any(|f| f["code"] == ANGLE_OUT_OF_RANGE && f["part_id"] == "hand-r")
    );
    assert!(failures.iter().any(|f| f["code"] == UNMAPPED_JOINT));
    assert!(failures.iter().all(|f| f["next_action"].is_string()));
    let stills = wire["corrected_still_requests"].as_array().unwrap();
    assert_eq!(stills.len(), 1, "exactly one corrected still requested");
    assert!(
        stills[0]["reference"]
            .as_str()
            .unwrap()
            .starts_with("sai-character2d-corrected-still/v1:Mira:0:")
    );
    assert!(
        stills[0]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "hand-r")
    );

    // Undo restores the previous appearance and the
    // original actor; the rejected revision above never
    // touched the installed recipe.
    let mut session = CharacterSession::new(installed()).unwrap();
    let before = session.sample(32).unwrap();
    session.set_expression("smile").unwrap();
    let swapped = session.sample(32).unwrap();
    assert_eq!(swapped.expression, "smile");
    assert_eq!(swapped.hand_anchors, before.hand_anchors);
    let restored = session.undo().unwrap();
    assert_eq!(restored.actor_id, "Mira");
    assert_eq!(restored.expression, "neutral");
    assert_eq!(session.sample(32).unwrap(), before);
    assert_eq!(
        session.undo().unwrap_err().code,
        saiakera::character2d::NOTHING_TO_UNDO
    );
}

struct NoFonts;
impl TextMeasurer for NoFonts {
    fn font_metrics(&self, _font_id: &str, _size_px: f64) -> Option<FontMetrics> {
        None
    }
    fn glyph(&self, _font_id: &str, _ch: char, _size_px: f64) -> Option<GlyphMetric> {
        None
    }
}

#[test]
fn vector_pipeline_consumes_the_pose_without_changes_elsewhere() {
    use saiakera::vector::render::{FontSet, FrameBuffer, VelloCpuDevice, render_recipe};
    let recipe = installed();
    let report = evaluate_character(&recipe, 32, None).unwrap();
    let vector_recipe = to_vector_recipe(&recipe, &report);
    let planned = plan(&vector_recipe, &NoFonts).expect("pose plans on the SAI-179 boundary");
    assert_eq!(planned.layer_ids, report.draw_order);
    let frame = planned.sample(32).unwrap();
    let hand = frame.layers.iter().find(|l| l.id == "hand-l").unwrap();
    let want = anchor(&report, LEFT_HAND_ANCHOR).world;
    // hand-l layer origin projects to its pivot; the
    // anchor rides 16px below it in the hand part.
    let pivot = hand.transform.apply([0.0, 0.0]);
    assert!(dist(pivot, part(&report, "hand-l").pivot_world) <= 1e-9);
    assert!(
        dist(want, pivot) > 1.0,
        "anchor sits inside the hand, not at its pivot"
    );

    let fonts = FontSet::new();
    let mut device = VelloCpuDevice::new(640, 420);
    let mut out = FrameBuffer::new(640, 420);
    let first = render_recipe(&vector_recipe, &fonts, &mut device, 32, &mut out, 1.0).unwrap();
    let again = render_recipe(&vector_recipe, &fonts, &mut device, 32, &mut out, 1.0).unwrap();
    assert_eq!(
        first.digest, again.digest,
        "same pose renders byte-identically"
    );
    let neutral_report = evaluate_character(&recipe, 32, Some("neutral")).unwrap();
    let neutral_vector = to_vector_recipe(&recipe, &neutral_report);
    let swapped = render_recipe(&neutral_vector, &fonts, &mut device, 32, &mut out, 1.0).unwrap();
    assert_ne!(
        first.digest, swapped.digest,
        "expression swap changes face pixels only"
    );
    assert_eq!(neutral_report.hand_anchors, report.hand_anchors);
}
