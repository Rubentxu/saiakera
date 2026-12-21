//! SAI-165: a curved handrail swept from a round profile along
//! a polyline path, with supports placed by travelled arc
//! length — bounded, deterministic and flip-free.

use saiakera::geometry::inspect::{SurfaceExpectation, inspect_mesh};
use saiakera::geometry::meshgen::{
    SweepProfile, circle_profile, support_layout, sweep_profile, sweep_profile_with_context,
};
use saiakera::geometry::{
    Budget, DEGENERATE_GEOMETRY, INVALID_DIMENSION, INVALID_PROFILE, SUPPORT_SPACING_TOLERANCE_M,
    TRIANGLE_BUDGET_EXCEEDED,
};
use saiakera::operation::{OPERATION_CANCELLED, OperationContext};
use saiakera::procedural::catalog::RecipeCatalog;
use saiakera::procedural::schema::{
    Invocation, LengthExpr, ParamDef, ParamKind, ParamValue, PlacementSpec, RecipeDef, RecipeOp,
    SweepTemplate,
};
use saiakera::scene::Meter;
use std::collections::BTreeMap;

fn m(value: f32) -> Meter {
    Meter(value)
}

fn pt(x: f32, y: f32, z: f32) -> [Meter; 3] {
    [m(x), m(y), m(z)]
}

/// The first-check sparse bend: two 2 m legs at rail height.
fn sparse_bend() -> Vec<[Meter; 3]> {
    vec![pt(0.0, 1.0, 0.0), pt(2.0, 1.0, 0.0), pt(2.0, 1.0, 2.0)]
}

/// The same polyline, unevenly resampled with extra points on
/// both legs (the clustered control points of the ficha).
fn uneven_bend() -> Vec<[Meter; 3]> {
    vec![
        pt(0.0, 1.0, 0.0),
        pt(0.7, 1.0, 0.0),
        pt(1.9, 1.0, 0.0),
        pt(2.0, 1.0, 0.0),
        pt(2.0, 1.0, 0.3),
        pt(2.0, 1.0, 1.7),
        pt(2.0, 1.0, 2.0),
    ]
}

fn rail(profile_points: u32, path: Vec<[Meter; 3]>) -> SweepProfile {
    SweepProfile {
        profile: circle_profile(m(0.04), profile_points).unwrap(),
        path,
        cap_ends: true,
    }
}

fn ring_vertex(
    mesh: &saiakera::geometry::Mesh,
    ring: usize,
    point: usize,
    per_ring: usize,
) -> [f32; 3] {
    mesh.vertices[ring * per_ring + point].position
}

fn ring_center(mesh: &saiakera::geometry::Mesh, ring: usize, per_ring: usize) -> [f64; 3] {
    let mut sum = [0.0f64; 3];
    for j in 0..per_ring {
        let p = ring_vertex(mesh, ring, j, per_ring);
        for k in 0..3 {
            sum[k] += f64::from(p[k]);
        }
    }
    sum.map(|v| v / per_ring as f64)
}

fn offset(mesh: &saiakera::geometry::Mesh, ring: usize, point: usize, per_ring: usize) -> [f64; 3] {
    let center = ring_center(mesh, ring, per_ring);
    let p = ring_vertex(mesh, ring, point, per_ring);
    [0, 1, 2].map(|k| f64::from(p[k]) - center[k])
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let len = v[0].hypot(v[1]).hypot(v[2]);
    v.map(|c| c / len)
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// AC1: the rail follows the bend (corner ring centred on the
/// corner), the capped mesh is one closed solid with positive
/// volume and no frame flip between consecutive rings, and a
/// 1.5 m pitch puts supports at arcs 0 / 1.5 / 3.0 of the 4 m
/// path with a 1.0 m end remainder exposed.
#[test]
fn sweep_follows_bend_without_frame_flips_and_places_supports_by_arc() {
    let sweep = rail(12, sparse_bend());
    let mesh = sweep_profile(&sweep, &Budget::default()).unwrap();
    assert_eq!(mesh.source, "sweep");
    // 3 rings of 12, two capped ends (rim + centroid each).
    assert_eq!(mesh.vertices.len(), 3 * 12 + 2 * 13);
    assert_eq!(mesh.triangles(), 2 * 12 * 2 + 2 * 12);

    let report = inspect_mesh(
        &mesh,
        "rail",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(report.admissible, "{report:?}");
    assert_eq!(report.connected_components, Some(1));
    assert_eq!(report.open_edges, Some(0));
    assert!(report.volume_m3.unwrap() > 0.0, "outward winding");

    // The bend is followed: the middle ring is centred on the
    // corner point, so tube surface wraps the turn.
    let corner = ring_center(&mesh, 1, 12);
    assert!(
        (corner[0] - 2.0).abs() < 1e-6 && (corner[1] - 1.0).abs() < 1e-6 && corner[2].abs() < 1e-6,
        "corner ring centre {corner:?}"
    );
    // No frame flip: the same profile point keeps a positive,
    // strongly aligned offset (and outward normal) ring to ring.
    for ring in 0..2 {
        for j in 0..12 {
            let a = unit(offset(&mesh, ring, j, 12));
            let b = unit(offset(&mesh, ring + 1, j, 12));
            assert!(
                dot(a, b) > 0.69,
                "ring {ring} point {j} flipped: {}",
                dot(a, b)
            );
        }
    }

    // Deterministic: equal inputs, byte-identical mesh.
    let again = sweep_profile(&sweep, &Budget::default()).unwrap();
    assert_eq!(mesh.id, again.id);
    assert_eq!(mesh.canonical_bytes(), again.canonical_bytes());

    // Supports by travelled distance at a 1.5 m pitch.
    let layout = support_layout(&sweep.path, m(1.5)).unwrap();
    assert_eq!(layout.total_length, m(4.0));
    let arcs: Vec<f32> = layout.supports.iter().map(|s| s.arc.0).collect();
    assert_eq!(arcs, [0.0, 1.5, 3.0]);
    let positions: Vec<[f32; 3]> = layout
        .supports
        .iter()
        .map(|s| [s.position[0].0, s.position[1].0, s.position[2].0])
        .collect();
    assert_eq!(
        positions,
        [[0.0, 1.0, 0.0], [1.5, 1.0, 0.0], [2.0, 1.0, 1.0]]
    );
    assert_eq!(layout.end_remainder, m(1.0));
    // Declared tolerance: consecutive stations are one pitch
    // apart along the arc within SUPPORT_SPACING_TOLERANCE_M.
    for pair in layout.supports.windows(2) {
        let spacing = f64::from(pair[1].arc.0) - f64::from(pair[0].arc.0);
        assert!(
            (spacing - 1.5).abs() <= SUPPORT_SPACING_TOLERANCE_M,
            "spacing {spacing}"
        );
    }
}

/// AC2 / first check: the sparse bend and its equivalent
/// unevenly sampled path place the same supports (within the
/// declared tolerance) and keep the same cross-section
/// orientation at the corner.
#[test]
fn resampling_an_equivalent_path_preserves_supports_and_orientation() {
    let sparse = support_layout(&sparse_bend(), m(1.5)).unwrap();
    let uneven = support_layout(&uneven_bend(), m(1.5)).unwrap();
    assert_eq!(sparse.supports.len(), uneven.supports.len());
    assert_eq!(sparse.total_length, uneven.total_length);
    assert_eq!(sparse.end_remainder, uneven.end_remainder);
    for (a, b) in sparse.supports.iter().zip(&uneven.supports) {
        assert!(
            (f64::from(a.arc.0) - f64::from(b.arc.0)).abs() <= SUPPORT_SPACING_TOLERANCE_M,
            "arc drift {} vs {}",
            a.arc.0,
            b.arc.0
        );
        for k in 0..3 {
            assert!(
                (f64::from(a.position[k].0) - f64::from(b.position[k].0)).abs()
                    <= SUPPORT_SPACING_TOLERANCE_M,
                "support {} component {k} drifted",
                a.index
            );
        }
    }

    let dense_mesh = sweep_profile(&rail(12, uneven_bend()), &Budget::default()).unwrap();
    let sparse_mesh = sweep_profile(&rail(12, sparse_bend()), &Budget::default()).unwrap();
    // The corner is dense ring 3 (after the two extra points
    // on the first leg); its orientation matches the sparse
    // corner ring (ring 1) point for point.
    for j in 0..12 {
        let a = unit(offset(&sparse_mesh, 1, j, 12));
        let b = unit(offset(&dense_mesh, 3, j, 12));
        assert!(
            dot(a, b) > 0.999,
            "corner orientation drifted at point {j}: {}",
            dot(a, b)
        );
        let pa = ring_vertex(&sparse_mesh, 1, j, 12);
        let pb = ring_vertex(&dense_mesh, 3, j, 12);
        for k in 0..3 {
            assert!(
                (f64::from(pa[k]) - f64::from(pb[k])).abs() < 1e-5,
                "corner vertex {j} component {k} moved"
            );
        }
    }
}

/// AC2: an inflection (curvature sign change, where a Frenet
/// frame would flip) and a near-vertical start tangent both
/// sweep without flips, NaNs or a collapsed frame.
#[test]
fn inflection_and_vertical_tangent_do_not_flip_the_frame() {
    // S-bend in plan: turns right, then left.
    let s_path = vec![
        pt(0.0, 0.0, 0.0),
        pt(1.0, 0.0, 0.4),
        pt(2.0, 0.0, 0.4),
        pt(3.0, 0.0, 0.0),
    ];
    let mesh = sweep_profile(&rail(12, s_path), &Budget::default()).unwrap();
    let report = inspect_mesh(
        &mesh,
        "rail",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(report.admissible, "{report:?}");
    assert!(report.volume_m3.unwrap() > 0.0);
    for ring in 0..3 {
        for j in 0..12 {
            let a = unit(offset(&mesh, ring, j, 12));
            let b = unit(offset(&mesh, ring + 1, j, 12));
            assert!(dot(a, b) > 0.85, "inflection flip at ring {ring} point {j}");
        }
    }

    // Near-vertical (exactly vertical) start tangent: the
    // least-aligned-axis initial frame keeps +X as profile
    // point 0 deterministically.
    let vertical = vec![pt(0.0, 0.0, 0.0), pt(0.0, 3.0, 0.0), pt(0.6, 3.4, 0.0)];
    let mesh = sweep_profile(&rail(12, vertical), &Budget::default()).unwrap();
    assert!(mesh.vertices.iter().all(
        |v| v.position.iter().all(|c| c.is_finite()) && v.normal.iter().all(|c| c.is_finite())
    ));
    let first = mesh.vertices[0].position;
    assert!(
        (first[0] - 0.04).abs() < 1e-6 && first[1].abs() < 1e-6 && first[2].abs() < 1e-6,
        "vertical start frames profile point 0 on +X: {first:?}"
    );
    let report = inspect_mesh(
        &mesh,
        "rail",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(report.admissible, "{report:?}");
    assert!(report.volume_m3.unwrap() > 0.0);
}

/// AC2: an open rail has explicit cap semantics — capped is a
/// closed solid; uncapped stays an open tube whose two end
/// rings are boundary edges under the open-surface reading.
#[test]
fn open_rail_cap_semantics_are_explicit() {
    let mut open = rail(12, sparse_bend());
    open.cap_ends = false;
    let mesh = sweep_profile(&open, &Budget::default()).unwrap();
    // No cap vertices or triangles: just the three rings.
    assert_eq!(mesh.vertices.len(), 3 * 12);
    assert_eq!(mesh.triangles(), 2 * 12 * 2);
    let report = inspect_mesh(
        &mesh,
        "rail",
        SurfaceExpectation::OpenSurface,
        &Budget::default(),
    )
    .unwrap();
    assert!(report.admissible, "{report:?}");
    assert_eq!(report.open_edges, Some(24), "two end rings of 12 edges");
}

/// AC3: defects are located before publishing — zero-length
/// segments and cusps name their path vertex, invalid profiles
/// are rejected by kind, excessive work hits the budget (and
/// the support cap) analytically, and a cancelled context
/// aborts with nothing built. The straight extrusion keeps
/// its own contract (covered by the SAI-069 regression).
#[test]
fn sweep_rejects_located_defects_and_excessive_work() {
    // Zero-length segment starting at path[1].
    let dup = rail(
        12,
        vec![
            pt(0.0, 0.0, 0.0),
            pt(1.0, 0.0, 0.0),
            pt(1.0, 0.0, 0.0),
            pt(2.0, 0.0, 0.0),
        ],
    );
    let err = dup.validate().unwrap_err();
    assert_eq!(err.code, DEGENERATE_GEOMETRY);
    assert_eq!(err.path.as_deref(), Some("path[1]"), "{err}");

    // Cusp: the path turns back on itself at path[1].
    let cusp = rail(
        12,
        vec![pt(0.0, 0.0, 0.0), pt(1.0, 0.0, 0.0), pt(0.2, 0.0, 0.0)],
    );
    let err = cusp.validate().unwrap_err();
    assert_eq!(err.code, DEGENERATE_GEOMETRY);
    assert_eq!(err.path.as_deref(), Some("path[1]"), "{err}");
    assert!(err.message.contains("cusp"), "{err}");

    // Invalid profiles: clockwise, non-convex, coincident.
    let mut clockwise = rail(12, sparse_bend());
    clockwise.profile.reverse();
    let err = clockwise.validate().unwrap_err();
    assert_eq!(err.code, INVALID_PROFILE, "{err}");
    let dented = SweepProfile {
        profile: vec![
            [m(0.0), m(0.0)],
            [m(0.05), m(0.0)],
            [m(0.05), m(0.05)],
            [m(0.025), m(0.025)],
            [m(0.0), m(0.05)],
        ],
        path: sparse_bend(),
        cap_ends: true,
    };
    assert_eq!(dented.validate().unwrap_err().code, INVALID_PROFILE);
    let mut coincident = rail(12, sparse_bend());
    coincident.profile[1] = coincident.profile[0];
    assert_eq!(coincident.validate().unwrap_err().code, INVALID_PROFILE);
    assert_eq!(
        circle_profile(m(0.0), 12).unwrap_err().code,
        INVALID_DIMENSION
    );

    // Excessive work, located before allocation: a tiny
    // budget, and a maximal path × profile against the
    // default budget.
    let good = rail(12, sparse_bend());
    let tiny = Budget {
        max_triangles: 10,
        max_vertices: 10,
        max_total_triangles: 10,
    };
    assert_eq!(
        sweep_profile(&good, &tiny).unwrap_err().code,
        TRIANGLE_BUDGET_EXCEEDED
    );
    let huge_path: Vec<[Meter; 3]> = (0..1024).map(|i| pt(i as f32, 0.0, 0.0)).collect();
    let huge = rail(256, huge_path);
    assert_eq!(
        sweep_profile(&huge, &Budget::default()).unwrap_err().code,
        TRIANGLE_BUDGET_EXCEEDED
    );

    // Support layout caps: zero pitch and a pitch that would
    // need more than MAX_SUPPORTS stations.
    assert_eq!(
        support_layout(&sparse_bend(), m(0.0)).unwrap_err().code,
        INVALID_DIMENSION
    );
    let err = support_layout(&sparse_bend(), m(0.001)).unwrap_err();
    assert_eq!(err.code, INVALID_DIMENSION);
    assert_eq!(err.path.as_deref(), Some("spacing"), "{err}");

    // Bounded cancellation: nothing is published.
    let ctx = OperationContext::new(10);
    ctx.token().clone().cancel();
    let err = sweep_profile_with_context(&good, &Budget::default(), &ctx).unwrap_err();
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

/// The editable native rail recipe of AC4: a round profile
/// swept along a bend whose corner `bend_x` and support pitch
/// are typed parameters. `spacing` is `None` for the
/// unsupplemented rail.
fn rail_recipe(spacing: bool) -> RecipeDef {
    let profile: Vec<[LengthExpr; 2]> = circle_profile(m(0.04), 12)
        .unwrap()
        .iter()
        .map(|p| [LengthExpr::Literal(p[0]), LengthExpr::Literal(p[1])])
        .collect();
    let bend_x = LengthExpr::Param("bend_x".to_string());
    RecipeDef {
        version: 1,
        description: "Curved handrail with arc-length supports".to_string(),
        provenance: "SAI-165 test recipe".to_string(),
        actor: None,
        parameters: vec![
            length_param("bend_x", 0.5, 5.0, 2.0),
            length_param("support_spacing", 0.0005, 5.0, 1.5),
        ],
        parts: vec![RecipeOp::Sweep {
            part: "rail".to_string(),
            template: SweepTemplate {
                profile,
                path: vec![
                    [lit(0.0), lit(1.0), lit(0.0)],
                    [bend_x.clone(), lit(1.0), lit(0.0)],
                    [bend_x, lit(1.0), lit(2.0)],
                ],
                cap_ends: true,
            },
            support_spacing: spacing.then(|| LengthExpr::Param("support_spacing".to_string())),
            placement: PlacementSpec::default(),
        }],
        anchors: Vec::new(),
    }
}

/// A catalog with the rail recipe and the named `perimeter`
/// wrapper composing it (the AC4 root).
fn perimeter_catalog(spacing: bool) -> RecipeCatalog {
    let mut catalog = RecipeCatalog::new();
    catalog
        .register("curved_rail", rail_recipe(spacing))
        .unwrap();
    let perimeter = RecipeDef {
        version: 1,
        description: "Named perimeter carrying the curved rail".to_string(),
        provenance: "SAI-165 test recipe".to_string(),
        actor: None,
        parameters: Vec::new(),
        parts: vec![RecipeOp::Compose {
            as_name: "perimeter".to_string(),
            recipe: saiakera::cinematic_composition::RecipeRef::new("curved_rail"),
            parameters: BTreeMap::new(),
            placement: PlacementSpec::default(),
            seed: None,
        }],
        anchors: Vec::new(),
    };
    catalog.register("perimeter", perimeter).unwrap();
    catalog
}

fn invocation_with(name: &str, value: f32) -> Invocation {
    let mut invocation = Invocation::default();
    invocation
        .parameters
        .insert(name.to_string(), ParamValue::Length(m(value)));
    invocation
}

/// AC4 (Rust root): on the named perimeter the resolved root
/// contains exactly one rail and its support anchor ids; the
/// source recipe is unchanged by resolving, the
/// unsupplemented rail keeps the same mesh, and an edit that
/// moves the bend keeps every support id while moving the
/// stations. A failing edit (absurd pitch) publishes nothing
/// and leaves the previous resolution intact (AC3).
#[test]
fn perimeter_root_contains_one_rail_and_its_support_ids() {
    let catalog = perimeter_catalog(true);
    let source_before = rail_recipe(true);
    let asset = catalog
        .resolve("perimeter", &Invocation::default(), &Budget::default())
        .unwrap();
    assert_eq!(asset.parts.len(), 1);
    assert_eq!(asset.parts[0].id, "perimeter/rail");
    assert_eq!(asset.parts[0].kind, "sweep");
    let support_ids: Vec<&str> = asset.anchors.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        support_ids,
        [
            "perimeter/support_0",
            "perimeter/support_1",
            "perimeter/support_2"
        ]
    );
    for anchor in &asset.anchors {
        assert_eq!(anchor.part_id.as_deref(), Some("perimeter/rail"));
    }
    assert_eq!(asset.anchors[1].position, [m(1.5), m(1.0), m(0.0)]);
    assert_eq!(asset.anchors[2].position, [m(2.0), m(1.0), m(1.0)]);

    // The shared definition is only read by resolution.
    assert_eq!(rail_recipe(true), source_before);

    // Unsupplemented rail: same mesh, no support anchors.
    let plain_catalog = perimeter_catalog(false);
    let plain = plain_catalog
        .resolve("perimeter", &Invocation::default(), &Budget::default())
        .unwrap();
    assert!(plain.anchors.is_empty());
    assert_eq!(plain.parts[0].mesh.id, asset.parts[0].mesh.id);
    assert_eq!(
        plain.parts[0].mesh.canonical_bytes(),
        asset.parts[0].mesh.canonical_bytes()
    );

    // Edit (on the rail recipe itself, whose parameters the
    // wrapper does not redeclare): bend_x 2 -> 3 lengthens
    // the path to 5 m. Existing station ids stay stable,
    // stations move with the path (arc 3.0 now lands on the
    // corner), one new station appears at arc 4.5, and the
    // fingerprint rotates.
    let edited = catalog
        .resolve(
            "curved_rail",
            &invocation_with("bend_x", 3.0),
            &Budget::default(),
        )
        .unwrap();
    assert_ne!(edited.fingerprint, asset.fingerprint);
    let edited_ids: Vec<&str> = edited.anchors.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(
        edited_ids,
        ["support_0", "support_1", "support_2", "support_3"]
    );
    let unqualified: Vec<&str> = support_ids
        .iter()
        .map(|id| id.strip_prefix("perimeter/").unwrap())
        .collect();
    assert_eq!(&edited_ids[..3], unqualified.as_slice());
    assert_eq!(edited.anchors[2].position, [m(3.0), m(1.0), m(0.0)]);
    assert_eq!(edited.anchors[3].position, [m(3.0), m(1.0), m(1.5)]);

    // Retain the previous edit on error: an absurd pitch is
    // rejected with its datum located, and the previously
    // resolved asset is untouched (pure resolution, no
    // partial publication).
    let fingerprint_before = edited.fingerprint.clone();
    let err = catalog
        .resolve(
            "curved_rail",
            &invocation_with("support_spacing", 0.001),
            &Budget::default(),
        )
        .unwrap_err();
    assert_eq!(err.code, INVALID_DIMENSION, "{err}");
    assert_eq!(
        err.path.as_deref(),
        Some("parts[0].support_spacing"),
        "{err}"
    );
    assert_eq!(edited.fingerprint, fingerprint_before);
    assert_eq!(edited.parts.len(), 1);
}

/// AC4 wire coherence: the exact JSON the TypeScript planner
/// emits for
/// `geometry.sweep({ profile: circle(meters(0.04)), path }).supports({ every: meters(1.5) })`
/// deserializes as a recipe here and resolves to the same
/// one-rail root Rust builds natively (captured verbatim from
/// `Rail.toRecipeDocument()` on the SAI-165 bend path).
#[test]
fn typescript_recipe_document_resolves_in_rust() {
    let document = r#"{"version":1,"description":"Curved rail rail","provenance":"SAI-165 SDK plan","parameters":[],"parts":[{"sweep":{"part":"rail","template":{"profile":[[{"literal":0.04},{"literal":0}],[{"literal":0.03695518130045147},{"literal":0.015307337294603592}],[{"literal":0.028284271247461905},{"literal":0.028284271247461898}],[{"literal":0.015307337294603594},{"literal":0.03695518130045147}],[{"literal":2.4492935982947064e-18},{"literal":0.04}],[{"literal":-0.015307337294603589},{"literal":0.03695518130045147}],[{"literal":-0.028284271247461898},{"literal":0.028284271247461905}],[{"literal":-0.03695518130045147},{"literal":0.015307337294603596}],[{"literal":-0.04},{"literal":4.898587196589413e-18}],[{"literal":-0.03695518130045147},{"literal":-0.015307337294603587}],[{"literal":-0.02828427124746191},{"literal":-0.028284271247461898}],[{"literal":-0.015307337294603613},{"literal":-0.03695518130045146}],[{"literal":-7.347880794884118e-18},{"literal":-0.04}],[{"literal":0.015307337294603601},{"literal":-0.036955181300451466}],[{"literal":0.028284271247461894},{"literal":-0.02828427124746191}],[{"literal":0.03695518130045146},{"literal":-0.015307337294603617}]],"path":[[{"literal":0},{"literal":1},{"literal":0}],[{"literal":2},{"literal":1},{"literal":0}],[{"literal":2},{"literal":1},{"literal":2}]],"cap_ends":true},"placement":{"offset":[{"literal":0},{"literal":0},{"literal":0}]},"support_spacing":{"literal":1.5}}}],"anchors":[]}"#;
    let recipe: RecipeDef = serde_json::from_str(document).unwrap();
    let mut catalog = RecipeCatalog::new();
    catalog.register("perimeter", recipe).unwrap();
    let asset = catalog
        .resolve("perimeter", &Invocation::default(), &Budget::default())
        .unwrap();
    assert_eq!(asset.parts.len(), 1);
    assert_eq!(asset.parts[0].id, "rail");
    assert_eq!(asset.parts[0].kind, "sweep");
    assert_eq!(asset.parts[0].mesh.source, "sweep");
    // 3 rings of 16 profile points, both caps.
    assert_eq!(asset.parts[0].mesh.vertices.len(), 3 * 16 + 2 * 17);
    let ids: Vec<&str> = asset.anchors.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["support_0", "support_1", "support_2"]);
    assert_eq!(asset.anchors[1].position, [m(1.5), m(1.0), m(0.0)]);
    assert_eq!(asset.anchors[2].position, [m(2.0), m(1.0), m(1.0)]);
}
