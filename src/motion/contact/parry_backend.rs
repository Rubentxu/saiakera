//! Optional Parry backend for the contact queries (SAI-087).
//!
//! Compiled only with the `parry-backend` feature, which
//! enables the optional `parry3d` dependency — the default
//! and musl builds compile none of this. Compatibility was
//! verified by building and running `parry3d` 0.31.1 against
//! this crate's pinned `glam` 0.30: Parry 0.31 stacks on
//! `glamx` over glam 0.33, so both glam majors coexist in
//! the lockfile and every value crossing the boundary goes
//! through `[f32; 3]` component arrays (the SAI-072 spike's
//! bridge rule for Bevy's glam). [`parry_pair_query`] answers
//! the same [`PairReport`] as the analytic
//! [`super::pair_query`] — through Parry's dispatcher instead
//! of the exact kernels — and the test suite cross-checks
//! the two within a documented tolerance. A dispatcher
//! refusal is [`UNSUPPORTED_QUERY`], never a guessed answer.

use super::{
    CONTACT_TOLERANCE, Collider, ColliderKind, ContactError, PairReport, UNSUPPORTED_QUERY,
    direction_or_fallback, report, unit_or_none,
};
use glam::{Mat3, Vec3};
use parry3d::math::{Pose, Rot3, Vec3 as ParryVec3};
use parry3d::query::{ClosestPoints, closest_points, contact, distance};
use parry3d::shape::{Ball, Capsule, Cuboid, Shape};

/// Parry-side shape paired with its world pose.
enum ParryShape {
    Ball(Ball),
    Capsule(Capsule),
    Cuboid(Cuboid),
}

impl ParryShape {
    fn as_dyn(&self) -> &dyn Shape {
        match self {
            Self::Ball(s) => s,
            Self::Capsule(s) => s,
            Self::Cuboid(s) => s,
        }
    }
}

fn vec3(v: Vec3) -> ParryVec3 {
    ParryVec3::from_array(v.to_array())
}

fn from_vec3(v: ParryVec3) -> Vec3 {
    Vec3::from_array(v.to_array())
}

/// Rotation matrix → quaternion `[x, y, z, w]` (Shepperd's
/// method on components, so no glam version crosses over).
fn mat3_to_quat(m: Mat3) -> [f32; 4] {
    let c = m.to_cols_array();
    // Columns are [x-axis | y-axis | z-axis]; read m[row][col].
    let m00 = c[0];
    let m10 = c[1];
    let m20 = c[2];
    let m01 = c[3];
    let m11 = c[4];
    let m21 = c[5];
    let m02 = c[6];
    let m12 = c[7];
    let m22 = c[8];
    let trace = m00 + m11 + m22;
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    }
}

fn to_parry(collider: &Collider) -> (Pose, ParryShape) {
    match collider.kind {
        ColliderKind::Sphere { center, radius } => (
            Pose::from_parts(vec3(center), Rot3::IDENTITY),
            ParryShape::Ball(Ball::new(radius.0)),
        ),
        ColliderKind::Capsule {
            seg_a,
            seg_b,
            radius,
        } => (
            Pose::from_parts(ParryVec3::ZERO, Rot3::IDENTITY),
            ParryShape::Capsule(Capsule::new(vec3(seg_a), vec3(seg_b), radius.0)),
        ),
        ColliderKind::Box {
            center,
            rotation,
            half_extents,
        } => {
            let q = mat3_to_quat(rotation);
            let quat = Rot3::from_xyzw(q[0], q[1], q[2], q[3]).normalize();
            (
                Pose::from_parts(vec3(center), quat),
                ParryShape::Cuboid(Cuboid::new(vec3(half_extents))),
            )
        }
    }
}

/// Reference point of a collider for degenerate-direction
/// fallbacks: the center, or the segment midpoint for a
/// capsule.
fn reference_point(collider: &Collider) -> Vec3 {
    match collider.kind {
        ColliderKind::Sphere { center, .. } => center,
        ColliderKind::Capsule { seg_a, seg_b, .. } => (seg_a + seg_b) * 0.5,
        ColliderKind::Box { center, .. } => center,
    }
}

fn unsupported_query(context: &str) -> impl Fn(parry3d::query::Unsupported) -> ContactError {
    move |_| {
        ContactError::new(
            UNSUPPORTED_QUERY,
            format!("the Parry dispatcher refused this pair: {context}"),
        )
    }
}

/// [`super::pair_query`] answered through Parry: distance and
/// closest points when separated, the dispatcher's contact
/// (signed distance, normal, surface points) when touching
/// or penetrating. The report shape and classification band
/// are the analytic backend's, so reports compare directly.
/// Touching/penetrating normals come from the dispatcher's
/// own normal, validated by the core `unit_or_none` guard —
/// never from the witness-point delta, which is degenerate at
/// tangency and reversed in penetration (SAI-122). When the
/// contact normal is not unique (coincident centers, tied
/// exits) the dispatcher's deterministic pick is reported
/// as-is; a swapped query need not mirror it, matching the
/// analytic backend's documented tie rule.
pub fn parry_pair_query(a: &Collider, b: &Collider) -> Result<PairReport, ContactError> {
    let (pose_a, shape_a) = to_parry(a);
    let (pose_b, shape_b) = to_parry(b);
    let sa = shape_a.as_dyn();
    let sb = shape_b.as_dyn();
    let separated = distance(&pose_a, sa, &pose_b, sb)
        .map_err(unsupported_query("distance"))?
        .distance;
    if separated > CONTACT_TOLERANCE {
        return match closest_points(&pose_a, sa, &pose_b, sb, separated + 1.0)
            .map_err(unsupported_query("closest_points"))?
        {
            ClosestPoints::WithinMargin(p1, p2) => {
                let (p1, p2) = (from_vec3(p1), from_vec3(p2));
                let normal = direction_or_fallback(p1, p2, None);
                Ok(report(a, b, separated, normal, p1, p2))
            }
            ClosestPoints::Intersecting | ClosestPoints::Disjoint => Err(ContactError::new(
                UNSUPPORTED_QUERY,
                "Parry returned no closest points for a separated pair; refusing to guess points",
            )),
        };
    }
    let found = contact(&pose_a, sa, &pose_b, sb, 0.0)
        .map_err(unsupported_query("contact"))?
        .or_else(|| {
            contact(&pose_a, sa, &pose_b, sb, separated + 1.0)
                .ok()
                .flatten()
        });
    match found {
        Some(c) => {
            let (p1, p2, n) = (
                from_vec3(c.point1),
                from_vec3(c.point2),
                from_vec3(c.normal1),
            );
            // The dispatcher's normal is oriented from the
            // first shape toward the second, like the analytic
            // backend's. The witness points must not supply the
            // direction here (SAI-122): at tangency they coincide,
            // and in penetration `point2 - point1` runs along
            // `normal * dist` with a negative distance, i.e.
            // backwards. Validate the supplied normal instead;
            // only a degenerate one falls back, to the
            // reference-point direction (fixed +X when the
            // reference points coincide).
            let normal = unit_or_none(n).unwrap_or_else(|| {
                direction_or_fallback(reference_point(a), reference_point(b), None)
            });
            Ok(report(a, b, c.dist, normal, p1, p2))
        }
        None => Err(ContactError::new(
            UNSUPPORTED_QUERY,
            "Parry returned no contact for a touching or penetrating pair",
        )),
    }
}
