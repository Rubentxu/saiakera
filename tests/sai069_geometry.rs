//! SAI-069 public surface exercised from outside the crate: v1
//! declarations (a `scene` subject box, a `modules` sphere
//! instance) become geometry descriptors that generate meshes,
//! and unsupported kinds refuse instead of becoming boxes.

use saiakera::geometry::meshgen::{RodBetweenPoints, generate, rod_between_points};
use saiakera::geometry::{Budget, ShapeDescriptor, UNSUPPORTED_SHAPE};
use saiakera::scene::{Meter, SubjectShape};

fn m(value: f32) -> Meter {
    Meter(value)
}

#[test]
fn v1_subject_box_generates_its_box_mesh() {
    let subject: saiakera::scene::Subject = serde_json::from_str(
        r#"{"id":"carro","shape":{"box":{"size":[2.4,1.4,1.6]}},"position":[-11,0,0]}"#,
    )
    .unwrap();
    let descriptor = ShapeDescriptor::try_from(subject.shape).unwrap();
    let mesh = generate(&descriptor, &Budget::default()).unwrap();
    assert_eq!(mesh.source, "box");
    assert_eq!(mesh.vertices.len(), 24);
    assert_eq!(mesh.triangles(), 12);
    // The generated envelope keeps the v1 physical size exactly.
    for axis in 0..3 {
        let min = mesh
            .vertices
            .iter()
            .map(|v| v.position[axis])
            .fold(f32::INFINITY, f32::min);
        let max = mesh
            .vertices
            .iter()
            .map(|v| v.position[axis])
            .fold(f32::NEG_INFINITY, f32::max);
        let want = [2.4, 1.4, 1.6][axis];
        assert!((max - min - want).abs() < 1e-5, "axis {axis}: {min}..{max}");
    }
}

#[test]
fn v1_modules_sphere_generates_and_round_trips() {
    let instance: saiakera::modules::Instance = serde_json::from_str(
        r#"{"id":"lentes","form":"sphere","radius":0.11,"position":[-3.2,2.3,0]}"#,
    )
    .unwrap();
    let descriptor = ShapeDescriptor::from_modules_instance(&instance).unwrap();
    let mesh = generate(&descriptor, &Budget::default()).unwrap();
    assert_eq!(mesh.source, "sphere");
    for vertex in &mesh.vertices {
        let r =
            (vertex.position[0].powi(2) + vertex.position[1].powi(2) + vertex.position[2].powi(2))
                .sqrt();
        assert!((r - 0.11).abs() < 1e-6, "vertex at radius {r}");
    }
    let (form, size, radius) = descriptor.to_modules().unwrap();
    assert_eq!(form, saiakera::modules::Form::Sphere);
    assert_eq!(size, None);
    assert_eq!(radius, Some(0.11));
}

#[test]
fn capsule_has_no_v1_projection() {
    let descriptor: ShapeDescriptor = serde_json::from_str(
        r#"{"capsule":{"radius":0.5,"length":2.0,"segments":24,"hemisphere_rings":10}}"#,
    )
    .unwrap();
    let mesh = generate(&descriptor, &Budget::default()).unwrap();
    assert_eq!(mesh.source, "capsule");
    assert_eq!(descriptor.to_modules().unwrap_err().code, UNSUPPORTED_SHAPE);
    // Total height is length + 2 * radius, apex to apex.
    let max_y = mesh
        .vertices
        .iter()
        .map(|v| v.position[1])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!((max_y - 1.5).abs() < 1e-5, "capsule top at {max_y}");
}

#[test]
fn rod_wire_round_trips_and_generates() {
    let rod: RodBetweenPoints =
        serde_json::from_str(r#"{"from":[0,0,0],"to":[0,3,4],"radius":0.25,"segments":16}"#)
            .unwrap();
    assert_eq!(rod.from, [m(0.0), m(0.0), m(0.0)]);
    let mesh = rod_between_points(&rod, &Budget::default()).unwrap();
    assert_eq!(mesh.source, "rod");
    assert_eq!(mesh, rod_between_points(&rod, &Budget::default()).unwrap());
}

#[test]
fn glb_subject_refuses_geometry_conversion() {
    let shape: SubjectShape =
        serde_json::from_str(r#"{"glb":{"path":"carro.glb","fallback_size":[2.4,1.4,1.6]}}"#)
            .unwrap();
    // The fallback box exists in the v1 declaration, but taking
    // it as geometry is a caller decision, never automatic here.
    let err = ShapeDescriptor::try_from(shape).unwrap_err();
    assert_eq!(err.code, UNSUPPORTED_SHAPE);
}
