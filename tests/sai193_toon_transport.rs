//! SAI-193 regression: the cartoon-ink toon look
//! (SAI-186) registered in the shared discovery/MCP
//! transport.
//!
//! AC1 (oracle half, transport half in the `mcp` lib
//! test `receta_toon_ink_delta_y_rechazos`): the
//! installed recipe evaluates bounded typed settings
//! through `evaluate_toon_recipe` and the reported
//! style delta is that Rust API's own.
//! AC2: discovery describes the recipe (descriptor,
//! inputs, capability requirements) and publishes
//! exactly the `recipe_toon_compact_max_bytes` limit
//! the TypeScript mirror carries.
//! AC3: unknown ids refuse `unknown_recipe`, and no
//! image byte or user shader text has a field to
//! travel in.

use saiakera::discovery::{
    DiscoveryGrant, RECIPE_TOON_COMPACT_MAX_BYTES, UNKNOWN_RECIPE, describe_recipe, limits_value,
    lookup_recipe, recipe_for_operation, recipe_ids, topic_value,
};
use saiakera::toon::{
    CARTOON_INK, INVALID_BAND_THRESHOLDS, INVALID_INK_WIDTH, PALETTE_NOT_ORDERED, RECIPE_ID,
    REFERENCE_HEIGHT, REFERENCE_WIDTH, SCHEMA, ToonSettings, UNKNOWN_TOON_LOOK,
    UNSUPPORTED_SETTING, cartoon_ink_settings, evaluate_toon_recipe, gradient_fixture,
    named_toon_settings, neutral_frame_digest,
};

fn fixture() -> saiakera::toon::ToonInputFrame {
    gradient_fixture(REFERENCE_WIDTH, REFERENCE_HEIGHT)
}

#[test]
fn sai193_discovery_describes_the_cartoon_ink_recipe() {
    let recipe = lookup_recipe("toon-ink").expect("canonical id resolves");
    assert_eq!(recipe.id, RECIPE_ID);
    assert_eq!(
        lookup_recipe("cartoon-ink")
            .expect("look name resolves as alias")
            .id,
        RECIPE_ID
    );
    assert_eq!(
        recipe_for_operation("toon-ink").expect("door").id,
        RECIPE_ID
    );
    assert!(recipe_ids().contains(&"toon-ink"));

    let grant = DiscoveryGrant::cli();
    let card = describe_recipe("toon-ink", &grant).expect("recipe describes");
    assert_eq!(card["kind"], "recipe");
    assert_eq!(card["recipe_id"], RECIPE_ID);
    assert_eq!(card["name"], RECIPE_ID);
    assert_eq!(card["operation"], "toon-ink");
    assert_eq!(card["descriptor"], CARTOON_INK);
    assert!(
        card["aliases"]
            .as_array()
            .expect("aliases")
            .iter()
            .any(|alias| alias == CARTOON_INK),
        "cartoon-ink published as alias: {card}"
    );
    let input_names: Vec<&str> = card["inputs"]
        .as_array()
        .expect("inputs")
        .iter()
        .filter_map(|input| input["name"].as_str())
        .collect();
    assert_eq!(
        input_names,
        ["settings", "capabilities", "images", "expected_revision"]
    );
    let errors: Vec<&str> = card["errors"]
        .as_array()
        .expect("errors")
        .iter()
        .filter_map(|error| error.as_str())
        .collect();
    for code in [
        UNKNOWN_RECIPE,
        "unsupported_toon_setting",
        "unknown_toon_look",
        INVALID_INK_WIDTH,
        "images_not_supported",
        "result_too_large",
    ] {
        assert!(errors.contains(&code), "errors publish {code}: {errors:?}");
    }
    assert_eq!(
        card["limits"]["recipe_toon_compact_max_bytes"],
        RECIPE_TOON_COMPACT_MAX_BYTES
    );
    assert_eq!(
        limits_value()["recipe_toon_compact_max_bytes"],
        RECIPE_TOON_COMPACT_MAX_BYTES
    );
    assert_eq!(limits_value()["unknown_recipe_code"], UNKNOWN_RECIPE);
    assert!(
        card["example"]
            .as_str()
            .expect("example")
            .contains(RECIPE_ID),
        "example reaches the door: {card}"
    );

    // The look name describes through the same door.
    let aliased = describe_recipe("cartoon-ink", &grant).expect("alias describes");
    assert_eq!(aliased["recipe_id"], RECIPE_ID);

    // Topic search names the recipe door.
    let topic = topic_value("cartoon ink toon bands silhouette", &grant);
    let results = topic["results"].as_array().expect("topic results");
    assert!(
        results
            .iter()
            .any(|entry| entry["name"] == RECIPE_ID && entry["kind"] == "recipe"),
        "topic names the toon door: {results:?}"
    );

    // AC3 (discovery half): unknown ids refuse typed.
    let unknown = describe_recipe("toon-bogus", &grant).unwrap_err();
    assert_eq!(unknown.code, UNKNOWN_RECIPE);
}

#[test]
fn sai193_oracle_delta_is_what_the_transport_publishes() {
    let settings = cartoon_ink_settings();
    let (oracle, frame) =
        evaluate_toon_recipe(&fixture(), &settings, &["ink", "bands"], Vec::new(), 0)
            .expect("installed recipe evaluates");
    assert_eq!(oracle.schema, SCHEMA);
    assert_eq!(oracle.recipe_id, RECIPE_ID);
    assert_eq!(oracle.look_id, CARTOON_INK);
    assert_eq!(oracle.settings_fingerprint, settings.fingerprint());
    assert_eq!(oracle.settings_fingerprint.len(), 64);
    assert_eq!(
        oracle.capability_requirements,
        ["cpu-meshview-native", "toon-bands", "ink-silhouette"]
    );
    let delta = &oracle.style_delta;
    assert!(delta.ink_px > 0, "ink paints on the fixture: {delta:?}");
    assert!(delta.subject_px > 0);
    assert!(delta.changed_px > 0);
    assert!(delta.palette_ordered);
    assert!(delta.band_counts.iter().sum::<u32>() > 0);
    assert!(delta.passes.iter().any(|p| p == "ink-silhouette"));
    assert!(delta.passes.iter().any(|p| p == "toon-bands"));
    assert!(delta.buffers.iter().any(|b| b == "ink-mask"));
    assert_eq!(oracle.simulation_steps_before, 0);
    assert_eq!(oracle.simulation_steps_after, 0);
    assert_eq!(oracle.simulation_steps_delta, 0);
    assert_eq!(oracle.device_run.status, "not_run");
    assert!(!oracle.device_run.user_shader_text);
    assert_eq!(frame.frame_digest().len(), 64);
    assert_ne!(frame.frame_digest(), neutral_frame_digest(&fixture()));

    // Disabling ink removes its pass, buffer and
    // capability from the same oracle the transport
    // wraps (AC2 capability requirements track settings).
    let mut off = cartoon_ink_settings();
    off.ink_width_ref_px = 0;
    off.crease_seams_enabled = false;
    off.part_seams_enabled = false;
    let (disabled, _) =
        evaluate_toon_recipe(&fixture(), &off, &["bands"], Vec::new(), 7).expect("ink off");
    assert_eq!(disabled.style_delta.ink_px, 0);
    assert_eq!(disabled.style_delta.passes, ["toon-bands"]);
    assert_eq!(disabled.style_delta.buffers, ["band-index"]);
    assert!(
        !disabled
            .capability_requirements
            .iter()
            .any(|c| c == "ink-silhouette")
    );
    assert_eq!(disabled.simulation_steps_delta, 0);
    assert_eq!(disabled.simulation_steps_before, 7);
}

#[test]
fn sai193_typed_settings_refuse_shader_text_and_unbounded_values() {
    // AC3: a shader-text field has no field to travel
    // in; the typed settings wire refuses it whole.
    let mut wire = serde_json::to_value(cartoon_ink_settings()).expect("settings serialize");
    wire["shader_text"] = serde_json::json!("void main() {}");
    assert!(
        serde_json::from_value::<ToonSettings>(wire).is_err(),
        "shader_text must refuse at the settings wire"
    );

    // Unbounded values refuse with the toon core codes.
    let mut wide = cartoon_ink_settings();
    wide.ink_width_ref_px = 99;
    assert_eq!(wide.validate().unwrap_err().code, INVALID_INK_WIDTH);

    let mut unordered = cartoon_ink_settings();
    unordered.palette_srgb = [[238, 240, 244], [152, 164, 196], [74, 84, 112]];
    assert_eq!(unordered.validate().unwrap_err().code, PALETTE_NOT_ORDERED);

    let mut crossed = cartoon_ink_settings();
    crossed.band_thresholds = [0.70, 0.35];
    assert_eq!(
        crossed.validate().unwrap_err().code,
        INVALID_BAND_THRESHOLDS
    );

    // Shader/halftone capability names refuse typed
    // before anything paints; unknown looks never
    // substitute silently.
    for name in ["shader", "custom_shader", "halftone"] {
        let err = evaluate_toon_recipe(&fixture(), &cartoon_ink_settings(), &[name], Vec::new(), 0)
            .unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_SETTING, "capability {name}");
    }
    assert_eq!(
        named_toon_settings("pop-art").unwrap_err().code,
        UNKNOWN_TOON_LOOK
    );

    // A typed settings edit (wider ink, edited palette)
    // rotates the fingerprint and the measured delta
    // with zero new simulation steps — the equality the
    // transport test asserts over the wire.
    let (base, _) = evaluate_toon_recipe(
        &fixture(),
        &cartoon_ink_settings(),
        &["ink", "bands"],
        Vec::new(),
        0,
    )
    .expect("base evaluation");
    let mut edited = cartoon_ink_settings();
    edited.ink_width_ref_px = 5;
    edited.palette_srgb[2] = [250, 248, 240];
    let (edited_result, _) =
        evaluate_toon_recipe(&fixture(), &edited, &["ink", "bands"], Vec::new(), 0)
            .expect("edited evaluation");
    assert_ne!(
        edited_result.settings_fingerprint, base.settings_fingerprint,
        "palette/width edits rotate the fingerprint"
    );
    assert!(
        edited_result.style_delta.ink_px > base.style_delta.ink_px,
        "declared 5 px paints more ink than 3 px: {} <= {}",
        edited_result.style_delta.ink_px,
        base.style_delta.ink_px
    );
    assert_eq!(edited_result.simulation_steps_delta, 0);

    // No image bytes ride the oracle result either:
    // digests and counts only.
    let text = serde_json::to_string(&edited_result).expect("result serializes");
    assert!(!text.contains("data:image"), "no image payload: {text}");
    assert!(
        !text.contains("\"shader_text\""),
        "no shader-text field: {text}"
    );
}
