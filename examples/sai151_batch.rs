//! SAI-151 example: twenty widths of one box recipe from
//! one batch request, checked against twenty single
//! invocations. Run with:
//!
//! `cargo run --release --locked --example sai151_batch`

use saiakera::geometry::Budget;
use saiakera::operation::OperationContext;
use saiakera::procedural::schema::{
    Invocation, LengthExpr, ParamDef, ParamKind, ParamValue, PlacementSpec, RecipeDef, RecipeOp,
    ShapeTemplate,
};
use saiakera::procedural::{
    BatchRequest, ResolutionCache, VariantDelta, VariantRequest, evaluate_batch, resolve,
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

fn main() {
    let catalog: BTreeMap<String, RecipeDef> = BTreeMap::from([(
        "crate-box".to_string(),
        RecipeDef {
            version: 1,
            description: "Example crate".to_string(),
            provenance: "sai151_batch example".to_string(),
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
            anchors: Vec::new(),
        },
    )]);

    let variants: Vec<VariantRequest> = (0..20)
        .map(|i| {
            let width = (60 + i) as f32 / 100.0;
            VariantRequest {
                id: format!("w-{:03}", 60 + i),
                delta: VariantDelta {
                    parameters: BTreeMap::from([(
                        "width".to_string(),
                        ParamValue::Length(Meter(width)),
                    )]),
                    seed: None,
                },
            }
        })
        .collect();
    let request = BatchRequest {
        recipe_id: "crate-box".to_string(),
        base: Invocation::default(),
        variants,
    };

    let ctx = OperationContext::unlimited();
    let mut cache = ResolutionCache::new();
    let report = evaluate_batch(&catalog, &request, &Budget::default(), &ctx, &mut cache)
        .expect("batch evaluates");

    println!(
        "batch_revision={} complete={} requested={} succeeded={} cache_hits={} visits={}",
        report.batch_revision,
        report.complete,
        report.totals.requested,
        report.totals.succeeded,
        report.totals.cache_hits,
        report.totals.visits,
    );
    for (id, outcome) in &report.items {
        let observation = outcome.observation().expect("all variants succeed");
        println!(
            "{id} fingerprint={} triangles={} resident_bytes={} cache_hit={}",
            observation.fingerprint,
            observation.triangles,
            observation.resident_bytes,
            observation.cache_hit,
        );
        // Every batch variant equals its single invocation.
        let width = observation.parts[0]
            .descriptor
            .clone()
            .map(|d| match d {
                saiakera::procedural::DescriptorView::Box { size } => size[0].0,
                _ => f32::NAN,
            })
            .unwrap_or(f32::NAN);
        let single = resolve(
            &catalog,
            "crate-box",
            &Invocation {
                parameters: BTreeMap::from([(
                    "width".to_string(),
                    ParamValue::Length(Meter(width)),
                )]),
                seed: 0,
            },
            &Budget::default(),
        )
        .expect("single resolves");
        assert_eq!(observation.fingerprint, single.fingerprint, "id {id}");
    }
    println!(
        "host operation: calls={} variants={}",
        ctx.usage().calls.used,
        ctx.usage().variants.used,
    );
}
