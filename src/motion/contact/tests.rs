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

/// SAI-134 fixture builder: the meter-scale 45-degree crossing
/// capsules scaled uniformly by `k` (segment half-lengths
/// 0.4 m and 0.3*sqrt(2) m, radius 0.1 m, core offset 0.1 m
/// along Z, so the signed distance is exactly -0.1*k).
fn crossing_capsules(k: f32) -> (Collider, Collider) {
    (
        capsule(
            "a",
            "A",
            Vec3::new(-0.4 * k, 0.0, 0.0),
            Vec3::new(0.4 * k, 0.0, 0.0),
            0.1 * k,
        ),
        capsule(
            "b",
            "B",
            Vec3::new(-0.3 * k, -0.3 * k, 0.1 * k),
            Vec3::new(0.3 * k, 0.3 * k, 0.1 * k),
            0.1 * k,
        ),
    )
}

/// Scale-aware tolerance for SAI-134 assertions: 1e-4 of the
/// fixture scale `k` (the f32-relative accuracy of the exact
/// kernels), never an absolute meter cutoff.
fn scale_tol(k: f32) -> f32 {
    k * 1.0e-4
}

/// SAI-134 AC1: the small 45-degree crossing fixture (radius
/// 0.1 mm) penetrates by 0.1 mm in both argument orders, and
/// the non-degenerate normal (+Z from A to B) reverses on
/// swap. On the pre-fix kernels the absolute 1e-12 cutoff on
/// the segment determinant (units m^4 here, ~2e-13) forced
/// the parallel fallback and reported +0.0236 / +0.0345 mm
/// separated, order-dependent.
#[test]
fn crossing_capsule_at_millimetre_scale_is_symmetric() {
    let k = 1.0e-3;
    let (a, b) = crossing_capsules(k);
    let fwd = pair_query(&a, &b);
    assert_eq!(fwd.state, PairState::Penetrating, "{fwd:?}");
    close(fwd.distance.0, -0.1 * k, scale_tol(k));
    close(fwd.penetration_depth().0, 0.1 * k, scale_tol(k));
    close(vec3_of(fwd.normal).z, 1.0, 1e-4);

    let rev = pair_query(&b, &a);
    assert_eq!(rev.state, PairState::Penetrating, "{rev:?}");
    close(rev.distance.0, fwd.distance.0, scale_tol(k));
    close(rev.penetration_depth().0, 0.1 * k, scale_tol(k));
    close(vec3_of(rev.normal).z, -1.0, 1e-4);
    for i in 0..3 {
        close(rev.normal[i], -fwd.normal[i], 1e-4);
        close(rev.point_a[i], fwd.point_b[i], scale_tol(k));
        close(rev.point_b[i], fwd.point_a[i], scale_tol(k));
    }
    assert_eq!(pair_query(&a, &b), fwd, "repeat must be identical");
}

/// SAI-134 AC2: uniform scaling preserves the sign and the
/// relative depth (and the order symmetry) for crossing,
/// parallel, point-degenerate and near-parallel capsule
/// pairs, from nanometre to hectometre fixtures, plus the
/// original SAI-122 contained box at millimetre scale.
#[test]
fn capsule_contact_scaling_preserves_sign_relative_depth_and_symmetry() {
    // Crossing 45 degrees: signed distance -0.1*k, normal +Z.
    for k in [1.0e-6f32, 1.0e-3, 1.0, 1.0e3] {
        let (a, b) = crossing_capsules(k);
        let fwd = pair_query(&a, &b);
        let rev = pair_query(&b, &a);
        assert_eq!(fwd.state, PairState::Penetrating, "k={k} {fwd:?}");
        assert_eq!(rev.state, PairState::Penetrating, "k={k} {rev:?}");
        close(fwd.distance.0, -0.1 * k, scale_tol(k));
        close(rev.distance.0, fwd.distance.0, scale_tol(k));
        close(vec3_of(fwd.normal).z, 1.0, 1e-4);
        for i in 0..3 {
            close(rev.normal[i], -fwd.normal[i], 1e-4);
        }
    }

    // Exactly parallel segments: separated by 0.05*k along Z.
    for k in [1.0e-3f32, 1.0, 1.0e3] {
        let a = capsule(
            "a",
            "A",
            Vec3::new(-0.5 * k, 0.0, 0.0),
            Vec3::new(0.5 * k, 0.0, 0.0),
            0.1 * k,
        );
        let b = capsule(
            "b",
            "B",
            Vec3::new(-0.5 * k, 0.0, 0.25 * k),
            Vec3::new(0.5 * k, 0.0, 0.25 * k),
            0.1 * k,
        );
        let fwd = pair_query(&a, &b);
        let rev = pair_query(&b, &a);
        assert_eq!(fwd.state, PairState::Separated, "k={k} {fwd:?}");
        assert_eq!(rev.state, PairState::Separated, "k={k} {rev:?}");
        close(fwd.distance.0, 0.05 * k, scale_tol(k));
        close(rev.distance.0, fwd.distance.0, scale_tol(k));
        close(vec3_of(fwd.normal).z, 1.0, 1e-4);
        close(vec3_of(rev.normal).z, -1.0, 1e-4);
    }

    // Point-degenerate capsule (a sphere core) against a
    // capsule: core distance 0.05*k, signed -0.15*k, in both
    // argument orders (the degenerate segment comes first in
    // one order and second in the other).
    for k in [1.0e-6f32, 1.0e-3, 1.0] {
        let point = capsule("p", "A", Vec3::ZERO, Vec3::ZERO, 0.1 * k);
        let seg = capsule(
            "s",
            "B",
            Vec3::new(-0.4 * k, 0.0, 0.05 * k),
            Vec3::new(0.4 * k, 0.0, 0.05 * k),
            0.1 * k,
        );
        let fwd = pair_query(&point, &seg);
        let rev = pair_query(&seg, &point);
        assert_eq!(fwd.state, PairState::Penetrating, "k={k} {fwd:?}");
        assert_eq!(rev.state, PairState::Penetrating, "k={k} {rev:?}");
        close(fwd.distance.0, -0.15 * k, scale_tol(k));
        close(rev.distance.0, fwd.distance.0, scale_tol(k));
        close(vec3_of(fwd.normal).z, 1.0, 1e-4);
        close(vec3_of(rev.normal).z, -1.0, 1e-4);
    }

    // Near-parallel crossing (0.001 rad): the unique closest
    // pair sits at the crossing, core distance 0.1*k, signed
    // -0.1*k with a +Z normal, symmetric under swap.
    for k in [1.0e-3f32, 1.0] {
        let theta = 0.001f32;
        let dir = Vec3::new(theta.cos(), theta.sin(), 0.0);
        let a = capsule(
            "a",
            "A",
            Vec3::new(-0.5 * k, 0.0, 0.0),
            Vec3::new(0.5 * k, 0.0, 0.0),
            0.1 * k,
        );
        let b = capsule(
            "b",
            "B",
            (-dir * 0.5 + Vec3::Z * 0.1) * k,
            (dir * 0.5 + Vec3::Z * 0.1) * k,
            0.1 * k,
        );
        let fwd = pair_query(&a, &b);
        let rev = pair_query(&b, &a);
        assert_eq!(fwd.state, PairState::Penetrating, "k={k} {fwd:?}");
        assert_eq!(rev.state, PairState::Penetrating, "k={k} {rev:?}");
        close(fwd.distance.0, -0.1 * k, scale_tol(k));
        close(rev.distance.0, fwd.distance.0, scale_tol(k));
        close(vec3_of(fwd.normal).z, 1.0, 1e-3);
        close(vec3_of(rev.normal).z, -1.0, 1e-3);
        for i in 0..3 {
            close(rev.normal[i], -fwd.normal[i], 1e-3);
        }
    }

    // The original SAI-122 contained box, scaled to
    // millimetres: depth 0.00225 m along +X, mirrored on swap.
    let k = 1.0e-3f32;
    let big = cuboid("big", "A", Vec3::ZERO, Vec3::splat(2.0 * k));
    let small = cuboid(
        "small",
        "B",
        Vec3::new(0.25 * k, 0.0, 0.0),
        Vec3::splat(0.5 * k),
    );
    let fwd = pair_query(&big, &small);
    let rev = pair_query(&small, &big);
    assert_eq!(fwd.state, PairState::Penetrating, "{fwd:?}");
    close(fwd.penetration_depth().0, 2.25 * k, scale_tol(k));
    close(rev.penetration_depth().0, 2.25 * k, scale_tol(k));
    close(vec3_of(fwd.normal).x, 1.0, 1e-4);
    close(vec3_of(rev.normal).x, -1.0, 1e-4);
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
/// (depth is the documented X-axis separation, 0.3).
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

/// A box collider translated by `delta`, preserving its
/// rotation, half extents and identity (SAI-122 move checks).
fn moved_box(c: &Collider, delta: Vec3) -> Collider {
    match c.kind {
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => Collider::cuboid(
            c.id.clone(),
            c.actor.clone(),
            c.part.clone(),
            center + delta,
            rotation,
            half_extents,
        )
        .unwrap(),
        other => panic!("expected box, got {other:?}"),
    }
}

/// A capsule collider translated by `delta` (SAI-122 moves).
fn moved_capsule(c: &Collider, delta: Vec3) -> Collider {
    match c.kind {
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => Collider::capsule(
            c.id.clone(),
            c.actor.clone(),
            c.part.clone(),
            seg_a + delta,
            seg_b + delta,
            radius,
        )
        .unwrap(),
        other => panic!("expected capsule, got {other:?}"),
    }
}

/// SAI-122 AC1 repro: a contained box's depth is the minimal
/// translation that separates the pair, not the intersection
/// width (the old formula reported 1.0 m for the headline case
/// and left the pair still penetrating after that move).
/// Covers centered, near-edge, swapped-role, rotated,
/// separated and partial-overlap cases, plus a capsule fully
/// inside a box through the same separating-axis helper.
#[test]
fn contained_box_depth_is_separation_translation() {
    let big = cuboid("big", "A", Vec3::ZERO, Vec3::splat(2.0));
    let small = cuboid("small", "B", Vec3::new(0.25, 0.0, 0.0), Vec3::splat(0.5));

    // Headline AC1 case: half-extents 2 and 0.5, offset 0.25
    // on X -> depth 2.25 m along +X; moving `b` by that
    // amount along the normal yields touch.
    let rep = pair_query(&big, &small);
    assert_eq!(rep.state, PairState::Penetrating);
    close(rep.penetration_depth().0, 2.25, 1e-6);
    close(vec3_of(rep.normal).x, 1.0, 1e-6);
    let moved = moved_box(&small, vec3_of(rep.normal) * rep.penetration_depth().0);
    let after = pair_query(&big, &moved);
    assert_eq!(after.state, PairState::Touching);
    close(after.distance.0, 0.0, CONTACT_TOLERANCE);

    // Reversed roles: the large box is `b`; its depth and
    // normal mirror, and moving `b` along the normal touches.
    let rep = pair_query(&small, &big);
    close(rep.penetration_depth().0, 2.25, 1e-6);
    close(vec3_of(rep.normal).x, -1.0, 1e-6);
    let moved = moved_box(&big, vec3_of(rep.normal) * rep.penetration_depth().0);
    let after = pair_query(&small, &moved);
    assert_eq!(after.state, PairState::Touching);
    close(after.distance.0, 0.0, CONTACT_TOLERANCE);

    // Centered containment: every exit costs 2.5 m; the tied
    // normal is the documented first axis (+X).
    let centered = cuboid("small", "B", Vec3::ZERO, Vec3::splat(0.5));
    let rep = pair_query(&big, &centered);
    close(rep.penetration_depth().0, 2.5, 1e-6);
    assert_eq!(rep.normal, [1.0, 0.0, 0.0]);
    assert_eq!(pair_query(&big, &centered), rep, "repeat must be identical");

    // Near the left face the cheap exit is through that face:
    // depth 1.25 m along -X (not the 1.0 m intersection width).
    let near_left = cuboid("small", "B", Vec3::new(-1.25, 0.0, 0.0), Vec3::splat(0.5));
    let rep = pair_query(&big, &near_left);
    close(rep.penetration_depth().0, 1.25, 1e-6);
    close(vec3_of(rep.normal).x, -1.0, 1e-6);
    let moved = moved_box(&near_left, vec3_of(rep.normal) * rep.penetration_depth().0);
    assert_eq!(pair_query(&big, &moved).state, PairState::Touching);

    // Rotated containment: the inner box turned 45 degrees
    // about Y extends 0.5*(cos45+sin45) along X, so the X exit
    // costs 2 + 0.70710678 - 0.25 = 2.45710678 m and wins.
    let rot45 = Mat3::from_rotation_y(45f32.to_radians());
    let inner = Collider::cuboid(
        "small",
        "B",
        None,
        Vec3::new(0.25, 0.0, 0.0),
        rot45,
        Vec3::splat(0.5),
    )
    .unwrap();
    let rep = pair_query(&big, &inner);
    close(rep.penetration_depth().0, 2.4571068, 1e-5);
    close(vec3_of(rep.normal).x, 1.0, 1e-5);
    let moved = moved_box(&inner, vec3_of(rep.normal) * rep.penetration_depth().0);
    close(pair_query(&big, &moved).distance.0, 0.0, 1e-4);

    // Partial overlap and separation are unchanged: the
    // separation translation equals the intersection width /
    // the gap there.
    let partial = cuboid("b", "B", Vec3::new(1.5, 0.0, 0.0), Vec3::ONE);
    let unit = cuboid("a", "A", Vec3::ZERO, Vec3::ONE);
    close(pair_query(&unit, &partial).penetration_depth().0, 0.5, 1e-6);
    let separated = cuboid("small", "B", Vec3::new(3.0, 0.0, 0.0), Vec3::splat(0.5));
    let rep = pair_query(&big, &separated);
    assert_eq!(rep.state, PairState::Separated);
    close(rep.distance.0, 0.5, 1e-6);

    // A capsule fully inside the box shares the helper: the
    // X exit costs 2.0 m, not the 0.5 m intersection width.
    let cap = capsule(
        "cap",
        "B",
        Vec3::new(0.25, -0.5, 0.0),
        Vec3::new(0.25, 0.5, 0.0),
        0.25,
    );
    let rep = pair_query(&big, &cap);
    close(rep.penetration_depth().0, 2.0, 1e-6);
    close(vec3_of(rep.normal).x, 1.0, 1e-6);
    let moved = moved_capsule(&cap, vec3_of(rep.normal) * rep.penetration_depth().0);
    let after = pair_query(&big, &moved);
    assert_eq!(after.state, PairState::Touching);
    close(after.distance.0, 0.0, CONTACT_TOLERANCE);

    // AC3: filtered-pair accounting is intact around the new
    // depth — a contained same-actor pair is examined and
    // filtered by default, and reported with the corrected
    // depth when same-actor pairs are kept.
    let contained = vec![
        cuboid("big", "hero", Vec3::ZERO, Vec3::splat(2.0)),
        cuboid("small", "hero", Vec3::new(0.25, 0.0, 0.0), Vec3::splat(0.5)),
    ];
    let detailed = find_contacts_detailed(&contained, &ContactOptions::default()).unwrap();
    assert_eq!(detailed.examined_pairs, 1);
    assert_eq!(detailed.filtered_pairs, 1);
    assert_eq!(detailed.tested_pairs, 0);
    assert!(detailed.reports.is_empty());
    let incl = ContactOptions {
        include_same_actor: true,
        ..ContactOptions::default()
    };
    let detailed = find_contacts_detailed(&contained, &incl).unwrap();
    assert_eq!(detailed.tested_pairs, 1);
    assert_eq!(detailed.reports.len(), 1);
    close(detailed.reports[0].penetration_depth().0, 2.25, 1e-6);
}

/// SAI-122 AC2 (analytic): for a unique normal, swapping the
/// pair preserves the signed distance and reverses the normal
/// (points trade places), at tangency and penetration alike.
/// Ambiguous ties (coincident centers, equal exits) instead
/// keep the documented first-candidate normal, deterministically.
#[test]
fn unique_normals_mirror_on_swap_and_ties_are_deterministic() {
    let unit = cuboid("a", "A", Vec3::ZERO, Vec3::ONE);
    let pairs: Vec<(Collider, Collider)> = vec![
        // Tangency and penetration, sphere–sphere.
        (
            sphere("a", "A", Vec3::ZERO, 1.0),
            sphere("b", "B", Vec3::new(2.0, 0.0, 0.0), 1.0),
        ),
        (
            sphere("a", "A", Vec3::ZERO, 1.0),
            sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        ),
        // Tangency, partial penetration and separation, box–box.
        (
            unit.clone(),
            cuboid("b", "B", Vec3::new(2.0, 0.0, 0.0), Vec3::ONE),
        ),
        (
            unit.clone(),
            cuboid("b", "B", Vec3::new(1.5, 0.0, 0.0), Vec3::ONE),
        ),
        (
            unit.clone(),
            cuboid("b", "B", Vec3::new(3.0, 0.0, 0.0), Vec3::ONE),
        ),
        // Tangency and penetration, box–sphere.
        (
            unit.clone(),
            sphere("b", "B", Vec3::new(2.0, 0.0, 0.0), 1.0),
        ),
        (
            unit.clone(),
            sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        ),
        // Contained box–box (unique X exit).
        (
            cuboid("a", "A", Vec3::ZERO, Vec3::splat(2.0)),
            cuboid("b", "B", Vec3::new(0.25, 0.0, 0.0), Vec3::splat(0.5)),
        ),
    ];
    for (a, b) in &pairs {
        let fwd = pair_query(a, b);
        let rev = pair_query(b, a);
        close(rev.distance.0, fwd.distance.0, 1e-6);
        assert_eq!(rev.state, fwd.state, "{fwd:?} vs {rev:?}");
        let (n, r) = (vec3_of(fwd.normal), vec3_of(rev.normal));
        close(n.length(), 1.0, 1e-6);
        for i in 0..3 {
            close(r[i], -n[i], 1e-6);
            close(rev.point_a[i], fwd.point_b[i], 1e-6);
            close(rev.point_b[i], fwd.point_a[i], 1e-6);
        }
        assert_eq!(pair_query(a, b), fwd, "repeat must be identical");
    }

    // Ambiguous ties: coincident centers / equal exits. The
    // normal is not unique; the documented rule keeps the
    // first candidate (+X here) in both argument orders, and
    // repeats are bit-identical.
    let twin_a = cuboid("a", "A", Vec3::ZERO, Vec3::ONE);
    let twin_b = cuboid("b", "B", Vec3::ZERO, Vec3::ONE);
    let rep = pair_query(&twin_a, &twin_b);
    assert_eq!(rep.normal, [1.0, 0.0, 0.0]);
    assert_eq!(pair_query(&twin_b, &twin_a).normal, [1.0, 0.0, 0.0]);
    assert_eq!(pair_query(&twin_a, &twin_b), rep);

    let sa = sphere("a", "A", Vec3::ZERO, 1.0);
    let sb = sphere("b", "B", Vec3::ZERO, 1.0);
    let rep = pair_query(&sa, &sb);
    assert_eq!(rep.normal, [1.0, 0.0, 0.0]);
    assert_eq!(pair_query(&sb, &sa).normal, [1.0, 0.0, 0.0]);
    assert_eq!(pair_query(&sa, &sb), rep);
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

/// SAI-122 AC2 (Parry): at tangency and in penetration the
/// Parry normal agrees with the analytic normal and reverses
/// on swap for unique-normal pairs. The old adapter derived
/// the direction from the witness points: +Y (the fallback
/// axis) at tangency and the reversed direction in
/// penetration. Distances use the documented 1e-3 m
/// cross-backend tolerance.
#[cfg(feature = "parry-backend")]
#[test]
fn parry_normals_match_analytic_at_tangency_and_penetration() {
    use crate::motion::contact::parry_backend::parry_pair_query;
    let unit = cuboid("a", "A", Vec3::ZERO, Vec3::ONE);
    let pairs: Vec<(Collider, Collider)> = vec![
        // Sphere–sphere tangency and penetration.
        (
            sphere("a", "A", Vec3::ZERO, 1.0),
            sphere("b", "B", Vec3::new(2.0, 0.0, 0.0), 1.0),
        ),
        (
            sphere("a", "A", Vec3::ZERO, 1.0),
            sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        ),
        // Box–box face tangency and partial penetration.
        (
            unit.clone(),
            cuboid("b", "B", Vec3::new(2.0, 0.0, 0.0), Vec3::ONE),
        ),
        (
            unit.clone(),
            cuboid("b", "B", Vec3::new(1.5, 0.0, 0.0), Vec3::ONE),
        ),
        // Contained box–box: depth 2.25 m along +X.
        (
            cuboid("a", "A", Vec3::ZERO, Vec3::splat(2.0)),
            cuboid("b", "B", Vec3::new(0.25, 0.0, 0.0), Vec3::splat(0.5)),
        ),
        // Box–sphere tangency and penetration.
        (
            unit.clone(),
            sphere("b", "B", Vec3::new(2.0, 0.0, 0.0), 1.0),
        ),
        (
            unit.clone(),
            sphere("b", "B", Vec3::new(1.5, 0.0, 0.0), 1.0),
        ),
        // Capsule fully inside a box: depth 2.0 m along +X.
        (
            cuboid("a", "A", Vec3::ZERO, Vec3::splat(2.0)),
            capsule(
                "b",
                "B",
                Vec3::new(0.25, -0.5, 0.0),
                Vec3::new(0.25, 0.5, 0.0),
                0.25,
            ),
        ),
    ];
    for (a, b) in &pairs {
        let analytic = pair_query(a, b);
        let parry = parry_pair_query(a, b).unwrap();
        close(parry.distance.0, analytic.distance.0, 1e-3);
        assert_eq!(parry.state, analytic.state, "{analytic:?} vs {parry:?}");
        let (an, pn) = (vec3_of(analytic.normal), vec3_of(parry.normal));
        close(pn.length(), 1.0, 1e-3);
        for i in 0..3 {
            close(pn[i], an[i], 1e-3);
        }
        // Swapped Parry query: same distance, reversed normal.
        let swapped = parry_pair_query(b, a).unwrap();
        close(swapped.distance.0, parry.distance.0, 1e-3);
        let sn = vec3_of(swapped.normal);
        for i in 0..3 {
            close(sn[i], -pn[i], 1e-3);
        }
    }

    // Ambiguous tie (coincident sphere centers): the normal
    // is not unique; the reported pick is deterministic and
    // unit-length, in both argument orders.
    let sa = sphere("a", "A", Vec3::ZERO, 1.0);
    let sb = sphere("b", "B", Vec3::ZERO, 1.0);
    let rep = parry_pair_query(&sa, &sb).unwrap();
    close(vec3_of(rep.normal).length(), 1.0, 1e-6);
    assert_eq!(parry_pair_query(&sa, &sb).unwrap(), rep);
    let swapped = parry_pair_query(&sb, &sa).unwrap();
    close(swapped.distance.0, rep.distance.0, 1e-3);
    close(vec3_of(swapped.normal).length(), 1.0, 1e-6);
    assert_eq!(parry_pair_query(&sb, &sa).unwrap(), swapped);
}

/// SAI-134 AC3 (Parry): the targeted crossing geometry
/// agrees between the analytic kernel and Parry at meter
/// scale in both argument orders, within the documented
/// 1e-3 m cross-backend tolerance. At millimetre scale
/// Parry itself is unavailable for this penetrating pair
/// (its internal absolute tolerances return no contact);
/// that limitation is recorded by the second half of this
/// test instead of silently guessed around.
#[cfg(feature = "parry-backend")]
#[test]
fn parry_agrees_with_analytic_on_crossing_capsules() {
    use crate::motion::contact::parry_backend::parry_pair_query;
    let (a, b) = crossing_capsules(1.0);
    for (x, y) in [(&a, &b), (&b, &a)] {
        let analytic = pair_query(x, y);
        let parry = parry_pair_query(x, y).unwrap();
        close(parry.distance.0, analytic.distance.0, 1e-3);
        assert_eq!(parry.state, analytic.state, "{analytic:?} vs {parry:?}");
        let (an, pn) = (vec3_of(analytic.normal), vec3_of(parry.normal));
        for i in 0..3 {
            close(pn[i], an[i], 1e-3);
        }
    }
    let (a, b) = crossing_capsules(1.0e-3);
    for (x, y) in [(&a, &b), (&b, &a)] {
        let err = parry_pair_query(x, y).unwrap_err();
        assert_eq!(err.code, UNSUPPORTED_QUERY, "mm-scale Parry: {err}");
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

// ---------------------------------------------------------------------
// SAI-168: declared contact intervals. First check: a one-
// millimetre separation between named parts with 2, 8, 9 and
// 256 total pieces, plus a single middle-frame miss.

/// Two unit spheres `hand`/`prop` whose surface gap is
/// `gap` meters, plus `total - 2` far-away fillers.
fn crowded_frame(time: f64, gap: f32, total: usize) -> ContactFrame {
    let mut colliders = vec![
        sphere("hand", "hero", Vec3::ZERO, 0.5),
        sphere("prop", "scenery", Vec3::new(1.0 + gap, 0.0, 0.0), 0.5),
    ];
    for i in 0..total.saturating_sub(2) {
        colliders.push(sphere(
            &format!("filler-{i:03}"),
            "scenery",
            Vec3::new(100.0 + 10.0 * i as f32, 50.0, 0.0),
            0.5,
        ));
    }
    ContactFrame::new(time, colliders)
}

fn gap_expectation(tolerance: f32) -> ContactExpectation {
    ContactExpectation::new(
        "hand",
        "prop",
        ContactClock::TrackSeconds,
        0.0,
        1.0,
        m(tolerance),
    )
    .unwrap()
}

/// AC2 + first check: the same 1 mm gap fails at a 0.5 mm
/// tolerance and passes at 1.5 mm, at every crowded size,
/// with pair work bounded by the samples (not the pieces).
/// A wide-gap sample before the interval and a released
/// sample at the exclusive end are both outside [0, 1).
#[test]
fn one_mm_gap_tolerance_decides_at_every_crowded_size() {
    for total in [2usize, 8, 9, 256] {
        let frames: Vec<ContactFrame> = vec![
            crowded_frame(-0.25, 1.0, total),
            crowded_frame(0.0, 0.001, total),
            crowded_frame(0.25, 0.001, total),
            crowded_frame(0.5, 0.001, total),
            crowded_frame(0.75, 0.001, total),
            crowded_frame(1.0, 1.0, total),
        ];
        let failed = check_contact_interval(
            &gap_expectation(0.0005),
            &frames,
            &ContactCheckOptions::default(),
        )
        .unwrap();
        assert_eq!(failed.status, ContactCheckStatus::Failed, "total {total}");
        assert!(failed.coverage.complete, "total {total}");
        assert_eq!(failed.coverage.frames_supplied, 6, "total {total}");
        assert_eq!(failed.coverage.samples_in_interval, 4, "total {total}");
        assert_eq!(failed.coverage.samples_checked, 4, "total {total}");
        assert_eq!(
            failed.coverage.pair_queries, 4,
            "pair work is per sample, not per piece (total {total})"
        );
        let first = failed.first_failure.as_ref().unwrap();
        assert_eq!(first.time_seconds, 0.0, "total {total}");
        close(first.distance.unwrap().0, 0.001, 1e-6);
        close(first.separation.unwrap().0, 0.001, 1e-6);
        close(first.excess.unwrap().0, 0.0005, 1e-6);
        assert_eq!(first.evidence, ContactEvidenceKind::ExactPairQuery);
        assert_eq!(first.state, Some(PairState::Separated));
        let worst = failed.worst_failure.as_ref().unwrap();
        assert_eq!(
            worst.time_seconds, 0.0,
            "ties go to the earliest (total {total})"
        );
        assert_eq!(failed.distance_unit, "meters");
        assert_eq!(failed.time_unit, "seconds");
        assert_eq!(failed.evidence_scope, CONTACT_EVIDENCE_SCOPE);
        assert_eq!(failed.expectation.tolerance, m(0.0005));

        let passed = check_contact_interval(
            &gap_expectation(0.0015),
            &frames,
            &ContactCheckOptions::default(),
        )
        .unwrap();
        assert_eq!(passed.status, ContactCheckStatus::Passed, "total {total}");
        assert!(passed.coverage.complete, "total {total}");
        assert!(passed.first_failure.is_none(), "total {total}");
        assert!(passed.worst_failure.is_none(), "total {total}");
        assert_eq!(passed.observations.len(), 4, "total {total}");
        assert!(passed.observations.iter().all(|o| !o.is_failure()));
    }
}

/// AC2: a single middle-frame miss is caught although both
/// endpoints hold contact; the release at the exclusive end
/// needs no observation.
#[test]
fn middle_frame_miss_caught_with_valid_endpoints() {
    let frames: Vec<ContactFrame> = vec![
        crowded_frame(0.0, 0.0, 2),
        crowded_frame(0.25, 0.0, 2),
        crowded_frame(0.5, 0.01, 2),
        crowded_frame(0.75, 0.0, 2),
        crowded_frame(1.0, 5.0, 2),
    ];
    let exp = ContactExpectation::new(
        "hand",
        "prop",
        ContactClock::TrackSeconds,
        0.0,
        1.0,
        m(0.0005),
    )
    .unwrap();
    let report = check_contact_interval(&exp, &frames, &ContactCheckOptions::default()).unwrap();
    assert_eq!(report.status, ContactCheckStatus::Failed);
    let first = report.first_failure.as_ref().unwrap();
    assert_eq!(first.time_seconds, 0.5);
    close(first.excess.unwrap().0, 0.0095, 1e-6);
    assert_eq!(report.worst_failure.as_ref().unwrap().time_seconds, 0.5);
    assert_eq!(report.observations.len(), 4);
    assert!(!report.observations[0].is_failure());
    assert!(!report.observations[3].is_failure());
}

/// AC3: unknown ids are rejected; malformed expectations and
/// malformed frames carry their own codes.
#[test]
fn interval_rejects_unknown_ids_and_malformed_input() {
    let frames = vec![crowded_frame(0.0, 0.0, 2)];
    let ghost = ContactExpectation::new(
        "hand",
        "ghost",
        ContactClock::TrackSeconds,
        0.0,
        1.0,
        m(0.0),
    )
    .unwrap();
    let err = check_contact_interval(&ghost, &frames, &ContactCheckOptions::default()).unwrap_err();
    assert_eq!(err.code, UNKNOWN_COLLIDER);
    assert!(err.message.contains("ghost"));

    for bad in [
        ContactExpectation {
            a: "hand".into(),
            b: "hand".into(),
            clock: ContactClock::TrackSeconds,
            start_seconds: 0.0,
            end_seconds: 1.0,
            tolerance: m(0.0),
        },
        ContactExpectation {
            start_seconds: 1.0,
            end_seconds: 1.0,
            ..gap_expectation(0.0)
        },
        ContactExpectation {
            tolerance: m(-0.001),
            ..gap_expectation(0.0)
        },
        ContactExpectation {
            start_seconds: f64::NAN,
            ..gap_expectation(0.0)
        },
    ] {
        let err =
            check_contact_interval(&bad, &frames, &ContactCheckOptions::default()).unwrap_err();
        assert_eq!(err.code, INVALID_CONTACT_EXPECTATION, "{bad:?}");
    }

    let duplicate = ContactFrame::new(
        0.0,
        vec![
            sphere("hand", "hero", Vec3::ZERO, 0.5),
            sphere("hand", "hero", Vec3::new(2.0, 0.0, 0.0), 0.5),
            sphere("prop", "scenery", Vec3::new(1.0, 0.0, 0.0), 0.5),
        ],
    );
    let err = check_contact_interval(
        &gap_expectation(0.0),
        &[duplicate],
        &ContactCheckOptions::default(),
    )
    .unwrap_err();
    assert_eq!(err.code, INVALID_CONTACT_SAMPLE);

    let reversed = vec![crowded_frame(0.5, 0.0, 2), crowded_frame(0.25, 0.0, 2)];
    let err = check_contact_interval(
        &gap_expectation(0.0),
        &reversed,
        &ContactCheckOptions::default(),
    )
    .unwrap_err();
    assert_eq!(err.code, INVALID_CONTACT_SAMPLE);
}

/// AC3: absent and unsupported samples stay distinguishable
/// from a verified exact contact and leave the check
/// incomplete — never passed. An interval holding no sample
/// at all is likewise incomplete.
#[test]
fn absent_unsupported_and_empty_are_incomplete_not_passed() {
    let absent_frame = ContactFrame::new(0.25, vec![sphere("hand", "hero", Vec3::ZERO, 0.5)]);
    let unsupported_frame = ContactFrame {
        time_seconds: 0.5,
        pieces: vec![
            ContactPiece::Collider(sphere("hand", "hero", Vec3::ZERO, 0.5)),
            ContactPiece::Unsupported {
                id: "prop".into(),
                code: UNSUPPORTED_COLLIDER.to_string(),
            },
        ],
    };
    let frames = vec![
        crowded_frame(0.0, 0.0, 2),
        absent_frame,
        unsupported_frame,
        crowded_frame(0.75, 0.0, 2),
    ];
    let report = check_contact_interval(
        &gap_expectation(0.0),
        &frames,
        &ContactCheckOptions::default(),
    )
    .unwrap();
    assert_eq!(report.status, ContactCheckStatus::Incomplete);
    assert!(!report.coverage.complete);
    assert_eq!(report.coverage.samples_in_interval, 4);
    assert_eq!(report.coverage.samples_checked, 2);
    assert_eq!(report.coverage.samples_absent, 1);
    assert_eq!(report.coverage.samples_unsupported, 1);
    assert_eq!(
        report.observations[1].evidence,
        ContactEvidenceKind::AbsentSample
    );
    assert_eq!(report.observations[1].distance, None);
    assert_eq!(
        report.observations[2].evidence,
        ContactEvidenceKind::Unsupported
    );
    assert_eq!(report.observations[2].distance, None);
    assert_eq!(
        report.observations[0].evidence,
        ContactEvidenceKind::ExactPairQuery
    );
    assert!(report.first_failure.is_none());

    let empty = check_contact_interval(
        &ContactExpectation::new("hand", "prop", ContactClock::TrackSeconds, 5.0, 6.0, m(0.0))
            .unwrap(),
        &frames,
        &ContactCheckOptions::default(),
    )
    .unwrap();
    assert_eq!(empty.status, ContactCheckStatus::Incomplete);
    assert_eq!(empty.coverage.samples_in_interval, 0);
    assert!(empty.observations.is_empty());
}

/// AC3: an exhausted pair budget — or an exhausted operation
/// budget — leaves the check incomplete, with the
/// observations gathered so far.
#[test]
fn exhausted_budget_remains_incomplete() {
    let frames: Vec<ContactFrame> = (0..4)
        .map(|i| crowded_frame(0.25 * i as f64, 0.0, 2))
        .collect();
    let capped = ContactCheckOptions {
        max_pair_queries: 2,
    };
    let report = check_contact_interval(&gap_expectation(0.0), &frames, &capped).unwrap();
    assert_eq!(report.status, ContactCheckStatus::Incomplete);
    assert!(report.coverage.budget_exhausted);
    assert!(!report.coverage.complete);
    assert_eq!(report.coverage.pair_queries, 2);
    assert_eq!(report.coverage.samples_checked, 2);
    assert_eq!(report.coverage.samples_in_interval, 4);
    assert_eq!(report.observations.len(), 2);

    let ctx = OperationContext::new(2);
    let report = check_contact_interval_with_context(
        &ctx,
        &gap_expectation(0.0),
        &frames,
        &ContactCheckOptions::default(),
    )
    .unwrap();
    assert_eq!(report.status, ContactCheckStatus::Incomplete);
    assert!(report.coverage.budget_exhausted);
    assert_eq!(report.coverage.pair_queries, 2);
    assert_eq!(ctx.used(), 2);
}

/// AC1/AC3: penetration is measured through the same path,
/// and a penetrating box–capsule pair is flagged approximate
/// while a penetrating sphere pair stays exact.
#[test]
fn penetration_is_measured_and_box_capsule_flagged() {
    let pen_frame = ContactFrame::new(
        0.0,
        vec![
            sphere("hand", "hero", Vec3::ZERO, 0.5),
            sphere("prop", "scenery", Vec3::new(0.9, 0.0, 0.0), 0.5),
        ],
    );
    let report = check_contact_interval(
        &gap_expectation(0.0),
        &[pen_frame],
        &ContactCheckOptions::default(),
    )
    .unwrap();
    assert_eq!(report.status, ContactCheckStatus::Passed);
    let obs = &report.observations[0];
    assert_eq!(obs.state, Some(PairState::Penetrating));
    close(obs.penetration.unwrap().0, 0.1, 1e-6);
    close(obs.distance.unwrap().0, -0.1, 1e-6);
    assert_eq!(obs.evidence, ContactEvidenceKind::ExactPairQuery);

    let box_capsule = ContactFrame::new(
        0.0,
        vec![
            cuboid("hand", "hero", Vec3::ZERO, Vec3::new(0.5, 0.5, 0.5)),
            capsule(
                "prop",
                "scenery",
                Vec3::new(0.8, -0.5, 0.0),
                Vec3::new(0.8, 0.5, 0.0),
                0.5,
            ),
        ],
    );
    let report = check_contact_interval(
        &gap_expectation(0.0),
        &[box_capsule],
        &ContactCheckOptions::default(),
    )
    .unwrap();
    let obs = &report.observations[0];
    assert_eq!(obs.state, Some(PairState::Penetrating));
    assert!(obs.penetration.unwrap().0 > 0.0);
    assert_eq!(obs.evidence, ContactEvidenceKind::ApproximateProxy);
}

/// AC3: inspection is pure and deterministic — inputs are
/// untouched, piece order inside a frame does not matter,
/// and repeating the check repeats the report.
#[test]
fn interval_inspection_is_pure_and_order_independent() {
    let mut frames: Vec<ContactFrame> = (0..3)
        .map(|i| crowded_frame(0.25 * i as f64, 0.001, 9))
        .collect();
    let before = frames.clone();
    let exp = gap_expectation(0.0005);
    let first = check_contact_interval(&exp, &frames, &ContactCheckOptions::default()).unwrap();
    assert_eq!(frames, before, "inspection mutates nothing");
    let repeated = check_contact_interval(&exp, &frames, &ContactCheckOptions::default()).unwrap();
    assert_eq!(repeated, first);
    for frame in &mut frames {
        frame.pieces.reverse();
    }
    let shuffled = check_contact_interval(&exp, &frames, &ContactCheckOptions::default()).unwrap();
    assert_eq!(shuffled, first);
}

/// SAI-168 bake support: rigid placement moves a template
/// collider and refuses scaled deltas.
#[test]
fn rigid_delta_placement_moves_and_refuses_scale() {
    let template = sphere("prop", "scenery", Vec3::new(1.0, 0.0, 0.0), 0.5);
    let delta = Affine3 {
        linear: Mat3::IDENTITY,
        translation: Vec3::new(0.0, 2.0, 0.0),
    };
    let placed = template.placed_by_rigid_delta(&delta).unwrap();
    match placed.kind {
        ColliderKind::Sphere { center, .. } => {
            assert_eq!(center, Vec3::new(1.0, 2.0, 0.0));
        }
        other => panic!("expected a sphere, got {other:?}"),
    }
    let scaled = Affine3 {
        linear: Mat3::from_cols(
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(0.0, 0.0, 2.0),
        ),
        translation: Vec3::ZERO,
    };
    let err = template.placed_by_rigid_delta(&scaled).unwrap_err();
    assert_eq!(err.code, INVALID_COLLIDER);
}
