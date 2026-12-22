//! SAI-167: identifiable shared-prototype instances —
//! the native view of a gallery under a rotated parent
//! agrees with the expanded form in positions, markers
//! and picks.

use glam::{Mat3, Vec3};
use saiakera::geometry::meshgen::generate;
use saiakera::geometry::{Budget, ShapeDescriptor};
use saiakera::modules::meshview::{
    MeshViewEvidence, MeshViewLimits, MeshViewSubject, render_mesh_view,
};
use saiakera::modules::transforms::Affine3;
use saiakera::modules::{Assembly, Camera, CameraMode, Form, Instance, LocalTransform, Road};
use saiakera::modules::{Resolved, ResolvedCamera};
use saiakera::operation::OperationContext;
use saiakera::procedural::gallery::{Gallery, GalleryNaming, GallerySpec, MaterialBinding};
use saiakera::scene::{H, Meter, W};

fn m(value: f32) -> Meter {
    Meter(value)
}

/// Asymmetric in every axis (0.7 x 1.1 x 0.35 m) so a
/// parent rotation is observable in positions and picks.
fn tick_descriptor() -> ShapeDescriptor {
    ShapeDescriptor::Box {
        size: [m(0.7), m(1.1), m(0.35)],
    }
}

fn instance(
    id: &str,
    form: Form,
    size: Option<[f32; 3]>,
    radius: Option<f32>,
    position: [f32; 3],
    parent: Option<&str>,
    rotation_y_deg: Option<f32>,
) -> Instance {
    Instance {
        id: id.to_string(),
        form,
        size,
        radius,
        position,
        parent: parent.map(str::to_string),
        trajectory: None,
        transform: rotation_y_deg.map(|deg| {
            let half = deg.to_radians() * 0.5;
            LocalTransform {
                rotation: Some([0.0, half.sin(), 0.0, half.cos()]),
                ..LocalTransform::default()
            }
        }),
        actor: None,
        part: None,
        representation: None,
    }
}

/// Pixel containing a world point under the camera axes
/// (the inverse of `ResolvedCamera::ray` sampling).
fn pixel_of(camera: &ResolvedCamera, point: Vec3) -> (usize, usize) {
    let v = point - camera.eye;
    let z = v.dot(camera.forward);
    assert!(z > 0.0, "probe point must be in front of the eye");
    let sx = v.dot(camera.right) / (z * camera.k * W as f32 / H as f32);
    let sy = v.dot(camera.up) / (z * camera.k);
    let px = (sx + 1.0) * 0.5 * W as f32;
    let py = (1.0 - sy) * 0.5 * H as f32;
    (
        (px.floor() as usize).min(W - 1),
        (py.floor() as usize).min(H - 1),
    )
}

fn pick_key(
    frame: &saiakera::modules::meshview::MeshViewFrame,
    x: usize,
    y: usize,
) -> Option<String> {
    frame.id_at(x, y).and_then(|render_id| {
        usize::try_from(render_id)
            .ok()
            .and_then(|id| id.checked_sub(1))
            .and_then(|index| frame.report.subjects.get(index))
            .map(|subject| subject.instance_id.clone())
    })
}

/// SAI-167 AC2 (native): a 3-tick linear gallery under a
/// rig rotated 25 degrees about Y draws, in the native
/// mesh view, pixel-identically to its expanded form
/// (baked meshes under the rig placement); every tick
/// center and the marker behind/above the run pick the
/// same stable identity in both forms, and the gallery's
/// own native view agrees with the placed subjects.
#[test]
fn gallery_native_view_matches_expanded_under_rotated_parent() {
    let rotation_y_deg = 25.0f32;
    let theta = rotation_y_deg.to_radians();
    let rig_linear = Mat3::from_rotation_y(theta);
    let rig_affine = Affine3 {
        linear: rig_linear,
        translation: Vec3::ZERO,
    };
    let step_x = 1.2f32;

    // Marker center on the eye ray through the rig-space
    // point above tick-1, at world plane z = -0.8.
    let above = rig_linear * Vec3::new(step_x, 1.7, 0.0);
    let eye = Vec3::new(0.0, 0.0, 6.0);
    let t = (eye.z + 0.8) / (eye.z - above.z);
    let marker_pos = eye + (above - eye) * t;

    let mut instances = vec![instance(
        "rig",
        Form::Box,
        Some([0.1, 0.1, 0.1]),
        None,
        [0.0, 0.0, 0.0],
        None,
        Some(rotation_y_deg),
    )];
    for i in 0..3 {
        instances.push(instance(
            &format!("tick-{i}"),
            Form::Box,
            Some([0.7, 1.1, 0.35]),
            None,
            [step_x * i as f32, 0.0, 0.0],
            Some("rig"),
            None,
        ));
    }
    instances.push(instance(
        "marker",
        Form::Sphere,
        None,
        Some(0.45),
        marker_pos.to_array(),
        None,
        None,
    ));
    let assembly = Assembly {
        version: 1,
        name: "sai167-gallery-fixture".to_string(),
        road: Road {
            x_limits: [-9.0, 9.0],
            z_limits: [-1.5, 1.5],
        },
        camera: Camera {
            eye: [0.0, 0.0, 6.0],
            eye_end: None,
            target: [0.0, 0.0, 0.0],
            target_actor: None,
            fov_deg: 38.0,
            up: Some([0.0, 1.0, 0.0]),
            mode: CameraMode::Fixed,
        },
        subject: "marker".to_string(),
        instances,
        rig: None,
        clip: None,
        motion_track: None,
    };
    assembly.validate().unwrap();
    let resolved_all = saiakera::modules::resolve_at(&assembly, 0);
    let camera = ResolvedCamera::new(&assembly.camera).unwrap();
    let rig_entry = resolved_all.iter().find(|r| r.id == "rig").unwrap();
    assert_eq!(rig_entry.world_affine(), rig_affine, "resolved rig affine");

    let gallery = Gallery::from_descriptor(
        GallerySpec::linear(17, 3, [m(step_x), m(0.0), m(0.0)]),
        GalleryNaming::root("tick", "gallery-actor"),
        tick_descriptor(),
        MaterialBinding::new("steel", [180, 180, 185]),
        &Budget::default(),
        &OperationContext::unlimited(),
    )
    .unwrap();

    // The gallery's resolved form equals the canonical
    // resolver's per-tick poses under the same parent.
    let gallery_resolved = gallery.to_resolved(&rig_affine, Some("rig"));
    for entry in &gallery_resolved {
        let canonical = resolved_all.iter().find(|r| r.id == entry.id).unwrap();
        assert_eq!(entry.world_linear, canonical.world_linear, "{}", entry.id);
        assert!(
            (entry.world - canonical.world).length() < 1e-6,
            "{} world {} vs {}",
            entry.id,
            entry.world,
            canonical.world
        );
        assert_eq!(entry.local, canonical.local, "{}", entry.id);
    }

    let marker_mesh = generate(
        &ShapeDescriptor::Sphere {
            radius: m(0.45),
            segments: 24,
            rings: 16,
        },
        &Budget::default(),
    )
    .unwrap();
    let marker_entry = resolved_all.iter().find(|r| r.id == "marker").unwrap();
    let limits = MeshViewLimits::default();

    // Path A (placed): the one prototype under each
    // gallery instance affine, plus the marker.
    let mut resolved_a: Vec<Resolved> = gallery_resolved.clone();
    resolved_a.push(marker_entry.clone());
    let subjects_a: Vec<MeshViewSubject<'_>> = gallery
        .instances()
        .iter()
        .map(|inst| MeshViewSubject {
            instance_id: &inst.key,
            mesh: gallery.prototype(),
            color_rgb: inst.material.color_rgb,
            evidence: MeshViewEvidence::Proxy,
        })
        .chain(std::iter::once(MeshViewSubject {
            instance_id: "marker",
            mesh: &marker_mesh,
            color_rgb: [220, 120, 40],
            evidence: MeshViewEvidence::Proxy,
        }))
        .collect();
    let frame_a = render_mesh_view(&resolved_a, &camera, &subjects_a, &limits).unwrap();

    // Path B (expanded): baked per-copy meshes under the
    // rig placement only — each offset baked exactly once.
    let expanded = gallery.expand_parts(&Affine3::identity());
    let mut resolved_b: Vec<Resolved> = gallery
        .instances()
        .iter()
        .map(|inst| {
            let mut entry = rig_entry.clone();
            entry.id = inst.key.clone();
            entry.local = inst.transform.translation;
            entry
        })
        .collect();
    resolved_b.push(marker_entry.clone());
    let subjects_b: Vec<MeshViewSubject<'_>> = expanded
        .iter()
        .map(|part| MeshViewSubject {
            instance_id: &part.id,
            mesh: &part.mesh,
            color_rgb: [180, 180, 185],
            evidence: MeshViewEvidence::Proxy,
        })
        .chain(std::iter::once(MeshViewSubject {
            instance_id: "marker",
            mesh: &marker_mesh,
            color_rgb: [220, 120, 40],
            evidence: MeshViewEvidence::Proxy,
        }))
        .collect();
    let frame_b = render_mesh_view(&resolved_b, &camera, &subjects_b, &limits).unwrap();

    // Vertex-level: baked-under-rig equals placed-under-rig.
    for (part, inst) in expanded.iter().zip(gallery.instances()) {
        for (baked, proto) in part
            .mesh
            .vertices
            .iter()
            .zip(gallery.prototype().vertices.iter())
        {
            let via_baked = rig_affine.apply_point(Vec3::from_array(baked.position));
            let via_placed = inst.world_point(&rig_affine, Vec3::from_array(proto.position));
            assert!(
                (via_baked - via_placed).length() < 1e-5,
                "{} vertex {} vs {}",
                inst.key,
                via_baked,
                via_placed
            );
        }
    }

    // Pixel-level: identical ID and RGB buffers, depths
    // agree where finite (fp association may differ by ulps).
    assert_eq!(frame_a.ids, frame_b.ids, "subject IDs per pixel identical");
    assert_eq!(frame_a.rgb, frame_b.rgb, "RGB per pixel identical");
    for (depth_a, depth_b) in frame_a.depth_m.iter().zip(&frame_b.depth_m) {
        if depth_a.is_finite() && depth_b.is_finite() {
            assert!(
                (depth_a - depth_b).abs() < 1e-4,
                "depth {depth_a} vs {depth_b}"
            );
        } else {
            assert_eq!(depth_a.is_finite(), depth_b.is_finite());
        }
    }
    for subject in &frame_a.report.subjects {
        assert!(subject.pixels > 0, "{} pixels", subject.instance_id);
    }

    // Picks: tick centers and the marker name the same
    // stable identity in both forms.
    for i in 0..3 {
        let center = rig_affine.apply_point(Vec3::new(step_x * i as f32, 0.0, 0.0));
        let (x, y) = pixel_of(&camera, center);
        let key = format!("tick-{i}");
        assert_eq!(pick_key(&frame_a, x, y).as_deref(), Some(key.as_str()));
        assert_eq!(pick_key(&frame_b, x, y).as_deref(), Some(key.as_str()));
    }
    let (mx, my) = pixel_of(&camera, above);
    assert_eq!(pick_key(&frame_a, mx, my).as_deref(), Some("marker"));
    assert_eq!(pick_key(&frame_b, mx, my).as_deref(), Some("marker"));

    // The gallery native view (render_native) agrees with
    // the manually placed subjects on tick picks.
    let native = gallery
        .render_native(&gallery_resolved, &camera, &limits)
        .unwrap();
    assert_eq!(native.report.backend, "native_cpu_meshview");
    assert_eq!(native.report.subjects, 3);
    assert_eq!(
        native.report.logical_triangles_offered,
        gallery.report().logical_triangles
    );
    assert!(native.report.pixels_drawn > 0);
    for i in 0..3 {
        let center = rig_affine.apply_point(Vec3::new(step_x * i as f32, 0.0, 0.0));
        let (x, y) = pixel_of(&camera, center);
        assert_eq!(
            native.pick(x, y).as_deref(),
            Some(format!("tick-{i}").as_str())
        );
    }
}
