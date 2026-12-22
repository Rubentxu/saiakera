//! SAI-167 executable evidence: 256 identifiable
//! instances over one resident prototype, measured on
//! separated axes (resident bytes, preparation charges,
//! expansion work, native draw) with real durations.
//!
//! Run: `cargo run --release --locked --example sai167_gallery`
//!
//! Prints one line per accreditation check. GPU batching
//! and GPU draw counts are NOT_RUN in this edition: the
//! only draw evidence printed is the native CPU still.

use glam::{Mat3, Vec3};
use saiakera::geometry::{Budget, ShapeDescriptor};
use saiakera::modules::meshview::MeshViewLimits;
use saiakera::modules::transforms::Affine3;
use saiakera::modules::{Camera, CameraMode, ResolvedCamera};
use saiakera::operation::OperationContext;
use saiakera::procedural::gallery::{Gallery, GalleryNaming, GallerySpec, MaterialBinding};
use saiakera::scene::Meter;
use std::time::Instant;

fn m(value: f32) -> Meter {
    Meter(value)
}

/// Asymmetric in every axis so rotations are observable.
fn descriptor() -> ShapeDescriptor {
    ShapeDescriptor::Box {
        size: [m(0.7), m(1.1), m(0.35)],
    }
}

fn main() {
    let budget = Budget::default();
    let naming = || GalleryNaming::root("tick", "gallery-actor");
    let steel = || MaterialBinding::new("steel", [180, 180, 185]);

    // AC1: 256 linear bays — one prototype, 256 keys,
    // one transform per copy.
    let ctx = OperationContext::new(1_000_000);
    let started = Instant::now();
    let gallery256 = Gallery::from_descriptor(
        GallerySpec::linear(7, 256, [m(1.2), m(0.0), m(0.0)]),
        naming(),
        descriptor(),
        steel(),
        &budget,
        &ctx,
    )
    .expect("256-bay gallery builds");
    let build_ms = started.elapsed().as_secs_f64() * 1_000.0;
    let report = gallery256.report();
    let unique_keys = {
        let mut keys: Vec<&str> = gallery256
            .instances()
            .iter()
            .map(|i| i.key.as_str())
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys.len()
    };
    println!(
        "AC1 linear256: instances={} unique_keys={} resident_prototypes={} prototype_builds={} resident_bytes={} logical_triangles={} logical_bytes={} prepare_charges={} build_ms={:.3}",
        report.instances,
        unique_keys,
        report.resident_prototypes,
        report.prototype_builds,
        report.resident_geometry_bytes,
        report.logical_triangles,
        report.logical_expansion_bytes,
        ctx.used(),
        build_ms
    );

    // AC1 (radial): 12 ticks, angle step 30 degrees, the
    // last tick at 330 degrees — no duplicate at 360.
    let started = Instant::now();
    let radial = Gallery::from_descriptor(
        GallerySpec::radial(3, 12, m(2.0)),
        naming(),
        descriptor(),
        steel(),
        &budget,
        &OperationContext::unlimited(),
    )
    .expect("radial gallery builds");
    let radial_ms = started.elapsed().as_secs_f64() * 1_000.0;
    let last = radial.instances()[11].transform.translation;
    println!(
        "AC1 radial12: instances={} angle_step_deg={:.1} last_translation=({:.3},{:.3},{:.3}) first_translation=({:.3},{:.3},{:.3}) build_ms={:.3}",
        radial.instances().len(),
        radial.spec().spacing.angle_step(12).unwrap().to_degrees(),
        last.x,
        last.y,
        last.z,
        radial.instances()[0].transform.translation.x,
        radial.instances()[0].transform.translation.y,
        radial.instances()[0].transform.translation.z,
        radial_ms
    );

    // AC2: expansion equals the placed form under a
    // rotated parent (vertex check), and appending a bay
    // keeps surviving keys and linear transforms.
    let parent = Affine3 {
        linear: Mat3::from_rotation_y(25.0f32.to_radians()),
        translation: Vec3::new(0.5, -0.25, 1.0),
    };
    let started = Instant::now();
    let expanded = gallery256.expand_parts(&parent);
    let expand_ms = started.elapsed().as_secs_f64() * 1_000.0;
    let mut max_vertex_error = 0.0f32;
    for (part, inst) in expanded.iter().zip(gallery256.instances()) {
        let placement = Affine3 {
            linear: Mat3::from_cols_array_2d(&part.placement_linear),
            translation: Vec3::from_array(part.placement_translation.map(|v| v.0)),
        };
        for (baked, proto) in part
            .mesh
            .vertices
            .iter()
            .zip(gallery256.prototype().vertices.iter())
        {
            let via_baked = placement.apply_point(Vec3::from_array(baked.position));
            let via_placed = inst.world_point(&parent, Vec3::from_array(proto.position));
            max_vertex_error = max_vertex_error.max((via_baked - via_placed).length());
        }
    }
    let small = Gallery::from_descriptor(
        GallerySpec::linear(9, 4, [m(1.0), m(0.0), m(0.0)]),
        naming(),
        descriptor(),
        steel(),
        &budget,
        &OperationContext::unlimited(),
    )
    .expect("small gallery builds");
    let longer = small
        .with_count(5, &budget, &OperationContext::unlimited())
        .expect("appending one bay builds");
    let prefix_keys_equal = longer.instances()[..4]
        .iter()
        .map(|i| i.key.clone())
        .collect::<Vec<_>>()
        == small
            .instances()
            .iter()
            .map(|i| i.key.clone())
            .collect::<Vec<_>>();
    let prefix_transforms_equal = longer.instances()[..4]
        .iter()
        .map(|i| i.transform)
        .collect::<Vec<_>>()
        == small
            .instances()
            .iter()
            .map(|i| i.transform)
            .collect::<Vec<_>>();
    println!(
        "AC2 expanded256: parts={} max_vertex_error_m={:.3e} expand_ms={:.3} append_keys_equal={} append_transforms_equal={} append_prototype_builds={}",
        expanded.len(),
        max_vertex_error,
        expand_ms,
        prefix_keys_equal,
        prefix_transforms_equal,
        longer.prototype_builds()
    );

    // AC3: a logical expansion over quota is rejected
    // even though residency is one small prototype.
    let tight = Budget {
        max_total_triangles: 100,
        ..Budget::default()
    };
    let rejected = Gallery::from_descriptor(
        GallerySpec::linear(5, 256, [m(1.0), m(0.0), m(0.0)]),
        naming(),
        descriptor(),
        steel(),
        &tight,
        &OperationContext::unlimited(),
    )
    .unwrap_err();
    println!(
        "AC3 over_quota: rejected_code={} resident_bytes_one_prototype={} logical_triangles_would_be={}",
        rejected.code, report.resident_geometry_bytes, report.logical_triangles
    );

    // AC4: move one copy, rebind another — exactly those
    // two records change; the prototype Arc is untouched.
    let mut edited = gallery256.clone();
    let prototype_before = edited.prototype().clone();
    let builds_before = edited.prototype_builds();
    let moved_to = Affine3 {
        linear: Mat3::from_rotation_y(0.5),
        translation: Vec3::new(3.0, 0.25, -1.0),
    };
    let move_edit = edited
        .move_instance("tick-7", moved_to)
        .expect("move tick-7");
    let brass = MaterialBinding::new("brass", [200, 160, 60]);
    let material_edit = edited
        .set_instance_material("tick-9", brass.clone())
        .expect("rebind tick-9");
    let changed_transforms = edited
        .instances()
        .iter()
        .zip(gallery256.instances())
        .filter(|(a, b)| a.transform != b.transform)
        .count();
    let changed_materials = edited
        .instances()
        .iter()
        .zip(gallery256.instances())
        .filter(|(a, b)| a.material != b.material)
        .count();
    println!(
        "AC4 edits: moved={} material_rebound={} changed_transforms={} changed_materials={} prototype_ptr_equal={} prototype_builds_before={} prototype_builds_after={}",
        move_edit.key,
        material_edit.key,
        changed_transforms,
        changed_materials,
        std::sync::Arc::ptr_eq(edited.prototype(), &prototype_before),
        builds_before,
        edited.prototype_builds()
    );

    // Native view (device-free CPU still) on a small
    // gallery: picks name stable keys. GPU draws: NOT_RUN.
    let small3 = Gallery::from_descriptor(
        GallerySpec::linear(17, 3, [m(1.2), m(0.0), m(0.0)]),
        naming(),
        descriptor(),
        steel(),
        &budget,
        &OperationContext::unlimited(),
    )
    .expect("small native gallery builds");
    let camera = ResolvedCamera::new(&Camera {
        eye: [0.0, 0.0, 6.0],
        eye_end: None,
        target: [0.0, 0.0, 0.0],
        target_actor: None,
        fov_deg: 38.0,
        up: Some([0.0, 1.0, 0.0]),
        mode: CameraMode::Fixed,
    })
    .expect("camera builds");
    let resolved = small3.to_resolved(&Affine3::identity(), None);
    let started = Instant::now();
    let native = small3
        .render_native(&resolved, &camera, &MeshViewLimits::default())
        .expect("native render");
    let native_ms = started.elapsed().as_secs_f64() * 1_000.0;
    println!(
        "AC3 native: backend={} subjects={} logical_triangles_offered={} pixels_drawn={} render_ms={:.3} gpu_draws=NOT_RUN",
        native.report.backend,
        native.report.subjects,
        native.report.logical_triangles_offered,
        native.report.pixels_drawn,
        native_ms
    );
    for inst in small3.instances() {
        let (x, y) = pixel_of(&camera, inst.transform.translation);
        println!(
            "AC2 native_pick: key={} pick={:?}",
            inst.key,
            native.pick(x, y).unwrap_or_else(|| "<none>".to_string())
        );
    }
}

fn pixel_of(camera: &ResolvedCamera, point: Vec3) -> (usize, usize) {
    use saiakera::scene::{H, W};
    let v = point - camera.eye;
    let z = v.dot(camera.forward);
    let sx = v.dot(camera.right) / (z * camera.k * W as f32 / H as f32);
    let sy = v.dot(camera.up) / (z * camera.k);
    let px = (sx + 1.0) * 0.5 * W as f32;
    let py = (1.0 - sy) * 0.5 * H as f32;
    (
        (px.floor() as usize).min(W - 1),
        (py.floor() as usize).min(H - 1),
    )
}
