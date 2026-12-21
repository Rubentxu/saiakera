//! Runnable consumer for the bounded opaque indexed-mesh
//! view (SAI-163): the asymmetric frame fixture from
//! `meshview-ensayo.json`, rotated by its parent rig,
//! re-projected through the resolved-sample boundary.
//!
//! The frame is a caller-owned indexed mesh (measured
//! evidence); the marker behind its opening is a generated
//! sphere declared honestly as a proxy. Run with:
//!
//! ```text
//! cargo run --release --locked --example meshview
//! ```

use saiakera::geometry::meshgen::generate;
use saiakera::geometry::{Budget, Mesh, MeshData, ShapeDescriptor};
use saiakera::modules::meshview::{
    MeshViewEvidence, MeshViewLimits, MeshViewSubject, render_mesh_view_sample,
    resolve_mesh_surfaces_sample,
};
use saiakera::modules::rehearsal::{PreparedRehearsal, Rehearsal};
use saiakera::modules::{LocalTransform, ResolvedCamera};
use saiakera::scene::{H, Meter, W};

/// The prebuilt asymmetric frame: outer 2.4 x 2.4 m, 0.12 m
/// thick, opening offset toward +x/+y (hole x in
/// [-0.25, 0.75], y in [-0.35, 0.45]); closed ring solid,
/// wound outward.
fn frame_mesh() -> Mesh {
    let outer = [(-1.2f32, -1.2f32), (1.2, -1.2), (1.2, 1.2), (-1.2, 1.2)];
    let hole = [
        (-0.25f32, -0.35f32),
        (0.75, -0.35),
        (0.75, 0.45),
        (-0.25, 0.45),
    ];
    let hz = 0.06f32;
    let mut vertices = Vec::with_capacity(16);
    for &(x, y) in &outer {
        vertices.push([Meter(x), Meter(y), Meter(hz)]);
    }
    for &(x, y) in &hole {
        vertices.push([Meter(x), Meter(y), Meter(hz)]);
    }
    for &(x, y) in &outer {
        vertices.push([Meter(x), Meter(y), Meter(-hz)]);
    }
    for &(x, y) in &hole {
        vertices.push([Meter(x), Meter(y), Meter(-hz)]);
    }
    let (of, oh, ob, hb) = (0u32, 4u32, 8u32, 12u32);
    let mut indices = Vec::with_capacity(96);
    let mut quad = |a: u32, b: u32, c: u32, d: u32| {
        indices.extend_from_slice(&[a, b, c, a, c, d]);
    };
    for i in 0..4u32 {
        let n = (i + 1) % 4;
        quad(of + n, oh + n, oh + i, of + i);
        quad(ob + i, hb + i, hb + n, ob + n);
        quad(of + i, ob + i, ob + n, of + n);
        quad(oh + i, oh + n, hb + n, hb + i);
    }
    generate(
        &ShapeDescriptor::IndexedMesh(MeshData { vertices, indices }),
        &Budget::default(),
    )
    .unwrap()
}

fn marker_mesh() -> Mesh {
    generate(
        &ShapeDescriptor::Sphere {
            radius: Meter(0.45),
            segments: 24,
            rings: 16,
        },
        &Budget::default(),
    )
    .unwrap()
}

/// Pixel containing a world point under the camera axes.
fn pixel_of(camera: &ResolvedCamera, point: glam::Vec3) -> (usize, usize) {
    let v = point - camera.eye;
    let z = v.dot(camera.forward);
    let sx = v.dot(camera.right) / (z * camera.k * W as f32 / H as f32);
    let sy = v.dot(camera.up) / (z * camera.k);
    (
        (((sx + 1.0) * 0.5 * W as f32).floor() as usize).min(W - 1),
        (((1.0 - sy) * 0.5 * H as f32).floor() as usize).min(H - 1),
    )
}

fn main() {
    let mut doc: Rehearsal = serde_json::from_str(include_str!("meshview-ensayo.json")).unwrap();
    // Rotate the parent rig by 25 degrees about Y.
    let rig = doc
        .scene
        .instances
        .iter_mut()
        .find(|i| i.id == "rig")
        .unwrap();
    let half = 25.0f32.to_radians() * 0.5;
    rig.transform = Some(LocalTransform {
        rotation: Some([0.0, half.sin(), 0.0, half.cos()]),
        ..LocalTransform::default()
    });
    doc.validate().unwrap();
    let sample = PreparedRehearsal::new(&doc).sample(0).unwrap();

    let frame = frame_mesh();
    let marker = marker_mesh();
    let subjects = [
        MeshViewSubject {
            instance_id: "frame",
            mesh: &frame,
            color_rgb: [200, 180, 160],
            evidence: MeshViewEvidence::Measured,
        },
        MeshViewSubject {
            instance_id: "marker",
            mesh: &marker,
            color_rgb: [230, 90, 40],
            evidence: MeshViewEvidence::Proxy,
        },
    ];
    let limits = MeshViewLimits::default();
    // The single sample-boundary resolution, exposed once.
    for surface in resolve_mesh_surfaces_sample(&sample, &subjects, &limits).unwrap() {
        println!(
            "surface {} evidence={} winding={} space={} triangles={}",
            surface.instance_id,
            surface.evidence.name(),
            surface.winding.name(),
            surface.coordinate_space.name(),
            surface.mesh.triangles()
        );
    }
    let drawn = render_mesh_view_sample(&sample, &subjects, &limits).unwrap();
    for entry in &drawn.report.subjects {
        println!(
            "subject {} render_id={} evidence={} pixels={} clipped={} behind={} degenerate={}",
            entry.instance_id,
            entry.render_id,
            entry.evidence.name(),
            entry.pixels,
            entry.near_clipped_triangles,
            entry.triangles_behind_near,
            entry.degenerate_triangles
        );
    }
    let frame_surface = resolve_mesh_surfaces_sample(&sample, &subjects, &limits).unwrap();
    let hole_center = frame_surface[0].apply_point(glam::Vec3::new(0.25, 0.05, 0.0));
    let (x, y) = pixel_of(&sample.resolved_camera, hole_center);
    let marker_id = drawn.report.subject("marker").unwrap().render_id;
    let seen = drawn.id_at(x, y);
    println!(
        "hole probe pixel=({x}, {y}) id={seen:?} depth={:?}",
        drawn.depth_at(x, y)
    );
    assert_eq!(
        seen,
        Some(marker_id),
        "the marker shows through the opening"
    );
    println!("meshview example: PASS");
}
