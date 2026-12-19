//! Shared sample-pose mathematics (SAI-101): the single
//! implementation of the rotation/affine conversions the
//! handoff and residual seams both measure with.
//!
//! Before SAI-101 these helpers lived beside three
//! different consumers in the monolithic resolver, so a
//! fix to one measurement (for example the near-zero
//! rotation conditioning in `rotation_angle`) had to be
//! kept in sync by hand wherever the same conversion was
//! repeated. They live here once: handoff measures
//! transferred velocities and pose continuity with them,
//! residuals measure joint error, ground placement and
//! replay copy error with them, and stitching measures
//! replay rotation with them. No state, no clock, no
//! identity knowledge — pure conversions over stored
//! samples and template colliders.

use crate::modules::transforms::Affine3;
use crate::motion::bake::SampledBody;
use crate::motion::contact::{Collider, ColliderKind};
use glam::{Mat3, Quat, Vec3};

/// Rotation matrix → quaternion `[x, y, z, w]` (Shepperd's
/// method; recomputed here as in SAI-087/088/089).
pub(super) fn mat3_to_quat(m: Mat3) -> Quat {
    let c = m.to_cols_array();
    let (m00, m10, m20) = (c[0], c[1], c[2]);
    let (m01, m11, m21) = (c[3], c[4], c[5]);
    let (m02, m12, m22) = (c[6], c[7], c[8]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m12 + m21) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize()
}

pub(super) fn quat_of(body: &SampledBody) -> Quat {
    Quat::from_xyzw(
        body.rotation[0],
        body.rotation[1],
        body.rotation[2],
        body.rotation[3],
    )
    .normalize()
}

/// Angle of the shortest rotation between two unit
/// quaternions, radians in `[0, π]`. Computed as
/// `2·atan2(|vec|, w)` of the sign-aligned delta (the
/// [`angular_velocity_between`] form): near zero rotation
/// `acos(dot)` is ill-conditioned and reports ~1e-3 rad
/// of rounding noise for identical quaternions, which
/// would masquerade as replay/pose rotation error.
pub(super) fn rotation_angle(a: Quat, b: Quat) -> f32 {
    let mut delta = b * a.inverse();
    if delta.w < 0.0 {
        delta = -delta;
    }
    2.0 * Vec3::new(delta.x, delta.y, delta.z).length().atan2(delta.w)
}

/// World angular velocity taking `qa` to `qb` over `dt`:
/// the quaternion delta `qb ∘ qa⁻¹` as axis × angle / dt.
pub(super) fn angular_velocity_between(qa: Quat, qb: Quat, dt: f32) -> Vec3 {
    let mut qb = qb;
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    let dq = qb * qa.inverse();
    let vec = Vec3::new(dq.x, dq.y, dq.z);
    let len = vec.length();
    if len < 1.0e-8 || dt <= 0.0 {
        return Vec3::ZERO;
    }
    // Angle of dq is 2·atan2(|vec|, w) with w ≥ 0 after sign
    // alignment; the axis is the normalized vector part.
    let magnitude = (2.0 * len.atan2(dq.w)) / dt;
    vec.normalize() * magnitude
}

/// Affine of a stored body state (identity scale).
pub(super) fn affine_of(body: &SampledBody) -> Affine3 {
    Affine3 {
        linear: Mat3::from_quat(quat_of(body)),
        translation: Vec3::from_array(body.translation),
    }
}

/// Body frame (translation + rotation) derived from a
/// world-space collider — the SAI-088 rule, recomputed
/// here for incoming-start affines of loose bodies.
pub(super) fn frame_of_collider(collider: &Collider) -> Affine3 {
    match collider.kind {
        ColliderKind::Sphere { center, .. } => Affine3 {
            linear: Mat3::IDENTITY,
            translation: center,
        },
        ColliderKind::Capsule { seg_a, seg_b, .. } => {
            let mid = (seg_a + seg_b) * 0.5;
            let dir = seg_b - seg_a;
            let rot = if dir.length_squared() > 0.0 && dir.is_finite() {
                Quat::from_rotation_arc(Vec3::Y, dir.normalize())
            } else {
                Quat::IDENTITY
            };
            Affine3 {
                linear: Mat3::from_quat(rot),
                translation: mid,
            }
        }
        ColliderKind::Box {
            center, rotation, ..
        } => Affine3 {
            linear: rotation,
            translation: center,
        },
    }
}
