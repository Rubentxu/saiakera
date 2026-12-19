//! Known-answer, determinism and budget tests (SAI-087), one
//! group per acceptance clause: touching / penetrating /
//! separated pairs per shape class, rotated and scaled
//! placements through SAI-070 affines, rejection codes,
//! pair ordering, self-contact filtering, ground contact,
//! SAI-048 budget/cancel, and (behind the feature) the
//! Parry cross-check against the analytic oracle.

use super::*;
use crate::geometry::ShapeDescriptor;
use crate::modules::transforms::{Affine3, LocalTransform};
use crate::operation::{OPERATION_BUDGET_EXCEEDED, OPERATION_CANCELLED, OperationContext};
use glam::{Mat3, Quat, Vec3};

fn m(v: f32) -> Meter {
    Meter(v)
}

fn close(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() <= tol, "{a} vs {b} (tol {tol})");
}

fn sphere(id: &str, actor: &str, center: Vec3, radius: f32) -> Collider {
    Collider::sphere(id, actor, None, center, m(radius)).unwrap()
}

fn capsule(id: &str, actor: &str, a: Vec3, b: Vec3, radius: f32) -> Collider {
    Collider::capsule(id, actor, None, a, b, m(radius)).unwrap()
}

fn cuboid(id: &str, actor: &str, center: Vec3, half: Vec3) -> Collider {
    Collider::cuboid(id, actor, None, center, Mat3::IDENTITY, half).unwrap()
}

fn vec3_of(a: [f32; 3]) -> Vec3 {
    Vec3::from_array(a)
}

/// AC2: sphere–sphere separated, touching and penetrating
/// with exact depth and normal.
#[test]
fn sphere_sphere_regimes_are_exact() {
    let a = sphere("a", "A", Vec3::ZERO, 1.0);
    let sep = pair_query(&a, &sphere("b", "B", Vec3::new(3.0, 0.0, 0.0), 1.0));
    assert_eq!(sep.state, PairState::Separated);
    close(sep.distance.0, 1.0, 1e-6);
    close(vec3_of(sep.normal).x, 1.0, 1e-6);
    close(sep.separation().0, 1.0, 1e-6);
    assert_eq!(sep.penetration_depth(), m(0.0));

    let touch = pair_query(&a, &sphere("b", "B", Vec3::new(2.0, 0.0, 0.0), 1.0));
    assert_eq!(touch.state, PairState::Touching);
    close(touch.distance.0, 0.0, 1e-6);

    let pen = pair_query(&a, &sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0));
    assert_eq!(pen.state, PairState::Penetrating);
    close(pen.distance.0, -0.5, 1e-6);
    close(pen.penetration_depth().0, 0.5, 1e-6);
    close(vec3_of(pen.normal).x, 1.0, 1e-6);
    close(pen.point_a[0], 1.0, 1e-6);
    close(pen.point_b[0], 0.5, 1e-6);
}

/// AC2: sphere–capsule through the core segment, both
/// regimes and both argument orders (mirror contract).
#[test]
fn sphere_capsule_regimes_and_mirror() {
    let cap = capsule(
        "cap",
        "A",
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        0.5,
    );
    let far = sphere("s", "B", Vec3::new(2.0, 0.0, 0.0), 1.0);
    let rep = pair_query(&cap, &far);
    assert_eq!(rep.state, PairState::Separated);
    close(rep.distance.0, 0.5, 1e-6);
    close(vec3_of(rep.normal).x, 1.0, 1e-6);

    let near = sphere("s", "B", Vec3::new(1.2, 0.0, 0.0), 1.0);
    let rep = pair_query(&cap, &near);
    assert_eq!(rep.state, PairState::Penetrating);
    close(rep.penetration_depth().0, 0.3, 1e-6);

    let mirrored = pair_query(&near, &cap);
    assert_eq!(mirrored.a, rep.b);
    assert_eq!(mirrored.b, rep.a);
    close(mirrored.distance.0, rep.distance.0, 1e-6);
    close(vec3_of(mirrored.normal).x, -1.0, 1e-6);
    for i in 0..3 {
        close(mirrored.point_a[i], rep.point_b[i], 1e-6);
        close(mirrored.point_b[i], rep.point_a[i], 1e-6);
    }
}

/// AC2: capsule–capsule skew segments, and the coincident-
/// segment degenerate whose fallback normal is documented
/// (+X: least aligned with the Y segment, fixed order).
#[test]
fn capsule_capsule_skew_and_coincident() {
    let a = capsule(
        "a",
        "A",
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        0.5,
    );
    let b = capsule(
        "b",
        "B",
        Vec3::new(2.0, -1.0, 0.5),
        Vec3::new(2.0, 1.0, 0.5),
        0.5,
    );
    let rep = pair_query(&a, &b);
    assert_eq!(rep.state, PairState::Separated);
    close(rep.distance.0, 4.25f32.sqrt() - 1.0, 1e-5);

    let twin = capsule(
        "t",
        "B",
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        0.5,
    );
    let rep = pair_query(&a, &twin);
    assert_eq!(rep.state, PairState::Penetrating);
    close(rep.penetration_depth().0, 1.0, 1e-6);
    assert_eq!(rep.normal, [1.0, 0.0, 0.0]);
    assert_eq!(pair_query(&a, &twin), rep, "repeat must be identical");
}

/// AC2: box–sphere in all regimes, including a center inside
/// the box exiting through the nearest face.
#[test]
fn box_sphere_regimes_are_exact() {
    let bx = cuboid("box", "A", Vec3::ZERO, Vec3::ONE);
    let sep = pair_query(&bx, &sphere("s", "B", Vec3::new(3.0, 0.0, 0.0), 1.0));
    assert_eq!(sep.state, PairState::Separated);
    close(sep.distance.0, 1.0, 1e-6);
    close(sep.point_a[0], 1.0, 1e-6);

    let touch = pair_query(&bx, &sphere("s", "B", Vec3::new(2.0, 0.0, 0.0), 1.0));
    assert_eq!(touch.state, PairState::Touching);

    let pen = pair_query(&bx, &sphere("s", "B", Vec3::new(1.5, 0.0, 0.0), 1.0));
    assert_eq!(pen.state, PairState::Penetrating);
    close(pen.penetration_depth().0, 0.5, 1e-6);
    close(vec3_of(pen.normal).x, 1.0, 1e-6);

    let inside = pair_query(&bx, &sphere("s", "B", Vec3::new(0.5, 0.0, 0.0), 1.0));
    assert_eq!(inside.state, PairState::Penetrating);
    close(inside.penetration_depth().0, 1.5, 1e-6);
    close(vec3_of(inside.normal).x, 1.0, 1e-6);
    close(inside.point_a[0], 1.0, 1e-6);
}

/// AC2: box–box face regimes plus a 45°-rotated placement
/// (extent sqrt(2) along X) separated and penetrating.
#[test]
fn box_box_regimes_axis_and_rotated() {
    let a = cuboid("a", "A", Vec3::ZERO, Vec3::ONE);
    let sep = pair_query(&a, &cuboid("b", "B", Vec3::new(3.0, 0.0, 0.0), Vec3::ONE));
    assert_eq!(sep.state, PairState::Separated);
    close(sep.distance.0, 1.0, 1e-6);

    let touch = pair_query(&a, &cuboid("b", "B", Vec3::new(2.0, 0.0, 0.0), Vec3::ONE));
    assert_eq!(touch.state, PairState::Touching);

    let pen = pair_query(&a, &cuboid("b", "B", Vec3::new(1.5, 0.0, 0.0), Vec3::ONE));
    assert_eq!(pen.state, PairState::Penetrating);
    close(pen.penetration_depth().0, 0.5, 1e-6);
    close(vec3_of(pen.normal).x, 1.0, 1e-6);

    let rot45 = Mat3::from_rotation_y(45f32.to_radians());
    let reach = Vec3::ONE.x + std::f32::consts::SQRT_2;
    let b_sep = Collider::cuboid(
        "b",
        "B",
        None,
        Vec3::new(reach + 0.5, 0.0, 0.0),
        rot45,
        Vec3::ONE,
    )
    .unwrap();
    let rep = pair_query(&a, &b_sep);
    assert_eq!(rep.state, PairState::Separated);
    close(rep.distance.0, 0.5, 1e-4);

    let b_pen = Collider::cuboid(
        "b",
        "B",
        None,
        Vec3::new(reach - 0.3, 0.0, 0.0),
        rot45,
        Vec3::ONE,
    )
    .unwrap();
    let rep = pair_query(&a, &b_pen);
    assert_eq!(rep.state, PairState::Penetrating);
    close(rep.penetration_depth().0, 0.3, 1e-4);
    close(vec3_of(rep.normal).x, 1.0, 1e-4);
}

/// AC2: box–capsule separated, touching and face-penetrating
/// (depth is the documented X-axis overlap, 0.3).
#[test]
fn box_capsule_regimes_are_exact() {
    let bx = cuboid("box", "A", Vec3::ZERO, Vec3::ONE);
    let mk = |x: f32| {
        capsule(
            "cap",
            "B",
            Vec3::new(x, -1.0, 0.0),
            Vec3::new(x, 1.0, 0.0),
            0.5,
        )
    };
    let sep = pair_query(&bx, &mk(2.0));
    assert_eq!(sep.state, PairState::Separated);
    close(sep.distance.0, 0.5, 1e-6);
    close(vec3_of(sep.normal).x, 1.0, 1e-6);

    let touch = pair_query(&bx, &mk(1.5));
    assert_eq!(touch.state, PairState::Touching);
    close(touch.distance.0, 0.0, 1e-6);

    let pen = pair_query(&bx, &mk(1.2));
    assert_eq!(pen.state, PairState::Penetrating);
    close(pen.penetration_depth().0, 0.3, 1e-6);
    close(vec3_of(pen.normal).x, 1.0, 1e-6);
}

fn scaled_affine(scale: [f32; 3]) -> Affine3 {
    LocalTransform {
        scale: Some(scale),
        ..LocalTransform::identity()
    }
    .affine(Vec3::ZERO)
}

/// AC1/AC2 (derivation): descriptors placed by SAI-070
/// affines — box scale baked into extents, sphere uniform
/// scale only, capsule Y-scale into the segment and X/Z
/// equality enforced, rotation carried through; unsupported
/// kinds and defective affines rejected with stable codes.
#[test]
fn derivation_from_descriptors_and_affines() {
    let bx = ShapeDescriptor::Box {
        size: [m(2.0), m(2.0), m(2.0)],
    };
    let c =
        Collider::from_descriptor("b", "A", None, &bx, &scaled_affine([2.0, 1.0, 1.0])).unwrap();
    match c.kind {
        ColliderKind::Box { half_extents, .. } => {
            close(half_extents.x, 2.0, 1e-6);
            close(half_extents.y, 1.0, 1e-6);
        }
        other => panic!("expected box, got {other:?}"),
    }

    let sp = ShapeDescriptor::Sphere {
        radius: m(0.5),
        segments: 16,
        rings: 12,
    };
    let c =
        Collider::from_descriptor("s", "A", None, &sp, &scaled_affine([2.0, 2.0, 2.0])).unwrap();
    match c.kind {
        ColliderKind::Sphere { radius, .. } => close(radius.0, 1.0, 1e-6),
        other => panic!("expected sphere, got {other:?}"),
    }
    let err = Collider::from_descriptor("s", "A", None, &sp, &scaled_affine([2.0, 1.0, 1.0]))
        .unwrap_err();
    assert_eq!(err.code, NON_UNIFORM_SCALE);

    let cap = ShapeDescriptor::Capsule {
        radius: m(0.5),
        length: m(2.0),
        segments: 16,
        hemisphere_rings: 8,
    };
    let c =
        Collider::from_descriptor("c", "A", None, &cap, &scaled_affine([1.0, 3.0, 1.0])).unwrap();
    match c.kind {
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
            ..
        } => {
            close(seg_a.y, -3.0, 1e-6);
            close(seg_b.y, 3.0, 1e-6);
            close(radius.0, 0.5, 1e-6);
        }
        other => panic!("expected capsule, got {other:?}"),
    }
    let err = Collider::from_descriptor("c", "A", None, &cap, &scaled_affine([2.0, 1.0, 1.0]))
        .unwrap_err();
    assert_eq!(err.code, NON_UNIFORM_SCALE);

    // +90° about Y maps local +X to −Z (SAI-070 convention).
    let rot = LocalTransform {
        rotation: Some([
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ]),
        ..LocalTransform::identity()
    }
    .affine(Vec3::new(1.0, 0.0, 0.0));
    let slender = ShapeDescriptor::Box {
        size: [m(2.0), m(1.0), m(1.0)],
    };
    let c = Collider::from_descriptor("r", "A", Some("proxy".into()), &slender, &rot).unwrap();
    assert_eq!(c.part.as_deref(), Some("proxy"));
    match c.kind {
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            close(center.x, 1.0, 1e-6);
            close(half_extents.x, 1.0, 1e-6);
            let x_axis = rotation * Vec3::X;
            close(x_axis.z, -1.0, 1e-5);
            close(x_axis.x, 0.0, 1e-5);
        }
        other => panic!("expected box, got {other:?}"),
    }

    for (descriptor, kind) in [
        (
            ShapeDescriptor::Cylinder {
                radius: m(1.0),
                height: m(1.0),
                segments: 16,
            },
            "cylinder",
        ),
        (
            ShapeDescriptor::Cone {
                radius: m(1.0),
                height: m(1.0),
                segments: 16,
            },
            "cone",
        ),
        (
            ShapeDescriptor::Frustum {
                radius_bottom: m(1.0),
                radius_top: m(0.5),
                height: m(1.0),
                segments: 16,
            },
            "frustum",
        ),
        (
            ShapeDescriptor::Ellipsoid {
                radii: [m(1.0), m(1.0), m(1.0)],
                segments: 16,
                rings: 12,
            },
            "ellipsoid",
        ),
        (
            ShapeDescriptor::IndexedMesh(crate::geometry::MeshData {
                vertices: vec![
                    [m(0.0), m(0.0), m(0.0)],
                    [m(1.0), m(0.0), m(0.0)],
                    [m(0.0), m(1.0), m(0.0)],
                ],
                indices: vec![0, 1, 2],
            }),
            "indexed_mesh",
        ),
    ] {
        let err = Collider::from_descriptor("u", "A", None, &descriptor, &Affine3::identity())
            .unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_COLLIDER, "{kind}");
        assert!(err.message.contains(kind), "{err}");
    }

    // Descriptor defects keep their SAI-069 code.
    let bad = ShapeDescriptor::Box {
        size: [m(0.0), m(1.0), m(1.0)],
    };
    let err = Collider::from_descriptor("b", "A", None, &bad, &Affine3::identity()).unwrap_err();
    assert_eq!(err.code, crate::geometry::INVALID_DIMENSION);

    // Shear, mirror and a zero column are invalid affines.
    let sheared = Affine3 {
        linear: Mat3::from_cols(Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Z),
        translation: Vec3::ZERO,
    };
    let err = Collider::from_descriptor("b", "A", None, &bx, &sheared).unwrap_err();
    assert_eq!(err.code, INVALID_COLLIDER);
    // Hand-built mirror (LocalTransform would sanitize a
    // negative declared scale back to 1, by SAI-070 design).
    let mirrored = Affine3 {
        linear: Mat3::from_cols(Vec3::new(-1.0, 0.0, 0.0), Vec3::Y, Vec3::Z),
        translation: Vec3::ZERO,
    };
    let err = Collider::from_descriptor("b", "A", None, &bx, &mirrored).unwrap_err();
    assert_eq!(err.code, INVALID_COLLIDER);
    let flat = Affine3 {
        linear: Mat3::from_cols(Vec3::X, Vec3::ZERO, Vec3::Z),
        translation: Vec3::ZERO,
    };
    let err = Collider::from_descriptor("b", "A", None, &bx, &flat).unwrap_err();
    assert_eq!(err.code, INVALID_COLLIDER);
}

/// AC2 (constructors): hand-built colliders validate their
/// dimensions, finiteness and rotation orthonormality.
#[test]
fn direct_constructors_validate() {
    assert_eq!(
        Collider::sphere("s", "A", None, Vec3::ZERO, m(0.0))
            .unwrap_err()
            .code,
        INVALID_COLLIDER
    );
    assert_eq!(
        Collider::sphere("s", "A", None, Vec3::new(f32::NAN, 0.0, 0.0), m(1.0))
            .unwrap_err()
            .code,
        INVALID_COLLIDER
    );
    assert_eq!(
        Collider::capsule("c", "A", None, Vec3::ZERO, Vec3::Y, m(-1.0))
            .unwrap_err()
            .code,
        INVALID_COLLIDER
    );
    assert_eq!(
        Collider::cuboid(
            "b",
            "A",
            None,
            Vec3::ZERO,
            Mat3::from_cols(Vec3::X * 2.0, Vec3::Y, Vec3::Z),
            Vec3::ONE
        )
        .unwrap_err()
        .code,
        INVALID_COLLIDER
    );
    assert_eq!(
        Collider::cuboid(
            "b",
            "A",
            None,
            Vec3::ZERO,
            Mat3::IDENTITY,
            Vec3::new(1.0, 0.0, 1.0)
        )
        .unwrap_err()
        .code,
        INVALID_COLLIDER
    );
    // A zero-length capsule is a sphere and stays legal.
    assert!(Collider::capsule("c", "A", None, Vec3::ZERO, Vec3::ZERO, m(1.0)).is_ok());
}

/// AC2 (bridge): a resolved SAI-070 instance becomes its
/// proxy with actor/part identity carried over.
#[test]
fn from_resolved_carries_identity() {
    let resolved = crate::modules::Resolved {
        id: "inst".into(),
        form: crate::modules::Form::Box,
        size: Some([2.0, 2.0, 2.0]),
        radius: None,
        local: Vec3::ZERO,
        world: Vec3::new(3.0, 0.0, 0.0),
        parent: None,
        world_linear: Mat3::IDENTITY,
        actor: "hero".into(),
        part: Some("torso".into()),
        representation: None,
    };
    let c = Collider::from_resolved(&resolved, "hero/torso").unwrap();
    assert_eq!(c.actor, "hero");
    assert_eq!(c.part.as_deref(), Some("torso"));
    match c.kind {
        ColliderKind::Box { center, .. } => close(center.x, 3.0, 1e-6),
        other => panic!("expected box, got {other:?}"),
    }
}

/// Determinism: shuffled input order and repeats give the
/// identical, id-sorted report list (bit-equal reports).
#[test]
fn batch_order_is_input_independent_and_repeatable() {
    let all = vec![
        sphere("a-sphere", "A", Vec3::ZERO, 1.0),
        sphere("b-sphere", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        cuboid("c-box", "C", Vec3::new(1.2, 0.0, 0.0), Vec3::ONE),
    ];
    let opts = ContactOptions::default();
    let forward = find_contacts(&all, &opts).unwrap();
    let mut reversed = all.clone();
    reversed.reverse();
    let shuffled = find_contacts(&reversed, &opts).unwrap();
    assert_eq!(forward, shuffled);
    assert_eq!(find_contacts(&all, &opts).unwrap(), forward);
    assert!(forward.len() >= 2);
    for w in forward.windows(2) {
        assert!(
            (w[0].a.as_str(), w[0].b.as_str()) < (w[1].a.as_str(), w[1].b.as_str()),
            "pairs must be lexicographic"
        );
    }
}

/// AC3: same-actor (self-contact) pairs are filtered by
/// default and kept on request; two overlapping actors are
/// reported; the margin gates separated pairs.
#[test]
fn self_contact_filtering_and_margin() {
    let torso = sphere("torso", "hero", Vec3::ZERO, 1.0);
    let hand = sphere("hand", "hero", Vec3::new(1.0, 0.0, 0.0), 1.0);
    let foot = sphere("foot", "villain", Vec3::new(1.0, 0.0, 0.0), 1.0);
    let far = sphere("prop", "prop", Vec3::new(10.0, 0.0, 0.0), 1.0);
    let all = vec![torso, hand, foot, far];
    let opts = ContactOptions::default();
    let found = find_contacts(&all, &opts).unwrap();
    let pair_ids: Vec<(&str, &str)> = found.iter().map(|r| (r.a.as_str(), r.b.as_str())).collect();
    assert!(found.iter().all(|r| r.state == PairState::Penetrating));
    assert!(
        !pair_ids.contains(&("hand", "torso")),
        "same-actor pair must be filtered: {pair_ids:?}"
    );
    assert!(
        pair_ids.contains(&("foot", "hand")) && pair_ids.contains(&("foot", "torso")),
        "two overlapping actors must be reported: {pair_ids:?}"
    );

    let incl = ContactOptions {
        include_same_actor: true,
        ..ContactOptions::default()
    };
    let found = find_contacts(&all, &incl).unwrap();
    assert!(
        found
            .iter()
            .any(|r| r.a.as_str() == "hand" && r.b.as_str() == "torso")
    );

    let wide = ContactOptions {
        contact_margin: m(9.0),
        ..ContactOptions::default()
    };
    let found = find_contacts(&all, &wide).unwrap();
    assert!(
        found
            .iter()
            .any(|r| r.a.as_str() == "prop" || r.b.as_str() == "prop"),
        "margin must admit the separated prop pairs"
    );
}

/// Budgets: pair cap, duplicate ids, SAI-048 charge counting
/// and cancellation (no charge consumed) with stable codes.
#[test]
fn batch_caps_and_context_budgets() {
    let all = vec![
        sphere("a", "A", Vec3::ZERO, 1.0),
        sphere("b", "B", Vec3::new(1.0, 0.0, 0.0), 1.0),
        sphere("c", "C", Vec3::new(2.0, 0.0, 0.0), 1.0),
    ];
    let capped = ContactOptions {
        max_pairs: 1,
        ..ContactOptions::default()
    };
    let err = find_contacts(&all, &capped).unwrap_err();
    assert_eq!(err.code, PAIR_BUDGET_EXCEEDED);

    let dup = vec![all[0].clone(), all[0].clone()];
    let err = find_contacts(&dup, &ContactOptions::default()).unwrap_err();
    assert_eq!(err.code, INVALID_COLLIDER);
    assert!(err.message.contains("duplicate"));

    let ctx = OperationContext::new(2);
    let err = find_contacts_with_context(&ctx, &all, &ContactOptions::default()).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    assert_eq!(ctx.used(), 2, "the two charged pairs stay charged");

    let single = OperationContext::new(0);
    let err = pair_query_with_context(&single, &all[0], &all[1]).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    assert_eq!(single.used(), 0);

    let token = crate::operation::CancellationToken::new();
    let cancellable = OperationContext::with_token(token.clone(), 10);
    token.cancel();
    let err = pair_query_with_context(&cancellable, &all[0], &all[1]).unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);
    assert_eq!(cancellable.used(), 0, "cancellation charges nothing");
}

/// AC3 (ground): resting sphere, penetrating sphere/box/
/// capsule with exact clearances, sorted batch with margin.
#[test]
fn ground_contact_per_kind() {
    let resting = sphere("b-rest", "A", Vec3::new(0.0, 1.0, 0.0), 1.0);
    let rep = ground_query(&resting, m(0.0)).unwrap();
    close(rep.clearance.0, 0.0, 1e-6);
    assert!(!rep.penetrating);

    let sunk = sphere("a-sunk", "A", Vec3::new(0.0, 0.5, 0.0), 1.0);
    let rep = ground_query(&sunk, m(0.0)).unwrap();
    close(rep.clearance.0, -0.5, 1e-6);
    assert!(rep.penetrating);
    close(rep.point[1], -0.5, 1e-6);

    // Box rotated 45° about Z: lowest extent sqrt(2).
    let rot = Mat3::from_quat(Quat::from_axis_angle(Vec3::Z, 45f32.to_radians()));
    let tilted = Collider::cuboid(
        "b",
        "A",
        None,
        Vec3::new(0.0, std::f32::consts::SQRT_2, 0.0),
        rot,
        Vec3::ONE,
    )
    .unwrap();
    let rep = ground_query(&tilted, m(0.0)).unwrap();
    close(rep.clearance.0, 0.0, 1e-5);
    assert!(!rep.penetrating);

    let cap = capsule(
        "c",
        "A",
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        0.5,
    );
    let rep = ground_query(&cap, m(-1.5)).unwrap();
    close(rep.clearance.0, 0.0, 1e-6);

    let all = vec![sunk.clone(), resting.clone(), cap.clone()];
    let found = check_ground(&all, m(0.0), m(0.0)).unwrap();
    assert_eq!(found.len(), 3, "sunk, resting and below-ground capsule");
    assert_eq!(found[0].collider.as_str(), "a-sunk");
    assert_eq!(found[1].collider.as_str(), "b-rest");
    assert_eq!(found[2].collider.as_str(), "c");
    assert!(found[2].penetrating, "capsule bottom at -1.5 is below 0");
    let cleared = check_ground(&all, m(0.0), m(10.0)).unwrap();
    assert_eq!(cleared.len(), 3);
    for w in cleared.windows(2) {
        assert!(w[0].collider < w[1].collider);
    }
    let dup = vec![resting.clone(), resting];
    assert_eq!(
        check_ground(&dup, m(0.0), m(0.0)).unwrap_err().code,
        INVALID_COLLIDER
    );
}

/// AC1 (Parry cross-check): behind the feature, Parry's
/// signed distance agrees with the analytic oracle on
/// representative pairs of every shape class, within the
/// documented 1e-3 m cross-backend tolerance (Parry's
/// iterative GJK/EPA vs the exact kernels).
#[cfg(feature = "parry-backend")]
#[test]
fn parry_backend_agrees_with_analytic() {
    use crate::motion::contact::parry_backend::parry_pair_query;
    let pairs: Vec<(Collider, Collider)> = vec![
        (
            sphere("a", "A", Vec3::ZERO, 1.0),
            sphere("b", "B", Vec3::new(3.0, 0.0, 0.0), 1.0),
        ),
        (
            sphere("a", "A", Vec3::ZERO, 1.0),
            sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        ),
        (
            cuboid("a", "A", Vec3::ZERO, Vec3::ONE),
            cuboid("b", "B", Vec3::new(1.5, 0.0, 0.0), Vec3::ONE),
        ),
        (
            cuboid("a", "A", Vec3::ZERO, Vec3::ONE),
            sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        ),
        (
            capsule(
                "a",
                "A",
                Vec3::new(0.0, -1.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                0.5,
            ),
            capsule(
                "b",
                "B",
                Vec3::new(2.0, -1.0, 0.5),
                Vec3::new(2.0, 1.0, 0.5),
                0.5,
            ),
        ),
        (
            cuboid("a", "A", Vec3::ZERO, Vec3::ONE),
            capsule(
                "b",
                "B",
                Vec3::new(1.2, -1.0, 0.0),
                Vec3::new(1.2, 1.0, 0.0),
                0.5,
            ),
        ),
    ];
    for (a, b) in &pairs {
        let analytic = pair_query(a, b);
        let parry = parry_pair_query(a, b).unwrap();
        close(parry.distance.0, analytic.distance.0, 1e-3);
        assert_eq!(parry.state, analytic.state, "{analytic:?} vs {parry:?}");
    }
}

/// SAI-098 helper: `n` far-apart spheres sharing one actor
/// (lexicographic ids, so pair order is deterministic).
fn same_actor_batch(n: usize, actor: &str) -> Vec<Collider> {
    (0..n)
        .map(|i| {
            sphere(
                &format!("c{i:03}"),
                actor,
                Vec3::new(10.0 * i as f32, 0.0, 0.0),
                1.0,
            )
        })
        .collect()
}

/// SAI-098 repro: filtered same-actor pairs count against
/// `max_pairs` — 60 colliders are 1770 pairs, so a cap of
/// 100 must fail explicitly instead of returning empty.
#[test]
fn same_actor_pairs_charge_pair_cap() {
    let all = same_actor_batch(60, "hero");
    let capped = ContactOptions {
        max_pairs: 100,
        ..ContactOptions::default()
    };
    let err = find_contacts(&all, &capped).unwrap_err();
    assert_eq!(err.code, PAIR_BUDGET_EXCEEDED);
}

/// SAI-098 repro: filtered same-actor pairs charge the
/// shared operation budget — a limit of 100 over 1770
/// filtered pairs must fail with the operation code and
/// leave exactly the limit charged (no partial result).
#[test]
fn same_actor_pairs_charge_operation_budget() {
    let all = same_actor_batch(60, "hero");
    let ctx = OperationContext::new(100);
    let err = find_contacts_with_context(&ctx, &all, &ContactOptions::default()).unwrap_err();
    assert_eq!(err.code, OPERATION_BUDGET_EXCEEDED);
    assert_eq!(ctx.used(), 100);
}

/// SAI-098 repro: cancellation is observed on a scan of
/// only filtered pairs — a pre-cancelled token over 1770
/// same-actor pairs must abort with the cancelled code
/// having charged nothing.
#[test]
fn same_actor_only_batch_observes_cancellation() {
    let all = same_actor_batch(60, "hero");
    let token = crate::operation::CancellationToken::new();
    let ctx = OperationContext::with_token(token.clone(), 1_000_000);
    token.cancel();
    let err = find_contacts_with_context(&ctx, &all, &ContactOptions::default()).unwrap_err();
    assert_eq!(err.code, OPERATION_CANCELLED);
    assert_eq!(ctx.used(), 0);
}

/// SAI-098 counters: examined (every pair), tested
/// (geometry run) and reported (within margin) stay
/// distinct and reconcile on a mixed-actor scene, in both
/// same-actor modes; detailed reports equal the plain
/// `find_contacts` list (results unchanged).
#[test]
fn batch_counters_distinguish_examined_tested_reported() {
    let all = vec![
        sphere("h1", "hero", Vec3::new(0.0, 0.0, 0.0), 1.0),
        sphere("h2", "hero", Vec3::new(10.0, 0.0, 0.0), 1.0),
        sphere("v1", "villain", Vec3::new(20.0, 0.0, 0.0), 1.0),
        sphere("v2", "villain", Vec3::new(30.0, 0.0, 0.0), 1.0),
    ];
    // 6 pairs total; 2 same-actor (h1-h2, v1-v2) filtered.
    let detailed = find_contacts_detailed(&all, &ContactOptions::default()).unwrap();
    assert_eq!(detailed.examined_pairs, 6);
    assert_eq!(detailed.filtered_pairs, 2);
    assert_eq!(detailed.tested_pairs, 4);
    assert!(detailed.reports.is_empty(), "far apart, margin zero");
    assert_eq!(
        detailed.reports,
        find_contacts(&all, &ContactOptions::default()).unwrap()
    );

    let incl = ContactOptions {
        include_same_actor: true,
        ..ContactOptions::default()
    };
    let detailed = find_contacts_detailed(&all, &incl).unwrap();
    assert_eq!(detailed.examined_pairs, 6);
    assert_eq!(detailed.filtered_pairs, 0);
    assert_eq!(detailed.tested_pairs, 6);
    assert_eq!(detailed.reports, find_contacts(&all, &incl).unwrap());

    let wide = ContactOptions {
        contact_margin: m(100.0),
        ..ContactOptions::default()
    };
    let detailed = find_contacts_detailed(&all, &wide).unwrap();
    assert_eq!(detailed.reports.len() as u64, detailed.tested_pairs);
    assert_eq!(
        detailed.examined_pairs,
        detailed.tested_pairs + detailed.filtered_pairs
    );
}

/// SAI-098 accounting at scale: a 300-collider same-actor
/// scan examines and charges all 44 850 pairs, tests none
/// and reports none. The pair cap is raised explicitly
/// because it now bounds total examined pairs.
#[test]
fn same_actor_scan_is_fully_accounted() {
    let all = same_actor_batch(300, "hero");
    let opts = ContactOptions {
        max_pairs: u32::MAX,
        ..ContactOptions::default()
    };
    let ctx = OperationContext::new(u64::MAX);
    let detailed = find_contacts_with_context_detailed(&ctx, &all, &opts).unwrap();
    assert_eq!(detailed.examined_pairs, 44_850);
    assert_eq!(detailed.filtered_pairs, 44_850);
    assert_eq!(detailed.tested_pairs, 0);
    assert!(detailed.reports.is_empty());
    assert_eq!(ctx.used(), 44_850);
}
