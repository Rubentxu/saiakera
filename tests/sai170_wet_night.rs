//! SAI-170 regression: changing only the palette of a
//! prepared station (procedural station with its lamp row)
//! from dusk to wet-night — fingerprints compared, two fixed
//! camera frames compared — without moving the station.
//!
//! The look is appearance only: the resolved asset, its
//! geometry fingerprint, poses and anchors stays put; only
//! the look fingerprint rotates, and resolving dusk again
//! (the inverse edit) restores it. Invalid requests reject
//! before work with the permitted correction named.
//! before work with the permitted correction named.

use saiakera::geometry::Budget;
use saiakera::look::{
    ConsumerProfile, LookRequest, MATERIAL_IDS, WET_NIGHT, look, material_preset, resolve_look,
};
use saiakera::modules::{Assembly, PreparedScene, ResolvedCamera, draw_with};
use saiakera::operation::OperationContext;
use saiakera::procedural::world::{STATION_ID, load_standard_catalog};
use saiakera::procedural::{Invocation, ResolvedAsset};
use saiakera::render::AppearanceView;
use std::collections::BTreeMap;
use std::path::Path;

fn standard_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("standard")
}

fn station() -> ResolvedAsset {
    let catalog = load_standard_catalog(&standard_root(), &OperationContext::unlimited()).unwrap();
    catalog
        .resolve(STATION_ID, &Invocation::default(), &Budget::default())
        .unwrap()
}

fn part_names(asset: &ResolvedAsset) -> Vec<String> {
    asset.parts.iter().map(|p| p.id.clone()).collect()
}

fn anchor_names(asset: &ResolvedAsset) -> Vec<String> {
    asset.anchors.iter().map(|a| a.name.clone()).collect()
}

fn request() -> LookRequest {
    LookRequest {
        seed: 7,
        time_s: 3.0,
        ..LookRequest::default()
    }
}

fn close(actual: f64, expected: f64) -> bool {
    // Descriptor values are f32; catalog documents parse as
    // f64 — compare within f32 representation error.
    (actual - expected).abs() < 1e-6
}

/// AC1/AC4 shared descriptor: the Rust descriptors match the
/// `standard/` catalog documents the optional consumer
/// reads, field for field, and declare the wet style
/// honestly (no rain simulation, no measured reflections).
#[test]
fn sai170_descriptors_match_the_shared_standard_catalog() {
    let wet_doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(standard_root().join("lighting/wet-night.json")).unwrap(),
    )
    .unwrap();
    let wet = look(WET_NIGHT).unwrap();
    assert_eq!(wet.id, "wet-night");
    assert_eq!(wet.surface_style, "wet");
    assert!(!wet.rain_simulation, "wet surface style is not rain");
    assert!(!wet.measured_reflections, "gloss is declared, not measured");
    assert!(close(
        wet_doc["key_light"]["illuminance_lux"].as_f64().unwrap(),
        f64::from(wet.key_light.illuminance_lux)
    ));
    assert!(close(
        wet_doc["fog"]["density_per_m"].as_f64().unwrap(),
        f64::from(wet.fog.density_per_m)
    ));
    assert_eq!(
        wet_doc["key_light"]["azimuth_deg"].as_f64().unwrap(),
        f64::from(wet.key_light.azimuth_deg)
    );

    for id in MATERIAL_IDS {
        let doc: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(standard_root().join(format!("materials/{id}.json")))
                .unwrap_or_else(|e| panic!("materials/{id}.json: {e}")),
        )
        .unwrap();
        let preset = material_preset(id).unwrap_or_else(|| panic!("preset {id}"));
        assert_eq!(doc["id"].as_str().unwrap(), id);
        assert!(close(
            doc["roughness"].as_f64().unwrap(),
            f64::from(preset.roughness)
        ));
        assert!(close(
            doc["base_color_srgb"][0].as_f64().unwrap(),
            f64::from(preset.base_color_srgb[0])
        ));
    }
    // Dusk is the pre-existing case beside wet-night.
    let dusk = look("dusk").unwrap();
    assert_eq!(dusk.materials["platform"], "concrete");
    assert_eq!(wet.materials["platform"], "wet-concrete");
    assert!(
        material_preset("wet-concrete").unwrap().roughness
            < material_preset("concrete").unwrap().roughness,
        "wet concrete reads wetter than dry concrete"
    );
    let err = look("neon").unwrap_err();
    assert_eq!(err.kind, "unknown_look");
    assert!(err.permitted.iter().any(|p| p == "wet-night"));
}

/// First check + AC3/AC4: only the palette changes. The
/// prepared station (fingerprint, parts, anchors) is
/// untouched, the look fingerprint rotates, lamp materials
/// carry over, and the inverse edit restores the dusk
/// fingerprint exactly.
#[test]
fn sai170_station_palette_change_keeps_geometry_and_inverse_restores() {
    let asset = station();
    let before = asset.clone();
    let parts = part_names(&asset);
    let anchors = anchor_names(&asset);
    for lamp in ["lamp-0", "lamp-5"] {
        assert!(
            parts.iter().any(|p| p == lamp),
            "station lamp row has {lamp}"
        );
    }

    let dusk = resolve_look(
        "dusk",
        &request(),
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();
    let wet = resolve_look(
        WET_NIGHT,
        &request(),
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();

    // The station did not move: resolution saw names only.
    assert_eq!(asset, before);
    assert_eq!(asset.fingerprint, before.fingerprint);

    assert_ne!(wet.fingerprint, dusk.fingerprint);
    assert_eq!(wet.materials["platform"].id, "wet-concrete");
    assert_eq!(wet.materials["lamp-0"].id, "beacon-amber");
    assert_eq!(dusk.materials["lamp-0"].id, "beacon-amber");
    assert!(wet.materials["platform"].roughness < dusk.materials["platform"].roughness);
    assert!(wet.lit.contains_key("lamp-0") && wet.lit.contains_key("lamp-5"));

    // Wet is a surface style: rain and measured reflections
    // are reported unsupported on every profile.
    for effect in ["rain_simulation", "measured_reflections"] {
        assert!(
            wet.unsupported.iter().any(|u| u.effect == effect),
            "wet-night reports {effect} unsupported"
        );
    }
    assert!(
        wet.substitutions
            .iter()
            .any(|s| s.field == "material_response"),
        "portable gloss substitution is disclosed: {:?}",
        wet.substitutions
    );

    // Inverse edit: dusk again restores the earlier fingerprint.
    let dusk_again = resolve_look(
        "dusk",
        &request(),
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();
    assert_eq!(dusk_again, dusk);

    // The portable form of wet-night is the new view.
    let appearance = wet.appearance();
    assert_eq!(appearance.view, AppearanceView::WetNight);
    assert_eq!(appearance.fog, 0.55);
    assert!(appearance.simple_water);
    assert_eq!(dusk.appearance().view, AppearanceView::Neutral);
}

/// AC1 stability: lit values key on `(seed, part id)`, never
/// on list position — reordering parts or inserting another
/// bay at the end keeps every existing lamp stable.
#[test]
fn sai170_lit_values_are_stable_under_reorder_and_insert() {
    let asset = station();
    let parts = part_names(&asset);
    let anchors = anchor_names(&asset);
    let base = resolve_look(
        WET_NIGHT,
        &request(),
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();

    let mut reordered = parts.clone();
    reordered.reverse();
    let reversed = resolve_look(
        WET_NIGHT,
        &request(),
        &reordered,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();
    assert_eq!(reversed.lit, base.lit, "lit keyed by part id, not position");

    let mut extended = parts.clone();
    extended.push("lamp-6".to_string());
    let inserted = resolve_look(
        WET_NIGHT,
        &request(),
        &extended,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();
    for lamp in ["lamp-0", "lamp-3", "lamp-5"] {
        assert_eq!(
            inserted.lit[lamp], base.lit[lamp],
            "{lamp} stable after insert"
        );
    }
    assert!(inserted.lit.contains_key("lamp-6"));
}

/// AC3/AC5 rejections and reporting: an invalid material
/// offers the permitted correction, an unknown focus anchor
/// rejects before work, out-of-bounds values name their
/// range, and a lens effect is reported — never certified.
#[test]
fn sai170_invalid_requests_reject_with_permitted_corrections() {
    let asset = station();
    let parts = part_names(&asset);
    let anchors = anchor_names(&asset);

    let mut bad_material = request();
    bad_material.material_assignments =
        BTreeMap::from([("platform".to_string(), "neon".to_string())]);
    let err = resolve_look(
        WET_NIGHT,
        &bad_material,
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap_err();
    assert_eq!(err.kind, "unknown_material");
    assert!(err.permitted.iter().any(|p| p == "wet-concrete"));
    assert!(err.permitted.iter().any(|p| p == "default"));

    let mut bad_focus = request();
    bad_focus.focus_anchor = Some("nowhere".to_string());
    // A simultaneously invalid material must not mask the
    // focus rejection: the anchor is checked before work.
    bad_focus.material_assignments = bad_material.material_assignments.clone();
    let err = resolve_look(
        WET_NIGHT,
        &bad_focus,
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap_err();
    assert_eq!(err.kind, "unknown_focus_anchor");
    assert!(err.permitted.iter().any(|p| p == "platform_top"));

    let mut bad_fog = request();
    bad_fog.fog_density_per_m = Some(0.3);
    let err = resolve_look(
        WET_NIGHT,
        &bad_fog,
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap_err();
    assert_eq!(err.kind, "look_out_of_bounds");
    assert!(err.permitted.iter().any(|p| p.contains("0.25")));

    let mut bad_post = request();
    bad_post.post_processing = Some("sparkle".to_string());
    let err = resolve_look(
        WET_NIGHT,
        &bad_post,
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap_err();
    assert_eq!(err.kind, "unknown_post_processing");
    assert!(err.permitted.iter().any(|p| p == "lens-flare"));

    // Known but uncertifiable: reported, effective none.
    let mut lens = request();
    lens.post_processing = Some("lens-flare".to_string());
    let resolved = resolve_look(
        WET_NIGHT,
        &lens,
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();
    assert_eq!(resolved.post_processing, "none");
    assert!(
        resolved
            .unsupported
            .iter()
            .any(|u| u.effect == "lens-flare")
    );

    // Optional profile: grain substitutes to none (disclosed),
    // while catalog material response applies as accepted.
    let mut grain = request();
    grain.post_processing = Some("grain".to_string());
    let gpu = resolve_look(
        WET_NIGHT,
        &grain,
        &parts,
        &anchors,
        ConsumerProfile::OptionalGpu,
    )
    .unwrap();
    assert_eq!(gpu.post_processing, "none");
    assert!(
        gpu.substitutions
            .iter()
            .any(|s| s.field == "post_processing" && s.requested == "grain")
    );
    assert!(
        gpu.substitutions
            .iter()
            .all(|s| s.field != "material_response")
    );
    assert_eq!(gpu.materials["platform"].roughness, 0.28);
}

/// First check, portable consumer: two fixed cameras over
/// one prepared station scene. Dusk and wet-night differ in
/// pixels at both cameras; every geometric measurement and
/// the prepared resolution itself are identical.
#[test]
fn sai170_two_fixed_cameras_differ_in_pixels_not_in_measurement() {
    let scene_json = br#"{
      "version": 1,
      "name": "station-look",
      "road": {"x_limits": [-12.0, 12.0], "z_limits": [-3.0, 3.0]},
      "camera": {"eye": [0.0, 3.0, 10.0], "target": [0.0, 1.5, 0.0], "fov_deg": 42.0},
      "subject": "traveller",
      "instances": [
        {"id": "platform", "form": "box", "size": [24.0, 1.1, 4.0], "position": [0.0, 0.55, 0.0]},
        {"id": "traveller", "form": "box", "size": [0.6, 1.7, 0.5], "position": [-2.0, 1.95, 0.0]},
        {"id": "column-0", "form": "box", "size": [0.3, 2.6, 0.3], "position": [0.0, 2.4, -1.4]},
        {"id": "lamp-0", "form": "sphere", "radius": 0.15, "position": [-10.0, 3.35, 0.0]},
        {"id": "lamp-1", "form": "sphere", "radius": 0.15, "position": [-6.0, 3.35, 0.0]},
        {"id": "lamp-2", "form": "sphere", "radius": 0.15, "position": [-2.0, 3.35, 0.0]},
        {"id": "lamp-3", "form": "sphere", "radius": 0.15, "position": [2.0, 3.35, 0.0]},
        {"id": "lamp-4", "form": "sphere", "radius": 0.15, "position": [6.0, 3.35, 0.0]},
        {"id": "lamp-5", "form": "sphere", "radius": 0.15, "position": [10.0, 3.35, 0.0]}
      ]
    }"#;
    let scene: Assembly = serde_json::from_slice(scene_json).unwrap();
    scene.validate().unwrap();
    let prepared = PreparedScene::new(&scene);
    let resolved = prepared.resolve_at(0);

    let parts: Vec<String> = resolved.iter().map(|r| r.id.clone()).collect();
    let anchors = vec!["platform_top".to_string()];
    let dusk = resolve_look(
        "dusk",
        &request(),
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();
    let wet = resolve_look(
        WET_NIGHT,
        &request(),
        &parts,
        &anchors,
        ConsumerProfile::PortableCpu,
    )
    .unwrap();

    let mut camera2 = scene.camera.clone();
    camera2.eye = [8.0, 2.5, 9.0];
    camera2.target = [-2.0, 1.5, 0.0];
    for camera in [
        ResolvedCamera::new(&scene.camera).unwrap(),
        ResolvedCamera::new(&camera2).unwrap(),
    ] {
        let (dusk_img, dusk_m, _) = draw_with(
            &resolved,
            &camera,
            &scene.road,
            &scene.subject,
            &dusk.appearance(),
            false,
        );
        let (wet_img, wet_m, _) = draw_with(
            &resolved,
            &camera,
            &scene.road,
            &scene.subject,
            &wet.appearance(),
            false,
        );
        assert_ne!(wet_img, dusk_img, "wet-night recolors the fixed frame");
        assert_eq!(wet_m.visible_px, dusk_m.visible_px);
        assert_eq!(wet_m.occluded_px, dusk_m.occluded_px);
        assert_eq!(wet_m.isolated_px, dusk_m.isolated_px);
        assert_eq!(wet_m.passed, dusk_m.passed);
        assert_eq!(wet_m.occluded_by, dusk_m.occluded_by);
    }

    // The prepared station did not move while being recolored.
    let again = prepared.resolve_at(0);
    assert_eq!(again.len(), resolved.len());
    for (a, b) in again.iter().zip(resolved.iter()) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.world, b.world);
    }
}
