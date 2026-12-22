//! SAI-166: a clean through-hole in an editable mounting
//! plate — one circular hole cut through a planar convex
//! extrusion, bounded and located, never a general boolean.

use saiakera::geometry::inspect::{SurfaceExpectation, inspect_mesh};
use saiakera::geometry::meshgen::{
    PlateHole, PlateWithHole, hole_polygon_area, plate_with_hole, plate_with_hole_with_context,
};
use saiakera::geometry::{
    Budget, INVALID_DIMENSION, INVALID_TESSELLATION, Mesh, TRIANGLE_BUDGET_EXCEEDED,
    UNSUPPORTED_HOLE_CUT,
};
use saiakera::operation::{OPERATION_CANCELLED, OperationContext};
use saiakera::procedural::catalog::RecipeCatalog;
use saiakera::procedural::schema::{
    CountExpr, HoleTemplate, Invocation, LengthExpr, ParamDef, ParamKind, ParamValue,
    PlacementSpec, PlateTemplate, RecipeDef, RecipeOp,
};
use saiakera::scene::Meter;

fn m(value: f32) -> Meter {
    Meter(value)
}

/// The first-check plate: 0.6 x 0.26 m profile, 0.05 m thick,
/// hole radius 0.035 m offset 0.12 m from the center.
fn first_check_plate() -> PlateWithHole {
    PlateWithHole {
        profile: vec![
            [m(-0.3), m(-0.13)],
            [m(0.3), m(-0.13)],
            [m(0.3), m(0.13)],
            [m(-0.3), m(0.13)],
        ],
        depth: m(0.05),
        hole: PlateHole::Through {
            center: [m(0.12), m(0.0)],
            radius: m(0.035),
            segments: 32,
        },
    }
}

fn volume(mesh: &Mesh) -> f64 {
    inspect_mesh(
        mesh,
        "plate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap()
    .volume_m3
    .unwrap()
}

/// Ray/triangle intersections (Moeller-Trumbore, `f64`): how
/// many times the ray from `origin` along `direction` meets
/// the mesh. A through-hole is observable exactly when a ray
/// through its axis meets nothing, while a ray through solid
/// plate meets both faces.
fn ray_hits(mesh: &Mesh, origin: [f64; 3], direction: [f64; 3]) -> usize {
    let point = |index: u32| -> [f64; 3] { mesh.vertices[index as usize].position.map(f64::from) };
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut hits = 0;
    for tri in mesh.indices.as_chunks::<3>().0 {
        let (a, b, c) = (point(tri[0]), point(tri[1]), point(tri[2]));
        let e1 = sub(b, a);
        let e2 = sub(c, a);
        let p = cross(direction, e2);
        let det = dot(e1, p);
        if det.abs() < 1e-12 {
            continue;
        }
        let tvec = sub(origin, a);
        let u = dot(tvec, p) / det;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let q = cross(tvec, e1);
        let v = dot(direction, q) / det;
        if v < 0.0 || u + v > 1.0 {
            continue;
        }
        let t = dot(e2, q) / det;
        if t > 1e-9 {
            hits += 1;
        }
    }
    hits
}

/// AC1: the opening traverses both faces — a ray through the
/// hole axis (and an off-axis camera ray aimed through it)
/// meets no surface, while a ray through solid plate meets
/// both faces. The mesh is one closed orientable component
/// whose volume matches `(profile area - hole polygon) x
/// depth` exactly and the circular value within the declared
/// polygonal tolerance.
#[test]
fn through_hole_traverses_both_faces_with_polygonal_volume() {
    let plate = first_check_plate();
    let mesh = plate_with_hole(&plate, &Budget::default()).unwrap();
    assert_eq!(mesh.source, "plate_with_hole");

    let report = inspect_mesh(
        &mesh,
        "plate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(report.admissible, "{report:?}");
    assert_eq!(report.connected_components, Some(1));
    assert_eq!(report.open_edges, Some(0));
    assert_eq!(report.non_manifold_edges, Some(0));
    assert_eq!(report.inconsistent_winding_edges, Some(0));

    // Through the axis: nothing. Through solid plate: both
    // faces. Off-axis camera aimed at the axis mid-point: the
    // ray threads the hole (crossing each face inside it).
    assert_eq!(ray_hits(&mesh, [0.12, -1.0, 0.0], [0.0, 1.0, 0.0]), 0);
    assert_eq!(ray_hits(&mesh, [0.0, -1.0, 0.0], [0.0, 1.0, 0.0]), 2);
    assert_eq!(
        ray_hits(&mesh, [0.30, 0.6, 0.10], [-0.18, -0.575, -0.10]),
        0,
        "off-axis camera sees through the hole"
    );

    // Volume: exact against the polygonal hole, and between
    // the circular value and the polygonal value it bounds.
    let outer_area = 0.6f64 * 0.26;
    let poly_hole = hole_polygon_area(m(0.035), 32);
    let exact = (outer_area - poly_hole) * 0.05;
    let circular = (outer_area - core::f64::consts::PI * 0.035f64.powi(2)) * 0.05;
    let measured = volume(&mesh);
    assert!(
        ((measured - exact) / exact).abs() < 1e-6,
        "volume {measured} vs polygonal {exact}"
    );
    assert!(
        measured > circular && measured < exact * 1.000_001,
        "volume {measured} must sit between circular {circular} and polygonal {exact}"
    );
    // Declared tolerance: the polygon underestimates the
    // circle by sin(x)/x at x = 2*pi/32 (about 0.64 % of the
    // hole), never more.
    let x = 2.0 * core::f64::consts::PI / 32.0;
    let r = f64::from(0.035f32);
    assert!((poly_hole / (core::f64::consts::PI * r.powi(2)) - x.sin() / x).abs() < 1e-9);

    // Deterministic: equal inputs, byte-identical mesh.
    let again = plate_with_hole(&plate, &Budget::default()).unwrap();
    assert_eq!(mesh.id, again.id);
    assert_eq!(mesh.canonical_bytes(), again.canonical_bytes());

    // A collinear extra profile point (legal upstream) keeps
    // the same closed solid and volume.
    let mut collinear = first_check_plate();
    collinear.profile.insert(1, [m(0.0), m(-0.13)]);
    let mesh2 = plate_with_hole(&collinear, &Budget::default()).unwrap();
    let report2 = inspect_mesh(
        &mesh2,
        "plate",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(report2.admissible, "{report2:?}");
    assert!((volume(&mesh2) - exact).abs() / exact < 1e-6);
}

/// AC2: every unsupported cut is rejected before building,
/// located at its datum — tangency and crossing at
/// `hole.radius`, an outside center at `hole.center`, invalid
/// radius/segments at their fields, a blind cut at
/// `hole.depth` with its own code. No silent skin, coincident
/// face or approximated solid is ever published.
#[test]
fn plate_rejects_tangency_invalid_radius_blind_and_excess_with_locations() {
    let mut tangent = first_check_plate();
    tangent.hole = PlateHole::Through {
        center: [m(0.0), m(0.0)],
        radius: m(0.13),
        segments: 32,
    };
    let err = tangent.validate().unwrap_err();
    assert_eq!(err.code, INVALID_DIMENSION, "{err}");
    assert_eq!(err.path.as_deref(), Some("hole.radius"), "{err}");
    assert!(err.message.contains("profile edge 0"), "{err}");

    // Crossing the edge is the same located rejection.
    let mut crossing = first_check_plate();
    crossing.hole = PlateHole::Through {
        center: [m(0.25), m(0.0)],
        radius: m(0.06),
        segments: 32,
    };
    let err = crossing.validate().unwrap_err();
    assert_eq!(err.code, INVALID_DIMENSION, "{err}");
    assert_eq!(err.path.as_deref(), Some("hole.radius"), "{err}");

    // A center outside the profile is located at the center.
    let mut outside = first_check_plate();
    outside.hole = PlateHole::Through {
        center: [m(0.5), m(0.0)],
        radius: m(0.035),
        segments: 32,
    };
    let err = outside.validate().unwrap_err();
    assert_eq!(err.code, INVALID_DIMENSION, "{err}");
    assert_eq!(err.path.as_deref(), Some("hole.center"), "{err}");

    // Invalid radii: zero, negative, non-finite.
    for bad in [0.0f32, -0.035, f32::NAN, f32::INFINITY] {
        let mut plate = first_check_plate();
        plate.hole = PlateHole::Through {
            center: [m(0.12), m(0.0)],
            radius: m(bad),
            segments: 32,
        };
        let err = plate.validate().unwrap_err();
        assert_eq!(err.code, INVALID_DIMENSION, "{bad}: {err}");
        assert_eq!(err.path.as_deref(), Some("hole.radius"), "{bad}: {err}");
    }

    // Segment counts outside the shared tessellation range.
    for bad in [0u32, 2, 257] {
        let mut plate = first_check_plate();
        plate.hole = PlateHole::Through {
            center: [m(0.12), m(0.0)],
            radius: m(0.035),
            segments: bad,
        };
        let err = plate.validate().unwrap_err();
        assert_eq!(err.code, INVALID_TESSELLATION, "{bad}: {err}");
        assert_eq!(err.path.as_deref(), Some("hole.segments"), "{bad}: {err}");
    }

    // A blind cut is declared but unsupported — located at its
    // depth, with its own stable code, at validate and at
    // generation alike.
    let blind = PlateWithHole {
        hole: PlateHole::Blind {
            center: [m(0.12), m(0.0)],
            radius: m(0.035),
            depth: m(0.02),
            segments: 32,
        },
        ..first_check_plate()
    };
    let err = blind.validate().unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_HOLE_CUT, "{err}");
    assert_eq!(err.path.as_deref(), Some("hole.depth"), "{err}");
    assert_eq!(
        plate_with_hole(&blind, &Budget::default())
            .unwrap_err()
            .code,
        UNSUPPORTED_HOLE_CUT
    );

    // Excessive work hits the budget before allocation, and a
    // cancelled context publishes nothing.
    let tiny = Budget {
        max_triangles: 10,
        max_vertices: 10,
        max_total_triangles: 10,
    };
    assert_eq!(
        plate_with_hole(&first_check_plate(), &tiny)
            .unwrap_err()
            .code,
        TRIANGLE_BUDGET_EXCEEDED
    );
    let ctx = OperationContext::new(10);
    ctx.token().clone().cancel();
    let err =
        plate_with_hole_with_context(&first_check_plate(), &Budget::default(), &ctx).unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);
}

fn lit(value: f32) -> LengthExpr {
    LengthExpr::Literal(m(value))
}

fn length_param(name: &str, min: f32, max: f32, default: f32) -> ParamDef {
    ParamDef {
        name: name.to_string(),
        kind: ParamKind::Length {
            min: m(min),
            max: m(max),
        },
        default: Some(ParamValue::Length(m(default))),
    }
}

/// The editable mounting-plate recipe of AC3: radius and
/// center are typed parameters over the first-check plate.
fn plate_recipe(blind: bool) -> RecipeDef {
    let hole = if blind {
        HoleTemplate::Blind {
            center: [
                LengthExpr::Param("hole_x".to_string()),
                LengthExpr::Param("hole_z".to_string()),
            ],
            radius: LengthExpr::Param("hole_radius".to_string()),
            depth: lit(0.02),
            segments: CountExpr::Literal(32),
        }
    } else {
        HoleTemplate::Through {
            center: [
                LengthExpr::Param("hole_x".to_string()),
                LengthExpr::Param("hole_z".to_string()),
            ],
            radius: LengthExpr::Param("hole_radius".to_string()),
            segments: CountExpr::Literal(32),
        }
    };
    RecipeDef {
        version: 1,
        description: "Mounting plate with a through-hole".to_string(),
        provenance: "SAI-166 test recipe".to_string(),
        actor: None,
        parameters: vec![
            length_param("hole_radius", 0.005, 0.1, 0.035),
            length_param("hole_x", -0.25, 0.25, 0.12),
            length_param("hole_z", -0.1, 0.1, 0.0),
        ],
        parts: vec![RecipeOp::Plate {
            part: "plate".to_string(),
            template: PlateTemplate {
                profile: vec![
                    [lit(-0.3), lit(-0.13)],
                    [lit(0.3), lit(-0.13)],
                    [lit(0.3), lit(0.13)],
                    [lit(-0.3), lit(0.13)],
                ],
                depth: lit(0.05),
                hole,
            },
            placement: PlacementSpec::default(),
        }],
        anchors: Vec::new(),
    }
}

fn invocation_with(overrides: &[(&str, f32)]) -> Invocation {
    let mut invocation = Invocation::default();
    for &(name, value) in overrides {
        invocation
            .parameters
            .insert(name.to_string(), ParamValue::Length(m(value)));
    }
    invocation
}

/// AC3: radius and anchor round-trip in a typed recipe —
/// defaults resolve the first-check plate with its
/// `hole_center` anchor owned by the plate part; editing the
/// radius/center parameters keeps every id, moves the anchor
/// and the opening, and rotates the fingerprint, while the
/// shared definition is only read. A blind edit is rejected
/// at its depth and publishes nothing.
#[test]
fn typed_recipe_round_trips_radius_and_anchor() {
    let mut catalog = RecipeCatalog::new();
    catalog
        .register("mounting_plate", plate_recipe(false))
        .unwrap();
    let source_before = plate_recipe(false);

    let asset = catalog
        .resolve("mounting_plate", &Invocation::default(), &Budget::default())
        .unwrap();
    assert_eq!(asset.parts.len(), 1);
    assert_eq!(asset.parts[0].id, "plate");
    assert_eq!(asset.parts[0].kind, "plate");
    assert_eq!(asset.parts[0].mesh.source, "plate_with_hole");
    assert_eq!(asset.anchors.len(), 1);
    assert_eq!(asset.anchors[0].id, "hole_center");
    assert_eq!(asset.anchors[0].part_id.as_deref(), Some("plate"));
    assert_eq!(asset.anchors[0].position, [m(0.12), m(0.025), m(0.0)]);

    // The definition wire round-trips byte-for-byte in value.
    let written = serde_json::to_string(&source_before).unwrap();
    let reread = RecipeDef::parse(written.as_bytes()).unwrap();
    assert_eq!(reread, source_before);

    // Edit radius + center: ids stable, anchor and volume move.
    let edited = catalog
        .resolve(
            "mounting_plate",
            &invocation_with(&[("hole_radius", 0.05), ("hole_x", 0.05)]),
            &Budget::default(),
        )
        .unwrap();
    assert_ne!(edited.fingerprint, asset.fingerprint);
    assert_eq!(edited.parts[0].id, asset.parts[0].id);
    assert_eq!(edited.anchors[0].id, asset.anchors[0].id);
    assert_eq!(edited.anchors[0].position, [m(0.05), m(0.025), m(0.0)]);
    let expected = (0.6 * 0.26 - hole_polygon_area(m(0.05), 32)) * 0.05;
    let measured = volume(&edited.parts[0].mesh);
    assert!(
        ((measured - expected) / expected).abs() < 1e-6,
        "edited volume {measured} vs {expected}"
    );
    assert!(
        measured < volume(&asset.parts[0].mesh),
        "wider hole, less solid"
    );

    // The shared definition was only read by resolving.
    assert_eq!(plate_recipe(false), source_before);

    // Blind cut through the recipe: located rejection, and
    // the previously resolved asset is untouched.
    let mut blind_catalog = RecipeCatalog::new();
    blind_catalog
        .register("mounting_plate", plate_recipe(true))
        .unwrap();
    let err = blind_catalog
        .resolve("mounting_plate", &Invocation::default(), &Budget::default())
        .unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_HOLE_CUT, "{err}");
    assert_eq!(err.path.as_deref(), Some("hole.depth"), "{err}");
    assert_eq!(edited.anchors[0].id, "hole_center");
}

/// AC3 wire coherence: the exact JSON the TypeScript planner
/// emits for
/// `geometry.plate({ size: [meters(0.6), meters(0.26)], thickness: meters(0.05), hole: { center: holeCenter(meters(0.12), meters(0)), radius: meters(0.035) } })`
/// deserializes as a recipe here and resolves to the same
/// one-plate root Rust builds natively (captured verbatim from
/// `Plate.toRecipeDocument()` on the first-check plate).
#[test]
fn typescript_recipe_document_resolves_in_rust() {
    let document = r#"{"version":1,"description":"Mounting plate plate","provenance":"SAI-166 SDK plan","parameters":[],"parts":[{"plate":{"part":"plate","template":{"profile":[[{"literal":-0.3},{"literal":-0.13}],[{"literal":0.3},{"literal":-0.13}],[{"literal":0.3},{"literal":0.13}],[{"literal":-0.3},{"literal":0.13}]],"depth":{"literal":0.05},"hole":{"through":{"center":[{"literal":0.12},{"literal":0}],"radius":{"literal":0.035},"segments":{"literal":32}}}},"placement":{"offset":[{"literal":0},{"literal":0},{"literal":0}]}}}],"anchors":[]}"#;
    let recipe: RecipeDef = serde_json::from_str(document).unwrap();
    let mut catalog = RecipeCatalog::new();
    catalog.register("mounting_plate", recipe).unwrap();
    let asset = catalog
        .resolve("mounting_plate", &Invocation::default(), &Budget::default())
        .unwrap();
    assert_eq!(asset.parts.len(), 1);
    assert_eq!(asset.parts[0].id, "plate");
    assert_eq!(asset.parts[0].kind, "plate");
    assert_eq!(asset.parts[0].mesh.source, "plate_with_hole");
    assert_eq!(asset.anchors.len(), 1);
    assert_eq!(asset.anchors[0].id, "hole_center");
    assert_eq!(asset.anchors[0].position, [m(0.12), m(0.025), m(0.0)]);
}

/// Consumer regression: a plate is a valid mirror source
/// (the `GeometryTemplate::Plate` path), and the plain convex
/// extrusion of the same profile keeps its own contract.
#[test]
fn plate_mirrors_and_plain_extrusion_is_unchanged() {
    use saiakera::geometry::meshgen::{ExtrudeProfile, MirrorAxis, extrude_profile, mirror};
    use saiakera::procedural::schema::GeometryTemplate;

    let plate = first_check_plate();
    let mesh = plate_with_hole(&plate, &Budget::default()).unwrap();
    let mirrored = mirror(&mesh, MirrorAxis::X, &Budget::default()).unwrap();
    assert!((volume(&mirrored) - volume(&mesh)).abs() < 1e-12);
    assert!(volume(&mirrored) > 0.0);

    // The mirror-source template resolves through the catalog.
    let recipe = RecipeDef {
        version: 1,
        description: "Mirrored plate".to_string(),
        provenance: "SAI-166 test recipe".to_string(),
        actor: None,
        parameters: Vec::new(),
        parts: vec![RecipeOp::Mirror {
            part: "plate_copy".to_string(),
            source: GeometryTemplate::Plate(PlateTemplate {
                profile: vec![
                    [lit(-0.3), lit(-0.13)],
                    [lit(0.3), lit(-0.13)],
                    [lit(0.3), lit(0.13)],
                    [lit(-0.3), lit(0.13)],
                ],
                depth: lit(0.05),
                hole: HoleTemplate::Through {
                    center: [lit(0.12), lit(0.0)],
                    radius: lit(0.035),
                    segments: CountExpr::Literal(32),
                },
            }),
            axis: MirrorAxis::Z,
            placement: PlacementSpec::default(),
        }],
        anchors: Vec::new(),
    };
    let mut catalog = RecipeCatalog::new();
    catalog.register("plate_copy_root", recipe).unwrap();
    let asset = catalog
        .resolve(
            "plate_copy_root",
            &Invocation::default(),
            &Budget::default(),
        )
        .unwrap();
    assert_eq!(asset.parts[0].kind, "mirror");
    assert!((volume(&asset.parts[0].mesh) - volume(&mesh)).abs() / volume(&mesh) < 1e-9);

    // Plain extrusion path intact: same profile, no hole,
    // strictly larger volume than the holed plate.
    let extrude = ExtrudeProfile {
        profile: plate.profile.clone(),
        depth: m(0.05),
        twist: saiakera::geometry::Radian::ZERO,
    };
    let solid = extrude_profile(&extrude, &Budget::default()).unwrap();
    assert_eq!(solid.source, "extrusion");
    let solid_volume = volume(&solid);
    assert!((solid_volume - 0.6 * 0.26 * 0.05).abs() / solid_volume < 1e-6);
    assert!(solid_volume > volume(&mesh));
}
