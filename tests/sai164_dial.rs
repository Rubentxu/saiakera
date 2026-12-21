//! SAI-164: a brass dial with a hollow rim and a bevelled
//! profile, turned from one brief typed recipe over the
//! generalized closed-profile revolution.

use saiakera::geometry::inspect::{SurfaceExpectation, inspect_mesh};
use saiakera::geometry::meshgen::{estimate, generate};
use saiakera::geometry::{
    Budget, INVALID_DIMENSION, INVALID_PROFILE, INVALID_TESSELLATION, ShapeDescriptor,
    bevelled_annulus_profile,
};
use saiakera::procedural::resolve::inspect_asset;
use saiakera::procedural::schema::{
    INVALID_PARAMETER, Invocation, ParamValue, ProceduralError, RecipeDef, UNSUPPORTED_RECIPE_KIND,
};
use saiakera::procedural::{DIAL_ID, dial_catalog};
use saiakera::scene::Meter;

const INNER: f32 = 0.30;
const OUTER: f32 = 0.50;
const THICKNESS: f32 = 0.08;

fn dial_invocation() -> Invocation {
    let mut invocation = Invocation::default();
    invocation
        .parameters
        .insert("inner_radius".to_string(), ParamValue::Length(Meter(INNER)));
    invocation
        .parameters
        .insert("outer_radius".to_string(), ParamValue::Length(Meter(OUTER)));
    invocation.parameters.insert(
        "thickness".to_string(),
        ParamValue::Length(Meter(THICKNESS)),
    );
    invocation
        .parameters
        .insert("bevel".to_string(), ParamValue::Length(Meter(0.015)));
    invocation
        .parameters
        .insert("segments".to_string(), ParamValue::Count(48));
    invocation
}

fn resolve_dial(invocation: &Invocation) -> saiakera::procedural::resolve::ResolvedAsset {
    dial_catalog()
        .unwrap()
        .resolve(DIAL_ID, invocation, &Budget::default())
        .unwrap()
}

fn radial(position: [f32; 3]) -> f64 {
    f64::from(position[0]).hypot(f64::from(position[2]))
}

/// AC1: the named dial resolves to one hollow rim whose part id
/// and attachment anchors survive a parameter edit; the centre
/// stays open (no vertex inside the inner radius) and the solid
/// is closed with one component — the single profile seam.
#[test]
fn dial_recipe_is_hollow_and_keeps_anchors_after_edit() {
    let asset = resolve_dial(&dial_invocation());
    assert_eq!(asset.recipe_id, DIAL_ID);
    assert_eq!(asset.parts.len(), 1);
    assert_eq!(asset.parts[0].id, "rim");
    assert_eq!(asset.parts[0].actor, DIAL_ID);
    assert_eq!(asset.parts[0].kind, "shape");
    let ShapeDescriptor::Revolution { profile, segments } =
        &asset.parts[0].descriptor.clone().unwrap()
    else {
        panic!("the dial part must resolve to a revolution descriptor");
    };
    assert_eq!(profile.len(), 8, "four corners, each cut by the bevel");
    assert_eq!(*segments, 48);
    // 8 closed bands, two triangles per segment per band.
    assert_eq!(asset.parts[0].mesh.triangles(), 8 * 2 * 48);
    let (vertices, triangles) = estimate(&asset.parts[0].descriptor.clone().unwrap());
    assert_eq!(vertices as usize, asset.parts[0].mesh.vertices.len());
    assert_eq!(triangles as usize, asset.parts[0].mesh.triangles());

    let names: Vec<&str> = asset.anchors.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["outer_rim", "inner_rim", "centre"]);
    for anchor in &asset.anchors {
        assert_eq!(anchor.part_id.as_deref(), Some("rim"), "{}", anchor.name);
    }
    assert_eq!(
        asset.anchors[0].position,
        [Meter(OUTER), Meter(0.0), Meter(0.0)]
    );
    assert_eq!(
        asset.anchors[1].position,
        [Meter(INNER), Meter(0.0), Meter(0.0)]
    );
    assert_eq!(
        asset.anchors[2].position,
        [Meter(0.0), Meter(0.0), Meter(0.0)]
    );

    // The hollow centre: the closest surface sits at the inner
    // radius; nothing fills the middle.
    let min_radius = asset.parts[0]
        .mesh
        .vertices
        .iter()
        .map(|v| radial(v.position))
        .fold(f64::INFINITY, f64::min);
    assert!(
        (min_radius - f64::from(INNER)).abs() < 1e-6,
        "min vertex radius {min_radius} must equal the inner radius {INNER}"
    );

    // Parameter edit: same part id, same anchors (moved with the
    // rim), different fingerprint.
    let mut edited = dial_invocation();
    edited
        .parameters
        .insert("outer_radius".to_string(), ParamValue::Length(Meter(0.80)));
    edited
        .parameters
        .insert("thickness".to_string(), ParamValue::Length(Meter(0.12)));
    edited
        .parameters
        .insert("bevel".to_string(), ParamValue::Length(Meter(0.02)));
    edited
        .parameters
        .insert("segments".to_string(), ParamValue::Count(24));
    let edited_asset = resolve_dial(&edited);
    assert_ne!(edited_asset.fingerprint, asset.fingerprint);
    assert_eq!(edited_asset.parts[0].id, asset.parts[0].id);
    let edited_names: Vec<&str> = edited_asset
        .anchors
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(edited_names, names);
    assert_eq!(edited_asset.anchors[0].position[0], Meter(0.80));
    assert_eq!(edited_asset.parts[0].mesh.triangles(), 8 * 2 * 24);

    // Closed solid under inspection: one component, no open
    // edges, positive volume.
    let report =
        inspect_asset(&asset, SurfaceExpectation::ClosedSolid, &Budget::default()).unwrap();
    let part = &report.parts[0];
    assert!(part.admissible, "{part:?}");
    assert_eq!(part.connected_components, Some(1));
    assert_eq!(part.open_edges, Some(0));
    assert_eq!(part.non_manifold_edges, Some(0));
    assert_eq!(part.inconsistent_winding_edges, Some(0));
    assert_eq!(part.degenerate_triangles, Some(0));
    assert!(
        part.volume_m3.unwrap() > 0.0,
        "outward winding: {:?}",
        part.volume_m3
    );
}

/// AC2: the unbevelled dial volume matches the analytic annulus
/// within the declared tessellation tolerance (the regular
/// polygon factor), the bevelled dial loses exactly the chamfer
/// material, changing detail keeps anchors, normals agree with
/// winding, and the dial has no pole faces at all.
#[test]
fn dial_volume_matches_analytic_annulus_within_declared_tolerance() {
    // Declared tolerance: the discrete solid is the analytic
    // annulus of the regular segments-gon,
    // V = pi (R^2 - r^2) t * sin(2 pi / n) / (2 pi / n);
    // the comparison below also stays within 0.5% of the plain
    // analytic value at n = 64.
    let mut plain = dial_invocation();
    plain
        .parameters
        .insert("bevel".to_string(), ParamValue::Length(Meter(0.0)));
    plain
        .parameters
        .insert("segments".to_string(), ParamValue::Count(64));
    let asset = resolve_dial(&plain);
    let report =
        inspect_asset(&asset, SurfaceExpectation::ClosedSolid, &Budget::default()).unwrap();
    let volume = report.parts[0].volume_m3.expect("closed solid volume");
    let analytic = std::f64::consts::PI
        * (f64::from(OUTER).powi(2) - f64::from(INNER).powi(2))
        * f64::from(THICKNESS);
    let n = 64.0f64;
    let polygon =
        analytic * (2.0 * std::f64::consts::PI / n).sin() / (2.0 * std::f64::consts::PI / n);
    assert!(
        (volume - polygon).abs() / polygon < 1e-4,
        "volume {volume} vs polygon annulus {polygon}"
    );
    assert!(
        (volume - analytic).abs() / analytic < 0.005,
        "volume {volume} vs analytic annulus {analytic} beyond the declared 0.5% tolerance"
    );

    // Bevel removes material but keeps a positive volume.
    let bevelled = resolve_dial(&dial_invocation());
    let bevelled_report = inspect_asset(
        &bevelled,
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    let bevelled_volume = bevelled_report.parts[0].volume_m3.unwrap();
    assert!(
        bevelled_volume > 0.0 && bevelled_volume < volume - 0.0,
        "{bevelled_volume} vs plain {volume}"
    );
    // At equal detail the bevel must remove the four corner
    // prisms: compare against the unbevelled 48-segment dial.
    let mut plain48 = dial_invocation();
    plain48
        .parameters
        .insert("bevel".to_string(), ParamValue::Length(Meter(0.0)));
    let plain48_asset = resolve_dial(&plain48);
    let plain48_volume = inspect_asset(
        &plain48_asset,
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap()
    .parts[0]
        .volume_m3
        .unwrap();
    assert!(bevelled_volume < plain48_volume);

    // Detail change keeps anchors and part identity.
    for segments in [16u32, 96] {
        let mut invocation = dial_invocation();
        invocation
            .parameters
            .insert("segments".to_string(), ParamValue::Count(segments));
        let detailed = resolve_dial(&invocation);
        assert_eq!(detailed.parts[0].id, "rim");
        assert_eq!(detailed.anchors.len(), 3);
        assert_eq!(
            detailed.anchors[0].position,
            [Meter(OUTER), Meter(0.0), Meter(0.0)]
        );
        assert_eq!(
            detailed.parts[0].mesh.triangles(),
            8 * 2 * segments as usize
        );
    }

    // Outward normals agree with winding on every triangle, and
    // the dial has no pole (axis) vertices, hence no pole faces.
    let mesh = &bevelled.parts[0].mesh;
    assert!(mesh.vertices.iter().all(|v| radial(v.position) > 0.0));
    for tri in mesh.indices.as_chunks::<3>().0 {
        let points: Vec<[f32; 3]> = tri
            .iter()
            .map(|&i| mesh.vertices[i as usize].position)
            .collect();
        let normal = mesh.vertices[tri[0] as usize].normal;
        let edge = |a: usize, b: usize| {
            [
                points[a][0] - points[b][0],
                points[a][1] - points[b][1],
                points[a][2] - points[b][2],
            ]
        };
        let (u, v) = (edge(1, 0), edge(2, 0));
        let geometric = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let dot: f32 = geometric
            .iter()
            .zip(normal.iter())
            .map(|(g, n)| g * n)
            .sum();
        assert!(dot > 0.0, "vertex normal disagrees with winding on {tri:?}");
    }
}

/// A disc profile (inner radius zero at the descriptor level)
/// still turns into a closed solid: two pole vertices, fans,
/// no degenerate triangles.
#[test]
fn revolution_with_axis_points_caps_without_degenerate_faces() {
    let profile =
        bevelled_annulus_profile(Meter(0.0), Meter(0.5), Meter(THICKNESS), Meter(0.015)).unwrap();
    let descriptor = ShapeDescriptor::Revolution {
        profile,
        segments: 32,
    };
    let mesh = generate(&descriptor, &Budget::default()).unwrap();
    let poles = mesh
        .vertices
        .iter()
        .filter(|v| radial(v.position) == 0.0)
        .count();
    assert_eq!(poles, 2);
    let report = inspect_mesh(
        &mesh,
        "disc",
        SurfaceExpectation::ClosedSolid,
        &Budget::default(),
    )
    .unwrap();
    assert!(report.admissible, "{report:?}");
    assert_eq!(report.degenerate_triangles, Some(0));
    assert!(report.volume_m3.unwrap() > 0.0);
}

/// Whether segment `a..b` meets triangle `t` (Möller–Trumbore,
/// either side; the dial triangles are far from the rays used).
fn segment_hits_triangle(a: [f64; 3], b: [f64; 3], t: [[f64; 3]; 3]) -> bool {
    let sub = |x: [f64; 3], y: [f64; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let cross = |x: [f64; 3], y: [f64; 3]| {
        [
            x[1] * y[2] - x[2] * y[1],
            x[2] * y[0] - x[0] * y[2],
            x[0] * y[1] - x[1] * y[0],
        ]
    };
    let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let dir = sub(b, a);
    let e1 = sub(t[1], t[0]);
    let e2 = sub(t[2], t[0]);
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return false;
    }
    let inv = 1.0 / det;
    let tv = sub(a, t[0]);
    let u = dot(tv, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = cross(tv, e1);
    let v = dot(dir, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let w = dot(e2, q) * inv;
    (0.0..=1.0).contains(&w)
}

/// First check, geometry level: from a low camera the hollow
/// centre is open (rays through the middle meet no surface)
/// while rays through the rim are blocked — the seam and the
/// hole a native view would show, without rasterizing.
#[test]
fn low_camera_rays_pass_through_the_hole_and_stop_at_the_rim() {
    let asset = resolve_dial(&dial_invocation());
    let mesh = &asset.parts[0].mesh;
    let triangles: Vec<[[f64; 3]; 3]> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|tri| {
            tri.map(|i| {
                let p = mesh.vertices[i as usize].position;
                [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
            })
        })
        .collect();
    let hits = |a: [f64; 3], b: [f64; 3]| triangles.iter().any(|t| segment_hits_triangle(a, b, *t));
    // Low camera at (0, 0.6, 2) looking down at the dial centre
    // and beyond: the central ray passes through the top opening
    // and out the bottom, while a parallel ray aimed at the rim
    // is stopped by the bevelled top face.
    assert!(
        !hits([0.0, 0.6, 2.0], [0.0, -0.3, -1.0]),
        "centre ray must pass"
    );
    assert!(
        hits([0.4, 0.6, 2.0], [0.4, -0.3, -1.0]),
        "rim ray must be blocked"
    );
    assert!(
        !hits([0.0, 2.0, 0.0], [0.0, -2.0, 0.0]),
        "vertical centre ray must pass"
    );
    // Vertical ray beside the hole (x = inner radius + half the
    // rim width) strikes the top face.
    assert!(
        hits([0.4, 2.0, 0.0], [0.4, -2.0, 0.0]),
        "top-face ray must be blocked"
    );
}

/// AC3: crossing, negative, clockwise and oversized profiles,
/// excessive segment counts and impossible bevels are rejected
/// before expansion; an unsupported boolean operation returns
/// the actionable unsupported-kind limitation; the recipe can
/// never close the hollow centre.
#[test]
fn invalid_profiles_bevels_and_boolean_ops_are_rejected() {
    let generate_profile = |points: &[[f32; 2]]| {
        let descriptor = ShapeDescriptor::Revolution {
            profile: points.iter().map(|p| [Meter(p[0]), Meter(p[1])]).collect(),
            segments: 16,
        };
        generate(&descriptor, &Budget::default()).unwrap_err()
    };
    // Bow-tie crossing.
    let error = generate_profile(&[[0.3, -0.04], [0.5, 0.04], [0.3, 0.04], [0.5, -0.04]]);
    assert_eq!(error.code, INVALID_PROFILE, "{error}");
    // Negative radius.
    let error = generate_profile(&[[-0.1, -0.04], [0.5, -0.04], [0.5, 0.04], [0.3, 0.04]]);
    assert_eq!(error.code, INVALID_PROFILE, "{error}");
    // Clockwise (negative shoelace area).
    let error = generate_profile(&[[0.3, 0.04], [0.5, 0.04], [0.5, -0.04], [0.3, -0.04]]);
    assert_eq!(error.code, INVALID_PROFILE, "{error}");
    // Coincident neighbours.
    let error = generate_profile(&[[0.3, -0.04], [0.3, -0.04], [0.5, 0.04]]);
    assert_eq!(error.code, INVALID_PROFILE, "{error}");

    // Excessive segment count at the descriptor level.
    let descriptor = ShapeDescriptor::Revolution {
        profile: bevelled_annulus_profile(Meter(INNER), Meter(OUTER), Meter(THICKNESS), Meter(0.0))
            .unwrap(),
        segments: 257,
    };
    let error = generate(&descriptor, &Budget::default()).unwrap_err();
    assert_eq!(error.code, INVALID_TESSELLATION, "{error}");

    // Excessive detail through the recipe: rejected on the
    // declared count range, before any expansion.
    let mut invocation = dial_invocation();
    invocation
        .parameters
        .insert("segments".to_string(), ParamValue::Count(257));
    let error: ProceduralError = dial_catalog()
        .unwrap()
        .resolve(DIAL_ID, &invocation, &Budget::default())
        .unwrap_err();
    assert_eq!(error.code, INVALID_PARAMETER, "{error}");

    // Impossible bevels name the violated limit.
    let mut invocation = dial_invocation();
    invocation
        .parameters
        .insert("bevel".to_string(), ParamValue::Length(Meter(0.05)));
    let error = dial_catalog()
        .unwrap()
        .resolve(DIAL_ID, &invocation, &Budget::default())
        .unwrap_err();
    assert_eq!(error.code, INVALID_DIMENSION, "{error}");
    assert_eq!(error.path.as_deref(), Some("bevel"), "{error}");
    assert!(error.message.contains("half the thickness"), "{error}");

    let mut invocation = dial_invocation();
    invocation
        .parameters
        .insert("thickness".to_string(), ParamValue::Length(Meter(0.4)));
    invocation
        .parameters
        .insert("bevel".to_string(), ParamValue::Length(Meter(0.11)));
    let error = dial_catalog()
        .unwrap()
        .resolve(DIAL_ID, &invocation, &Budget::default())
        .unwrap_err();
    assert_eq!(error.code, INVALID_DIMENSION, "{error}");
    assert!(error.message.contains("half the radial width"), "{error}");

    // The hollow centre cannot be closed by invocation: the
    // inner radius parameter itself refuses zero.
    let mut invocation = dial_invocation();
    invocation
        .parameters
        .insert("inner_radius".to_string(), ParamValue::Length(Meter(0.0)));
    let error = dial_catalog()
        .unwrap()
        .resolve(DIAL_ID, &invocation, &Budget::default())
        .unwrap_err();
    assert_eq!(error.code, INVALID_PARAMETER, "{error}");

    // An unsupported boolean operation is an actionable
    // limitation, never an approximated part.
    let document = r#"{"version":1,"parts":[{"boolean":{"part":"rim","op":"subtract"}}]}"#;
    let error = RecipeDef::parse(document.as_bytes()).unwrap_err();
    assert_eq!(error.code, UNSUPPORTED_RECIPE_KIND, "{error}");
    assert!(error.message.contains("boolean"), "{error}");
}
