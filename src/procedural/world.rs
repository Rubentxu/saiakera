//! Procedural world generators (SAI-074): the standard
//! environment, vehicle, creature and prop recipes, expressed
//! in the same data-only recipe language as SAI-071.
//!
//! Each family ships as one [`RecipeDef`] document under the
//! `standard/` catalog folder at the repository root:
//!
//! ```text
//! standard/environments/station.json      station set piece
//! standard/environments/road.json         road set piece + vehicle
//! standard/vehicles/boat.json             boat (hull, cabin, mast)
//! standard/vehicles/train.json            locomotive
//! standard/vehicles/road-vehicle.json     compact road vehicle
//! standard/creatures/sea-creature.json    original sea creature
//! standard/props/bench.json               platform bench prop
//! ```
//!
//! The recipes are pure data (SAI-071): typed, bounded
//! parameters in explicit units (lengths are [`Meter`],
//! counts are integers, scales dimensionless) resolving
//! deterministically to SAI-069 geometry with SAI-070 parts
//! and semantic anchors. No external asset is downloaded or
//! embedded: every mesh is generated locally by the resolver.
//!
//! ## Layout arithmetic
//!
//! The recipe language deliberately has no arithmetic between
//! parameters — a length field is a literal or one parameter
//! reference. Layouts that need a halved or negated extent
//! (a platform centred on the origin, a port/starboard pair)
//! therefore declare the offset itself as a typed length
//! parameter (negative ranges included), and the [`*Params`]
//! structs below compute those offsets from ergonomic totals
//! (a platform length, a beam) in plain Rust. Cross-parameter
//! proportions the recipe ranges cannot express (a column row
//! longer than its platform, a boat beam wider than its hull
//! allows, teeth wider than the jaw) are validated by those
//! structs before an invocation is built; ranges and units
//! are then re-checked by the resolver itself.
//!
//! ## Rig-ready parts and anchors
//!
//! Vehicle and creature parts are named semantic parts
//! (`wheel_front_left`, `rudder`, `jaw`, `fin_left`,
//! `tail_1`, …) so later articulation (SAI-085/SAI-086) can
//! bind bones to them without renaming. Creature and vehicle
//! anchors name joint points in asset-root space —
//! `jaw_pivot`, `tail_pivot_1`, `fin_left_pivot`,
//! `rudder_pivot`, the four wheel pivots — in the SAI-085
//! sense: the proximal joint point a bone rotation pivots
//! around. Anchors owned by a part report that part's
//! qualified id; compose-namespace anchors (the road's
//! vehicle mount, the station's bench) report `None`.
//!
//! ## Catalog integration
//!
//! [`load_standard_catalog`] reads the folder layout above
//! into a [`RecipeCatalog`] with the same strictness as the
//! SAI-060 folder resolver (only `<valid-id>.json` files,
//! symlink containment, one operation charge per file). The
//! loaded recipes also embed unchanged into the cinematic
//! [`Catalog`](crate::cinematic_composition::Catalog)
//! `recipes` map, so one catalog carries SAI-060 kinds and
//! SAI-071 recipes side by side.

use super::catalog::RecipeCatalog;
use super::schema::{
    AnchorDef, CountExpr, DUPLICATE_ID, INVALID_PARAMETER, INVALID_RECIPE, Invocation, LengthExpr,
    ParamDef, ParamKind, ParamValue, PlacementSpec, ProceduralError, RecipeDef, RecipeOp,
    ShapeTemplate,
};
use crate::cinematic_composition::{RecipeRef, valid_catalog_id};
use crate::operation::OperationContext;
use crate::procedural::ResolvedAsset;
use crate::scene::Meter;
use glam::{Mat3, Quat, Vec3};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Catalog id of the station environment recipe.
pub const STATION_ID: &str = "station";
/// Catalog id of the road environment recipe.
pub const ROAD_ID: &str = "road";
/// Catalog id of the boat vehicle recipe.
pub const BOAT_ID: &str = "boat";
/// Catalog id of the train vehicle recipe.
pub const TRAIN_ID: &str = "train";
/// Catalog id of the compact road vehicle recipe.
pub const ROAD_VEHICLE_ID: &str = "road-vehicle";
/// Catalog id of the sea creature recipe.
pub const SEA_CREATURE_ID: &str = "sea-creature";
/// Catalog id of the bench prop recipe.
pub const BENCH_ID: &str = "bench";

/// Subdirectories of the standard catalog, in loading order.
/// Each holds one `<id>.json` recipe document per file, the
/// id being the file stem.
pub const STANDARD_SUBDIRS: [&str; 4] = ["environments", "vehicles", "creatures", "props"];

const PROVENANCE: &str =
    "SAI-074 procedural world generator; original geometry generated locally, no external assets";

fn lit(value: f32) -> LengthExpr {
    LengthExpr::Literal(Meter(value))
}
fn pref(name: &str) -> LengthExpr {
    LengthExpr::Param(name.to_string())
}
fn l3(x: LengthExpr, y: LengthExpr, z: LengthExpr) -> [LengthExpr; 3] {
    [x, y, z]
}
fn lparam(name: &str, min: f32, max: f32, default: f32) -> ParamDef {
    ParamDef {
        name: name.to_string(),
        kind: ParamKind::Length {
            min: Meter(min),
            max: Meter(max),
        },
        default: Some(ParamValue::Length(Meter(default))),
    }
}
fn cparam(name: &str, min: u32, max: u32, default: u32) -> ParamDef {
    ParamDef {
        name: name.to_string(),
        kind: ParamKind::Count { min, max },
        default: Some(ParamValue::Count(default)),
    }
}
fn segs(value: u32) -> CountExpr {
    CountExpr::Literal(value)
}
fn place(offset: [LengthExpr; 3]) -> PlacementSpec {
    PlacementSpec {
        offset,
        pivot: None,
        rotation: None,
        scale: None,
    }
}
fn place_rot(offset: [LengthExpr; 3], rotation: [f32; 4]) -> PlacementSpec {
    PlacementSpec {
        offset,
        pivot: None,
        rotation: Some(rotation),
        scale: None,
    }
}
fn quat(axis: Vec3, radians: f32) -> [f32; 4] {
    {
        let q = Quat::from_axis_angle(axis, radians);
        [q.x, q.y, q.z, q.w]
    }
}
fn shape(part: &str, template: ShapeTemplate, placement: PlacementSpec) -> RecipeOp {
    RecipeOp::Shape {
        part: part.to_string(),
        template,
        placement,
    }
}
fn anchor(name: &str, at: [LengthExpr; 3], part: Option<&str>) -> AnchorDef {
    AnchorDef {
        name: name.to_string(),
        at,
        part: part.map(str::to_string),
    }
}
fn bad_proportion(message: String, path: &str) -> ProceduralError {
    ProceduralError::at(INVALID_PARAMETER, message, path.to_string())
}
fn check_finite(value: f32, name: &str) -> Result<(), ProceduralError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(bad_proportion(
            format!("parameter `{name}` must be a finite number"),
            &format!("parameters.{name}"),
        ))
    }
}

// ---------------------------------------------------------------------
// Bench prop (standard/props/bench.json)
// ---------------------------------------------------------------------

/// The bench prop recipe: seat, backrest and two legs as
/// named parts, dimensioned in meters. Composed by the
/// station environment.
pub fn bench_recipe() -> RecipeDef {
    RecipeDef {
        version: 1,
        description: "Platform bench prop: seat, backrest and legs".to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("seat_length", 0.9, 3.0, 1.8),
            lparam("seat_depth", 0.3, 0.8, 0.45),
            lparam("seat_height", 0.3, 0.7, 0.45),
            lparam("seat_thickness", 0.03, 0.12, 0.06),
            lparam("back_height", 0.15, 0.6, 0.35),
            lparam("back_z", -0.4, -0.05, -0.165),
            lparam("leg_x_pos", 0.3, 1.4, 0.78),
            lparam("leg_x_neg", -1.4, -0.3, -0.78),
        ],
        parts: vec![
            shape(
                "seat",
                ShapeTemplate::Box {
                    size: [
                        pref("seat_length"),
                        pref("seat_thickness"),
                        pref("seat_depth"),
                    ],
                },
                place(l3(lit(0.0), pref("seat_height"), lit(0.0))),
            ),
            shape(
                "backrest",
                ShapeTemplate::Box {
                    size: [pref("seat_length"), pref("back_height"), lit(0.05)],
                },
                place(l3(lit(0.0), pref("seat_height"), pref("back_z"))),
            ),
            shape(
                "leg_right",
                ShapeTemplate::Box {
                    size: [lit(0.08), pref("seat_height"), pref("seat_depth")],
                },
                place(l3(pref("leg_x_pos"), lit(0.0), lit(0.0))),
            ),
            shape(
                "leg_left",
                ShapeTemplate::Box {
                    size: [lit(0.08), pref("seat_height"), pref("seat_depth")],
                },
                place(l3(pref("leg_x_neg"), lit(0.0), lit(0.0))),
            ),
        ],
        anchors: vec![
            anchor(
                "seat_top",
                l3(lit(0.0), pref("seat_height"), lit(0.0)),
                Some("seat"),
            ),
            anchor("base_center", l3(lit(0.0), lit(0.0), lit(0.0)), None),
        ],
    }
}

// ---------------------------------------------------------------------
// Station environment (standard/environments/station.json)
// ---------------------------------------------------------------------

/// The station environment recipe: platform slab, a repeated
/// column row carrying a canopy, a tunnel mouth at the west
/// end, a repeated lamp row, a bench (composed prop), a sign
/// and a door frame as human scale cues. The asset root is
/// the platform centre at ground level; +X runs along the
/// platform, +Z across it (track side is -Z).
pub fn station_recipe() -> RecipeDef {
    RecipeDef {
        version: 1,
        description: "Station set piece: platform, columns, canopy, tunnel, lamps and scale cues"
            .to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("platform_x0", -30.0, -4.0, -12.0),
            lparam("platform_x1", 4.0, 30.0, 12.0),
            lparam("platform_z0", -5.0, -1.0, -2.0),
            lparam("platform_z1", 1.0, 5.0, 2.0),
            lparam("platform_height", 0.5, 2.5, 1.1),
            cparam("column_count", 2, 12, 5),
            lparam("column_spacing", 2.0, 8.0, 4.5),
            lparam("column_x0", -28.0, 10.0, -9.0),
            lparam("column_height", 1.5, 4.0, 2.6),
            lparam("column_center_y", 0.8, 4.5, 2.4),
            lparam("column_z", -2.5, -0.5, -1.4),
            lparam("column_radius", 0.08, 0.3, 0.15),
            lparam("canopy_length", 4.0, 58.0, 22.0),
            lparam("canopy_center_x", -5.0, 5.0, 0.0),
            lparam("canopy_depth", 2.0, 6.0, 3.6),
            lparam("canopy_y", 2.8, 6.0, 3.85),
            cparam("light_count", 2, 16, 6),
            lparam("light_spacing", 2.0, 8.0, 4.0),
            lparam("light_x0", -28.0, 10.0, -10.0),
            lparam("light_height", 2.5, 5.5, 3.35),
            lparam("lamp_radius", 0.08, 0.3, 0.15),
            lparam("tunnel_x", -29.0, 0.0, -9.5),
            lparam("tunnel_width", 2.5, 6.0, 4.0),
            lparam("tunnel_height", 2.2, 6.0, 3.8),
            lparam("tunnel_depth", 1.0, 4.0, 2.0),
            lparam("tunnel_center_y", 1.1, 3.0, 1.9),
            lparam("tunnel_z_pos", 1.45, 3.2, 2.2),
            lparam("tunnel_z_neg", -3.2, -1.45, -2.2),
            lparam("tunnel_lintel_y", 2.4, 6.5, 4.05),
            lparam("tunnel_mouth_x", -28.0, 5.0, -8.4),
            lparam("sign_center_y", 1.2, 3.5, 2.2),
            lparam("sign_board_y", 1.8, 4.5, 3.15),
            lparam("door_center_y", 1.2, 3.0, 2.1),
            lparam("door_head_y", 1.8, 4.0, 3.15),
        ],
        parts: vec![
            RecipeOp::Extrude {
                part: "platform".to_string(),
                profile: vec![
                    [pref("platform_x0"), pref("platform_z0")],
                    [pref("platform_x1"), pref("platform_z0")],
                    [pref("platform_x1"), pref("platform_z1")],
                    [pref("platform_x0"), pref("platform_z1")],
                ],
                depth: pref("platform_height"),
                twist: crate::procedural::AngleExpr::Literal(crate::geometry::Radian::ZERO),
                placement: PlacementSpec::default(),
            },
            RecipeOp::Repeat {
                part: "column".to_string(),
                template: ShapeTemplate::Cylinder {
                    radius: pref("column_radius"),
                    height: pref("column_height"),
                    segments: segs(12),
                },
                count: CountExpr::Param("column_count".to_string()),
                step: l3(pref("column_spacing"), lit(0.0), lit(0.0)),
                placement: place(l3(
                    pref("column_x0"),
                    pref("column_center_y"),
                    pref("column_z"),
                )),
            },
            shape(
                "canopy",
                ShapeTemplate::Box {
                    size: [pref("canopy_length"), lit(0.15), pref("canopy_depth")],
                },
                place(l3(pref("canopy_center_x"), pref("canopy_y"), lit(-0.3))),
            ),
            shape(
                "tunnel_wall_left",
                ShapeTemplate::Box {
                    size: [pref("tunnel_depth"), pref("tunnel_height"), lit(0.4)],
                },
                place(l3(
                    pref("tunnel_x"),
                    pref("tunnel_center_y"),
                    pref("tunnel_z_pos"),
                )),
            ),
            shape(
                "tunnel_wall_right",
                ShapeTemplate::Box {
                    size: [pref("tunnel_depth"), pref("tunnel_height"), lit(0.4)],
                },
                place(l3(
                    pref("tunnel_x"),
                    pref("tunnel_center_y"),
                    pref("tunnel_z_neg"),
                )),
            ),
            shape(
                "tunnel_lintel",
                ShapeTemplate::Box {
                    size: [pref("tunnel_depth"), lit(0.5), pref("tunnel_width")],
                },
                place(l3(pref("tunnel_x"), pref("tunnel_lintel_y"), lit(0.0))),
            ),
            shape(
                "tunnel_mouth",
                ShapeTemplate::Box {
                    size: [lit(0.2), pref("tunnel_height"), pref("tunnel_width")],
                },
                place(l3(
                    pref("tunnel_mouth_x"),
                    pref("tunnel_center_y"),
                    lit(0.0),
                )),
            ),
            RecipeOp::Repeat {
                part: "lamp".to_string(),
                template: ShapeTemplate::Sphere {
                    radius: pref("lamp_radius"),
                    segments: segs(12),
                    rings: segs(8),
                },
                count: CountExpr::Param("light_count".to_string()),
                step: l3(pref("light_spacing"), lit(0.0), lit(0.0)),
                placement: place(l3(pref("light_x0"), pref("light_height"), lit(0.0))),
            },
            RecipeOp::Compose {
                as_name: "bench".to_string(),
                recipe: RecipeRef::new(BENCH_ID),
                parameters: BTreeMap::new(),
                placement: place(l3(lit(3.0), pref("platform_height"), lit(1.2))),
                seed: None,
            },
            shape(
                "sign_post",
                ShapeTemplate::Cylinder {
                    radius: lit(0.04),
                    height: lit(2.2),
                    segments: segs(10),
                },
                place(l3(lit(6.0), pref("sign_center_y"), lit(-1.2))),
            ),
            shape(
                "sign_board",
                ShapeTemplate::Box {
                    size: [lit(1.2), lit(0.5), lit(0.05)],
                },
                place(l3(lit(6.0), pref("sign_board_y"), lit(-1.2))),
            ),
            shape(
                "door_jamb_left",
                ShapeTemplate::Box {
                    size: [lit(0.08), lit(2.0), lit(0.08)],
                },
                place(l3(lit(8.5), pref("door_center_y"), lit(1.45))),
            ),
            shape(
                "door_jamb_right",
                ShapeTemplate::Box {
                    size: [lit(0.08), lit(2.0), lit(0.08)],
                },
                place(l3(lit(8.5), pref("door_center_y"), lit(0.55))),
            ),
            shape(
                "door_head",
                ShapeTemplate::Box {
                    size: [lit(0.08), lit(0.1), lit(0.98)],
                },
                place(l3(lit(8.5), pref("door_head_y"), lit(1.0))),
            ),
        ],
        anchors: vec![
            anchor(
                "platform_top",
                l3(lit(0.0), pref("platform_height"), lit(0.0)),
                Some("platform"),
            ),
            anchor(
                "tunnel_mouth",
                l3(pref("tunnel_mouth_x"), pref("tunnel_height"), lit(0.0)),
                Some("tunnel_mouth"),
            ),
            anchor(
                "bench_mount",
                l3(lit(3.0), pref("platform_height"), lit(1.2)),
                Some("bench"),
            ),
            anchor(
                "sign_top",
                l3(lit(6.0), pref("sign_board_y"), lit(-1.2)),
                Some("sign_board"),
            ),
            anchor(
                "door_top",
                l3(lit(8.5), pref("door_head_y"), lit(1.0)),
                Some("door_head"),
            ),
        ],
    }
}

// ---------------------------------------------------------------------
// Road vehicle (standard/vehicles/road-vehicle.json)
// ---------------------------------------------------------------------

/// The compact road vehicle recipe: body, cabin and roof
/// boxes over four individually named wheel parts (so a later
/// rig can spin each wheel about its anchor). The asset root
/// is the ground contact centre; +X is forward.
pub fn road_vehicle_recipe() -> RecipeDef {
    let rot_x90 = quat(Vec3::X, std::f32::consts::FRAC_PI_2);
    let wheel = |part: &str, x: LengthExpr, z: LengthExpr| {
        shape(
            part,
            ShapeTemplate::Cylinder {
                radius: pref("wheel_radius"),
                height: pref("wheel_width"),
                segments: segs(16),
            },
            place_rot(l3(x, pref("wheel_radius"), z), rot_x90),
        )
    };
    RecipeDef {
        version: 1,
        description: "Compact road vehicle: body, cabin and four named wheels".to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("body_length", 2.5, 5.5, 4.2),
            lparam("body_width", 1.4, 2.2, 1.8),
            lparam("body_height", 0.35, 0.9, 0.6),
            lparam("body_center_y", 0.4, 1.0, 0.65),
            lparam("cabin_length", 1.2, 3.0, 2.0),
            lparam("cabin_width", 1.2, 2.0, 1.6),
            lparam("cabin_height", 0.35, 0.8, 0.55),
            lparam("cabin_center_y", 0.9, 1.6, 1.2),
            lparam("cabin_x", -1.0, 1.0, -0.3),
            lparam("roof_y", 1.0, 2.4, 1.515),
            lparam("wheel_radius", 0.2, 0.45, 0.33),
            lparam("wheel_width", 0.15, 0.3, 0.22),
            lparam("wheel_x_pos", 0.8, 2.4, 1.35),
            lparam("wheel_x_neg", -2.4, -0.8, -1.35),
            lparam("wheel_z_pos", 0.6, 1.1, 0.82),
            lparam("wheel_z_neg", -1.1, -0.6, -0.82),
        ],
        parts: vec![
            shape(
                "body",
                ShapeTemplate::Box {
                    size: [pref("body_length"), pref("body_height"), pref("body_width")],
                },
                place(l3(lit(0.0), pref("body_center_y"), lit(0.0))),
            ),
            shape(
                "cabin",
                ShapeTemplate::Box {
                    size: [
                        pref("cabin_length"),
                        pref("cabin_height"),
                        pref("cabin_width"),
                    ],
                },
                place(l3(pref("cabin_x"), pref("cabin_center_y"), lit(0.0))),
            ),
            shape(
                "roof",
                ShapeTemplate::Box {
                    size: [pref("cabin_length"), lit(0.08), pref("cabin_width")],
                },
                place(l3(pref("cabin_x"), pref("roof_y"), lit(0.0))),
            ),
            wheel("wheel_front_left", pref("wheel_x_pos"), pref("wheel_z_pos")),
            wheel(
                "wheel_front_right",
                pref("wheel_x_pos"),
                pref("wheel_z_neg"),
            ),
            wheel("wheel_rear_left", pref("wheel_x_neg"), pref("wheel_z_pos")),
            wheel("wheel_rear_right", pref("wheel_x_neg"), pref("wheel_z_neg")),
        ],
        anchors: vec![
            anchor("mount", l3(lit(0.0), lit(0.0), lit(0.0)), None),
            anchor(
                "wheel_front_left_pivot",
                l3(
                    pref("wheel_x_pos"),
                    pref("wheel_radius"),
                    pref("wheel_z_pos"),
                ),
                Some("wheel_front_left"),
            ),
            anchor(
                "wheel_front_right_pivot",
                l3(
                    pref("wheel_x_pos"),
                    pref("wheel_radius"),
                    pref("wheel_z_neg"),
                ),
                Some("wheel_front_right"),
            ),
            anchor(
                "wheel_rear_left_pivot",
                l3(
                    pref("wheel_x_neg"),
                    pref("wheel_radius"),
                    pref("wheel_z_pos"),
                ),
                Some("wheel_rear_left"),
            ),
            anchor(
                "wheel_rear_right_pivot",
                l3(
                    pref("wheel_x_neg"),
                    pref("wheel_radius"),
                    pref("wheel_z_neg"),
                ),
                Some("wheel_rear_right"),
            ),
        ],
    }
}

// ---------------------------------------------------------------------
// Road environment (standard/environments/road.json)
// ---------------------------------------------------------------------

/// The road environment recipe: an extruded roadway slab,
/// repeated centre lane dashes, edge lines, sidewalks, a
/// streetlight row and a composed road vehicle in the near
/// lane. The asset root is the road centre at ground level;
/// +X runs along the road.
pub fn road_recipe() -> RecipeDef {
    RecipeDef {
        version: 1,
        description: "Road set piece: slab, lane markings, sidewalks, streetlights and vehicle"
            .to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("road_x0", -100.0, -5.0, -30.0),
            lparam("road_x1", 5.0, 100.0, 30.0),
            lparam("road_z0", -7.0, -1.5, -3.5),
            lparam("road_z1", 1.5, 7.0, 3.5),
            lparam("slab_thickness", 0.05, 0.4, 0.15),
            lparam("road_length", 10.0, 200.0, 60.0),
            lparam("road_center_x", -5.0, 5.0, 0.0),
            cparam("marking_count", 3, 40, 12),
            lparam("marking_spacing", 2.0, 10.0, 5.0),
            lparam("marking_x0", -95.0, -5.0, -27.5),
            lparam("marking_length", 1.0, 4.0, 2.0),
            lparam("marking_width", 0.1, 0.3, 0.15),
            lparam("marking_y", 0.1, 0.5, 0.16),
            lparam("edge_z_pos", 1.4, 6.7, 3.2),
            lparam("edge_z_neg", -6.7, -1.4, -3.2),
            lparam("sidewalk_width", 0.5, 3.0, 1.5),
            lparam("sidewalk_y", 0.15, 0.6, 0.24),
            lparam("sidewalk_z_pos", 1.8, 10.0, 4.25),
            lparam("sidewalk_z_neg", -10.0, -1.8, -4.25),
            lparam("vehicle_x", -20.0, 20.0, 6.0),
            lparam("vehicle_z", -5.0, 5.0, -1.75),
            cparam("streetlight_count", 2, 10, 4),
            lparam("streetlight_spacing", 6.0, 30.0, 14.0),
            lparam("streetlight_x0", -90.0, -5.0, -21.0),
            lparam("streetlight_height", 3.0, 7.0, 4.5),
            lparam("streetlight_center_y", 1.5, 3.5, 2.25),
            lparam("streetlight_head_y", 3.5, 7.5, 4.6),
            lparam("streetlight_z", 2.0, 9.0, 4.3),
        ],
        parts: vec![
            RecipeOp::Extrude {
                part: "roadway".to_string(),
                profile: vec![
                    [pref("road_x0"), pref("road_z0")],
                    [pref("road_x1"), pref("road_z0")],
                    [pref("road_x1"), pref("road_z1")],
                    [pref("road_x0"), pref("road_z1")],
                ],
                depth: pref("slab_thickness"),
                twist: crate::procedural::AngleExpr::Literal(crate::geometry::Radian::ZERO),
                placement: PlacementSpec::default(),
            },
            shape(
                "sidewalk_right",
                ShapeTemplate::Box {
                    size: [pref("road_length"), lit(0.18), pref("sidewalk_width")],
                },
                place(l3(
                    pref("road_center_x"),
                    pref("sidewalk_y"),
                    pref("sidewalk_z_pos"),
                )),
            ),
            shape(
                "sidewalk_left",
                ShapeTemplate::Box {
                    size: [pref("road_length"), lit(0.18), pref("sidewalk_width")],
                },
                place(l3(
                    pref("road_center_x"),
                    pref("sidewalk_y"),
                    pref("sidewalk_z_neg"),
                )),
            ),
            RecipeOp::Repeat {
                part: "lane_dash".to_string(),
                template: ShapeTemplate::Box {
                    size: [pref("marking_length"), lit(0.02), pref("marking_width")],
                },
                count: CountExpr::Param("marking_count".to_string()),
                step: l3(pref("marking_spacing"), lit(0.0), lit(0.0)),
                placement: place(l3(pref("marking_x0"), pref("marking_y"), lit(0.0))),
            },
            shape(
                "edge_line_right",
                ShapeTemplate::Box {
                    size: [pref("road_length"), lit(0.02), lit(0.15)],
                },
                place(l3(
                    pref("road_center_x"),
                    pref("marking_y"),
                    pref("edge_z_pos"),
                )),
            ),
            shape(
                "edge_line_left",
                ShapeTemplate::Box {
                    size: [pref("road_length"), lit(0.02), lit(0.15)],
                },
                place(l3(
                    pref("road_center_x"),
                    pref("marking_y"),
                    pref("edge_z_neg"),
                )),
            ),
            RecipeOp::Repeat {
                part: "streetlight_post".to_string(),
                template: ShapeTemplate::Cylinder {
                    radius: lit(0.06),
                    height: pref("streetlight_height"),
                    segments: segs(8),
                },
                count: CountExpr::Param("streetlight_count".to_string()),
                step: l3(pref("streetlight_spacing"), lit(0.0), lit(0.0)),
                placement: place(l3(
                    pref("streetlight_x0"),
                    pref("streetlight_center_y"),
                    pref("streetlight_z"),
                )),
            },
            RecipeOp::Repeat {
                part: "streetlight_head".to_string(),
                template: ShapeTemplate::Sphere {
                    radius: lit(0.14),
                    segments: segs(10),
                    rings: segs(8),
                },
                count: CountExpr::Param("streetlight_count".to_string()),
                step: l3(pref("streetlight_spacing"), lit(0.0), lit(0.0)),
                placement: place(l3(
                    pref("streetlight_x0"),
                    pref("streetlight_head_y"),
                    pref("streetlight_z"),
                )),
            },
            RecipeOp::Compose {
                as_name: "vehicle".to_string(),
                recipe: RecipeRef::new(ROAD_VEHICLE_ID),
                parameters: BTreeMap::new(),
                placement: place(l3(pref("vehicle_x"), lit(0.0), pref("vehicle_z"))),
                seed: None,
            },
        ],
        anchors: vec![
            anchor("road_center", l3(lit(0.0), lit(0.0), lit(0.0)), None),
            anchor(
                "vehicle_mount",
                l3(pref("vehicle_x"), lit(0.0), pref("vehicle_z")),
                Some("vehicle"),
            ),
            anchor(
                "road_start",
                l3(pref("road_x0"), lit(0.0), pref("road_z0")),
                None,
            ),
        ],
    }
}

// ---------------------------------------------------------------------
// Boat (standard/vehicles/boat.json)
// ---------------------------------------------------------------------

/// The boat vehicle recipe: an extruded plan-view hull with a
/// pointed bow, deck strip, cabin with roof, mast, boom,
/// furled sail, keel and rudder as named parts. The asset
/// root is the keel-bottom centre; +X is forward (bow), the
/// deck sits at `hull_depth`. The rudder pivots about its
/// anchor, ready for steering articulation.
pub fn boat_recipe() -> RecipeDef {
    let rot_z90 = quat(Vec3::Z, std::f32::consts::FRAC_PI_2);
    RecipeDef {
        version: 1,
        description: "Boat: extruded hull, cabin, mast, boom, sail and rudder".to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("hull_x0", -8.0, -1.5, -3.5),
            lparam("hull_x1", 1.5, 8.0, 3.5),
            lparam("hull_xs", -3.0, 4.5, 1.2),
            lparam("hull_z0", -2.0, -0.4, -1.2),
            lparam("hull_z1", 0.4, 2.0, 1.2),
            lparam("hull_depth", 0.3, 2.0, 1.0),
            lparam("deck_length", 2.0, 12.0, 4.7),
            lparam("deck_width", 0.7, 3.8, 2.1),
            lparam("deck_x", -5.0, 5.0, -1.15),
            lparam("deck_y", 0.35, 2.4, 1.04),
            lparam("cabin_length", 1.0, 3.5, 2.2),
            lparam("cabin_width", 0.7, 3.0, 1.6),
            lparam("cabin_height", 0.5, 2.0, 1.1),
            lparam("cabin_x", -2.5, 2.5, -0.8),
            lparam("cabin_y", 0.8, 3.0, 1.55),
            lparam("cabin_door_x", -2.5, 3.0, 0.35),
            lparam("roof_length", 1.2, 4.0, 2.5),
            lparam("roof_width", 0.9, 3.4, 1.9),
            lparam("roof_y", 1.2, 3.6, 2.18),
            lparam("mast_height", 2.0, 7.0, 4.5),
            lparam("mast_radius", 0.03, 0.09, 0.05),
            lparam("mast_x", -1.0, 4.0, 1.2),
            lparam("mast_center_y", 1.2, 5.5, 3.25),
            lparam("mast_top_y", 2.4, 9.0, 5.5),
            lparam("boom_end_x", -6.0, 3.0, -1.2),
            lparam("boom_y", 0.8, 3.0, 1.7),
            lparam("sail_length", 0.8, 3.5, 2.1),
            lparam("sail_center_x", -3.0, 3.5, 0.0),
            lparam("rudder_height", 0.4, 1.5, 0.8),
            lparam("rudder_x", -9.0, -1.8, -3.75),
            lparam("rudder_y", 0.2, 1.2, 0.5),
            lparam("keel_length", 3.0, 14.0, 5.5),
            lparam("keel_x", -3.0, 3.0, -0.3),
        ],
        parts: vec![
            RecipeOp::Extrude {
                part: "hull".to_string(),
                profile: vec![
                    [pref("hull_x0"), pref("hull_z0")],
                    [pref("hull_xs"), pref("hull_z0")],
                    [pref("hull_x1"), lit(0.0)],
                    [pref("hull_xs"), pref("hull_z1")],
                    [pref("hull_x0"), pref("hull_z1")],
                ],
                depth: pref("hull_depth"),
                twist: crate::procedural::AngleExpr::Literal(crate::geometry::Radian::ZERO),
                placement: PlacementSpec::default(),
            },
            shape(
                "deck",
                ShapeTemplate::Box {
                    size: [pref("deck_length"), lit(0.08), pref("deck_width")],
                },
                place(l3(pref("deck_x"), pref("deck_y"), lit(0.0))),
            ),
            shape(
                "keel",
                ShapeTemplate::Box {
                    size: [pref("keel_length"), lit(0.35), lit(0.08)],
                },
                place(l3(pref("keel_x"), lit(-0.15), lit(0.0))),
            ),
            shape(
                "cabin",
                ShapeTemplate::Box {
                    size: [
                        pref("cabin_length"),
                        pref("cabin_height"),
                        pref("cabin_width"),
                    ],
                },
                place(l3(pref("cabin_x"), pref("cabin_y"), lit(0.0))),
            ),
            shape(
                "cabin_roof",
                ShapeTemplate::Box {
                    size: [pref("roof_length"), lit(0.1), pref("roof_width")],
                },
                place(l3(pref("cabin_x"), pref("roof_y"), lit(0.0))),
            ),
            shape(
                "mast",
                ShapeTemplate::Cylinder {
                    radius: pref("mast_radius"),
                    height: pref("mast_height"),
                    segments: segs(10),
                },
                place(l3(pref("mast_x"), pref("mast_center_y"), lit(0.0))),
            ),
            RecipeOp::Rod {
                part: "boom".to_string(),
                from: l3(pref("mast_x"), pref("boom_y"), lit(0.0)),
                to: l3(pref("boom_end_x"), pref("boom_y"), lit(0.0)),
                radius: lit(0.035),
                segments: segs(8),
                placement: PlacementSpec::default(),
            },
            shape(
                "sail_furl",
                ShapeTemplate::Capsule {
                    radius: lit(0.09),
                    length: pref("sail_length"),
                    segments: segs(10),
                    hemisphere_rings: segs(6),
                },
                place_rot(l3(pref("sail_center_x"), pref("boom_y"), lit(0.0)), rot_z90),
            ),
            shape(
                "rudder",
                ShapeTemplate::Box {
                    size: [lit(0.45), pref("rudder_height"), lit(0.06)],
                },
                place(l3(pref("rudder_x"), pref("rudder_y"), lit(0.0))),
            ),
        ],
        anchors: vec![
            anchor(
                "bow",
                l3(pref("hull_x1"), pref("hull_depth"), lit(0.0)),
                Some("hull"),
            ),
            anchor(
                "stern",
                l3(pref("hull_x0"), pref("hull_depth"), lit(0.0)),
                Some("hull"),
            ),
            anchor(
                "rudder_pivot",
                l3(pref("rudder_x"), pref("rudder_y"), lit(0.0)),
                Some("rudder"),
            ),
            anchor(
                "mast_top",
                l3(pref("mast_x"), pref("mast_top_y"), lit(0.0)),
                Some("mast"),
            ),
            anchor(
                "cabin_door",
                l3(pref("cabin_door_x"), pref("cabin_y"), pref("cabin_width")),
                Some("cabin"),
            ),
        ],
    }
}

// ---------------------------------------------------------------------
// Train (standard/vehicles/train.json)
// ---------------------------------------------------------------------

/// The train vehicle recipe: frame, boiler cylinder with
/// smokebox, chimney and steam dome, cab with roof,
/// cowcatcher cone and two repeated wheel rows as named
/// parts. The asset root is the track centre at ground
/// level; +X is forward. Coupler anchors mark the two ends.
pub fn train_recipe() -> RecipeDef {
    let rot_z90 = quat(Vec3::Z, std::f32::consts::FRAC_PI_2);
    let rot_zm90 = quat(Vec3::Z, -std::f32::consts::FRAC_PI_2);
    let rot_x90 = quat(Vec3::X, std::f32::consts::FRAC_PI_2);
    RecipeDef {
        version: 1,
        description: "Locomotive: boiler, cab, chimney, cowcatcher and wheel rows".to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("loco_length", 5.0, 20.0, 11.0),
            lparam("body_width", 2.0, 3.2, 2.8),
            lparam("frame_y", 0.7, 1.3, 0.95),
            lparam("boiler_radius", 0.6, 1.2, 0.85),
            lparam("boiler_length", 3.0, 9.0, 5.5),
            lparam("boiler_center_y", 1.2, 2.2, 1.7),
            lparam("boiler_x", -1.0, 5.0, 1.65),
            lparam("smokebox_radius", 0.55, 1.15, 0.8),
            lparam("smokebox_x", 2.0, 9.5, 4.6),
            lparam("chimney_height", 0.5, 1.5, 0.9),
            lparam("chimney_x", 1.5, 8.0, 3.8),
            lparam("chimney_center_y", 2.0, 3.8, 2.9),
            lparam("chimney_lip_y", 2.4, 4.2, 3.45),
            lparam("dome_x", 0.0, 6.0, 2.2),
            lparam("dome_y", 1.8, 3.2, 2.55),
            lparam("cab_length", 2.0, 4.0, 2.8),
            lparam("cab_height", 1.8, 3.0, 2.4),
            lparam("cab_center_y", 1.6, 2.8, 2.2),
            lparam("cab_x", -8.0, -1.0, -3.2),
            lparam("roof_length", 2.2, 4.4, 3.1),
            lparam("roof_width", 2.2, 3.5, 3.1),
            lparam("roof_y", 2.6, 4.0, 3.48),
            lparam("wheel_radius", 0.4, 0.9, 0.65),
            cparam("wheel_count", 2, 4, 3),
            lparam("wheel_spacing", 1.4, 3.5, 2.4),
            lparam("wheel_x0", -9.0, -1.0, -3.6),
            lparam("wheel_z_pos", 0.9, 1.6, 1.25),
            lparam("wheel_z_neg", -1.6, -0.9, -1.25),
            lparam("cowcatcher_radius", 0.8, 1.8, 1.3),
            lparam("cowcatcher_height", 0.8, 2.5, 1.6),
            lparam("cowcatcher_x", 3.0, 10.5, 6.1),
            lparam("cowcatcher_y", 0.4, 1.4, 0.8),
            lparam("coupler_front_x", 2.6, 10.2, 5.7),
            lparam("coupler_rear_x", -10.2, -2.6, -5.7),
        ],
        parts: vec![
            shape(
                "frame",
                ShapeTemplate::Box {
                    size: [pref("loco_length"), lit(0.35), pref("body_width")],
                },
                place(l3(lit(0.0), pref("frame_y"), lit(0.0))),
            ),
            shape(
                "boiler",
                ShapeTemplate::Cylinder {
                    radius: pref("boiler_radius"),
                    height: pref("boiler_length"),
                    segments: segs(20),
                },
                place_rot(
                    l3(pref("boiler_x"), pref("boiler_center_y"), lit(0.0)),
                    rot_z90,
                ),
            ),
            shape(
                "smokebox",
                ShapeTemplate::Cylinder {
                    radius: pref("smokebox_radius"),
                    height: lit(0.5),
                    segments: segs(20),
                },
                place_rot(
                    l3(pref("smokebox_x"), pref("boiler_center_y"), lit(0.0)),
                    rot_z90,
                ),
            ),
            shape(
                "chimney",
                ShapeTemplate::Cylinder {
                    radius: lit(0.18),
                    height: pref("chimney_height"),
                    segments: segs(12),
                },
                place(l3(pref("chimney_x"), pref("chimney_center_y"), lit(0.0))),
            ),
            shape(
                "chimney_lip",
                ShapeTemplate::Cone {
                    radius: lit(0.3),
                    height: lit(0.35),
                    segments: segs(12),
                },
                place(l3(pref("chimney_x"), pref("chimney_lip_y"), lit(0.0))),
            ),
            shape(
                "steam_dome",
                ShapeTemplate::Sphere {
                    radius: lit(0.35),
                    segments: segs(14),
                    rings: segs(10),
                },
                place(l3(pref("dome_x"), pref("dome_y"), lit(0.0))),
            ),
            shape(
                "cab",
                ShapeTemplate::Box {
                    size: [pref("cab_length"), pref("cab_height"), pref("body_width")],
                },
                place(l3(pref("cab_x"), pref("cab_center_y"), lit(0.0))),
            ),
            shape(
                "cab_roof",
                ShapeTemplate::Box {
                    size: [pref("roof_length"), lit(0.15), pref("roof_width")],
                },
                place(l3(pref("cab_x"), pref("roof_y"), lit(0.0))),
            ),
            shape(
                "cowcatcher",
                ShapeTemplate::Cone {
                    radius: pref("cowcatcher_radius"),
                    height: pref("cowcatcher_height"),
                    segments: segs(16),
                },
                place_rot(
                    l3(pref("cowcatcher_x"), pref("cowcatcher_y"), lit(0.0)),
                    rot_zm90,
                ),
            ),
            RecipeOp::Repeat {
                part: "wheel_left".to_string(),
                template: ShapeTemplate::Cylinder {
                    radius: pref("wheel_radius"),
                    height: lit(0.18),
                    segments: segs(16),
                },
                count: CountExpr::Param("wheel_count".to_string()),
                step: l3(pref("wheel_spacing"), lit(0.0), lit(0.0)),
                placement: place_rot(
                    l3(pref("wheel_x0"), pref("wheel_radius"), pref("wheel_z_pos")),
                    rot_x90,
                ),
            },
            RecipeOp::Repeat {
                part: "wheel_right".to_string(),
                template: ShapeTemplate::Cylinder {
                    radius: pref("wheel_radius"),
                    height: lit(0.18),
                    segments: segs(16),
                },
                count: CountExpr::Param("wheel_count".to_string()),
                step: l3(pref("wheel_spacing"), lit(0.0), lit(0.0)),
                placement: place_rot(
                    l3(pref("wheel_x0"), pref("wheel_radius"), pref("wheel_z_neg")),
                    rot_x90,
                ),
            },
        ],
        anchors: vec![
            anchor(
                "coupler_front",
                l3(pref("coupler_front_x"), pref("frame_y"), lit(0.0)),
                Some("frame"),
            ),
            anchor(
                "coupler_rear",
                l3(pref("coupler_rear_x"), pref("frame_y"), lit(0.0)),
                Some("frame"),
            ),
            anchor(
                "boiler_axis",
                l3(pref("boiler_x"), pref("boiler_center_y"), lit(0.0)),
                Some("boiler"),
            ),
        ],
    }
}

// ---------------------------------------------------------------------
// Sea creature (standard/creatures/sea-creature.json)
// ---------------------------------------------------------------------

/// The original sea creature recipe: ellipsoid body and head,
/// two eyes, a hinged jaw box with repeated upper and lower
/// cone teeth, pectoral fins, an extruded dorsal fin, two
/// tail-stock capsules and twin flukes. Parts are structured
/// for rig attachment (SAI-085/SAI-086): `jaw_pivot`,
/// `fin_left_pivot`/`fin_right_pivot` and `tail_pivot_1`/
/// `tail_pivot_2` anchors sit at the proximal joint points a
/// bone rotation pivots around, and each anchor is owned by
/// the part it articulates. The asset root is the body
/// centre; +X is forward (head).
pub fn sea_creature_recipe() -> RecipeDef {
    let rot_z90 = quat(Vec3::Z, std::f32::consts::FRAC_PI_2);
    let rot_z180 = quat(Vec3::Z, std::f32::consts::PI);
    let rot_xm90 = quat(Vec3::X, -std::f32::consts::FRAC_PI_2);
    let fin_sweep: f32 = 25.0f32.to_radians();
    let fluke_sweep: f32 = 35.0f32.to_radians();
    RecipeDef {
        version: 1,
        description: "Original sea creature: body, head, eyes, jaw, repeated teeth, fins and tail"
            .to_string(),
        provenance: PROVENANCE.to_string(),
        actor: None,
        parameters: vec![
            lparam("body_rx", 1.0, 4.0, 2.2),
            lparam("body_ry", 0.4, 1.5, 0.85),
            lparam("body_rz", 0.4, 1.5, 0.75),
            lparam("head_rx", 0.5, 1.5, 0.9),
            lparam("head_ry", 0.35, 1.2, 0.7),
            lparam("head_rz", 0.35, 1.2, 0.65),
            lparam("head_x", 0.8, 3.5, 2.0),
            lparam("head_y", -0.3, 0.5, 0.1),
            lparam("eye_radius", 0.08, 0.2, 0.12),
            lparam("eye_x", 1.2, 3.5, 2.6),
            lparam("eye_y", 0.0, 0.8, 0.35),
            lparam("eye_z_pos", 0.25, 1.1, 0.55),
            lparam("eye_z_neg", -1.1, -0.25, -0.55),
            lparam("jaw_length", 0.6, 1.8, 1.1),
            lparam("jaw_width", 0.6, 2.0, 1.1),
            lparam("jaw_height", 0.15, 0.5, 0.28),
            lparam("jaw_x", 1.2, 3.8, 2.5),
            lparam("jaw_y", -1.0, -0.1, -0.45),
            lparam("jaw_pivot_x", 0.8, 3.0, 2.05),
            cparam("tooth_count", 4, 16, 8),
            lparam("tooth_radius", 0.03, 0.09, 0.05),
            lparam("tooth_height", 0.08, 0.25, 0.15),
            lparam("tooth_spacing", 0.08, 0.3, 0.14),
            lparam("tooth_x", 1.8, 4.0, 2.95),
            lparam("lower_tooth_x", 1.6, 3.8, 2.8),
            lparam("tooth_z0", -2.2, -0.2, -0.49),
            lparam("upper_tooth_y", -0.8, 0.0, -0.3),
            lparam("lower_tooth_y", -0.9, 0.1, -0.24),
            lparam("fin_rx", 0.4, 1.2, 0.8),
            lparam("fin_rz", 0.15, 0.6, 0.35),
            lparam("fin_x", -1.0, 2.5, 0.9),
            lparam("fin_y", -1.2, 0.2, -0.5),
            lparam("fin_z_pos", 0.5, 1.8, 0.95),
            lparam("fin_z_neg", -1.8, -0.5, -0.95),
            lparam("dorsal_x", -3.0, 1.5, -0.2),
            lparam("dorsal_base_y", 0.25, 1.35, 0.7),
            lparam("dorsal_thickness", 0.04, 0.15, 0.08),
            lparam("tail1_r", 0.25, 0.7, 0.42),
            lparam("tail1_len", 0.6, 2.0, 1.1),
            lparam("tail1_x", -5.0, -1.0, -2.4),
            lparam("tail2_r", 0.15, 0.5, 0.3),
            lparam("tail2_len", 0.5, 1.6, 0.9),
            lparam("tail2_x", -6.0, -2.0, -3.2),
            lparam("fluke_x", -7.0, -2.5, -3.95),
            lparam("fluke_z_pos", 0.2, 0.9, 0.45),
            lparam("fluke_z_neg", -0.9, -0.2, -0.45),
        ],
        parts: vec![
            shape(
                "body",
                ShapeTemplate::Ellipsoid {
                    radii: [pref("body_rx"), pref("body_ry"), pref("body_rz")],
                    segments: segs(20),
                    rings: segs(14),
                },
                PlacementSpec::default(),
            ),
            shape(
                "head",
                ShapeTemplate::Ellipsoid {
                    radii: [pref("head_rx"), pref("head_ry"), pref("head_rz")],
                    segments: segs(16),
                    rings: segs(12),
                },
                place(l3(pref("head_x"), pref("head_y"), lit(0.0))),
            ),
            shape(
                "eye_left",
                ShapeTemplate::Sphere {
                    radius: pref("eye_radius"),
                    segments: segs(12),
                    rings: segs(10),
                },
                place(l3(pref("eye_x"), pref("eye_y"), pref("eye_z_pos"))),
            ),
            shape(
                "eye_right",
                ShapeTemplate::Sphere {
                    radius: pref("eye_radius"),
                    segments: segs(12),
                    rings: segs(10),
                },
                place(l3(pref("eye_x"), pref("eye_y"), pref("eye_z_neg"))),
            ),
            shape(
                "jaw",
                ShapeTemplate::Box {
                    size: [pref("jaw_length"), pref("jaw_height"), pref("jaw_width")],
                },
                place(l3(pref("jaw_x"), pref("jaw_y"), lit(0.0))),
            ),
            RecipeOp::Repeat {
                part: "upper_tooth".to_string(),
                template: ShapeTemplate::Cone {
                    radius: pref("tooth_radius"),
                    height: pref("tooth_height"),
                    segments: segs(8),
                },
                count: CountExpr::Param("tooth_count".to_string()),
                step: l3(lit(0.0), lit(0.0), pref("tooth_spacing")),
                placement: place_rot(
                    l3(pref("tooth_x"), pref("upper_tooth_y"), pref("tooth_z0")),
                    rot_z180,
                ),
            },
            RecipeOp::Repeat {
                part: "lower_tooth".to_string(),
                template: ShapeTemplate::Cone {
                    radius: pref("tooth_radius"),
                    height: pref("tooth_height"),
                    segments: segs(8),
                },
                count: CountExpr::Param("tooth_count".to_string()),
                step: l3(lit(0.0), lit(0.0), pref("tooth_spacing")),
                placement: place(l3(
                    pref("lower_tooth_x"),
                    pref("lower_tooth_y"),
                    pref("tooth_z0"),
                )),
            },
            shape(
                "fin_left",
                ShapeTemplate::Ellipsoid {
                    radii: [pref("fin_rx"), lit(0.08), pref("fin_rz")],
                    segments: segs(14),
                    rings: segs(10),
                },
                place_rot(
                    l3(pref("fin_x"), pref("fin_y"), pref("fin_z_pos")),
                    quat(Vec3::Y, -fin_sweep),
                ),
            ),
            shape(
                "fin_right",
                ShapeTemplate::Ellipsoid {
                    radii: [pref("fin_rx"), lit(0.08), pref("fin_rz")],
                    segments: segs(14),
                    rings: segs(10),
                },
                place_rot(
                    l3(pref("fin_x"), pref("fin_y"), pref("fin_z_neg")),
                    quat(Vec3::Y, fin_sweep),
                ),
            ),
            RecipeOp::Extrude {
                part: "dorsal_fin".to_string(),
                profile: vec![
                    [lit(-0.9), lit(0.0)],
                    [lit(0.7), lit(0.0)],
                    [lit(-0.1), lit(0.55)],
                ],
                depth: pref("dorsal_thickness"),
                twist: crate::procedural::AngleExpr::Literal(crate::geometry::Radian::ZERO),
                placement: place_rot(
                    l3(pref("dorsal_x"), pref("dorsal_base_y"), lit(0.0)),
                    rot_xm90,
                ),
            },
            shape(
                "tail_1",
                ShapeTemplate::Capsule {
                    radius: pref("tail1_r"),
                    length: pref("tail1_len"),
                    segments: segs(14),
                    hemisphere_rings: segs(8),
                },
                place_rot(l3(pref("tail1_x"), lit(0.0), lit(0.0)), rot_z90),
            ),
            shape(
                "tail_2",
                ShapeTemplate::Capsule {
                    radius: pref("tail2_r"),
                    length: pref("tail2_len"),
                    segments: segs(14),
                    hemisphere_rings: segs(8),
                },
                place_rot(l3(pref("tail2_x"), lit(0.0), lit(0.0)), rot_z90),
            ),
            shape(
                "fluke_left",
                ShapeTemplate::Ellipsoid {
                    radii: [lit(0.55), lit(0.07), lit(0.4)],
                    segments: segs(14),
                    rings: segs(10),
                },
                place_rot(
                    l3(pref("fluke_x"), lit(0.0), pref("fluke_z_pos")),
                    quat(Vec3::Y, -fluke_sweep),
                ),
            ),
            shape(
                "fluke_right",
                ShapeTemplate::Ellipsoid {
                    radii: [lit(0.55), lit(0.07), lit(0.4)],
                    segments: segs(14),
                    rings: segs(10),
                },
                place_rot(
                    l3(pref("fluke_x"), lit(0.0), pref("fluke_z_neg")),
                    quat(Vec3::Y, fluke_sweep),
                ),
            ),
        ],
        anchors: vec![
            anchor(
                "head",
                l3(pref("head_x"), pref("head_y"), lit(0.0)),
                Some("head"),
            ),
            anchor(
                "jaw_pivot",
                l3(pref("jaw_pivot_x"), pref("jaw_y"), lit(0.0)),
                Some("jaw"),
            ),
            anchor(
                "eye_left",
                l3(pref("eye_x"), pref("eye_y"), pref("eye_z_pos")),
                Some("eye_left"),
            ),
            anchor(
                "eye_right",
                l3(pref("eye_x"), pref("eye_y"), pref("eye_z_neg")),
                Some("eye_right"),
            ),
            anchor(
                "fin_left_pivot",
                l3(pref("fin_x"), pref("fin_y"), pref("fin_z_pos")),
                Some("fin_left"),
            ),
            anchor(
                "fin_right_pivot",
                l3(pref("fin_x"), pref("fin_y"), pref("fin_z_neg")),
                Some("fin_right"),
            ),
            anchor(
                "tail_pivot_1",
                l3(pref("tail1_x"), lit(0.0), lit(0.0)),
                Some("tail_1"),
            ),
            anchor(
                "tail_pivot_2",
                l3(pref("tail2_x"), lit(0.0), lit(0.0)),
                Some("tail_2"),
            ),
            anchor(
                "dorsal_fin",
                l3(pref("dorsal_x"), pref("dorsal_base_y"), lit(0.0)),
                Some("dorsal_fin"),
            ),
        ],
    }
}

/// Every standard recipe with its catalog id and folder, in
/// deterministic order — the single list the `standard/`
/// documents, the loader tests and any embedding catalog
/// share, so the JSON files and these builders cannot drift
/// apart unnoticed (a test compares them).
pub fn standard_recipes() -> Vec<(&'static str, &'static str, RecipeDef)> {
    vec![
        ("environments", STATION_ID, station_recipe()),
        ("environments", ROAD_ID, road_recipe()),
        ("vehicles", BOAT_ID, boat_recipe()),
        ("vehicles", TRAIN_ID, train_recipe()),
        ("vehicles", ROAD_VEHICLE_ID, road_vehicle_recipe()),
        ("creatures", SEA_CREATURE_ID, sea_creature_recipe()),
        ("props", BENCH_ID, bench_recipe()),
    ]
}

// ---------------------------------------------------------------------
// Typed parameter sets: ergonomic totals, proportion checks
// and invocation building. Recipe ranges/units are re-checked
// by the resolver; these checks cover proportions between
// parameters, which a range cannot express.
// ---------------------------------------------------------------------

fn typed_invocation(
    recipe: &RecipeDef,
    lengths: &[(&str, f32)],
    counts: &[(&str, u32)],
    seed: u64,
) -> Invocation {
    let mut parameters: BTreeMap<String, ParamValue> = recipe
        .parameters
        .iter()
        .filter_map(|param| {
            param
                .default
                .as_ref()
                .map(|default| (param.name.clone(), default.clone()))
        })
        .collect();
    for (name, value) in lengths {
        parameters.insert(name.to_string(), ParamValue::Length(Meter(*value)));
    }
    for (name, value) in counts {
        parameters.insert(name.to_string(), ParamValue::Count(*value));
    }
    Invocation { parameters, seed }
}

/// Ergonomic bench dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchParams {
    /// Seat length along X.
    pub length: Meter,
    /// Seat depth along Z.
    pub depth: Meter,
    /// Seat height above ground.
    pub height: Meter,
    /// Seat slab thickness.
    pub thickness: Meter,
    /// Backrest height above the seat.
    pub back_height: Meter,
}
impl Default for BenchParams {
    fn default() -> Self {
        Self {
            length: Meter(1.8),
            depth: Meter(0.45),
            height: Meter(0.45),
            thickness: Meter(0.06),
            back_height: Meter(0.35),
        }
    }
}
impl BenchParams {
    /// Proportion checks: finite positive dimensions and legs
    /// inset from the seat ends land inside the seat.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("seat_length", self.length.0),
            ("seat_depth", self.depth.0),
            ("seat_height", self.height.0),
            ("seat_thickness", self.thickness.0),
            ("back_height", self.back_height.0),
        ] {
            check_finite(value, name)?;
            if value <= 0.0 {
                return Err(bad_proportion(
                    format!("parameter `{name}` must be positive meters"),
                    &format!("parameters.{name}"),
                ));
            }
        }
        let leg_x = self.length.0 / 2.0 - 0.12;
        if leg_x < 0.2 {
            return Err(bad_proportion(
                "the bench is too short for inset legs (length at least 0.64 m)".to_string(),
                "parameters.seat_length",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions.
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let leg_x = self.length.0 / 2.0 - 0.12;
        Ok(typed_invocation(
            &bench_recipe(),
            &[
                ("seat_length", self.length.0),
                ("seat_depth", self.depth.0),
                ("seat_height", self.height.0),
                ("seat_thickness", self.thickness.0),
                ("back_height", self.back_height.0),
                ("back_z", -self.depth.0 / 2.0 + 0.06),
                ("leg_x_pos", leg_x),
                ("leg_x_neg", -leg_x),
            ],
            &[],
            seed,
        ))
    }
}

/// Ergonomic station dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct StationParams {
    /// Platform length along X.
    pub platform_length: Meter,
    /// Platform width along Z.
    pub platform_width: Meter,
    /// Platform top height above ground.
    pub platform_height: Meter,
    /// Number of canopy columns.
    pub column_count: u32,
    /// Column spacing along X.
    pub column_spacing: Meter,
    /// Column height above the platform top.
    pub column_height: Meter,
    /// Number of canopy lamps.
    pub light_count: u32,
    /// Lamp spacing along X.
    pub light_spacing: Meter,
    /// Tunnel opening width.
    pub tunnel_width: Meter,
    /// Tunnel opening height.
    pub tunnel_height: Meter,
}
impl Default for StationParams {
    fn default() -> Self {
        Self {
            platform_length: Meter(24.0),
            platform_width: Meter(4.0),
            platform_height: Meter(1.1),
            column_count: 5,
            column_spacing: Meter(4.5),
            column_height: Meter(2.6),
            light_count: 6,
            light_spacing: Meter(4.0),
            tunnel_width: Meter(4.0),
            tunnel_height: Meter(3.8),
        }
    }
}
impl StationParams {
    /// Proportion checks: the column and lamp rows fit the
    /// platform, and the canopy derived from them fits its
    /// declared depth and height ranges.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("platform_length", self.platform_length.0),
            ("platform_width", self.platform_width.0),
            ("platform_height", self.platform_height.0),
            ("column_spacing", self.column_spacing.0),
            ("column_height", self.column_height.0),
            ("light_spacing", self.light_spacing.0),
            ("tunnel_width", self.tunnel_width.0),
            ("tunnel_height", self.tunnel_height.0),
        ] {
            check_finite(value, name)?;
            if value <= 0.0 {
                return Err(bad_proportion(
                    format!("parameter `{name}` must be positive meters"),
                    &format!("parameters.{name}"),
                ));
            }
        }
        let length = self.platform_length.0;
        let column_span = (self.column_count.saturating_sub(1) as f32) * self.column_spacing.0;
        if column_span > length - 4.0 {
            return Err(bad_proportion(
                format!(
                    "the column row spans {column_span} m and does not fit a {length} m platform"
                ),
                "parameters.column_count",
            ));
        }
        let light_span = (self.light_count.saturating_sub(1) as f32) * self.light_spacing.0;
        if light_span > length - 4.0 {
            return Err(bad_proportion(
                format!("the lamp row spans {light_span} m and does not fit a {length} m platform"),
                "parameters.light_count",
            ));
        }
        let canopy_depth = self.platform_width.0 - 0.4;
        if !(2.0..=6.0).contains(&canopy_depth) {
            return Err(bad_proportion(
                format!(
                    "the canopy depth derived from the platform width is {canopy_depth} m; platform width must keep it between 2 m and 6 m"
                ),
                "parameters.platform_width",
            ));
        }
        if self.platform_height.0 + self.column_height.0 + 0.15 > 6.0 {
            return Err(bad_proportion(
                "the canopy derived from platform and column heights exceeds 6 m".to_string(),
                "parameters.column_height",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions (tunnel at
    /// the west platform end, rows centred, canopy carried by
    /// the columns, lamps hung below it).
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let half_len = self.platform_length.0 / 2.0;
        let half_wid = self.platform_width.0 / 2.0;
        let ph = self.platform_height.0;
        let ch = self.column_height.0;
        let tunnel_x = -half_len + 2.5;
        Ok(typed_invocation(
            &station_recipe(),
            &[
                ("platform_x0", -half_len),
                ("platform_x1", half_len),
                ("platform_z0", -half_wid),
                ("platform_z1", half_wid),
                ("platform_height", ph),
                ("column_spacing", self.column_spacing.0),
                (
                    "column_x0",
                    -((self.column_count.saturating_sub(1) as f32) * self.column_spacing.0) / 2.0,
                ),
                ("column_height", ch),
                ("column_center_y", ph + ch / 2.0),
                ("column_z", -half_wid + 0.6),
                ("canopy_length", self.platform_length.0 - 2.0),
                ("canopy_center_x", 0.0),
                ("canopy_depth", self.platform_width.0 - 0.4),
                ("canopy_y", ph + ch + 0.15),
                ("light_spacing", self.light_spacing.0),
                (
                    "light_x0",
                    -((self.light_count.saturating_sub(1) as f32) * self.light_spacing.0) / 2.0,
                ),
                ("light_height", ph + ch - 0.35),
                ("tunnel_x", tunnel_x),
                ("tunnel_width", self.tunnel_width.0),
                ("tunnel_height", self.tunnel_height.0),
                ("tunnel_center_y", self.tunnel_height.0 / 2.0),
                ("tunnel_z_pos", self.tunnel_width.0 / 2.0 + 0.2),
                ("tunnel_z_neg", -(self.tunnel_width.0 / 2.0 + 0.2)),
                ("tunnel_lintel_y", self.tunnel_height.0 + 0.25),
                ("tunnel_mouth_x", tunnel_x + 1.1),
                ("sign_center_y", ph + 1.1),
                ("sign_board_y", ph + 2.05),
                ("door_center_y", ph + 1.0),
                ("door_head_y", ph + 2.05),
            ],
            &[
                ("column_count", self.column_count),
                ("light_count", self.light_count),
            ],
            seed,
        ))
    }
}

/// Ergonomic road vehicle dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct RoadVehicleParams {
    /// Overall body length along X.
    pub length: Meter,
    /// Overall body width along Z.
    pub width: Meter,
    /// Body slab height.
    pub body_height: Meter,
    /// Wheel radius (axle height above ground).
    pub wheel_radius: Meter,
    /// Cabin length along X.
    pub cabin_length: Meter,
    /// Cabin height above the body.
    pub cabin_height: Meter,
}
impl Default for RoadVehicleParams {
    fn default() -> Self {
        Self {
            length: Meter(4.2),
            width: Meter(1.8),
            body_height: Meter(0.6),
            wheel_radius: Meter(0.33),
            cabin_length: Meter(2.0),
            cabin_height: Meter(0.55),
        }
    }
}
impl RoadVehicleParams {
    /// Proportion checks: the cabin fits the body and the
    /// derived wheel positions stay on the vehicle.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("body_length", self.length.0),
            ("body_width", self.width.0),
            ("body_height", self.body_height.0),
            ("wheel_radius", self.wheel_radius.0),
            ("cabin_length", self.cabin_length.0),
            ("cabin_height", self.cabin_height.0),
        ] {
            check_finite(value, name)?;
            if value <= 0.0 {
                return Err(bad_proportion(
                    format!("parameter `{name}` must be positive meters"),
                    &format!("parameters.{name}"),
                ));
            }
        }
        if self.cabin_length.0 > self.length.0 - 0.6 {
            return Err(bad_proportion(
                "the cabin is longer than the body allows".to_string(),
                "parameters.cabin_length",
            ));
        }
        if self.length.0 / 2.0 - 0.75 < 0.85 {
            return Err(bad_proportion(
                "the vehicle is too short for the derived wheelbase".to_string(),
                "parameters.body_length",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions.
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let body_center_y = self.wheel_radius.0 + self.body_height.0 / 2.0 + 0.02;
        let cabin_center_y =
            body_center_y + self.body_height.0 / 2.0 + self.cabin_height.0 / 2.0 - 0.025;
        let wheel_x = self.length.0 / 2.0 - 0.75;
        let wheel_z = self.width.0 / 2.0 - 0.08;
        Ok(typed_invocation(
            &road_vehicle_recipe(),
            &[
                ("body_length", self.length.0),
                ("body_width", self.width.0),
                ("body_height", self.body_height.0),
                ("body_center_y", body_center_y),
                ("cabin_length", self.cabin_length.0),
                ("cabin_width", self.width.0 - 0.2),
                ("cabin_height", self.cabin_height.0),
                ("cabin_center_y", cabin_center_y),
                ("cabin_x", -0.3),
                ("roof_y", cabin_center_y + self.cabin_height.0 / 2.0 + 0.04),
                ("wheel_radius", self.wheel_radius.0),
                ("wheel_x_pos", wheel_x),
                ("wheel_x_neg", -wheel_x),
                ("wheel_z_pos", wheel_z),
                ("wheel_z_neg", -wheel_z),
            ],
            &[],
            seed,
        ))
    }
}

/// Ergonomic road dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct RoadParams {
    /// Roadway length along X.
    pub length: Meter,
    /// Roadway width along Z (two lanes at the default).
    pub width: Meter,
    /// Number of centre lane dashes.
    pub marking_count: u32,
    /// Lane dash spacing along X.
    pub marking_spacing: Meter,
    /// Composed vehicle position along X.
    pub vehicle_x: Meter,
    /// Composed vehicle lane offset along Z (near lane -).
    pub vehicle_z: Meter,
}
impl Default for RoadParams {
    fn default() -> Self {
        Self {
            length: Meter(60.0),
            width: Meter(7.0),
            marking_count: 12,
            marking_spacing: Meter(5.0),
            vehicle_x: Meter(6.0),
            vehicle_z: Meter(-1.75),
        }
    }
}
impl RoadParams {
    /// Proportion checks: markings fit the road, streetlights
    /// fit with margin, and the vehicle stays inside its lane.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("road_length", self.length.0),
            ("road_width", self.width.0),
            ("marking_spacing", self.marking_spacing.0),
            ("vehicle_x", self.vehicle_x.0),
            ("vehicle_z", self.vehicle_z.0),
        ] {
            check_finite(value, name)?;
        }
        if self.length.0 <= 0.0 || self.width.0 <= 0.0 || self.marking_spacing.0 <= 0.0 {
            return Err(bad_proportion(
                "road length, width and marking spacing must be positive meters".to_string(),
                "parameters.road_length",
            ));
        }
        let marking_span = (self.marking_count.saturating_sub(1) as f32) * self.marking_spacing.0;
        if marking_span > self.length.0 - 4.0 {
            return Err(bad_proportion(
                format!(
                    "the lane markings span {marking_span} m and do not fit a {} m road",
                    self.length.0
                ),
                "parameters.marking_count",
            ));
        }
        if self.vehicle_z.0.abs() + 1.0 > self.width.0 / 2.0 {
            return Err(bad_proportion(
                "the vehicle lane offset puts the vehicle off the roadway".to_string(),
                "parameters.vehicle_z",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions.
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let half_len = self.length.0 / 2.0;
        let half_wid = self.width.0 / 2.0;
        Ok(typed_invocation(
            &road_recipe(),
            &[
                ("road_x0", -half_len),
                ("road_x1", half_len),
                ("road_z0", -half_wid),
                ("road_z1", half_wid),
                ("road_length", self.length.0),
                ("road_center_x", 0.0),
                ("marking_spacing", self.marking_spacing.0),
                (
                    "marking_x0",
                    -((self.marking_count.saturating_sub(1) as f32) * self.marking_spacing.0) / 2.0,
                ),
                ("edge_z_pos", half_wid - 0.3),
                ("edge_z_neg", -(half_wid - 0.3)),
                ("sidewalk_z_pos", half_wid + 0.75),
                ("sidewalk_z_neg", -(half_wid + 0.75)),
                ("vehicle_x", self.vehicle_x.0),
                ("vehicle_z", self.vehicle_z.0),
                ("streetlight_x0", -21.0),
                ("streetlight_z", half_wid + 0.8),
            ],
            &[("marking_count", self.marking_count)],
            seed,
        ))
    }
}

/// Ergonomic boat dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct BoatParams {
    /// Hull length overall (stern to bow tip) along X.
    pub length: Meter,
    /// Hull beam (width) along Z.
    pub beam: Meter,
    /// Hull depth from keel bottom to deck.
    pub depth: Meter,
    /// Cabin length along X.
    pub cabin_length: Meter,
    /// Cabin height above the deck.
    pub cabin_height: Meter,
    /// Mast height above the deck.
    pub mast_height: Meter,
}
impl Default for BoatParams {
    fn default() -> Self {
        Self {
            length: Meter(7.0),
            beam: Meter(2.4),
            depth: Meter(1.0),
            cabin_length: Meter(2.2),
            cabin_height: Meter(1.1),
            mast_height: Meter(4.5),
        }
    }
}
impl BoatParams {
    /// Proportion checks: a boat-like beam-to-length ratio, a
    /// depth the hull can carry, and a cabin the hull fits.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("hull_length", self.length.0),
            ("hull_beam", self.beam.0),
            ("hull_depth", self.depth.0),
            ("cabin_length", self.cabin_length.0),
            ("cabin_height", self.cabin_height.0),
            ("mast_height", self.mast_height.0),
        ] {
            check_finite(value, name)?;
            if value <= 0.0 {
                return Err(bad_proportion(
                    format!("parameter `{name}` must be positive meters"),
                    &format!("parameters.{name}"),
                ));
            }
        }
        let ratio = self.beam.0 / self.length.0;
        if !(0.15..=0.55).contains(&ratio) {
            return Err(bad_proportion(
                format!(
                    "the beam-to-length ratio {ratio:.3} is outside the boat range 0.15 to 0.55"
                ),
                "parameters.hull_beam",
            ));
        }
        if self.depth.0 > self.length.0 / 3.0 {
            return Err(bad_proportion(
                "the hull depth exceeds one third of the hull length".to_string(),
                "parameters.hull_depth",
            ));
        }
        if self.cabin_length.0 > self.length.0 * 0.5 {
            return Err(bad_proportion(
                "the cabin is longer than half the hull".to_string(),
                "parameters.cabin_length",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions (hull
    /// centred on the origin, cabin aft of the mast, boom
    /// carried aft from the mast at cabin-roof height).
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let half_len = self.length.0 / 2.0;
        let half_beam = self.beam.0 / 2.0;
        let hull_xs = self.length.0 * 0.17;
        let cabin_x = -self.length.0 * 0.114;
        let cabin_y = self.depth.0 + self.cabin_height.0 / 2.0;
        let mast_x = self.length.0 * 0.17;
        let boom_end_x = mast_x - 2.4;
        Ok(typed_invocation(
            &boat_recipe(),
            &[
                ("hull_x0", -half_len),
                ("hull_x1", half_len),
                ("hull_xs", hull_xs),
                ("hull_z0", -half_beam),
                ("hull_z1", half_beam),
                ("hull_depth", self.depth.0),
                ("deck_length", hull_xs + half_len),
                ("deck_width", self.beam.0 - 0.3),
                ("deck_x", (-half_len + hull_xs) / 2.0),
                ("deck_y", self.depth.0 + 0.04),
                ("cabin_length", self.cabin_length.0),
                ("cabin_width", self.beam.0 * 2.0 / 3.0),
                ("cabin_height", self.cabin_height.0),
                ("cabin_x", cabin_x),
                ("cabin_y", cabin_y),
                ("cabin_door_x", cabin_x + self.cabin_length.0 / 2.0 + 0.05),
                ("roof_length", self.cabin_length.0 + 0.3),
                ("roof_width", self.beam.0 * 2.0 / 3.0 + 0.3),
                ("roof_y", cabin_y + self.cabin_height.0 / 2.0 + 0.08),
                ("mast_height", self.mast_height.0),
                ("mast_x", mast_x),
                ("mast_center_y", self.depth.0 + self.mast_height.0 / 2.0),
                ("mast_top_y", self.depth.0 + self.mast_height.0),
                ("boom_end_x", boom_end_x),
                ("boom_y", self.depth.0 + 0.7),
                ("sail_length", (mast_x - boom_end_x) - 0.3),
                ("sail_center_x", (mast_x + boom_end_x) / 2.0),
                ("rudder_x", -half_len - 0.25),
                ("rudder_y", self.depth.0 * 0.5),
                ("keel_length", self.length.0 - 1.5),
                ("keel_x", -0.3),
            ],
            &[],
            seed,
        ))
    }
}

/// Ergonomic locomotive dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainParams {
    /// Frame length overall along X.
    pub length: Meter,
    /// Body width along Z.
    pub width: Meter,
    /// Boiler radius.
    pub boiler_radius: Meter,
    /// Boiler length along X.
    pub boiler_length: Meter,
    /// Cab length along X.
    pub cab_length: Meter,
    /// Cab height above the frame.
    pub cab_height: Meter,
    /// Driving wheel radius.
    pub wheel_radius: Meter,
    /// Wheels per side.
    pub wheel_count: u32,
    /// Wheel spacing along X.
    pub wheel_spacing: Meter,
}
impl Default for TrainParams {
    fn default() -> Self {
        Self {
            length: Meter(11.0),
            width: Meter(2.8),
            boiler_radius: Meter(0.85),
            boiler_length: Meter(5.5),
            cab_length: Meter(2.8),
            cab_height: Meter(2.4),
            wheel_radius: Meter(0.65),
            wheel_count: 3,
            wheel_spacing: Meter(2.4),
        }
    }
}
impl TrainParams {
    /// Proportion checks: boiler and cab stay inside the
    /// frame ends and the wheel row fits the frame.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("loco_length", self.length.0),
            ("body_width", self.width.0),
            ("boiler_radius", self.boiler_radius.0),
            ("boiler_length", self.boiler_length.0),
            ("cab_length", self.cab_length.0),
            ("cab_height", self.cab_height.0),
            ("wheel_radius", self.wheel_radius.0),
            ("wheel_spacing", self.wheel_spacing.0),
        ] {
            check_finite(value, name)?;
            if value <= 0.0 {
                return Err(bad_proportion(
                    format!("parameter `{name}` must be positive meters"),
                    &format!("parameters.{name}"),
                ));
            }
        }
        let half_len = self.length.0 / 2.0;
        let boiler_x = self.length.0 * 0.15;
        if boiler_x + self.boiler_length.0 / 2.0 > half_len + 0.4 {
            return Err(bad_proportion(
                "the boiler overhangs the front of the frame".to_string(),
                "parameters.boiler_length",
            ));
        }
        let cab_x = -half_len + 2.3;
        if cab_x - self.cab_length.0 / 2.0 < -half_len - 0.4 {
            return Err(bad_proportion(
                "the cab overhangs the rear of the frame".to_string(),
                "parameters.cab_length",
            ));
        }
        let wheel_end =
            cab_x - 0.4 + (self.wheel_count.saturating_sub(1) as f32) * self.wheel_spacing.0;
        if wheel_end > half_len {
            return Err(bad_proportion(
                "the wheel row runs past the front of the frame".to_string(),
                "parameters.wheel_count",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions.
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let half_len = self.length.0 / 2.0;
        let boiler_x = self.length.0 * 0.15;
        let boiler_center_y = self.wheel_radius.0 + 1.05;
        let cab_x = -half_len + 2.3;
        let cab_center_y = self.wheel_radius.0 + 0.3 + 0.05 + self.cab_height.0 / 2.0;
        let chimney_center_y = boiler_center_y + self.boiler_radius.0 + 0.35;
        Ok(typed_invocation(
            &train_recipe(),
            &[
                ("loco_length", self.length.0),
                ("body_width", self.width.0),
                ("frame_y", self.wheel_radius.0 + 0.3),
                ("boiler_radius", self.boiler_radius.0),
                ("boiler_length", self.boiler_length.0),
                ("boiler_center_y", boiler_center_y),
                ("boiler_x", boiler_x),
                ("smokebox_radius", self.boiler_radius.0 - 0.05),
                ("smokebox_x", half_len - 0.9),
                ("chimney_x", half_len - 1.7),
                ("chimney_center_y", chimney_center_y),
                ("chimney_lip_y", chimney_center_y + 0.55),
                ("dome_x", boiler_x + 0.55),
                ("dome_y", boiler_center_y + self.boiler_radius.0),
                ("cab_length", self.cab_length.0),
                ("cab_height", self.cab_height.0),
                ("cab_center_y", cab_center_y),
                ("cab_x", cab_x),
                ("roof_length", self.cab_length.0 + 0.3),
                ("roof_width", self.width.0 + 0.3),
                ("roof_y", cab_center_y + self.cab_height.0 / 2.0 + 0.08),
                ("wheel_radius", self.wheel_radius.0),
                ("wheel_spacing", self.wheel_spacing.0),
                ("wheel_x0", cab_x - 0.4),
                ("cowcatcher_x", half_len + 0.6),
                ("coupler_front_x", half_len + 0.2),
                ("coupler_rear_x", -(half_len + 0.2)),
            ],
            &[("wheel_count", self.wheel_count)],
            seed,
        ))
    }
}

/// Ergonomic sea creature dimensions in meters.
#[derive(Clone, Debug, PartialEq)]
pub struct SeaCreatureParams {
    /// Body length overall along X (the ellipsoid diameter).
    pub body_length: Meter,
    /// Body height along Y.
    pub body_height: Meter,
    /// Body beam along Z.
    pub body_beam: Meter,
    /// Head length along X.
    pub head_length: Meter,
    /// Teeth per row (upper and lower share the count).
    pub tooth_count: u32,
    /// Tooth spacing across the jaw.
    pub tooth_spacing: Meter,
}
impl Default for SeaCreatureParams {
    fn default() -> Self {
        Self {
            body_length: Meter(4.4),
            body_height: Meter(1.7),
            body_beam: Meter(1.5),
            head_length: Meter(1.8),
            tooth_count: 8,
            tooth_spacing: Meter(0.14),
        }
    }
}
impl SeaCreatureParams {
    /// Proportion checks: the head overlaps the body front,
    /// the eyes sit on the head, and the tooth row fits the
    /// jaw width derived from it.
    pub fn validate(&self) -> Result<(), ProceduralError> {
        for (name, value) in [
            ("body_length", self.body_length.0),
            ("body_height", self.body_height.0),
            ("body_beam", self.body_beam.0),
            ("head_length", self.head_length.0),
            ("tooth_spacing", self.tooth_spacing.0),
        ] {
            check_finite(value, name)?;
            if value <= 0.0 {
                return Err(bad_proportion(
                    format!("parameter `{name}` must be positive meters"),
                    &format!("parameters.{name}"),
                ));
            }
        }
        let rx = self.body_length.0 / 2.0;
        let head_rx = self.head_length.0 / 2.0;
        let head_x = rx - 0.2;
        if head_x - head_rx >= rx || head_x + head_rx <= rx - 0.3 {
            return Err(bad_proportion(
                "the head must overlap the front of the body".to_string(),
                "parameters.head_length",
            ));
        }
        let tooth_span = (self.tooth_count.saturating_sub(1) as f32) * self.tooth_spacing.0;
        let jaw_width = tooth_span + 0.12;
        if jaw_width > self.body_beam.0 {
            return Err(bad_proportion(
                format!(
                    "the tooth row needs a jaw {jaw_width} m wide, wider than the body beam of {} m",
                    self.body_beam.0
                ),
                "parameters.tooth_count",
            ));
        }
        Ok(())
    }
    /// The recipe invocation for these dimensions (fins and
    /// tail sized from the body, jaw hinged under the head).
    pub fn invocation(&self, seed: u64) -> Result<Invocation, ProceduralError> {
        self.validate()?;
        let rx = self.body_length.0 / 2.0;
        let ry = self.body_height.0 / 2.0;
        let rz = self.body_beam.0 / 2.0;
        let head_rx = self.head_length.0 / 2.0;
        let head_ry = ry * 0.82;
        let head_rz = rz * 0.87;
        let head_x = rx - 0.2;
        let head_y = ry - 0.75;
        let tooth_span = (self.tooth_count.saturating_sub(1) as f32) * self.tooth_spacing.0;
        let jaw_length = head_rx * 1.22;
        let jaw_x = head_x + head_rx * 0.55;
        let jaw_y = -ry * 0.53;
        let jaw_pivot_x = jaw_x - jaw_length / 2.0 + 0.1;
        let tail1_x = -rx - 0.2;
        let tail1_len = rx * 0.5;
        let tail2_x = tail1_x - tail1_len / 2.0 - 0.25;
        Ok(typed_invocation(
            &sea_creature_recipe(),
            &[
                ("body_rx", rx),
                ("body_ry", ry),
                ("body_rz", rz),
                ("head_rx", head_rx),
                ("head_ry", head_ry),
                ("head_rz", head_rz),
                ("head_x", head_x),
                ("head_y", head_y),
                ("eye_x", head_x + head_rx * 0.67),
                ("eye_y", head_y + head_ry * 0.36),
                ("eye_z_pos", head_rz * 0.85),
                ("eye_z_neg", -(head_rz * 0.85)),
                ("jaw_length", jaw_length),
                ("jaw_width", tooth_span + 0.12),
                ("jaw_height", head_ry * 0.4),
                ("jaw_x", jaw_x),
                ("jaw_y", jaw_y),
                ("jaw_pivot_x", jaw_pivot_x),
                ("tooth_spacing", self.tooth_spacing.0),
                ("tooth_x", jaw_x + jaw_length / 2.0 - 0.1),
                ("lower_tooth_x", jaw_x + jaw_length / 2.0 - 0.25),
                ("tooth_z0", -tooth_span / 2.0),
                ("upper_tooth_y", jaw_y + head_ry * 0.4 / 2.0 + 0.01),
                ("lower_tooth_y", jaw_y + head_ry * 0.4 / 2.0 + 0.07),
                ("fin_rx", rx * 0.36),
                ("fin_rz", rz * 0.47),
                ("fin_x", rx * 0.41),
                ("fin_y", -ry * 0.59),
                ("fin_z_pos", rz + 0.2),
                ("fin_z_neg", -(rz + 0.2)),
                ("dorsal_x", -rx * 0.09),
                ("dorsal_base_y", ry - 0.15),
                ("tail1_r", ry * 0.49),
                ("tail1_len", tail1_len),
                ("tail1_x", tail1_x),
                ("tail2_r", ry * 0.35),
                ("tail2_len", tail1_len * 0.82),
                ("tail2_x", tail2_x),
                ("fluke_x", tail2_x - tail1_len * 0.82 / 2.0 - 0.3),
                ("fluke_z_pos", rz * 0.6),
                ("fluke_z_neg", -(rz * 0.6)),
            ],
            &[("tooth_count", self.tooth_count)],
            seed,
        ))
    }
}

// ---------------------------------------------------------------------
// Standard catalog loading and resolved-asset measurement.
// ---------------------------------------------------------------------

fn world_invalid(message: String) -> ProceduralError {
    ProceduralError::new(INVALID_RECIPE, message)
}

/// Loads the standard catalog folder layout under `root`
/// (the `standard/` directory: one `<id>.json` recipe per
/// file in each of [`STANDARD_SUBDIRS`]) into a validated
/// [`RecipeCatalog`]. Missing subdirectories are empty; an
/// unexpected entry, a duplicate id across families, a
/// symlink escaping the root, or an invalid recipe document
/// rejects the load. Files are read in sorted order, charged
/// one operation unit each, and never mutated.
pub fn load_standard_catalog(
    root: &Path,
    ctx: &OperationContext,
) -> Result<RecipeCatalog, ProceduralError> {
    ctx.check().map_err(ProceduralError::from)?;
    if !root.is_dir() {
        return Err(world_invalid(format!(
            "standard catalog folder does not exist: {}",
            root.display()
        )));
    }
    let canonical_root = std::fs::canonicalize(root).map_err(|error| {
        world_invalid(format!(
            "cannot resolve standard catalog {}: {error}",
            root.display()
        ))
    })?;
    let mut catalog = RecipeCatalog::new();
    for subdir in STANDARD_SUBDIRS {
        let dir = root.join(subdir);
        match std::fs::symlink_metadata(&dir) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(world_invalid(error.to_string())),
        }
        if !dir.is_dir() {
            return Err(world_invalid(format!(
                "standard catalog {} is not a directory: {}",
                subdir,
                dir.display()
            )));
        }
        let canonical_dir = std::fs::canonicalize(&dir)
            .map_err(|error| world_invalid(format!("cannot resolve {}: {error}", dir.display())))?;
        if !canonical_dir.starts_with(&canonical_root) {
            return Err(world_invalid(format!(
                "standard catalog directory escapes the folder: {}",
                dir.display()
            )));
        }
        let mut entries: Vec<PathBuf> = Vec::new();
        for entry in std::fs::read_dir(&dir).map_err(|error| world_invalid(error.to_string()))? {
            let entry = entry.map_err(|error| world_invalid(error.to_string()))?;
            entries.push(entry.path());
        }
        entries.sort();
        for path in entries {
            ctx.charge(1).map_err(ProceduralError::from)?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            let id = name.strip_suffix(".json").unwrap_or("");
            if !valid_catalog_id(id) {
                return Err(world_invalid(format!(
                    "unexpected catalog entry in {subdir}: {name}"
                )));
            }
            let canonical = std::fs::canonicalize(&path).map_err(|error| {
                world_invalid(format!("cannot resolve {}: {error}", path.display()))
            })?;
            if !canonical.starts_with(&canonical_root) {
                return Err(world_invalid(format!(
                    "standard catalog file escapes the folder: {}",
                    path.display()
                )));
            }
            if !path.is_file() {
                continue;
            }
            let bytes = std::fs::read(&path).map_err(|error| world_invalid(error.to_string()))?;
            let definition = RecipeDef::parse(&bytes)?;
            definition.validate(id)?;
            if catalog.get(id).is_some() {
                return Err(ProceduralError::new(
                    DUPLICATE_ID,
                    format!("duplicate recipe definition: {id}"),
                ));
            }
            catalog.register(id, definition)?;
        }
    }
    Ok(catalog)
}

/// Axis-aligned bounds of a resolved asset in asset-root
/// space: `(min, max)` in meters over every part's placed
/// vertices. `None` when the asset has no parts. This is the
/// inspectable dimension envelope the recipes' budgets and
/// proportion checks promise.
pub fn asset_bounds(asset: &ResolvedAsset) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut seen = false;
    for part in &asset.parts {
        let linear = Mat3::from_cols_array_2d(&part.placement_linear);
        let translation = Vec3::new(
            part.placement_translation[0].0,
            part.placement_translation[1].0,
            part.placement_translation[2].0,
        );
        for vertex in &part.mesh.vertices {
            let placed = linear * Vec3::from(vertex.position) + translation;
            seen = true;
            for axis in 0..3 {
                let component = [placed.x, placed.y, placed.z][axis];
                min[axis] = min[axis].min(component);
                max[axis] = max[axis].max(component);
            }
        }
    }
    seen.then_some((min, max))
}
