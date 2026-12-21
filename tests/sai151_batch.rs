//! SAI-151 regression through the public API: twenty named
//! widths of one recipe from one batch request match twenty
//! single invocations at full precision (the first check),
//! the serialized summary and request keep their wire shape
//! (the shape the TypeScript SDK plans and parses), and a
//! 2 by 3 named-axes product yields the same six stable
//! identities the SDK test hardcodes independently.

use saiakera::geometry::Budget;
use saiakera::operation::OperationContext;
use saiakera::procedural::schema::{
    AnchorDef, Invocation, LengthExpr, ParamDef, ParamKind, ParamValue, PlacementSpec, RecipeDef,
    RecipeOp, ShapeTemplate,
};
use saiakera::procedural::{
    BatchRequest, DescriptorView, NamedAxis, ResolutionCache, VariantDelta, VariantRequest,
    evaluate_batch, resolve,
};
use saiakera::scene::Meter;
use std::collections::BTreeMap;

fn lit(value: f32) -> LengthExpr {
    LengthExpr::Literal(Meter(value))
}
fn pref(name: &str) -> LengthExpr {
    LengthExpr::Param(name.to_string())
}
fn length_param(name: &str, min: f32, max: f32, default: f32) -> ParamDef {
    ParamDef {
        name: name.to_string(),
        kind: ParamKind::Length {
            min: Meter(min),
            max: Meter(max),
        },
        default: Some(ParamValue::Length(Meter(default))),
    }
}

fn crate_box() -> RecipeDef {
    RecipeDef {
        version: 1,
        description: "Test crate".to_string(),
        provenance: "sai151 integration".to_string(),
        actor: None,
        parameters: vec![
            length_param("width", 0.10, 2.00, 0.70),
            length_param("height", 0.10, 2.00, 0.50),
            length_param("depth", 0.10, 2.00, 0.40),
        ],
        parts: vec![RecipeOp::Shape {
            part: "crate".to_string(),
            template: ShapeTemplate::Box {
                size: [pref("width"), pref("height"), pref("depth")],
            },
            placement: PlacementSpec {
                offset: [lit(0.0), pref("height"), lit(0.0)],
                ..PlacementSpec::default()
            },
        }],
        anchors: vec![AnchorDef {
            name: "front-top".to_string(),
            at: [pref("width"), pref("height"), pref("depth")],
            part: Some("crate".to_string()),
        }],
    }
}

fn catalog() -> BTreeMap<String, RecipeDef> {
    BTreeMap::from([("crate-box".to_string(), crate_box())])
}

fn variant(id: &str, width: f32) -> VariantRequest {
    VariantRequest {
        id: id.to_string(),
        delta: VariantDelta {
            parameters: BTreeMap::from([("width".to_string(), ParamValue::Length(Meter(width)))]),
            seed: None,
        },
    }
}

/// First check: twenty widths 0.60 m..0.79 m in one batch
/// match twenty single invocations — fingerprint, box
/// dimensions and placement translation bit-exact.
#[test]
fn twenty_widths_match_singles_through_public_api() {
    let catalog = catalog();
    let variants: Vec<VariantRequest> = (0..20)
        .map(|i| variant(&format!("w-{:03}", 60 + i), (60 + i) as f32 / 100.0))
        .collect();
    let request = BatchRequest {
        recipe_id: "crate-box".to_string(),
        base: Invocation::default(),
        variants,
    };
    let ctx = OperationContext::unlimited();
    let mut cache = ResolutionCache::new();
    let report = evaluate_batch(&catalog, &request, &Budget::default(), &ctx, &mut cache).unwrap();
    assert!(report.complete);
    assert_eq!(ctx.usage().calls.used, 1, "one host operation");

    for i in 0..20 {
        let width = (60 + i) as f32 / 100.0;
        let id = format!("w-{:03}", 60 + i);
        let observation = report.observation(&id).unwrap();
        let invocation = Invocation {
            parameters: BTreeMap::from([("width".to_string(), ParamValue::Length(Meter(width)))]),
            seed: 0,
        };
        let single = resolve(&catalog, "crate-box", &invocation, &Budget::default()).unwrap();
        assert_eq!(observation.fingerprint, single.fingerprint, "id {id}");
        let DescriptorView::Box { size } = observation.parts[0].descriptor.clone().unwrap() else {
            panic!("box descriptor for {id}");
        };
        assert_eq!(size[0].0.to_bits(), width.to_bits(), "width bits {id}");
        assert_eq!(size[1].0.to_bits(), 0.50f32.to_bits(), "height bits {id}");
        assert_eq!(
            observation.parts[0].placement_translation[1].0.to_bits(),
            single.parts[0].placement_translation[1].0.to_bits(),
            "placement bits {id}"
        );
        assert_eq!(
            report
                .detail(&observation.detail_handle)
                .unwrap()
                .fingerprint,
            single.fingerprint
        );
    }
}

/// The wire shape: the summary publishes schema, per-item
/// status/observation/failure and totals; a request written
/// in the SDK's JSON shape parses and evaluates.
#[test]
fn wire_shape_round_trips_for_the_sdk() {
    let catalog = catalog();
    let request = BatchRequest {
        recipe_id: "crate-box".to_string(),
        base: Invocation::default(),
        variants: vec![variant("ok-one", 0.6), variant("bad-one", 3.0)],
    };
    let ctx = OperationContext::unlimited();
    let mut cache = ResolutionCache::new();
    let report = evaluate_batch(&catalog, &request, &Budget::default(), &ctx, &mut cache).unwrap();
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["schema"], "saiakera.procedural-batch.v1");
    assert_eq!(value["complete"], false);
    assert_eq!(value["items"]["ok-one"]["status"], "ok");
    assert!(
        value["items"]["ok-one"]["observation"]["detail_handle"]
            .as_str()
            .unwrap()
            .starts_with("sai-batch-detail/v1:ok-one:")
    );
    assert_eq!(value["items"]["bad-one"]["status"], "error");
    assert_eq!(
        value["items"]["bad-one"]["error"]["code"],
        "invalid_parameter"
    );
    assert!(
        value["items"]["bad-one"]["error"]["path"]
            .as_str()
            .unwrap()
            .contains("bad-one")
    );
    assert_eq!(value["totals"]["requested"], 2);
    assert_eq!(value["totals"]["succeeded"], 1);
    assert_eq!(value["totals"]["failed"], 1);
    assert!(value.get("assets").is_none(), "summary is bounded");

    // The exact JSON spelling the SDK builder emits.
    let wire = r#"{
      "recipe_id": "crate-box",
      "base": {"parameters": {}, "seed": 0},
      "variants": [
        {"id": "w-060", "delta": {"parameters": {"width": {"length": 0.6}}}}
      ]
    }"#;
    let parsed: BatchRequest = serde_json::from_str(wire).unwrap();
    let report = evaluate_batch(&catalog, &parsed, &Budget::default(), &ctx, &mut cache).unwrap();
    assert!(report.complete);
    let observation = report.observation("w-060").unwrap();
    let ParamValue::Length(width) = observation.parameters["width"] else {
        panic!("width parameter");
    };
    assert_eq!(width.0.to_bits(), 0.6f32.to_bits());
}

/// AC5 through the public API: the 2 by 3 axes product
/// yields the six identities the SDK test expects, from
/// one base recipe.
#[test]
fn axes_product_identities_match_the_sdk_expectation() {
    let axes = vec![
        NamedAxis {
            parameter: "width".to_string(),
            values: vec![
                ParamValue::Length(Meter(0.60)),
                ParamValue::Length(Meter(0.80)),
            ],
        },
        NamedAxis {
            parameter: "height".to_string(),
            values: vec![
                ParamValue::Length(Meter(0.40)),
                ParamValue::Length(Meter(0.50)),
                ParamValue::Length(Meter(0.60)),
            ],
        },
    ];
    let request = BatchRequest::from_axes("crate-box", Invocation::default(), &axes).unwrap();
    let ids: Vec<&str> = request.variants.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "width-m3f19999a_height-m3ecccccd",
            "width-m3f19999a_height-m3f000000",
            "width-m3f19999a_height-m3f19999a",
            "width-m3f4ccccd_height-m3ecccccd",
            "width-m3f4ccccd_height-m3f000000",
            "width-m3f4ccccd_height-m3f19999a",
        ]
    );
    let catalog = catalog();
    let ctx = OperationContext::unlimited();
    let mut cache = ResolutionCache::new();
    let report = evaluate_batch(&catalog, &request, &Budget::default(), &ctx, &mut cache).unwrap();
    assert!(report.complete);
    assert_eq!(report.items.len(), 6);
    assert_eq!(report.recipe_id, "crate-box");
}
