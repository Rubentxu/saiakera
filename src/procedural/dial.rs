//! The brass dial recipe (SAI-164, Orbe v2): a hollow ring with
//! a bevelled rim, turned from one brief typed recipe.
//!
//! [`dial_recipe`] is a single-part recipe over the
//! [`ShapeTemplate::Dial`](super::schema::ShapeTemplate::Dial)
//! template: the caller sets the inner and outer radii, the
//! thickness, the rim bevel and the segment count (the bounded
//! detail), and resolution turns the bevelled annulus profile
//! into indexed geometry with one closed seam and a hollow
//! centre — never a filled proxy. The cross-parameter limits
//! (outer radius above inner radius; bevel smaller than half
//! the thickness and half the radial width) are enforced at
//! resolution by
//! [`crate::geometry::bevelled_annulus_profile`], with the
//! violated limit named.
//!
//! The attachment anchors (`outer_rim`, `inner_rim`, `centre`)
//! are expressed in the same parameters, so editing any
//! parameter keeps every anchor — same name, same owning part —
//! and moves it with the rim it attaches to.

use super::catalog::RecipeCatalog;
use super::schema::{
    AnchorDef, CountExpr, LengthExpr, ParamDef, ParamKind, ParamValue, PlacementSpec,
    ProceduralError, RecipeDef, RecipeOp, ShapeTemplate,
};
use crate::geometry::{MAX_SEGMENTS, MIN_SEGMENTS};
use crate::scene::Meter;

/// Catalog id of the brass dial recipe.
pub const DIAL_ID: &str = "brass_dial";
/// Semantic part of the one dial rim.
pub const DIAL_PART: &str = "rim";
/// Anchor on the outer rim surface, at mid-thickness.
pub const DIAL_ANCHOR_OUTER: &str = "outer_rim";
/// Anchor on the inner rim surface, at mid-thickness.
pub const DIAL_ANCHOR_INNER: &str = "inner_rim";
/// Anchor at the centre of the hollow opening.
pub const DIAL_ANCHOR_CENTRE: &str = "centre";

fn param(name: &str) -> LengthExpr {
    LengthExpr::Param(name.to_string())
}

fn lit(value: f32) -> LengthExpr {
    LengthExpr::Literal(Meter(value))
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

/// The brass dial recipe: one bevelled hollow rim and its
/// attachment anchors, every dimension a typed parameter.
pub fn dial_recipe() -> RecipeDef {
    RecipeDef {
        version: 1,
        description: "Brass dial: a hollow annulus with a bevelled rim, turned about Y".to_string(),
        provenance: "SAI-164 preset recipe".to_string(),
        actor: None,
        parameters: vec![
            // A positive minimum keeps the centre hollow by
            // construction: no invocation can close the hole.
            length_param("inner_radius", 0.01, 5.0, 0.30),
            length_param("outer_radius", 0.05, 10.0, 0.50),
            length_param("thickness", 0.005, 2.0, 0.08),
            length_param("bevel", 0.0, 0.5, 0.015),
            ParamDef {
                name: "segments".to_string(),
                kind: ParamKind::Count {
                    min: MIN_SEGMENTS,
                    max: MAX_SEGMENTS,
                },
                default: Some(ParamValue::Count(48)),
            },
        ],
        parts: vec![RecipeOp::Shape {
            part: DIAL_PART.to_string(),
            template: ShapeTemplate::Dial {
                inner_radius: param("inner_radius"),
                outer_radius: param("outer_radius"),
                thickness: param("thickness"),
                bevel: param("bevel"),
                segments: CountExpr::Param("segments".to_string()),
            },
            placement: PlacementSpec::default(),
        }],
        anchors: vec![
            AnchorDef {
                name: DIAL_ANCHOR_OUTER.to_string(),
                at: [param("outer_radius"), lit(0.0), lit(0.0)],
                part: Some(DIAL_PART.to_string()),
            },
            AnchorDef {
                name: DIAL_ANCHOR_INNER.to_string(),
                at: [param("inner_radius"), lit(0.0), lit(0.0)],
                part: Some(DIAL_PART.to_string()),
            },
            AnchorDef {
                name: DIAL_ANCHOR_CENTRE.to_string(),
                at: [lit(0.0), lit(0.0), lit(0.0)],
                part: Some(DIAL_PART.to_string()),
            },
        ],
    }
}

/// The dial recipe catalog: the one brass dial registered once.
/// Registration validates the definition; a duplicate id is
/// rejected, never overridden.
pub fn dial_catalog() -> Result<RecipeCatalog, ProceduralError> {
    let mut catalog = RecipeCatalog::new();
    catalog.register(DIAL_ID, dial_recipe())?;
    Ok(catalog)
}
